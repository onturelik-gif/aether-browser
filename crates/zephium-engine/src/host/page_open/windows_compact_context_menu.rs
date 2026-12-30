//! Browser-owned presentation of the compact blank-area menu. Native
//! WebView2 event arguments own the resulting command IDs, never the page.
use super::MenuDocument;
use super::region::picker_composition::Surface;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, SetActiveWindow, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, PWSTR, w};
const CLASS: PCWSTR = w!("AetherPageMenuComposition");
const OPEN: u32 = WM_APP + 81;
const TIMER: usize = 1;
const ITEM: i32 = 30;
const PAD: i32 = 56;
const WIDTH: i32 = 240;
const HEIGHT: i32 = 90;
const CAMERA: usize = 3;
const INSPECT: usize = 4;
type Completion = Box<dyn FnOnce(Option<i32>)>;
struct Row {
    #[cfg(test)]
    label: Vec<u16>,
    id: Option<i32>,
}

// Only the static, non-navigable visual survives dismissal. A fresh native
// event owns every command ID, permission and callback, including on reuse.
struct Canvas {
    owner: HWND,
    dpi: u32,
    live: Rc<Cell<bool>>,
    surface: RefCell<Option<Rc<Surface>>>,
    ready: Cell<bool>,
}
struct Popup {
    owner: HWND,
    previous: Cell<HWND>,
    scale: u32,
    local: POINT,
    area: RECT,
    canvas: Rc<Canvas>,
    source: ICoreWebView2Controller,
    pressed: Cell<Option<usize>>,
    keyboard: Cell<Option<usize>>,
    rows: Vec<Row>,
    fresh: Box<dyn Fn() -> bool>,
    done: RefCell<Option<Completion>>,
    started: Instant,
}
thread_local! {
 static IDLE:RefCell<Option<(HWND,Rc<Canvas>)>>=const{RefCell::new(None)};
}
thread_local! {
    static OPEN_MENU: RefCell<Option<(HWND, Rc<Popup>)>> = const { RefCell::new(None) };
}

fn popup(hwnd: HWND) -> Option<Rc<Popup>> {
    OPEN_MENU.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|(window, _)| *window == hwnd)
            .map(|(_, p)| p.clone())
    })
}
fn exclusive(hwnd: HWND, popup: &Popup) -> bool {
    let foreground = unsafe { GetForegroundWindow() };
    popup.started.elapsed() < Duration::from_secs(40)
        && unsafe { GetWindow(hwnd, GW_OWNER) }.ok() == Some(popup.owner)
        && (foreground == hwnd || foreground == popup.owner)
        && (popup.fresh)()
}

fn scale(px: i32, dpi: u32) -> i32 {
    (px * dpi as i32 + 48) / 96
}

fn layout(index: usize) -> (i32, i32, i32, i32) {
    match index {
        0 => (6, 6, 56, 34),
        1 => (64, 6, 55, 34),
        2 => (121, 6, 56, 34),
        3 => (179, 6, 55, 34),
        INSPECT => (6, 52, 228, 32),
        _ => (6, HEIGHT + (index - INSPECT - 1) as i32 * ITEM, 228, ITEM),
    }
}

fn clamp_position(click: POINT, w: i32, h: i32, area: RECT) -> (i32, i32) {
    (
        click.x.clamp(area.left, (area.right - w).max(area.left)),
        click.y.clamp(area.top, (area.bottom - h).max(area.top)),
    )
}

fn position(hwnd: HWND, p: &Popup, show: bool) -> bool {
    let d = p.scale;
    let (x, y) = clamp_position(p.local, scale(WIDTH, d), scale(HEIGHT, d), p.area);
    let pad = scale(PAD, d);
    let flags = if show {
        SWP_NOACTIVATE | SWP_SHOWWINDOW
    } else {
        SWP_NOACTIVATE
    };
    unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            x - pad,
            y - pad,
            scale(WIDTH + 2 * PAD, d),
            scale(HEIGHT + 2 * PAD, d),
            flags,
        )
    }
    .is_ok()
}
fn hit(dpi: u32, x: i32, y: i32) -> Option<usize> {
    (0..=INSPECT).find(|&i| {
        let (l, t, w, h) = layout(i);
        x >= scale(PAD + l, dpi)
            && x < scale(PAD + l + w, dpi)
            && y >= scale(PAD + t, dpi)
            && y < scale(PAD + t + h, dpi)
    })
}
fn point(l: LPARAM) -> (i32, i32) {
    (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32)
}
fn highlight(p: &Popup, index: Option<usize>) {
    if p.keyboard.replace(index) == index {
        return;
    }
    let surface = p.canvas.surface.borrow().clone();
    if let Some(s) = surface {
        let n = index.map_or(-1, |i| i as i32);
        let _=s.render(&format!("document.querySelectorAll('button').forEach((b,i)=>b.style.outline=i==={n}?'2px solid #9bbcf0':'')"), |_|{});
    }
}
fn finish(hwnd: HWND, pressed: Option<usize>) {
    let picked = popup(hwnd);
    let selected = picked
        .as_ref()
        .filter(|p| exclusive(hwnd, p))
        .and_then(|p| p.rows.get(pressed?).and_then(|row| row.id));
    let p = OPEN_MENU.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().is_some_and(|(window, _)| *window == hwnd) {
            slot.take().map(|(_, p)| p)
        } else {
            None
        }
    });
    let Some(p) = p else { return };
    let was_foreground = unsafe { GetForegroundWindow() == hwnd };

    let _ = unsafe { KillTimer(Some(hwnd), TIMER) };
    let dismissed = if p.canvas.ready.get() && p.canvas.live.get() {
        highlight(&p, None);
        let surf = p.canvas.surface.borrow().clone();
        let hidden = surf.is_some_and(|s| {
            s.hover(None);
            // The WebView2 input HWND can outlive a hidden composition host.
            s.set_menu_visible(false)
        });
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        if !hidden && p.canvas.live.replace(false) {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        if p.canvas.live.get() {
            let old = IDLE.with(|slot| slot.replace(Some((hwnd, p.canvas.clone()))));
            if let Some((h, c)) = old {
                c.live.set(false);
                unsafe {
                    let _ = DestroyWindow(h);
                }
            }
        }
        true
    } else {
        p.canvas.live.set(false);
        unsafe { DestroyWindow(hwnd) }.is_ok()
    };
    if dismissed && was_foreground {
        let after = unsafe { GetForegroundWindow() };
        if after == p.owner || after.0.is_null() {
            // Close only our popup. Don't pull an unrelated app back to Aether.
            let _ = unsafe { SetActiveWindow(p.owner) };
            let previous = p.previous.get();
            if !previous.0.is_null() && unsafe { IsChild(p.owner, previous).as_bool() } {
                let _ = unsafe { SetFocus(Some(previous)) };
            }
        }
    }
    if let Some(done) = p.done.borrow_mut().take() {
        done(
            selected.filter(|_| {
                dismissed && unsafe { GetForegroundWindow() == p.owner } && (p.fresh)()
            }),
        );
    };
}

fn show(hwnd: HWND, p: &Popup) {
    if !exclusive(hwnd, p)
        || unsafe { GetForegroundWindow() } != p.owner
        || !position(hwnd, p, true)
    {
        finish(hwnd, None);
        return;
    }
    p.previous.set(unsafe { GetFocus() });
    unsafe {
        let _ = SetActiveWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }
    if unsafe { GetForegroundWindow() } != hwnd {
        finish(hwnd, None);
    }
}
fn start(hwnd: HWND, p: &Popup) {
    if !exclusive(hwnd, p) || unsafe { SetTimer(Some(hwnd), TIMER, 100, None) } == 0 {
        finish(hwnd, None);
        return;
    }
    if p.canvas.ready.get() {
        let surface = p.canvas.surface.borrow().clone();
        if !surface.is_some_and(|s| s.set_menu_visible(true)) {
            p.canvas.ready.set(false);
            finish(hwnd, None);
            return;
        }
        show(hwnd, p);
        return;
    }
    if !position(hwnd, p, false) {
        finish(hwnd, None);
        return;
    }
    let mut bounds = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut bounds) }.is_err() {
        finish(hwnd, None);
        return;
    }
    let live = p.canvas.live.clone();
    let result = Surface::start(hwnd, bounds, &p.source, live.clone(), move |s| {
        if !live.get() {
            return;
        }
        let Some(p) = popup(hwnd) else {
            return;
        };
        let Some(s) = s else {
            finish(hwnd, None);
            return;
        };
        let s = Rc::new(s);
        p.canvas.surface.replace(Some(s.clone()));
        if s.load_static(
            include_str!("windows_original_context_menu.html"),
            move |ok| {
                if !live.get() {
                    return;
                }
                if let Some(p) = popup(hwnd) {
                    if ok {
                        p.canvas.ready.set(true);
                        show(hwnd, &p);
                    } else {
                        finish(hwnd, None);
                    }
                }
            },
        )
        .is_err()
        {
            finish(hwnd, None);
        }
    });
    if result.is_err() {
        finish(hwnd, None);
    }
}
unsafe extern "system" fn procedure(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_NCDESTROY {
        let idle = IDLE.with(|slot| slot.borrow_mut().take_if(|(h, _)| *h == hwnd));
        if let Some((_, c)) = idle {
            c.live.set(false);
        }
        let active = OPEN_MENU.with(|slot| slot.borrow_mut().take_if(|(h, _)| *h == hwnd));
        if let Some((_, p)) = active {
            p.canvas.live.set(false);
            if let Some(done) = p.done.take() {
                done(None);
            }
        }
        return unsafe { DefWindowProcW(hwnd, message, w, l) };
    }
    let Some(p) = popup(hwnd) else {
        return unsafe { DefWindowProcW(hwnd, message, w, l) };
    };
    match message {
        OPEN => start(hwnd, &p),
        WM_ACTIVATE if w.0 & 0xffff == WA_INACTIVE as usize => {
            finish(hwnd, None);
        }
        WM_TIMER
            if !exclusive(hwnd, &p)
                || (!p.canvas.ready.get() && p.started.elapsed() > Duration::from_secs(4)) =>
        {
            finish(hwnd, None)
        }
        WM_CLOSE | WM_CANCELMODE | WM_RBUTTONDOWN => finish(hwnd, None),
        WM_KEYDOWN => {
            let k = w.0 as u16;
            if k == VK_ESCAPE.0 {
                finish(hwnd, None);
            } else if k == VK_RETURN.0 || k == VK_SPACE.0 {
                if let Some(i) = p.keyboard.get() {
                    finish(hwnd, Some(i));
                }
            } else if [VK_LEFT.0, VK_UP.0, VK_RIGHT.0, VK_DOWN.0, VK_TAB.0].contains(&k) {
                let back = k == VK_LEFT.0
                    || k == VK_UP.0
                    || (k == VK_TAB.0 && unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0);
                let i = p.keyboard.get().unwrap_or(if back { 0 } else { 4 });
                let next = (1..=5)
                    .map(|j| (i + if back { 5 - j } else { j }) % 5)
                    .find(|&j| p.rows[j].id.is_some());
                highlight(&p, next);
            }
        }
        WM_MOUSEMOVE | 0x02a3 => {
            let s = p.canvas.surface.borrow().clone();
            if message == WM_MOUSEMOVE {
                highlight(&p, None);
                let mut ev = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = unsafe { TrackMouseEvent(&mut ev) };
                let (x, y) = point(l);
                if let Some(s) = s {
                    s.hover(Some((x, y)));
                }
                let cursor = if hit(p.scale, x, y).is_some() {
                    IDC_HAND
                } else {
                    IDC_ARROW
                };
                if let Ok(cur) = unsafe { LoadCursorW(None, cursor) } {
                    unsafe {
                        SetCursor(Some(cur));
                    }
                }
            } else {
                p.pressed.set(None);
                if let Some(s) = s {
                    s.hover(None);
                }
            }
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP => {
            let (x, y) = point(l);
            let choice = hit(p.scale, x, y);
            if message == WM_LBUTTONDOWN {
                p.pressed.set(choice);
                if x < scale(PAD, p.scale)
                    || y < scale(PAD, p.scale)
                    || x >= scale(PAD + WIDTH, p.scale)
                    || y >= scale(PAD + HEIGHT, p.scale)
                {
                    finish(hwnd, None);
                }
            } else if choice.is_some() && p.pressed.take() == choice {
                finish(hwnd, choice);
            }
        }
        _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
    LRESULT(0)
}
fn register() -> Option<HINSTANCE> {
    let module = HINSTANCE(unsafe { GetModuleHandleW(None) }.ok()?.0);
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    REGISTERED
        .get_or_init(|| {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: module,
                lpszClassName: CLASS,
                hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
                ..Default::default()
            };
            unsafe { RegisterClassW(&class) != 0 }
        })
        .then_some(module)
}

fn command(item: &ICoreWebView2ContextMenuItem) -> Option<i32> {
    let mut enabled = windows::core::BOOL::default();
    let mut id = 0;
    unsafe { item.IsEnabled(&mut enabled) }.ok()?;
    unsafe { item.CommandId(&mut id) }.ok()?;
    (enabled.as_bool() && id > 0).then_some(id)
}

fn name(item: &ICoreWebView2ContextMenuItem, label: bool) -> Option<String> {
    let mut raw = PWSTR::null();
    let result = if label {
        unsafe { item.Label(&mut raw) }
    } else {
        unsafe { item.Name(&mut raw) }
    };
    let text = result.ok().and_then(|_| {
        if raw.is_null() {
            return None;
        }
        (0..=128)
            .find(|len| unsafe { *raw.0.add(*len) } == 0)
            .and_then(|len| {
                String::from_utf16(unsafe { std::slice::from_raw_parts(raw.0, len) }).ok()
            })
    });
    unsafe { CoTaskMemFree(Some(raw.0.cast())) };
    text
}

fn rows(
    args: &ICoreWebView2ContextMenuRequestedEventArgs,
    capture: &ICoreWebView2ContextMenuItem,
) -> Option<Vec<Row>> {
    let target = unsafe { args.ContextMenuTarget() }.ok()?;
    let mut target_kind = COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND::default();
    let mut selection = windows::core::BOOL::default();
    let mut editable = windows::core::BOOL::default();
    unsafe { target.Kind(&mut target_kind) }.ok()?;
    unsafe { target.HasSelection(&mut selection) }.ok()?;
    unsafe { target.IsEditable(&mut editable) }.ok()?;
    if target_kind != COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_PAGE
        || selection.as_bool()
        || editable.as_bool()
    {
        return None;
    }
    let mut buttons: Vec<_> = ["Geri", "İleri", "Yenile", "Ekran görüntüsü al", "İncele"]
        .into_iter()
        .map(|_label| Row {
            #[cfg(test)]
            label: _label.encode_utf16().collect(),
            id: None,
        })
        .collect();
    let items = unsafe { args.MenuItems() }.ok()?;
    let mut count = 0;
    unsafe { items.Count(&mut count) }.ok()?;
    if count > 64 {
        return None;
    }
    for i in 0..count {
        let item = unsafe { items.GetValueAtIndex(i) }.ok()?;
        if &item == capture {
            continue;
        }
        let key = name(&item, false)?;
        let index = match key.as_str() {
            "back" => 0,
            "forward" => 1,
            "reload" => 2,
            "inspectElement" => INSPECT,
            // Extra contextual actions keep the full filtered menu instead.
            _ => return None,
        };
        buttons[index].id = command(&item);
    }
    buttons[CAMERA].id = Some(command(capture)?);
    // Command IDs are scoped to one native event. Don't accept ambiguity.
    let mut ids = std::collections::HashSet::new();
    if buttons
        .iter()
        .filter_map(|row| row.id)
        .any(|id| !ids.insert(id))
    {
        return None;
    }
    Some(buttons)
}

fn canvas(owner: HWND, dpi: u32) -> Option<(HWND, Rc<Canvas>)> {
    let idle = IDLE.with(|slot| slot.take());
    if let Some((h, c)) = idle {
        if c.owner == owner
            && c.dpi == dpi
            && c.live.get()
            && unsafe { GetWindow(h, GW_OWNER) }.ok() == Some(owner)
        {
            return Some((h, c));
        }
        c.live.set(false);
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
    let instance = register()?;
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            w!("Aether sayfa menüsü"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            Some(owner),
            None,
            Some(instance),
            None,
        )
    }
    .ok()?;

    Some((
        hwnd,
        Rc::new(Canvas {
            owner,
            dpi,
            live: Rc::new(Cell::new(true)),
            ready: Cell::new(false),
            surface: RefCell::new(None),
        }),
    ))
}
pub(super) fn open(
    doc: &MenuDocument,
    args: &ICoreWebView2ContextMenuRequestedEventArgs,
    capture: &ICoreWebView2ContextMenuItem,
) -> bool {
    let maybe = (|| -> Option<bool> {
        if !doc.same_live_document() {
            return None;
        }
        if OPEN_MENU.with(|slot| slot.borrow().is_some()) {
            // A second request must not open the fallback behind the popup.
            return Some(true);
        }
        let rows = rows(args, capture)?;
        let mut click = POINT::default();
        let mut parent = HWND::default();
        let mut bounds = RECT::default();
        unsafe { args.Location(&mut click) }.ok()?;
        unsafe { doc.controller.ParentWindow(&mut parent) }.ok()?;
        unsafe { doc.controller.Bounds(&mut bounds) }.ok()?;
        click.x = click.x.checked_add(bounds.left)?;
        click.y = click.y.checked_add(bounds.top)?;
        if !unsafe { ClientToScreen(parent, &mut click) }.as_bool() {
            return None;
        }
        let mut monitor = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe {
            GetMonitorInfoW(
                MonitorFromPoint(click, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            )
        }
        .as_bool()
        {
            return None;
        }
        let dpi = unsafe { GetDpiForWindow(doc.owner) }.clamp(96, 480);

        let (window, canvas) = canvas(doc.owner, dpi)?;
        if !doc.same_live_document() {
            let _ = unsafe { DestroyWindow(window) };
            return None;
        }
        let Ok(deferral) = (unsafe { args.GetDeferral() }) else {
            let _ = unsafe { DestroyWindow(window) };
            return None;
        };
        let result = args.clone();
        let apply = doc.clone();
        let done: Completion = Box::new(move |choice| {
            if let Some(id) = choice.filter(|_| apply.same_live_document()) {
                if unsafe { result.SetSelectedCommandId(id) }.is_ok() && !apply.same_live_document()
                {
                    // The documented -1 means no selection after COM re-entry.
                    let _ = unsafe { result.SetSelectedCommandId(-1) };
                }
            }
            let _ = unsafe { deferral.Complete() };
        });
        let fresh = doc.clone();
        let state = Rc::new(Popup {
            owner: doc.owner,
            previous: Cell::new(HWND::default()),
            scale: dpi,
            local: click,
            area: monitor.rcWork,

            canvas,
            source: doc.controller.clone(),
            pressed: Cell::new(None),
            keyboard: Cell::new(None),
            rows,
            fresh: Box::new(move || fresh.same_visible_document()),
            done: RefCell::new(Some(done)),
            started: Instant::now(),
        });
        OPEN_MENU.with(|slot| {
            *slot.borrow_mut() = Some((window, state));
        });
        if unsafe { PostMessageW(Some(window), OPEN, WPARAM(0), LPARAM(0)) }.is_err() {
            finish(window, None);
        }
        Some(true)
    })();
    maybe.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    struct TrustedHost(HWND);
    impl raw_window_handle::HasWindowHandle for TrustedHost {
        fn window_handle(
            &self,
        ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
            let raw = std::num::NonZeroIsize::new(self.0.0 as isize)
                .ok_or(raw_window_handle::HandleError::Unavailable)?;
            Ok(unsafe {
                raw_window_handle::WindowHandle::borrow_raw(
                    raw_window_handle::Win32WindowHandle::new(raw).into(),
                )
            })
        }
    }

    fn original_webview(hwnd: HWND, result: Rc<Cell<Option<usize>>>) -> wry::Result<wry::WebView> {
        use wry::dpi::{LogicalPosition, LogicalSize};
        const INTERNAL: &str = "aether-menu://localhost/index.html";
        const WINDOWS: &str = "http://aether-menu.localhost/index.html";
        wry::WebViewBuilder::new()
            .with_custom_protocol("aether-menu".into(), |_, request| {
                let valid = request.method() == wry::http::Method::GET
                    && matches!(request.uri().to_string().as_str(), INTERNAL | WINDOWS);
                wry::http::Response::builder()
                    .status(if valid { 200 } else { 404 })
                    .header("Content-Type", "text/html; charset=utf-8")
                    .header("Cache-Control", "no-store")
                    .body(std::borrow::Cow::Borrowed(if valid {
                        include_bytes!("windows_original_context_menu.html").as_slice()
                    } else {
                        &[]
                    }))
                    .expect("static menu response")
            })
            .with_url(INTERNAL)
            .with_incognito(true)
            .with_transparent(true)
            .with_background_color((0, 0, 0, 0))
            .with_bounds(wry::Rect {
                position: LogicalPosition::new(0., 0.).into(),
                size: LogicalSize::new(240., 90.).into(),
            })
            .with_devtools(false)
            .with_navigation_handler(|url| matches!(url.as_str(), INTERNAL | WINDOWS))
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_permission_handler(|_| wry::PermissionResponse::Deny)
            .with_download_policy(wry::DownloadPolicy::DenyWithoutMetadata)
            .with_page_close_policy(wry::PageClosePolicy::Ignore)
            .with_ipc_handler(move |message| {
                if message.uri().to_string() != WINDOWS {
                    return;
                }
                let choice = match message.body().as_str() {
                    "0" => 1,
                    "1" => 2,
                    "2" => 3,
                    "3" => 4,
                    "4" => 5,
                    "cancel" => 0,
                    _ => return,
                };
                if result.get().is_none() {
                    result.set(Some(choice));
                }
            })
            .build_as_child(&TrustedHost(hwnd))
    }

    #[test]
    fn compact_page_menu_layout_and_negative_monitor_geometry() {
        let slots: Vec<_> = (0..5).map(layout).collect();
        assert_eq!((WIDTH, HEIGHT), (240, 90));
        assert!(
            slots[..4]
                .windows(2)
                .all(|pair| pair[0].0 + pair[0].2 < pair[1].0)
        );
        assert!(slots[..4].iter().all(|(_, y, _, h)| y + h < 47));
        assert!(slots[INSPECT].1 > 48);
        assert_eq!(
            clamp_position(
                POINT { x: -2, y: 945 },
                WIDTH,
                HEIGHT,
                RECT {
                    left: -1920,
                    top: -120,
                    right: 0,
                    bottom: 960
                }
            ),
            (-240, 870)
        );
        assert_eq!(scale(WIDTH, 144), 360);
        assert_eq!(layout(5).1, 90);
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "requires the Windows WebView2 runtime; offscreen app-owned fixture only"]
    fn native_compact_controls_match_on_disposable_default_and_vault_profiles() {
        use windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
        };
        use windows_core::Interface;
        use wry::{WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

        let runtime = tempfile::tempdir().unwrap();
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .unwrap();
        let offscreen = unsafe {
            GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN) + 128
        };
        let mut profiles = Vec::new();
        use zephium_core::{ids::ProfileId, ports::engine::Partition};
        for (label, partition) in [
            ("Normal", Partition::Default(ProfileId::generate())),
            ("Vault", Partition::Persistent(ProfileId::generate())),
        ] {
            let data = runtime.path().join(partition.profile().to_string());
            std::fs::create_dir(&data).unwrap();
            let mut context = wry::WebContext::new(Some(data));
            let host = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("STATIC"),
                    w!("Aether local menu fixture"),
                    WS_POPUP,
                    offscreen,
                    0,
                    320,
                    240,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .unwrap();
            let anchor = FixtureHost(host);

            let mut rect = RECT::default();
            unsafe { GetWindowRect(host, &mut rect) }.unwrap();
            assert!(rect.left >= offscreen);
            let _ = unsafe { ShowWindow(host, SW_SHOWNOACTIVATE) };
            unsafe { GetWindowRect(host, &mut rect) }.unwrap();
            assert!(rect.left >= offscreen);
            assert_ne!(unsafe { GetForegroundWindow() }, host);

            let loaded = Rc::new(Cell::new(false));
            let report = Rc::new(RefCell::new(None));
            let observed = report.clone();
            let done = loaded.clone();
            let view = WebViewBuilder::new_with_web_context(&mut context)
                .with_focused(false).with_visible(true).with_devtools(true)
                .with_default_context_menus(true)
                .with_html("<!doctype html><meta charset=utf-8><title>Menu Fixture</title><p>Local unconnected page</p>")
                .with_on_page_load_handler(move |event, _| done.set(matches!(event, wry::PageLoadEvent::Finished)))
                .with_native_context_menu_handler(move |controller, args| {
                    let results = (|| -> Option<Vec<Row>> {
                        if !super::super::super::retain_allowed_windows_menu_items(args) {
                            return None;
                        }
                        let core = unsafe { controller.CoreWebView2() }.ok()?.cast::<ICoreWebView2_2>().ok()?;
                        let env = unsafe { core.Environment() }.ok()?.cast::<ICoreWebView2Environment9>().ok()?;
                        let capture = unsafe { env.CreateContextMenuItem(
                            w!("Ekran görüntüsü al"), None, COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND) }.ok()?;
                        let items = unsafe { args.MenuItems() }.ok()?;
                        unsafe { items.InsertValueAtIndex(0, &capture) }.ok()?;
                        rows(args, &capture)
                    })();
                    *observed.borrow_mut() = Some(results);
                    // Only inspect projections. No selected command, focus or native menu activation.
                    false
                }).build_as_child(&anchor).unwrap();
            pump_until(|| loaded.get());
            for kind in ["mousePressed", "mouseReleased"] {
                let ready = Rc::new(Cell::new(false));
                let complete = ready.clone();
                let call = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(
                    Box::new(move |status, _| {
                        status?;
                        complete.set(true);
                        Ok(())
                    }),
                );
                unsafe {
                    view.webview().CallDevToolsProtocolMethod(
                        w!("Input.dispatchMouseEvent"),
                        &windows::core::HSTRING::from(
                            serde_json::json!({
                                "type": kind, "x": 50, "y": 50, "button": "right", "clickCount": 1
                            })
                            .to_string(),
                        ),
                        &call,
                    )
                }
                .unwrap();
                pump_until(|| ready.get());
            }
            pump_until(|| report.borrow().is_some());
            let rows = report
                .borrow_mut()
                .take()
                .unwrap()
                .expect("native blank-area projection");
            assert_eq!(rows.len(), 5);
            assert!(rows[2].id.is_some() && rows[4].id.is_some());
            assert!(rows[CAMERA].id.is_some());
            let labels: Vec<_> = rows
                .iter()
                .map(|r| String::from_utf16(&r.label).unwrap())
                .collect();
            let (win, cache) = canvas(host, 96).unwrap();
            let overlay = FixtureHost(win);
            let bounds = RECT {
                left: 0,
                top: 0,
                right: 352,
                bottom: 202,
            };
            let ready = Rc::new(Cell::new(false));
            let ack = ready.clone();
            let surface = cache.clone();
            Surface::start(
                win,
                bounds,
                &view.controller(),
                cache.live.clone(),
                move |s| {
                    let s = Rc::new(s.unwrap());
                    surface.surface.replace(Some(s.clone()));
                    s.load_static(
                        include_str!("windows_original_context_menu.html"),
                        move |ok| ack.set(ok),
                    )
                    .unwrap();
                },
            )
            .unwrap();
            pump_until(|| ready.get());
            let s = cache.surface.borrow().clone().unwrap();
            let sizes = Rc::new(RefCell::new(None));
            let ack = sizes.clone();
            s.render("Array.from(document.querySelectorAll('button'),b=>{const r=b.getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2]})",move|j|{ack.replace(j);}).unwrap();
            pump_until(|| sizes.borrow().is_some());
            let centers: Vec<[f64; 2]> = serde_json::from_str(&sizes.take().unwrap()).unwrap();
            assert_eq!(centers.len(), 5);
            for (i, [x, y]) in centers.into_iter().enumerate() {
                assert_eq!(hit(96, x as i32, y as i32), Some(i));
            }
            for visible in [false, true, false] {
                assert!(s.set_menu_visible(visible));
                assert_eq!(s.menu_visible(), visible);
            }
            cache.ready.set(true);
            IDLE.with(|slot| slot.replace(Some((win, cache.clone()))));
            let (next, reused) = canvas(host, 96).unwrap();
            assert_eq!(next, win);
            assert!(Rc::ptr_eq(&reused, &cache));
            assert_ne!(unsafe { GetForegroundWindow() }, win);
            drop(s);
            drop(reused);
            drop(cache);

            assert_eq!(
                &labels[..5],
                &["Geri", "İleri", "Yenile", "Ekran görüntüsü al", "İncele"]
            );
            println!("COMPACT_PROFILE {label}: {labels:?}");
            profiles.push(labels);
            drop(overlay);
        }
        assert_eq!(profiles[0], profiles[1]);
        unsafe { CoUninitialize() };
    }

    #[test]
    #[ignore = "synthetic offscreen DComp, no desktop capture"]
    fn isolated_picker_composition_only() {
        use std::cell::RefCell;
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use webview2_com::{
            CreateCoreWebView2CompositionControllerCompletedHandler, ExecuteScriptCompletedHandler,
        };
        use windows::Win32::Graphics::DirectComposition::*;
        use windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
        };
        use windows_core::{HSTRING, IUnknown, Interface};
        use wry::WebViewExtWindows;
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .unwrap();
        {
            let offscreen = unsafe {
                GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN) + 128
            };
            let foreground = unsafe { GetForegroundWindow() };
            let host = FixtureHost(
                unsafe {
                    CreateWindowExW(
                        WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                        w!("STATIC"),
                        w!("Synthetic picker owner"),
                        WS_POPUP,
                        offscreen,
                        0,
                        640,
                        360,
                        None,
                        None,
                        None,
                        None,
                    )
                }
                .expect("owner"),
            );
            let popup = FixtureHost(
                unsafe {
                    CreateWindowExW(
                        WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
                        w!("STATIC"),
                        w!("Synthetic DComp picker"),
                        WS_POPUP,
                        offscreen,
                        0,
                        640,
                        360,
                        Some(host.0),
                        None,
                        None,
                        None,
                    )
                }
                .expect("popup"),
            );
            unsafe {
                let _ = ShowWindow(host.0, SW_SHOWNOACTIVATE);
                let _ = ShowWindow(popup.0, SW_SHOWNOACTIVATE);
            }
            // The inert Wry instance supplies an isolated environment only. The
            // picker itself is rendered by the separate composition controller.
            let seed =
                original_webview(host.0, Rc::new(Cell::new(None))).expect("isolated environment");
            let env: ICoreWebView2Environment3 = seed.environment().cast().unwrap();
            let result = Rc::new(RefCell::new(None));
            let got = result.clone();
            let callback = CreateCoreWebView2CompositionControllerCompletedHandler::create(
                Box::new(move |hr, c| {
                    *got.borrow_mut() = Some(hr.map(|()| c.unwrap()));
                    Ok(())
                }),
            );
            unsafe { env.CreateCoreWebView2CompositionController(popup.0, &callback) }
                .expect("create dispatch");
            pump_until(|| result.borrow().is_some());
            let cc = result
                .borrow_mut()
                .take()
                .unwrap()
                .expect("composition controller");
            let ctrl: ICoreWebView2Controller = cc.cast().unwrap();
            let ctrl2: ICoreWebView2Controller2 = ctrl.cast().unwrap();
            let desktop: IDCompositionDesktopDevice =
                unsafe { DCompositionCreateDevice3(None::<&IUnknown>) }.expect("DComp desktop");
            let dev: IDCompositionDevice3 = desktop.cast().unwrap();
            let target =
                unsafe { desktop.CreateTargetForHwnd(popup.0, true) }.expect("DComp target");
            let visual = unsafe { dev.CreateVisual() }.expect("DComp visual");
            let clip = unsafe { dev.CreateRectangleClip() }.unwrap();
            let vw = RECT {
                left: 0,
                top: 0,
                right: 640,
                bottom: 360,
            };
            unsafe {
                clip.SetLeft2(0.0).unwrap();
                clip.SetTop2(0.0).unwrap();
                clip.SetRight2(640.0).unwrap();
                clip.SetBottom2(360.0).unwrap();
                visual.SetClip(&clip).expect("DComp clip");
                target.SetRoot(&visual).unwrap();
                cc.SetRootVisualTarget(&visual).unwrap();
                ctrl2
                    .SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                        A: 0,
                        R: 0,
                        G: 0,
                        B: 0,
                    })
                    .expect("alpha");
                ctrl.SetBounds(vw).unwrap();
                ctrl.SetIsVisible(true).unwrap();
                dev.Commit().expect("DComp commit");
                dev.WaitForCommitCompletion().expect("DComp commit receipt");
            }
            let core = unsafe { ctrl.CoreWebView2().unwrap() };
            unsafe {
                core.NavigateToString(&HSTRING::from(include_str!(
                    "windows_original_capture_picker.html"
                )))
                .unwrap()
            };
            let js = |s: &str| {
                let stash = Rc::new(RefCell::new(None));
                let got = stash.clone();
                let cb = ExecuteScriptCompletedHandler::create(Box::new(move |hr, value| {
                    *got.borrow_mut() = Some(hr.map(|()| value));
                    Ok(())
                }));
                unsafe { core.ExecuteScript(&HSTRING::from(s), &cb) }.unwrap();
                pump_until(|| stash.borrow().is_some());
                let answer = stash.borrow_mut().take().unwrap().unwrap();
                answer
            };
            pump_until(|| js("typeof renderNativePickerState==='function'") == "true");
            for index in 0..3 {
                let center = js(&format!("(()=>{{const r=document.querySelectorAll('button')[{index}].getBoundingClientRect();return [Math.floor(r.x+r.width/2),Math.floor(r.y+r.height/2)]}})()"));
                let [x,y]: [i32;2] = serde_json::from_str(&center).unwrap();
                let style = format!("getComputedStyle(document.querySelectorAll('button')[{index}]).boxShadow !== 'none'");
                for (kind, expected) in [(COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE, "true"), (COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE, "false")] {
                    unsafe { cc.SendMouseInput(kind, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE, 0, if expected=="false" {POINT::default()} else {POINT{x,y}}) }.unwrap();
                    pump_until(|| js(&style) == expected);
                }
            }
            let _ = js(
                "renderNativePickerState({x:90,y:110,w:320,h:120},false,true);[...document.querySelectorAll('button')].find(e=>e.textContent.includes('Kaydet')).addEventListener('click',e=>{if(e.isTrusted)window.last='save'});",
            );
            let xy = js(
                "(()=>{const e=[...document.querySelectorAll('button')].find(el=>el.textContent.includes('Kaydet'));const r=e.getBoundingClientRect(); return [Math.floor(r.x+r.width/2),Math.floor(r.y+r.height/2)]})()",
            );
            let xy: Vec<i32> = serde_json::from_str(&xy).expect("authored native button");
            let point = POINT { x: xy[0], y: xy[1] };
            let send = |kind, keys| unsafe { cc.SendMouseInput(kind, keys, 0, point) }.unwrap();
            send(
                COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE,
                COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE,
            );
            pump_until(|| {
                js(
                    "[...document.querySelectorAll('button:hover')].some(e=>e.textContent.includes('Kaydet'))",
                ) == "true"
            });
            send(
                COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN,
                COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_LEFT_BUTTON,
            );
            send(
                COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP,
                COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE,
            );
            pump_until(|| js("window.last") == "\"save\"");
            unsafe {
                cc.SendMouseInput(
                    COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE,
                    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE,
                    0,
                    POINT::default(),
                )
            }
            .expect("documented zero-point leave");
            pump_until(|| js("document.querySelectorAll('button:hover').length") == "0");
            let mut actual = RECT::default();
            unsafe { GetWindowRect(popup.0, &mut actual) }.unwrap();
            assert_eq!(
                (actual.left, actual.top, actual.right, actual.bottom),
                (offscreen, 0, offscreen + 640, 360)
            );
            assert_eq!(unsafe { GetForegroundWindow() }, foreground);
            unsafe { ctrl.Close() }.unwrap();
            eprintln!(
                "DComp alpha=0, exact clip/rect, owned positive hover/click/leave, unchanged foreground; no desktop pixel read"
            );
        }
        unsafe { CoUninitialize() };
    }

    struct FixtureHost(HWND);
    impl raw_window_handle::HasWindowHandle for FixtureHost {
        fn window_handle(
            &self,
        ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
            use raw_window_handle::{
                HandleError, RawWindowHandle, Win32WindowHandle, WindowHandle,
            };
            let ptr =
                std::num::NonZeroIsize::new(self.0.0 as isize).ok_or(HandleError::Unavailable)?;
            Ok(unsafe {
                WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(ptr)))
            })
        }
    }
    impl Drop for FixtureHost {
        fn drop(&mut self) {
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    fn pump_until(mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready() {
            assert!(
                Instant::now() < deadline,
                "offscreen native menu fixture timed out"
            );
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let _ = MsgWaitForMultipleObjectsEx(None, 16, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
    }
}
#[cfg(test)]
pub(super) fn fixture_camera(owner: HWND) -> bool {
    let state = OPEN_MENU.with(|s| s.borrow().clone());
    let Some((win, p)) = state.filter(|(h, p)| {
        p.owner == owner
            && p.canvas.ready.get()
            && unsafe { GetForegroundWindow() } == *h
            && exclusive(*h, p)
    }) else {
        return false;
    };
    eprintln!("menu ready after {:?}, window {:?}", p.started.elapsed(),win);
    let (x, y, w, h) = layout(CAMERA);
    let lp = LPARAM(
        (scale(PAD + x + w / 2, p.scale) | (scale(PAD + y + h / 2, p.scale) << 16)) as isize,
    );
    unsafe {
        for kind in [WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP] {
            SendMessageW(win, kind, Some(WPARAM(0)), Some(lp));
        }
    }
    true
}
