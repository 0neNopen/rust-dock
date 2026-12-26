//! All open windows: which one was used last, and how their pictures share the screen.

use crate::core::dock_state::{DockItem, RunningWindow};
use crate::core::events::{Key, WindowId};
use crate::core::geometry::RectF;

/// One of the open windows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenWindow {
    pub id: WindowId,
    /// The key of its app on the dock, which is also that of the icon.
    pub app_key: String,
    pub app_name: String,
    pub title: String,
    pub minimized: bool,
}

impl OpenWindow {
    /// What it is called. A window without a title has the name of its app.
    pub fn name(&self) -> &str {
        match self.title.trim() {
            "" => &self.app_name,
            title => title,
        }
    }

    /// Whether every word is somewhere in its title or in the name of its app. The words
    /// are in lower case.
    pub fn has_all(&self, words: &[String]) -> bool {
        let text = format!("{} {}", self.app_name, self.title).to_lowercase();
        words.iter().all(|word| text.contains(word.as_str()))
    }
}

/// Every window with the app that it has on the dock.
pub fn collect(running: &[RunningWindow], items: &[DockItem]) -> Vec<OpenWindow> {
    let owner = |id: WindowId| {
        let mut items = items.iter();
        items.find(|item| item.windows.iter().any(|window| window.id == id))
    };
    let describe = |window: &RunningWindow| {
        let app = owner(window.id).map_or(&window.app, |item| &item.app);
        OpenWindow {
            id: window.id,
            app_key: app.id.clone(),
            app_name: app.display_name.clone(),
            title: window.title.clone(),
            minimized: window.minimized,
        }
    };
    running.iter().map(describe).collect()
}

/// In which order the windows had the focus, the last one first.
#[derive(Debug, Default)]
pub struct Recent(Vec<WindowId>);

impl Recent {
    /// More than anybody goes back.
    const MOST: usize = 64;

    /// A window got the focus.
    pub fn used(&mut self, id: WindowId) {
        self.0.retain(|known| *known != id);
        self.0.insert(0, id);
        self.0.truncate(Self::MOST);
    }

    /// Puts the window that was used last first. Those that were never seen with the focus
    /// follow in the order that they have, and what is minimized comes last, as in Windows.
    pub fn sort(&self, windows: &mut [OpenWindow]) {
        let place = |id| self.0.iter().position(|known| *known == id);
        windows.sort_by_key(|w| (w.minimized, place(w.id).unwrap_or(usize::MAX)));
    }
}

/// Which window to go to first: the one before that with the focus.
pub fn first_choice(windows: &[OpenWindow], front: Option<WindowId>) -> usize {
    let is_front = |window: &OpenWindow| front == Some(window.id);
    usize::from(windows.len() > 1 && is_front(&windows[0]))
}

/// The windows as they are now, in an order that people have seen already: whatever is
/// known keeps its place, and what is new comes last.
pub fn keep_places(known: &[OpenWindow], mut now: Vec<OpenWindow>) -> Vec<OpenWindow> {
    let place = |id| known.iter().position(|window| window.id == id);
    now.sort_by_key(|window| place(window.id).unwrap_or(usize::MAX));
    now
}

/// Width divided by height, for a card. Nothing is so narrow or so wide that its picture
/// would be only a line.
pub fn shape_of(width: f32, height: f32) -> f32 {
    /// Of a screen, for a window that has no size.
    const USUAL: f32 = 1.6;
    if width <= 0.0 || height <= 0.0 {
        return USUAL;
    }
    (width / height).clamp(0.5, 2.4)
}

/// How large the cards are, whatever is in them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardSize {
    /// What a card has around the picture of its window, in both directions together.
    pub frame: (f32, f32),
    pub gap: f32,
    /// The height of the pictures where all of them have room.
    pub picture: f32,
    /// A card has at least this width, for its name.
    pub narrowest: f32,
}

impl CardSize {
    fn width(&self, shape: f32, picture: f32) -> f32 {
        (shape * picture + self.frame.0).max(self.narrowest)
    }

    /// The width of a row of these.
    fn row(&self, shapes: &[f32], picture: f32) -> f32 {
        let widths = shapes.iter().map(|shape| self.width(*shape, picture));
        widths.sum::<f32>() + self.gap * shapes.len().saturating_sub(1) as f32
    }

    /// How many cards each row has, if every row takes as many as it can.
    fn rows(&self, shapes: &[f32], picture: f32, width: f32) -> Vec<usize> {
        let mut rows: Vec<usize> = Vec::new();
        let mut start = 0;
        for index in 0..shapes.len() {
            // Whatever is wider than the area still gets a row.
            let has_room = self.row(&shapes[start..=index], picture) <= width + 0.01;
            match rows.last_mut() {
                Some(count) if has_room => *count += 1,
                _ => {
                    start = index;
                    rows.push(1);
                }
            }
        }
        rows
    }

    fn height(&self, rows: usize, picture: f32) -> f32 {
        let gaps = self.gap * rows.saturating_sub(1) as f32;
        (picture + self.frame.1) * rows as f32 + gaps
    }
}

/// Cards in rows. All pictures have the same height, and every row is in the middle.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Grid {
    pub width: f32,
    pub height: f32,
    pub cards: Vec<RectF>,
}

/// The largest value for which `fits` is true, between two limits. The lower one is taken
/// if nothing fits.
fn largest(low: f32, high: f32, fits: impl Fn(f32) -> bool) -> f32 {
    if fits(high) {
        return high;
    }
    let (mut low, mut high) = (low, high);
    for _ in 0..20 {
        let middle = (low + high) / 2.0;
        if fits(middle) {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}

/// Arranges windows of these shapes in an area, as large as they fit into it, and in rows
/// of about the same length. If there is no room even for very small pictures, the last
/// windows get no card.
pub fn arrange(shapes: &[f32], area: (f32, f32), size: &CardSize) -> Grid {
    /// Nobody has so many windows that the pictures would become this small.
    const LOWEST: f32 = 8.0;
    let has_room = |count: usize| {
        let rows = size.rows(&shapes[..count], LOWEST, area.0).len();
        count == 1 || size.height(rows, LOWEST) <= area.1
    };
    let Some(count) = (1..=shapes.len()).rev().find(|count| has_room(*count)) else {
        return Grid::default();
    };
    let shapes = &shapes[..count];
    let picture = largest(LOWEST, size.picture.max(LOWEST), |picture| {
        let is_low = size.height(size.rows(shapes, picture, area.0).len(), picture) <= area.1;
        let is_narrow = shapes.iter().all(|s| size.width(*s, picture) <= area.0);
        is_low && is_narrow
    });
    let count = size.rows(shapes, picture, area.0).len();
    // A last row with a single card would look like a mistake.
    let spared = largest(0.0, area.0, |spared| {
        let width = area.0 - spared;
        let is_wide = shapes.iter().all(|s| size.width(*s, picture) <= width);
        is_wide && size.rows(shapes, picture, width).len() <= count
    });
    let rows = size.rows(shapes, picture, area.0 - spared);

    let (mut cards, mut widest, mut start) = (Vec::with_capacity(shapes.len()), 0.0_f32, 0);
    for (row, count) in rows.iter().enumerate() {
        let shapes = &shapes[start..start + count];
        let width = size.row(shapes, picture);
        let y = row as f32 * (picture + size.frame.1 + size.gap);
        let mut x = -width / 2.0;
        for shape in shapes {
            let width = size.width(*shape, picture);
            cards.push(RectF::new(x, y, width, picture + size.frame.1));
            x += width + size.gap;
        }
        widest = widest.max(width);
        start += count;
    }
    for card in &mut cards {
        card.x += widest / 2.0;
    }
    Grid {
        width: widest,
        height: size.height(rows.len(), picture),
        cards,
    }
}

/// The card that an arrow key leads to. It is the same one at the end of the cards.
pub fn neighbor(cards: &[RectF], from: usize, key: Key) -> usize {
    let Some(card) = cards.get(from) else {
        return 0;
    };
    // The nearest row in that direction, and in it whatever is right above or below.
    let vertical = |is_down: bool| {
        let away = |other: &RectF| {
            if is_down {
                other.y - card.y
            } else {
                card.y - other.y
            }
        };
        let beyond = || cards.iter().enumerate().filter(|(_, c)| away(c) > 0.5);
        let row = beyond().map(|(_, c)| away(c)).min_by(f32::total_cmp)?;
        let aside = |c: &RectF| (c.center_x() - card.center_x()).abs();
        beyond()
            .filter(|(_, c)| away(c) < row + 0.5)
            .min_by(|(_, a), (_, b)| aside(a).total_cmp(&aside(b)))
            .map(|(index, _)| index)
    };
    match key {
        Key::Left => from.saturating_sub(1),
        Key::Right => (from + 1).min(cards.len() - 1),
        Key::Up => vertical(false).unwrap_or(from),
        Key::Down => vertical(true).unwrap_or(from),
        _ => from,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::config::VisibilityMode;
    use crate::core::dock_state::DockState;
    use crate::dock_store::PinnedApp;

    pub fn window(id: WindowId, app: &str, title: &str) -> OpenWindow {
        OpenWindow {
            id,
            app_key: app.to_lowercase(),
            app_name: app.to_owned(),
            title: title.to_owned(),
            minimized: false,
        }
    }

    pub fn ids(windows: &[OpenWindow]) -> Vec<WindowId> {
        windows.iter().map(|window| window.id).collect()
    }

    const SIZE: CardSize = CardSize {
        frame: (16.0, 36.0),
        gap: 6.0,
        picture: 150.0,
        narrowest: 150.0,
    };
    const AREA: (f32, f32) = (1700.0, 860.0);

    #[test]
    fn every_window_has_the_icon_of_its_app_on_the_dock() {
        let app = |id: &str, name: &str| PinnedApp {
            id: id.to_owned(),
            exe_path: id.into(),
            display_name: name.to_owned(),
            ..PinnedApp::default()
        };
        let running = |id, app, title: &str, minimized| RunningWindow {
            id,
            app,
            title: title.to_owned(),
            minimized,
            ..RunningWindow::default()
        };
        let pinned = [app("c:\\code.exe", "My editor")];
        let windows = [
            running(7, app("c:\\code.exe", "Code"), "main.rs", false),
            running(8, app("c:\\calc.exe", "Calculator"), " ", true),
        ];
        let mut state = DockState::new(VisibilityMode::AlwaysVisible);
        state.reconcile(&pinned, &windows, Some(7));
        let found = collect(&windows, state.items());
        assert_eq!(ids(&found), [7, 8]);
        // The user may have given it another name.
        assert_eq!(found[0].app_name, "My editor");
        assert_eq!(
            (found[0].name(), found[1].name()),
            ("main.rs", "Calculator")
        );
        assert!(!found[0].minimized && found[1].minimized);
        assert_eq!(found[0].app_key, state.items()[0].key());
        // One that the dock does not show yet.
        assert_eq!(collect(&windows, &[])[0].app_name, "Code");
    }

    #[test]
    fn the_window_that_was_used_last_comes_first() {
        let mut recent = Recent::default();
        let mut windows = vec![
            window(1, "Always on top", ""),
            window(2, "Editor", ""),
            window(3, "Browser", ""),
            window(4, "Mail", ""),
        ];
        recent.sort(&mut windows);
        assert_eq!(ids(&windows), [1, 2, 3, 4], "as Windows stacks them");
        for id in [2, 3, 2, 3] {
            recent.used(id);
        }
        recent.sort(&mut windows);
        assert_eq!(ids(&windows), [3, 2, 1, 4]);
        windows[0].minimized = true;
        recent.sort(&mut windows);
        assert_eq!(ids(&windows), [2, 1, 4, 3], "nobody wants that one now");
        for id in 100..300 {
            recent.used(id);
        }
        assert_eq!(recent.0.len(), Recent::MOST);
    }

    #[test]
    fn it_begins_with_the_window_before_the_current_one() {
        let windows = [window(1, "A", ""), window(2, "B", ""), window(3, "C", "")];
        assert_eq!(first_choice(&windows, Some(1)), 1);
        // The desktop or something of the dock has the focus.
        assert_eq!(first_choice(&windows, None), 0);
        assert_eq!(first_choice(&windows, Some(9)), 0);
        assert_eq!(first_choice(&windows[..1], Some(1)), 0);
        assert_eq!(first_choice(&[], Some(1)), 0);
    }

    #[test]
    fn nothing_jumps_while_people_look_at_it() {
        let known = [window(1, "A", ""), window(2, "B", ""), window(3, "C", "")];
        let now = vec![
            window(9, "New", ""),
            window(3, "C", "saved"),
            window(1, "A", ""),
        ];
        let kept = keep_places(&known, now);
        assert_eq!(ids(&kept), [1, 3, 9]);
        assert_eq!(kept[1].title, "saved");
    }

    #[test]
    fn a_window_is_found_by_its_title_and_its_app() {
        let window = window(1, "Code Editor", "Über uns – Notes.txt");
        let words = |text: &str| -> Vec<String> {
            let words = text.split_whitespace();
            words.map(str::to_lowercase).collect()
        };
        for query in ["", "code", "NOTES", "über", "txt edit", "uns code"] {
            assert!(window.has_all(&words(query)), "{query}");
        }
        for query in ["browser", "code browser"] {
            assert!(!window.has_all(&words(query)), "{query}");
        }
    }

    #[test]
    fn a_card_is_never_a_line() {
        assert_eq!(shape_of(1920.0, 1200.0), 1.6);
        assert_eq!(shape_of(100.0, 4000.0), 0.5);
        assert_eq!(shape_of(4000.0, 100.0), 2.4);
        assert_eq!(shape_of(0.0, 100.0), shape_of(1920.0, 1200.0));
    }

    /// Cards do not overlap, stay in the area, and keep the order of the windows.
    fn check(grid: &Grid, count: usize, area: (f32, f32)) {
        assert_eq!(grid.cards.len(), count);
        assert!(grid.width <= area.0 + 0.1 && grid.height <= area.1 + 0.1);
        for card in &grid.cards {
            assert!(card.x >= -0.1 && card.right() <= grid.width + 0.1);
            assert!(card.y >= 0.0 && card.bottom() <= grid.height + 0.1);
        }
        for pair in grid.cards.windows(2) {
            let is_beside = pair[0].y == pair[1].y && pair[1].x > pair[0].right();
            let is_below = pair[1].y > pair[0].bottom();
            assert!(is_beside || is_below, "{pair:?}");
        }
    }

    #[test]
    fn a_few_windows_stand_in_one_row_and_more_in_two() {
        let rows = |count: usize| {
            let grid = arrange(&vec![1.6; count], AREA, &SIZE);
            check(&grid, count, AREA);
            // As high as they may be.
            assert!((grid.cards[0].h - 186.0).abs() < 0.1, "{count}");
            let mut tops: Vec<_> = grid.cards.iter().map(|card| card.y as i32).collect();
            tops.dedup();
            tops.len()
        };
        for count in 1..=6 {
            assert_eq!(rows(count), 1, "{count}");
        }
        for count in 7..=12 {
            assert_eq!(rows(count), 2, "{count}");
        }
        assert_eq!(arrange(&[], AREA, &SIZE), Grid::default());
    }

    #[test]
    fn rows_have_about_the_same_length() {
        for (count, expected) in [(7, [4, 3]), (8, [4, 4]), (9, [5, 4])] {
            let grid = arrange(&vec![1.6; count], AREA, &SIZE);
            let first = grid.cards.iter().filter(|card| card.y == 0.0).count();
            assert_eq!([first, count - first], expected, "{count}");
            // The shorter one is in the middle.
            let (left, right) = (grid.cards[first].x, grid.cards[count - 1].right());
            assert!((left - (grid.width - right)).abs() < 0.1);
        }
    }

    #[test]
    fn everything_fits_however_many_windows_there_are() {
        let shapes = |count: usize| -> Vec<f32> {
            let some = [1.6, 0.6, 1.33, 2.4, 1.0, 0.5];
            (0..count).map(|index| some[index % some.len()]).collect()
        };
        for area in [AREA, (700.0, 300.0), (1264.0, 480.0)] {
            let mut before = f32::MAX;
            for count in [1, 2, 5, 13, 21, 40, 80] {
                let grid = arrange(&shapes(count), area, &SIZE);
                // A very small area has room for the windows that were used last.
                assert!(grid.cards.len() == count || (area != AREA && count > 13));
                check(&grid, grid.cards.len(), area);
                let height = grid.cards[0].h;
                assert!(height <= before + 0.1, "more windows, smaller pictures");
                before = height;
            }
        }
        // The pictures use the room that there is.
        let large = CardSize {
            picture: 420.0,
            ..SIZE
        };
        let grid = arrange(&shapes(13), AREA, &large);
        check(&grid, 13, AREA);
        assert!(grid.height > AREA.1 * 0.8 || grid.width > AREA.0 * 0.95);
    }

    #[test]
    fn a_narrow_window_has_room_for_its_name() {
        let grid = arrange(&[0.5, 1.6], AREA, &SIZE);
        assert_eq!(grid.cards[0].w, 150.0);
        assert_eq!(grid.cards[1].w, 256.0);
    }

    #[test]
    fn the_arrows_lead_to_what_is_beside_a_card() {
        // Four above three.
        let grid = arrange(&[1.6; 7], AREA, &SIZE);
        let go = |from, key| neighbor(&grid.cards, from, key);
        assert_eq!((go(0, Key::Right), go(3, Key::Right)), (1, 4));
        assert_eq!((go(4, Key::Left), go(0, Key::Left)), (3, 0));
        assert_eq!(go(6, Key::Right), 6);
        assert_eq!((go(0, Key::Up), go(5, Key::Down)), (0, 5));
        assert_eq!((go(0, Key::Down), go(3, Key::Down)), (4, 6));
        let above = go(5, Key::Up);
        assert!((1..=2).contains(&above) && go(above, Key::Down) != above);
        assert_eq!(go(2, Key::Enter), 2);
        assert_eq!(neighbor(&[], 3, Key::Left), 0);
        assert_eq!(neighbor(&grid.cards, 99, Key::Left), 0);
    }
}
