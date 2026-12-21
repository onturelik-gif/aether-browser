//! Browser-owned Windows screenshot commands, admitted only by a native menu.
use std::cell::Cell;
use std::io::Write;
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

use base64::Engine as _;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2ContextMenuItem, ICoreWebView2ContextMenuRequestedEventArgs,
    ICoreWebView2Controller, ICoreWebView2Environment9, ICoreWebView2_2,
    COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND, COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SUBMENU,
};
use windows::core::{w, Interface, HSTRING, PWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, RECT};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetForegroundWindow, IsIconic, IsWindowVisible, GA_ROOT,
};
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

#[derive(Clone, Copy)]
enum CaptureArea {
    Visible,
    FullPage,
    Region,
}

const CAPTURE_MENU_OPTIONS: [(&str, CaptureArea, SinkKind); 6] = [
    (
        "Alan seç ve panoya kopyala",
        CaptureArea::Region,
        SinkKind::Copy,
    ),
    ("Alan seç ve kaydet", CaptureArea::Region, SinkKind::Save),
    (
        "Görünen alanı panoya kopyala",
        CaptureArea::Visible,
        SinkKind::Copy,
    ),
    ("Görünen alanı kaydet", CaptureArea::Visible, SinkKind::Save),
    (
        "Tam sayfayı panoya kopyala",
        CaptureArea::FullPage,
        SinkKind::Copy,
    ),
    ("Tam sayfayı kaydet", CaptureArea::FullPage, SinkKind::Save),
];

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

fn png_is_bounded(bytes: &[u8]) -> bool {
    if bytes.len() < 29 || bytes.len() > MAX_PNG || &bytes[..16] != b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"
    {
        return false;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().expect("checked PNG header"));
    let height = u32::from_be_bytes(bytes[20..24].try_into().expect("checked PNG header"));
    capture_size_allowed(width, height)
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

fn approved_full_page_params(metrics: &str) -> Option<serde_json::Value> {
    if metrics.len() > 16_384 {
        return None;
    }
    let reply = serde_json::from_str::<serde_json::Value>(metrics).ok()?;
    let area = reply.get("cssContentSize")?;
    // Compositor metrics supply dimensions, never the destination or command.
    let width = area.get("width")?.as_f64()?.ceil();
    let height = area.get("height")?.as_f64()?.ceil();
    if area.get("x")?.as_f64()? != 0.0
        || area.get("y")?.as_f64()? != 0.0
        || !(1.0..=f64::from(MAX_EDGE)).contains(&width)
        || !(1.0..=f64::from(MAX_EDGE)).contains(&height)
        || !capture_size_allowed(width as u32, height as u32)
    {
        return None;
    }
    Some(serde_json::json!({
        "format": "png", "fromSurface": true, "captureBeyondViewport": true,
        "clip": {"x": 0, "y": 0, "width": width, "height": height, "scale": 1}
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
        if !self.0 .0.is_null() {
            let _ = unsafe { GlobalFree(Some(self.0)) };
        }
    }
}

fn copy_png(owner: HWND, bytes: &[u8], authorized: impl Fn() -> bool) -> Option<()> {
    let format = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    if format == 0 {
        return None;
    }
    let mut mem = ClipboardMemory(unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }.ok()?);
    let dst = unsafe { GlobalLock(mem.0) }.cast::<u8>();
    if dst.is_null() {
        return None;
    }
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len()) };
    let _ = unsafe { GlobalUnlock(mem.0) };

    unsafe { OpenClipboard(Some(owner)) }.ok()?;
    let _guard = ClipboardGuard;
    if !authorized() {
        return None;
    }
    unsafe { EmptyClipboard() }.ok()?;
    unsafe { SetClipboardData(format, Some(HANDLE(mem.0 .0))) }.ok()?;
    mem.0 = HGLOBAL::default(); // Clipboard owns this movable block now.
    Some(())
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

fn capture(
    core: &ICoreWebView2,
    doc: MenuDocument,
    began: Instant,
    destination: SinkKind,
    request: CaptureRequest,
) {
    if !doc.still_capturing(began) || !request.same_view(&doc) {
        return;
    }
    let params = request.command.to_string();
    let done = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
        move |hr, reply| {
            if hr.is_err()
                || !doc.still_capturing(began)
                || !request.same_view(&doc)
                || reply.len() > MAX_CAPTURE_REPLY
            {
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
            let bytes = match request.region {
                Some(region) => match crop_png(&bytes, region) {
                    Some(cropped) => cropped,
                    None => return Ok(()),
                },
                None => bytes,
            };
            if png_is_bounded(&bytes) && doc.still_capturing(began) && request.same_view(&doc) {
                // Never enter the renderer with captured pixels. No save on copy
                // failure, and no fallback action on failed or stale admission.
                let authorized = || doc.still_capturing(began) && request.same_view(&doc);
                match destination {
                    SinkKind::Copy => {
                        let _ = copy_png(doc.owner, &bytes, authorized);
                    }
                    SinkKind::Save => {
                        let _ = save_png(&bytes, authorized);
                    }
                }
            }
            Ok(())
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

fn selected(doc: MenuDocument, area: CaptureArea, destination: SinkKind) {
    let began = Instant::now();
    if !doc.use_once.claim(began, doc.same_live_document()) {
        return;
    }
    if matches!(area, CaptureArea::Region) {
        let _ = region::select(doc, destination);
        return;
    }
    let Some(bounds) = viewport_bounds(&doc.controller) else {
        return;
    };
    let Ok(core) = (unsafe { doc.controller.CoreWebView2() }) else {
        return;
    };
    match area {
        CaptureArea::Visible => {
            capture(
                &core,
                doc,
                began,
                destination,
                CaptureRequest::viewport(bounds, None),
            );
        }
        CaptureArea::FullPage => {
            let reply_core = core.clone();
            let handler = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(
                Box::new(move |hr, reply| {
                    if hr.is_ok() && doc.still_capturing(began) {
                        if let Some(command) = approved_full_page_params(&reply) {
                            capture(
                                &reply_core,
                                doc.clone(),
                                began,
                                destination,
                                CaptureRequest {
                                    command,
                                    bounds: Some(bounds),
                                    region: None,
                                },
                            );
                        }
                    }
                    Ok(())
                }),
            );
            let _ = unsafe {
                core.CallDevToolsProtocolMethod(
                    &HSTRING::from("Page.getLayoutMetrics"),
                    &HSTRING::from("{}"),
                    &handler,
                )
            };
        }
        CaptureArea::Region => unreachable!("native picker routed above"),
    }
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

    // The supported WebView2 native menu, not a document-drawn overlay.
    let Ok(shot) = (unsafe {
        env.CreateContextMenuItem(
            &HSTRING::from("Ekran görüntüsü al"),
            None,
            COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SUBMENU,
        )
    }) else {
        return false;
    };
    let Ok(children) = (unsafe { shot.Children() }) else {
        return false;
    };
    for (index, (label, area, sink)) in (0u32..).zip(CAPTURE_MENU_OPTIONS) {
        let Ok(item) = (unsafe {
            env.CreateContextMenuItem(
                &HSTRING::from(label),
                None,
                COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
            )
        }) else {
            return false;
        };
        let target = doc.clone();
        let mut token = 0;
        let handler = webview2_com::CustomItemSelectedEventHandler::create(Box::new(
            move |_sender: Option<ICoreWebView2ContextMenuItem>, _| {
                selected(target.clone(), area, sink);
                Ok(())
            },
        ));
        if unsafe { item.add_CustomItemSelected(&handler, &mut token) }.is_err()
            || unsafe { children.InsertValueAtIndex(index, &item) }.is_err()
        {
            return false;
        }
    }
    unsafe { items.InsertValueAtIndex(next, &shot) }.is_ok()
        && compact_menu::open(&doc, args, &shot)
}

#[cfg(test)]
mod tests {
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
            r#"{"cssContentSize":{"x":0,"y":0,"width":900,"height":2400}}"#,
        )
        .unwrap();
        assert_eq!(command["clip"]["height"], 2400.0);
        assert_eq!(command["captureBeyondViewport"], true);
        assert!(!capture_size_allowed(8192, 8192));
        assert!(approved_full_page_params("{}").is_none());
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
