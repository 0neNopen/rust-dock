//! Pinned and running app reconciliation, hover, drag, popover and visibility.

use crate::config::VisibilityMode;
use crate::core::animation::Spring1D;
use crate::core::events::{UiAction, WindowId};
use crate::dock_store::{app_key, is_aumid_key, PinnedApp};

/// Resting icon size in unscaled DIPs. Size springs work in this unit.
pub const ICON_REST: f32 = 44.0;
const SIZE_OMEGA: f32 = 26.0;
const SLIDE_OMEGA: f32 = 17.0;
/// Pointer travel, in DIPs, that turns a press into a drag.
const DRAG_THRESHOLD: f32 = 6.0;

/// One taskbar-eligible window as reported by the window tracker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningWindow {
    pub id: WindowId,
    /// Groups the windows of one program.
    pub app_key: String,
    /// Tells apart the browser profiles and web apps that share one program.
    pub window_key: Option<String>,
    pub exe_path: String,
    pub aumid: Option<String>,
    pub app_name: String,
    pub title: String,
    pub minimized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemWindow {
    pub id: WindowId,
    pub title: String,
    pub minimized: bool,
}

#[derive(Debug, Clone)]
pub struct DockItem {
    pub key: String,
    pub name: String,
    /// The program or shortcut that a launch opens.
    pub launch_path: String,
    pub aumid: Option<String>,
    pub pinned: bool,
    /// Most recently used window first.
    pub windows: Vec<ItemWindow>,
    pub focused: bool,
    size: Spring1D,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockPhase {
    Visible,
    AutoHidden,
    FullscreenHidden,
    /// Hidden from the tray menu. Only the tray brings the dock back.
    UserHidden,
}

#[derive(Debug, Clone, PartialEq)]
struct Press {
    key: String,
    start_x: f32,
    x: f32,
    /// The pointer travelled too far for this to be a click.
    moved: bool,
}

#[derive(Debug)]
pub struct DockState {
    items: Vec<DockItem>,
    mode: VisibilityMode,
    fullscreen: bool,
    overlapped: bool,
    user_hidden: bool,
    /// The pointer is on the dock, or left it less than a grace period ago.
    engaged: bool,
    hovered: Option<String>,
    /// Measured width of the hovered app's name, in DIPs at scale 1.
    label_width: f32,
    popover: Option<String>,
    menu_open: bool,
    press: Option<Press>,
    drop_slot: Option<usize>,
    slide: Spring1D,
}

impl DockState {
    pub fn new(mode: VisibilityMode) -> Self {
        Self {
            items: Vec::new(),
            mode,
            fullscreen: false,
            overlapped: false,
            user_hidden: false,
            engaged: false,
            hovered: None,
            label_width: 0.0,
            popover: None,
            menu_open: false,
            press: None,
            drop_slot: None,
            slide: Spring1D::new(0.0, SLIDE_OMEGA, 0.002),
        }
    }

    pub fn items(&self) -> &[DockItem] {
        &self.items
    }

    pub fn pinned_count(&self) -> usize {
        self.items.iter().take_while(|item| item.pinned).count()
    }

    pub fn index_of(&self, key: &str) -> Option<usize> {
        self.items.iter().position(|item| same_key(&item.key, key))
    }

    /// Rebuilds the row: pinned apps in their stored order, then running apps
    /// that are not pinned, in the order they first appeared.
    ///
    /// `windows` must be in z-order so that each group lists its most recently
    /// used window first.
    pub fn reconcile(
        &mut self,
        pinned: &[PinnedApp],
        windows: &[RunningWindow],
        foreground: Option<WindowId>,
    ) {
        let old = std::mem::take(&mut self.items);
        let size_of = |key: &str| {
            old.iter()
                .find(|item| same_key(&item.key, key))
                .map_or(Spring1D::new(ICON_REST, SIZE_OMEGA, 0.05), |item| item.size)
        };

        let mut items: Vec<DockItem> = pinned
            .iter()
            .map(|app| DockItem {
                key: app.id.clone(),
                name: app.display_name.clone(),
                launch_path: app.launch_target().to_owned(),
                aumid: app.aumid.clone(),
                pinned: true,
                windows: Vec::new(),
                focused: false,
                size: size_of(&app.id),
            })
            .collect();
        let owners: Vec<_> = windows.iter().map(|w| owning_pin(pinned, w)).collect();
        let loose = || {
            let unowned = windows.iter().zip(&owners).filter(|(_, pin)| pin.is_none());
            unowned.map(|(window, _)| window)
        };
        let known = old
            .iter()
            .filter(|item| !item.pinned)
            .filter_map(|item| loose().find(|w| same_key(&w.app_key, &item.key)));
        for window in known.chain(loose()) {
            let running = &items[pinned.len()..];
            if !running.iter().any(|i| same_key(&i.key, &window.app_key)) {
                items.push(DockItem {
                    key: window.app_key.clone(),
                    name: window.app_name.clone(),
                    launch_path: window.exe_path.clone(),
                    aumid: window.aumid.clone(),
                    pinned: false,
                    windows: Vec::new(),
                    focused: false,
                    size: size_of(&window.app_key),
                });
            }
        }
        for (window, pin) in windows.iter().zip(&owners) {
            let item = match pin {
                Some(index) => items.get_mut(*index),
                None => items[pinned.len()..]
                    .iter_mut()
                    .find(|i| same_key(&i.key, &window.app_key)),
            };
            if let Some(item) = item {
                item.focused |= foreground == Some(window.id);
                item.windows.push(ItemWindow {
                    id: window.id,
                    title: window.title.clone(),
                    minimized: window.minimized,
                });
            }
        }
        self.items = items;

        if self.hovered().is_none() {
            self.hovered = None;
        }
        let popover_is_empty = self
            .popover
            .as_deref()
            .is_some_and(|key| !self.has_windows(key));
        if popover_is_empty {
            self.popover = None;
        }
        if let Some(press) = &self.press {
            if self.index_of(&press.key).is_none() {
                self.cancel_drag();
            }
        }
        self.sync_slide();
    }

    fn has_windows(&self, key: &str) -> bool {
        self.index_of(key)
            .is_some_and(|index| !self.items[index].windows.is_empty())
    }

    /// Current icon sizes in unscaled DIPs.
    pub fn icon_sizes(&self) -> Vec<f32> {
        self.items.iter().map(|item| item.size.value()).collect()
    }

    pub fn set_icon_targets(&mut self, sizes: &[f32]) {
        for (item, size) in self.items.iter_mut().zip(sizes) {
            item.size.set_target(*size);
        }
    }

    pub fn hovered(&self) -> Option<usize> {
        self.hovered.as_deref().and_then(|key| self.index_of(key))
    }

    /// Returns whether the hovered app changed.
    pub fn set_hovered(&mut self, index: Option<usize>) -> bool {
        let key = index
            .and_then(|i| self.items.get(i))
            .map(|item| item.key.clone());
        if key == self.hovered {
            return false;
        }
        self.hovered = key;
        self.label_width = 0.0;
        true
    }

    pub fn label_width(&self) -> f32 {
        self.label_width
    }

    pub fn set_label_width(&mut self, width: f32) {
        self.label_width = width;
    }

    /// The icon whose name is shown. An open preview already carries titles.
    pub fn tooltip_index(&self) -> Option<usize> {
        let moved = self.press.as_ref().is_some_and(|press| press.moved);
        if self.phase() != DockPhase::Visible || self.popover.is_some() || self.menu_open || moved {
            return None;
        }
        self.hovered()
    }

    pub fn click_action(&self, index: usize) -> Option<UiAction> {
        let item = self.items.get(index)?;
        Some(match item.windows.as_slice() {
            [] => UiAction::Launch {
                path: item.launch_path.clone(),
                aumid: item.aumid.clone(),
            },
            [only] => UiAction::ToggleWindow(only.id),
            _ => UiAction::OpenPreview(item.key.clone()),
        })
    }

    pub fn press(&mut self, index: usize, x: f32) {
        self.press = self.items.get(index).map(|item| Press {
            key: item.key.clone(),
            start_x: x,
            x,
            moved: false,
        });
        self.drop_slot = None;
    }

    pub fn is_pressed(&self) -> bool {
        self.press.is_some()
    }

    /// Follows the pressed pointer. Returns whether a pinned icon is dragged.
    pub fn drag_to(&mut self, x: f32, rest_centers: &[f32]) -> bool {
        let Some(press) = &mut self.press else {
            return false;
        };
        press.x = x;
        press.moved |= (x - press.start_x).abs() >= DRAG_THRESHOLD;
        if self.dragging().is_none() {
            return false;
        }
        self.popover = None;
        self.drop_slot = Some(self.slot_at(x, rest_centers));
        self.sync_slide();
        true
    }

    /// Ends a press: a click, a reorder, or nothing.
    pub fn release(&mut self) -> Option<UiAction> {
        let dragged = self.dragging().map(|(index, _)| index);
        let slot = self.drop_slot.take();
        let press = self.press.take()?;
        self.sync_slide();
        match (dragged, slot) {
            (Some(from), Some(slot)) => {
                let to = if slot > from { slot - 1 } else { slot };
                (to != from).then_some(UiAction::Reorder { from, to })
            }
            _ if press.moved => None,
            _ => self.click_action(self.index_of(&press.key)?),
        }
    }

    pub fn cancel_drag(&mut self) {
        self.press = None;
        self.drop_slot = None;
        self.sync_slide();
    }

    /// The pinned icon being dragged and the pointer position.
    pub fn dragging(&self) -> Option<(usize, f32)> {
        let press = self.press.as_ref().filter(|press| press.moved)?;
        let index = self.index_of(&press.key)?;
        self.items[index].pinned.then_some((index, press.x))
    }

    /// The gap, counted from the left, where a dragged icon would land.
    pub fn drop_slot(&self) -> Option<usize> {
        self.drop_slot
    }

    fn slot_at(&self, x: f32, rest_centers: &[f32]) -> usize {
        rest_centers
            .iter()
            .take(self.pinned_count())
            .filter(|center| x > **center)
            .count()
    }

    /// Tracks a file dragged in from Explorer. `None` ends it.
    pub fn set_external_drop(&mut self, x: Option<f32>, rest_centers: &[f32]) -> Option<usize> {
        self.drop_slot = x.map(|x| self.slot_at(x, rest_centers));
        self.sync_slide();
        self.drop_slot
    }

    /// Key of the app whose live preview is open.
    pub fn popover(&self) -> Option<&str> {
        self.popover.as_deref()
    }

    pub fn open_popover(&mut self, key: &str) -> bool {
        if !self.has_windows(key) || self.phase() != DockPhase::Visible {
            return false;
        }
        self.popover = Some(key.to_owned());
        self.sync_slide();
        true
    }

    /// Returns whether a popover was open.
    pub fn close_popover(&mut self) -> bool {
        let was_open = self.popover.take().is_some();
        self.sync_slide();
        was_open
    }

    pub fn set_menu_open(&mut self, open: bool) {
        self.menu_open = open;
        self.sync_slide();
    }

    /// Raw input is registered only while something can be dismissed by an
    /// outside click.
    pub fn raw_input_should_be_active(&self) -> bool {
        self.popover.is_some() || self.menu_open
    }

    pub fn mode(&self) -> VisibilityMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: VisibilityMode) {
        self.mode = mode;
        self.sync_slide();
    }

    /// Updates what the foreground window does to the dock.
    pub fn set_environment(&mut self, fullscreen: bool, overlapped: bool) {
        self.fullscreen = fullscreen;
        self.overlapped = overlapped;
        if fullscreen {
            self.disengage();
        }
        self.sync_slide();
    }

    pub fn user_hidden(&self) -> bool {
        self.user_hidden
    }

    pub fn set_user_hidden(&mut self, hidden: bool) {
        self.user_hidden = hidden;
        if hidden {
            self.disengage();
        }
        self.sync_slide();
    }

    fn disengage(&mut self) {
        self.engaged = false;
        self.hovered = None;
        self.popover = None;
        self.press = None;
        self.drop_slot = None;
    }

    pub fn pointer_entered(&mut self) {
        self.engaged = true;
        self.sync_slide();
    }

    /// The pointer has been away long enough to let the dock hide again.
    pub fn leave_grace_elapsed(&mut self) {
        self.engaged = false;
        self.hovered = None;
        self.sync_slide();
    }

    pub fn is_engaged(&self) -> bool {
        self.engaged
            || self.popover.is_some()
            || self.menu_open
            || self.drop_slot.is_some()
            || self.dragging().is_some()
    }

    pub fn phase(&self) -> DockPhase {
        if self.user_hidden {
            return DockPhase::UserHidden;
        }
        if self.fullscreen {
            return DockPhase::FullscreenHidden;
        }
        let wants_hide = match self.mode {
            VisibilityMode::AlwaysVisible => false,
            VisibilityMode::DodgeActive => self.overlapped,
            VisibilityMode::AutoHide => true,
        };
        if wants_hide && !self.is_engaged() {
            DockPhase::AutoHidden
        } else {
            DockPhase::Visible
        }
    }

    fn sync_slide(&mut self) {
        let shown = self.phase() == DockPhase::Visible;
        self.slide.set_target(if shown { 0.0 } else { 1.0 });
    }

    /// 0 when the dock is up, 1 when it is below the screen edge.
    pub fn slide(&self) -> f32 {
        self.slide.value()
    }

    pub fn is_fully_hidden(&self) -> bool {
        self.slide.is_settled() && self.slide.value() == 1.0
    }

    pub fn needs_animation_tick(&self) -> bool {
        !self.slide.is_settled() || self.items.iter().any(|item| !item.size.is_settled())
    }

    pub fn tick(&mut self, dt: f32) {
        self.slide.tick(dt);
        for item in &mut self.items {
            item.size.tick(dt);
        }
    }
}

/// The pin that a window belongs to, by the most specific match: the window's
/// own AppUserModelID, then the program, then the target of a shortcut.
fn owning_pin(pinned: &[PinnedApp], window: &RunningWindow) -> Option<usize> {
    let find = |matches: &dyn Fn(&PinnedApp) -> bool| pinned.iter().position(matches);
    let window_key = window.window_key.as_deref();
    find(&|pin| window_key.is_some_and(|key| same_key(&pin.id, key)))
        .or_else(|| find(&|pin| same_key(&pin.id, &window.app_key)))
        .or_else(|| {
            find(&|pin| {
                // Two different IDs are two different profiles or web apps.
                let conflict = window_key.is_some() && is_aumid_key(&pin.id);
                pin.launch_path.is_some()
                    && !conflict
                    && same_key(&app_key(&pin.exe_path, None), &window.app_key)
            })
        })
}

/// Windows paths and AUMIDs are case-insensitive.
fn same_key(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(key: &str) -> PinnedApp {
        PinnedApp {
            id: key.into(),
            exe_path: format!("C:\\{key}.exe"),
            aumid: None,
            display_name: key.to_uppercase(),
            launch_path: None,
        }
    }

    fn shortcut(id: &str, exe: &str) -> PinnedApp {
        PinnedApp {
            id: id.into(),
            exe_path: exe.into(),
            launch_path: Some(format!("C:\\links\\{id}.lnk")),
            ..pin(id)
        }
    }

    fn browser(id: WindowId, window_key: Option<&str>) -> RunningWindow {
        RunningWindow {
            window_key: window_key.map(str::to_owned),
            ..window(id, "c:\\browser.exe")
        }
    }

    fn window(id: WindowId, key: &str) -> RunningWindow {
        RunningWindow {
            id,
            app_key: key.into(),
            window_key: None,
            exe_path: format!("C:\\{key}.exe"),
            aumid: None,
            app_name: key.to_uppercase(),
            title: format!("{key} window {id}"),
            minimized: false,
        }
    }

    fn state(pinned: &[&str], windows: &[RunningWindow], fg: Option<WindowId>) -> DockState {
        let mut state = DockState::new(VisibilityMode::DodgeActive);
        let pins: Vec<_> = pinned.iter().map(|k| pin(k)).collect();
        state.reconcile(&pins, windows, fg);
        state
    }

    fn keys(state: &DockState) -> Vec<&str> {
        state.items().iter().map(|i| i.key.as_str()).collect()
    }

    fn settle(state: &mut DockState) {
        for _ in 0..240 {
            state.tick(1.0 / 60.0);
        }
        assert!(!state.needs_animation_tick(), "never settled");
    }

    const CENTERS: [f32; 4] = [22.0, 74.0, 126.0, 178.0];

    #[test]
    fn pinned_come_first_and_running_apps_follow() {
        let state = state(
            &["a", "b"],
            &[window(1, "c"), window(2, "b"), window(3, "c")],
            Some(3),
        );
        assert_eq!(keys(&state), ["a", "b", "c"]);
        assert_eq!(state.pinned_count(), 2);
        assert!(state.items()[0].windows.is_empty());
        assert_eq!(state.items()[1].windows.len(), 1);
        assert!(!state.items()[1].focused, "running in the background");
        assert_eq!(state.items()[2].windows.len(), 2);
        assert!(state.items()[2].focused);
    }

    #[test]
    fn keys_match_case_insensitively() {
        let state = state(&["C:\\A.exe"], &[window(1, "c:\\a.EXE")], None);
        assert_eq!(state.items().len(), 1);
        assert_eq!(state.items()[0].windows.len(), 1);
    }

    #[test]
    fn a_pinned_shortcut_groups_with_its_program_and_opens_the_shortcut() {
        let pins = [shortcut("notes", "C:\\Editor.exe")];
        let mut state = DockState::new(VisibilityMode::AlwaysVisible);
        state.reconcile(&pins, &[], None);
        assert_eq!(
            state.click_action(0),
            Some(UiAction::Launch {
                path: "C:\\links\\notes.lnk".into(),
                aumid: None
            })
        );
        state.reconcile(&pins, &[window(1, "c:\\editor.exe")], Some(1));
        assert_eq!(state.items().len(), 1, "no second icon");
        assert!(state.items()[0].focused);
        assert_eq!(state.click_action(0), Some(UiAction::ToggleWindow(1)));
    }

    #[test]
    fn a_plain_pin_wins_over_a_shortcut_to_the_same_program() {
        let pins = [shortcut("notes", "C:\\editor.exe"), pin("c:\\editor.exe")];
        let mut state = DockState::new(VisibilityMode::AlwaysVisible);
        state.reconcile(&pins, &[window(1, "c:\\editor.exe")], None);
        assert!(state.items()[0].windows.is_empty());
        assert_eq!(state.items()[1].windows.len(), 1);
    }

    #[test]
    fn browser_profiles_and_web_apps_go_to_their_own_pin() {
        let exe = "C:\\browser.exe";
        let work = shortcut("aumid:browser.profile2", exe);
        let mail = shortcut("aumid:browser._crx_mail", "C:\\browser_proxy.exe");
        let windows = [
            browser(1, Some("aumid:browser.PROFILE2")),
            browser(2, Some("aumid:browser._crx_mail")),
            browser(3, Some("aumid:browser")),
            browser(4, None),
        ];
        let ids = |state: &DockState| -> Vec<Vec<WindowId>> {
            let windows = |i: &DockItem| i.windows.iter().map(|w| w.id).collect();
            state.items().iter().map(windows).collect()
        };
        let mut state = DockState::new(VisibilityMode::AlwaysVisible);
        state.reconcile(&[work.clone(), mail.clone(), pin(exe)], &windows, None);
        assert_eq!(ids(&state), [vec![1], vec![2], vec![3, 4]]);
        // Without a plain pin, other profiles stay a separate running app.
        state.reconcile(&[work, mail], &windows[..3], None);
        assert_eq!(ids(&state), [[1], [2], [3]]);
        assert_eq!(state.pinned_count(), 2);
        // Unpinned windows are grouped by program, as before.
        state.reconcile(&[], &windows, None);
        assert_eq!(ids(&state), [[1, 2, 3, 4]]);
    }

    #[test]
    fn closing_apps_removes_unpinned_and_keeps_pinned() {
        let mut state = state(&["a"], &[window(1, "a"), window(2, "b")], Some(1));
        state.reconcile(&[pin("a")], &[], None);
        assert_eq!(keys(&state), ["a"]);
        assert!(state.items()[0].windows.is_empty());
        assert!(!state.items()[0].focused);
    }

    #[test]
    fn unpinned_order_is_stable_when_focus_changes() {
        let mut state = state(&[], &[window(1, "x"), window(2, "y")], Some(1));
        state.reconcile(
            &[],
            &[window(2, "y"), window(3, "z"), window(1, "x")],
            Some(2),
        );
        assert_eq!(keys(&state), ["x", "y", "z"]);
    }

    #[test]
    fn windows_are_listed_most_recent_first() {
        let state = state(&[], &[window(9, "x"), window(4, "x")], Some(9));
        let ids: Vec<_> = state.items()[0].windows.iter().map(|w| w.id).collect();
        assert_eq!(ids, [9, 4]);
    }

    #[test]
    fn click_actions_follow_the_window_count() {
        let state = state(
            &["a", "b"],
            &[window(1, "b"), window(2, "c"), window(3, "c")],
            None,
        );
        assert_eq!(
            state.click_action(0),
            Some(UiAction::Launch {
                path: "C:\\a.exe".into(),
                aumid: None
            })
        );
        assert_eq!(state.click_action(1), Some(UiAction::ToggleWindow(1)));
        assert_eq!(
            state.click_action(2),
            Some(UiAction::OpenPreview("c".into()))
        );
        assert_eq!(state.click_action(3), None);
    }

    #[test]
    fn hover_survives_a_reconcile_that_shifts_indices() {
        let mut state = state(&["a"], &[window(1, "b"), window(2, "c")], None);
        assert!(state.set_hovered(Some(2)));
        assert!(!state.set_hovered(Some(2)));
        assert_eq!(state.tooltip_index(), Some(2));
        state.reconcile(&[pin("a")], &[window(2, "c")], None);
        assert_eq!(state.hovered(), Some(1));
        state.reconcile(&[pin("a")], &[], None);
        assert_eq!(state.hovered(), None);
    }

    #[test]
    fn the_popover_needs_windows_and_replaces_the_tooltip() {
        let mut state = state(&["a"], &[window(1, "b")], None);
        assert!(!state.open_popover("a"));
        assert!(!state.raw_input_should_be_active());
        state.set_hovered(Some(1));
        assert!(state.open_popover("b"));
        assert_eq!(state.tooltip_index(), None);
        assert!(state.raw_input_should_be_active());
        state.reconcile(&[pin("a")], &[], None);
        assert_eq!(state.popover(), None);
        assert!(!state.raw_input_should_be_active());
    }

    #[test]
    fn raw_input_is_also_active_while_a_menu_is_open() {
        let mut state = state(&["a"], &[], None);
        state.set_menu_open(true);
        assert!(state.raw_input_should_be_active());
        state.set_menu_open(false);
        assert!(!state.raw_input_should_be_active());
    }

    #[test]
    fn a_small_movement_is_still_a_click() {
        let mut state = state(&["a", "b", "c", "d"], &[], None);
        state.press(1, 74.0);
        assert!(!state.drag_to(77.0, &CENTERS));
        assert!(matches!(state.release(), Some(UiAction::Launch { .. })));
        assert_eq!(state.release(), None);
    }

    #[test]
    fn dragging_a_pinned_icon_reorders_it() {
        let mut state = state(&["a", "b", "c", "d"], &[], None);
        state.press(0, 22.0);
        assert!(state.drag_to(130.0, &CENTERS));
        assert_eq!(state.dragging(), Some((0, 130.0)));
        assert_eq!(state.drop_slot(), Some(3));
        assert_eq!(state.release(), Some(UiAction::Reorder { from: 0, to: 2 }));
        assert_eq!(state.drop_slot(), None);

        state.press(3, 178.0);
        state.drag_to(-50.0, &CENTERS);
        assert_eq!(state.release(), Some(UiAction::Reorder { from: 3, to: 0 }));

        state.press(1, 74.0);
        state.drag_to(90.0, &CENTERS);
        assert_eq!(state.release(), None, "dropped where it was");
    }

    #[test]
    fn unpinned_icons_and_cancelled_drags_do_not_reorder() {
        let mut state = state(&["a"], &[window(1, "b")], None);
        state.press(1, 74.0);
        assert!(!state.drag_to(0.0, &CENTERS[..2]));
        assert_eq!(state.release(), None, "a long swipe is not a click");
        state.press(0, 22.0);
        state.cancel_drag();
        assert_eq!(state.release(), None);
    }

    #[test]
    fn external_drops_choose_a_slot_among_pinned_icons() {
        let mut state = state(&["a", "b"], &[window(1, "c")], None);
        let centers = &CENTERS[..3];
        assert_eq!(state.set_external_drop(Some(0.0), centers), Some(0));
        assert_eq!(state.set_external_drop(Some(60.0), centers), Some(1));
        assert_eq!(state.set_external_drop(Some(900.0), centers), Some(2));
        assert_eq!(state.drop_slot(), Some(2));
        assert_eq!(state.set_external_drop(None, centers), None);
    }

    #[test]
    fn dodge_active_hides_only_when_overlapped_and_peeks_back() {
        let mut state = state(&["a"], &[], None);
        assert_eq!(state.phase(), DockPhase::Visible);
        state.set_environment(false, true);
        assert_eq!(state.phase(), DockPhase::AutoHidden);
        assert!(state.needs_animation_tick());
        settle(&mut state);
        assert!(state.is_fully_hidden());

        state.pointer_entered();
        assert_eq!(state.phase(), DockPhase::Visible);
        settle(&mut state);
        assert_eq!(state.slide(), 0.0);
        state.leave_grace_elapsed();
        assert_eq!(state.phase(), DockPhase::AutoHidden);
        state.set_environment(false, false);
        assert_eq!(state.phase(), DockPhase::Visible);
    }

    #[test]
    fn auto_hide_and_always_visible_follow_their_contract() {
        let mut state = state(&["a"], &[], None);
        state.set_mode(VisibilityMode::AutoHide);
        assert_eq!(state.phase(), DockPhase::AutoHidden);
        state.pointer_entered();
        assert_eq!(state.phase(), DockPhase::Visible);
        state.leave_grace_elapsed();
        state.set_mode(VisibilityMode::AlwaysVisible);
        state.set_environment(false, true);
        assert_eq!(state.phase(), DockPhase::Visible);
        state.set_environment(true, true);
        assert_eq!(state.phase(), DockPhase::FullscreenHidden);
    }

    #[test]
    fn fullscreen_wins_over_the_pointer_and_closes_the_popover() {
        let mut state = state(&["a"], &[window(1, "a")], None);
        state.pointer_entered();
        state.set_hovered(Some(0));
        state.open_popover("a");
        state.set_environment(true, true);
        assert_eq!(state.phase(), DockPhase::FullscreenHidden);
        assert_eq!(state.popover(), None);
        assert_eq!(state.tooltip_index(), None);
        state.set_environment(false, false);
        assert_eq!(state.phase(), DockPhase::Visible);
    }

    #[test]
    fn an_open_popover_or_menu_keeps_the_dock_up() {
        let mut state = state(&["a"], &[window(1, "a")], None);
        state.set_environment(false, true);
        state.pointer_entered();
        state.open_popover("a");
        state.leave_grace_elapsed();
        assert_eq!(state.phase(), DockPhase::Visible);
        state.close_popover();
        assert_eq!(state.phase(), DockPhase::AutoHidden);
        state.set_menu_open(true);
        assert_eq!(state.phase(), DockPhase::Visible);
    }

    #[test]
    fn the_tray_can_hide_the_dock_in_every_mode() {
        let mut state = state(&["a"], &[], None);
        state.set_mode(VisibilityMode::AlwaysVisible);
        state.set_user_hidden(true);
        state.pointer_entered();
        assert_eq!(state.phase(), DockPhase::UserHidden);
        state.set_user_hidden(false);
        assert_eq!(state.phase(), DockPhase::Visible);
    }

    #[test]
    fn a_settled_dock_needs_no_ticks() {
        let mut state = state(&["a", "b"], &[], None);
        assert!(!state.needs_animation_tick());
        state.set_icon_targets(&[62.0, 50.0]);
        assert!(state.needs_animation_tick());
        settle(&mut state);
        assert_eq!(state.icon_sizes(), [62.0, 50.0]);
        state.reconcile(&[pin("b"), pin("a")], &[], None);
        assert_eq!(state.icon_sizes(), [50.0, 62.0], "springs follow their app");
    }
}
