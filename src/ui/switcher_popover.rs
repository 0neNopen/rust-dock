//! The glass of Alt+Tab: a card with a live picture for each window, in the middle of the
//! screen.

use std::rc::Rc;

use windows::core::Result;

use crate::core::contrast::LightMap;
use crate::core::events::{Key, Surface, WindowId};
use crate::core::geometry::RectF;
use crate::core::switcher_state::SwitcherState;
use crate::platform::window::{cursor_position, EventQueue};
use crate::ui::compositor::{Glass, Renderer, Rim};
use crate::ui::popover::{Buttons, Placement, PopoverWindow};
use crate::ui::theme;
use crate::ui::window_cards::{CardHit, WindowCards};

/// Around all cards.
const PAD: f32 = 8.0;
/// The height of a picture where there is room for all of them.
const PICTURE: f32 = 148.0;
/// The largest share of the monitor that a row takes.
const ROW: f32 = 0.9;

/// What a click or a key asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wish {
    /// This window comes to the front.
    Open(WindowId),
    Close(WindowId),
}

pub struct SwitcherPopover {
    /// `None` while Alt+Tab is not pressed.
    state: Option<SwitcherState>,
    cards: WindowCards,
    buttons: Buttons<CardHit>,
    /// Where on the screen the pointer was seen last. One that rests while the cards appear
    /// or move below it chooses none.
    pointer: Option<(i32, i32)>,
    window: PopoverWindow,
}

impl SwitcherPopover {
    pub fn new(queue: Rc<EventQueue>) -> Result<Self> {
        Ok(Self {
            state: None,
            cards: WindowCards::default(),
            buttons: Buttons::default(),
            pointer: None,
            window: PopoverWindow::new(Surface::Switcher, queue)?.wide(),
        })
    }

    pub fn window(&self) -> &PopoverWindow {
        &self.window
    }

    /// Takes how bright the screen was where the cards are.
    pub fn set_light(&mut self, light: LightMap) {
        self.window.set_light(light);
    }

    /// Alt+Tab was pressed. Nothing can be seen before that is due.
    pub fn begin(&mut self, state: SwitcherState) {
        self.state = Some(state);
        self.buttons = Buttons::default();
    }

    /// Whether Alt is still held.
    pub fn is_on(&self) -> bool {
        self.state.is_some()
    }

    pub fn state(&mut self) -> Option<&mut SwitcherState> {
        self.state.as_mut()
    }

    /// The chosen window.
    pub fn chosen(&self) -> Option<WindowId> {
        let state = self.state.as_ref()?;
        state.chosen_window().map(|window| window.id)
    }

    /// To the row above or below.
    pub fn step_row(&mut self, key: Key) {
        if let Some(state) = &mut self.state {
            state.step_row(&self.cards.rects(), key);
        }
    }

    /// Opens the glass around the cards of all windows, or fits it to what has changed.
    /// The caller renders it next.
    pub fn show(&mut self, renderer: &Renderer, place: &Placement) -> Result<()> {
        let Some(state) = self.state.as_ref().filter(|state| state.is_due()) else {
            return Ok(());
        };
        self.cards.watch(self.window.hwnd(), state.windows().iter());
        let (width, height) = place.max_size();
        let pad = PAD * place.scale;
        let room = (width * ROW - 2.0 * pad, height - 2.0 * pad);
        let (grid, scale) = self.cards.arrange(room, PICTURE, place.scale);
        if grid.cards.len() != self.cards.len() {
            self.buttons = Buttons::default(); // Something else is below the pointer now.
        }
        self.cards.place(&grid, (pad, pad), scale);
        let rect = place.in_the_middle(grid.width + 2.0 * pad, grid.height + 2.0 * pad);
        let is_new = !self.window.is_open();
        let place = Placement { scale, ..*place };
        self.window.open(renderer, &place, &rect)?;
        if is_new {
            self.pointer = cursor_position();
        }
        Ok(())
    }

    pub fn hide(&mut self) {
        self.state = None;
        self.cards.clear();
        self.window.hide();
    }

    fn hit_test(&self, x: i32, y: i32) -> Option<CardHit> {
        let (x, y) = self.window.to_dips(x, y);
        self.cards.hit_test(x, y)
    }

    /// The pointer chooses what it is on. Returns whether something looks different.
    pub fn moved(&mut self, x: i32, y: i32) -> bool {
        // Windows also reports a pointer that rests, as soon as the cards are below it.
        let place = Some(self.window.on_screen(x, y));
        if std::mem::replace(&mut self.pointer, place) == place {
            return false;
        }
        let on = self.hit_test(x, y);
        let is_new = self.buttons.moved(on);
        if let (Some(hit), Some(state)) = (on.filter(|_| is_new), &mut self.state) {
            state.choose(hit.index());
        }
        is_new
    }

    /// Returns whether something looks different.
    pub fn left(&mut self) -> bool {
        self.pointer = None;
        self.buttons.left()
    }

    pub fn press(&mut self, x: i32, y: i32) {
        let on = self.hit_test(x, y);
        self.buttons.press(on);
    }

    pub fn cancel(&mut self) {
        self.buttons.cancel();
    }

    /// Returns what was clicked.
    pub fn release(&mut self, x: i32, y: i32) -> Option<Wish> {
        let on = self.hit_test(x, y);
        let hit = self.buttons.release(on)?;
        self.wish(hit)
    }

    /// A click with the middle button closes a window, as on a tab.
    pub fn middle_click(&self, x: i32, y: i32) -> Option<Wish> {
        let hit = self.hit_test(x, y)?;
        self.wish(CardHit::Close(hit.index()))
    }

    fn wish(&self, hit: CardHit) -> Option<Wish> {
        let id = self.state.as_ref()?.windows().get(hit.index())?.id;
        Some(match hit {
            CardHit::Card(_) => Wish::Open(id),
            CardHit::Close(_) => Wish::Close(id),
        })
    }

    pub fn tick(&mut self, dt: f32) {
        self.window.tick(dt);
    }

    /// Draws a frame. Does nothing before the cards have appeared.
    pub fn render(&mut self, renderer: &mut Renderer) -> Result<()> {
        let Some(state) = self.state.as_ref().filter(|state| state.is_due()) else {
            return Ok(());
        };
        let (s, dpi) = (self.window.scale(), self.window.dpi_scale());
        let bounds = self.window.bounds();
        let (width, height) = (bounds.width() as f32 / dpi, bounds.height() as f32 / dpi);
        let glass = Glass {
            rect: RectF::new(0.0, 0.0, width, height),
            radius: theme::PANE_RADIUS * s,
            tint: renderer.style().popover(),
            rim: Rim::Dock,
        };
        self.cards.show_pictures(self.window.picture_opacity(), dpi);
        let (cards, hover) = (&self.cards, self.buttons.hovered());
        let tones = self.window.tones(renderer);
        self.window.render(renderer, &[glass], |canvas| {
            canvas.glass(&glass);
            let (windows, chosen) = (state.windows().iter(), Some(state.chosen()));
            cards.draw(canvas, &tones, windows, chosen, hover);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::open_windows::tests::window;
    use crate::core::switcher_state::Moment;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::popover::tests::place;

    /// None of these windows exists, so each card shows the icon of its app.
    fn open(count: isize, place: &Placement, renderer: &mut Renderer) -> SwitcherPopover {
        let mut switcher = SwitcherPopover::new(Rc::default()).unwrap();
        let windows = (1..=count).map(|id| window(-id, "App", "Window"));
        let state = SwitcherState::new(windows.collect(), Some(-1), false).unwrap();
        switcher.begin(state);
        assert!(switcher.is_on());
        switcher.show(renderer, place).unwrap();
        switcher.render(renderer).unwrap();
        assert!(!switcher.window().is_open(), "Alt was not held for long");
        assert_eq!(switcher.state().unwrap().look(true), Moment::Appear);
        switcher.show(renderer, place).unwrap();
        switcher.render(renderer).unwrap();
        switcher
    }

    #[test]
    fn it_is_in_the_middle_and_never_in_nusas_zone() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        for (dpi, height, scale) in [(96, 1200, 1.0), (144, 1200, 1.4), (96, 768, 1.0)] {
            let place = place(dpi, height, scale);
            for count in [1, 5, 30] {
                let mut switcher = open(count, &place, &mut renderer);
                let bounds = switcher.window().bounds();
                let top = (240.0 * place.monitor.dpi_scale()) as i32;
                assert!(switcher.window().is_open());
                assert!(bounds.top >= top, "{count} at {dpi}: {bounds:?}");
                let bottom = (place.bottom * place.monitor.dpi_scale()) as i32 + 1;
                assert!(bounds.bottom <= bottom, "{count} at {dpi}: {bounds:?}");
                assert!((bounds.left + bounds.right - 1920).abs() <= 2);
                // On a large screen, also between its upper and its lower edge.
                if count <= 5 && height == 1200 && dpi == 96 {
                    assert!((bounds.top + bounds.bottom - height).abs() <= 2);
                }
                assert_eq!(switcher.cards.len() as isize, count);
                switcher.hide();
                assert!(!switcher.is_on() && !switcher.window().has_gpu_resources());
                assert!(switcher.cards.is_empty());
            }
        }
    }

    #[test]
    fn a_pointer_that_rests_chooses_nothing_when_a_window_is_closed() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let place = place(96, 1200, 1.0);
        let mut switcher = open(5, &place, &mut renderer);
        let rect = switcher.cards.rects()[2];
        let (x, y) = (rect.center_x() as i32, rect.center_y() as i32);
        assert!(switcher.moved(x, y));
        let on_screen = switcher.window.on_screen(x, y);
        // The hovered window is closed, and the pane gets smaller around its middle.
        let left = [1, 2, 4, 5].map(|id| window(-id, "App", "Window"));
        assert!(switcher.state().unwrap().refresh(left.to_vec()));
        switcher.show(&renderer, &place).unwrap();
        assert_eq!(switcher.chosen(), Some(-4), "it took the place");
        assert_eq!(switcher.buttons.hovered(), None);
        let (left, top) = switcher.window.on_screen(0, 0);
        assert!(!switcher.moved(on_screen.0 - left, on_screen.1 - top));
        assert_eq!(switcher.chosen(), Some(-4));
        switcher.hide();
    }

    #[test]
    fn the_pointer_chooses_a_card_and_a_click_opens_it() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut switcher = open(4, &place(96, 1200, 1.0), &mut renderer);
        assert_eq!(switcher.chosen(), Some(-2));
        let rect = switcher.cards.rects()[3];
        let (x, y) = (rect.center_x() as i32, rect.bottom() as i32 - 20);
        // It rests there while the cards appear.
        switcher.pointer = Some(switcher.window.on_screen(x, y));
        assert!(!switcher.moved(x, y));
        assert_eq!(switcher.chosen(), Some(-2));
        assert!(switcher.moved(x + 1, y));
        assert_eq!(switcher.chosen(), Some(-4));
        switcher.press(x, y);
        assert_eq!(switcher.release(x, y), Some(Wish::Open(-4)));
        switcher.press(x, y);
        assert_eq!(switcher.release(2, 2), None, "it went elsewhere");
        assert_eq!(switcher.middle_click(x, y), Some(Wish::Close(-4)));
        let (x, y) = (rect.right() as i32 - 14, rect.y as i32 + 17);
        switcher.press(x, y);
        assert_eq!(switcher.release(x, y), Some(Wish::Close(-4)));
        assert!(switcher.left());
        switcher.state().unwrap().step(true, false);
        assert_eq!(switcher.chosen(), Some(-1));
        switcher.hide();
        assert_eq!(switcher.chosen(), None);
    }
}
