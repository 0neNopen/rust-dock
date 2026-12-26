//! Cards of open windows, each with a live picture of its window. Alt+Tab and the overview
//! show the same ones.

use windows::Win32::Foundation::HWND;

use crate::core::events::WindowId;
use crate::core::geometry::{aspect_fit, RectF};
use crate::core::open_windows::{arrange, shape_of, CardSize, Grid, OpenWindow};
use crate::platform::thumbnail::Thumbnail;
use crate::platform::win_tracker::restored_size;
use crate::ui::compositor::{Canvas, TextAlign};
use crate::ui::painter::Painter;
use crate::ui::theme;
use crate::ui::tones::Tones;

/// Around the picture of a card.
const PAD: f32 = 8.0;
const HEADER: f32 = 34.0;
const GAP: f32 = 6.0;
const ICON: f32 = 20.0;
const ICON_GAP: f32 = 7.0;
const CLOSE: f32 = 20.0;
const CLOSE_CROSS: f32 = 7.0;
const CLOSE_STROKE: f32 = 1.5;
/// The line that marks a minimized window. It is where its button in a title bar is.
const LINE: (f32, f32) = (9.0, 1.5);
/// The same as that of the ring around the chosen card.
pub const CARD_RADIUS: f32 = theme::DROP_RING_RADIUS;
/// Instead of a picture.
const PLACEHOLDER_ICON: f32 = 48.0;
const PLACEHOLDER_RADIUS: f32 = 8.0;
/// How much of the picture of a minimized window can be seen, and how dense the plate below
/// it is. Without one, the windows behind the glass would shine through the picture.
const MINIMIZED: f32 = 0.65;
const PLATE: f32 = 0.6;
const PLATE_RADIUS: f32 = 4.0;

/// The size of the cards with pictures of this height, for a grid.
fn card_size(picture: f32, scale: f32) -> CardSize {
    CardSize {
        frame: (2.0 * PAD * scale, (HEADER + PAD) * scale),
        gap: GAP * scale,
        picture: picture * scale,
        narrowest: 148.0 * scale,
    }
}

/// The parts of a card, in window DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Card {
    pub card: RectF,
    icon: RectF,
    title: RectF,
    close: RectF,
    picture: RectF,
}

impl Card {
    fn new(card: RectF, scale: f32) -> Self {
        let (pad, header) = (PAD * scale, HEADER * scale);
        let middle = card.y + header / 2.0;
        let square = |x: f32, side: f32| {
            let side = side * scale;
            RectF::new(x, middle - side / 2.0, side, side)
        };
        // The icon is as far from the edges as the picture.
        let icon = square(card.x + pad, ICON);
        let close = square(card.right() - (PAD / 2.0 + CLOSE) * scale, CLOSE);
        let left = icon.right() + ICON_GAP * scale;
        Self {
            card,
            icon,
            title: RectF::new(left, card.y, close.x - PAD / 2.0 * scale - left, header),
            close,
            picture: RectF::new(
                card.x + pad,
                card.y + header,
                card.w - 2.0 * pad,
                card.h - header - pad,
            ),
        }
    }

    /// The icon with a title of this width. The rest of the header may be above something
    /// that is much brighter or darker.
    fn text(&self, width: f32) -> RectF {
        let right = self.title.x + width.min(self.title.w);
        RectF {
            x: self.icon.x,
            w: right - self.icon.x,
            ..self.title
        }
    }
}

/// What the pointer can be on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardHit {
    Card(usize),
    Close(usize),
}

impl CardHit {
    pub fn index(self) -> usize {
        match self {
            Self::Card(index) | Self::Close(index) => index,
        }
    }
}

/// A window of which there is a picture, or not.
struct Watched {
    id: WindowId,
    minimized: bool,
    thumbnail: Option<Thumbnail>,
    /// How large the window is, in pixels.
    size: (f32, f32),
}

impl Watched {
    fn new(target: HWND, window: &OpenWindow, known: Option<Thumbnail>) -> Self {
        let thumbnail = known.or_else(|| Thumbnail::register(target, window.id));
        let source = thumbnail
            .as_ref()
            .map_or((0.0, 0.0), Thumbnail::source_size);
        let expected = if window.minimized {
            restored_size(window.id).unwrap_or_default()
        } else {
            source
        };
        let thumbnail = thumbnail.filter(|thumbnail| thumbnail.is_picture_of(expected));
        Self {
            id: window.id,
            minimized: window.minimized,
            size: thumbnail.as_ref().map_or(expected, |_| source),
            thumbnail,
        }
    }

    /// The place of its picture in this area, in pixels. The size of the window is in pixels
    /// as well, and no picture is larger than its window.
    fn fit(&self, area: &RectF, dpi_scale: f32) -> RectF {
        let px = |value: f32| value * dpi_scale;
        let area = RectF::new(px(area.x), px(area.y), px(area.w), px(area.h));
        aspect_fit(self.size.0, self.size.1, &area)
    }
}

/// The cards of some windows, in the same order.
#[derive(Default)]
pub struct WindowCards {
    watched: Vec<Watched>,
    cards: Vec<Card>,
    scale: f32,
}

impl WindowCards {
    /// Takes the pictures of these windows, for the window `target`. Whatever is not shown
    /// any more is let go.
    pub fn watch<'a>(&mut self, target: HWND, windows: impl Iterator<Item = &'a OpenWindow>) {
        let mut old = std::mem::take(&mut self.watched);
        let mut known = |window: &OpenWindow| {
            let same = |known: &&mut Watched| known.id == window.id;
            old.iter_mut().find(same)?.thumbnail.take()
        };
        self.watched = windows
            .map(|window| Watched::new(target, window, known(window)))
            .collect();
    }

    /// The shapes of the windows, for a grid.
    pub fn shapes(&self) -> Vec<f32> {
        let shape = |watched: &Watched| shape_of(watched.size.0, watched.size.1);
        self.watched.iter().map(shape).collect()
    }

    /// The cards in an area of this size, and their scale. They are smaller than wanted if
    /// there are so many windows that some would have no card.
    pub fn arrange(&self, room: (f32, f32), picture: f32, scale: f32) -> (Grid, f32) {
        const SMALLEST: f32 = 0.7;
        let shapes = self.shapes();
        let mut scale = scale;
        loop {
            let grid = arrange(&shapes, room, &card_size(picture, scale));
            if grid.cards.len() == shapes.len() || scale <= SMALLEST {
                return (grid, scale);
            }
            scale = (scale * 0.9).max(SMALLEST);
        }
    }

    /// Puts the cards where the grid has them. Its corner is at `origin`.
    pub fn place(&mut self, grid: &Grid, origin: (f32, f32), scale: f32) {
        self.scale = scale;
        let card = |rect: &RectF| {
            let rect = RectF::new(rect.x + origin.0, rect.y + origin.1, rect.w, rect.h);
            Card::new(rect, scale)
        };
        self.cards = grid.cards.iter().map(card).collect();
    }

    /// Lets go of all pictures.
    pub fn clear(&mut self) {
        self.watched.clear();
        self.cards.clear();
    }

    pub fn len(&self) -> usize {
        self.cards.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    /// The places of the cards, for the arrow keys.
    pub fn rects(&self) -> Vec<RectF> {
        self.cards.iter().map(|card| card.card).collect()
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<CardHit> {
        let index = self.cards.iter().position(|c| c.card.contains(x, y))?;
        Some(if self.cards[index].close.contains(x, y) {
            CardHit::Close(index)
        } else {
            CardHit::Card(index)
        })
    }

    /// Shows the live pictures, above everything that is drawn.
    pub fn show_pictures(&self, opacity: f32, dpi_scale: f32) {
        for (watched, card) in self.watched.iter().zip(&self.cards) {
            let Some(thumbnail) = &watched.thumbnail else {
                continue;
            };
            let place = watched.fit(&card.picture, dpi_scale).to_px(1.0);
            let share = if watched.minimized { MINIMIZED } else { 1.0 };
            thumbnail.show(&place, opacity * share);
        }
    }

    /// What is below the picture of a minimized window, in window DIPs.
    fn plate(&self, index: usize, dpi_scale: f32) -> Option<RectF> {
        let (watched, card) = (self.watched.get(index)?, self.cards.get(index)?);
        if !watched.minimized || watched.thumbnail.is_none() {
            return None;
        }
        let RectF { x, y, w, h } = watched.fit(&card.picture, dpi_scale);
        let dip = |px: f32| px / dpi_scale;
        Some(RectF::new(dip(x), dip(y), dip(w), dip(h)))
    }

    /// Draws everything but the pictures.
    pub fn draw<'a>(
        &self,
        canvas: &mut Canvas,
        tones: &Tones,
        windows: impl Iterator<Item = &'a OpenWindow>,
        chosen: Option<usize>,
        hover: Option<CardHit>,
    ) {
        for (index, (window, card)) in windows.zip(&self.cards).enumerate() {
            let hit = hover.filter(|hit| hit.index() == index);
            let look = Look {
                is_chosen: chosen == Some(index),
                hit,
                has_picture: self.watched[index].thumbnail.is_some(),
            };
            let plate = self.plate(index, canvas.dpi_scale());
            let text = card.text(canvas.label_width(window.name()));
            tones.draw(canvas, &text, |painter| {
                draw_card(painter, window, card, look);
                if let Some(plate) = plate {
                    // White below dark text, and black below light text.
                    let color = painter.ink.halo.with_alpha(PLATE);
                    painter.canvas.fill(&plate, PLATE_RADIUS * painter.s, color);
                }
            });
            // A wide card may end above another window than the one below its name.
            tones.draw(canvas, &card.close, |painter| {
                draw_end(painter, window, card, look);
            });
        }
    }
}

#[derive(Clone, Copy)]
struct Look {
    is_chosen: bool,
    hit: Option<CardHit>,
    has_picture: bool,
}

fn draw_card(painter: &mut Painter, window: &OpenWindow, card: &Card, look: Look) {
    let (ink, s) = (painter.ink, painter.s);
    if look.is_chosen {
        let area = painter.canvas.on_pixels(&card.card);
        painter.canvas.ring(&area);
    } else if look.hit.is_some() {
        painter.canvas.highlight(&card.card, CARD_RADIUS * s);
    }
    let (key, name) = (&window.app_key, &window.app_name);
    let is_bright = look.is_chosen || look.hit.is_some();
    let color = if is_bright { ink.primary } else { ink.quiet };
    let icon = painter.canvas.on_pixels(&card.icon);
    painter.canvas.icon(key, name, &icon, 1.0);
    painter.label(window.name(), &card.title, TextAlign::Leading, color);
    if !look.has_picture {
        let film = ink.film.with_alpha(ink.film.a * 0.5);
        let radius = PLACEHOLDER_RADIUS * s;
        painter.canvas.fill(&card.picture, radius, film);
        let side = PLACEHOLDER_ICON.min(card.picture.h / s * 0.6);
        let (x, y) = (card.picture.center_x(), card.picture.center_y());
        let place = painter.square(x, y, side);
        painter.canvas.icon(key, name, &place, 0.9);
    }
}

/// What is after the name: a cross below the pointer, or else a line if it is minimized.
fn draw_end(painter: &mut Painter, window: &OpenWindow, card: &Card, look: Look) {
    let (ink, s) = (painter.ink, painter.s);
    if let Some(hit) = look.hit {
        if matches!(hit, CardHit::Close(_)) {
            let radius = card.close.w / 2.0;
            painter.canvas.fill(&card.close, radius, theme::ACCENT_RED);
        }
        let inset = (card.close.w - CLOSE_CROSS * s) / 2.0;
        let cross = card.close.inset(inset, inset);
        painter.canvas.cross(&cross, CLOSE_STROKE * s, ink.primary);
    } else if window.minimized {
        let (w, h) = (LINE.0 * s, LINE.1 * s);
        let (x, y) = (card.close.center_x(), card.close.center_y());
        let line = RectF::new(x - w / 2.0, y - h / 2.0, w, h);
        let line = painter.canvas.on_pixels(&line);
        painter.canvas.mark(&line, h / 2.0, ink.secondary);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::contrast::LightMap;
    use crate::core::geometry::RectPx;
    use crate::platform::window::{EventQueue, OverlayWindow};
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::compositor::Renderer;
    use crate::ui::theme::Ink;
    use std::rc::Rc;

    fn cards(count: usize, scale: f32) -> WindowCards {
        let grid = arrange(&vec![1.6; count], (1700.0, 860.0), &card_size(150.0, scale));
        let mut cards = WindowCards::default();
        cards.place(&grid, (10.0, 20.0), scale);
        cards
    }

    #[test]
    fn the_ink_fits_the_place_of_the_title() {
        let cards = cards(3, 1.0);
        let card = &cards.cards[1];
        let text = card.text(50.0);
        assert_eq!((text.x, text.right()), (card.icon.x, card.title.x + 50.0));
        assert_eq!((text.y, text.h), (card.card.y, HEADER));
        assert_eq!(card.text(9999.0).right(), card.title.right());
    }

    #[test]
    fn the_cross_can_be_read_where_it_is() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let queue = Rc::new(EventQueue::default());
        let target = OverlayWindow::click_through(queue).unwrap();
        let mut surface = renderer.create_surface(target.hwnd()).unwrap();
        renderer.resize_surface(&mut surface, 400, 300, 96).unwrap();

        let window = OpenWindow::default();
        let mut cards = WindowCards::default();
        cards.watch(HWND::default(), [&window].into_iter());
        cards.place(
            &arrange(&[1.6], (380.0, 280.0), &card_size(150.0, 1.0)),
            (0.0, 0.0),
            1.0,
        );
        let close = cards.cards[0].close;
        // The name is above something white, and the cross above something black.
        let light = |cell: i32| {
            if (cell % 20) * 20 + 10 < close.x as i32 {
                1.0
            } else {
                0.0
            }
        };
        let area = RectPx::new(0, 0, 400, 300);
        let tones = Tones {
            light: Some(Rc::new(LightMap::new(
                area,
                20,
                (0..300).map(light).collect(),
            ))),
            inks: [Ink::LIGHT, Ink::DARK],
            origin: (0, 0),
            dpi_scale: 1.0,
        };
        for (hit, minimized) in [(Some(CardHit::Card(0)), false), (None, true)] {
            let window = OpenWindow {
                minimized,
                ..window.clone()
            };
            let frame = renderer.pixels(&surface, Ink::DARK, |canvas| {
                cards.draw(canvas, &tones, [&window].into_iter(), None, hit);
            });
            let [b, g, r, _] = frame.at(close.center_x(), close.center_y());
            assert!(b.min(g).min(r) > 120, "{b} {g} {r} is lost above black");
        }
    }

    #[test]
    fn the_parts_of_a_card_do_not_touch_each_other() {
        for scale in [0.85, 1.0, 1.5] {
            let cards = cards(3, scale);
            assert_eq!(cards.len(), 3);
            for card in &cards.cards {
                let outer = card.card;
                assert!(card.icon.x >= outer.x && card.icon.y > outer.y);
                assert!(card.icon.right() < card.title.x);
                assert!(card.title.w > 60.0 * scale, "room for a name");
                assert!(card.title.right() < card.close.x);
                assert!(card.close.right() < outer.right());
                assert!(card.picture.y >= card.icon.bottom().max(card.close.bottom()));
                // The same margin on three sides, around a picture in the shape of its window.
                let margin = outer.right() - card.picture.right();
                assert!((outer.bottom() - card.picture.bottom() - margin).abs() < 0.01);
                assert!((card.picture.x - outer.x - margin).abs() < 0.01);
                assert!((card.picture.w / card.picture.h - 1.6).abs() < 0.01);
            }
        }
        assert_eq!(cards(2, 1.0).cards[0].card.x, 10.0);
        assert_eq!(cards(2, 1.0).cards[0].card.y, 20.0);
    }

    #[test]
    fn the_button_wins_over_its_card() {
        let cards = cards(2, 1.0);
        let second = cards.cards[1];
        let (x, y) = (second.close.center_x(), second.close.center_y());
        assert_eq!(cards.hit_test(x, y), Some(CardHit::Close(1)));
        assert_eq!(CardHit::Close(1).index(), 1);
        let (x, y) = (second.picture.center_x(), second.picture.center_y());
        assert_eq!(cards.hit_test(x, y), Some(CardHit::Card(1)));
        assert_eq!(cards.hit_test(1.0, 1.0), None);
        assert_eq!(cards.rects()[1], second.card);
    }

    #[test]
    fn many_windows_get_smaller_cards() {
        let window = |id: WindowId| OpenWindow {
            id: -id,
            ..OpenWindow::default()
        };
        let windows: Vec<_> = (1..=30).map(window).collect();
        let mut cards = WindowCards::default();
        cards.watch(HWND::default(), windows.iter());
        assert_eq!(cards.shapes(), vec![1.6; 30], "none of them exists");
        let (grid, scale) = cards.arrange((1700.0, 860.0), 150.0, 1.4);
        assert_eq!((grid.cards.len(), scale), (30, 1.4));
        let (grid, scale) = cards.arrange((1100.0, 380.0), 150.0, 1.4);
        assert_eq!(grid.cards.len(), 30);
        assert!(scale < 1.4 && scale > 0.7, "{scale}");
        let (grid, scale) = cards.arrange((300.0, 100.0), 150.0, 1.4);
        assert!(!grid.cards.is_empty() && scale == 0.7);
    }
}
