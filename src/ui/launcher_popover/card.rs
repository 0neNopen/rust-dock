//! The card beside the results: what is selected, and everything that can be done with it.

use std::borrow::Cow;

use super::symbol_of;
use crate::core::app_actions::AppAction;
use crate::core::geometry::RectF;
use crate::core::launcher_state::Item;
use crate::dock_store::PinnedApp;
use crate::ui::compositor::{Rim, TextAlign, TextStyle};
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::{faded, Painter};
use crate::ui::theme;

/// Side of the picture.
pub const PICTURE: f32 = 52.0;
/// A lower card would have no room for a button.
pub const LEAST_HEIGHT: f32 = 130.0;
const RADIUS: f32 = 14.0;
const PAD: f32 = 12.0;
/// The picture with the texts below it.
const HEAD: f32 = 168.0;
/// The same with the texts beside it, for a low monitor.
const LOW_HEAD: f32 = 76.0;
const LOW_PICTURE: f32 = 40.0;
const MAIN_HEIGHT: f32 = 34.0;
const ROW_HEIGHT: f32 = 32.0;
const ROW_GAP: f32 = 6.0;
/// More of them than anything has, besides the main one.
const MOST_ROWS: f32 = 3.0;

/// The large picture of an app has a key of its own, so that the small one of the list
/// stays as it is.
pub fn picture_key(app: &PinnedApp) -> String {
    format!("{}\u{0}large", app.id)
}

/// What the main button asks, after the first press on something that costs unsaved work.
pub fn question(name: &str) -> String {
    format!("Press again to {}", name.to_lowercase())
}

pub struct Card {
    area: RectF,
    is_low: bool,
    /// The main thing comes first.
    buttons: Vec<(AppAction, RectF)>,
}

impl Card {
    pub fn new(area: RectF, s: f32, actions: &[AppAction]) -> Self {
        let whole = HEAD + MAIN_HEIGHT + ROW_GAP + MOST_ROWS * ROW_HEIGHT + PAD;
        // The buttons are in the same place for every result.
        let is_low = area.h < whole * s;
        let head = if is_low { LOW_HEAD } else { HEAD };
        let (x, width) = (area.x + PAD * s, area.w - 2.0 * PAD * s);
        let main = RectF::new(x, area.y + head * s, width, MAIN_HEIGHT * s);
        let row = |index: usize| {
            let y = main.bottom() + (ROW_GAP + index as f32 * ROW_HEIGHT) * s;
            RectF::new(x, y, width, ROW_HEIGHT * s)
        };
        let places = std::iter::once(main).chain((0..).map(row));
        // What has no room is still in the menu.
        let fits = |(_, place): &(AppAction, RectF)| place.bottom() <= area.bottom();
        let buttons = actions.iter().copied().zip(places).take_while(fits);
        Self {
            area,
            is_low,
            buttons: buttons.collect(),
        }
    }

    /// How many buttons it has.
    pub fn len(&self) -> usize {
        self.buttons.len()
    }

    /// The button in this place.
    pub fn hit_test(&self, x: f32, y: f32) -> Option<usize> {
        let mut buttons = self.buttons.iter();
        buttons.position(|(_, place)| place.contains(x, y))
    }

    /// `active` is the button that is marked, and whether it is held down. If the item is
    /// waiting for its second press, the main button says so.
    pub fn draw(
        &self,
        painter: &mut Painter,
        item: &Item,
        query: &str,
        active: Option<(usize, bool)>,
        is_armed: bool,
    ) {
        let ink = painter.ink;
        let (area, radius) = (painter.canvas.on_pixels(&self.area), RADIUS * painter.s);
        painter.canvas.fill(&area, radius, faded(ink.film, 0.5));
        painter.canvas.rim(&area, radius, Rim::Dock);
        self.draw_head(painter, item, query);
        for (index, (action, place)) in self.buttons.iter().enumerate() {
            let pointer = active.filter(|(on, _)| *on == index);
            let pointer = pointer.map(|(_, is_pressed)| is_pressed);
            if index == 0 {
                draw_main(painter, *action, place, pointer, is_armed);
            } else {
                draw_other(painter, *action, place, pointer);
            }
        }
    }

    fn draw_head(&self, painter: &mut Painter, item: &Item, query: &str) {
        let (s, area) = (painter.s, &self.area);
        let texts = Texts::of(item, query);
        if self.is_low {
            let x = area.x + (PAD + LOW_PICTURE / 2.0) * s;
            let picture = painter.square(x, area.y + LOW_HEAD / 2.0 * s, LOW_PICTURE);
            draw_picture(painter, item, &picture);
            let left = picture.right() + 10.0 * s;
            let room = RectF::new(left, area.y, area.right() - PAD * s - left, LOW_HEAD * s);
            let height = texts.height(painter, room.w);
            return texts.draw(painter, &room, (room.h - height) / 2.0, TextAlign::Leading);
        }
        const TOP: f32 = 20.0;
        let y = area.y + (TOP + PICTURE / 2.0) * s;
        let picture = painter.square(area.center_x(), y, PICTURE);
        draw_picture(painter, item, &picture);
        let top = picture.bottom() + 12.0 * s;
        let bottom = area.y + HEAD * s;
        let room = RectF::new(area.x + PAD * s, top, area.w - 2.0 * PAD * s, bottom - top);
        texts.draw(painter, &room, 0.0, TextAlign::Center);
    }
}

/// What the card says about something.
struct Texts<'a> {
    name: Cow<'a, str>,
    /// What it is, and where. Nothing if that is not known.
    details: [Cow<'a, str>; 2],
    is_result: bool,
}

const LINE: f32 = theme::LINE_HEIGHT_FULL_NAME;
const DETAIL: f32 = 17.0;

impl<'a> Texts<'a> {
    fn of(item: &'a Item, query: &'a str) -> Self {
        let (name, details) = match item {
            // The result says enough about itself, together with what was typed.
            Item::Sum(result) => (Cow::from(*result), [query.into(), "".into()]),
            Item::Web(query) => (format!("“{query}”").into(), [item.kind().into(), "".into()]),
            _ => (item.name().into(), [item.kind().into(), item.summary()]),
        };
        Self {
            name,
            details,
            is_result: matches!(item, Item::Sum(_)),
        }
    }

    /// The style of the name, and how high it is.
    fn name_style(&self, painter: &mut Painter, width: f32) -> (TextStyle, f32) {
        let s = painter.s;
        let mut fits = |style| painter.canvas.text_width(&self.name, style) <= width;
        if self.is_result {
            // A number is read as a whole, so a long one is written smaller.
            let styles = [
                (TextStyle::Headline, 38.0),
                (TextStyle::Title, 26.0),
                (TextStyle::Label, 22.0),
            ];
            let style = styles.into_iter().find(|(style, _)| fits(*style));
            let (style, height) = style.unwrap_or(styles[2]);
            return (style, height * s);
        }
        let lines = if fits(TextStyle::FullName) { 1.0 } else { 2.0 };
        (TextStyle::FullName, lines * LINE * s)
    }

    fn details(&self) -> impl Iterator<Item = &str> {
        let details = self.details.iter().map(|detail| &**detail);
        details.filter(|detail| !detail.is_empty())
    }

    fn height(&self, painter: &mut Painter, width: f32) -> f32 {
        let (_, name) = self.name_style(painter, width);
        name + self.details().count() as f32 * DETAIL * painter.s
    }

    fn draw(&self, painter: &mut Painter, room: &RectF, top: f32, align: TextAlign) {
        let (s, color) = (painter.s, painter.ink.primary);
        let (style, height) = self.name_style(painter, room.w);
        let mut y = room.y + top;
        // A bit more than its lines need, which rounding must not take away.
        let line = RectF::new(room.x, y, room.w, height + 0.5 * s);
        painter.canvas.text(&self.name, &line, style, align, color);
        y += height + 1.0 * s;
        for detail in self.details() {
            let line = RectF::new(room.x, y, room.w, DETAIL * s);
            painter.caption(detail, &line, align);
            y += line.h;
        }
    }
}

fn draw_picture(painter: &mut Painter, item: &Item, square: &RectF) {
    let color = painter.ink.primary;
    match (item, symbol_of(item)) {
        (Item::App(app), _) => {
            // The small one is there first, for the list.
            let large = picture_key(app);
            let is_there = painter.canvas.has_icon(&large);
            let key = if is_there { &large } else { &app.id };
            painter.canvas.icon(key, &app.display_name, square, 1.0);
        }
        (_, Some(symbol)) => {
            painter.canvas.recess(square, square.w / 2.0);
            let side = square.w / painter.s * 0.52;
            let place = painter.square(square.center_x(), square.center_y(), side);
            painter.canvas.symbol(symbol, &place, color);
        }
        _ => {}
    }
}

/// A pill of glass like the field, or a red one with a question.
fn draw_main(
    painter: &mut Painter,
    action: AppAction,
    place: &RectF,
    pointer: Option<bool>,
    is_armed: bool,
) {
    let ink = painter.ink;
    let area = painter.canvas.on_pixels(place);
    let radius = area.h / 2.0;
    let label = action.label();
    if is_armed {
        painter.canvas.fill(&area, radius, theme::ACCENT_RED);
        return painter.label_on_accent(&question(&label), &area);
    }
    painter.canvas.fill(&area, radius, ink.film);
    painter.canvas.rim(&area, radius, Rim::Control);
    if let Some(is_pressed) = pointer {
        painter.highlight(&area, radius, is_pressed);
    }
    painter.label(&label, &area, TextAlign::Center, ink.primary);
}

fn draw_other(painter: &mut Painter, action: AppAction, place: &RectF, pointer: Option<bool>) {
    let (ink, s) = (painter.ink, painter.s);
    if let Some(is_pressed) = pointer {
        let area = painter.canvas.on_pixels(place);
        painter.highlight(&area, 10.0 * s, is_pressed);
    }
    let symbol = match action {
        AppAction::Pin => Symbol::Pushpin(false),
        AppAction::Unpin => Symbol::Pushpin(true),
        AppAction::RunAsAdmin => Symbol::Shield,
        AppAction::ShowInFolder => Symbol::Folder,
        AppAction::AppSettings => Symbol::Settings,
        AppAction::CopyPath | AppAction::CopyResult => Symbol::Copy,
        _ => Symbol::ArrowOut,
    };
    let square = painter.square(place.x + 20.0 * s, place.center_y(), 17.0);
    painter.canvas.symbol(symbol, &square, ink.primary);
    let left = square.right() + 11.0 * s;
    let text = RectF::new(left, place.y, place.right() - 8.0 * s - left, place.h);
    painter.label(&action.label(), &text, TextAlign::Leading, ink.primary);
}

#[cfg(test)]
mod tests {
    use super::*;

    const THREE: [AppAction; 4] = [
        AppAction::Open,
        AppAction::Pin,
        AppAction::RunAsAdmin,
        AppAction::ShowInFolder,
    ];

    #[test]
    fn the_buttons_stay_where_they_are_for_every_result() {
        let area = RectF::new(370.0, 60.0, 268.0, 368.0);
        let card = Card::new(area, 1.0, &THREE);
        assert_eq!(card.len(), 4);
        let one = Card::new(area, 1.0, &THREE[..1]);
        assert_eq!(one.buttons[0].1, card.buttons[0].1);
        for (index, (_, place)) in card.buttons.iter().enumerate() {
            assert!(place.x > area.x && place.right() < area.right());
            assert!(place.bottom() < area.bottom());
            let middle = (place.center_x(), place.center_y());
            assert_eq!(card.hit_test(middle.0, middle.1), Some(index));
        }
        for pair in card.buttons.windows(2) {
            assert!(pair[0].1.bottom() <= pair[1].1.y);
        }
        assert_eq!(card.hit_test(area.center_x(), area.y + 40.0), None);
        assert_eq!(Card::new(area, 1.0, &[]).len(), 0);
    }

    #[test]
    fn a_low_card_keeps_the_main_button_and_what_fits() {
        for height in [LEAST_HEIGHT, 160.0, 220.0, 280.0, 320.0] {
            for s in [0.8, 1.0, 1.4] {
                let area = RectF::new(100.0, 60.0, 268.0 * s, height * s);
                let card = Card::new(area, s, &THREE);
                assert!(card.len() >= 1, "{height}");
                let last = card.buttons.last().unwrap().1;
                assert!(last.bottom() <= area.bottom() + 0.01);
            }
        }
        let low = Card::new(RectF::new(0.0, 0.0, 268.0, 280.0), 1.0, &THREE);
        assert!(low.is_low && low.len() == 4);
    }
}
