//! All open windows at once on one pane of glass, with a field that finds one of them.

use std::rc::Rc;

use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_BACK, VK_DOWN, VK_ESCAPE, VK_F4, VK_LEFT, VK_RETURN, VK_RIGHT, VK_TAB, VK_UP,
};

use crate::core::contrast::LightMap;
use crate::core::events::{Key, KeyPress, Surface, WindowId};
use crate::core::geometry::RectF;
use crate::core::overview_state::OverviewState;
use crate::platform::clipboard;
use crate::platform::window::{cursor_position, EventQueue};
use crate::ui::compositor::{Glass, Renderer, Rim, TextAlign, TextStyle};
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::Painter;
use crate::ui::popover::{Buttons, Placement, PopoverWindow};
use crate::ui::theme;
use crate::ui::window_cards::{CardHit, WindowCards};

const PAD: f32 = 14.0;
const FIELD: (f32, f32) = (400.0, 38.0);
const HINT: &str = "Filter open windows…";
/// The button that leads to the desktops of Windows.
const DESKTOPS: &str = "Desktops";
const DESKTOPS_SIZE: (f32, f32) = (112.0, 32.0);
/// Between the field and the cards.
const HEADER_GAP: f32 = 12.0;
/// The height of a picture where there is room for all of them.
const PICTURE: f32 = 280.0;
/// The largest share of the monitor that the pane takes.
const SHARE: f32 = 0.97;
/// Room for the field with the button beside it, and for a line below them.
const NARROWEST: f32 = 700.0;
const LOWEST: f32 = 220.0;

/// What a click or a key asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reaction {
    Nothing,
    /// Something looks different.
    Changed,
    /// This window comes to the front.
    Open(WindowId),
    Close(WindowId),
    /// Windows shows its desktops.
    Desktops,
    /// The overview closes.
    Leave,
}

impl Reaction {
    fn of(is_new: bool) -> Self {
        if is_new {
            Self::Changed
        } else {
            Self::Nothing
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Card(CardHit),
    Desktops,
}

/// Where everything is, in window DIPs.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Layout {
    pane: RectF,
    field: RectF,
    desktops: RectF,
    /// The room for the cards.
    view: RectF,
}

impl Layout {
    /// Around an area of this size for the cards.
    fn around(cards: (f32, f32), s: f32) -> Self {
        let pad = PAD * s;
        let width = cards.0.max(NARROWEST * s) + 2.0 * pad;
        let top = pad + (FIELD.1 + HEADER_GAP) * s;
        let height = top + cards.1.max(LOWEST * s) + pad;
        let field = RectF::new((width - FIELD.0 * s) / 2.0, pad, FIELD.0 * s, FIELD.1 * s);
        let button = (DESKTOPS_SIZE.0 * s, DESKTOPS_SIZE.1 * s);
        Self {
            pane: RectF::new(0.0, 0.0, width, height),
            field,
            desktops: RectF::new(
                width - pad - button.0,
                field.center_y() - button.1 / 2.0,
                button.0,
                button.1,
            ),
            view: RectF::new(pad, top, width - 2.0 * pad, height - top - pad),
        }
    }

    /// The largest area for the cards at this place.
    fn room(place: &Placement) -> (f32, f32) {
        let s = place.scale;
        let (width, height) = place.max_size();
        let header = (FIELD.1 + HEADER_GAP) * s;
        let pads = 2.0 * PAD * s;
        (width * SHARE - pads, height - header - pads)
    }
}

pub struct OverviewWindow {
    /// `None` while it is closed.
    state: Option<OverviewState>,
    layout: Layout,
    cards: WindowCards,
    buttons: Buttons<Target>,
    /// Where on the screen the pointer was seen last. One that rests while the cards appear
    /// or move below it chooses none.
    pointer: Option<(i32, i32)>,
    window: PopoverWindow,
}

impl OverviewWindow {
    pub fn new(queue: Rc<EventQueue>) -> Result<Self> {
        Ok(Self {
            state: None,
            layout: Layout::default(),
            cards: WindowCards::default(),
            buttons: Buttons::default(),
            pointer: None,
            window: PopoverWindow::with_focus(Surface::Overview, queue)?.wide(),
        })
    }

    pub fn window(&self) -> &PopoverWindow {
        &self.window
    }

    /// Takes how bright the screen was where the pane is.
    pub fn set_light(&mut self, light: LightMap) {
        self.window.set_light(light);
    }

    /// Opens with these windows and nothing typed. The caller shows it next.
    pub fn begin(&mut self, state: OverviewState) {
        self.state = Some(state);
        self.buttons = Buttons::default();
    }

    pub fn state(&mut self) -> Option<&mut OverviewState> {
        self.state.as_mut()
    }

    /// Opens the pane, as large as all windows need it. Once it is open, it keeps its size,
    /// and only the cards on it change. The caller renders it next.
    pub fn show(&mut self, renderer: &Renderer, place: &Placement) -> Result<()> {
        let Some(state) = &self.state else {
            return Ok(());
        };
        let is_new = !self.window.has_gpu_resources();
        if is_new {
            self.cards.watch(self.window.hwnd(), state.shown().iter());
            let room = Layout::room(place);
            let (grid, _) = self.cards.arrange(room, PICTURE, place.scale);
            self.layout = Layout::around((grid.width, grid.height), place.scale);
            let pane = self.layout.pane;
            let rect = place.in_the_middle(pane.w, pane.h);
            self.window.open(renderer, place, &rect)?;
            self.pointer = cursor_position();
        }
        self.arrange();
        Ok(())
    }

    /// Puts a card on the pane for every window that the filter leaves.
    fn arrange(&mut self) {
        let Some(state) = &self.state else {
            return;
        };
        self.cards.watch(self.window.hwnd(), state.shown().iter());
        let view = self.layout.view;
        let scale = self.window.scale();
        let (grid, scale) = self.cards.arrange((view.w, view.h), PICTURE, scale);
        let x = view.x + (view.w - grid.width) / 2.0;
        // A few cards that are left stay close to the field.
        let y = view.y + ((view.h - grid.height) / 2.0).min(view.h * 0.12);
        self.cards.place(&grid, (x, y), scale);
        self.buttons = Buttons::default();
    }

    /// Lets the user type.
    pub fn take_focus(&mut self) {
        self.window.take_focus();
    }

    pub fn hide(&mut self) {
        self.state = None;
        self.cards.clear();
        self.window.hide();
    }

    fn hit_test(&self, x: i32, y: i32) -> Option<Target> {
        let (x, y) = self.window.to_dips(x, y);
        if self.layout.desktops.contains(x, y) {
            return Some(Target::Desktops);
        }
        self.cards.hit_test(x, y).map(Target::Card)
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
        if let (true, Some(Target::Card(hit)), Some(state)) = (is_new, on, &mut self.state) {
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

    pub fn release(&mut self, x: i32, y: i32) -> Reaction {
        let on = self.hit_test(x, y);
        match self.buttons.release(on) {
            Some(Target::Desktops) => Reaction::Desktops,
            Some(Target::Card(hit)) => self.wish(hit),
            None => Reaction::Changed,
        }
    }

    /// A click with the middle button closes a window, as on a tab.
    pub fn middle_click(&self, x: i32, y: i32) -> Reaction {
        match self.hit_test(x, y) {
            Some(Target::Card(hit)) => self.wish(CardHit::Close(hit.index())),
            _ => Reaction::Nothing,
        }
    }

    fn wish(&self, hit: CardHit) -> Reaction {
        let shown = self.state.as_ref().map(OverviewState::shown);
        let Some(window) = shown.and_then(|shown| shown.get(hit.index())) else {
            return Reaction::Nothing;
        };
        match hit {
            CardHit::Card(_) => Reaction::Open(window.id),
            CardHit::Close(_) => Reaction::Close(window.id),
        }
    }

    pub fn typed(&mut self, c: char) -> Reaction {
        self.edit(|state| state.insert(c.encode_utf8(&mut [0; 4])))
    }

    fn edit(&mut self, change: impl FnOnce(&mut OverviewState) -> bool) -> Reaction {
        let is_new = self.state.as_mut().is_some_and(change);
        if is_new {
            self.arrange();
        }
        Reaction::of(is_new)
    }

    pub fn key(&mut self, press: KeyPress) -> Reaction {
        if clipboard::is_paste(press) {
            let text = clipboard::text(self.window.hwnd()).unwrap_or_default();
            return self.edit(|state| state.insert(&text));
        }
        let key = match VIRTUAL_KEY(press.code) {
            VK_ESCAPE => return Reaction::Leave,
            VK_F4 if press.alt => return Reaction::Leave,
            VK_BACK => return self.edit(|state| state.delete(press.ctrl)),
            VK_RETURN => {
                let state = self.state.as_ref();
                let chosen = state.and_then(OverviewState::chosen_window);
                return chosen.map_or(Reaction::Nothing, |window| Reaction::Open(window.id));
            }
            VK_TAB if press.shift => Key::BackTab,
            VK_TAB => Key::Tab,
            VK_LEFT => Key::Left,
            VK_RIGHT => Key::Right,
            VK_UP => Key::Up,
            VK_DOWN => Key::Down,
            _ => return Reaction::Nothing,
        };
        let cards = self.cards.rects();
        let state = self.state.as_mut();
        Reaction::of(state.is_some_and(|state| state.step(&cards, key)))
    }

    pub fn tick(&mut self, dt: f32) {
        self.window.tick(dt);
    }

    /// Draws a frame. Does nothing while the overview is closed.
    pub fn render(&mut self, renderer: &mut Renderer) -> Result<()> {
        let Some(state) = &self.state else {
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
        let (layout, cards, buttons) = (&self.layout, &self.cards, &self.buttons);
        let tones = self.window.tones(renderer);
        self.window.render(renderer, &[glass], |canvas| {
            canvas.glass(&glass);
            let room = room_for_text(&layout.field, s);
            let hint = Some(state.query()).filter(|query| !query.is_empty());
            let width = canvas.text_width(hint.unwrap_or(HINT), TextStyle::Input);
            // From the symbol to the last letter.
            let text = RectF {
                x: layout.field.x,
                w: room.x - layout.field.x + width.min(room.w),
                ..layout.field
            };
            tones.draw(canvas, &text, |painter| {
                draw_field(painter, &layout.field, state.query());
            });
            let pressed = match buttons.active() {
                Some((Target::Desktops, is_pressed)) => Some(is_pressed),
                _ => None,
            };
            tones.draw(canvas, &layout.desktops, |painter| {
                draw_desktops(painter, &layout.desktops, pressed);
            });
            let hover = match buttons.hovered() {
                Some(Target::Card(hit)) => Some(hit),
                _ => None,
            };
            let shown = state.shown().iter();
            cards.draw(canvas, &tones, shown, state.chosen(), hover);
            if cards.is_empty() {
                let note = if state.has_windows() {
                    "No windows found"
                } else {
                    "No open windows"
                };
                let line = RectF {
                    y: layout.view.center_y() - 12.0 * s,
                    h: 24.0 * s,
                    ..layout.view
                };
                tones.draw(canvas, &line, |painter| {
                    painter.caption(note, &line, TextAlign::Center);
                });
            }
        })
    }
}

/// Between the symbol and the end of the field.
fn room_for_text(field: &RectF, s: f32) -> RectF {
    let (left, right) = (field.x + 38.0 * s, field.right() - 16.0 * s);
    RectF::new(left, field.y, right - left, field.h)
}

/// The field looks like that of the launcher, and always has the focus.
fn draw_field(painter: &mut Painter, field: &RectF, query: &str) {
    let (ink, s) = (painter.ink, painter.s);
    let area = painter.canvas.on_pixels(field);
    let radius = area.h / 2.0;
    painter.canvas.fill(&area, radius, ink.film);
    painter.canvas.rim(&area, radius, Rim::Control);
    let symbol = painter.square(area.x + 20.0 * s, area.center_y(), 17.0);
    painter.canvas.symbol(Symbol::Search, &symbol, ink.primary);
    let room = room_for_text(&area, s);
    painter.input(query, HINT, &room, TextStyle::Input, Some(17.0));
}

/// `pressed` is `None` while the pointer is elsewhere.
fn draw_desktops(painter: &mut Painter, button: &RectF, pressed: Option<bool>) {
    let (ink, s) = (painter.ink, painter.s);
    let area = painter.canvas.on_pixels(button);
    let radius = area.h / 2.0;
    painter.canvas.recess(&area, radius);
    if let Some(is_pressed) = pressed {
        painter.highlight(&area, radius, is_pressed);
    }
    let color = if pressed.is_some() {
        ink.primary
    } else {
        ink.quiet
    };
    const ARROW: f32 = 14.0;
    const GAP: f32 = 5.0;
    let width = painter.canvas.label_width(DESKTOPS);
    let left = area.center_x() - (width + (GAP + ARROW) * s) / 2.0;
    let text = RectF::new(left, area.y, width + 1.0, area.h);
    painter.label(DESKTOPS, &text, TextAlign::Leading, color);
    let x = left + width + (GAP + ARROW / 2.0) * s;
    let arrow = painter.square(x, area.center_y(), ARROW);
    painter.canvas.symbol(Symbol::ArrowOut, &arrow, color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::open_windows::tests::window;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::popover::tests::place;

    fn contains(outer: &RectF, inner: &RectF) -> bool {
        inner.x >= outer.x - 0.01
            && inner.y >= outer.y - 0.01
            && inner.right() <= outer.right() + 0.01
            && inner.bottom() <= outer.bottom() + 0.01
    }

    #[test]
    fn the_field_and_the_button_are_above_the_cards() {
        for s in [1.0, 1.4] {
            for cards in [(100.0, 80.0), (900.0, 600.0), (1800.0, 700.0)] {
                let layout = Layout::around(cards, s);
                let Layout {
                    pane,
                    field,
                    desktops,
                    view,
                } = layout;
                for part in [&field, &desktops, &view] {
                    assert!(contains(&pane, part), "{part:?} in {pane:?}");
                }
                assert!((field.center_x() - pane.center_x()).abs() < 0.01);
                assert!(field.right() < desktops.x);
                assert!(field.bottom().max(desktops.bottom()) < view.y);
                assert!(view.w + 0.01 >= cards.0 && view.h + 0.01 >= cards.1);
            }
        }
        // Whatever fits into the room fits onto the screen.
        for (dpi, height) in [(96, 1200), (144, 1200), (96, 768)] {
            let place = place(dpi, height, 1.0);
            let layout = Layout::around(Layout::room(&place), 1.0);
            let (width, height) = place.max_size();
            assert!(layout.pane.w <= width && layout.pane.h <= height + 0.01);
        }
    }

    /// None of these windows exists, so each card shows the icon of its app.
    fn open(count: isize, renderer: &mut Renderer) -> OverviewWindow {
        let mut overview = OverviewWindow::new(Rc::default()).unwrap();
        let windows = (1..=count).map(|id| window(-id, "App", &format!("Window {id}")));
        overview.begin(OverviewState::new(windows.collect(), Some(-1)));
        overview.show(renderer, &place(96, 1200, 1.0)).unwrap();
        overview.render(renderer).unwrap();
        overview
    }

    fn press(code: VIRTUAL_KEY) -> KeyPress {
        KeyPress {
            code: code.0,
            ..KeyPress::default()
        }
    }

    #[test]
    fn typing_filters_and_the_pane_stays_where_it_is() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut overview = open(12, &mut renderer);
        let bounds = overview.window().bounds();
        assert!(overview.window().is_open() && bounds.top >= 240);
        assert_eq!(overview.cards.len(), 12);
        let small = overview.cards.rects()[0];
        assert_eq!(overview.typed('1'), Reaction::Changed);
        assert_eq!(overview.cards.len(), 4, "1, 10, 11 and 12");
        assert!(overview.cards.rects()[0].h > small.h, "there is more room");
        assert_eq!(overview.typed('x'), Reaction::Changed);
        assert!(overview.cards.is_empty());
        assert_eq!(overview.key(press(VK_RETURN)), Reaction::Nothing);
        overview.render(&mut renderer).unwrap();
        assert_eq!(overview.key(press(VK_BACK)), Reaction::Changed);
        assert_eq!(overview.key(press(VK_BACK)), Reaction::Changed);
        assert_eq!(overview.key(press(VK_BACK)), Reaction::Nothing);
        assert_eq!(overview.cards.rects()[0], small);
        assert_eq!(overview.window().bounds(), bounds);
        // A window was closed.
        let left = (2..=12).map(|id| window(-id, "App", ""));
        overview.state().unwrap().refresh(left.collect());
        let place = place(96, 1200, 1.0);
        overview.show(&renderer, &place).unwrap();
        assert_eq!(overview.cards.len(), 11);
        assert_eq!(overview.window().bounds(), bounds);
        overview.hide();
        assert!(!overview.window().has_gpu_resources() && overview.cards.is_empty());
    }

    #[test]
    fn keys_and_clicks_say_what_they_want() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut overview = open(6, &mut renderer);
        assert_eq!(overview.key(press(VK_RETURN)), Reaction::Open(-2));
        assert_eq!(overview.key(press(VK_RIGHT)), Reaction::Changed);
        assert_eq!(overview.key(press(VK_DOWN)), Reaction::Changed);
        assert_eq!(overview.key(press(VK_RETURN)), Reaction::Open(-6));
        assert_eq!(overview.key(press(VK_DOWN)), Reaction::Nothing);
        assert_eq!(overview.key(press(VK_ESCAPE)), Reaction::Leave);
        let alt_f4 = KeyPress {
            alt: true,
            ..press(VK_F4)
        };
        assert_eq!(overview.key(alt_f4), Reaction::Leave);
        assert_eq!(overview.key(press(VK_F4)), Reaction::Nothing);

        let click = |overview: &mut OverviewWindow, x: f32, y: f32| {
            overview.press(x as i32, y as i32);
            overview.release(x as i32, y as i32)
        };
        let card = overview.cards.rects()[1];
        let (x, y) = (card.center_x(), card.center_y());
        assert_eq!(click(&mut overview, x, y), Reaction::Open(-2));
        let middle = overview.middle_click(x as i32, y as i32);
        assert_eq!(middle, Reaction::Close(-2));
        let (x, y) = (card.right() - 14.0, card.y + 17.0);
        assert_eq!(click(&mut overview, x, y), Reaction::Close(-2));
        let button = overview.layout.desktops;
        let (x, y) = (button.center_x(), button.center_y());
        assert_eq!(click(&mut overview, x, y), Reaction::Desktops);
        assert_eq!(overview.middle_click(x as i32, y as i32), Reaction::Nothing);
        assert_eq!(click(&mut overview, 3.0, 3.0), Reaction::Changed);
        // The pointer chooses, but not where it rests while the cards appear.
        overview.pointer = Some(overview.window.on_screen(x as i32, y as i32));
        assert!(!overview.moved(x as i32, y as i32));
        let card = overview.cards.rects()[4];
        assert!(overview.moved(card.center_x() as i32, card.center_y() as i32));
        assert_eq!(overview.key(press(VK_RETURN)), Reaction::Open(-5));
        overview.hide();
    }
}
