//! Live pictures of other windows.
//!
//! DWM draws each of them straight from its window, so they are live without copying a
//! single pixel in this process.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY,
    DWM_TNP_RECTDESTINATION, DWM_TNP_VISIBLE,
};

use super::hwnd;
use crate::core::events::WindowId;
use crate::core::geometry::RectPx;

/// The picture of one window in one of ours. It is above everything that is drawn there.
pub struct Thumbnail(isize);

impl Thumbnail {
    pub fn register(target: HWND, source: WindowId) -> Option<Self> {
        // SAFETY: DWM validates both windows. A thumbnail in a window that is gone is gone
        // as well, and all calls fail harmlessly then.
        unsafe { DwmRegisterThumbnail(target, hwnd(source)) }
            .ok()
            .map(Self)
    }

    /// In pixels. Nothing if the window has no content.
    pub fn source_size(&self) -> (f32, f32) {
        // SAFETY: the thumbnail is registered while `self` lives.
        let size = unsafe { DwmQueryThumbnailSourceSize(self.0) }.unwrap_or_default();
        (size.cx as f32, size.cy as f32)
    }

    /// Whether it is a real picture of a window with this size. DWM keeps the last one of a
    /// window that was minimized. A window that nobody has seen yet has only a small gray
    /// card there.
    pub fn is_picture_of(&self, size: (f32, f32)) -> bool {
        is_picture(self.source_size(), size)
    }

    pub fn show(&self, rect: &RectPx, opacity: f32) {
        let properties = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
            rcDestination: RECT {
                left: rect.left,
                top: rect.top,
                right: rect.right,
                bottom: rect.bottom,
            },
            opacity: (opacity * 255.0).round() as u8,
            fVisible: true.into(),
            ..Default::default()
        };
        // SAFETY: as above. It fails harmlessly once the source is gone.
        unsafe {
            let _ = DwmUpdateThumbnailProperties(self.0, &properties);
        }
    }

    pub fn hide(&self) {
        let properties = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_VISIBLE,
            fVisible: false.into(),
            ..Default::default()
        };
        // SAFETY: as in `show`.
        unsafe {
            let _ = DwmUpdateThumbnailProperties(self.0, &properties);
        }
    }
}

fn is_picture(source: (f32, f32), window: (f32, f32)) -> bool {
    let is_something = source.0 > 0.0 && source.1 > 0.0;
    is_something && (source.0 * 2.0 >= window.0 || source.1 * 2.0 >= window.1)
}

impl Drop for Thumbnail {
    fn drop(&mut self) {
        // SAFETY: registered in `register` and unregistered only here.
        unsafe {
            let _ = DwmUnregisterThumbnail(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows has a gray card of 200 by 125 pixels for it.
    #[test]
    fn a_window_that_nobody_has_seen_has_no_picture() {
        assert!(!is_picture((200.0, 125.0), (900.0, 600.0)));
        assert!(!is_picture((0.0, 0.0), (900.0, 600.0)));
        assert!(!is_picture((160.0, 28.0), (1920.0, 1140.0)));
        assert!(is_picture((886.0, 593.0), (900.0, 600.0)));
        // It is maximized as soon as it is back, and smaller than that later.
        assert!(is_picture((1920.0, 1140.0), (900.0, 600.0)));
        assert!(is_picture((640.0, 480.0), (0.0, 0.0)), "of unknown size");
    }
}
