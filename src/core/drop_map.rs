//! What happens to files from another app that are dropped on the dock.
//!
//! The middle of an icon opens them with its app. Everywhere else, programs and
//! shortcuts are pinned, and other files stay where they are.

use crate::core::geometry::RectPx;

/// The part of an icon that opens a program or a shortcut with its app, in the middle. The
/// other half belongs to the gaps beside it, which are too narrow to aim at.
const CORE: f32 = 0.5;

/// What the files are that are held above the dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Payload {
    /// No files at all.
    #[default]
    Nothing,
    /// Files and folders that only an app can open.
    Documents,
    /// There is a program or a shortcut among them, which could be pinned as well.
    Apps,
}

/// What a drop would do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropIntent {
    /// The app at this index opens the files.
    OpenWith(usize),
    /// They are pinned at this gap. The gaps are counted from the left.
    Pin(usize),
}

/// An app on the dock, in pixels of its window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DropApp {
    /// The icon at rest. Up to the edges of the dock above and below it.
    pub area: RectPx,
    /// A shortcut to a document or a web page opens nothing else.
    pub opens_files: bool,
}

/// Where files can be dropped.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DropMap {
    /// All apps, from left to right.
    pub apps: Vec<DropApp>,
    /// How many of them are pinned. They come first.
    pub pinned: usize,
}

impl DropMap {
    /// What files would do at this point. `None` if they cannot be dropped there.
    pub fn intent(&self, x: i32, y: i32, payload: Payload) -> Option<DropIntent> {
        let core = match payload {
            Payload::Nothing => return None,
            Payload::Documents => 1.0,
            Payload::Apps => CORE,
        };
        // The middle of the pixel.
        let x = x as f32 + 0.5;
        let is_on = |app: &DropApp| {
            let away = (x - middle(&app.area)).abs();
            let is_near = away < app.area.width() as f32 * core / 2.0;
            is_near && (app.area.top..app.area.bottom).contains(&y)
        };
        let target = self
            .apps
            .iter()
            .position(|app| app.opens_files && is_on(app));
        if let Some(index) = target {
            return Some(DropIntent::OpenWith(index));
        }
        let pinned = self.apps.iter().take(self.pinned);
        let slot = gap_at(x, pinned.map(|app| middle(&app.area)));
        (payload == Payload::Apps).then_some(DropIntent::Pin(slot))
    }
}

fn middle(area: &RectPx) -> f32 {
    (area.left + area.right) as f32 / 2.0
}

/// The gap at a point, counted from the left: how many of the icons are left of it.
pub fn gap_at(x: f32, centers: impl IntoIterator<Item = f32>) -> usize {
    centers.into_iter().filter(|center| x > *center).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use DropIntent::{OpenWith, Pin};
    use Payload::{Apps, Documents, Nothing};

    const TOP: i32 = 40;
    const BOTTOM: i32 = 110;

    /// Icons of 40 pixels with gaps of 10: three pinned apps and two running ones.
    fn map() -> DropMap {
        let app = |index: i32| DropApp {
            area: RectPx::new(100 + 50 * index, TOP, 140 + 50 * index, BOTTOM),
            opens_files: true,
        };
        DropMap {
            apps: (0..5).map(app).collect(),
            pinned: 3,
        }
    }

    #[test]
    fn the_middle_of_an_icon_opens_a_file_and_the_gap_beside_it_pins() {
        let map = map();
        for (index, app) in map.apps.iter().enumerate() {
            let left = app.area.left;
            let slot = index.min(map.pinned);
            let intent = |x: i32| map.intent(x, 80, Apps);
            // The middle half, to the last pixel.
            for x in [left + 10, left + 20, left + 29] {
                assert_eq!(intent(x), Some(OpenWith(index)), "{x}");
            }
            for x in [left - 5, left, left + 9] {
                assert_eq!(intent(x), Some(Pin(slot)), "{x}");
            }
            let next = (index + 1).min(map.pinned);
            for x in [left + 30, left + 39, left + 44] {
                assert_eq!(intent(x), Some(Pin(next)), "{x}");
            }
        }
    }

    #[test]
    fn gaps_and_cores_share_the_row_fairly() {
        let map = map();
        let opens = |x: &i32| matches!(map.intent(*x, 80, Apps), Some(OpenWith(_)));
        let share = (100..300).filter(opens).count() as f32 / 200.0;
        assert!((0.35..0.5).contains(&share), "{share}");
        // From any core, the next gap is only a short way off.
        assert!((100..300).all(|x| (x..x + 25).any(|x| !opens(&x))));
        assert!((100..260).all(|x| (x..x + 35).any(|x| opens(&x))));
    }

    #[test]
    fn a_document_has_the_whole_icon_and_is_never_pinned() {
        let map = map();
        for (index, app) in map.apps.iter().enumerate() {
            for x in [app.area.left, app.area.left + 20, app.area.right - 1] {
                assert_eq!(map.intent(x, 80, Documents), Some(OpenWith(index)));
            }
            for x in [app.area.left - 1, app.area.right] {
                assert_eq!(map.intent(x, 80, Documents), None);
            }
        }
    }

    #[test]
    fn an_app_ends_where_the_dock_does() {
        let map = map();
        for y in [TOP, BOTTOM - 1] {
            assert_eq!(map.intent(120, y, Apps), Some(OpenWith(0)));
            assert_eq!(map.intent(120, y, Documents), Some(OpenWith(0)));
        }
        // On the label above the dock, or below a dock that is still coming up.
        for y in [TOP - 1, BOTTOM] {
            assert_eq!(map.intent(118, y, Apps), Some(Pin(0)));
            assert_eq!(map.intent(118, y, Documents), None);
        }
        let mut hidden = map;
        for app in &mut hidden.apps {
            app.area.top = 140;
        }
        assert_eq!(hidden.intent(120, BOTTOM - 1, Documents), None);
    }

    #[test]
    fn everything_else_on_the_dock_pins_at_the_nearest_end() {
        let map = map();
        assert_eq!(map.intent(10, 80, Apps), Some(Pin(0)), "the launcher");
        assert_eq!(map.intent(900, 80, Apps), Some(Pin(3)), "the clock");
        assert_eq!(map.intent(10, 80, Documents), None);
        assert_eq!(map.intent(900, 80, Documents), None);
    }

    #[test]
    fn what_opens_no_files_is_only_a_place_to_pin() {
        let mut map = map();
        map.apps[1].opens_files = false;
        assert_eq!(map.intent(160, 80, Apps), Some(Pin(1)));
        assert_eq!(map.intent(180, 80, Apps), Some(Pin(2)));
        assert_eq!(map.intent(170, 80, Documents), None);
        assert_eq!(map.intent(120, 80, Documents), Some(OpenWith(0)));
    }

    #[test]
    fn text_does_nothing_and_an_empty_dock_takes_its_first_pin() {
        assert_eq!(map().intent(120, 80, Nothing), None);
        assert_eq!(map().intent(145, 80, Nothing), None);
        let empty = DropMap::default();
        assert_eq!(empty.intent(120, 80, Apps), Some(Pin(0)));
        assert_eq!(empty.intent(120, 80, Documents), None);
    }
}
