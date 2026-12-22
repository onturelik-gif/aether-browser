//! Original Chromium-rendered CSS/SVG resources. Native controls specify
//! authority, focus and input; these bitmaps specify visuals only.
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Cursor;
use std::rc::Rc;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::*;

const STOCK: [(u32, &[u8]); 9] = [
    (
        96,
        include_bytes!("../../../assets/page-menu-appearance/menu-96.png"),
    ),
    (
        120,
        include_bytes!("../../../assets/page-menu-appearance/menu-120.png"),
    ),
    (
        144,
        include_bytes!("../../../assets/page-menu-appearance/menu-144.png"),
    ),
    (
        168,
        include_bytes!("../../../assets/page-menu-appearance/menu-168.png"),
    ),
    (
        192,
        include_bytes!("../../../assets/page-menu-appearance/menu-192.png"),
    ),
    (
        216,
        include_bytes!("../../../assets/page-menu-appearance/menu-216.png"),
    ),
    (
        240,
        include_bytes!("../../../assets/page-menu-appearance/menu-240.png"),
    ),
    (
        288,
        include_bytes!("../../../assets/page-menu-appearance/menu-288.png"),
    ),
    (
        384,
        include_bytes!("../../../assets/page-menu-appearance/menu-384.png"),
    ),
];
const WIDTH: i32 = 240;
const BUTTONS: usize = 5;

struct Tile {
    pixels: Vec<u8>,
    info: BITMAPINFO,
}

impl Tile {
    fn blit(&self, dc: HDC, bounds: RECT, alpha: u8) {
        let w = bounds.right - bounds.left;
        let h = bounds.bottom - bounds.top;
        let sw = self.info.bmiHeader.biWidth;
        let sh = -self.info.bmiHeader.biHeight;
        if w <= 0 || h <= 0 || alpha == 0 {
            return;
        }
        if alpha == 255 {
            if (w, h) != (sw, sh) {
                let _ = unsafe { SetStretchBltMode(dc, HALFTONE) };
            }
            let _ = unsafe {
                StretchDIBits(
                    dc,
                    bounds.left,
                    bounds.top,
                    w,
                    h,
                    0,
                    0,
                    sw,
                    sh,
                    Some(self.pixels.as_ptr().cast()),
                    &self.info,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                )
            };
            return;
        }
        // Short original CSS hover transitions blend the two Chromium-rendered
        // resources in a private bitmap. No HWND or screen pixels are read.
        let temp = unsafe { CreateCompatibleDC(Some(dc)) };
        if temp.0.is_null() {
            return;
        }
        let mut bytes = std::ptr::null_mut();
        if let Ok(bitmap) =
            unsafe { CreateDIBSection(Some(dc), &self.info, DIB_RGB_COLORS, &mut bytes, None, 0) }
        {
            if !bytes.is_null() {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.pixels.as_ptr(),
                        bytes.cast(),
                        self.pixels.len(),
                    )
                };
                let old = unsafe { SelectObject(temp, bitmap.into()) };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: alpha,
                    AlphaFormat: 0,
                };
                let _ = unsafe {
                    AlphaBlend(dc, bounds.left, bounds.top, w, h, temp, 0, 0, sw, sh, blend)
                };
                let _ = unsafe { SelectObject(temp, old) };
            }
            let _ = unsafe { DeleteObject(bitmap.into()) };
        }
        let _ = unsafe { DeleteDC(temp) };
    }
}

pub(super) struct Visual {
    panel: Tile,
    buttons: Vec<(Tile, Tile)>,
}

thread_local! {
    // Keep only the two most recent densities. Each file is decoded once per
    // monitor scale change and reused across openings and profiles.
    static CACHE: RefCell<HashMap<u32, Rc<Visual>>> = RefCell::new(HashMap::new());
}

impl Visual {
    pub(super) fn load(dpi: u32) -> Option<Rc<Visual>> {
        let (source_dpi, encoded) = STOCK
            .into_iter()
            .find(|(available, _)| *available >= dpi)
            .unwrap_or(STOCK[8]);
        if let Some(value) = CACHE.with(|cache| cache.borrow().get(&source_dpi).cloned()) {
            return Some(value);
        }
        let visual = Rc::new(Self::decode(source_dpi, encoded)?);
        CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            if cache.len() >= 2 {
                cache.clear();
            }
            cache.insert(source_dpi, visual.clone());
        });
        Some(visual)
    }

    fn decode(dpi: u32, encoded: &[u8]) -> Option<Self> {
        let mut decoder = png::Decoder::new(Cursor::new(encoded));
        decoder.set_limits(png::Limits {
            bytes: 16 * 1024 * 1024,
        });
        let mut reader = decoder.read_info().ok()?;
        let mut pixels = vec![0u8; reader.output_buffer_size()?];
        let image = reader.next_frame(&mut pixels).ok()?;
        let sw = super::scale(WIDTH, dpi);
        let total = i32::try_from(image.height).ok()?;
        let h = super::scale(90, dpi);
        if image.width != sw as u32
            || total != h * 6
            || image.color_type != png::ColorType::Rgb
            || image.bit_depth != png::BitDepth::Eight
        {
            return None;
        }
        let tile = |x: i32, y: i32, w: i32, h: i32| -> Option<Tile> {
            if x < 0 || y < 0 || w <= 0 || h <= 0 || x + w > sw || y + h > total {
                return None;
            }
            let mut bgra = Vec::with_capacity((w * h * 4) as usize);
            for row in y..y + h {
                let begin = ((row * sw + x) * 3) as usize;
                let end = begin + (w * 3) as usize;
                for rgb in pixels.get(begin..end)?.chunks_exact(3) {
                    bgra.extend_from_slice(&[rgb[2], rgb[1], rgb[0], 255]);
                }
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            Some(Tile { pixels: bgra, info })
        };
        let panel = tile(0, 0, sw, h)?;
        let mut buttons = Vec::with_capacity(BUTTONS);
        for i in 0..BUTTONS {
            let (x, y, w, row_h) = super::layout(i);
            let sc = |value| super::scale(value, dpi);
            let (left, width, height) = (sc(x), sc(x + w) - sc(x), sc(y + row_h) - sc(y));
            buttons.push((
                tile(left, sc(y), width, height)?,
                tile(left, (i as i32 + 1) * h + sc(y), width, height)?,
            ));
        }
        Some(Self { panel, buttons })
    }

    pub(super) fn panel(&self, dc: HDC, rect: RECT) {
        self.panel.blit(dc, rect, 255);
    }

    pub(super) fn button(&self, dc: HDC, rect: RECT, index: usize, hover: u8) {
        if let Some((normal, active)) = self.buttons.get(index) {
            if hover < 255 {
                normal.blit(dc, rect, 255);
            }
            active.blit(dc, rect, hover);
        }
    }
}
