//! A short-lived owned native popup covering one WebView's viewport. It
//! accepts only platform pointer input; it never asks the page for a selection.
use super::{MenuDocument, SinkKind};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateSolidBrush, DeleteObject, EndPaint, FillRect, FrameRect,
    InvalidateRect, SetBkMode, SetTextColor, TextOutW, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetFocus, ReleaseCapture, SetActiveWindow, SetCapture, SetFocus, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetForegroundWindow, GetWindow,
    GetWindowRect, IsChild, KillTimer, LoadCursorW, PostMessageW, RegisterClassW,
    SetLayeredWindowAttributes, SetTimer, SetWindowPos, GW_OWNER, HWND_TOP, IDC_CROSS, LWA_ALPHA,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, WM_APP, WM_CANCELMODE,
    WM_CAPTURECHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_NCDESTROY, WM_PAINT, WM_RBUTTONDOWN, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_POPUP,
};
const CLASS: PCWSTR = w!("AetherCaptureRegionNative");
const OPEN: u32 = WM_APP + 73;
const DEADLINE: Duration = Duration::from_secs(30);
const TIMER: usize = 1;

type Point = (i32, i32);

#[derive(Clone, Copy)]
pub(super) struct Region {
    pub(super) left: u32,
    pub(super) top: u32,
    pub(super) right: u32,
    pub(super) bottom: u32,
    pub(super) viewport_width: u32,
    pub(super) viewport_height: u32,
}

fn region(width: u32, height: u32, start: Point, end: Point) -> Option<Region> {
    let w = i32::try_from(width).ok()?;
    let h = i32::try_from(height).ok()?;
    let x1 = start.0.min(end.0).clamp(0, w) as u32;
    let y1 = start.1.min(end.1).clamp(0, h) as u32;
    let x2 = start.0.max(end.0).clamp(0, w) as u32;
    let y2 = start.1.max(end.1).clamp(0, h) as u32;
    if x2 <= x1 || y2 <= y1 {
        return None;
    }
    Some(Region {
        left: x1,
        top: y1,
        right: x2,
        bottom: y2,
        viewport_width: width,
        viewport_height: height,
    })
}

struct Picker {
    document: MenuDocument,
    destination: SinkKind,
    bounds: RECT,
    screen: RECT,
    original_focus: HWND,
    started: Instant,
    from: Option<Point>,
    to: Option<Point>,
}

thread_local! {
    static PICKERS: RefCell<HashMap<isize, Picker>> = RefCell::new(HashMap::new());
}

fn key(w: HWND) -> isize {
    w.0 as isize
}

fn translated_viewport(origin: POINT, bounds: RECT) -> Option<RECT> {
    let width = bounds.right.checked_sub(bounds.left)?;
    let height = bounds.bottom.checked_sub(bounds.top)?;
    if width <= 0 || height <= 0 {
        return None;
    }
    Some(RECT {
        left: origin.x,
        top: origin.y,
        right: origin.x.checked_add(width)?,
        bottom: origin.y.checked_add(height)?,
    })
}

fn screen_viewport(doc: &MenuDocument, bounds: RECT) -> Option<RECT> {
    let mut container = HWND::default();
    unsafe { doc.controller.ParentWindow(&mut container) }.ok()?;
    if container.0.is_null() {
        return None;
    }
    let mut start = POINT {
        x: bounds.left,
        y: bounds.top,
    };
    if !unsafe { ClientToScreen(container, &mut start) }.as_bool() {
        return None;
    }
    translated_viewport(start, bounds)
}

fn owner_or_picker_foreground(
    owner: HWND,
    picker: HWND,
    foreground: HWND,
    popup_owner: Option<HWND>,
) -> bool {
    !owner.0.is_null()
        && !picker.0.is_null()
        && popup_owner == Some(owner)
        && (foreground == owner || foreground == picker)
}

fn same_geometry(doc: &MenuDocument, bounds: RECT, screen: RECT) -> bool {
    super::viewport_bounds(&doc.controller) == Some(bounds)
        && screen_viewport(doc, bounds) == Some(screen)
}

fn still_selecting(
    window: HWND,
    doc: &MenuDocument,
    bounds: RECT,
    screen: RECT,
    started: Instant,
) -> bool {
    let mut overlay = RECT::default();
    if started.elapsed() > DEADLINE
        || !doc.same_visible_document()
        || !same_geometry(doc, bounds, screen)
        || unsafe { GetWindowRect(window, &mut overlay) }.is_err()
        || overlay != screen
    {
        return false;
    }
    let popup_owner = unsafe { GetWindow(window, GW_OWNER) }.ok();
    let foreground = unsafe { GetForegroundWindow() };
    owner_or_picker_foreground(doc.owner, window, foreground, popup_owner)
        && doc.same_logical_document()
}

fn active_picker(window: HWND) -> bool {
    // Don't hold a RefCell borrow while native calls might dispatch messages.
    let snapshot = PICKERS.with(|all| {
        all.borrow()
            .get(&key(window))
            .map(|p| (p.document.clone(), p.bounds, p.screen, p.started))
    });
    snapshot.is_some_and(|(doc, bounds, screen, started)| {
        still_selecting(window, &doc, bounds, screen, started)
    })
}

fn size(rect: RECT) -> (u32, u32) {
    (
        (rect.right - rect.left) as u32,
        (rect.bottom - rect.top) as u32,
    )
}

fn client_point(value: LPARAM) -> Point {
    let bits = value.0 as u32;
    (
        i32::from(bits as u16 as i16),
        i32::from((bits >> 16) as u16 as i16),
    )
}

fn finish(window: HWND, end: Option<Point>) {
    let picker = PICKERS.with(|all| all.borrow_mut().remove(&key(window)));
    let Some(picker) = picker else {
        return;
    };
    let selection = end
        .filter(|_| {
            still_selecting(
                window,
                &picker.document,
                picker.bounds,
                picker.screen,
                picker.started,
            )
        })
        .and_then(|end| {
            let (width, height) = size(picker.bounds);
            region(width, height, picker.from?, end)
        });
    unsafe {
        let _ = KillTimer(Some(window), TIMER);
        if GetCapture() == window {
            let _ = ReleaseCapture();
        }
        // Don't bring the browser forward if the user left for another app.
        if GetForegroundWindow() == window
            && GetWindow(window, GW_OWNER).ok() == Some(picker.document.owner)
        {
            let _ = SetActiveWindow(picker.document.owner);
        }
        if DestroyWindow(window).is_err() {
            return;
        }
    }
    // The popup is gone. Only the original browser HWND can grant capture,
    // not the popup exception that lets the human use its native drag UI.
    if let Some(selection) = selection {
        if picker.document.same_live_document()
            && same_geometry(&picker.document, picker.bounds, picker.screen)
        {
            if !picker.original_focus.0.is_null()
                && unsafe { IsChild(picker.document.owner, picker.original_focus).as_bool() }
            {
                let _ = unsafe { SetFocus(Some(picker.original_focus)) };
            }
            super::capture_region(
                picker.document,
                picker.bounds,
                selection,
                picker.destination,
            );
        }
    }
}

fn paint(window: HWND) {
    let area = PICKERS.with(|all| {
        let all = all.borrow();
        let picker = all.get(&key(window))?;
        let (width, height) = size(picker.bounds);
        region(width, height, picker.from?, picker.to?)
    });
    let mut dirty = PAINTSTRUCT::default();
    let canvas = unsafe { BeginPaint(window, &mut dirty) };
    if !canvas.0.is_null() {
        let mut client = RECT::default();
        if unsafe { GetClientRect(window, &mut client) }.is_ok() {
            unsafe {
                let tint = CreateSolidBrush(COLORREF(0x000d1117));
                if !tint.0.is_null() {
                    let _ = FillRect(canvas, &client, tint);
                    let _ = DeleteObject(tint.into());
                }
                if let Some(area) = area {
                    let border = CreateSolidBrush(COLORREF(0x00ffffff));
                    if !border.0.is_null() {
                        let outline = RECT {
                            left: area.left as i32,
                            top: area.top as i32,
                            right: area.right as i32,
                            bottom: area.bottom as i32,
                        };
                        let _ = FrameRect(canvas, &outline, border);
                        let _ = DeleteObject(border.into());
                    }
                }
                let _ = SetBkMode(canvas, TRANSPARENT);
                let _ = SetTextColor(canvas, COLORREF(0x00ffffff));
                let text: Vec<_> = "Alanı sürükle • Esc: iptal".encode_utf16().collect();
                let _ = TextOutW(canvas, 14, 16, &text);
            }
        }
    }
    let _ = unsafe { EndPaint(window, &dirty) };
}

unsafe extern "system" fn handle(
    window: HWND,
    event: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match event {
        OPEN => {
            let owner =
                PICKERS.with(|all| all.borrow().get(&key(window)).map(|p| p.document.owner));
            let ready = owner.is_some_and(|owner| unsafe { GetForegroundWindow() == owner })
                && active_picker(window);
            if !ready
                || unsafe {
                    SetWindowPos(
                        window,
                        Some(HWND_TOP),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE,
                    )
                }
                .is_err()
            {
                finish(window, None);
            } else {
                let previous = unsafe { GetFocus() };
                PICKERS.with(|all| {
                    if let Some(picker) = all.borrow_mut().get_mut(&key(window)) {
                        picker.original_focus = previous;
                    }
                });
                // Same GUI thread, after checking that its owner is foreground.
                // Never raise an unrelated or background application's window.
                if !owner.is_some_and(|owner| unsafe { GetForegroundWindow() == owner }) {
                    finish(window, None);
                    return LRESULT(0);
                }
                let _ = unsafe { SetActiveWindow(window) };
                let _ = unsafe { SetFocus(Some(window)) };
                if unsafe { GetFocus() != window || GetForegroundWindow() != window }
                    || !active_picker(window)
                    || unsafe { SetTimer(Some(window), TIMER, 200, None) } == 0
                {
                    finish(window, None);
                }
            }
        }
        WM_LBUTTONDOWN => {
            let admitted = active_picker(window)
                && PICKERS.with(|all| {
                    let mut all = all.borrow_mut();
                    let Some(picker) = all.get_mut(&key(window)) else {
                        return false;
                    };
                    let p = client_point(lparam);
                    picker.from = Some(p);
                    picker.to = Some(p);
                    true
                });
            if admitted {
                let _ = unsafe { SetCapture(window) };
                if unsafe { GetCapture() } != window {
                    finish(window, None);
                }
            } else {
                finish(window, None);
            }
        }
        WM_MOUSEMOVE => {
            let dragging = PICKERS.with(|all| {
                let mut all = all.borrow_mut();
                let Some(p) = all.get_mut(&key(window)).filter(|p| p.from.is_some()) else {
                    return false;
                };
                p.to = Some(client_point(lparam));
                true
            });
            if dragging {
                let _ = unsafe { InvalidateRect(Some(window), None, false) };
            }
        }
        WM_LBUTTONUP => {
            let released_here = unsafe { GetCapture() } == window;
            finish(window, released_here.then_some(client_point(lparam)));
        }
        WM_TIMER => {
            if !active_picker(window) {
                finish(window, None);
            }
        }
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => finish(window, None),
        WM_RBUTTONDOWN | WM_KILLFOCUS | WM_CANCELMODE | WM_CAPTURECHANGED => finish(window, None),
        WM_NCDESTROY => {
            PICKERS.with(|all| {
                all.borrow_mut().remove(&key(window));
            });
            return unsafe { DefWindowProcW(window, event, wparam, lparam) };
        }
        WM_PAINT => paint(window),
        WM_ERASEBKGND => return LRESULT(1),
        _ => return unsafe { DefWindowProcW(window, event, wparam, lparam) },
    }
    LRESULT(0)
}

fn instance() -> Option<HINSTANCE> {
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    let instance = HINSTANCE(unsafe { GetModuleHandleW(None) }.ok()?.0);
    let ready = *REGISTERED.get_or_init(|| {
        let class = WNDCLASSW {
            lpfnWndProc: Some(handle),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: unsafe { LoadCursorW(None, IDC_CROSS) }.unwrap_or_default(),
            ..Default::default()
        };
        (unsafe { RegisterClassW(&class) }) != 0
    });
    ready.then_some(instance)
}

pub(super) fn select(document: MenuDocument, destination: SinkKind) -> Option<()> {
    if !document.same_live_document() {
        return None;
    }
    if PICKERS.with(|all| !all.borrow().is_empty()) {
        return None;
    }
    let bounds = super::viewport_bounds(&document.controller)?;
    let screen = screen_viewport(&document, bounds)?;
    let (width, height) = size(screen);
    // Layered child windows have an unreliable pointer path on Windows.
    // Use a modeless top-level popup owned by the exact Aether window.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW,
            CLASS,
            w!(""),
            WS_POPUP,
            screen.left,
            screen.top,
            width as i32,
            height as i32,
            Some(document.owner),
            None,
            Some(instance()?),
            None,
        )
    }
    .ok()?;
    if (unsafe { SetLayeredWindowAttributes(window, COLORREF(0), 155, LWA_ALPHA) }).is_err() {
        let _ = unsafe { DestroyWindow(window) };
        return None;
    }
    PICKERS.with(|all| {
        all.borrow_mut().insert(
            key(window),
            Picker {
                document,
                destination,
                bounds,
                screen,
                original_focus: HWND::default(),
                started: Instant::now(),
                from: None,
                to: None,
            },
        );
    });
    // The native context menu finishes before this overlay accepts focus.
    if unsafe { PostMessageW(Some(window), OPEN, WPARAM(0), LPARAM(0)) }.is_err() {
        finish(window, None);
        return None;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_screenshot_region_normalizes_reverse_pointer_drag_and_bounds() {
        let area = region(640, 480, (320, 300), (-30, 710)).unwrap();
        assert_eq!(
            (area.left, area.top, area.right, area.bottom),
            (0, 300, 320, 480)
        );
        assert!(region(640, 480, (20, 30), (20, 40)).is_none());
    }

    #[test]
    fn native_screenshot_region_popup_origin_preserves_negative_monitor_coordinates() {
        let client = RECT {
            left: 4,
            top: 10,
            right: 804,
            bottom: 610,
        };
        assert_eq!(
            translated_viewport(POINT { x: -1630, y: 52 }, client),
            Some(RECT {
                left: -1630,
                top: 52,
                right: -830,
                bottom: 652
            })
        );
        assert!(translated_viewport(POINT { x: i32::MAX, y: 52 }, client).is_none());
    }

    #[test]
    fn native_screenshot_region_foreground_exception_is_exact_owned_popup_only() {
        // Synthetic identities only: not real Windows handles.
        let owner = HWND(1usize as *mut _);
        let popup = HWND(2usize as *mut _);
        let outside = HWND(3usize as *mut _);
        assert!(owner_or_picker_foreground(owner, popup, owner, Some(owner)));
        assert!(owner_or_picker_foreground(owner, popup, popup, Some(owner)));
        assert!(!owner_or_picker_foreground(
            owner,
            popup,
            outside,
            Some(owner)
        ));
        assert!(!owner_or_picker_foreground(
            owner,
            popup,
            popup,
            Some(outside)
        ));
    }
}
