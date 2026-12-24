//! Read pixels back from the screen (GDI), so tests can measure what was
//! actually displayed rather than what the app believes it asked for.

use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS,
    HBITMAP, HDC, SRCCOPY,
};

/// Captures one fixed screen rectangle repeatedly.
pub struct Capture {
    screen: HDC,
    mem: HDC,
    bitmap: HBITMAP,
    /// The DIB section's own pixel memory (BGRA, top-down), owned by `bitmap`.
    bits: *const u8,
    x: i32,
    y: i32,
    pub w: i32,
    pub h: i32,
    /// Copy of the last grab: BGRA, top-down, `w * h * 4` bytes.
    pub pixels: Vec<u8>,
}

impl Capture {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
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
        // SAFETY: standard GDI setup; every handle is released in Drop. A DIB
        // section is used (rather than GetDIBits on a selected bitmap, which
        // GDI does not allow) so the pixels can be read directly.
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0)
                .expect("CreateDIBSection for screen capture");
            SelectObject(mem, bitmap.into());
            Self {
                screen,
                mem,
                bitmap,
                bits: bits.cast(),
                x,
                y,
                w,
                h,
                pixels: vec![0; (w * h * 4) as usize],
            }
        }
    }

    /// Grab the rectangle into `pixels`. Returns false if the copy failed.
    pub fn grab(&mut self) -> bool {
        // SAFETY: `bits` points at w*h*4 bytes owned by the DIB section, which
        // lives as long as self; GdiFlush makes sure the blit has landed.
        unsafe {
            if BitBlt(
                self.mem,
                0,
                0,
                self.w,
                self.h,
                Some(self.screen),
                self.x,
                self.y,
                SRCCOPY | CAPTUREBLT,
            )
            .is_err()
            {
                return false;
            }
            let _ = GdiFlush();
            std::ptr::copy_nonoverlapping(self.bits, self.pixels.as_mut_ptr(), self.pixels.len());
        }
        true
    }

    /// Luma 0..255 of a pixel.
    pub fn luma(&self, x: i32, y: i32) -> u8 {
        let i = ((y * self.w + x) * 4) as usize;
        let (b, g, r) = (
            self.pixels[i] as u32,
            self.pixels[i + 1] as u32,
            self.pixels[i + 2] as u32,
        );
        ((r * 54 + g * 183 + b * 19) >> 8) as u8
    }

    /// Leftmost and rightmost "lit" pixel on row `y` between columns `x0`
    /// and `x1`, where a pixel of luma `lo` counts as background and `hi` or
    /// brighter as fully lit. Sub-pixel edges come from the partly lit
    /// boundary pixels. `None` if nothing on the row is at least half lit.
    pub fn lit_span(&self, y: i32, x0: i32, x1: i32, lo: u8, hi: u8) -> Option<(f32, f32)> {
        let cover = |x: i32| {
            if x < x0 || x >= x1 {
                0.0
            } else {
                ((f32::from(self.luma(x, y)) - f32::from(lo)) / f32::from(hi - lo)).clamp(0.0, 1.0)
            }
        };
        let first = (x0..x1).find(|x| cover(*x) >= 0.5)?;
        let last = (x0..x1).rev().find(|x| cover(*x) >= 0.5)?;
        // The boundary pixels count for as much as they are lit.
        let left = first as f32 + 1.0 - cover(first) - cover(first - 1);
        let right = last as f32 + cover(last) + cover(last + 1);
        Some((left, right))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // SAFETY: handles created in new() and not used after this.
        unsafe {
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.mem);
            ReleaseDC(None, self.screen);
        }
    }
}
