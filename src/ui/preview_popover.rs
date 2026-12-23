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

use crate::core::animation::Spring1D;
use crate::core::dock_state::ItemWindow;
use crate::core::events::{Surface, WindowId};
use crate::core::geometry::{RectF, RectPx};
use crate::platform::hwnd;
use crate::platform::window::{EventQueue, MonitorInfo, OverlayWindow};
use crate::ui::compositor::{Glass, GlassSurface, Renderer, TextAlign};
use crate::ui::shadow::{PaneShadow, Shade};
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
const SCREEN_MARGIN: f32 = 8.0;
/// The top of the monitor belongs to Nusa and its file shelf.
const NUSA_ZONE_HEIGHT: f32 = 240.0;
const REVEAL_OMEGA: f32 = 28.0;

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

/// Left edge of a popover centered on `anchor_x` and kept on the monitor.
pub fn popover_left(anchor_x: f32, width: f32, viewport_w: f32) -> f32 {
    (anchor_x - width / 2.0)
        .min(viewport_w - SCREEN_MARGIN - width)
        .max(SCREEN_MARGIN)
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

/// Where the popover goes, in monitor DIPs.
#[derive(Debug, Clone, Copy)]
pub struct Placement {
    pub monitor: MonitorInfo,
    pub anchor_x: f32,
    /// The popover's bottom edge, measured from the top of the monitor.
    pub bottom: f32,
    pub scale: f32,
    /// The shadow goes below this window, so that it never darkens the dock.
    pub dock: HWND,
}

/// The cards for `count` windows, and where the popover goes in monitor DIPs.
/// Windows that would need a place in Nusa's zone get no card.
fn arrange(count: usize, place: &Placement) -> (PopoverLayout, RectF) {
    let viewport_w = place.monitor.bounds.width() as f32 / place.monitor.dpi_scale();
    let layout = layout_cards(
        count,
        viewport_w - 2.0 * SCREEN_MARGIN,
        place.bottom - NUSA_ZONE_HEIGHT,
        place.scale,
    );
    let rect = RectF::new(
        popover_left(place.anchor_x, layout.width, viewport_w),
        place.bottom - layout.height,
        layout.width,
        layout.height,
    );
    (layout, rect)
}

/// The preview window. GPU resources exist only while it is open.
pub struct PreviewPopover {
    entries: Vec<Entry>,
    surface: Option<GlassSurface>,
    shadow: Option<PaneShadow>,
    layout: PopoverLayout,
    app_key: String,
    app_name: String,
    hover: Option<PopoverHit>,
    reveal: Spring1D,
    bounds: RectPx,
    screen: RectPx,
    scale: f32,
    dpi_scale: f32,
    window: OverlayWindow,
    queue: Rc<EventQueue>,
}

impl PreviewPopover {
    pub fn new(queue: Rc<EventQueue>) -> Result<Self> {
        Ok(Self {
            entries: Vec::new(),
            surface: None,
            shadow: None,
            layout: PopoverLayout::default(),
            app_key: String::new(),
            app_name: String::new(),
            hover: None,
            reveal: Spring1D::new(0.0, REVEAL_OMEGA, 0.004),
            bounds: RectPx::default(),
            screen: RectPx::default(),
            scale: 1.0,
            dpi_scale: 1.0,
            window: OverlayWindow::new(Surface::Popover, queue.clone())?,
            queue,
        })
    }

    pub fn is_open(&self) -> bool {
        self.window.is_visible()
    }

    pub fn app_key(&self) -> &str {
        &self.app_key
    }

    /// Screen rectangle, for telling inside clicks from outside clicks.
    pub fn bounds(&self) -> RectPx {
        self.bounds
    }

    /// Opens the popover, or updates it in place. The caller renders it next.
    pub fn show(
        &mut self,
        renderer: &mut Renderer,
        place: &Placement,
        app_key: &str,
        app_name: &str,
        windows: &[ItemWindow],
    ) -> Result<()> {
        let dpi_scale = place.monitor.dpi_scale();
        let screen = place.monitor.bounds;
        let (layout, rect) = arrange(windows.len(), place);
        // Whole pixels, so that the glass fills the window exactly.
        let left = screen.left + (rect.x * dpi_scale).round() as i32;
        let top = screen.top + (rect.y * dpi_scale).round() as i32;
        let bounds = RectPx::new(
            left,
            top,
            left + (rect.w * dpi_scale).ceil() as i32,
            top + (rect.h * dpi_scale).ceil() as i32,
        );

        if self.app_key != app_key {
            self.hover = None;
        }
        self.app_key = app_key.to_owned();
        self.app_name = app_name.to_owned();
        self.scale = place.scale;
        self.dpi_scale = dpi_scale;
        self.bounds = bounds;
        self.screen = screen;
        self.window.set_bounds(&bounds);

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

        if self.surface.is_none() {
            self.surface = Some(renderer.create_surface(self.window.hwnd(), 1)?);
            // A popover without a shadow is still a popover.
            self.shadow = renderer
                .create_shadow(self.queue.clone())
                .map_err(|error| tracing::warn!(%error, "no popover shadow"))
                .ok();
            self.reveal.snap_to(0.0);
            self.reveal.set_target(1.0);
        }
        self.raise(place.dock);
        if let Some(surface) = &mut self.surface {
            renderer.resize_surface(
                surface,
                bounds.width() as u32,
                bounds.height() as u32,
                place.monitor.dpi,
            )?;
        }
        Ok(())
    }

    /// Puts the popover above the dock and other topmost windows, and its shadow
    /// below the dock.
    pub fn raise(&self, dock: HWND) {
        self.window.raise();
        if let Some(shadow) = &self.shadow {
            shadow.place_below(dock);
        }
    }

    pub fn hide(&mut self) {
        self.window.set_visible(false);
        self.entries.clear();
        self.shadow = None;
        self.surface = None;
        self.hover = None;
        self.app_key.clear();
        self.bounds = RectPx::default();
        self.reveal.snap_to(0.0);
    }

    pub fn hit_test(&self, x: i32, y: i32) -> Option<PopoverHit> {
        let dpi = self.dpi_scale;
        self.layout.hit_test(x as f32 / dpi, y as f32 / dpi)
    }

    /// Returns whether the highlight changed.
    pub fn set_hover(&mut self, hit: Option<PopoverHit>) -> bool {
        std::mem::replace(&mut self.hover, hit) != hit
    }

    pub fn window_at(&self, index: usize) -> Option<WindowId> {
        self.entries.get(index).map(|entry| entry.window.id)
    }

    pub fn needs_animation_tick(&self) -> bool {
        self.is_open() && !self.reveal.is_settled()
    }

    pub fn tick(&mut self, dt: f32) {
        self.reveal.tick(dt);
    }

    pub fn render(&mut self, renderer: &mut Renderer, glass_opacity: f32) -> Result<()> {
        let Some(surface) = &self.surface else {
            return Ok(());
        };
        let s = self.scale;
        let glass = Glass {
            rect: RectF::new(
                0.0,
                0.0,
                self.bounds.width() as f32 / self.dpi_scale,
                self.bounds.height() as f32 / self.dpi_scale,
            ),
            radius: POPOVER_RADIUS * s,
            tint: theme::GLASS_TINT_DARK.with_alpha(theme::popover_opacity(glass_opacity)),
        };
        let (key, name) = (&self.app_key, &self.app_name);
        let (entries, layout, hover) = (&self.entries, &self.layout, self.hover);
        // Asked once per frame, so that image and placeholder never disagree.
        let images: Vec<_> = entries.iter().map(Entry::live_image).collect();
        renderer.render(surface, &[Some(glass)], s, |canvas| {
            canvas.glass(&glass.rect, glass.radius);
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
                let title_color = if over_card {
                    theme::TEXT_PRIMARY
                } else {
                    theme::TEXT_ON_GLASS
                };
                canvas.text(title, &card.title, TextAlign::Leading, title_color);

                if over_close {
                    canvas.fill(&card.close, card.close.w / 2.0, theme::ACCENT_RED);
                }
                let inset = (card.close.w - CLOSE_CROSS * s) / 2.0;
                let cross = RectF::new(
                    card.close.x + inset,
                    card.close.y + inset,
                    CLOSE_CROSS * s,
                    CLOSE_CROSS * s,
                );
                canvas.cross(&cross, CLOSE_STROKE * s, title_color);

                if images[index].is_none() {
                    let area = card.preview;
                    let side = PLACEHOLDER_ICON * s;
                    let icon = RectF::new(
                        area.center_x() - side / 2.0,
                        area.y + (area.h - side) / 2.0,
                        side,
                        side,
                    );
                    canvas.icon(key, name, &icon, 0.9);
                }
            }
        })?;

        surface.set_opacity(self.reveal.value());
        // DWM applies thumbnail changes a frame before composition commits, so
        // the images fade in slightly after the glass behind them.
        let image_opacity = ((self.reveal.value() - 0.4) / 0.6).clamp(0.0, 1.0);
        for ((entry, image), card) in entries.iter().zip(&images).zip(&layout.cards) {
            match image {
                Some((thumbnail, w, h)) => {
                    // The source size is in pixels, and so is the fitted area.
                    let d = self.dpi_scale;
                    let area = card.preview;
                    let area = RectF::new(area.x * d, area.y * d, area.w * d, area.h * d);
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
        if let Some(shadow) = &mut self.shadow {
            shadow.show_or_hide(&Shade {
                pane: self.bounds,
                radius: glass.radius * self.dpi_scale,
                scale: s * self.dpi_scale,
                opacity: self.reveal.value(),
                screen: self.screen,
            });
        }
        // Shown last, so that the first visible frame is complete.
        self.window.set_visible(true);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let bounds = RectPx::new(0, 0, 1920, 1200);
            let monitor = MonitorInfo {
                bounds,
                work: bounds,
                dpi,
            };
            let (width, height) = (1920.0 / monitor.dpi_scale(), 1200.0 / monitor.dpi_scale());
            for scale in [0.85, 1.0, 1.5] {
                let place = Placement {
                    monitor,
                    anchor_x: width / 2.0,
                    // Above a magnified dock on a visible taskbar.
                    bottom: height - 48.0 - 90.0 * scale,
                    scale,
                    dock: HWND::default(),
                };
                for count in [1, 7, 60, 400] {
                    let (layout, rect) = arrange(count, &place);
                    assert!(rect.y >= 240.0, "{count} at {dpi} dpi, {scale}: {rect:?}");
                    assert!(rect.x >= SCREEN_MARGIN && rect.right() <= width - SCREEN_MARGIN);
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
    fn raising_the_dock_never_covers_the_popover() {
        use crate::platform::{live_test_lock, OleGuard};
        use windows::Win32::UI::WindowsAndMessaging::{GetWindow, GW_HWNDNEXT};
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let queue = Rc::new(EventQueue::default());
        let dock = OverlayWindow::new(Surface::Dock, queue.clone()).unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut popover = PreviewPopover::new(queue).unwrap();
        let place = Placement {
            monitor: crate::platform::window::primary_monitor(),
            anchor_x: 300.0,
            bottom: 500.0,
            scale: 1.0,
            dock: dock.hwnd(),
        };
        let window = ItemWindow {
            id: 0,
            title: "Window".to_owned(),
            minimized: true,
        };
        popover
            .show(&mut renderer, &place, "app", "App", &[window])
            .unwrap();
        // The first frame is fully transparent.
        popover.render(&mut renderer, 0.10).unwrap();
        assert!(popover.is_open());

        let is_above = |upper: HWND, lower: HWND| {
            // SAFETY: a plain walk down the z-order.
            let below = |window: &HWND| unsafe { GetWindow(*window, GW_HWNDNEXT) }.ok();
            std::iter::successors(Some(upper), below).any(|window| window == lower)
        };
        let shadow = popover.shadow.as_ref().unwrap().hwnd();
        let in_order = |popover: &PreviewPopover| {
            is_above(popover.window.hwnd(), dock.hwnd()) && is_above(dock.hwnd(), shadow)
        };
        assert!(in_order(&popover));
        dock.raise();
        assert!(!in_order(&popover), "what a foreground change does first");
        popover.raise(dock.hwnd());
        assert!(in_order(&popover));

        popover.hide();
        assert!(!popover.is_open() && popover.shadow.is_none());
    }

    #[test]
    fn the_popover_is_clamped_to_the_monitor() {
        assert_eq!(popover_left(960.0, 200.0, 1920.0), 860.0);
        assert_eq!(popover_left(20.0, 200.0, 1920.0), 8.0);
        assert_eq!(popover_left(1910.0, 200.0, 1920.0), 1712.0);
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
