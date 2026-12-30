//! Browser-owned Windows screenshot commands, admitted only by a native menu.
#[cfg(test)]
use std::cell::RefCell;
use std::cell::Cell;
use std::io::Write;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use base64::Engine as _;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND, ICoreWebView2, ICoreWebView2_2,
    ICoreWebView2ContextMenuItem, ICoreWebView2ContextMenuRequestedEventArgs,
    ICoreWebView2Controller, ICoreWebView2Environment9,
};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, RECT};
use windows::Win32::Graphics::Gdi::BITMAPINFOHEADER;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GHND, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetForegroundWindow, IsIconic, IsWindowVisible,
};
use windows::core::{HSTRING, Interface, PWSTR, w};
use zephium_core::ids::ItemId;
use zephium_core::ports::engine::EngineEvent;

use crate::host::{EventPermit, Sink};
use crate::navigation_epoch::{NavigationActivity, NavigationEpoch, NavigationEpochTracker};
use crate::platform::windows::CaptureVisibility;

#[path = "windows_compact_context_menu.rs"]
mod compact_menu;
#[path = "windows_screenshot_region.rs"]
mod region;

const MENU_TTL: Duration = Duration::from_secs(45);
const CAPTURE_TTL: Duration = Duration::from_secs(10);
const MAX_EDGE: u32 = 8_192;
const MAX_PIXELS: u64 = 24_000_000;
const MAX_PNG: usize = 32 * 1024 * 1024;
const MAX_CAPTURE_REPLY: usize = MAX_PNG * 4 / 3 + 1024;

#[derive(Clone, Copy)]
enum SinkKind {
    Copy,
    Save,
}

struct MenuUse {
    opened: Instant,
    used: Cell<bool>,
}

impl MenuUse {
    fn new() -> Self {
        Self {
            opened: Instant::now(),
            used: Cell::new(false),
        }
    }

    fn claim(&self, now: Instant, still_presented: bool) -> bool {
        !self.used.replace(true)
            && still_presented
            && now.saturating_duration_since(self.opened) <= MENU_TTL
    }
}

#[derive(Clone)]
struct MenuDocument {
    source: Rc<Cell<ItemId>>,
    item: ItemId,
    permit: EventPermit,
    token: Arc<AtomicBool>,
    navigation: NavigationEpochTracker,
    committed: NavigationEpoch,
    activity: NavigationActivity,
    presented: Arc<AtomicBool>,
    visibility: Rc<CaptureVisibility>,
    visibility_stamp: u64,
    controller: ICoreWebView2Controller,
    owner: HWND,
    use_once: Rc<MenuUse>,
    picker: Rc<Cell<PickerPhase>>,
}

fn root_window(controller: &ICoreWebView2Controller) -> Option<HWND> {
    let mut parent = HWND::default();
    unsafe { controller.ParentWindow(&mut parent) }.ok()?;
    let root = unsafe { GetAncestor(parent, GA_ROOT) };
    (!root.0.is_null()).then_some(root)
}

impl MenuDocument {
    fn same_logical_document(&self) -> bool {
        self.visibility.stamp() == Some(self.visibility_stamp)
            && self.source.get() == self.item
            && self.permit.matches_token(&self.token)
            && self.navigation.current_committed() == Some(self.committed)
            && self.navigation.matches_activity(self.activity)
    }

    fn same_visible_document(&self) -> bool {
        if !self.same_logical_document() || !self.presented.load(Ordering::Acquire) {
            return false;
        }
        let mut visible = windows::core::BOOL::default();
        let mut container = HWND::default();
        unsafe { self.controller.IsVisible(&mut visible) }.is_ok()
            && visible.as_bool()
            && unsafe { self.controller.ParentWindow(&mut container) }.is_ok()
            && !container.0.is_null()
            && unsafe { IsWindowVisible(container).as_bool() && !IsIconic(self.owner).as_bool() }
            && root_window(&self.controller) == Some(self.owner)
            // Check again after native calls that can re-enter the UI thread.
            && self.presented.load(Ordering::Acquire)
            && self.same_logical_document()
    }

    fn same_live_document(&self) -> bool {
        self.same_visible_document() && unsafe { GetForegroundWindow() == self.owner }
    }

    fn still_capturing(&self, began: Instant) -> bool {
        began.elapsed() <= CAPTURE_TTL && self.same_live_document()
    }
}

fn capture_size_allowed(width: u32, height: u32) -> bool {
    width > 0
        && height > 0
        && width <= MAX_EDGE
        && height <= MAX_EDGE
        && u64::from(width) * u64::from(height) <= MAX_PIXELS
}

fn full_size_allowed(width: u32, height: u32) -> bool {
    (1..=16_384).contains(&width) && (1..=65_535).contains(&height)
        && u64::from(width) * u64::from(height) <= 96_000_000
}

fn png_is_bounded(bytes: &[u8]) -> bool {
    checked_png(bytes, false)
}

fn checked_png(bytes: &[u8], full: bool) -> bool {
    if bytes.len() < 29 || bytes.len() > MAX_PNG || &bytes[..16] != b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"
    {
        return false;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().expect("checked PNG header"));
    let height = u32::from_be_bytes(bytes[20..24].try_into().expect("checked PNG header"));
    if full { full_size_allowed(width, height) } else { capture_size_allowed(width, height) }
}

fn viewport_bounds(controller: &ICoreWebView2Controller) -> Option<RECT> {
    let mut bounds = RECT::default();
    unsafe { controller.Bounds(&mut bounds) }.ok()?;
    let width = u32::try_from(bounds.right.checked_sub(bounds.left)?).ok()?;
    let height = u32::try_from(bounds.bottom.checked_sub(bounds.top)?).ok()?;
    capture_size_allowed(width, height).then_some(bounds)
}

fn crop_png(bytes: &[u8], area: region::Region) -> Option<Vec<u8>> {
    if !png_is_bounded(bytes)
        || area.left >= area.right
        || area.top >= area.bottom
        || area.right > area.viewport_width
        || area.bottom > area.viewport_height
    {
        return None;
    }
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: MAX_PIXELS as usize * 5,
    });
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut read = decoder.read_info().ok()?;
    let capacity = read.output_buffer_size()?;
    if capacity > MAX_PIXELS as usize * 4 {
        return None;
    }
    let mut decoded = vec![0; capacity];
    let frame = read.next_frame(&mut decoded).ok()?;
    if !capture_size_allowed(frame.width, frame.height)
        || frame.bit_depth != png::BitDepth::Eight
        || !matches!(
            frame.color_type,
            png::ColorType::Rgb
                | png::ColorType::Rgba
                | png::ColorType::Grayscale
                | png::ColorType::GrayscaleAlpha
        )
    {
        return None;
    }
    // Use the local viewport and PNG dimensions, not CSS/page coordinates.
    let down = |at: u32, source: u32, target: u32| {
        (u64::from(at) * u64::from(target) / u64::from(source)) as usize
    };
    let up = |at: u32, source: u32, target: u32| {
        (u64::from(at) * u64::from(target)).div_ceil(u64::from(source)) as usize
    };
    let left = down(area.left, area.viewport_width, frame.width);
    let top = down(area.top, area.viewport_height, frame.height);
    let right = up(area.right, area.viewport_width, frame.width);
    let bottom = up(area.bottom, area.viewport_height, frame.height);
    let samples = frame.color_type.samples();
    let width = right.checked_sub(left)?;
    let height = bottom.checked_sub(top)?;
    let mut crop = Vec::with_capacity(width.checked_mul(height)?.checked_mul(samples)?);
    for y in top..bottom {
        let line = y.checked_mul(frame.line_size)?;
        crop.extend_from_slice(decoded.get(line + left * samples..line + right * samples)?);
    }
    let mut out = Vec::new();
    {
        let mut writer = png::Encoder::new(&mut out, width as u32, height as u32);
        writer.set_color(frame.color_type);
        writer.set_depth(frame.bit_depth);
        writer.set_compression(png::Compression::Fast);
        let mut writer = writer.write_header().ok()?;
        writer.write_image_data(&crop).ok()?;
        writer.finish().ok()?;
    }
    png_is_bounded(&out).then_some(out)
}

struct CaptureRequest {
    command: serde_json::Value,
    bounds: Option<RECT>,
    region: Option<region::Region>,
}

impl CaptureRequest {
    fn same_view(&self, doc: &MenuDocument) -> bool {
        self.bounds
            .is_none_or(|expected| viewport_bounds(&doc.controller) == Some(expected))
    }
    fn viewport(bounds: RECT, region: Option<region::Region>) -> Self {
        Self {
            command: serde_json::json!({"format":"png","fromSurface":true}),
            bounds: Some(bounds),
            region,
        }
    }
}

fn approved_full_page_params(metrics: &str, viewport_px: f64) -> Option<serde_json::Value> {
    if metrics.len() > 16_384 {
        return None;
    }
    let reply = serde_json::from_str::<serde_json::Value>(metrics).ok()?;
    let area = reply.get("cssContentSize")?;
    let width = area.get("width")?.as_f64()?.ceil();
    let height = area.get("height")?.as_f64()?.ceil();
    let x = area.get("x")?.as_f64()?;
    let y = area.get("y")?.as_f64()?;
    if !(1.0..=1_000_000.0).contains(&width)
        || !(1.0..=1_000_000.0).contains(&height)
        || x.abs() > width || y.abs() > height
    {
        return None;
    }
    // Keep the browser's native resolution. Only full-page saves may exceed
    // the region decoder limits. Never allocate a decoded full-page bitmap.
    let density = reply.pointer("/cssVisualViewport/clientWidth")
        .and_then(|v| v.as_f64()).filter(|v| *v > 0.0)
        .map_or(1.0, |v| (viewport_px / v).clamp(0.25, 8.0));
    if !full_size_allowed((width * density).ceil() as u32, (height * density).ceil() as u32) {
        return None;
    }
    Some(serde_json::json!({
        "format": "png", "fromSurface": true, "captureBeyondViewport": true,
        "clip": {"x": x, "y": y, "width": width, "height": height, "scale": 1}
    }))
}

struct ClipboardGuard;
impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

struct ClipboardMemory(HGLOBAL);
impl Drop for ClipboardMemory {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            let _ = unsafe { GlobalFree(Some(self.0)) };
        }
    }
}

impl ClipboardMemory {
    fn new(size: usize, fill: impl FnOnce(&mut [u8])) -> Option<Self> {
        let mem = Self(unsafe { GlobalAlloc(GHND, size) }.ok()?);
        let dst = unsafe { GlobalLock(mem.0) }.cast::<u8>();
        if dst.is_null() {
            return None;
        }
        fill(unsafe { std::slice::from_raw_parts_mut(dst, size) });
        let _ = unsafe { GlobalUnlock(mem.0) };
        Some(mem)
    }

    fn publish(mut self, format: u32) -> Option<()> {
        unsafe { SetClipboardData(format, Some(HANDLE(self.0.0))) }.ok()?;
        self.0 = HGLOBAL::default(); // The clipboard owns the movable block now.
        Some(())
    }
}

fn clipboard_bitmap(bytes: &[u8]) -> Option<ClipboardMemory> {
    if !png_is_bounded(bytes) {
        return None;
    }
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    decoder.set_limits(png::Limits {
        bytes: MAX_PIXELS as usize * 5,
    });
    let mut reader = decoder.read_info().ok()?;
    let capacity = reader.output_buffer_size()?;
    if capacity > MAX_PIXELS as usize * 4 {
        return None;
    }
    let mut decoded = vec![0; capacity];
    let frame = reader.next_frame(&mut decoded).ok()?;
    if !capture_size_allowed(frame.width, frame.height)
        || frame.bit_depth != png::BitDepth::Eight
        || frame.color_type == png::ColorType::Indexed
    {
        return None;
    }
    let samples = frame.color_type.samples();
    let stride = (frame.width as usize * 3).next_multiple_of(4);
    let header_size = std::mem::size_of::<BITMAPINFOHEADER>();
    let image_size = stride * frame.height as usize;
    let header = BITMAPINFOHEADER {
        biSize: header_size as u32,
        biWidth: frame.width as i32,
        biHeight: frame.height as i32,
        biPlanes: 1,
        biBitCount: 24,
        biSizeImage: image_size as u32,
        ..Default::default()
    };
    ClipboardMemory::new(header_size + image_size, |bitmap| {
        // CF_DIB is a BITMAPINFOHEADER followed by padded, bottom-up BGR rows.
        let (info, pixels) = bitmap.split_at_mut(header_size);
        let header = unsafe {
            std::slice::from_raw_parts(std::ptr::from_ref(&header).cast::<u8>(), header_size)
        };
        info.copy_from_slice(header);
        let rows = decoded[..frame.buffer_size()].chunks_exact(frame.line_size);
        for (src, dst) in rows.rev().zip(pixels.chunks_exact_mut(stride)) {
            dst.fill(0);
            for (src, dst) in src.chunks_exact(samples).zip(dst.chunks_exact_mut(3)) {
                if samples < 3 {
                    dst.fill(src[0]);
                } else {
                    dst.copy_from_slice(&[src[2], src[1], src[0]]);
                }
            }
        }
    })
}

fn copy_png(owner: HWND, bytes: &[u8], authorized: impl Fn() -> bool) -> Option<()> {
    // CF_DIB is the standard Win32 clipboard format with value 8.
    const CF_DIB: u32 = 8;
    let format = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    let png = (format != 0)
        .then(|| ClipboardMemory::new(bytes.len(), |mem| mem.copy_from_slice(bytes)))
        .flatten();
    let bitmap = clipboard_bitmap(bytes);
    if png.is_none() && bitmap.is_none() {
        return None;
    }

    unsafe { OpenClipboard(Some(owner)) }.ok()?;
    let _guard = ClipboardGuard;
    if !authorized() {
        return None;
    }
    unsafe { EmptyClipboard() }.ok()?;
    let png_published = png.and_then(|memory| memory.publish(format));
    let bitmap_published = bitmap.and_then(|memory| memory.publish(CF_DIB));
    png_published.or(bitmap_published)
}

fn save_png(bytes: &[u8], authorized: impl Fn() -> bool) -> Option<()> {
    use std::os::windows::ffi::OsStringExt;
    let folder =
        unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) }.ok()?;
    if folder.is_null() {
        return None;
    }
    let path = std::path::PathBuf::from(std::ffi::OsString::from_wide(unsafe { folder.as_wide() }));
    unsafe { CoTaskMemFree(Some(folder.0.cast())) };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let file = path.join(format!("aether-screenshot-{stamp}.png"));
    if !authorized() {
        return None;
    }
    // A click never grants replacement of an existing file.
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(file)
        .ok()?;
    out.write_all(bytes).ok()
}

#[cfg(test)]
thread_local! {
    static PICKER_FIXTURE_SINK: RefCell<Option<Box<dyn Fn(bool,&[u8])>>> = RefCell::new(None);
}
fn capture(
    core: &ICoreWebView2,
    doc: MenuDocument,
    began: Instant,
    destination: SinkKind,
    request: CaptureRequest,
) {
    capture_checked(core, doc, began, destination, request, false);
}
fn capture_viewport_png(core: &ICoreWebView2, done: impl FnOnce(Vec<u8>) + 'static) {
    use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG;
    use windows::Win32::System::Com::{STREAM_SEEK_SET, STREAM_SEEK_END};
    let Some(stream) = (unsafe { windows::Win32::UI::Shell::SHCreateMemStream(None) }) else { return };
    let mut pending = Some((done, stream.clone()));
    let handler = webview2_com::CapturePreviewCompletedHandler::create(Box::new(move |result| {
        let Some((done, stream)) = pending.take() else { return Ok(()) };
        if result.is_err() { return Ok(()); }
        let mut size = 0u64;
        unsafe { stream.Seek(0, STREAM_SEEK_END, Some(&mut size))? };
        if size == 0 || size > MAX_PNG as u64 { return Ok(()); }
        let mut bytes = vec![0u8; size as usize];
        let mut read = 0;
        unsafe {
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            stream.Read(bytes.as_mut_ptr().cast(), size as u32, Some(&mut read)).ok()?;
        }
        if read == size as u32 { done(bytes); }
        Ok(())
    }));
    let _ = unsafe { core.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &stream, &handler) };
}

fn capture_checked(core: &ICoreWebView2, doc: MenuDocument, began: Instant, destination: SinkKind, request: CaptureRequest, full: bool) {
    if !doc.still_capturing(began) || !request.same_view(&doc) {
        return;
    }
    let params = request.command.to_string();
    let local = request.region.is_some();
    #[cfg(test)] eprintln!("local={local} {params}");
    let deliver = move |bytes: Vec<u8>| -> windows_core::Result<()> {
        if !doc.still_capturing(began) || !request.same_view(&doc) {
            return Ok(());
        }
            let bytes = match request.region {
                Some(region) => match crop_png(&bytes, region) {
                    Some(cropped) => cropped,
                    None => return Ok(()),
                },
                None => bytes,
            };
            if checked_png(&bytes, full) && doc.still_capturing(began) && request.same_view(&doc) {
                // Never enter the renderer with captured pixels. No save on copy
                // failure, and no fallback action on failed or stale admission.
                let authorized = || doc.still_capturing(began) && request.same_view(&doc);
                let copied = matches!(destination, SinkKind::Copy);
                #[cfg(test)]
                if PICKER_FIXTURE_SINK.with(|s| s.borrow().as_ref().map(|sink| sink(copied, &bytes)).is_some()) {
                    return Ok(());
                }
                let succeeded = match destination {
                    SinkKind::Copy => copy_png(doc.owner, &bytes, authorized).is_some(),
                    SinkKind::Save => save_png(&bytes, authorized).is_some(),
                };
                if succeeded && doc.same_live_document() {
                    region::show_capture_notice(&doc, copied);
                }
            }
        Ok(())
    };
    if local {
        capture_viewport_png(core, move |bytes| {
            let _ = deliver(bytes);
        });
        return;
    }
    let done = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
        move |hr, reply| {
            if hr.is_err() || reply.len() > MAX_CAPTURE_REPLY {
                return Ok(());
            }
            let Ok(reply) = serde_json::from_str::<serde_json::Value>(&reply) else {
                return Ok(());
            };
            let Some(encoded) = reply.get("data").and_then(|v| v.as_str()) else {
                return Ok(());
            };
            let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
                return Ok(());
            };
            deliver(bytes)
        },
    ));
    let _ = unsafe {
        core.CallDevToolsProtocolMethod(
            &HSTRING::from("Page.captureScreenshot"),
            &HSTRING::from(params),
            &done,
        )
    };
}

fn capture_region(doc: MenuDocument, bounds: RECT, area: region::Region, destination: SinkKind) {
    let began = Instant::now();
    if !doc.still_capturing(began) || viewport_bounds(&doc.controller) != Some(bounds) {
        return;
    }
    let Ok(core) = (unsafe { doc.controller.CoreWebView2() }) else {
        return;
    };
    capture(
        &core,
        doc,
        began,
        destination,
        CaptureRequest::viewport(bounds, Some(area)),
    );
}

// A native menu gesture opens one selector. Later selector buttons can use
// it once; an old view, a different active profile, or a foreign popup
// cannot drive normal scroll, request pixels, or choose an output sink.
#[derive(Clone, Copy)]
pub(super) struct PickerMetrics {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub document_width: f64,
    pub document_height: f64,
}

#[derive(Clone, Copy)]
pub(super) struct PickerArea {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

pub(super) enum PickerChoice {
    Copy(PickerArea),
    Save(PickerArea),
    Full,
    Visible,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PickerPhase {
    Virgin,
    Open,
    Closed,
}

fn parse_picker_metrics(reply: &str) -> Option<PickerMetrics> {
    const CEILING: f64 = 1_000_000.0;
    if reply.len() > 16_384 {
        return None;
    }
    let payload: serde_json::Value = serde_json::from_str(reply).ok()?;
    let view = payload.get("cssVisualViewport")?;
    let page = payload.get("cssContentSize")?;
    let metrics = PickerMetrics {
        x: view.get("pageX")?.as_f64()?,
        y: view.get("pageY")?.as_f64()?,
        width: view.get("clientWidth")?.as_f64()?,
        height: view.get("clientHeight")?.as_f64()?,
        document_width: page.get("width")?.as_f64()?,
        document_height: page.get("height")?.as_f64()?,
    };
    if page.get("x")?.as_f64()? != 0.0
        || page.get("y")?.as_f64()? != 0.0
        || ![metrics.x, metrics.y]
            .iter()
            .all(|v| (0.0..=CEILING).contains(v))
        || ![metrics.width, metrics.height]
            .iter()
            .all(|v| (1.0..=16_384.0).contains(v))
        || ![metrics.document_width, metrics.document_height]
            .iter()
            .all(|v| (1.0..=CEILING).contains(v))
    {
        return None;
    }
    Some(metrics)
}

fn picker_allowed(doc: &MenuDocument, picker: HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GW_OWNER, GetWindow};
    doc.picker.get() == PickerPhase::Open
        && !picker.0.is_null()
        && unsafe { GetWindow(picker, GW_OWNER) }.ok() == Some(doc.owner)
        && unsafe { GetForegroundWindow() == picker }
        && doc.same_visible_document()
        && unsafe { GetWindow(picker, GW_OWNER) }.ok() == Some(doc.owner)
        && unsafe { GetForegroundWindow() == picker }
}

type MetricsReply = Box<dyn FnOnce(Option<PickerMetrics>)>;

fn picker_metrics(doc: &MenuDocument, picker: HWND, done: MetricsReply) -> bool {
    if !picker_allowed(doc, picker) {
        return false;
    }
    let Ok(core) = (unsafe { doc.controller.CoreWebView2() }) else {
        return false;
    };
    let doc = doc.clone();
    let mut done = Some(done);
    let reply = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
        move |hr, value| {
            if let Some(done) = done.take() {
                done(if hr.is_ok() && picker_allowed(&doc, picker) {
                    parse_picker_metrics(&value)
                } else {
                    None
                });
            }
            Ok(())
        },
    ));
    unsafe { core.CallDevToolsProtocolMethod(w!("Page.getLayoutMetrics"), w!("{}"), &reply) }
        .is_ok()
}

fn picker_scroll(
    doc: &MenuDocument,
    picker: HWND,
    pointer: (f64, f64),
    delta: (f64, f64),
    done: Box<dyn FnOnce()>,
) -> bool {
    if !picker_allowed(doc, picker)
        || ![pointer.0, pointer.1]
            .iter()
            .all(|v| (0.0..=16_384.0).contains(v))
        || ![delta.0, delta.1].iter().all(|v| v.is_finite())
    {
        return false;
    }
    let Ok(core) = (unsafe { doc.controller.CoreWebView2() }) else {
        return false;
    };
    let target = doc.clone();
    let mut done = Some(done);
    let reply =
        webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |hr, _| {
            if hr.is_ok() && picker_allowed(&target, picker) {
                if let Some(done) = done.take() {
                    done();
                }
            }
            Ok(())
        }));
    let payload = HSTRING::from(
        serde_json::json!({
            "type":"mouseWheel","x":pointer.0,"y":pointer.1,
            "deltaX":delta.0.clamp(-240.0,240.0),"deltaY":delta.1.clamp(-240.0,240.0)
        })
        .to_string(),
    );
    if !picker_allowed(&doc, picker) {
        return false;
    }
    unsafe { core.CallDevToolsProtocolMethod(w!("Input.dispatchMouseEvent"), &payload, &reply) }
        .is_ok()
}

fn approved_picker_params(metrics: PickerMetrics, area: PickerArea) -> Option<serde_json::Value> {
    if ![area.left, area.top, area.width, area.height]
        .iter()
        .all(|v| v.is_finite())
        || area.left < 0.0
        || area.top < 0.0
        || area.width < 6.0
        || area.height < 6.0
    {
        return None;
    }
    let x = area.left.floor();
    let y = area.top.floor();
    let right = (area.left + area.width).ceil().min(metrics.document_width);
    let bottom = (area.top + area.height).ceil().min(metrics.document_height);
    let w = right - x;
    let h = bottom - y;
    if !(6.0..=f64::from(MAX_EDGE)).contains(&w)
        || !(6.0..=f64::from(MAX_EDGE)).contains(&h)
        || !capture_size_allowed(w as u32, h as u32)
        || area.left + area.width > metrics.document_width + 1.0
        || area.top + area.height > metrics.document_height + 1.0
    {
        return None;
    }
    Some(serde_json::json!({
        "format":"png","fromSurface":true,"captureBeyondViewport":true,
        "clip":{"x":x,"y":y,"width":w,"height":h,"scale":1}
    }))
}

// Avoid a compositor resize for an on-screen selection. Capture the same
// frame as Visible and crop its native pixels without changing page layout.
fn viewport_crop(metrics: PickerMetrics, area: PickerArea, bounds: RECT) -> Option<region::Region> {
    let left = area.left - metrics.x;
    let top = area.top - metrics.y;
    let right = left + area.width;
    let bottom = top + area.height;
    if left < 0.0 || top < 0.0 || right > metrics.width || bottom > metrics.height {
        return None;
    }
    let width = u32::try_from(bounds.right.checked_sub(bounds.left)?).ok()?;
    let height = u32::try_from(bounds.bottom.checked_sub(bounds.top)?).ok()?;
    let x = |v: f64| v * f64::from(width) / metrics.width;
    let y = |v: f64| v * f64::from(height) / metrics.height;
    Some(region::Region {
        left: x(left).floor() as u32,
        top: y(top).floor() as u32,
        right: (x(right).ceil() as u32).min(width),
        bottom: (y(bottom).ceil() as u32).min(height),
        viewport_width: width,
        viewport_height: height,
    })
}

fn start_interactive_picker(doc: MenuDocument) {
    if !doc.use_once.claim(Instant::now(), doc.same_live_document()) {
        return;
    }
    doc.picker.set(PickerPhase::Open);
    if region::select_interactive(doc.clone()).is_none() {
        doc.picker.set(PickerPhase::Closed);
    }
}

fn resolve_picker(doc: MenuDocument, choice: PickerChoice) {
    let began = Instant::now();
    if doc.picker.replace(PickerPhase::Closed) != PickerPhase::Open || !doc.still_capturing(began) {
        return;
    }
    let Some(bounds) = viewport_bounds(&doc.controller) else {
        return;
    };
    let Ok(core) = (unsafe { doc.controller.CoreWebView2() }) else {
        return;
    };
    let (destination, region) = match choice {
        PickerChoice::Visible => {
            capture(
                &core,
                doc,
                began,
                SinkKind::Save,
                CaptureRequest::viewport(bounds, None),
            );
            return;
        }
        PickerChoice::Full => (SinkKind::Save, None),
        PickerChoice::Copy(area) => (SinkKind::Copy, Some(area)),
        PickerChoice::Save(area) => (SinkKind::Save, Some(area)),
    };
    let reply_core = core.clone();
    let reply = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
        move |hr, value| {
            if hr.is_ok()
                && doc.still_capturing(began)
                && viewport_bounds(&doc.controller) == Some(bounds)
            {
                let request = match region {
                    Some(area) => parse_picker_metrics(&value).and_then(|metrics| {
                        let command = approved_picker_params(metrics, area)?;
                        Some(match viewport_crop(metrics, area, bounds) {
                            Some(crop) => CaptureRequest::viewport(bounds, Some(crop)),
                            None => CaptureRequest { command, bounds: Some(bounds), region: None },
                        })
                    }),
                    None => approved_full_page_params(&value, f64::from(bounds.right - bounds.left))
                        .map(|command| CaptureRequest { command, bounds: Some(bounds), region: None }),
                };
                if let Some(request) = request {
                    capture_checked(&reply_core, doc.clone(), began, destination, request, region.is_none());
                }
            }
            Ok(())
        },
    ));
    let _ =
        unsafe { core.CallDevToolsProtocolMethod(w!("Page.getLayoutMetrics"), w!("{}"), &reply) };
}
fn selected_text(raw: PWSTR) -> Option<String> {
    if raw.is_null() {
        return None;
    }
    let length = (0..=4096).find(|offset| unsafe { *raw.0.add(*offset) == 0 });
    let value = length.and_then(|length| {
        String::from_utf16(unsafe { std::slice::from_raw_parts(raw.0, length) }).ok()
    });
    unsafe { CoTaskMemFree(Some(raw.0.cast())) };
    value
}

pub(super) fn inject_custom_items(
    source: &Rc<Cell<ItemId>>,
    permit: &EventPermit,
    sink: &Sink,
    navigation: &NavigationEpochTracker,
    presented: &Arc<AtomicBool>,
    visibility: &Rc<CaptureVisibility>,
    controller: &ICoreWebView2Controller,
    args: &ICoreWebView2ContextMenuRequestedEventArgs,
) -> bool {
    let (Some(token), Some(committed), Some(activity), Some(owner), Some(visibility_stamp)) = (
        permit.active_token(),
        navigation.current_committed(),
        navigation.activity_snapshot(),
        root_window(controller),
        visibility.stamp(),
    ) else {
        return false;
    };
    let doc = MenuDocument {
        source: source.clone(),
        item: source.get(),
        permit: permit.clone(),
        token,
        navigation: navigation.clone(),
        committed,
        activity,
        presented: presented.clone(),
        visibility: visibility.clone(),
        visibility_stamp,
        controller: controller.clone(),
        owner,
        use_once: Rc::new(MenuUse::new()),
        picker: Rc::new(Cell::new(PickerPhase::Virgin)),
    };
    if !doc.same_live_document() {
        return false;
    }
    let Ok(core) = (unsafe { controller.CoreWebView2() }) else {
        return false;
    };
    let Ok(core2) = core.cast::<ICoreWebView2_2>() else {
        return false;
    };
    let Ok(env) = (unsafe { core2.Environment() }) else {
        return false;
    };
    let Ok(env) = env.cast::<ICoreWebView2Environment9>() else {
        return false;
    };
    let Ok(items) = (unsafe { args.MenuItems() }) else {
        return false;
    };

    let mut next = 0;
    if let Ok(target) = unsafe { args.ContextMenuTarget() } {
        let mut has_selection = windows::core::BOOL(0);
        if unsafe { target.HasSelection(&mut has_selection) }.is_ok() && has_selection.as_bool() {
            let mut text = PWSTR::null();
            if unsafe { target.SelectionText(&mut text) }.is_ok() {
                let text = selected_text(text);
                if let Some(query) = text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    let sample: String = query.chars().take(28).collect();
                    let label = if query.chars().nth(28).is_some() {
                        format!("Web'de ara: \"{sample}…\"")
                    } else {
                        format!("Web'de ara: \"{sample}\"")
                    };
                    if let Ok(item) = unsafe {
                        env.CreateContextMenuItem(
                            &HSTRING::from(label),
                            None,
                            COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
                        )
                    } {
                        let command = format!("context.search={query}");
                        let target = doc.clone();
                        let sink = sink.clone();
                        let mut handler_token = 0;
                        let handler = webview2_com::CustomItemSelectedEventHandler::create(
                            Box::new(move |_sender: Option<ICoreWebView2ContextMenuItem>, _| {
                                if target
                                    .use_once
                                    .claim(Instant::now(), target.same_live_document())
                                {
                                    target.permit.emit(
                                        &sink,
                                        EngineEvent::ShortcutPressed {
                                            item: target.item,
                                            command: command.clone(),
                                        },
                                    );
                                }
                                Ok(())
                            }),
                        );
                        if unsafe { item.add_CustomItemSelected(&handler, &mut handler_token) }
                            .is_ok()
                            && unsafe { items.InsertValueAtIndex(next, &item) }.is_ok()
                        {
                            next += 1;
                        }
                    }
                }
            }
        }
    }

    // The original camera opens the picker directly. Both the compact
    // and contextual native menu dispatch this same opaque command ID.
    let Ok(shot) = (unsafe {
        env.CreateContextMenuItem(
            w!("Ekran görüntüsü al"),
            None,
            COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
        )
    }) else {
        return false;
    };
    let mut token = 0;
    let target = doc.clone();
    let handler = webview2_com::CustomItemSelectedEventHandler::create(Box::new(
        move |_sender: Option<ICoreWebView2ContextMenuItem>, _| {
            start_interactive_picker(target.clone());
            Ok(())
        },
    ));
    unsafe { shot.add_CustomItemSelected(&handler, &mut token) }.is_ok()
        && unsafe { items.InsertValueAtIndex(next, &shot) }.is_ok()
        && compact_menu::open(&doc, args, &shot)
}

#[cfg(test)]
mod tests {

    #[test]
    #[ignore = "explicit foreground approval required: temporary app-owned Windows fixture"]
    fn foreground_original_picker_capture_fixture() {
        use std::time::Duration;
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
        use windows::Win32::UI::WindowsAndMessaging::*;
        use wry::{WebViewBuilderExtWindows, WebViewExtWindows};

        // Same interactive desktop and shell session, or don't create a window.
        #[link(name="user32")]
        unsafe extern "system" {
            fn GetThreadDesktop(tid:u32)->isize;
            fn OpenInputDesktop(flags:u32,inherit:i32,access:u32)->isize;
            fn GetUserObjectInformationW(object:isize,index:i32,info:*mut u16,len:u32,needed:*mut u32)->i32;
            fn CloseDesktop(desktop:isize)->i32;
        }
        #[link(name="kernel32")]
        unsafe extern "system" {fn ProcessIdToSessionId(pid:u32, session:*mut u32)->i32;fn GetCurrentThreadId()->u32;}
        fn desktop_name(handle:isize)->Option<String> {
            let mut w=[0u16;128];let mut n=0;
            if handle==0 || unsafe{GetUserObjectInformationW(handle,2,w.as_mut_ptr(),256,&mut n)}==0{return None;}
            let end=w.iter().position(|c|*c==0)?;
            Some(String::from_utf16_lossy(&w[..end]))
        }
        use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
        let shell=unsafe{GetShellWindow()};
        let mut shell_pid=0; let mut session=0;let mut shell_session=0;
        let _=unsafe{GetWindowThreadProcessId(shell,Some(&mut shell_pid))};
        let input=unsafe{OpenInputDesktop(0,0,1)}; // DESKTOP_READOBJECTS, no switch or input rights
        let current=desktop_name(unsafe{GetThreadDesktop(GetCurrentThreadId())});
        let input_name=desktop_name(input);if input!=0 {let _=unsafe{CloseDesktop(input)};}
        let same_session=unsafe{ProcessIdToSessionId(std::process::id(),&mut session)!=0 &&
            ProcessIdToSessionId(shell_pid,&mut shell_session)!=0 && session!=0 && session==shell_session};
        assert!(same_session && current.is_some() && current==input_name && !shell.0.is_null(),
            "FIXTURE PRECHECK REFUSED: shell={shell_pid} session={session}/{shell_session} desktop={current:?}/{input_name:?}; created no window");
        let monitor=unsafe{MonitorFromWindow(shell,MONITOR_DEFAULTTOPRIMARY)};
        let mut info=MONITORINFO{cbSize:std::mem::size_of::<MONITORINFO>() as u32,..Default::default()};
        assert!(unsafe{GetMonitorInfoW(monitor,&mut info)}.as_bool(),"fixture monitor lookup");
        let work=info.rcWork;
        let x=work.left+(work.right-work.left-760).max(0)/2;
        let y=work.top+(work.bottom-work.top-510).max(0)/2;

        struct Owned(HWND);
        impl Drop for Owned {
            fn drop(&mut self) { unsafe { let _=DestroyWindow(self.0);  } }
        }
        impl raw_window_handle::HasWindowHandle for Owned {
            fn window_handle(&self) -> Result<raw_window_handle::WindowHandle<'_>,raw_window_handle::HandleError> {
                use raw_window_handle::{HandleError,RawWindowHandle,Win32WindowHandle,WindowHandle};
                let h=std::num::NonZeroIsize::new(self.0.0 as isize).ok_or(HandleError::Unavailable)?;
                Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(h))) })
            }
        }
        fn until(stage: &str, mut ready: impl FnMut()->bool) {
            let end=Instant::now()+Duration::from_secs(5);
            while !ready() {
                assert!(Instant::now()<end,"timed out: {stage}");
                unsafe { let mut msg=MSG::default(); while PeekMessageW(&mut msg,None,0,0,PM_REMOVE).as_bool() {
                        let _=TranslateMessage(&msg); DispatchMessageW(&msg);
                    }
                    let _=MsgWaitForMultipleObjectsEx(None,16,QS_ALLINPUT,MWMO_INPUTAVAILABLE);
                }
            }
        }
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().unwrap();
        {

            let host=Owned(unsafe { CreateWindowExW(WS_EX_APPWINDOW,w!("STATIC"),w!("Aether — Geçici Sağ Tık Testi"),
                WS_OVERLAPPEDWINDOW, x,y,760,510,None,None,None,None) }.unwrap());
            let tmp=tempfile::Builder::new().prefix("aether-picker-original-fixture-").tempdir().unwrap();
            let mut context=wry::WebContext::new(Some(tmp.path().join("profile")));
            let loaded=Rc::new(Cell::new(false)); let got=loaded.clone();
            let doc_slot=Rc::new(RefCell::new(None::<MenuDocument>));let menu_doc=doc_slot.clone();
            let view=wry::WebViewBuilder::new_with_web_context(&mut context).with_incognito(true)
                .with_focused(false)
                .with_bounds(wry::Rect {position:wry::dpi::PhysicalPosition::new(0,0).into(),size:wry::dpi::PhysicalSize::new(720,450).into()})
                .with_html("<!doctype html><meta charset=utf-8><style>html,body{margin:0}body{height:12000px;background:linear-gradient(#35a4bc 99%,#ff00ff 99%)}h1{margin:0;padding:35px;color:#231755;background:#ffcf27}</style><h1>Aether — Geçici Sağ Tık Testi</h1><p>Known repeatable pixels only.</p><button style='margin:10px 34px;padding:12px 22px' onclick='if(event.isTrusted)document.body.dataset.started=1'>TESTİ BAŞLAT</button>")
                .with_navigation_event_handler(move |e| { if e.phase==wry::NavigationEventPhase::Finished { got.set(true); } })
                .with_default_context_menus(true)
                .with_native_context_menu_handler(move |controller,args| {
                    let Some(doc)=menu_doc.borrow().clone() else{return false;};
                    let sink=Sink::new(Arc::new(|_|{}));
                    super::super::filter_windows_context_menu(&doc.source,&doc.permit,&sink,&doc.navigation,&doc.presented,&doc.visibility,controller,args)
                })
                .build_as_child(&host).unwrap();
            until("synthetic local page loaded",||loaded.get());
            unsafe { let _=ShowWindow(host.0,SW_SHOWNOACTIVATE); }
            let mut title=[0u16;100]; let len=unsafe{GetWindowTextW(host.0,&mut title)};
            assert_eq!(String::from_utf16_lossy(&title[..len as usize]),"Aether — Geçici Sağ Tık Testi");
            assert!(unsafe{IsWindowVisible(host.0)}.as_bool() && !unsafe{IsIconic(host.0)}.as_bool());
            let mut rect=RECT::default();unsafe{GetWindowRect(host.0,&mut rect)}.unwrap();
            let ex=unsafe{GetWindowLongPtrW(host.0,GWL_EXSTYLE)} as u32;
            assert!(ex & WS_EX_APPWINDOW.0 !=0 && ex & WS_EX_TOOLWINDOW.0 ==0);
            assert!(unsafe{GetWindow(host.0,GW_OWNER)}.is_err());
            eprintln!("FIXTURE SHELL CANDIDATE pid={} session={session} desktop={current:?} monitor={monitor:?} rect={rect:?} APPWINDOW=true owner=false minimized=false",std::process::id());
            let ready=Rc::new(Cell::new(false)); let got=ready.clone();
            let cb=webview2_com::ExecuteScriptCompletedHandler::create(Box::new(move |hr,s| {
                got.set(hr.is_ok()&&s=="true"); Ok(())
            }));
            unsafe{view.webview().ExecuteScript(w!("Array.from(document.querySelectorAll('button')).some(b=>b.textContent==='TESTİ BAŞLAT'&&b.getBoundingClientRect().width>50)"),&cb)}.unwrap();
            until("visible manual click button",||ready.get());
            eprintln!("FIXTURE MANUAL READY: Aether — Geçici Sağ Tık Testi | TESTİ BAŞLAT | waiting 150s");
            let end=Instant::now()+Duration::from_secs(150);
            let mut clicked=false;
            while Instant::now()<end {
                let ack=Rc::new(Cell::new(None));let got=ack.clone();
                let cb=webview2_com::ExecuteScriptCompletedHandler::create(Box::new(move |hr,s| {
                    got.set(Some(hr.is_ok()&&s=="true")); Ok(())
                }));
                unsafe{view.webview().ExecuteScript(w!("document.body.dataset.started==='1'"),&cb)}.unwrap();
                until("manual input readback",||ack.get().is_some());
                if ack.get()==Some(true)&&unsafe{GetForegroundWindow()}==host.0 {clicked=true;break;}
                std::thread::sleep(Duration::from_millis(180));
            }
            assert!(clicked,"FIXTURE MANUAL TIMEOUT; no picker or capture invoked");
            eprintln!("FIXTURE MANUAL CLICK VERIFIED");
            let item=ItemId::generate();
            let token=Arc::new(AtomicBool::new(true));
            let nav=NavigationEpochTracker::new();
            let url="about:blank";
            nav.begin(url).expect("fixture navigation");
            for phase in [wry::NavigationEventPhase::Started,wry::NavigationEventPhase::Committed] {
                nav.observe_navigation(&wry::NavigationEvent{id:wry::NavigationId::from_raw(1),phase,url:url.to_owned()});
            }
            let vis=Rc::new(CaptureVisibility::default()); vis.set(true);
            let document=MenuDocument{source:Rc::new(Cell::new(item)),item,permit:EventPermit::bound(&token),
                token,navigation:nav.clone(),committed:nav.current_committed().unwrap(),activity:nav.activity_snapshot().unwrap(),
                presented:Arc::new(AtomicBool::new(true)),visibility:vis.clone(),visibility_stamp:vis.stamp().unwrap(),
                controller:view.controller(),owner:host.0,use_once:Rc::new(MenuUse::new()),
                picker:Rc::new(Cell::new(PickerPhase::Virgin))};
            assert!(document.same_live_document(),"synthetic source focus/geometry");
            fn event(hwnd:HWND,msg:u32,p:(i32,i32),keys:usize) {
                assert_eq!(unsafe {GetForegroundWindow()},hwnd);
                let xy=((p.1 as u16 as u32)<<16)|(p.0 as u16 as u32);
                unsafe { let _=SendMessageW(hwnd,msg,Some(WPARAM(keys)),Some(LPARAM(xy as isize))); }
            }
            let output=Rc::new(RefCell::new(Vec::<(bool,usize,Vec<u8>)>::new()));
            let received=output.clone();
            PICKER_FIXTURE_SINK.with(|s| *s.borrow_mut()=Some(Box::new(move |copy,bytes| received.borrow_mut().push((copy,bytes.len(),bytes.to_vec())))));
            struct Clear;
            impl Drop for Clear { fn drop(&mut self) { PICKER_FIXTURE_SINK.with(|s| s.borrow_mut().take()); } }
            let _clear=Clear;
            let read_page = |script: &str| {
                let result = Rc::new(RefCell::new(None));
                let response = result.clone();
                let cb = webview2_com::ExecuteScriptCompletedHandler::create(Box::new(move |hr, v| {
                    hr?;
                    response.replace(Some(v));
                    Ok(())
                }));
                unsafe { view.webview().ExecuteScript(&HSTRING::from(script), &cb) }.unwrap();
                until("read page viewport", || result.borrow().is_some());
                result.take().unwrap()
            };
            for (n,button) in ["visible","full","save","copy","cancel"].into_iter().enumerate() {
                let mut doc=document.clone();
                doc.use_once=Rc::new(MenuUse::new());
                doc.picker=Rc::new(Cell::new(PickerPhase::Virgin));
                if n<=1 {
                    *doc_slot.borrow_mut()=Some(doc.clone());
                    for kind in ["mousePressed","mouseReleased"] {
                        let sent=Rc::new(Cell::new(false));let ack=sent.clone();
                        let cb=webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |hr,_|{hr?;ack.set(true);Ok(())}));
                        let data=HSTRING::from(serde_json::json!({"type":kind,"x":410,"y":210,"button":"right","clickCount":1}).to_string());
                        unsafe{view.webview().CallDevToolsProtocolMethod(w!("Input.dispatchMouseEvent"),&data,&cb)}.unwrap();
                        until("owned source context request",||sent.get());
                    }
                    until("actual compact menu Camera click",||compact_menu::fixture_camera(host.0));
                    eprintln!("CAMERA selected through native mouse input and command deferral");
                } else { start_interactive_picker(doc.clone()); }
                until("trusted picker opens and projects geometry",||region::fixture_picker("full").is_some_and(|(w,_)| unsafe{GetForegroundWindow()}==w));
                let (window,_)=region::fixture_picker("full").unwrap();
                if n==3 {
                    let mut wheel_sent=false;
                    let mut y=0.0;
                    let until_at=Instant::now()+Duration::from_secs(3);
                    while y<=0.0 && Instant::now()<until_at {
                        if !wheel_sent { wheel_sent=true; event(window,WM_MOUSEWHEEL,(300,220),(((-120_i16) as u16 as u32)<<16) as usize); }
                        let changed=Rc::new(Cell::new(None));let got=changed.clone();
                        let cb=webview2_com::ExecuteScriptCompletedHandler::create(Box::new(move |hr,v| {
                            got.set(Some(if hr.is_ok(){v.parse::<f64>().unwrap_or_default()}else{0.0}));
                            Ok(())
                        }));
                        unsafe {view.webview().ExecuteScript(w!("window.scrollY"),&cb)}.unwrap();
                        until("owned wheel document readback",||changed.get().is_some());
                        y=changed.get().unwrap_or_default();
                    }
                    until("picker scroll metrics settled",||region::fixture_scroll_ready(window,y));
                    assert!(y>0.0,"native wheel did not scroll owned source");
                    eprintln!("Actual synthetic source scrollY={y}");
                }
                if n==2||n==3 {
                    // Exercises actual native input handling and capture ownership on only this HWND.
                    event(window,WM_LBUTTONDOWN,(90,125),1);
                    event(window,WM_MOUSEMOVE,(340,265),1);
                    event(window,WM_LBUTTONUP,(340,265),0);
                    until("selection exposes area actions",||region::fixture_picker("again").is_some());
                    if n==2 {
                        let (_,point)=region::fixture_picker("again").unwrap();
                        event(window,WM_LBUTTONDOWN,point,1);event(window,WM_LBUTTONUP,point,0);
                        until("reselect removes native area buttons",||region::fixture_picker("again").is_none()&&region::fixture_picker("full").is_some());
                        event(window,WM_LBUTTONDOWN,(125,135),1);event(window,WM_MOUSEMOVE,(400,310),1);
                        event(window,WM_LBUTTONUP,(400,310),0);
                        until("replacement selection",||region::fixture_picker("save").is_some());
                    }
                }
                if n==4 {
                    event(window,WM_KEYDOWN,(0,0),27);
                    until("Esc closes without output",||doc.picker.get()==PickerPhase::Closed || region::fixture_picker("full").is_none());
                } else {
                    if n >= 2 {
                        read_page("window.sizes=[[innerWidth,innerHeight]];window.resizeCount=0;window.beforeY=scrollY;window.onresize=()=>{window.sizes.push([innerWidth,innerHeight]);window.resizeCount++}");
                    }
                    let (_,point)=region::fixture_picker(button).unwrap();
                    event(window,WM_LBUTTONDOWN,point,1);event(window,WM_LBUTTONUP,point,0);
                    until(button,||output.borrow().len()==n+1);
                    if n >= 2 {
                        eprintln!("viewport {}",read_page("window.sizes"));
                        assert_eq!(read_page("[window.resizeCount,scrollY===window.beforeY]"), "[0,true]");
                        eprintln!("{button}: no resize and no scroll movement");
                    }
                    let outputs=output.borrow();
                    let (copy,len,bytes)=&outputs[n];
                    assert_eq!(*copy,button=="copy");
                    assert!(checked_png(bytes,n==1));
                    let mut png=png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
                    let mut pixels=vec![0;png.output_buffer_size().unwrap()];
                    let info=png.next_frame(&mut pixels).unwrap();
                    if n<2 {
                        assert!(info.width>=700);
                        assert!(info.height>=400);
                        if n==1 {assert_eq!(info.height,12000);assert!(pixels[..info.buffer_size()].chunks_exact(info.buffer_size() / (info.width * info.height) as usize).any(|p|p[0]>240 && p[1]<10 && p[2]>240));}
                    } else {
                        assert!((200..=350).contains(&info.width));
                        assert!((100..=220).contains(&info.height));
                    }
                    assert!(pixels[..info.buffer_size()].chunks_exact(match info.color_type {
                        png::ColorType::Rgb=>3,png::ColorType::Rgba=>4,_=>panic!("unexpected PNG color format"),
                    }).any(|p|p[..3]==[0x35,0xa4,0xbc]),"synthetic fill color absent");
                    std::fs::write(tmp.path().join(format!("{button}.png")),bytes).unwrap();
                    eprintln!("Owned capture {button}: {len} PNG bytes, exact synthetic source; test mock sink only");
                }
            }
            assert_eq!(output.borrow().len(),4);
        }
        unsafe {CoUninitialize()};
    }

    use super::*;

    #[test]
    fn native_screenshot_menu_authority_is_single_use_and_time_bounded() {
        let opened = Instant::now();
        let menu = MenuUse {
            opened,
            used: Cell::new(false),
        };
        assert!(!menu.claim(opened, false));
        assert!(!menu.claim(opened, true));
        let fresh = MenuUse {
            opened,
            used: Cell::new(false),
        };
        assert!(fresh.claim(opened, true));
        assert!(!fresh.claim(opened, true));
        let expired = MenuUse {
            opened,
            used: Cell::new(false),
        };
        assert!(!expired.claim(opened + MENU_TTL + Duration::from_millis(1), true));
    }

    #[test]
    fn native_screenshot_page_metrics_are_bounded_display_geometry() {
        let command = approved_full_page_params(
            r#"{"cssContentSize":{"x":0,"y":0,"width":900,"height":2400}}"#, 900.0,
        )
        .unwrap();
        assert_eq!(command["clip"]["height"], 2400.0);
        assert_eq!(command["captureBeyondViewport"], true);
        assert!(!capture_size_allowed(8192, 8192));
        let tall = approved_full_page_params(
            r#"{"cssContentSize":{"x":0,"y":0,"width":1440,"height":30000},"cssVisualViewport":{"clientWidth":1440}}"#, 1800.0
        ).unwrap();
        assert_eq!(tall["clip"]["height"], 30000.0);
        let scale = tall["clip"]["scale"].as_f64().unwrap();
        assert_eq!(scale, 1.0);
        assert!(!full_size_allowed(2160, 45000));
        assert!(approved_full_page_params("{}", 900.0).is_none());
    }

    #[test]
    fn native_screenshot_long_selection_keeps_absolute_document_coordinates() {
        let viewport = parse_picker_metrics(
            r#"{"cssVisualViewport":{"pageX":0,"pageY":900,"clientWidth":1200,"clientHeight":700},"cssContentSize":{"x":0,"y":0,"width":1200,"height":4200}}"#,
        )
        .unwrap();
        let area = PickerArea {
            left: 100.0,
            top: 400.0,
            width: 700.0,
            height: 1800.0,
        };
        let bounds = RECT { left: 20, top: 50, right: 1820, bottom: 1100 };
        assert!(viewport_crop(viewport, area, bounds).is_none());
        let local = PickerArea { top: 1000.0, height: 200.0, ..area };
        let crop = viewport_crop(viewport, local, bounds).unwrap();
        assert_eq!((crop.left, crop.top, crop.right, crop.bottom), (150,150,1200,450));
        let request = CaptureRequest::viewport(bounds, Some(crop));
        assert!(request.command.get("clip").is_none());
        assert!(request.command.get("captureBeyondViewport").is_none());
        let command = approved_picker_params(viewport, area).unwrap();
        assert_eq!(command["captureBeyondViewport"], true);
        assert_eq!(command["clip"]["x"], 100.0);
        assert_eq!(command["clip"]["y"], 400.0);
        assert_eq!(command["clip"]["height"], 1800.0);
        assert!(
            approved_picker_params(
                viewport,
                PickerArea {
                    height: 4200.0,
                    ..area
                },
            )
            .is_none()
        );
    }

    #[test]
    fn native_screenshot_checks_bounded_png_header_before_local_delivery() {
        let mut header = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        header.extend_from_slice(&320u32.to_be_bytes());
        header.extend_from_slice(&200u32.to_be_bytes());
        header.extend_from_slice(&[8, 6, 0, 0, 0]);
        assert!(png_is_bounded(&header));
        assert!(!png_is_bounded(&header[..16]));
    }

    #[test]
    fn native_screenshot_clipboard_bitmap_uses_padded_bottom_up_bgr_rows() {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 1, 2);
            encoder.set_color(png::ColorType::Rgb);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[11, 22, 33, 44, 55, 66]).unwrap();
            writer.finish().unwrap();
        }
        assert!(clipboard_bitmap(&bytes[..16]).is_none());
        let bitmap = clipboard_bitmap(&bytes).unwrap();
        let address = unsafe { GlobalLock(bitmap.0) }.cast::<BITMAPINFOHEADER>();
        assert!(!address.is_null());
        let header = unsafe { address.read() };
        let pixels = unsafe { address.add(1).cast::<[u8; 8]>().read() };
        let _ = unsafe { GlobalUnlock(bitmap.0) };
        assert_eq!(
            (header.biWidth, header.biHeight, header.biBitCount),
            (1, 2, 24)
        );
        assert_eq!(pixels, [66, 55, 44, 0, 33, 22, 11, 0]);
    }

    #[test]
    fn native_screenshot_region_crops_actual_pixels_and_handles_device_scaling() {
        let mut bytes = Vec::new();
        let original: Vec<u8> = (0..48).collect();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 4, 4);
            encoder.set_color(png::ColorType::Rgb);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&original).unwrap();
            writer.finish().unwrap();
        }
        let area = region::Region {
            left: 1,
            top: 0,
            right: 2,
            bottom: 1,
            viewport_width: 2,
            viewport_height: 2,
        };
        let output = crop_png(&bytes, area).unwrap();
        let mut decoder = png::Decoder::new(std::io::Cursor::new(output))
            .read_info()
            .unwrap();
        let mut data = vec![0; decoder.output_buffer_size().unwrap()];
        let image = decoder.next_frame(&mut data).unwrap();
        assert_eq!((image.width, image.height), (2, 2));
        assert_eq!(data, [6, 7, 8, 9, 10, 11, 18, 19, 20, 21, 22, 23]);
    }
}
