//! Pictures of parts of the screen.
//!
//! A copy waits for the next frame of `dwm.exe`, however small it is. That takes 13 to
//! 16 ms on a display with 60 Hz, so only a thread that has the time may ask for one.

use std::ffi::c_void;

use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC,
    ReleaseDC, SelectObject, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HALFTONE, HBITMAP, HDC, HGDIOBJ, SRCCOPY,
};

use crate::core::geometry::RectPx;

/// A picture in memory that GDI can draw into.
pub struct Picture {
    dc: HDC,
    bitmap: HBITMAP,
    /// What was in `dc` before. It has to go back there in the end.
    previous: HGDIOBJ,
    bits: *const [u8; 4],
    size: (i32, i32),
}

impl Picture {
    /// `None` without a size, or if Windows has no memory for it.
    pub fn new(width: i32, height: i32) -> Option<Self> {
        if width < 1 || height < 1 {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // The first row is the topmost one.
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: the header describes the bitmap completely. Both handles belong to the
        // new value, which releases them.
        unsafe {
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() || bits.is_null() {
                let _ = DeleteDC(dc);
                let _ = DeleteObject(bitmap.into());
                return None;
            }
            Some(Self {
                dc,
                bitmap,
                previous: SelectObject(dc, bitmap.into()),
                bits: bits.cast(),
                size: (width, height),
            })
        }
    }

    /// Fills the picture with a part of the screen. A larger part gets smaller, and each
    /// pixel is then the average of several. Returns `false` where Windows shows nothing,
    /// for example while the PC is locked.
    pub fn copy_screen(&mut self, area: &RectPx) -> bool {
        // SAFETY: the device context of the screen is released right after its use.
        unsafe {
            let screen = GetDC(None);
            let is_done = !screen.is_invalid() && self.copy(screen, area);
            ReleaseDC(None, screen);
            is_done
        }
    }

    /// # Safety
    /// `source` must be a valid device context.
    unsafe fn copy(&mut self, source: HDC, area: &RectPx) -> bool {
        let (width, height) = self.size;
        let (left, top) = (area.left, area.top);
        let is_same_size = (area.width(), area.height()) == self.size;
        let is_done = if is_same_size {
            BitBlt(
                self.dc,
                0,
                0,
                width,
                height,
                Some(source),
                left,
                top,
                SRCCOPY,
            )
            .is_ok()
        } else {
            // The only mode that takes averages.
            SetStretchBltMode(self.dc, HALFTONE);
            StretchBlt(
                self.dc,
                0,
                0,
                width,
                height,
                Some(source),
                left,
                top,
                area.width(),
                area.height(),
                SRCCOPY,
            )
            .as_bool()
        };
        // GDI may still draw after it returns.
        GdiFlush().as_bool() && is_done
    }

    pub fn width(&self) -> i32 {
        self.size.0
    }

    /// For somebody else who draws into it. `finished` has the result.
    pub fn dc(&self) -> HDC {
        self.dc
    }

    /// The pixels, as soon as everything is drawn.
    pub fn finished(&mut self) -> &[[u8; 4]] {
        // SAFETY: no preconditions.
        unsafe {
            let _ = GdiFlush();
        }
        self.pixels()
    }

    /// The rows from top to bottom. A pixel is blue, green, red, and a byte without any
    /// meaning.
    pub fn pixels(&self) -> &[[u8; 4]] {
        let count = self.size.0 as usize * self.size.1 as usize;
        // SAFETY: the bitmap has this many pixels and lives as long as `self`. GDI only
        // writes into it with `&mut self`, and has finished when that returns.
        unsafe { std::slice::from_raw_parts(self.bits, count) }
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: both handles were created together with this value.
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::live_test_lock;
    use windows::Win32::Graphics::Gdi::{PatBlt, BLACKNESS, WHITENESS};
    use windows::Win32::System::Threading::{GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS};

    /// Black, with a white rectangle.
    fn source(width: i32, height: i32, white: RectPx) -> Picture {
        let picture = Picture::new(width, height).unwrap();
        // SAFETY: the device context belongs to the picture.
        unsafe {
            let _ = PatBlt(picture.dc, 0, 0, width, height, BLACKNESS);
            let (w, h) = (white.width(), white.height());
            let _ = PatBlt(picture.dc, white.left, white.top, w, h, WHITENESS);
            let _ = GdiFlush();
        }
        picture
    }

    #[test]
    fn a_copy_has_the_pixels_of_its_part() {
        let source = source(40, 20, RectPx::new(10, 5, 30, 15));
        let mut copy = Picture::new(4, 2).unwrap();
        // SAFETY: the source is valid.
        let is_done = unsafe { copy.copy(source.dc, &RectPx::new(8, 4, 12, 6)) };
        assert!(is_done);
        assert_eq!(copy.width(), 4);
        let greens: Vec<_> = copy.pixels().iter().map(|pixel| pixel[1]).collect();
        assert_eq!(greens, [0, 0, 0, 0, 0, 0, 255, 255]);
    }

    #[test]
    fn a_smaller_copy_has_averages() {
        // The left half of the part is white.
        let source = source(64, 64, RectPx::new(0, 0, 32, 64));
        let mut copy = Picture::new(4, 1).unwrap();
        // SAFETY: the source is valid.
        let is_done = unsafe { copy.copy(source.dc, &RectPx::new(16, 0, 48, 64)) };
        assert!(is_done);
        let greens: Vec<_> = copy.pixels().iter().map(|pixel| pixel[1]).collect();
        assert!(greens[0] > 250 && greens[3] < 5, "{greens:?}");
    }

    #[test]
    fn a_picture_needs_a_size() {
        for (width, height) in [(0, 4), (4, 0), (-3, 4), (4, -3)] {
            assert!(Picture::new(width, height).is_none());
        }
    }

    #[test]
    fn pictures_leave_nothing_behind() {
        let _live = live_test_lock();
        // SAFETY: plain call for this process.
        let count = || unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) };
        let take = || {
            let mut picture = Picture::new(64, 4).unwrap();
            picture.copy_screen(&RectPx::new(0, 0, 640, 40));
        };
        take();
        let before = count();
        (0..5).for_each(|_| take());
        assert!(count() <= before, "{} objects, {before} before", count());
    }
}
