//! Pinned and running app reconciliation, hover, drag, popover and visibility.

use crate::config::VisibilityMode;
use crate::core::animation::Spring1D;
use crate::core::drop_map::{gap_at, DropIntent};
use crate::core::events::{UiAction, WindowId};
use crate::core::genie::{self, BOUNCE};
use crate::dock_store::{app_key, is_aumid_key, same_key, PinnedApp};

/// Resting icon size in unscaled DIPs. Size springs work in this unit.
pub const ICON_REST: f32 = 44.0;
const SIZE_OMEGA: f32 = 26.0;
const SLIDE_OMEGA: f32 = 17.0;
/// Pointer travel, in DIPs, that turns a press into a drag.
const DRAG_THRESHOLD: f32 = 6.0;

/// What runs a window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Process {
    pub id: u32,
    pub exe_path: String,
    /// The family of the package that it belongs to.
    pub package: Option<String>,
    /// The window is an app of its own, which this program only shows: a browser with a
    /// web app.
    pub is_host: bool,
}

/// One taskbar-eligible window as reported by the window tracker.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunningWindow {
    pub id: WindowId,
    /// The app that it belongs to, as it would be pinned. Its ID groups the windows.
    pub app: PinnedApp,
    /// Tells apart the browser profiles that share one program.
    pub window_key: Option<String>,
    pub title: String,
    pub minimized: bool,
    pub process: Process,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemWindow {
    pub id: WindowId,
    pub title: String,
    pub minimized: bool,
    pub process: Process,
}

#[derive(Debug, Clone)]
pub struct DockItem {
    pub app: PinnedApp,
    pub pinned: bool,
    /// Most recently used window first.
    pub windows: Vec<ItemWindow>,
    pub focused: bool,
    size: Spring1D,
}

impl DockItem {
    pub fn key(&self) -> &str {
        &self.app.id
    }

    pub fn name(&self) -> &str {
        &self.app.display_name
    }
}

/// What the pointer can be on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockTarget {
    /// An index into `DockState::items`.
    App(usize),
    Launcher,
    /// The zones of the Mini Control & Status Island.
    Tray,
    Controls,
    Battery,
    Clock,
}

/// A `DockTarget` that survives changes of the row.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Anchor {
    App(String),
    Launcher,
    Tray,
    Controls,
    Battery,
    Clock,
}

/// What is open above the dock. There is never more than one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Popover {
    /// The live preview of the app with this key.
    Preview(String),
    ControlCenter,
    Calendar,
    /// All apps, and a field to search them.
    Launcher,
    /// The menu of the launcher.
    PowerMenu,
    /// The menu of the app with this key.
    AppMenu(String),
    /// What a second display shows.
    Project,
    /// The texts that were copied last.
    Clipboard,
    /// The windows that Alt+Tab goes through.
    Switcher,
    /// All open windows, and a field to find one.
    Overview,
}

impl Popover {
    /// A preview opens and closes with the pointer, all others with a click.
    pub fn is_preview(&self) -> bool {
        matches!(self, Self::Preview(_))
    }

    /// The button that belongs to it. Icons of apps are no buttons.
    fn button(&self) -> Option<DockTarget> {
        match self {
            Self::ControlCenter | Self::Project => Some(DockTarget::Controls),
            Self::Calendar => Some(DockTarget::Clock),
            Self::Launcher | Self::PowerMenu => Some(DockTarget::Launcher),
            Self::Preview(_)
            | Self::AppMenu(_)
            | Self::Clipboard
            | Self::Switcher
            | Self::Overview => None,
        }
    }

    /// Whether a dock that hides on its own comes back for it. Alt+Tab is over too soon.
    fn holds_dock(&self) -> bool {
        !matches!(self, Self::Switcher)
    }

    /// Whether it has the focus, and closes when it loses it.
    fn takes_focus(&self) -> bool {
        matches!(self, Self::Launcher | Self::Overview)
    }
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
    on: Anchor,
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
    hovered: Option<Anchor>,
    /// Measured width of the hovered label, in DIPs at scale 1.
    label_width: f32,
    /// Its button was clicked. The name would only cover what opens above it.
    label_done: bool,
    /// What the battery has instead of a name.
    battery_label: String,
    popover: Option<Popover>,
    /// The Control Center shows its page about the battery.
    shows_battery: bool,
    menu_open: bool,
    held: bool,
    press: Option<Press>,
    drop_slot: Option<usize>,
    /// Files from another app are held above the dock.
    holds_files: bool,
    /// The key of the app that would open them, and what its label says for as long.
    opens_with: Option<(String, String)>,
    /// The key of the app whose icon has just caught a window, and for how long it has
    /// bounced since then, in seconds.
    caught: Option<(String, f32)>,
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
            label_done: false,
            battery_label: String::new(),
            popover: None,
            shows_battery: false,
            menu_open: false,
            held: false,
            press: None,
            drop_slot: None,
            holds_files: false,
            opens_with: None,
            caught: None,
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
        self.items.iter().position(|item| same_key(item.key(), key))
    }

    /// Which icon a window belongs to.
    pub fn owner_of(&self, window: WindowId) -> Option<usize> {
        let owns = |item: &DockItem| item.windows.iter().any(|own| own.id == window);
        self.items.iter().position(owns)
    }

    /// A window has arrived in its icon, which bounces.
    pub fn catch(&mut self, window: WindowId) {
        let index = self.owner_of(window);
        self.caught = index.map(|index| (self.items[index].key().to_owned(), 0.0));
    }

    /// How large an icon is because of what it has caught, compared with its usual size.
    pub fn bounce(&self, item: &DockItem) -> f32 {
        match &self.caught {
            Some((key, age)) if same_key(key, item.key()) => genie::bounce(age / BOUNCE),
            _ => 1.0,
        }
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
                .find(|item| same_key(item.key(), key))
                .map_or(Spring1D::new(ICON_REST, SIZE_OMEGA, 0.05), |item| item.size)
        };

        let mut items: Vec<DockItem> = pinned
            .iter()
            .map(|app| DockItem {
                app: app.clone(),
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
            .filter_map(|item| loose().find(|w| same_key(&w.app.id, item.key())));
        for window in known.chain(loose()) {
            let running = &items[pinned.len()..];
            if !running.iter().any(|i| same_key(i.key(), &window.app.id)) {
                items.push(DockItem {
                    app: window.app.clone(),
                    pinned: false,
                    windows: Vec::new(),
                    focused: false,
                    size: size_of(&window.app.id),
                });
            }
        }
        for (window, pin) in windows.iter().zip(&owners) {
            let item = match pin {
                Some(index) => items.get_mut(*index),
                None => items[pinned.len()..]
                    .iter_mut()
                    .find(|i| same_key(i.key(), &window.app.id)),
            };
            if let Some(item) = item {
                item.focused |= foreground == Some(window.id);
                item.windows.push(ItemWindow {
                    id: window.id,
                    title: window.title.clone(),
                    minimized: window.minimized,
                    process: window.process.clone(),
                });
            }
        }
        self.items = items;

        if self.hovered().is_none() {
            self.hovered = None;
        }
        if self.popover().is_some_and(|open| !self.is_possible(open)) {
            self.popover = None;
        }
        if let Some(press) = &self.press {
            if self.find(&press.on).is_none() {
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

    fn anchor(&self, target: DockTarget) -> Option<Anchor> {
        Some(match target {
            DockTarget::App(index) => Anchor::App(self.items.get(index)?.app.id.clone()),
            DockTarget::Launcher => Anchor::Launcher,
            DockTarget::Tray => Anchor::Tray,
            DockTarget::Controls => Anchor::Controls,
            DockTarget::Battery => Anchor::Battery,
            DockTarget::Clock => Anchor::Clock,
        })
    }

    fn find(&self, anchor: &Anchor) -> Option<DockTarget> {
        Some(match anchor {
            Anchor::App(key) => DockTarget::App(self.index_of(key)?),
            Anchor::Launcher => DockTarget::Launcher,
            Anchor::Tray => DockTarget::Tray,
            Anchor::Controls => DockTarget::Controls,
            Anchor::Battery => DockTarget::Battery,
            Anchor::Clock => DockTarget::Clock,
        })
    }

    pub fn hovered(&self) -> Option<DockTarget> {
        self.hovered.as_ref().and_then(|anchor| self.find(anchor))
    }

    /// Returns whether something else is hovered now.
    pub fn set_hovered(&mut self, target: Option<DockTarget>) -> bool {
        let anchor = target.and_then(|target| self.anchor(target));
        if anchor == self.hovered {
            return false;
        }
        self.hovered = anchor;
        self.label_width = 0.0;
        self.label_done = false;
        true
    }

    /// The name shown above a target, or what it would do with the files that are held
    /// above it.
    pub fn label(&self, target: DockTarget) -> &str {
        if let (Some((_, label)), DockTarget::App(index)) = (&self.opens_with, target) {
            if self.opens_with() == Some(index) {
                return label;
            }
        }
        match target {
            DockTarget::App(index) => self.items.get(index).map_or("", DockItem::name),
            DockTarget::Launcher => "Launcher",
            DockTarget::Tray => "Hidden Icons",
            DockTarget::Controls => "Control Center",
            DockTarget::Battery => &self.battery_label,
            DockTarget::Clock => "Calendar",
        }
    }

    /// Returns whether it is another one.
    pub fn set_battery_label(&mut self, label: String) -> bool {
        let is_new = label != self.battery_label;
        self.battery_label = label;
        is_new
    }

    pub fn label_width(&self) -> f32 {
        self.label_width
    }

    pub fn set_label_width(&mut self, width: f32) {
        self.label_width = width;
    }

    /// The label has said enough, until the pointer comes to something else. It would be in
    /// the way of what is shown now.
    pub fn end_label(&mut self) {
        self.label_done = true;
    }

    /// What a label is about: the app that would open the files that are held above the
    /// dock, or else what the pointer is on.
    pub fn named(&self) -> Option<DockTarget> {
        if self.holds_files {
            self.opens_with().map(DockTarget::App)
        } else {
            self.hovered().filter(|_| !self.label_done)
        }
    }

    /// The target whose name is shown. An open popover speaks for itself.
    pub fn tooltip(&self) -> Option<DockTarget> {
        let is_covered = self.popover.is_some() || self.menu_open;
        if self.phase() != DockPhase::Visible || is_covered {
            return None;
        }
        self.named()
    }

    pub fn click_action(&self, index: usize) -> Option<UiAction> {
        let item = self.items.get(index)?;
        Some(match item.windows.as_slice() {
            [] => UiAction::Launch(item.app.clone()),
            [only] => UiAction::ToggleWindow(only.id),
            _ => UiAction::OpenPreview(item.app.id.clone()),
        })
    }

    /// What a click with the wheel does: it opens another window of an app, whether it runs
    /// already or not.
    pub fn middle_click_action(&self, target: DockTarget) -> Option<UiAction> {
        match target {
            DockTarget::App(index) => {
                let app = &self.items.get(index)?.app;
                app.can_start().then(|| UiAction::Launch(app.clone()))
            }
            DockTarget::Controls => Some(UiAction::ToggleMute),
            DockTarget::Launcher | DockTarget::Tray | DockTarget::Battery | DockTarget::Clock => {
                None
            }
        }
    }

    /// The menu that a right click on a target opens.
    pub fn menu_of(&self, target: DockTarget) -> Option<Popover> {
        match target {
            DockTarget::App(index) => {
                let item = self.items.get(index)?;
                Some(Popover::AppMenu(item.app.id.clone()))
            }
            DockTarget::Launcher => Some(Popover::PowerMenu),
            DockTarget::Tray | DockTarget::Controls | DockTarget::Battery | DockTarget::Clock => {
                None
            }
        }
    }

    pub fn press(&mut self, target: DockTarget, x: f32) {
        self.press = self.anchor(target).map(|on| Press {
            on,
            start_x: x,
            x,
            moved: false,
        });
        self.drop_slot = None;
        self.end_label();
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
        // Only apps can be dragged. The other targets are buttons.
        let far = (x - press.start_x).abs() >= DRAG_THRESHOLD;
        press.moved |= far && matches!(press.on, Anchor::App(_));
        if self.dragging().is_none() {
            return false;
        }
        self.popover = None;
        self.drop_slot = Some(self.slot_at(x, rest_centers));
        self.sync_slide();
        true
    }

    /// Ends a press above `over`: a click, a reorder, or nothing.
    pub fn release(&mut self, over: Option<DockTarget>) -> Option<UiAction> {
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
            _ => match self.find(&press.on).filter(|on| over == Some(*on))? {
                DockTarget::App(index) => self.click_action(index),
                DockTarget::Launcher => Some(UiAction::Toggle(Popover::Launcher)),
                DockTarget::Tray => Some(UiAction::OpenTray),
                DockTarget::Controls => Some(UiAction::Toggle(Popover::ControlCenter)),
                DockTarget::Battery => Some(UiAction::ToggleBattery),
                DockTarget::Clock => Some(UiAction::Toggle(Popover::Calendar)),
            },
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
        let DockTarget::App(index) = self.find(&press.on)? else {
            return None;
        };
        self.items[index].pinned.then_some((index, press.x))
    }

    /// The gap, counted from the left, where a dragged icon would land.
    pub fn drop_slot(&self) -> Option<usize> {
        self.drop_slot
    }

    fn slot_at(&self, x: f32, rest_centers: &[f32]) -> usize {
        let pinned = rest_centers.iter().take(self.pinned_count());
        gap_at(x, pinned.copied())
    }

    /// Follows files from another app that are held above the dock. Returns whether a
    /// drop would do something else now.
    pub fn hold_files(&mut self, intent: Option<DropIntent>) -> bool {
        let app = match intent {
            Some(DropIntent::OpenWith(index)) => self.items.get(index),
            _ => None,
        };
        let opens_with = app.map(|app| (app.app.id.clone(), format!("Open with {}", app.name())));
        let slot = match intent {
            Some(DropIntent::Pin(slot)) => Some(slot),
            _ => None,
        };
        self.set_files(true, opens_with, slot)
    }

    /// The files were dropped, or went away again. Returns whether there were any.
    pub fn forget_files(&mut self) -> bool {
        self.set_files(false, None, None)
    }

    fn set_files(
        &mut self,
        holds_files: bool,
        opens_with: Option<(String, String)>,
        slot: Option<usize>,
    ) -> bool {
        let is_new = (self.holds_files, self.drop_slot) != (holds_files, slot)
            || self.opens_with != opens_with;
        (self.holds_files, self.drop_slot) = (holds_files, slot);
        self.opens_with = opens_with;
        self.sync_slide();
        is_new
    }

    /// The app that would open the files that are held above the dock.
    pub fn opens_with(&self) -> Option<usize> {
        let (key, _) = self.opens_with.as_ref()?;
        self.index_of(key)
    }

    pub fn popover(&self) -> Option<&Popover> {
        self.popover.as_ref()
    }

    /// The button that belongs to what is open. It is lit for as long.
    pub fn opener(&self) -> Option<DockTarget> {
        match self.popover.as_ref()?.button()? {
            DockTarget::Controls if self.shows_battery => Some(DockTarget::Battery),
            button => Some(button),
        }
    }

    /// Whether the Control Center shows its page about the battery, which has a button of
    /// its own on the dock. Returns whether that is new.
    pub fn set_shows_battery(&mut self, shows_battery: bool) -> bool {
        std::mem::replace(&mut self.shows_battery, shows_battery) != shows_battery
    }

    /// Key of the app whose live preview is open.
    pub fn preview(&self) -> Option<&str> {
        match &self.popover {
            Some(Popover::Preview(key)) => Some(key),
            _ => None,
        }
    }

    fn is_possible(&self, popover: &Popover) -> bool {
        match popover {
            Popover::Preview(key) => self.has_windows(key),
            Popover::AppMenu(key) => self.index_of(key).is_some(),
            Popover::ControlCenter
            | Popover::Calendar
            | Popover::Launcher
            | Popover::PowerMenu
            | Popover::Project
            | Popover::Clipboard
            | Popover::Switcher
            | Popover::Overview => true,
        }
    }

    /// Opens something above the dock, instead of what was there. Returns `false`
    /// without the dock, or without the app that it is about.
    pub fn open(&mut self, popover: Popover) -> bool {
        if self.phase() != DockPhase::Visible || !self.is_possible(&popover) {
            return false;
        }
        self.popover = Some(popover);
        self.sync_slide();
        true
    }

    /// Like `open`, but without a pointer on the dock. One that hides on its own
    /// comes back for as long as the popover is open.
    pub fn summon(&mut self, popover: Popover) -> bool {
        let was_engaged = std::mem::replace(&mut self.engaged, true);
        let is_open = self.open(popover);
        self.engaged = was_engaged;
        self.sync_slide();
        is_open
    }

    /// Whether something can open above the dock at all: not over a game or a film, and
    /// not while the user wants no dock.
    pub fn can_summon(&self) -> bool {
        !self.fullscreen && !self.user_hidden
    }

    /// Whether a press on `target` closes what is open. Its own button closes it
    /// as well, but only when the click ends.
    pub fn is_dismissed_by(&self, target: Option<DockTarget>) -> bool {
        match &self.popover {
            None | Some(Popover::Preview(_)) => false,
            Some(Popover::ControlCenter) => {
                !matches!(target, Some(DockTarget::Controls | DockTarget::Battery))
            }
            Some(Popover::Calendar) => target != Some(DockTarget::Clock),
            Some(Popover::Launcher) => target != Some(DockTarget::Launcher),
            Some(
                Popover::PowerMenu
                | Popover::AppMenu(_)
                | Popover::Project
                | Popover::Clipboard
                | Popover::Switcher
                | Popover::Overview,
            ) => true,
        }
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
    /// outside click. What has the focus closes when it loses it.
    pub fn raw_input_should_be_active(&self) -> bool {
        let popover = self.popover.as_ref();
        popover.is_some_and(|open| !open.takes_focus()) || self.menu_open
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
        self.forget_files();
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

    /// Keeps the dock up while the settings are in front, whatever the pointer does.
    pub fn set_held(&mut self, held: bool) {
        self.held = held;
        self.sync_slide();
    }

    pub fn is_held(&self) -> bool {
        self.held
    }

    pub fn is_engaged(&self) -> bool {
        self.engaged
            || self.held
            || self.popover.as_ref().is_some_and(Popover::holds_dock)
            || self.menu_open
            || self.holds_files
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
        !self.slide.is_settled()
            || self.items.iter().any(|item| !item.size.is_settled())
            || self.caught.is_some()
    }

    pub fn tick(&mut self, dt: f32) {
        self.slide.tick(dt);
        if let Some((_, age)) = &mut self.caught {
            *age += dt;
        }
        self.caught.take_if(|(_, age)| *age >= BOUNCE);
        for item in &mut self.items {
            item.size.tick(dt);
        }
    }
}

/// The pin that a window belongs to, by the most specific match: the window's
/// own AppUserModelID, then the program, then the target of a shortcut.
///
/// A web app is no window of its browser: it only belongs to a pin of its own.
fn owning_pin(pinned: &[PinnedApp], window: &RunningWindow) -> Option<usize> {
    let find = |matches: &dyn Fn(&PinnedApp) -> bool| pinned.iter().position(matches);
    let window_key = window.window_key.as_deref();
    let own = find(&|pin| window_key.is_some_and(|key| same_key(&pin.id, key)))
        .or_else(|| find(&|pin| same_key(&pin.id, &window.app.id)));
    if own.is_some() || window.process.is_host {
        return own;
    }
    find(&|pin| {
        // Two different IDs are two different profiles.
        let conflict = window_key.is_some() && is_aumid_key(&pin.id);
        pin.launch_path.is_some()
            && !conflict
            && same_key(&app_key(&pin.exe_path, None), &window.app.id)
    })
}

#[cfg(test)]
mod tests {
    use super::DockTarget::{App, Battery, Clock, Controls, Launcher, Tray};
    use super::*;

    fn pin(key: &str) -> PinnedApp {
        PinnedApp {
            id: key.into(),
            exe_path: format!("C:\\{key}.exe"),
            display_name: key.to_uppercase(),
            ..PinnedApp::default()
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
            app: pin(key),
            window_key: None,
            title: format!("{key} window {id}"),
            minimized: false,
            process: Process::default(),
        }
    }

    fn state(pinned: &[&str], windows: &[RunningWindow], fg: Option<WindowId>) -> DockState {
        let mut state = DockState::new(VisibilityMode::DodgeActive);
        let pins: Vec<_> = pinned.iter().map(|k| pin(k)).collect();
        state.reconcile(&pins, windows, fg);
        state
    }

    fn keys(state: &DockState) -> Vec<&str> {
        state.items().iter().map(DockItem::key).collect()
    }

    fn settle(state: &mut DockState) {
        for _ in 0..240 {
            state.tick(1.0 / 60.0);
        }
        assert!(!state.needs_animation_tick(), "never settled");
    }

    fn preview(key: &str) -> Popover {
        Popover::Preview(key.into())
    }

    const CENTERS: [f32; 4] = [22.0, 74.0, 126.0, 178.0];

    #[test]
    fn an_icon_bounces_only_after_it_has_caught_a_window() {
        let windows = [window(1, "a"), window(2, "a"), window(3, "c")];
        let mut state = state(&["a", "b"], &windows, Some(1));
        settle(&mut state);
        assert_eq!(state.owner_of(2), Some(0));
        assert_eq!(state.owner_of(3), Some(2));
        assert_eq!(state.owner_of(9), None);

        state.catch(2);
        assert!(state.needs_animation_tick());
        let mut largest = 1.0f32;
        let mut time = 0.0;
        while state.needs_animation_tick() {
            state.tick(1.0 / 120.0);
            time += 1.0 / 120.0;
            largest = largest.max(state.bounce(&state.items()[0]));
            assert_eq!(state.bounce(&state.items()[1]), 1.0);
            assert_eq!(state.bounce(&state.items()[2]), 1.0);
            assert!(time < 1.0, "it never rests");
        }
        assert!(largest > 1.05 && largest < 1.15, "{largest}");
        assert!((0.11..=0.15).contains(&time), "{time}");
        assert_eq!(state.bounce(&state.items()[0]), 1.0);

        // The window was closed on its way.
        state.catch(9);
        assert!(!state.needs_animation_tick());
    }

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
            Some(UiAction::Launch(pins[0].clone()))
        );
        assert_eq!(pins[0].launch_target(), "C:\\links\\notes.lnk");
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

    /// A web app runs in the program of its browser, and is an app of its own nevertheless.
    #[test]
    fn a_web_app_is_never_swallowed_by_the_pin_of_its_browser() {
        let exe = "C:\\browser.exe";
        let web = |id: WindowId, key: &str| RunningWindow {
            process: Process {
                exe_path: exe.into(),
                is_host: true,
                ..Process::default()
            },
            ..window(id, key)
        };
        let (mail, store) = ("aumid:browser._crx_mail", "aumid:family!tiktok");
        let windows = [
            web(1, mail),
            browser(2, Some("aumid:browser.userdata.profile6")),
            web(3, store),
            browser(4, None),
        ];
        let ids = |state: &DockState| -> Vec<Vec<WindowId>> {
            let windows = |i: &DockItem| i.windows.iter().map(|w| w.id).collect();
            state.items().iter().map(windows).collect()
        };
        // However the browser was pinned: as a program, or with one of its shortcuts.
        for pinned in [pin("c:\\browser.exe"), shortcut("c:\\browser.lnk", exe)] {
            let mut state = DockState::new(VisibilityMode::AlwaysVisible);
            state.reconcile(std::slice::from_ref(&pinned), &windows, Some(1));
            assert_eq!(keys(&state), [&*pinned.id, mail, store]);
            assert_eq!(ids(&state), [vec![2, 4], vec![1], vec![3]]);
            assert!(!state.items()[0].focused, "the web app is in front");
            assert!(state.items()[1].focused);
            // With a pin of its own, there is no second icon.
            let own = shortcut(mail, "C:\\browser_proxy.exe");
            state.reconcile(&[pinned.clone(), own], &windows, Some(1));
            assert_eq!(keys(&state), [&*pinned.id, mail, store]);
            assert_eq!(state.pinned_count(), 2);
            assert_eq!(ids(&state), [vec![2, 4], vec![1], vec![3]]);
        }
        // Even if it had the same key as the program.
        let odd = web(5, "c:\\browser.exe");
        assert_eq!(owning_pin(&[shortcut("b", exe)], &odd), None);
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
    fn a_middle_click_opens_another_window_and_mutes_on_the_island() {
        let unknown = RunningWindow {
            app: PinnedApp {
                id: "aumid:private".into(),
                ..PinnedApp::default()
            },
            ..window(9, "x")
        };
        let windows = [window(1, "b"), window(2, "b"), unknown];
        let state = state(&["a", "b"], &windows, None);
        for (index, name) in [(0, "a"), (1, "b")] {
            let action = state.middle_click_action(App(index));
            assert_eq!(action, Some(UiAction::Launch(pin(name))), "never a preview");
        }
        assert_eq!(
            state.middle_click_action(App(2)),
            None,
            "nobody can open it"
        );
        assert_eq!(state.middle_click_action(App(7)), None);
        assert_eq!(
            state.middle_click_action(Controls),
            Some(UiAction::ToggleMute)
        );
        for other in [Launcher, Tray, Battery, Clock] {
            assert_eq!(state.middle_click_action(other), None);
        }
    }

    #[test]
    fn click_actions_follow_the_window_count() {
        let state = state(
            &["a", "b"],
            &[window(1, "b"), window(2, "c"), window(3, "c")],
            None,
        );
        assert_eq!(state.click_action(0), Some(UiAction::Launch(pin("a"))));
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
        assert!(state.set_hovered(Some(App(2))));
        assert!(!state.set_hovered(Some(App(2))));
        assert_eq!(state.tooltip(), Some(App(2)));
        state.reconcile(&[pin("a")], &[window(2, "c")], None);
        assert_eq!(state.hovered(), Some(App(1)));
        state.reconcile(&[pin("a")], &[], None);
        assert_eq!(state.hovered(), None);
        // The buttons are always there.
        for target in [Launcher, Tray, Controls, Battery, Clock] {
            assert!(state.set_hovered(Some(target)));
            state.reconcile(&[], &[], None);
            assert_eq!(state.hovered(), Some(target));
            assert_eq!(state.tooltip(), Some(target));
        }
    }

    /// The hidden tray icons, for example, appear where the name was.
    #[test]
    fn a_click_hides_the_name_until_the_pointer_goes_elsewhere() {
        let mut state = state(&["a"], &[], None);
        for (target, next) in [(Tray, Controls), (App(0), Tray)] {
            state.set_hovered(Some(target));
            assert_eq!(state.tooltip(), Some(target));
            state.press(target, 10.0);
            assert_eq!(state.tooltip(), None);
            state.release(Some(target));
            assert_eq!(state.tooltip(), None);
            assert!(!state.set_hovered(Some(target)), "still there");
            assert_eq!(state.tooltip(), None);
            state.set_hovered(Some(next));
            assert_eq!(state.tooltip(), Some(next));
            state.set_hovered(Some(target));
            assert_eq!(state.tooltip(), Some(target));
            // The pill with the volume needs its place as well.
            state.end_label();
            assert_eq!(state.tooltip(), None);
        }
    }

    #[test]
    fn labels_name_what_is_hovered() {
        let state = state(&["a"], &[window(1, "b")], None);
        assert_eq!(state.label(App(0)), "A");
        assert_eq!(state.label(App(1)), "B");
        assert_eq!(state.label(App(7)), "");
        assert_eq!(state.label(Launcher), "Launcher");
        assert_eq!(state.label(Tray), "Hidden Icons");
        assert_eq!(state.label(Controls), "Control Center");
        assert_eq!(state.label(Clock), "Calendar");
    }

    #[test]
    fn the_label_of_the_battery_says_how_it_is() {
        let mut state = state(&["a"], &[], None);
        assert!(state.set_battery_label("84% \u{b7} Charging".into()));
        assert!(!state.set_battery_label("84% \u{b7} Charging".into()));
        assert_eq!(state.label(Battery), "84% \u{b7} Charging");
        assert_eq!(state.label(Controls), "Control Center");
    }

    /// The page about the battery has its own button on the dock.
    #[test]
    fn the_button_of_what_is_open_is_lit() {
        let mut state = state(&["a"], &[window(1, "a")], None);
        assert_eq!(state.opener(), None);
        for (popover, button) in [
            (preview("a"), None),
            (Popover::Calendar, Some(Clock)),
            (Popover::PowerMenu, Some(Launcher)),
            (Popover::ControlCenter, Some(Controls)),
        ] {
            state.open(popover);
            assert_eq!(state.opener(), button);
        }
        assert!(state.set_shows_battery(true));
        assert!(!state.set_shows_battery(true), "that is not new");
        assert_eq!(state.opener(), Some(Battery));
        state.open(Popover::Calendar);
        assert_eq!(state.opener(), Some(Clock));
        state.open(Popover::ControlCenter);
        assert!(state.set_shows_battery(false));
        assert_eq!(state.opener(), Some(Controls));
        state.close_popover();
        assert_eq!(state.opener(), None);
    }

    #[test]
    fn the_preview_needs_windows_and_replaces_the_tooltip() {
        let mut state = state(&["a"], &[window(1, "b")], None);
        assert!(!state.open(preview("a")));
        assert!(!state.raw_input_should_be_active());
        state.set_hovered(Some(App(1)));
        assert!(state.open(preview("b")));
        assert_eq!(state.tooltip(), None);
        assert!(state.raw_input_should_be_active());
        state.reconcile(&[pin("a")], &[], None);
        assert_eq!(state.popover(), None);
        assert!(!state.raw_input_should_be_active());
    }

    #[test]
    fn only_one_popover_is_open_at_a_time() {
        let mut state = state(&[], &[window(1, "a"), window(2, "b")], None);
        assert!(state.open(preview("a")));
        assert_eq!(state.preview(), Some("a"));
        assert!(state.open(Popover::ControlCenter));
        assert_eq!(state.popover(), Some(&Popover::ControlCenter));
        assert_eq!(state.preview(), None);
        for next in [
            preview("b"),
            Popover::Calendar,
            Popover::Launcher,
            Popover::PowerMenu,
            Popover::AppMenu("a".into()),
            Popover::Project,
            Popover::Clipboard,
            Popover::Switcher,
            Popover::Overview,
        ] {
            assert!(state.open(next.clone()));
            assert_eq!(state.popover(), Some(&next));
        }
        assert!(state.close_popover());
        assert!(!state.close_popover());
        assert_eq!(state.popover(), None);
    }

    #[test]
    fn what_was_opened_by_a_click_holds_the_dock_up_until_it_closes() {
        for (popover, button) in [
            (Popover::ControlCenter, Controls),
            (Popover::Calendar, Clock),
            (Popover::Launcher, Launcher),
            (Popover::PowerMenu, Launcher),
            (Popover::AppMenu("a".into()), App(0)),
            (Popover::Project, Controls),
            (Popover::Clipboard, App(0)), // It has no button at all.
            (Popover::Overview, App(0)),
        ] {
            let mut state = state(&["a"], &[], None);
            state.set_environment(false, true);
            assert!(!state.open(popover.clone()), "the dock is hidden");
            state.pointer_entered();
            state.set_hovered(Some(button));
            assert!(state.open(popover.clone()));
            assert!(state.is_engaged());
            // Windows tells these two when the user clicks somewhere else.
            let takes_focus = [Popover::Launcher, Popover::Overview].contains(&popover);
            assert_eq!(state.raw_input_should_be_active(), !takes_focus);
            assert_eq!(state.tooltip(), None);
            state.reconcile(&[pin("a")], &[], None);
            assert_eq!(state.popover(), Some(&popover), "needs no window");
            state.leave_grace_elapsed();
            assert_eq!(state.phase(), DockPhase::Visible);
            state.close_popover();
            assert_eq!(state.phase(), DockPhase::AutoHidden);
            assert!(!state.raw_input_should_be_active());
            // Fullscreen and the tray close it as well.
            for hide in [
                (|state| state.set_environment(true, false)) as fn(&mut DockState),
                |state| state.set_user_hidden(true),
            ] {
                state.set_environment(false, false);
                assert!(state.open(popover.clone()));
                hide(&mut state);
                assert_eq!(state.popover(), None);
            }
        }
    }

    #[test]
    fn a_right_click_opens_the_menu_of_an_app_or_of_the_launcher() {
        let state = state(&["a"], &[window(1, "b")], None);
        assert_eq!(state.menu_of(Launcher), Some(Popover::PowerMenu));
        assert_eq!(state.menu_of(App(0)), Some(Popover::AppMenu("a".into())));
        assert_eq!(state.menu_of(App(1)), Some(Popover::AppMenu("b".into())));
        for target in [Tray, Controls, Battery, Clock, App(2)] {
            assert_eq!(state.menu_of(target), None);
        }
    }

    #[test]
    fn a_menu_closes_together_with_its_app() {
        let mut state = state(&["a"], &[window(1, "b")], None);
        assert!(!state.open(Popover::AppMenu("c".into())));
        assert!(state.open(Popover::AppMenu("b".into())));
        state.reconcile(&[pin("a")], &[window(1, "b"), window(2, "b")], None);
        assert_eq!(state.popover(), Some(&Popover::AppMenu("b".into())));
        state.reconcile(&[pin("a")], &[], None);
        assert_eq!(state.popover(), None);
    }

    /// Pressing the button of an open popover closes it, but only when the click
    /// ends there. A press anywhere else on the dock closes it at once.
    #[test]
    fn a_press_closes_what_belongs_to_another_button() {
        let all = [App(0), Launcher, Tray, Controls, Battery, Clock];
        for (popover, buttons) in [
            // The battery leads to one of its pages.
            (Popover::ControlCenter, &[Controls, Battery] as &[_]),
            (Popover::Calendar, &[Clock]),
            (Popover::Launcher, &[Launcher]),
            // A left click on their icon means something else.
            (Popover::PowerMenu, &[]),
            (Popover::AppMenu("a".into()), &[]),
            (Popover::Project, &[]),
            (Popover::Clipboard, &[]),
            (Popover::Switcher, &[]),
            (Popover::Overview, &[]),
        ] {
            let mut state = state(&["a"], &[window(1, "a")], None);
            assert!(state.open(popover));
            for target in all.map(Some).into_iter().chain([None]) {
                let stays = target.is_some_and(|target| buttons.contains(&target));
                assert_eq!(state.is_dismissed_by(target), !stays, "{target:?}");
            }
        }
        // A preview belongs to the pointer, which decides about it.
        let mut state = state(&["a"], &[window(1, "a")], None);
        assert!(!state.is_dismissed_by(None), "nothing is open");
        assert!(state.open(preview("a")));
        assert!(!all
            .into_iter()
            .any(|target| state.is_dismissed_by(Some(target))));
    }

    /// There is no pointer on the dock that could hold it up.
    #[test]
    fn a_hotkey_brings_back_a_dock_that_hides_on_its_own() {
        let mut state = state(&["a"], &[], None);
        state.set_mode(VisibilityMode::AutoHide);
        settle(&mut state);
        assert!(state.summon(Popover::PowerMenu));
        assert_eq!(state.phase(), DockPhase::Visible);
        settle(&mut state);
        assert_eq!(state.slide(), 0.0);
        state.close_popover();
        assert_eq!(state.phase(), DockPhase::AutoHidden);
        // But not a dock that is hidden for a reason.
        for hide in [
            (|state| state.set_environment(true, false)) as fn(&mut DockState),
            |state| state.set_user_hidden(true),
        ] {
            hide(&mut state);
            assert!(!state.summon(Popover::PowerMenu));
            assert_eq!(state.popover(), None);
            assert_ne!(state.phase(), DockPhase::Visible);
            state.set_environment(false, false);
        }
        state.set_user_hidden(false);
        assert_eq!(state.phase(), DockPhase::AutoHidden, "it hides again");
    }

    /// It is over before a hidden dock has come up.
    #[test]
    fn alt_and_tab_leave_a_hidden_dock_where_it_is() {
        let mut state = state(&["a"], &[window(1, "a")], None);
        state.set_mode(VisibilityMode::AutoHide);
        settle(&mut state);
        assert!(state.summon(Popover::Switcher));
        assert_eq!(state.popover(), Some(&Popover::Switcher));
        assert_eq!(state.phase(), DockPhase::AutoHidden);
        assert!(!state.needs_animation_tick() && state.is_fully_hidden());
        // A click beside it closes it.
        assert!(state.raw_input_should_be_active());
        state.reconcile(&[pin("a")], &[], None);
        assert_eq!(state.popover(), Some(&Popover::Switcher));
        assert!(state.close_popover());
        assert!(state.summon(Popover::Overview));
        assert_eq!(state.phase(), DockPhase::Visible);
        state.set_environment(true, false);
        assert!(!state.summon(Popover::Switcher), "Windows has its own");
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
        state.press(App(1), 74.0);
        assert!(!state.drag_to(77.0, &CENTERS));
        let action = state.release(Some(App(1)));
        assert!(matches!(action, Some(UiAction::Launch(_))));
        assert_eq!(state.release(Some(App(1))), None);
    }

    #[test]
    fn a_click_ends_where_it_began() {
        let mut state = state(&["a", "b"], &[], None);
        for (target, action) in [
            (Launcher, UiAction::Toggle(Popover::Launcher)),
            (Tray, UiAction::OpenTray),
            (Controls, UiAction::Toggle(Popover::ControlCenter)),
            (Battery, UiAction::ToggleBattery),
            (Clock, UiAction::Toggle(Popover::Calendar)),
        ] {
            state.press(target, 10.0);
            assert_eq!(state.release(Some(target)), Some(action));
            // A button is large, and a long way across it is no drag.
            state.press(target, 10.0);
            assert!(!state.drag_to(40.0, &CENTERS[..2]));
            assert_eq!(state.dragging(), None);
            assert!(state.release(Some(target)).is_some());
            for elsewhere in [None, Some(App(0))] {
                state.press(target, 10.0);
                assert_eq!(state.release(elsewhere), None);
            }
        }
        state.press(App(0), 22.0);
        assert_eq!(state.release(Some(App(1))), None);
        state.press(App(0), 22.0);
        assert_eq!(state.release(None), None, "beside the dock");
    }

    #[test]
    fn dragging_a_pinned_icon_reorders_it() {
        let mut state = state(&["a", "b", "c", "d"], &[], None);
        state.press(App(0), 22.0);
        assert!(state.drag_to(130.0, &CENTERS));
        assert_eq!(state.dragging(), Some((0, 130.0)));
        assert_eq!(state.drop_slot(), Some(3));
        let action = state.release(Some(App(2)));
        assert_eq!(action, Some(UiAction::Reorder { from: 0, to: 2 }));
        assert_eq!(state.drop_slot(), None);

        // Beside the dock counts as well: the drop slot was visible.
        state.press(App(3), 178.0);
        state.drag_to(-50.0, &CENTERS);
        let action = state.release(None);
        assert_eq!(action, Some(UiAction::Reorder { from: 3, to: 0 }));

        state.press(App(1), 74.0);
        state.drag_to(90.0, &CENTERS);
        assert_eq!(state.release(Some(App(1))), None, "dropped where it was");
    }

    #[test]
    fn unpinned_icons_and_cancelled_drags_do_not_reorder() {
        let mut state = state(&["a"], &[window(1, "b")], None);
        state.press(App(1), 74.0);
        assert!(!state.drag_to(0.0, &CENTERS[..2]));
        let action = state.release(Some(App(1)));
        assert_eq!(action, None, "a long swipe is not a click");
        state.press(App(0), 22.0);
        state.cancel_drag();
        assert_eq!(state.release(Some(App(0))), None);
    }

    #[test]
    fn files_are_either_pinned_at_a_gap_or_opened_with_an_app() {
        let mut state = state(&["a", "b"], &[window(1, "c")], None);
        assert!(state.hold_files(Some(DropIntent::Pin(1))));
        assert_eq!((state.drop_slot(), state.opens_with()), (Some(1), None));
        assert_eq!(state.tooltip(), None);
        assert!(!state.hold_files(Some(DropIntent::Pin(1))), "nothing new");

        // An app that is only running opens files as well.
        assert!(state.hold_files(Some(DropIntent::OpenWith(2))));
        assert_eq!((state.drop_slot(), state.opens_with()), (None, Some(2)));
        assert_eq!(state.tooltip(), Some(App(2)));
        assert_eq!(state.label(App(2)), "Open with C");
        assert_eq!(state.label(App(0)), "A");
        assert!(!state.hold_files(Some(DropIntent::OpenWith(2))));

        assert!(state.hold_files(None), "a document above a gap");
        assert_eq!((state.drop_slot(), state.opens_with()), (None, None));
        state.hold_files(Some(DropIntent::OpenWith(0)));
        assert!(state.forget_files());
        assert_eq!((state.opens_with(), state.tooltip()), (None, None));
        assert_eq!(state.label(App(0)), "A");
        assert!(!state.forget_files());
    }

    #[test]
    fn the_app_that_would_open_the_files_stays_the_same_when_the_row_changes() {
        let mut state = state(&["a"], &[window(1, "b"), window(2, "c")], None);
        state.hold_files(Some(DropIntent::OpenWith(2)));
        state.reconcile(&[pin("a")], &[window(2, "c")], None);
        assert_eq!(state.opens_with(), Some(1));
        assert_eq!(state.label(App(1)), "Open with C");
        // It was closed, and nothing else takes the files instead.
        state.reconcile(&[pin("a")], &[], None);
        assert_eq!((state.opens_with(), state.tooltip()), (None, None));
        state.hold_files(Some(DropIntent::OpenWith(7)));
        assert_eq!(state.opens_with(), None);
    }

    #[test]
    fn files_say_what_they_do_whatever_was_under_the_pointer_before() {
        let mut state = state(&["a", "b"], &[], None);
        state.set_hovered(Some(App(0)));
        state.hold_files(None);
        assert_eq!(state.tooltip(), None, "a name would only be in the way");
        // The name of a button that was just clicked is hidden, but not this.
        state.press(App(1), 74.0);
        state.cancel_drag();
        state.hold_files(Some(DropIntent::OpenWith(1)));
        assert_eq!(state.tooltip(), Some(App(1)));
    }

    #[test]
    fn a_hidden_dock_comes_up_for_files_that_it_cannot_take_yet() {
        let mut state = state(&["a"], &[], None);
        state.set_mode(VisibilityMode::AutoHide);
        assert_eq!(state.phase(), DockPhase::AutoHidden);
        state.hold_files(None);
        assert_eq!(state.phase(), DockPhase::Visible);
        state.forget_files();
        assert_eq!(state.phase(), DockPhase::AutoHidden);
        // Nothing comes up above a film.
        state.hold_files(Some(DropIntent::OpenWith(0)));
        state.set_environment(true, false);
        assert_eq!(state.phase(), DockPhase::FullscreenHidden);
        assert_eq!(state.opens_with(), None);
    }

    #[test]
    fn only_programs_open_files() {
        let document = PinnedApp {
            exe_path: "C:\\links\\plan.lnk".into(),
            ..shortcut("plan", "")
        };
        let packaged = PinnedApp {
            exe_path: String::new(),
            aumid: Some("Family_x!App".into()),
            ..pin("store")
        };
        let mut state = DockState::new(VisibilityMode::AlwaysVisible);
        let profile = shortcut("profile", "C:\\Browser.EXE");
        let pins = [document, packaged, profile, pin("a")];
        state.reconcile(&pins, &[window(1, "b")], None);
        let opens: Vec<_> = state
            .items()
            .iter()
            .map(|item| item.app.is_program())
            .collect();
        assert_eq!(opens, [false, true, true, true, true]);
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
        state.set_hovered(Some(App(0)));
        state.open(preview("a"));
        state.set_environment(true, true);
        assert_eq!(state.phase(), DockPhase::FullscreenHidden);
        assert_eq!(state.popover(), None);
        assert_eq!(state.tooltip(), None);
        state.set_environment(false, false);
        assert_eq!(state.phase(), DockPhase::Visible);
    }

    /// The Windows key would do nothing at all otherwise.
    #[test]
    fn it_is_known_beforehand_whether_something_can_open() {
        for mode in [VisibilityMode::AlwaysVisible, VisibilityMode::AutoHide] {
            for (fullscreen, overlapped, hidden) in [
                (false, false, false),
                (false, true, false),
                (true, true, false),
                (false, false, true),
                (true, false, true),
            ] {
                let mut state = state(&["a"], &[], None);
                state.set_mode(mode);
                state.set_environment(fullscreen, overlapped);
                state.set_user_hidden(hidden);
                assert_eq!(state.can_summon(), !fullscreen && !hidden);
                let can_summon = state.can_summon();
                assert_eq!(state.summon(Popover::Launcher), can_summon);
            }
        }
    }

    #[test]
    fn an_open_popover_or_menu_keeps_the_dock_up() {
        let mut state = state(&["a"], &[window(1, "a")], None);
        state.set_environment(false, true);
        state.pointer_entered();
        state.open(preview("a"));
        state.leave_grace_elapsed();
        assert_eq!(state.phase(), DockPhase::Visible);
        state.close_popover();
        assert_eq!(state.phase(), DockPhase::AutoHidden);
        state.set_menu_open(true);
        assert_eq!(state.phase(), DockPhase::Visible);
    }

    /// Every change in the settings can be seen on the dock.
    #[test]
    fn the_settings_hold_the_dock_up() {
        for mode in [VisibilityMode::DodgeActive, VisibilityMode::AutoHide] {
            let mut state = state(&["a"], &[], None);
            state.set_mode(mode);
            state.set_environment(false, true);
            settle(&mut state);
            assert!(state.is_fully_hidden());
            state.set_held(true);
            settle(&mut state);
            assert_eq!(state.phase(), DockPhase::Visible);
            state.leave_grace_elapsed();
            assert_eq!(state.phase(), DockPhase::Visible);
            state.set_held(false);
            assert_eq!(state.phase(), DockPhase::AutoHidden);
            state.set_held(true);
            state.set_environment(true, true);
            assert_eq!(state.phase(), DockPhase::FullscreenHidden, "a film wins");
        }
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
