//! Browser-owned presentation of the compact blank-area menu. Native
//! WebView2 event arguments own the resulting command IDs, never the page.
use super::MenuDocument;
#[path = "windows_compact_context_menu_visual.rs"]
mod visual;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
#[cfg(test)]
use windows::Win32::UI::Controls::ODS_DISABLED;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_FOCUS};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, SetActiveWindow, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("AetherCompactPageMenuNative");
const OPEN: u32 = WM_APP + 81;
const CLOSE: u32 = WM_APP + 82;
const TIMER: usize = 1;
const HOVER_TIMER: usize = 2;
const WIDTH: i32 = 240;
const HEIGHT: i32 = 90;
const ITEM: i32 = 30;
const SUBCLASS: usize = 0xa637;
const RING: COLORREF = COLORREF(0x00f0bc9b);
const CAMERA: usize = 3;
const INSPECT: usize = 4;

type Completion = Box<dyn FnOnce(Option<i32>)>;

#[derive(Clone, Copy, Default)]
struct Hover {
    previous: Option<usize>,
    current: Option<usize>,
    when: Option<Instant>,
}

impl Hover {
    fn opacity(self, index: usize) -> u8 {
        let progress = self
            .when
            .map_or(1.0, |when| (when.elapsed().as_secs_f32() * 10.0).min(1.0));
        let mut low = 0.0_f32;
        let mut high = 1.0_f32;
        for _ in 0..10 {
            let t = (low + high) * 0.5;
            let q = 1.0 - t;
            let x = 3.0 * q * q * t * 0.25 + 3.0 * q * t * t * 0.25 + t * t * t;
            if x < progress {
                low = t;
            } else {
                high = t;
            }
        }
        let t = (low + high) * 0.5;
        let q = 1.0 - t;
        let y = if progress >= 1.0 {
            1.0
        } else {
            3.0 * q * q * t * 0.10 + 3.0 * q * t * t + t * t * t
        };
        if self.current == Some(index) {
            (y * 255.0).round() as u8
        } else if self.previous == Some(index) {
            ((1.0 - y) * 255.0).round() as u8
        } else {
            0
        }
    }
}

fn hover(hwnd: HWND, p: &Popup, current: Option<usize>) {
    let previous = p.hover.get().current;
    if current != previous {
        p.hover.set(Hover {
            previous,
            current,
            when: Some(Instant::now()),
        });
        for i in [previous, current].into_iter().flatten() {
            let _ = unsafe { InvalidateRect(p.controls.get(i).copied(), None, false) };
        }
        let _ = unsafe { SetTimer(Some(hwnd), HOVER_TIMER, 15, None) };
    }
}

struct Row {
    label: Vec<u16>,
    id: Option<i32>,
}

struct Popup {
    owner: HWND,
    previous: Cell<HWND>,
    scale: u32,
    local: POINT,
    area: RECT,
    controls: Vec<HWND>,
    rows: Vec<Row>,
    fresh: Box<dyn Fn() -> bool>,
    done: RefCell<Option<Completion>>,
    visual: Rc<visual::Visual>,
    hover: Cell<Hover>,
    keyboard: Cell<bool>,
    started: Instant,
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

fn place(hwnd: HWND, p: &Popup, show: bool) -> bool {
    let w = scale(WIDTH, p.scale);
    let h = scale(HEIGHT, p.scale);
    let (x, y) = clamp_position(p.local, w, h, p.area);
    let radius = scale(24, p.scale);
    let mask = unsafe { CreateRoundRectRgn(0, 0, w + 1, h + 1, radius, radius) };
    if mask.0.is_null() {
        return false;
    }
    if unsafe { SetWindowRgn(hwnd, Some(mask), true) } == 0 {
        let _ = unsafe { DeleteObject(mask.into()) };
        return false;
    }
    let mut flags = SWP_NOACTIVATE;
    if show {
        flags |= SWP_SHOWWINDOW;
    }
    unsafe { SetWindowPos(hwnd, Some(HWND_TOP), x, y, w, h, flags) }.is_ok()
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
    let _ = unsafe { KillTimer(Some(hwnd), HOVER_TIMER) };
    let destroyed = unsafe { DestroyWindow(hwnd) }.is_ok();
    if destroyed && was_foreground {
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
                destroyed && unsafe { GetForegroundWindow() == p.owner } && (p.fresh)()
            }),
        );
    };
}

fn focus(hwnd: HWND, p: &Popup, from: usize, prev: bool) {
    let count = p.controls.len();
    for delta in 1..=count {
        let i = if prev {
            (from + count - delta) % count
        } else {
            (from + delta) % count
        };
        if i <= CAMERA || p.rows[i].id.is_some() {
            let _ = unsafe { SetFocus(Some(p.controls[i])) };
            return;
        }
    }
    let _ = unsafe { SetFocus(Some(hwnd)) };
}

fn paint_surface(window: HWND, canvas: HDC, p: &Popup) {
    let mut client = RECT::default();
    if unsafe { GetClientRect(window, &mut client) }.is_ok() {
        p.visual.panel(canvas, client);
    }
}

fn paint_row(draw: &DRAWITEMSTRUCT, p: &Popup, index: usize) {
    let focused = p.keyboard.get() && draw.itemState.0 & ODS_FOCUS.0 != 0;
    p.visual
        .button(draw.hDC, draw.rcItem, index, p.hover.get().opacity(index));
    if focused {
        // Pointer-open never inherits this accessibility indication.
        let mut proof = draw.rcItem;
        proof.left += 2;
        proof.right -= 2;
        proof.top += 2;
        proof.bottom -= 2;
        let brush = unsafe { CreateSolidBrush(RING) };
        if !brush.0.is_null() {
            let _ = unsafe { FrameRect(draw.hDC, &proof, brush) };
            let _ = unsafe { DeleteObject(brush.into()) };
        }
    }
}

fn keys(owner: HWND, p: &Popup, index: Option<usize>, key: u16) -> bool {
    if key == VK_ESCAPE.0 {
        finish(owner, None);
        return true;
    }
    if [VK_LEFT.0, VK_RIGHT.0, VK_UP.0, VK_DOWN.0, VK_TAB.0].contains(&key) {
        p.keyboard.set(true);
        let previous = key == VK_LEFT.0
            || key == VK_UP.0
            || (key == VK_TAB.0 && unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0);
        focus(
            owner,
            p,
            index.unwrap_or(if previous { 0 } else { INSPECT }),
            previous,
        );
        return true;
    }
    if key == VK_RETURN.0 {
        if let Some(index) = index {
            finish(owner, Some(index));
        } else {
            p.keyboard.set(true);
            focus(owner, p, INSPECT, false);
        }
        return true;
    }
    false
}

unsafe extern "system" fn button_proc(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    index: usize,
) -> LRESULT {
    if let Ok(owner) = unsafe { GetParent(hwnd) } {
        if let Some(p) = popup(owner) {
            match message {
                WM_KEYDOWN if keys(owner, &p, Some(index), w.0 as u16) => return LRESULT(0),
                WM_MOUSEMOVE => {
                    if p.hover.get().current != Some(index) {
                        hover(owner, &p, Some(index));
                        let mut ev = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0,
                        };
                        let _ = unsafe { TrackMouseEvent(&mut ev) };
                    }
                }
                0x02a3 /* WM_MOUSELEAVE */ if p.hover.get().current == Some(index) => hover(owner,&p,None),
                WM_LBUTTONDOWN => {
                    if p.keyboard.replace(false) {
                        let _ = unsafe { InvalidateRect(Some(hwnd),None,false) };
                    }
                }
                _ => {}
            }
        }
    }
    unsafe { DefSubclassProc(hwnd, message, w, l) }
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let p = popup(hwnd);
    match message {
        OPEN => {
            if let Some(p) = p {
                if unsafe { GetForegroundWindow() != p.owner }
                    || !exclusive(hwnd, &p)
                    || !place(hwnd, &p, true)
                {
                    finish(hwnd, None);
                } else {
                    p.previous.set(unsafe { GetFocus() });
                    if unsafe { GetForegroundWindow() == p.owner } {
                        let _ = unsafe { SetActiveWindow(hwnd) };
                    }
                    if unsafe { GetForegroundWindow() != hwnd }
                        || unsafe { SetTimer(Some(hwnd), TIMER, 100, None) } == 0
                    {
                        finish(hwnd, None);
                    } else {
                        let _ = unsafe { SetFocus(Some(hwnd)) };
                    }
                }
            }
        }
        WM_KEYDOWN if p.as_ref().is_some_and(|p| keys(hwnd, p, None, w.0 as u16)) => {}
        WM_TIMER if w.0 == HOVER_TIMER => {
            if let Some(p) = p.as_ref() {
                let hover = p.hover.get();
                for i in [hover.previous, hover.current].into_iter().flatten() {
                    let _ = unsafe { InvalidateRect(p.controls.get(i).copied(), None, false) };
                }
                if hover
                    .when
                    .is_none_or(|when| when.elapsed() >= Duration::from_millis(100))
                {
                    let _ = unsafe { KillTimer(Some(hwnd), HOVER_TIMER) };
                }
            }
        }
        CLOSE | WM_CLOSE | WM_CANCELMODE => finish(hwnd, None),
        WM_ACTIVATE if w.0 & 0xffff == WA_INACTIVE as usize => {
            let _ = unsafe { PostMessageW(Some(hwnd), CLOSE, WPARAM(0), LPARAM(0)) };
        }
        WM_TIMER => {
            if p.as_ref().is_some_and(|p| !exclusive(hwnd, p)) {
                finish(hwnd, None)
            }
        }
        WM_COMMAND if (w.0 >> 16) & 0xffff == BN_CLICKED as usize => {
            if let Some(p) = p {
                let Some(index) = (w.0 & 0xffff).checked_sub(1) else {
                    return LRESULT(0);
                };
                if p.controls.get(index).is_some_and(|h| h.0 as isize == l.0) {
                    finish(hwnd, Some(index));
                }
            }
        }
        WM_DRAWITEM if l.0 != 0 => {
            let Some(index) = w.0.checked_sub(1) else {
                return LRESULT(0);
            };
            if let Some(p) = p {
                let draw = unsafe { &*(l.0 as *const DRAWITEMSTRUCT) };
                if p.controls.get(index) == Some(&draw.hwndItem) {
                    paint_row(draw, &p, index);
                }
            }
            return LRESULT(1);
        }
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = unsafe { BeginPaint(hwnd, &mut paint) };
            if let Some(p) = p {
                paint_surface(hwnd, dc, &p);
            }
            let _ = unsafe { EndPaint(hwnd, &paint) };
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_NCDESTROY => {
            // External destruction must not strand the WebView2 deferral.
            let removed = OPEN_MENU.with(|slot| {
                if slot
                    .borrow()
                    .as_ref()
                    .is_some_and(|(window, _)| *window == hwnd)
                {
                    slot.borrow_mut().take().map(|(_, p)| p)
                } else {
                    None
                }
            });
            if let Some(p) = removed {
                if let Some(done) = p.done.borrow_mut().take() {
                    done(None);
                }
            }
            return unsafe { DefWindowProcW(hwnd, message, w, l) };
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
        .map(|label| Row {
            label: label.encode_utf16().collect(),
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

fn create(owner: HWND, dpi: u32, rows: &[Row]) -> Option<(HWND, Vec<HWND>)> {
    let instance = register()?;
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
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
    let mut controls = Vec::new();
    for (index, row) in rows.iter().take(INSPECT + 1).enumerate() {
        let mut title = row.label.clone();
        title.push(0);
        let (x, y, w, h) = layout(index);
        let mut style = WS_CHILD | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32);
        if index <= INSPECT {
            style |= WS_VISIBLE;
        }
        // The old Back/Forward buttons kept their appearance at history
        // boundaries and just closed the menu without acting.
        if index > CAMERA && row.id.is_none() {
            style |= WS_DISABLED;
        }
        let button = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("BUTTON"),
                PCWSTR(title.as_ptr()),
                style,
                scale(x, dpi),
                scale(y, dpi),
                scale(w, dpi),
                scale(h, dpi),
                Some(hwnd),
                Some(HMENU((index + 1) as *mut _)),
                Some(instance),
                None,
            )
        };
        match button {
            Ok(button)
                if unsafe {
                    SetWindowSubclass(button, Some(button_proc), SUBCLASS, index).as_bool()
                } =>
            {
                controls.push(button)
            }
            _ => {
                let _ = unsafe { DestroyWindow(hwnd) };
                return None;
            }
        }
    }
    Some((hwnd, controls))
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
        let visual = visual::Visual::load(dpi)?;
        let (window, controls) = create(doc.owner, dpi, &rows)?;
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
            controls,
            rows,
            fresh: Box::new(move || fresh.same_visible_document()),
            done: RefCell::new(Some(done)),
            visual,
            hover: Cell::new(Hover::default()),
            keyboard: Cell::new(false),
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

    #[test]
    fn compact_page_menu_layout_and_negative_monitor_geometry() {
        let slots: Vec<_> = (0..5).map(layout).collect();
        assert_eq!((WIDTH, HEIGHT), (240, 90));
        assert!(slots[..4]
            .windows(2)
            .all(|pair| pair[0].0 + pair[0].2 < pair[1].0));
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
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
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
            let dpi = std::env::var("AETHER_MENU_FIXTURE_DPI")
                .ok()
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(96);
            let (window, controls) = create(host, dpi, &rows).unwrap();
            let overlay = FixtureHost(window);
            let p = Popup {
                owner: host,
                previous: Cell::new(HWND::default()),
                scale: dpi,
                local: POINT { x: offscreen, y: 0 },
                area: RECT {
                    left: offscreen,
                    top: 0,
                    right: offscreen + 320,
                    bottom: 480,
                },
                controls,
                rows,
                fresh: Box::new(|| false),
                done: RefCell::new(None),
                visual: visual::Visual::load(dpi).unwrap(),
                hover: Cell::new(Hover::default()),
                keyboard: Cell::new(false),
                started: Instant::now(),
            };
            assert!(place(window, &p, false));
            let mut window_box = RECT::default();
            unsafe { GetWindowRect(window, &mut window_box) }.unwrap();
            assert_eq!(
                (
                    window_box.right - window_box.left,
                    window_box.bottom - window_box.top
                ),
                (scale(WIDTH, dpi), scale(HEIGHT, dpi))
            );
            assert!(window_box.left >= offscreen);
            assert_ne!(unsafe { GetForegroundWindow() }, window);
            let labels: Vec<_> = p
                .controls
                .iter()
                .map(|hwnd| {
                    let mut buf = [0u16; 64];
                    let len = unsafe { GetWindowTextW(*hwnd, &mut buf) } as usize;
                    String::from_utf16(&buf[..len]).unwrap()
                })
                .collect();
            assert_eq!(
                &labels[..5],
                &["Geri", "İleri", "Yenile", "Ekran görüntüsü al", "İncele"]
            );
            if label == "Normal" {
                if let Some(path) = std::env::var_os("AETHER_COMPACT_FIXTURE_PNG") {
                    write_fixture_image(window, &p, std::path::Path::new(&path));
                }
            }
            println!("COMPACT_NATIVE_PROFILE {label}: {labels:?}");
            profiles.push(labels);
            drop(overlay);
        }
        assert_eq!(profiles[0], profiles[1]);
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
                std::num::NonZeroIsize::new(self.0 .0 as isize).ok_or(HandleError::Unavailable)?;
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

    fn write_fixture_image(window: HWND, popup: &Popup, path: &std::path::Path) {
        // This is a render of our own chrome paint functions into a new memory
        // bitmap: never read or capture desktop, WebView or another window.
        let (width, height) = (scale(WIDTH, popup.scale), scale(HEIGHT, popup.scale));
        let format = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = unsafe { CreateCompatibleDC(None) };
        assert!(!dc.0.is_null());
        let mut bits = std::ptr::null_mut();
        let bmp =
            unsafe { CreateDIBSection(Some(dc), &format, DIB_RGB_COLORS, &mut bits, None, 0) }
                .unwrap();
        let old = unsafe { SelectObject(dc, bmp.into()) };
        paint_surface(window, dc, popup);
        for i in 0..=INSPECT {
            let (left, top, w, h) = layout(i);
            let sc = |v| scale(v, popup.scale);
            let draw = DRAWITEMSTRUCT {
                rcItem: RECT {
                    left: sc(left),
                    top: sc(top),
                    right: sc(left + w),
                    bottom: sc(top + h),
                },
                hDC: dc,
                itemState: if popup.rows[i].id.is_some() || i == CAMERA {
                    Default::default()
                } else {
                    ODS_DISABLED
                },
                ..Default::default()
            };
            paint_row(&draw, popup, i);
        }
        let _ = unsafe { GdiFlush() };
        let rendered =
            unsafe { std::slice::from_raw_parts(bits.cast::<u8>(), (width * height * 4) as usize) };
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for pixel in rendered.chunks_exact(4) {
            rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
        let _ = unsafe { SelectObject(dc, old) };
        let _ = unsafe { DeleteObject(bmp.into()) };
        let _ = unsafe { DeleteDC(dc) };
        let output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        let mut encoder = png::Encoder::new(output, width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&rgb)
            .unwrap();
    }
}
