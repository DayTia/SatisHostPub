//! The setup's embedded sprites are the exact artwork used in the main app.
use super::Canvas;
use std::{cell::RefCell, mem::size_of, ptr::null_mut};
use windows_sys::Win32::Graphics::Gdi::*;

const SIDE: i32 = 160;
const COLS: i32 = 5;
const WIDTH: i32 = SIDE * COLS;
const HEIGHT: i32 = SIDE * 2;
const BYTES: &[u8; (WIDTH * HEIGHT * 4) as usize] =
    include_bytes!("../../resources/graphite_icons.bgra");

#[derive(Clone, Copy)]
pub(super) enum Glyph {
    Available,
    Working,
    Complete,
    Error,
    Offline,
    Download,
    Server,
    Shortcut,
    Verified,
    Folder,
}

struct Atlas {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
}

impl Atlas {
    fn load(on: HDC) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: WIDTH,
                // Match the generator's top-to-bottom row order.
                biHeight: -HEIGHT,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: BYTES.len() as u32,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [RGBQUAD {
                rgbBlue: 0,
                rgbGreen: 0,
                rgbRed: 0,
                rgbReserved: 0,
            }],
        };
        unsafe {
            let dc = CreateCompatibleDC(on);
            if dc.is_null() {
                return None;
            }
            let mut pixels = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
            if bitmap.is_null() || pixels.is_null() {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            if old.is_null() {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return None;
            }
            std::ptr::copy_nonoverlapping(BYTES.as_ptr(), pixels.cast(), BYTES.len());
            Some(Self { dc, bitmap, old })
        }
    }
}

impl Drop for Atlas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

thread_local! {
    static ATLAS: RefCell<Option<Atlas>> = const { RefCell::new(None) };
}

impl Glyph {
    pub(super) fn paint(self, c: &Canvas, x: i32, y: i32, side: i32, alpha: u8) -> bool {
        let side_px = c.n(side);
        if side_px <= 0 {
            return false;
        }
        ATLAS.with(|cache| {
            let mut cached = cache.borrow_mut();
            if cached.is_none() {
                *cached = Atlas::load(c.dc);
            }
            let Some(atlas) = cached.as_ref() else {
                return false;
            };
            let ix = self as i32;
            let blended = unsafe {
                AlphaBlend(
                    c.dc,
                    c.n(x) - side_px / 2,
                    c.n(y) - side_px / 2,
                    side_px,
                    side_px,
                    atlas.dc,
                    (ix % COLS) * SIDE,
                    (ix / COLS) * SIDE,
                    SIDE,
                    SIDE,
                    BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        BlendFlags: 0,
                        SourceConstantAlpha: alpha,
                        AlphaFormat: AC_SRC_ALPHA as u8,
                    },
                )
            };
            blended != 0
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrowed_art_tiles_are_premultiplied_with_clear_gutters() {
        let mut visible_count = [0; 10];
        for (index, pixel) in BYTES.as_chunks::<4>().0.iter().enumerate() {
            let x = index as i32 % WIDTH;
            let y = index as i32 / WIDTH;
            let alpha = pixel[3];
            assert!(pixel[..3].iter().all(|ink| *ink <= alpha));
            if x % SIDE == 0 || x % SIDE == SIDE - 1 || y % SIDE == 0 || y % SIDE == SIDE - 1 {
                assert_eq!(alpha, 0);
            }
            if alpha != 0 {
                visible_count[((y / SIDE) * COLS + x / SIDE) as usize] += 1;
            }
        }
        assert!(visible_count.into_iter().all(|filled| filled > 6000));
    }
}
