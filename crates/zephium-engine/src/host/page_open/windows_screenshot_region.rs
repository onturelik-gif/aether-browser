//! A short-lived owned native popup covering one WebView's viewport. It
//! accepts only platform pointer input; it never asks the page for a selection.
use super::{MenuDocument, PickerArea, PickerChoice, PickerMetrics, SinkKind};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
#[path = "windows_picker_composition.rs"]
pub(super) mod picker_composition;
use picker_composition::{Frame, Surface};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    CreateSolidBrush, DeleteDC, DeleteObject, EndPaint, FillRect, FrameRect, GdiFlush,
    GetTextExtentPoint32W, InvalidateRect, SelectObject, SetBkMode, SetTextColor, TextOutW,
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    BLENDFUNCTION, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetFocus, GetKeyState, ReleaseCapture, SetActiveWindow, SetCapture, SetFocus,
    TrackMouseEvent, TRACKMOUSEEVENT, TME_LEAVE, VK_ESCAPE, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetForegroundWindow, GetWindow,
    GetWindowRect, IsChild, KillTimer, LoadCursorW, PostMessageW, RegisterClassW, SetCursor,
    SetLayeredWindowAttributes, SetTimer, SetWindowPos, UpdateLayeredWindow, GW_OWNER,
    HTTRANSPARENT, HWND_TOP, IDC_ARROW, IDC_CROSS, LWA_ALPHA, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, ULW_ALPHA, WM_APP, WM_CANCELMODE, WM_CAPTURECHANGED, WM_ERASEBKGND,
    WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCDESTROY, WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
};
const CLASS: PCWSTR = w!("AetherCaptureRegionNative");
const OPEN: u32 = WM_APP + 73;
const DEADLINE: Duration = Duration::from_secs(30);
const TIMER: usize = 1;
const STARTUP_TIMER: usize = 2;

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
    scale: u32,
    interactive: Option<Interactive>,
    visual: Option<PickerVisual>,
}

struct PickerVisual {
    alive: Rc<Cell<bool>>,
    surface: Option<Rc<Surface>>,
    loaded: bool,
    inflight: bool,
    wanted: Option<String>,
    revision: u32,
    frame: Option<Frame>,
    pressed: Option<(u32, PickerButton)>,
}
impl Drop for PickerVisual {
    fn drop(&mut self) { self.alive.set(false); }
}
impl PickerVisual {
    fn new() -> Self {
        Self {
            alive: Rc::new(Cell::new(true)), surface: None, loaded: false, inflight: false,
            wanted: None, revision: 0, frame: None, pressed: None,
        }
    }
}
thread_local! {
    static PICKERS: RefCell<HashMap<isize, Picker>> = RefCell::new(HashMap::new());
}

const CLICK_FLOOR: f64 = 6.0;
const LAYER_MAX_PIXELS: usize = 24_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PickerButton {
    Full,
    Visible,
    Cancel,
    Copy,
    Save,
    Again,
}

#[derive(Clone, Default)]
struct Interactive {
    metrics: Option<PickerMetrics>,
    anchor: Option<(f64, f64)>,
    tail: Option<(f64, f64)>,
    pointer: Point,
    dragging: bool,
    settling: bool,
    pending: bool,
    scroll_ack: Option<Instant>,
    wheel: (f64, f64),
    hover: Option<PickerButton>,
    pressed: Option<PickerButton>,
    keyboard: Option<PickerButton>,
}

impl Interactive {
    fn css_point(&self, bounds: RECT, point: Point) -> Option<(f64, f64)> {
        let m = self.metrics?;
        let (w, h) = size(bounds);
        if w == 0 || h == 0 {
            return None;
        }
        let x = m.width * f64::from(point.0.clamp(0, w as i32)) / f64::from(w);
        let y = m.height * f64::from(point.1.clamp(0, h as i32)) / f64::from(h);
        Some((x, y))
    }

    fn page_point(&self, bounds: RECT, point: Point) -> Option<(f64, f64)> {
        let m = self.metrics?;
        let (x, y) = self.css_point(bounds, point)?;
        Some((
            (x + m.x).clamp(0.0, m.document_width),
            (y + m.y).clamp(0.0, m.document_height),
        ))
    }

    fn area(&self, floor: f64) -> Option<PickerArea> {
        let (x1, y1) = self.anchor?;
        let (x2, y2) = self.tail?;
        let (width, height) = ((x2 - x1).abs(), (y2 - y1).abs());
        (width >= floor && height >= floor).then_some(PickerArea {
            left: x1.min(x2),
            top: y1.min(y2),
            width,
            height,
        })
    }

    fn visible_box(&self, bounds: RECT) -> Option<RECT> {
        let m = self.metrics?;
        let area = self.area(4.0)?;
        let (w, h) = size(bounds);
        let px = |x: f64| (x * f64::from(w) / m.width).round() as i32;
        let py = |y: f64| (y * f64::from(h) / m.height).round() as i32;
        Some(r(
            px(area.left - m.x),
            py(area.top - m.y),
            px(area.left + area.width - m.x),
            py(area.top + area.height - m.y),
        ))
    }

    fn set_pointer(&mut self, bounds: RECT, pointer: Point) {
        self.pointer = pointer;
        if self.dragging {
            self.tail = self.page_point(bounds, pointer);
        }
    }

    fn reset_selection(&mut self) {
        self.anchor = None;
        self.tail = None;
        self.dragging = false;
        self.settling = false;
        self.hover = None;
        self.pressed = None;
        self.keyboard = None;
    }

    fn edge_delta(&self, bounds: RECT) -> (f64, f64) {
        if !self.dragging {
            return (0.0, 0.0);
        }
        let Some((x, y)) = self.css_point(bounds, self.pointer) else {
            return (0.0, 0.0);
        };
        let Some(m) = self.metrics else {
            return (0.0, 0.0);
        };
        let edge = |v: f64, extent: f64| {
            let edge = 64.0_f64.min(extent * 0.2);
            if v < edge {
                -(6.0 + 24.0 * (edge - v) / edge)
            } else if v > extent - edge {
                6.0 + 24.0 * (v - extent + edge) / edge
            } else {
                0.0
            }
        };
        (edge(x, m.width), edge(y, m.height))
    }
}

fn r(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

fn contains(rect: RECT, point: Point) -> bool {
    point.0 >= rect.left && point.0 < rect.right && point.1 >= rect.top && point.1 < rect.bottom
}

#[derive(Clone, Copy)]
struct Control {
    action: PickerButton,
    label: &'static str,
    rect: RECT,
    primary: bool,
}

struct Layout {
    top: RECT,
    hint: RECT,
    hint_second: Option<RECT>,
    actions: Option<RECT>,
    controls: Vec<Control>,
}

fn layout(bounds: RECT, ui: &Interactive, scale: u32) -> Layout {
    // CSS measurements are in hundredths of a DIP; round each edge, not each
    // width, to keep the legacy flex alignment stable at fractional Windows DPI.
    let css = |n: i32| (n * scale as i32 + 4_800) / 9_600;
    let s = |n: i32| css(n * 100);
    let (w, h) = size(bounds);
    let (w, h) = (w as i32, h as i32);
    let inset = s(8).min(w / 20);
    let wide = w >= css(59_434) + 2 * inset;
    let two_hint_lines = !wide && h >= s(133);
    let top_w = if wide {
        css(59_434)
    } else {
        (w - 2 * inset).min(s(335))
    };
    let top_x = (w - top_w) / 2;
    let top_y = s(16).min(h / 6);
    let top_h = s(if two_hint_lines { 75 } else { 42 }).min((h - top_y).max(0));
    let top = r(top_x, top_y, top_x + top_w, top_y + top_h);

    let top_specs = [
        (PickerButton::Full, "Tüm Sayfa", 8_269),
        (PickerButton::Visible, "Görünür Alan", 9_889),
        (PickerButton::Cancel, "İptal", 4_667),
    ];
    let mut controls = Vec::with_capacity(7);
    let (hint, hint_second) = if wide {
        (
            r(
                top.left + s(15),
                top.top + s(13),
                top.left + css(32_710),
                top.top + s(29),
            ),
            None,
        )
    } else if two_hint_lines {
        (
            r(
                top.left + inset,
                top.top + s(8),
                top.right - inset,
                top.top + s(24),
            ),
            Some(r(
                top.left + inset,
                top.top + s(24),
                top.right - inset,
                top.top + s(40),
            )),
        )
    } else {
        (RECT::default(), None)
    };
    let top_gap = s(8);
    let top_widths = widths(&top_specs, (top_w - 2 * inset - top_gap * 2).max(0), css);
    let top_group = top_widths.iter().sum::<i32>() + top_gap * 2;
    let mut top_left_css = 33_909;
    let mut top_left_px = top.left + (top_w - top_group) / 2;
    let top_btn_y = (top.top + s(if two_hint_lines { 41 } else { 8 })).min(top.bottom);
    let top_btn_end = (top_btn_y + s(26)).min(top.bottom);
    for ((action, label, css_width), width) in top_specs.into_iter().zip(top_widths) {
        let (left, right) = if wide {
            let left = top.left + css(top_left_css);
            top_left_css += css_width + 800;
            (left, top.left + css(top_left_css - 800))
        } else {
            let left = top_left_px;
            top_left_px += width + top_gap;
            (left, left + width)
        };
        controls.push(Control {
            action,
            label,
            rect: r(left, top_btn_y, right, top_btn_end),
            primary: false,
        });
    }

    let mut actions = None;
    if !ui.dragging && !ui.settling && ui.area(CLICK_FLOOR).is_some() {
        let selection = ui.visible_box(bounds).unwrap_or_default();
        let bar_w = (w - inset * 2).min(css(38_144));
        let stacked = bar_w < css(38_144) && h >= s(154);
        let bar_h = s(if stacked { 72 } else { 40 }).min(h);
        let left_margin = s(12).min(inset.max(w / 50));
        let right_limit = (w - bar_w - left_margin).max(left_margin.min((w - bar_w).max(0)));
        let left_margin = left_margin.min(right_limit);
        let x = (selection.right - s(310)).clamp(left_margin, right_limit);
        let below = selection.bottom.saturating_add(s(10));
        let proposed_y = if below <= h - bar_h.max(s(40)) - s(14) {
            below
        } else {
            selection.top.saturating_sub(bar_h + s(8)).max(s(68))
        };
        let visible_bottom = (h - bar_h).max(0);
        let y = proposed_y.clamp(
            s(68).max(top.bottom + s(3)).min(visible_bottom),
            visible_bottom,
        );
        let bar = r(x, y, x + bar_w, y + bar_h);
        let specs = [
            (PickerButton::Copy, "Panoya Kopyala", 11_470),
            (PickerButton::Save, "PNG Kaydet", 9_136),
            (PickerButton::Again, "Yeniden Seç", 9_270),
            (PickerButton::Cancel, "İptal", 4_667),
        ];
        let gap = s(6);
        let pad = s(9).min(bar_w / 12);
        let button_widths = widths(&specs, (bar_w - pad * 2 - gap * 3).max(0), css);
        let mut left_css = 900;
        let mut left_px = bar.left + pad;
        for (index, ((action, label, css_width), width)) in
            specs.into_iter().zip(button_widths).enumerate()
        {
            let primary = action == PickerButton::Copy;
            let button_height = s(if primary { 24 } else { 26 }).min(bar_h);
            let button_top = if stacked {
                bar.top + s(7 + 32 * (index / 2) as i32) + (s(26) - button_height) / 2
            } else {
                bar.top + (bar_h - button_height) / 2
            };
            let (left, right) = if stacked {
                let column_width = ((bar_w - pad * 2 - gap) / 2).max(0);
                let left = bar.left + pad + (column_width + gap) * (index % 2) as i32;
                (left, left + column_width)
            } else if bar_w == css(38_144) {
                let left = bar.left + css(left_css);
                left_css += css_width + 600;
                (left, bar.left + css(left_css - 600))
            } else {
                let left = left_px;
                left_px += width + gap;
                (left, left + width)
            };
            controls.push(Control {
                action,
                label,
                rect: r(left, button_top, right, button_top + button_height),
                primary,
            });
        }
        actions = Some(bar);
    }
    Layout {
        top,
        hint,
        hint_second,
        actions,
        controls,
    }
}

fn widths<const N: usize>(
    specs: &[(PickerButton, &'static str, i32); N],
    budget: i32,
    scale: impl Fn(i32) -> i32,
) -> [i32; N] {
    let desired = specs.map(|spec| scale(spec.2));
    let total = desired.iter().sum::<i32>().max(1);
    if total <= budget {
        desired
    } else {
        desired.map(|w| w * budget / total)
    }
}

fn pick_control(bounds: RECT, ui: &Interactive, scale: u32, point: Point) -> Option<PickerButton> {
    layout(bounds, ui, scale)
        .controls
        .into_iter()
        .rev()
        .find(|control| contains(control.rect, point))
        .map(|control| control.action)
}

struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    pixels: *mut u32,
    width: i32,
    height: i32,
}

impl Dib {
    fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0
            || height <= 0
            || (width as usize).checked_mul(height as usize)? > LAYER_MAX_PIXELS
        {
            return None;
        }
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.0.is_null() {
            return None;
        }
        let info = BITMAPINFO {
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
        let mut bits = std::ptr::null_mut();
        let bitmap = match unsafe {
            CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        } {
            Ok(bitmap) if !bits.is_null() => bitmap,
            Ok(bitmap) => {
                unsafe {
                    let _ = DeleteObject(bitmap.into());
                    let _ = DeleteDC(dc);
                }
                return None;
            }
            Err(_) => {
                unsafe {
                    let _ = DeleteDC(dc);
                }
                return None;
            }
        };
        let previous = unsafe { SelectObject(dc, bitmap.into()) };
        if previous.0.is_null() || previous.0 as isize == -1 {
            unsafe {
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(dc);
            }
            return None;
        }
        Some(Self {
            dc,
            bitmap,
            previous,
            pixels: bits.cast(),
            width,
            height,
        })
    }

    fn pixels(&mut self) -> &mut [u32] {
        // The selected top-down 32-bit DIB owns width×height writable pixels.
        unsafe {
            std::slice::from_raw_parts_mut(self.pixels, self.width as usize * self.height as usize)
        }
    }

    fn rounded(&mut self, rect: RECT, radius: i32, color: u32, replace: bool) {
        let (width, height) = (self.width, self.height);
        let radius = radius.clamp(
            0,
            ((rect.right - rect.left).min(rect.bottom - rect.top) / 2).max(0),
        );
        let pixels = self.pixels();
        for y in rect.top.max(0)..rect.bottom.min(height) {
            let dy = (rect.top + radius - y - 1)
                .max(y - (rect.bottom - radius))
                .max(0);
            let inset = if radius > 0 && dy > 0 {
                radius - ((radius * radius - dy * dy).max(0) as f64).sqrt() as i32
            } else {
                0
            };
            let x0 = (rect.left + inset).clamp(0, width);
            let x1 = (rect.right - inset).clamp(0, width);
            if x0 >= x1 {
                continue;
            }
            let line = &mut pixels[(y * width + x0) as usize..(y * width + x1) as usize];
            if replace || color >> 24 == 255 {
                line.fill(color);
            } else {
                for px in line {
                    *px = blend(color, *px);
                }
            }
        }
    }

    fn panel(&mut self, rect: RECT, radius: i32, fill: u32, border: u32, stroke: i32) {
        if fill != 0 {
            self.rounded(rect, radius, fill, false);
        }
        if border == 0 || stroke <= 0 {
            return;
        }
        self.shade(rect, radius, |sd, _, _| {
            let coverage =
                (0.5 - sd).clamp(0.0, 1.0) - (0.5 - sd - f64::from(stroke)).clamp(0.0, 1.0);
            scale_alpha(border, coverage)
        });
    }

    fn gradient(&mut self, rect: RECT, radius: i32, start: u32, end: u32) {
        let span = f64::from((rect.right - rect.left + rect.bottom - rect.top).max(1));
        self.shade(rect, radius, |sd, x, y| {
            let t = (f64::from(x - rect.left + y - rect.top) + 1.0) / span;
            let lift = |shift| {
                let a = ((start >> shift) & 255u32) as f64;
                let b = ((end >> shift) & 255u32) as f64;
                (a + (b - a) * t).round() as u32
            };
            let rgb = (lift(16) << 16) | (lift(8) << 8) | lift(0);
            premul(rgb, ((0.5 - sd).clamp(0.0, 1.0) * 255.0).round() as u8)
        });
    }

    fn shade(&mut self, rect: RECT, radius: i32, sample: impl Fn(f64, i32, i32) -> u32) {
        let (width, height) = (self.width, self.height);
        let pixels = self.pixels();
        let shape = RoundedBox::new(rect, radius);
        for y in rect.top.max(0)..rect.bottom.min(height) {
            for x in rect.left.max(0)..rect.right.min(width) {
                let c = sample(shape.distance(x, y), x, y);
                if c >> 24 > 0 {
                    let p = &mut pixels[(y * width + x) as usize];
                    *p = blend(c, *p);
                }
            }
        }
    }

    fn soft_shadow(
        &mut self,
        rect: RECT,
        radius: i32,
        blur: i32,
        offset_y: i32,
        rgb: u32,
        alpha: u8,
    ) {
        if blur <= 0 || rect.left >= rect.right || rect.top >= rect.bottom {
            return;
        }
        let (width, height) = (self.width, self.height);
        let rect2 = RECT {
            top: rect.top.saturating_add(offset_y),
            bottom: rect.bottom.saturating_add(offset_y),
            ..rect
        };
        let shape = RoundedBox::new(rect2, radius);
        // A native approximation of CSS's Gaussian penumbra without reading
        // any underlying page pixels. Bound the work to its nontransparent rim.
        let spread = blur + blur / 2;
        let left = rect2.left.saturating_sub(spread).clamp(0, width);
        let right = rect2.right.saturating_add(spread).clamp(0, width);
        let top = rect2.top.saturating_sub(spread).clamp(0, height);
        let bottom = rect2.bottom.saturating_add(spread).clamp(0, height);
        let sigma = f64::from(blur) * 0.5;
        let pixels = self.pixels();
        for y in top..bottom {
            // Don't shade the area covered by the original rounded box.
            let mid_y =
                y >= rect.top.saturating_add(radius) && y < rect.bottom.saturating_sub(radius);
            let mid_left = rect.left.saturating_add(radius).clamp(left, right);
            let mid_right = rect.right.saturating_sub(radius).clamp(left, right);
            let (x1, x2) = if mid_y && mid_left < mid_right {
                (mid_left, mid_right)
            } else {
                (right, right)
            };
            for x in (left..x1).chain(x2..right) {
                let d = shape.distance(x, y) / sigma;
                let t = 1.0 / (1.0 + 0.231_641_9 * d.abs());
                let tail = 0.398_942_28
                    * (-0.5 * d * d).exp()
                    * t
                    * (0.319_381_53
                        + t * (-0.356_563_782
                            + t * (1.781_477_937 + t * (-1.821_255_978 + t * 1.330_274_429))));
                let fraction = if d < 0.0 { 1.0 - tail } else { tail };
                let a = (fraction * f64::from(alpha)).round() as u8;
                if a > 0 {
                    let p = &mut pixels[(y * width + x) as usize];
                    *p = blend(premul(rgb, a), *p);
                }
            }
        }
    }

    fn text_width(&self, label: &str, font_centi_px: i32, weight: i32, family: PCWSTR) -> i32 {
        let scaled = (font_centi_px * TEXT_SS + 50) / 100;
        let font = paint_font(scaled, weight, family);
        let fallback = || (label.chars().count() as i32 + 1) * font_centi_px / 200;
        if font.0.is_null() {
            return fallback();
        }
        let text: Vec<u16> = label.encode_utf16().collect();
        let mut extent = SIZE::default();
        unsafe {
            let old = SelectObject(self.dc, font.into());
            let ok = GetTextExtentPoint32W(self.dc, &text, &mut extent).as_bool();
            if !old.0.is_null() && old.0 as isize != -1 {
                let _ = SelectObject(self.dc, old);
            }
            let _ = DeleteObject(font.into());
            if ok {
                (extent.cx + TEXT_SS / 2) / TEXT_SS
            } else {
                fallback()
            }
        }
    }

    fn text(
        &mut self,
        rect: RECT,
        label: &str,
        font_px: i32,
        weight: i32,
        centered: bool,
        rgb: u32,
    ) {
        self.text_with_family(
            rect,
            label,
            font_px * 100,
            weight,
            centered,
            rgb,
            w!("Segoe UI"),
        );
    }

    fn text_with_family(
        &mut self,
        rect: RECT,
        label: &str,
        font_centi_px: i32,
        weight: i32,
        centered: bool,
        rgb: u32,
        family: PCWSTR,
    ) {
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        if w < 3 || h < 8 {
            return;
        }
        // GDI's nominally antialiased tiny glyphs can be bilevel on a layered
        // surface. Raster the actual Windows CSS font at quarter-pixel
        // resolution, then composite its scalar coverage over the popup.
        let (sw, sh) = (w * TEXT_SS, h * TEXT_SS);
        let Some(mut mask) = Self::new(sw, sh) else {
            return;
        };
        mask.pixels().fill(0);
        let font = paint_font((font_centi_px * TEXT_SS + 50) / 100, weight, family);
        if font.0.is_null() {
            return;
        }
        let previous = unsafe { SelectObject(mask.dc, font.into()) };
        if previous.0.is_null() || previous.0 as isize == -1 {
            let _ = unsafe { DeleteObject(font.into()) };
            return;
        }
        let text: Vec<u16> = label.encode_utf16().collect();
        let mut extent = SIZE::default();
        unsafe {
            let _ = SetBkMode(mask.dc, TRANSPARENT);
            let _ = SetTextColor(mask.dc, COLORREF(0x00ff_ffff));
            let _ = GetTextExtentPoint32W(mask.dc, &text, &mut extent);
            let x = if centered {
                ((sw - extent.cx) / 2).max(0)
            } else {
                0
            };
            let _ = TextOutW(mask.dc, x, ((sh - extent.cy) / 2).max(0), &text);
            let _ = GdiFlush();
            let _ = SelectObject(mask.dc, previous);
            let _ = DeleteObject(font.into());
        }
        let (width, height) = (self.width, self.height);
        let dst = self.pixels();
        let coverage = mask.pixels();
        for y in rect.top.max(0)..rect.bottom.min(height) {
            let start_y = (y - rect.top) * TEXT_SS;
            for x in rect.left.max(0)..rect.right.min(width) {
                let start_x = (x - rect.left) * TEXT_SS;
                let mut sum = 0;
                for sub_y in start_y..start_y + TEXT_SS {
                    let start = (sub_y * sw + start_x) as usize;
                    sum += coverage[start..start + TEXT_SS as usize]
                        .iter()
                        .map(|px| *px & 255)
                        .sum::<u32>();
                }
                let n = (TEXT_SS * TEXT_SS) as u32;
                let alpha = ((sum + n / 2) / n) as u8;
                if alpha != 0 {
                    let px = &mut dst[(y * width + x) as usize];
                    *px = blend(premul(rgb, alpha), *px);
                }
            }
        }
    }
}

const TEXT_SS: i32 = 4;

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

struct RoundedBox {
    cx: f64,
    cy: f64,
    width: f64,
    height: f64,
    radius: f64,
}

impl RoundedBox {
    fn new(rect: RECT, radius: i32) -> Self {
        let (left, top, right, bottom) = (
            f64::from(rect.left),
            f64::from(rect.top),
            f64::from(rect.right),
            f64::from(rect.bottom),
        );
        let (width, height) = ((right - left) * 0.5, (bottom - top) * 0.5);
        Self {
            cx: (left + right) * 0.5,
            cy: (top + bottom) * 0.5,
            width,
            height,
            radius: f64::from(radius).min(width.min(height).max(0.0)),
        }
    }

    fn distance(&self, x: i32, y: i32) -> f64 {
        let dx = (f64::from(x) + 0.5 - self.cx).abs() - self.width + self.radius;
        let dy = (f64::from(y) + 0.5 - self.cy).abs() - self.height + self.radius;
        dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - self.radius
    }
}

fn scale_alpha(color: u32, coverage: f64) -> u32 {
    let channel = |shift| ((((color >> shift) & 255u32) as f64 * coverage).round() as u32) << shift;
    channel(24) | channel(16) | channel(8) | channel(0)
}

fn paint_font(font_px: i32, weight: i32, family: PCWSTR) -> windows::Win32::Graphics::Gdi::HFONT {
    unsafe {
        CreateFontW(
            -font_px,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            0,
            family,
        )
    }
}

fn premul(rgb: u32, alpha: u8) -> u32 {
    let a = u32::from(alpha);
    let mul = |x: u32| (x * a + 127) / 255;
    (a << 24) | (mul((rgb >> 16) & 255) << 16) | (mul((rgb >> 8) & 255) << 8) | mul(rgb & 255)
}

fn blend(src: u32, dst: u32) -> u32 {
    let inverse = 255 - (src >> 24);
    let channel =
        |shift: u32| ((src >> shift) & 255) + (((dst >> shift) & 255) * inverse + 127) / 255;
    (channel(24) << 24) | (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

fn inner(rect: RECT, v: i32) -> RECT {
    r(rect.left + v, rect.top + v, rect.right - v, rect.bottom - v)
}

// Transparent grayscale label masks painted by Chromium from v1.0.37's
// static picker markup and CSS, without the old page-side interaction code.
// At each standard Windows DPI the eight rows keep their original placement.
// Native code remains responsible for hit testing, focus, and all interaction.
const PICKER_LABEL_ASSETS: [(u32, &[u8]); 9] = [
    (
        96,
        include_bytes!("../../../assets/screenshot-picker-appearance/labels-96.png"),
    ),
    (
        120,
        include_bytes!("../../../assets/screenshot-picker-appearance/labels-120.png"),
    ),
    (
        144,
        include_bytes!("../../../assets/screenshot-picker-appearance/labels-144.png"),
    ),
    (
        168,
        include_bytes!("../../../assets/screenshot-picker-appearance/labels-168.png"),
    ),
    (
        192,
        include_bytes!("../../../assets/screenshot-picker-appearance/labels-192.png"),
    ),
    (
        216,
        include_bytes!("../../../assets/screenshot-picker-appearance/labels-216.png"),
    ),
    (
        240,
        include_bytes!("../../../assets/screenshot-picker-appearance/labels-240.png"),
    ),
    (
        288,
        include_bytes!("../../../assets/screenshot-picker-appearance/labels-288.png"),
    ),
    (
        384,
        include_bytes!("../../../assets/screenshot-picker-appearance/labels-384.png"),
    ),
];

struct PickerLabels {
    alpha: Vec<u8>,
    width: usize,
    row_height: usize,
}

impl PickerLabels {
    fn load(dpi: u32) -> Option<&'static Self> {
        static LABELS: [OnceLock<Option<PickerLabels>>; PICKER_LABEL_ASSETS.len()] =
            [const { OnceLock::new() }; PICKER_LABEL_ASSETS.len()];
        let i = PICKER_LABEL_ASSETS
            .iter()
            .position(|(scale, _)| *scale == dpi)?;
        LABELS[i]
            .get_or_init(|| Self::decode(dpi, PICKER_LABEL_ASSETS[i].1))
            .as_ref()
    }

    fn decode(dpi: u32, bytes: &[u8]) -> Option<Self> {
        let width = ((322 * dpi + 48) / 96) as usize;
        let row_height = ((32 * dpi + 48) / 96) as usize;
        let expected = width.checked_mul(row_height)?.checked_mul(8)?;
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_limits(png::Limits {
            bytes: 4 * 1024 * 1024,
        });
        let mut reader = decoder.read_info().ok()?;
        if reader.output_buffer_size()? != expected {
            return None;
        }
        let mut alpha = vec![0; expected];
        let frame = reader.next_frame(&mut alpha).ok()?;
        if frame.width as usize != width
            || frame.height as usize != row_height * 8
            || frame.color_type != png::ColorType::Grayscale
            || frame.bit_depth != png::BitDepth::Eight
        {
            return None;
        }
        Some(Self {
            alpha,
            width,
            row_height,
        })
    }

    fn paint(&self, target: &mut Dib, index: usize, rect: RECT, rgb: u32) -> bool {
        let (w, h) = (target.width, target.height);
        let source = self.width * self.row_height * index;
        let destination = target.pixels();
        for y in rect.top.max(0)..rect.bottom.min(h) {
            let sy = (y - rect.top) as usize;
            if sy >= self.row_height {
                break;
            }
            let src_line = source + sy * self.width;
            for x in rect.left.max(0)..rect.right.min(w) {
                let sx = (x - rect.left) as usize;
                if sx >= self.width {
                    break;
                }
                let a = self.alpha[src_line + sx];
                if a != 0 {
                    let pixel = &mut destination[(y * w + x) as usize];
                    *pixel = blend(premul(rgb, a), *pixel);
                }
            }
        }
        true
    }
}

fn stock_picker_label(control: &Control, top: bool) -> Option<usize> {
    match (control.action, control.label, top) {
        (PickerButton::Full, "Tüm Sayfa", true) => Some(1),
        (PickerButton::Visible, "Görünür Alan", true) => Some(2),
        (PickerButton::Cancel, "İptal", true) => Some(3),
        (PickerButton::Copy, "Panoya Kopyala", false) => Some(4),
        (PickerButton::Save, "PNG Kaydet", false) => Some(5),
        (PickerButton::Again, "Yeniden Seç", false) => Some(6),
        (PickerButton::Cancel, "İptal", false) => Some(7),
        _ => None,
    }
}

fn render_interactive(bounds: RECT, scale: u32, ui: &Interactive) -> Option<Dib> {
    let (width, height) = size(bounds);
    let (width, height) = (width as i32, height as i32);
    let mut target = Dib::new(width, height)?;
    let s = |n: i32| (n * scale as i32 + 48) / 96;
    let selection = ui.visible_box(bounds);
    target.pixels().fill(premul(
        0x080c14,
        if selection.is_some() { 122 } else { 107 },
    ));
    if let Some(selection) = selection {
        let thickness = s(2).max(1);
        // The legacy 2px CSS border was outside the selected content-box.
        // Reproduce its appearance without changing the actual pixel region.
        let frame = r(
            selection.left,
            selection.top,
            selection.right.saturating_add(thickness * 2),
            selection.bottom.saturating_add(thickness * 2),
        );
        target.soft_shadow(frame, s(4), s(22), 0, 0x38bdf8, 89);
        target.rounded(frame, s(4), premul(0x38bdf8, 255), true);
        // Alpha 1 keeps hit testing in the owned popup while leaving the page
        // visually clear inside the border.
        target.rounded(inner(frame, thickness), s(2), premul(0x080c14, 1), true);
        if let Some(area) = ui.area(4.0) {
            let label = format!("{:.0} × {:.0} px", area.width, area.height);
            let font_centi_px = (1150 * scale as i32 + 48) / 96;
            let badge_width =
                target.text_width(&label, font_centi_px, 400, w!("Segoe UI Semibold"));
            let badge_w = (badge_width + s(20)).min(width);
            let min_x = s(8).min((width - badge_w).max(0));
            let max_x = (width - s(120)).max(min_x);
            let x = selection.left.clamp(min_x, max_x);
            let upper_y = (height - s(36)).max(0);
            let lower_y = s(68).min(upper_y);
            let y = selection.top.saturating_sub(s(30)).clamp(lower_y, upper_y);
            let badge = r(x, y, x + badge_w, y + s(25));
            target.panel(
                badge,
                s(7),
                premul(0x0f131c, 235),
                premul(0x38bdf8, 89),
                s(1).max(1),
            );
            target.text_with_family(
                inner(badge, s(3)),
                &label,
                font_centi_px,
                400,
                true,
                0xe2e8f0,
                w!("Segoe UI Semibold"),
            );
        }
    }
    let layout = layout(bounds, ui, scale);
    target.soft_shadow(layout.top, s(12), s(32), s(12), 0, 122);
    target.panel(
        layout.top,
        s(12),
        premul(0x0f131c, 235),
        premul(0xffffff, 36),
        s(1).max(1),
    );
    if let Some(actions) = layout.actions {
        target.soft_shadow(actions, s(11), s(28), s(10), 0, 128);
        target.panel(
            actions,
            s(11),
            premul(0x0f131c, 240),
            premul(0x38bdf8, 89),
            s(1).max(1),
        );
    }
    let labels = PickerLabels::load(scale);
    let standard_top =
        layout.top.right - layout.top.left == (59_434 * scale as i32 + 4_800) / 9_600;
    let standard_actions = layout
        .actions
        .is_some_and(|a| a.right - a.left == (38_144 * scale as i32 + 4_800) / 9_600);
    if let Some(second) = layout.hint_second {
        target.text(
            layout.hint,
            "Alan seçmek için sürükle",
            s(12),
            400,
            true,
            0xcbd5e1,
        );
        target.text(
            second,
            "Aşağı kaydırarak uzun görüntü al",
            s(12),
            400,
            true,
            0xcbd5e1,
        );
    } else if !standard_top
        || !labels.is_some_and(|atlas| {
            atlas.paint(
                &mut target,
                0,
                r(
                    layout.hint.left - 1,
                    layout.hint.top,
                    layout.hint.right + 1,
                    layout.hint.bottom + 2,
                ),
                0xcbd5e1,
            )
        })
    {
        target.text(
            layout.hint,
            "Alan seçmek için sürükle · Aşağı kaydırarak uzun görüntü al",
            s(12),
            400,
            false,
            0xcbd5e1,
        );
    }
    for (i, control) in layout.controls.into_iter().enumerate() {
        if control.primary {
            target.gradient(control.rect, s(8), 0x0ea5e9, 0x6366f1);
        } else {
            target.panel(
                control.rect,
                s(8),
                premul(0xffffff, 18),
                premul(0xffffff, 36),
                s(1).max(1),
            );
        }
        if ui.keyboard == Some(control.action) {
            // Native keyboard operation remains visible; pointer appearance
            // does not add a hover fill absent from the original picker CSS.
            target.panel(control.rect, s(8), 0, premul(0x38bdf8, 180), s(1).max(1));
        }
        let top = i < 3;
        let ink = if control.primary { 0xffffff } else { 0xf1f5f9 };
        let use_stock = if top { standard_top } else { standard_actions };
        if use_stock
            && labels
                .zip(stock_picker_label(&control, top))
                .is_some_and(|(atlas, index)| atlas.paint(&mut target, index, control.rect, ink))
        {
            continue;
        }
        target.text_with_family(
            inner(control.rect, s(2)),
            control.label,
            (1200 * scale as i32 + 48) / 96,
            700,
            true,
            ink,
            w!("Arial"),
        );
    }
    Some(target)
}

fn submit_layer(window: HWND, target: &Dib) -> bool {
    let size = SIZE {
        cx: target.width,
        cy: target.height,
    };
    let src = POINT::default();
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    unsafe {
        UpdateLayeredWindow(
            window,
            None,
            None,
            Some(&size),
            Some(target.dc),
            Some(&src),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        )
    }
    .is_ok()
}

fn draw_interactive(window: HWND) -> Option<bool> {
    let snapshot = PICKERS.with(|all| {
        let all = all.borrow();
        let picker = all.get(&key(window))?;
        Some((picker.bounds, picker.scale, picker.interactive.clone()?))
    })?;
    let _ = snapshot;
    update_visual(window);
    Some(true)
}


fn start_visual(window: HWND) -> bool {
    let snapshot = PICKERS.with(|all| {
        let all = all.borrow();
        let picker = all.get(&key(window))?;
        Some((picker.started, picker.document.controller.clone(), size(picker.bounds),
            picker.visual.as_ref()?.alive.clone()))
    });
    let Some((started, controller, (w, h), live)) = snapshot else { return false; };
    let bounds = r(0, 0, w as i32, h as i32);
    Surface::start(window, bounds, &controller, live, move |surface| {
        let Some(surface) = surface.map(Rc::new) else {
            if PICKERS.with(|all| all.borrow().get(&key(window)).is_some_and(|p| p.started == started)) {
                finish_interactive(window, None);
            }
            return;
        };
        let installed = PICKERS.with(|all| {
            let mut all = all.borrow_mut();
            all.get_mut(&key(window)).filter(|p| p.started == started)
                .and_then(|p| p.visual.as_mut()).map(|v| v.surface = Some(surface.clone())).is_some()
        });
        if !installed { return; }
        let waiting = surface.load(move |ok| {
            let matched = PICKERS.with(|all| {
                let mut all = all.borrow_mut();
                all.get_mut(&key(window)).filter(|p| p.started == started)
                    .and_then(|p| p.visual.as_mut()).map(|v| v.loaded = ok).is_some()
            });
            if !matched { return; }
            let _ = unsafe { KillTimer(Some(window), STARTUP_TIMER) };
            if !ok || unsafe { PostMessageW(Some(window), OPEN, WPARAM(0), LPARAM(0)) }.is_err() {
                finish_interactive(window, None);
            } else {
                update_visual(window);
            }
        });
        if waiting.is_err() { finish_interactive(window, None); }
    }).is_ok()
}

fn update_visual(window: HWND) {
    let dispatch = PICKERS.with(|all| {
        let mut all = all.borrow_mut();
        let picker = all.get_mut(&key(window))?;
        let ui = picker.interactive.as_ref()?;
        let v = picker.visual.as_mut()?;
        if !v.loaded { return None; }
        let surface = v.surface.clone()?;
        // The source and picker WebViews can have different CSS viewport sizes.
        let area = ui.metrics.zip(ui.area(4.0)).map(|(m, area)| serde_json::json!({
            "x": (area.left - m.x) / m.width,
            "y": (area.top - m.y) / m.height,
            "w": area.width / m.width,
            "h": area.height / m.height,
            "width": area.width,
            "height": area.height,
        })).unwrap_or_else(|| serde_json::json!({"x":0,"y":0,"w":0,"h":0,"width":0,"height":0}));
        let has_box = ui.area(CLICK_FLOOR).is_some() && !ui.settling;
        let kb = match ui.keyboard { None=>"", Some(PickerButton::Copy)=>"copy", Some(PickerButton::Save)=>"save", Some(PickerButton::Again)=>"again", Some(PickerButton::Full)=>"full", Some(PickerButton::Visible)=>"visible", Some(PickerButton::Cancel)=>"cancel-top" };
        let state = format!("{area},{},{has_box},\"{kb}\"", ui.dragging);
        if v.wanted.as_deref() == Some(&state) && v.frame.is_some() { return None; }
        if v.inflight {
            if v.wanted.as_deref() != Some(&state) {
                v.wanted = None;
                v.frame = None;
                v.pressed = None;
            }
            return None;
        }
        v.wanted = Some(state.clone());
        v.revision = v.revision.checked_add(1)?;
        v.frame = None;
        v.pressed = None;
        v.inflight = true;
        Some((surface, picker.started, size(picker.bounds), state, v.revision))
    });
    let Some((surface, started, (w,h), state, revision)) = dispatch else { return; };
    let script = format!("window.nativePickerFrame({revision},{state})");
    let sent = surface.render(&script, move |json| {
        let (refresh, invalid) = PICKERS.with(|all| {
            let mut all = all.borrow_mut();
            let Some(v) = all.get_mut(&key(window)).filter(|p| p.started == started)
                .and_then(|p| p.visual.as_mut()).filter(|v| v.revision == revision) else { return (false, false); };
            v.inflight = false;
            if v.wanted.as_deref() == Some(&state) {
                v.frame = json.and_then(|s| Frame::parse(&s, revision, w as i32, h as i32));
                (false, v.frame.is_none())
            } else { (true, false) }
        });
        if invalid { finish_interactive(window, None); }
        else if refresh { update_visual(window); }
    });
    if sent.is_err() {
        finish_interactive(window, None);
    }
}

fn refresh_metrics(window: HWND, started: Instant) {
    let snapshot = PICKERS.with(|all| {
        let all = all.borrow();
        let picker = all.get(&key(window)).filter(|p| p.started == started)?;
        Some(picker.document.clone())
    });
    let Some(document) = snapshot else {
        return;
    };
    let requested = super::picker_metrics(
        &document,
        window,
        Box::new(move |metrics| {
            let changed = PICKERS.with(|all| {
                let mut all = all.borrow_mut();
                let Some(picker) = all.get_mut(&key(window)).filter(|p| p.started == started)
                else {
                    return false;
                };
                let Some(ui) = &mut picker.interactive else {
                    return false;
                };
                ui.pending = false;
                let Some(m) = metrics.filter(valid_metrics) else {
                    if ui.settling {
                        ui.reset_selection();
                    }
                    return false;
                };
                ui.metrics = Some(m);
                ui.set_pointer(picker.bounds, ui.pointer);
                if ui.settling {
                    ui.tail = ui.page_point(picker.bounds, ui.pointer);
                    ui.settling = false;
                    if ui.area(CLICK_FLOOR).is_none() {
                        ui.reset_selection();
                    }
                }
                true
            });
            if changed {
                let _ = unsafe { InvalidateRect(Some(window), None, false) };
            }
        }),
    );
    if !requested {
        clear_pending(window, started);
    }
}

fn valid_metrics(m: &PickerMetrics) -> bool {
    [
        m.x,
        m.y,
        m.width,
        m.height,
        m.document_width,
        m.document_height,
    ]
    .into_iter()
    .all(f64::is_finite)
        && m.x >= 0.0
        && m.y >= 0.0
        && m.width > 0.0
        && m.height > 0.0
        && m.document_width > 0.0
        && m.document_height > 0.0
}

fn clear_pending(window: HWND, started: Instant) {
    PICKERS.with(|all| {
        if let Some(picker) = all
            .borrow_mut()
            .get_mut(&key(window))
            .filter(|p| p.started == started)
        {
            if let Some(ui) = &mut picker.interactive {
                ui.pending = false;
                if ui.settling {
                    ui.settling = false;
                    if ui.area(CLICK_FLOOR).is_none() {
                        ui.reset_selection();
                    }
                }
            }
        }
    });
}

fn request_scroll(window: HWND) {
    // Input acknowledgement can precede the compositor's scroll update.
    // Let a frame settle before querying the new document coordinates.
    let settled = PICKERS.with(|all| {
        let mut all = all.borrow_mut();
        let picker = all.get_mut(&key(window))?;
        let ui = picker.interactive.as_mut()?;
        if ui.scroll_ack?.elapsed() < Duration::from_millis(32) { return None; }
        ui.scroll_ack = None;
        Some(picker.started)
    });
    if let Some(started) = settled {
        refresh_metrics(window, started);
        return;
    }
    let request = PICKERS.with(|all| {
        let mut all = all.borrow_mut();
        let picker = all.get_mut(&key(window))?;
        let ui = picker.interactive.as_mut()?;
        if ui.pending {
            return None;
        }
        let pointer = ui.css_point(picker.bounds, ui.pointer)?;
        let (x, y) = ui.edge_delta(picker.bounds);
        let wheel = std::mem::take(&mut ui.wheel);
        let delta = (
            (x + wheel.0).clamp(-140.0, 140.0),
            (y + wheel.1).clamp(-140.0, 140.0),
        );
        if delta == (0.0, 0.0) {
            return None;
        }
        ui.pending = true;
        Some((picker.document.clone(), picker.started, pointer, delta))
    });
    let Some((doc, started, pointer, delta)) = request else {
        return;
    };
    if !super::picker_scroll(
        &doc,
        window,
        pointer,
        delta,
        Box::new(move || PICKERS.with(|all| {
            if let Some(ui) = all.borrow_mut().get_mut(&key(window))
                .filter(|p| p.started == started).and_then(|p| p.interactive.as_mut()) {
                ui.scroll_ack = Some(Instant::now());
            }
        })),
    ) {
        clear_pending(window, started);
    }
}

fn finish_interactive(window: HWND, action: Option<PickerButton>) {
    let picker = PICKERS.with(|all| all.borrow_mut().remove(&key(window)));
    let Some(picker) = picker else {
        return;
    };
    let choice = action.and_then(|action| {
        if !still_selecting(
            window,
            &picker.document,
            picker.bounds,
            picker.screen,
            picker.started,
        ) {
            return None;
        }
        let ui = picker.interactive.as_ref()?;
        match action {
            PickerButton::Copy => Some(PickerChoice::Copy(ui.area(CLICK_FLOOR)?)),
            PickerButton::Save => Some(PickerChoice::Save(ui.area(CLICK_FLOOR)?)),
            PickerButton::Full => Some(PickerChoice::Full),
            PickerButton::Visible => Some(PickerChoice::Visible),
            PickerButton::Again | PickerButton::Cancel => None,
        }
    });
    if !close_popup(window, &picker) {
        return;
    }
    if let Some(choice) = choice {
        if picker.document.same_live_document()
            && same_geometry(&picker.document, picker.bounds, picker.screen)
        {
            restore_focus(&picker);
            super::resolve_picker(picker.document, choice);
        }
    }
}

fn close_popup(window: HWND, picker: &Picker) -> bool {
    unsafe {
        let _ = KillTimer(Some(window), TIMER);
        if GetCapture() == window {
            let _ = ReleaseCapture();
        }
        if GetForegroundWindow() == window
            && GetWindow(window, GW_OWNER).ok() == Some(picker.document.owner)
        {
            let _ = SetActiveWindow(picker.document.owner);
        }
        DestroyWindow(window).is_ok()
    }
}

fn restore_focus(picker: &Picker) {
    if !picker.original_focus.0.is_null()
        && unsafe { IsChild(picker.document.owner, picker.original_focus).as_bool() }
    {
        let _ = unsafe { SetFocus(Some(picker.original_focus)) };
    }
}

fn interactive_event(window: HWND, event: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
    let has = PICKERS.with(|all| {
        all.borrow()
            .get(&key(window))
            .is_some_and(|p| p.interactive.is_some())
    });
    if !has {
        return false;
    }
    let invalidate = || { update_visual(window);
        let _ = unsafe { InvalidateRect(Some(window), None, false) };
    };
    match event {
        WM_LBUTTONDOWN => {
            if !active_picker(window) {
                finish_interactive(window, None);
                return true;
            }
            let drag = PICKERS.with(|all| {
                let mut all = all.borrow_mut();
                let Some(picker) = all.get_mut(&key(window)) else {
                    return false;
                };
                let Some(ui) = &mut picker.interactive else {
                    return false;
                };
                ui.set_pointer(picker.bounds, client_point(lparam));
                if ui.settling {
                    return false;
                }
                let Some(visual) = picker.visual.as_mut() else { return false; };
                visual.pressed = None;
                let Some(frame) = visual.frame.as_ref() else { return false; };
                if let Some(hit) = frame.hit(visual.revision, ui.pointer) {
                    visual.pressed = hit.map(|button| (visual.revision, button));
                    return false;
                }
                let Some(point) = ui.page_point(picker.bounds, ui.pointer) else {
                    return false;
                };
                ui.keyboard = None;
                ui.anchor = Some(point);
                ui.tail = Some(point);
                ui.dragging = true;
                ui.hover = None;
                true
            });
            if drag {
                let _ = unsafe { SetCapture(window) };
                if unsafe { GetCapture() != window } {
                    finish_interactive(window, None);
                }
            }
            invalidate();
        }
        WM_MOUSEMOVE => {
            let hover = PICKERS.with(|all| {
                let mut all = all.borrow_mut();
                let Some(picker) = all.get_mut(&key(window)) else {
                    return false;
                };
                let Some(ui) = &mut picker.interactive else {
                    return false;
                };
                ui.set_pointer(picker.bounds, client_point(lparam));
                ui.hover = if ui.dragging {
                    None
                } else {
                    picker.visual.as_ref().and_then(|v| v.frame.as_ref()
                        .and_then(|f| f.hit(v.revision, ui.pointer)).flatten())
                };
                ui.hover.is_some()
            });
            let surface = PICKERS.with(|all| all.borrow().get(&key(window))
                .and_then(|p| p.visual.as_ref()?.surface.clone()));
            if let Some(surface) = surface {
                let mut track = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE, hwndTrack: window, dwHoverTime: 0 };
                let _ = unsafe { TrackMouseEvent(&mut track) };
                surface.hover(Some(client_point(lparam)));
            }
            let cursor = if hover { IDC_ARROW } else { IDC_CROSS };
            if let Ok(cursor) = unsafe { LoadCursorW(None, cursor) } {
                let _ = unsafe { SetCursor(Some(cursor)) };
            }
            invalidate();
        }
        0x02a3 => { // WM_MOUSELEAVE
            let surface = PICKERS.with(|all| all.borrow().get(&key(window))
                .and_then(|p| p.visual.as_ref()?.surface.clone()));
            if let Some(surface) = surface { surface.hover(None); }
        }
        WM_LBUTTONUP => {
            if !active_picker(window) {
                finish_interactive(window, None);
                return true;
            }
            let action = PICKERS.with(|all| {
                let mut all = all.borrow_mut();
                let picker = all.get_mut(&key(window))?;
                let ui = picker.interactive.as_mut()?;
                ui.set_pointer(picker.bounds, client_point(lparam));
                if ui.dragging {
                    if unsafe { GetCapture() } != window {
                        ui.reset_selection();
                    } else {
                        ui.dragging = false;
                        ui.settling = ui.pending;
                        if !ui.settling && ui.area(CLICK_FLOOR).is_none() {
                            ui.reset_selection();
                        }
                    }
                    return None;
                }
                let visual = picker.visual.as_mut()?;
                let (rev, button) = visual.pressed.take()?;
                if rev != visual.revision || visual.frame.as_ref()?.hit(rev, ui.pointer) != Some(Some(button)) {
                    return None;
                }
                Some(button)
            });
            if unsafe { GetCapture() } == window {
                let _ = unsafe { ReleaseCapture() };
            }
            activate_interactive(window, action);
            invalidate();
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            if !active_picker(window) {
                finish_interactive(window, None);
                return true;
            }
            let delta = f64::from(((wparam.0 >> 16) as u16) as i16) * 0.6;
            PICKERS.with(|all| {
                if let Some(ui) = all
                    .borrow_mut()
                    .get_mut(&key(window))
                    .and_then(|p| p.interactive.as_mut())
                {
                    if event == WM_MOUSEWHEEL {
                        ui.wheel.1 = (ui.wheel.1 - delta).clamp(-420.0, 420.0);
                    } else {
                        ui.wheel.0 = (ui.wheel.0 + delta).clamp(-420.0, 420.0);
                    }
                }
            });
            request_scroll(window);
        }
        WM_TIMER => {
            if wparam.0 == STARTUP_TIMER {
                let _ = unsafe { KillTimer(Some(window), STARTUP_TIMER) };
                finish_interactive(window, None);
                return true;
            }
            if !active_picker(window) {
                finish_interactive(window, None);
            } else {
                request_scroll(window);
            }
        }
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => finish_interactive(window, None),
        WM_KEYDOWN if wparam.0 == 9 => {
            let reverse = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            PICKERS.with(|all| {
                let mut all = all.borrow_mut();
                if let Some(picker) = all.get_mut(&key(window)) {
                    if let Some(ui) = &mut picker.interactive {
                        let mut order: Vec<_> = picker.visual.as_ref()
                            .and_then(|v| v.frame.as_ref())
                            .map(Frame::keyboard_order).unwrap_or_default();
                        if order.iter().filter(|b| **b == PickerButton::Cancel).count() > 1 {
                            order.pop();
                        }
                        if reverse {
                            order.reverse();
                        }
                        ui.keyboard = ui
                            .keyboard
                            .and_then(|b| order.iter().position(|c| *c == b))
                            .and_then(|i| order.get(i + 1).copied())
                            .or_else(|| order.first().copied());
                    }
                }
            });
            invalidate();
        }
        WM_KEYDOWN if wparam.0 == 13 || wparam.0 == 32 => {
            let action = PICKERS.with(|all| {
                all.borrow()
                    .get(&key(window))
                    .and_then(|p| {
                        let button = p.interactive.as_ref()?.keyboard?;
                        p.visual.as_ref()?.frame.as_ref()?.keyboard_order().contains(&button).then_some(button)
                    })
            });
            activate_interactive(window, action);
            invalidate();
        }
        WM_CAPTURECHANGED => {
            let dragging = PICKERS.with(|all| {
                all.borrow()
                    .get(&key(window))
                    .and_then(|p| p.interactive.as_ref())
                    .is_some_and(|ui| ui.dragging)
            });
            if dragging {
                finish_interactive(window, None);
            }
        }
        WM_RBUTTONDOWN | WM_KILLFOCUS | WM_CANCELMODE => finish_interactive(window, None),
        _ => return false,
    }
    true
}

fn activate_interactive(window: HWND, action: Option<PickerButton>) {
    match action {
        Some(PickerButton::Again) => PICKERS.with(|all| {
            if let Some(ui) = all
                .borrow_mut()
                .get_mut(&key(window))
                .and_then(|p| p.interactive.as_mut())
            {
                ui.reset_selection();
            }
        }),
        Some(action) => finish_interactive(window, Some(action)),
        None => {}
    }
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
    if interactive_event(window, event, wparam, lparam) {
        return LRESULT(0);
    }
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
                    || unsafe {
                        let interactive = PICKERS.with(|all| {
                            all.borrow()
                                .get(&key(window))
                                .is_some_and(|p| p.interactive.is_some())
                        });
                        SetTimer(
                            Some(window),
                            TIMER,
                            if interactive { 46 } else { 200 },
                            None,
                        )
                    } == 0
                {
                    finish(window, None);
                } else {
                    let started = PICKERS.with(|all| {
                        all.borrow()
                            .get(&key(window))
                            .filter(|p| p.interactive.is_some())
                            .map(|p| p.started)
                    });
                    if let Some(started) = started {
                        refresh_metrics(window, started);
                    }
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
        WM_PAINT => match draw_interactive(window) {
            Some(ok) => {
                let mut dirty = PAINTSTRUCT::default();
                unsafe {
                    let _ = BeginPaint(window, &mut dirty);
                    let _ = EndPaint(window, &dirty);
                }
                if !ok {
                    finish_interactive(window, None);
                }
            }
            None => paint(window),
        },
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
    open_picker(document, destination, false)
}

pub(super) fn select_interactive(document: MenuDocument) -> Option<()> {
    open_picker(document, SinkKind::Copy, true)
}

fn open_picker(document: MenuDocument, destination: SinkKind, interactive: bool) -> Option<()> {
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
            (if interactive { WS_EX_NOREDIRECTIONBITMAP } else { WS_EX_LAYERED }) | WS_EX_TOOLWINDOW,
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
    if !interactive
        && (unsafe { SetLayeredWindowAttributes(window, COLORREF(0), 155, LWA_ALPHA) }).is_err()
    {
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
                scale: match unsafe { GetDpiForWindow(window) } {
                    0 => 96,
                    dpi => dpi.clamp(72, 384),
                },
                interactive: interactive.then(Interactive::default),
                visual: interactive.then(PickerVisual::new),
            },
        );
    });
    if interactive {
        if unsafe { SetTimer(Some(window), STARTUP_TIMER, 3500, None) } == 0 || !start_visual(window) {
            finish_interactive(window, None);
            return None;
        }
        return Some(());
    }
    // The native context menu finishes before this overlay accepts focus.
    if unsafe { PostMessageW(Some(window), OPEN, WPARAM(0), LPARAM(0)) }.is_err() {
        finish(window, None);
        return None;
    }
    Some(())
}

struct Notice {
    document: MenuDocument,
    bounds: RECT,
    screen: RECT,
    expires: Instant,
}

thread_local! {
    static NOTICES: RefCell<HashMap<isize, Notice>> = RefCell::new(HashMap::new());
}

unsafe extern "system" fn notice_proc(
    window: HWND,
    event: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match event {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_TIMER => {
            let sample = NOTICES.with(|all| {
                all.borrow()
                    .get(&key(window))
                    .map(|n| (n.document.clone(), n.bounds, n.screen, n.expires))
            });
            if !sample.is_some_and(|(document, bounds, screen, expires)| {
                Instant::now() < expires
                    && document.same_live_document()
                    && same_geometry(&document, bounds, screen)
            }) {
                let _ = unsafe { DestroyWindow(window) };
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            NOTICES.with(|all| {
                all.borrow_mut().remove(&key(window));
            });
            unsafe { DefWindowProcW(window, event, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(window, event, wparam, lparam) },
    }
}

pub(super) fn show_capture_notice(document: &MenuDocument, copied: bool) {
    let _ = show_notice(document, copied);
}

fn show_notice(document: &MenuDocument, copied: bool) -> Option<()> {
    if !document.same_live_document() {
        return None;
    }
    let bounds = super::viewport_bounds(&document.controller)?;
    let screen = screen_viewport(document, bounds)?;
    let instance = HINSTANCE(unsafe { GetModuleHandleW(None) }.ok()?.0);
    const NOTICE_CLASS: PCWSTR = w!("AetherCaptureNoticeNative");
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    if !*REGISTERED.get_or_init(|| unsafe {
        RegisterClassW(&WNDCLASSW {
            hInstance: instance,
            lpszClassName: NOTICE_CLASS,
            lpfnWndProc: Some(notice_proc),
            ..Default::default()
        }) != 0
    }) {
        return None;
    }
    let dpi = unsafe { GetDpiForWindow(document.owner) }.clamp(96, 384);
    let s = |n: i32| (n * dpi as i32 + 48) / 96;
    let (w, h) = size(bounds);
    let width = s(if copied { 294 } else { 370 }).min(w as i32 - s(16));
    let height = s(35).min(h as i32 - s(18));
    if width < s(80) || height < s(15) {
        return None;
    }
    let mut dib = Dib::new(width, height)?;
    dib.pixels().fill(0);
    let outline = r(0, 0, width, height);
    dib.rounded(outline, height / 2, premul(0x34d399, 140), false);
    dib.rounded(
        inner(outline, 1),
        height / 2 - 1,
        premul(0x0f131c, 242),
        false,
    );
    let label = if copied {
        "Ekran görüntüsü panoya kopyalandı ✓"
    } else {
        "Ekran görüntüsü İndirilenler'e kaydedildi ✓"
    };
    dib.text_with_family(
        inner(outline, s(4)),
        label,
        (1250 * dpi as i32 + 48) / 96,
        400,
        true,
        0xf1f5f9,
        w!("Segoe UI Semibold"),
    );
    let left = screen.left.checked_add((w as i32 - width) / 2)?;
    let top = screen.top.checked_add(s(18))?;
    let window = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            NOTICE_CLASS,
            w!(""),
            WS_POPUP,
            left,
            top,
            width,
            height,
            Some(document.owner),
            None,
            Some(instance),
            None,
        )
    }
    .ok()?;
    NOTICES.with(|all| {
        all.borrow_mut().insert(
            key(window),
            Notice {
                document: document.clone(),
                bounds,
                screen,
                expires: Instant::now() + Duration::from_millis(2100),
            },
        );
    });
    if !submit_layer(window, &dib)
        || !document.same_live_document()
        || unsafe {
            SetWindowPos(
                window,
                Some(HWND_TOP),
                left,
                top,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        }
        .is_err()
        || unsafe { SetTimer(Some(window), TIMER, 100, None) } == 0
    {
        let _ = unsafe { DestroyWindow(window) };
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
    fn reference_metrics() -> PickerMetrics {
        PickerMetrics {
            x: 0.0,
            y: 0.0,
            width: 1000.0,
            height: 700.0,
            document_width: 1800.0,
            document_height: 2900.0,
        }
    }

    #[test]
    fn native_screenshot_interactive_picker_keeps_anchor_across_scroll_and_has_post_drag_options() {
        let bounds = r(0, 0, 1250, 875);
        let mut ui = Interactive {
            metrics: Some(reference_metrics()),
            ..Default::default()
        };
        assert_eq!(layout(bounds, &ui, 120).controls.len(), 3);
        ui.anchor = ui.page_point(bounds, (100, 150));
        ui.dragging = true;
        ui.set_pointer(bounds, (800, 840));
        assert!(ui.edge_delta(bounds).1 > 0.0);
        let mut metrics = reference_metrics();
        metrics.y = 950.0;
        ui.metrics = Some(metrics);
        ui.set_pointer(bounds, (810, 800));
        let area = ui.area(CLICK_FLOOR).unwrap();
        assert_eq!(
            (area.left, area.top, area.width, area.height),
            (80.0, 120.0, 568.0, 1470.0)
        );
        assert_eq!(layout(bounds, &ui, 120).controls.len(), 3);
        ui.dragging = false;
        ui.settling = true;
        assert_eq!(layout(bounds, &ui, 120).controls.len(), 3);
        ui.settling = false;
        let actions = layout(bounds, &ui, 120).controls;
        assert_eq!(
            actions[3..].iter().map(|c| c.action).collect::<Vec<_>>(),
            [
                PickerButton::Copy,
                PickerButton::Save,
                PickerButton::Again,
                PickerButton::Cancel
            ]
        );
        ui.reset_selection();
        assert!(ui.area(CLICK_FLOOR).is_none());
        assert_eq!(layout(bounds, &ui, 120).controls.len(), 3);
    }

    #[test]
    fn native_screenshot_interactive_static_label_masks_support_standard_dpi() {
        for (dpi, _) in PICKER_LABEL_ASSETS {
            let labels = PickerLabels::load(dpi).expect("bundled grayscale label atlas");
            assert_eq!(labels.alpha.len(), labels.width * labels.row_height * 8);
            for row in labels.alpha.chunks_exact(labels.width * labels.row_height) {
                assert!(row.iter().any(|a| *a > 0));
            }
        }
        assert!(PickerLabels::load(107).is_none());
    }

    #[test]
    fn native_screenshot_interactive_painter_preview_is_synthetic_and_nondestructive() {
        let bounds = r(0, 0, 1000, 700);
        let before = Interactive {
            metrics: Some(reference_metrics()),
            ..Default::default()
        };
        let original_before = layout(bounds, &before, 96);
        assert_eq!(original_before.top, r(203, 16, 797, 58));
        assert_eq!(original_before.controls[0].rect, r(542, 24, 625, 50));
        let compact = layout(r(0, 0, 320, 700), &before, 96);
        assert!(compact.hint_second.is_some());
        assert!(compact
            .controls
            .iter()
            .all(|c| c.rect.left >= 0 && c.rect.right <= 320));
        let after = Interactive {
            anchor: Some((250.0, 166.0)),
            tail: Some((747.0, 435.0)),
            ..before.clone()
        };
        let original_after = layout(bounds, &after, 96);
        assert_eq!(original_after.actions, Some(r(437, 445, 818, 485)));
        assert_eq!(original_after.controls[3].rect, r(446, 453, 561, 477));
        for (name, ui) in [
            ("picker-native-01-before.png", &before),
            ("picker-native-02-after.png", &after),
        ] {
            let mut bitmap = render_interactive(bounds, 96, ui).expect("offscreen GDI canvas");
            let pixels = bitmap.pixels();
            assert_eq!(
                pixels[50 * 1000 + 10] >> 24,
                if ui.anchor.is_some() { 122 } else { 107 }
            );
            if ui.anchor.is_some() {
                assert_eq!(pixels[250 * 1000 + 300] >> 24, 1);
            }
            // Opt-in test artifact only. Draw over a generated, non-user page;
            // no capture, clipboard access, WebView or desktop input.
            if let Some(dir) = std::env::var_os("AETHER_NATIVE_PICKER_PREVIEW_DIR") {
                let dir = std::path::PathBuf::from(dir);
                assert!(dir.is_absolute() && dir.is_dir());
                let mut rgba = Vec::with_capacity(1000 * 700 * 4);
                for y in 0..700 {
                    for x in 0..1000 {
                        let page = if (y / 56 + x / 160) % 5 == 0 {
                            0x9cb9d6
                        } else {
                            0xd4dfec
                        };
                        let out = blend(pixels[y * 1000 + x], 0xff00_0000 | page);
                        rgba.extend_from_slice(&[
                            (out >> 16) as u8,
                            (out >> 8) as u8,
                            out as u8,
                            255,
                        ]);
                    }
                }
                let file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(dir.join(name))
                    .unwrap();
                let mut enc = png::Encoder::new(file, 1000, 700);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header().unwrap().write_image_data(&rgba).unwrap();
            }
        }
    }
}

#[cfg(test)]
pub(super) fn fixture_picker(target: &str) -> Option<(HWND, (i32, i32))> {
    PICKERS.with(|all| {
        let all=all.borrow();
        let (hwnd,p)=all.iter().next()?;
        let v=p.visual.as_ref()?;
        let f=v.frame.as_ref()?;
        let target= match target { "full"=>PickerButton::Full, "visible"=>PickerButton::Visible,
            "save"=>PickerButton::Save, "copy"=>PickerButton::Copy, "again"=>PickerButton::Again,
            "cancel"=>PickerButton::Cancel, _=>return None };
        Some((HWND(*hwnd as *mut _),f.center(target)?))
    })
}

#[cfg(test)]
pub(super) fn fixture_scroll_ready(window: HWND, y: f64) -> bool {
    PICKERS.with(|all| all.borrow().get(&key(window))
        .and_then(|p| p.interactive.as_ref())
        .is_some_and(|ui| !ui.pending && ui.metrics.is_some_and(|m| (m.y-y).abs()<0.5)))
}
