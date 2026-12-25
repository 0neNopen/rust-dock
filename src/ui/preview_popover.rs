//! Live window previews above a dock icon.
//!
//! DWM draws each thumbnail straight from the source window, so previews are
//! live without copying a single pixel in this process.

use std::rc::Rc;

use windows::core::Result;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY,
    DWM_TNP_RECTDESTINATION, DWM_TNP_VISIBLE,
};

use crate::core::dock_state::ItemWindow;
use crate::core::events::{Surface, WindowId};
use crate::core::geometry::{RectF, RectPx};
use crate::platform::hwnd;
use crate::platform::window::EventQueue;
use crate::ui::compositor::{Glass, Renderer, Rim, TextAlign, TextStyle};
use crate::ui::popover::{Placement, PopoverWindow};
use crate::ui::theme;

const PAD: f32 = 8.0;
const CARD_GAP: f32 = 6.0;
const CARD_PAD: f32 = 8.0;
const HEADER_HEIGHT: f32 = 28.0;
const CLOSE_BUTTON: f32 = 20.0;
const CLOSE_CROSS: f32 = 7.0;
const CLOSE_STROKE: f32 = 1.5;
const POPOVER_RADIUS: f32 = 16.0;
const CARD_RADIUS: f32 = 10.0;
const PLACEHOLDER_ICON: f32 = 44.0;

/// Geometry of one preview card, in popover DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardLayout {
    pub card: RectF,
    pub title: RectF,
    pub close: RectF,
    pub preview: RectF,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PopoverLayout {
    pub width: f32,
    pub height: f32,
    pub cards: Vec<CardLayout>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverHit {
    Card(usize),
    Close(usize),
}

/// The largest centered rectangle with the source's shape. Never enlarges.
pub fn aspect_fit(source_w: f32, source_h: f32, area: &RectF) -> RectF {
    let scale = if source_w > 0.0 && source_h > 0.0 {
        (area.w / source_w).min(area.h / source_h).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (w, h) = (source_w * scale, source_h * scale);
    RectF::new(area.center_x() - w / 2.0, area.y + (area.h - h) / 2.0, w, h)
}

/// Arranges as many cards as fit, in rows of equal length.
pub fn layout_cards(count: usize, max_w: f32, max_h: f32, scale: f32) -> PopoverLayout {
    let (card_w, card_h) = (
        theme::PREVIEW_CARD_WIDTH * scale,
        theme::PREVIEW_CARD_HEIGHT * scale,
    );
    let (pad, gap) = (PAD * scale, CARD_GAP * scale);
    let fits = |space: f32, size: f32| {
        (((space - 2.0 * pad + gap) / (size + gap)).floor() as usize).max(1)
    };
    let rows = count.div_ceil(fits(max_w, card_w)).min(fits(max_h, card_h));
    if rows == 0 {
        return PopoverLayout::default();
    }
    let count = count.min(rows * fits(max_w, card_w));
    let columns = count.div_ceil(rows);
    let span = |n: usize, size: f32| 2.0 * pad + n as f32 * size + (n - 1) as f32 * gap;

    let cards = (0..count)
        .map(|index| {
            let card = RectF::new(
                pad + (index % columns) as f32 * (card_w + gap),
                pad + (index / columns) as f32 * (card_h + gap),
                card_w,
                card_h,
            );
            let inset = CARD_PAD * scale;
            let header = HEADER_HEIGHT * scale;
            let button = CLOSE_BUTTON * scale;
            let close = RectF::new(
                card.right() - inset / 2.0 - button,
                card.y + (header - button) / 2.0,
                button,
                button,
            );
            CardLayout {
                card,
                title: RectF::new(
                    card.x + inset,
                    card.y,
                    close.x - inset / 2.0 - (card.x + inset),
                    header,
                ),
                close,
                preview: RectF::new(
                    card.x + inset,
                    card.y + header,
                    card.w - 2.0 * inset,
                    card.h - header - inset,
                ),
            }
        })
        .collect();
    PopoverLayout {
        width: span(columns, card_w),
        height: span(rows, card_h),
        cards,
    }
}

impl PopoverLayout {
    pub fn hit_test(&self, x: f32, y: f32) -> Option<PopoverHit> {
        let index = self.cards.iter().position(|c| c.card.contains(x, y))?;
        Some(if self.cards[index].close.contains(x, y) {
            PopoverHit::Close(index)
        } else {
            PopoverHit::Card(index)
        })
    }
}

/// A registered DWM thumbnail.
struct Thumbnail(isize);

impl Thumbnail {
    fn register(target: HWND, source: WindowId) -> Option<Self> {
        // SAFETY: DWM validates both windows. The target outlives the thumbnail
        // because it is declared after it in `PreviewPopover`.
        unsafe { DwmRegisterThumbnail(target, hwnd(source)) }
            .ok()
            .map(Self)
    }

    fn source_size(&self) -> (f32, f32) {
        // SAFETY: the thumbnail is registered while `self` lives.
        let size = unsafe { DwmQueryThumbnailSourceSize(self.0) }.unwrap_or_default();
        (size.cx as f32, size.cy as f32)
    }

    fn show(&self, rect: &RectPx, opacity: f32) {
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

    fn hide(&self) {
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

impl Drop for Thumbnail {
    fn drop(&mut self) {
        // SAFETY: registered in `register` and unregistered only here.
        unsafe {
            let _ = DwmUnregisterThumbnail(self.0);
        }
    }
}

struct Entry {
    window: ItemWindow,
    /// `None` for a minimized window: DWM keeps no picture of it, and an old
    /// thumbnail would stay on screen above the placeholder.
    thumbnail: Option<Thumbnail>,
}

impl Entry {
    fn new(window: &ItemWindow, known: Option<Thumbnail>, target: HWND) -> Self {
        let thumbnail = if window.minimized {
            None
        } else {
            known.or_else(|| Thumbnail::register(target, window.id))
        };
        Self {
            window: window.clone(),
            thumbnail,
        }
    }

    /// The live image and its size in pixels, unless the source has no content.
    fn live_image(&self) -> Option<(&Thumbnail, f32, f32)> {
        let thumbnail = self.thumbnail.as_ref()?;
        let (w, h) = thumbnail.source_size();
        (w > 0.0 && h > 0.0).then_some((thumbnail, w, h))
    }
}

/// The cards for `count` windows, and where the popover goes in monitor DIPs.
/// Windows that would need a place in Nusa's zone get no card.
fn arrange(count: usize, place: &Placement) -> (PopoverLayout, RectF) {
    let (width, height) = place.max_size();
    let layout = layout_cards(count, width, height, place.scale);
    let rect = place.rect(layout.width, layout.height);
    (layout, rect)
}

/// The preview window.
pub struct PreviewPopover {
    entries: Vec<Entry>,
    layout: PopoverLayout,
    app_key: String,
    app_name: String,
    hover: Option<PopoverHit>,
    window: PopoverWindow,
}

impl PreviewPopover {
    pub fn new(queue: Rc<EventQueue>) -> Result<Self> {
        Ok(Self {
            entries: Vec::new(),
            layout: PopoverLayout::default(),
            app_key: String::new(),
            app_name: String::new(),
            hover: None,
            window: PopoverWindow::new(Surface::Popover, queue)?,
        })
    }

    pub fn window(&self) -> &PopoverWindow {
        &self.window
    }

    /// Opens the popover, or updates it in place. The caller renders it next.
    pub fn show(
        &mut self,
        renderer: &Renderer,
        place: &Placement,
        app_key: &str,
        app_name: &str,
        windows: &[ItemWindow],
    ) -> Result<()> {
        if self.app_key != app_key {
            self.hover = None;
        }
        self.app_key = app_key.to_owned();
        self.app_name = app_name.to_owned();
        let (layout, rect) = arrange(windows.len(), place);
        let mut old = std::mem::take(&mut self.entries);
        self.entries = windows
            .iter()
            .take(layout.cards.len())
            .map(|window| {
                let known = old.iter_mut().find(|e| e.window.id == window.id);
                let known = known.and_then(|e| e.thumbnail.take());
                Entry::new(window, known, self.window.hwnd())
            })
            .collect();
        self.layout = layout;
        self.window.open(renderer, place, &rect)
    }

    pub fn hide(&mut self) {
        self.window.hide();
        self.entries.clear();
        self.hover = None;
        self.app_key.clear();
    }

    pub fn hit_test(&self, x: i32, y: i32) -> Option<PopoverHit> {
        let (x, y) = self.window.to_dips(x, y);
        self.layout.hit_test(x, y)
    }

    /// Returns whether the highlight changed.
    pub fn set_hover(&mut self, hit: Option<PopoverHit>) -> bool {
        std::mem::replace(&mut self.hover, hit) != hit
    }

    pub fn window_at(&self, index: usize) -> Option<WindowId> {
        self.entries.get(index).map(|entry| entry.window.id)
    }

    pub fn tick(&mut self, dt: f32) {
        self.window.tick(dt);
    }

    pub fn render(&mut self, renderer: &mut Renderer) -> Result<()> {
        let (s, dpi) = (self.window.scale(), self.window.dpi_scale());
        let bounds = self.window.bounds();
        let glass = Glass {
            rect: RectF::new(
                0.0,
                0.0,
                bounds.width() as f32 / dpi,
                bounds.height() as f32 / dpi,
            ),
            radius: POPOVER_RADIUS * s,
            tint: renderer.style().popover(),
            rim: Rim::Dock,
        };
        let (key, name) = (&self.app_key, &self.app_name);
        let (entries, layout, hover) = (&self.entries, &self.layout, self.hover);
        // Asked once per frame, so that image and placeholder never disagree.
        let images: Vec<_> = entries.iter().map(Entry::live_image).collect();
        // DWM applies thumbnail changes a frame before composition commits, so
        // the images fade in slightly after the glass behind them.
        let image_opacity = ((self.window.opacity() - 0.4) / 0.6).clamp(0.0, 1.0);
        for ((entry, image), card) in entries.iter().zip(&images).zip(&layout.cards) {
            match image {
                Some((thumbnail, w, h)) => {
                    // The source size is in pixels, and so is the fitted area.
                    let area = card.preview;
                    let area = RectF::new(area.x * dpi, area.y * dpi, area.w * dpi, area.h * dpi);
                    let fit = aspect_fit(*w, *h, &area).to_px(1.0);
                    thumbnail.show(&fit, image_opacity);
                }
                None => {
                    if let Some(empty) = &entry.thumbnail {
                        empty.hide();
                    }
                }
            }
        }
        self.window.render(renderer, &[glass], |canvas| {
            let ink = canvas.ink();
            canvas.glass(&glass);
            for (index, (entry, card)) in entries.iter().zip(&layout.cards).enumerate() {
                let over_close = hover == Some(PopoverHit::Close(index));
                let over_card = over_close || hover == Some(PopoverHit::Card(index));
                if over_card {
                    canvas.highlight(&card.card, CARD_RADIUS * s);
                }
                let title = match entry.window.title.trim() {
                    "" => name.as_str(),
                    title => title,
                };
                let title_color = if over_card { ink.primary } else { ink.quiet };
                let (style, align) = (TextStyle::Label, TextAlign::Leading);
                canvas.text(title, &card.title, style, align, title_color);

                if over_close {
                    canvas.fill(&card.close, card.close.w / 2.0, theme::ACCENT_RED);
                }
                let inset = (card.close.w - CLOSE_CROSS * s) / 2.0;
                let cross = card.close.inset(inset, inset);
                canvas.cross(&cross, CLOSE_STROKE * s, title_color);

                if images[index].is_none() {
                    let side = PLACEHOLDER_ICON * s;
                    let (x, y) = (card.preview.center_x(), card.preview.center_y());
                    let icon = RectF::new(x - side / 2.0, y - side / 2.0, side, side);
                    canvas.icon(key, name, &icon, 0.9);
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::dock_state::Process;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::popover::tests::place;

    const AREA: RectF = RectF::new(10.0, 20.0, 184.0, 98.0);

    #[test]
    fn thumbnails_keep_their_shape_and_stay_centered() {
        for (w, h) in [(1920.0, 1080.0), (600.0, 1200.0), (3000.0, 100.0)] {
            let fit = aspect_fit(w, h, &AREA);
            assert!((fit.w / fit.h - w / h).abs() / (w / h) < 0.001);
            assert!(fit.w <= AREA.w + 0.001 && fit.h <= AREA.h + 0.001);
            assert!(
                fit.w > AREA.w - 0.001 || fit.h > AREA.h - 0.001,
                "fills one axis"
            );
            assert!((fit.center_x() - AREA.center_x()).abs() < 0.001);
            assert!((fit.y - AREA.y - (AREA.bottom() - fit.bottom())).abs() < 0.001);
        }
    }

    #[test]
    fn small_or_empty_sources_are_not_enlarged() {
        let fit = aspect_fit(50.0, 20.0, &AREA);
        assert_eq!((fit.w, fit.h), (50.0, 20.0));
        for (w, h) in [(0.0, 100.0), (100.0, 0.0), (-5.0, 5.0)] {
            let fit = aspect_fit(w, h, &AREA);
            assert_eq!((fit.w, fit.h), (0.0, 0.0));
        }
    }

    #[test]
    fn cards_have_the_design_size_and_disjoint_parts() {
        for scale in [0.85, 1.0, 1.5] {
            let layout = layout_cards(3, 1900.0, 800.0, scale);
            assert_eq!(layout.cards.len(), 3);
            for card in &layout.cards {
                assert!((card.card.w - theme::PREVIEW_CARD_WIDTH * scale).abs() < 0.01);
                assert!((card.card.h - theme::PREVIEW_CARD_HEIGHT * scale).abs() < 0.01);
                assert!(card.title.right() <= card.close.x, "title meets the button");
                assert!(card.close.right() <= card.card.right());
                assert!(card.preview.y >= card.title.bottom().max(card.close.bottom()));
                assert!(card.preview.bottom() < card.card.bottom());
            }
            for pair in layout.cards.windows(2) {
                assert!(pair[0].card.right() < pair[1].card.x);
            }
        }
    }

    #[test]
    fn many_windows_wrap_and_never_leave_the_available_space() {
        let layout = layout_cards(7, 900.0, 600.0, 1.0);
        assert_eq!(layout.cards.len(), 7);
        assert!(layout.width <= 900.0 && layout.height <= 600.0);
        assert!(layout.cards[4].card.y > layout.cards[0].card.y);
        let crowded = layout_cards(60, 900.0, 600.0, 1.0);
        assert!(crowded.cards.len() < 60 && crowded.cards.len() >= 12);
        assert!(crowded.height <= 600.0);
        assert_eq!(
            layout_cards(5, 50.0, 50.0, 1.0).cards.len(),
            1,
            "always one"
        );
    }

    #[test]
    fn dozens_of_windows_never_reach_into_nusas_zone() {
        for dpi in [96, 120, 144] {
            for scale in [0.85, 1.0, 1.5] {
                let place = place(dpi, 1200, scale);
                let (width, _) = place.max_size();
                for count in [1, 7, 60, 400] {
                    let (layout, rect) = arrange(count, &place);
                    assert!(rect.y >= 240.0, "{count} at {dpi} dpi, {scale}: {rect:?}");
                    assert!(rect.x >= 8.0 && rect.right() <= width + 8.0);
                    assert!(!layout.cards.is_empty() && layout.cards.len() <= count);
                }
                let (layout, rect) = arrange(400, &place);
                let row = (theme::PREVIEW_CARD_HEIGHT + CARD_GAP) * scale;
                assert!(
                    layout.cards.len() > 1 && rect.y < 240.0 + row,
                    "space is used"
                );
            }
        }
    }

    #[test]
    fn closing_the_preview_forgets_its_windows() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut popover = PreviewPopover::new(Rc::default()).unwrap();
        let window = ItemWindow {
            id: 0,
            title: "Window".to_owned(),
            minimized: true,
            process: Process::default(),
        };
        let place = place(96, 1000, 1.0);
        popover
            .show(&renderer, &place, "app", "App", &[window])
            .unwrap();
        popover.render(&mut renderer).unwrap();
        assert!(popover.window().is_open());
        assert_eq!(popover.window_at(0), Some(0));
        popover.hide();
        assert!(!popover.window().is_open() && !popover.window().has_gpu_resources());
        assert_eq!(popover.window_at(0), None);
    }

    #[test]
    fn the_close_button_wins_over_its_card() {
        let layout = layout_cards(2, 1900.0, 800.0, 1.0);
        let second = layout.cards[1];
        let close = second.close;
        assert_eq!(
            layout.hit_test(close.center_x(), close.y + close.h / 2.0),
            Some(PopoverHit::Close(1))
        );
        assert_eq!(
            layout.hit_test(second.preview.center_x(), second.preview.y + 5.0),
            Some(PopoverHit::Card(1))
        );
        assert_eq!(layout.hit_test(1.0, 1.0), None);
    }
}
