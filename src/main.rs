//! Entry point: process modes, startup and teardown order, and the app loop.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::cell::RefCell;
use std::collections::HashSet;
use std::fs::OpenOptions;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use windows::core::{w, Result};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE, WM_QUIT,
};

use rust_dock::config::{self, Config, WebSearch};
use rust_dock::core::app_actions::{self, AppAction};
use rust_dock::core::calendar::LocalTime;
use rust_dock::core::clipboard_state::{ClipId, ClipImage, ClipKind, ClipboardState};
use rust_dock::core::contrast::{surroundings, AutoInk, Film};
use rust_dock::core::control_state::{Change, ControlState, Volume, VolumeWheel};
use rust_dock::core::dock_state::{
    DockItem, DockPhase, DockState, DockTarget, Popover, RunningWindow, ICON_REST,
};
use rust_dock::core::drop_map::{DropIntent, DropMap};
use rust_dock::core::end_task::plan as end_plan;
use rust_dock::core::events::{
    AppEvent, Key, KeyPress, Shortcut, Surface, SwitchKey, TimerId, TrayCommand, UiAction, WinKey,
    WindowId,
};
use rust_dock::core::genie::{can_flow, Cue, Direction, Places};
use rust_dock::core::geometry::{RectF, RectPx};
use rust_dock::core::input_catalog::{self, Catalog};
use rust_dock::core::mixer_state::{MixerChange, MixerState};
use rust_dock::core::open_windows::{self, OpenWindow, Recent};
use rust_dock::core::osd::{Notice, Notices, Outcome};
use rust_dock::core::overview_state::OverviewState;
use rust_dock::core::power_state::{Battery, PowerState};
use rust_dock::core::settings_state::Tab;
use rust_dock::core::spectrum::{Ripple, Stage};
use rust_dock::core::switcher_state::{Moment, SwitcherState};
use rust_dock::core::system_catalog::{Action, SystemEntry, RUN_DIALOG};
use rust_dock::dock_store::{app_key, DockStore, PinnedApp};
use rust_dock::platform::anim_guard::{self, AnimationGuard};
use rust_dock::platform::audio_mixer::AudioMixer;
use rust_dock::platform::audio_wave::AudioWave;
use rust_dock::platform::backdrop::{Backdrop, Look, Seen};
use rust_dock::platform::bluetooth_devices::{self, BluetoothDevices, Devices};
use rust_dock::platform::clipboard;
use rust_dock::platform::clipboard_history::{self, ClipboardWatch};
use rust_dock::platform::clipboard_store::ClipboardStore;
use rust_dock::platform::clock;
use rust_dock::platform::display_project::DisplaySwitch;
use rust_dock::platform::drag_drop::{resolve_pin, DropRegistration};
use rust_dock::platform::end_task;
use rust_dock::platform::flyout;
use rust_dock::platform::fullscreen::{foreground_kind, probe_foreground, ForegroundKind};
use rust_dock::platform::hand_off::{self, HandOff, Press};
use rust_dock::platform::hotkeys::{self, KeyWatch, Shortcuts, Watched};
use rust_dock::platform::icons::{IconRequest, IconWorker};
use rust_dock::platform::launcher_index::{explorer_path, Installed, LauncherIndex};
use rust_dock::platform::local_files::{FileList, LocalFiles};
use rust_dock::platform::media::{Media, MediaCommand, MediaWatch};
use rust_dock::platform::open_with::open_with;
use rust_dock::platform::power::{self, PowerWatch};
use rust_dock::platform::power_vitals::{self, PowerVitals};
use rust_dock::platform::system_controls::{
    self, KeepAwake, SessionEnd, SystemControls, TrayAnchor,
};
use rust_dock::platform::taskbar::{self, TaskbarGuard};
use rust_dock::platform::tray::{self, TrayIcon, TrayMenuState};
use rust_dock::platform::wifi_scan::{self, Networks, Ssid, WifiScan};
use rust_dock::platform::win_key::{is_alt_held, KeyHook, Offer};
use rust_dock::platform::win_tracker::{self, WinEventHooks, WindowTracker};
use rust_dock::platform::window::{
    cursor_position, dock_canvas_rect, primary_monitor, EventQueue, MonitorInfo, OutsideClickWatch,
    OverlayWindow,
};
use rust_dock::platform::{
    trim_delay, trim_working_set, watchdog, window_id, worker, OleGuard, OwnedHandle, TRIM_SETTLE,
};
use rust_dock::ui::calendar_popover::{Button, CalendarPopover, ClockLook};
use rust_dock::ui::clipboard_popover::{self, ClipboardPopover};
use rust_dock::ui::clock_face::{DockClock, DockLook};
use rust_dock::ui::compositor::{is_device_lost, GlassSurface, IslandContent, Renderer, TextStyle};
use rust_dock::ui::control_center::{
    island_symbols, Command, Content, Control, ControlCenter, ControlView, ARTWORK_KEY,
};
use rust_dock::ui::dock_layout::{
    compute_dock_layout, popover_bottom, rest_centers, resting_bounds, wave as icon_sizes,
    DockFrame, DockLayoutSnapshot, IslandRoom,
};
use rust_dock::ui::eyedropper::Eyedropper;
use rust_dock::ui::genie_window::{GenieWindow, Journey};
use rust_dock::ui::glass_menu::{self, app_menu, power_menu, GlassMenu};
use rust_dock::ui::hud_osd::HudOsd;
use rust_dock::ui::launcher_popover::{self, LauncherPopover, Reaction, Subject};
use rust_dock::ui::overview_window::{self, OverviewWindow};
use rust_dock::ui::popover::{readable_scale, Placement, PopoverWindow, NUSA_ZONE_HEIGHT};
use rust_dock::ui::preview_popover::{PopoverHit, PreviewPopover};
use rust_dock::ui::project_popover::{self, ProjectPopover};
use rust_dock::ui::settings_window::{self, Sample, SettingsWindow};
use rust_dock::ui::shadow::{Depth, PaneShadow, Shade};
use rust_dock::ui::switcher_popover::{SwitcherPopover, Wish};
use rust_dock::ui::theme::{self, GlassStyle};
use rust_dock::ui::wave::{self, Room, Scene};
use rust_dock::ui::wave_window::WaveWindow;

const PREVIEW_INTENT_MS: u32 = 250;
/// Long enough to cross the gap between an icon and its preview.
const LEAVE_GRACE_MS: u32 = 350;
const REFRESH_DELAY_MS: u32 = 50;
const GEOMETRY_DELAY_MS: u32 = 80;
/// How long Alt is held before Alt+Tab shows its cards, and how often the dock looks whether
/// it still is.
const SWITCHER_MS: u32 = 70;
/// The settings are written when they have not changed for this long.
const SAVE_DELAY_MS: u32 = 300;
/// When to look at the light behind the glass after something has changed there: as soon
/// as it is quiet, after the animation of a window, and when an app that has just started
/// has painted something. Then nobody looks until the next change.
const LOOKS_MS: [u32; 3] = [150, 350, 900];
/// How long more messages may come in before their picture is drawn.
const LONGEST_BATCH: Duration = Duration::from_millis(8);
/// How often the dock is drawn again after its shadow has moved. Windows notices the new
/// holes of that window a moment later, and the glass above them would keep the old shadow.
const AFTER_SHADOW: u8 = 3;
/// Windows leaves this much space around the hidden tray icons, in DIPs.
const TRAY_MARGIN: f32 = 12.0;
/// Where Windows has everything about the battery, and its own switch for Energy Saver.
const POWER_SETTINGS: &str = "ms-settings:powersleep";

/// `None` when another instance is already running.
fn acquire_single_instance() -> Option<OwnedHandle> {
    // SAFETY: the last error is read right after the call that sets it.
    unsafe {
        let mutex =
            OwnedHandle(CreateMutexW(None, false, w!("Local\\RustDockSingleInstance")).ok()?);
        (GetLastError() != ERROR_ALREADY_EXISTS).then_some(mutex)
    }
}

fn init_logging(config: &Config) {
    let Some(dir) = config::data_dir().filter(|_| config.debug_log) else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("rust-dock.log"));
    if let Ok(file) = file {
        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .with_writer(Mutex::new(file))
            .try_init();
    }
}

fn main() {
    // The watchdog must stay tiny, so it branches off before any GUI setup.
    if let Some(command) = watchdog::parse_watchdog_args(std::env::args().skip(1)) {
        std::process::exit(watchdog::run_watchdog(command));
    }
    // SAFETY: called before any window exists.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    // Locals drop in reverse order: the app first, COM next, the mutex last.
    let Some(_instance_guard) = acquire_single_instance() else {
        return;
    };
    let config_path = config::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("config.toml");
    let config = Config::load(&config_path);
    init_logging(&config);

    // Release builds abort on panic, so `Drop` does not run.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        taskbar::restore_taskbar();
        anim_guard::restore_animation();
        flyout::repair();
        tracing::error!("{info}");
        default_hook(info);
    }));

    let result = OleGuard::new().and_then(|_ole_guard| {
        let mut app = App::new(config, config_path)?;
        app.run();
        Ok(())
    });
    if let Err(error) = result {
        tracing::error!(%error, "startup failed");
        std::process::exit(1);
    }
}

/// What is known for the pages of the Control Center. Each of them forgets it when it is
/// closed.
#[derive(Default)]
struct Found {
    /// By `App::wifi`.
    networks: wifi_scan::Report,
    /// By `App::bluetooth`.
    paired: bluetooth_devices::Report,
    /// By `App::mixer`, and what the user has changed since.
    sounds: MixerState,
}

/// Fields drop in declaration order: workers and COM registrations go first,
/// then GPU objects, then the windows they belong to, then the taskbar guard.
struct App {
    /// `None` without a Control Center.
    system: Option<SystemControls>,
    /// `None` until a Control Center with a media card is opened.
    media: Option<MediaWatch>,
    /// Only while its popover is open.
    displays: Option<DisplaySwitch>,
    /// Only while its page of the Control Center is open.
    wifi: Option<WifiScan>,
    /// The same after its page was closed, until it is known whether a new password
    /// works. Somebody has to take back a wrong one.
    joining: Option<WifiScan>,
    /// Only while the page with the paired devices is open.
    bluetooth: Option<BluetoothDevices>,
    /// The same for the page with the outputs and the apps.
    mixer: Option<AudioMixer>,
    /// Only while the page about the battery is open, or Windows has something to finish.
    vitals: Option<PowerVitals>,
    /// Only while its wave can be seen on the dock. See `Stage`.
    wave: Option<AudioWave>,
    /// Only while the ink follows the light behind the glass.
    backdrop: Option<Backdrop>,
    /// Only while the settings want a history of the clipboard.
    clipboard_watch: Option<ClipboardWatch>,
    /// The same for what was pinned there, which is on the disk.
    pins: Option<ClipboardStore>,
    /// Only while the user picks a color from the screen.
    eyedropper: Option<Eyedropper>,
    /// Only while the settings want the pill for the keys. Then Windows' own is hidden.
    flyout_guard: Option<flyout::Guard>,
    _power_watch: PowerWatch,
    launcher_index: LauncherIndex,
    /// From the first time that the launcher opens, if the settings allow it.
    local_files: Option<LocalFiles>,
    icon_worker: IconWorker,
    hooks: WinEventHooks,
    /// Where the drop target finds the apps on the dock.
    drop_map: Rc<RefCell<DropMap>>,
    _drop_target: DropRegistration,
    tray: TrayIcon,
    outside_clicks: OutsideClickWatch,
    keys: KeyWatch,
    shortcuts: Shortcuts,
    /// There is one only while the settings ask for it and nothing covers the screen.
    key_hook: Option<KeyHook>,
    /// The user wants the display to stay on.
    keep_awake: Option<KeepAwake>,
    /// `None` while they are closed: then nothing of them exists.
    settings: Option<SettingsWindow>,
    surface: GlassSurface,
    /// Has the glass of the dock while music bends it.
    wave_window: Option<WaveWindow>,
    shadow: Option<PaneShadow>,
    renderer: Renderer,
    preview: PreviewPopover,
    control_center: ControlCenter,
    calendar: CalendarPopover,
    menu: GlassMenu,
    /// What `menu` is about, if it is open above the launcher.
    item_menu: Option<Subject>,
    project: ProjectPopover,
    clipboard: ClipboardPopover,
    launcher: LauncherPopover,
    switcher: SwitcherPopover,
    overview: OverviewWindow,
    osd: HudOsd,
    /// A window flows into its icon, or out of it. Otherwise, there is nothing of that.
    genie: Option<GenieWindow>,
    /// The one before that, which was cut short and is empty now.
    past_genie: Option<GenieWindow>,
    window: OverlayWindow,
    animation_guard: AnimationGuard,
    taskbar_guard: Option<TaskbarGuard>,
    /// The taskbar came back while the user was using it.
    taskbar_in_use: bool,

    queue: Rc<EventQueue>,
    config: Config,
    /// What `config.toml` says, as far as is known.
    saved: Config,
    config_path: PathBuf,
    store: DockStore,
    tracker: WindowTracker,
    windows: Vec<RunningWindow>,
    foreground: Option<WindowId>,
    /// In which order they had the focus.
    recent: Recent,
    /// Where each of them was seen last.
    places: Places,
    /// When one of them was minimized last.
    last_minimized: Option<Instant>,
    /// The window that was in front when the open popover was asked for.
    behind_popover: Option<WindowId>,
    /// What is pressed for the user in that window, as soon as it can take it.
    hand_off: Option<HandOff>,
    state: DockState,
    controls: ControlState,
    volume_wheel: VolumeWheel,
    /// The battery, and what `vitals` has found.
    power: PowerState,
    /// Keeps the user's own thresholds of Energy Saver.
    saver_file: PathBuf,
    /// What was changed elsewhere, and is worth showing.
    notices: Notices,
    /// What was copied. Without a pin, it is here and nowhere else.
    copies: ClipboardState,
    /// The picture that the user wants to copy as soon as it was read from its file.
    awaited: Option<ClipId>,
    playing: Media,
    found: Found,
    /// The ink on the dock, on what is open above it, and on the pill for the keys. Each
    /// of them has something else behind its glass.
    ink: AutoInk,
    popover_ink: AutoInk,
    osd_ink: AutoInk,
    /// How many of `LOOKS_MS` are over since the last change.
    looks: usize,
    /// The dock was up at the end of the last batch of events.
    was_up: bool,
    /// Where the open popover was drawn last.
    popover_bounds: RectPx,
    /// What the music does to the glass, and whether it has to be shown.
    ripple: Ripple,
    wave_dirty: bool,
    wave_room: Room,
    last_wave: Instant,
    display_is_on: bool,
    /// Pictures of the dock that are left to draw, see `AFTER_SHADOW`.
    encores: u8,
    /// What the launcher index has found.
    installed: Installed,
    files: FileList,
    island: IslandContent,
    layout: DockLayoutSnapshot,
    monitor: MonitorInfo,
    frame: DockFrame,
    canvas: RectPx,
    /// Where the pointer is on the dock, in DIPs.
    pointer_x: Option<f32>,
    /// Size of the icon bitmaps, in pixels.
    icon_pixels: u32,
    requested_icons: HashSet<String>,
    /// Icons of another size. They are shown until the new ones arrive.
    outdated_icons: HashSet<String>,
    refresh_pending: bool,
    geometry_pending: bool,
    dirty: bool,
    popover_dirty: bool,
    settings_dirty: bool,
    loupe_dirty: bool,
    last_frame: Option<Instant>,
    trim_pending: bool,
    last_trim: Option<Instant>,
    /// A large popover was closed since the last trim.
    popover_closed: bool,
    /// When something was last drawn, in either window.
    last_draw: Instant,
    exiting: bool,
}

impl App {
    fn new(config: Config, config_path: PathBuf) -> Result<Self> {
        let queue = Rc::new(EventQueue::default());
        let monitor = primary_monitor();
        let taskbar_guard = config.hide_windows_taskbar.then(hide_taskbar).flatten();
        let mut renderer = Renderer::new()?;
        renderer.set_style(GlassStyle::of(&config));
        let mut power = PowerState::default();
        power.set_power(power::read());
        let room = island_room(&mut renderer, &config, &power, monitor.dpi_scale());
        let hidden = taskbar_guard.is_some();
        let (frame, canvas) = dock_place(&config, &monitor, hidden, room, false);

        let window = OverlayWindow::new(Surface::Dock, queue.clone())?;
        window.set_bounds(&canvas);
        let preview = PreviewPopover::new(queue.clone())?;
        let control_center = ControlCenter::new(queue.clone())?;
        let calendar = CalendarPopover::new(queue.clone())?;
        let menu = GlassMenu::new(queue.clone())?;
        let project = ProjectPopover::new(queue.clone())?;
        let clipboard = ClipboardPopover::new(queue.clone())?;
        let launcher = LauncherPopover::new(queue.clone())?;
        let switcher = SwitcherPopover::new(queue.clone())?;
        let overview = OverviewWindow::new(queue.clone())?;
        let osd = HudOsd::new(queue.clone())?;
        let mut surface = renderer.create_surface(window.hwnd())?;
        renderer.resize_surface(
            &mut surface,
            canvas.width() as u32,
            canvas.height() as u32,
            monitor.dpi,
        )?;
        let shadow = renderer
            .create_shadow(queue.clone())
            .map_err(|error| tracing::warn!(%error, "no dock shadow"))
            .ok();
        tray::enable_dark_menus();
        let tray = TrayIcon::new(queue.clone(), monitor.dpi)?;
        let drop_map = Rc::<RefCell<DropMap>>::default();
        let drop_target = DropRegistration::new(window.hwnd(), queue.clone(), drop_map.clone())?;
        let hooks = WinEventHooks::install(window.hwnd());
        let power_watch = PowerWatch::start(window.hwnd());
        let icon_worker = IconWorker::start(Some(window_id(window.hwnd())));
        let launcher_index = LauncherIndex::start(Some(window_id(window.hwnd())));

        let store = DockStore::load(config_path.with_file_name("dock.json"), first_run_pins());
        let controls = ControlState::default();
        let mut app = Self {
            system: None,
            media: None,
            displays: None,
            wifi: None,
            joining: None,
            bluetooth: None,
            flyout_guard: None,
            mixer: None,
            vitals: None,
            wave: None,
            backdrop: None,
            clipboard_watch: None,
            pins: None,
            eyedropper: None,
            _power_watch: power_watch,
            launcher_index,
            local_files: None,
            icon_worker,
            hooks,
            drop_map,
            _drop_target: drop_target,
            tray,
            outside_clicks: OutsideClickWatch::default(),
            keys: KeyWatch::default(),
            shortcuts: Shortcuts::default(),
            key_hook: None,
            keep_awake: None,
            settings: None,
            surface,
            wave_window: None,
            shadow,
            renderer,
            preview,
            control_center,
            calendar,
            menu,
            item_menu: None,
            project,
            clipboard,
            launcher,
            switcher,
            overview,
            osd,
            window,
            genie: None,
            past_genie: None,
            animation_guard: AnimationGuard::default(),
            taskbar_guard,
            taskbar_in_use: false,
            queue,
            state: DockState::new(config.visibility_mode),
            island: IslandContent {
                controls: island_symbols(controls.status()),
                power: power.power(),
                shows_percent: config.dock_battery_percent,
                clock: DockClock::default(),
            },
            controls,
            volume_wheel: VolumeWheel::default(),
            power,
            saver_file: config_path.with_file_name("energy-saver.toml"),
            notices: Notices::default(),
            copies: ClipboardState::default(),
            awaited: None,
            playing: Media::default(),
            found: Found::default(),
            ink: AutoInk::default(),
            popover_ink: AutoInk::default(),
            osd_ink: AutoInk::default(),
            looks: 0,
            was_up: false,
            popover_bounds: RectPx::default(),
            ripple: Ripple::default(),
            wave_dirty: false,
            wave_room: Room::default(),
            last_wave: Instant::now(),
            display_is_on: true,
            encores: 0,
            installed: Installed::default(),
            files: FileList::default(),
            saved: config.clone(),
            config,
            config_path,
            store,
            tracker: WindowTracker::default(),
            windows: Vec::new(),
            foreground: None,
            recent: Recent::default(),
            places: Places::default(),
            last_minimized: None,
            behind_popover: None,
            hand_off: None,
            layout: DockLayoutSnapshot::default(),
            icon_pixels: icon_pixels(&frame, &monitor),
            monitor,
            frame,
            canvas,
            pointer_x: None,
            requested_icons: HashSet::new(),
            outdated_icons: HashSet::new(),
            refresh_pending: false,
            geometry_pending: false,
            dirty: true,
            popover_dirty: false,
            settings_dirty: false,
            loupe_dirty: false,
            last_frame: None,
            trim_pending: false,
            last_trim: None,
            popover_closed: false,
            last_draw: Instant::now(),
            exiting: false,
        };
        app.sync_workers();
        app.sync_backdrop();
        app.sync_island();
        app.sync_clock();
        app.sync_shortcuts();
        app.settle_saver();
        app.refresh_windows(true);
        app.update_environment();
        app.sync_animation();
        app.raise();
        Ok(app)
    }

    // ----- message loop ---------------------------------------------------

    fn run(&mut self) {
        self.after_events();
        let mut message = MSG::default();
        while !self.exiting {
            let is_animating = self.is_animating();
            if !is_animating {
                // Blocks without any timer: an idle dock uses no CPU.
                // SAFETY: standard message loop on the thread that owns the windows.
                if unsafe { GetMessageW(&mut message, None, 0, 0) }.0 <= 0 {
                    return;
                }
                self.dispatch(&message);
            }
            // Everything that has come in since the last picture belongs to the next one.
            // Each picture waits for the display, and fast typing would wait behind them.
            let start = Instant::now();
            while start.elapsed() < LONGEST_BATCH {
                // SAFETY: as above.
                if !unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                    break;
                }
                if message.message == WM_QUIT {
                    return;
                }
                self.dispatch(&message);
            }
            if is_animating {
                self.animation_frame();
            }
            self.after_events();
        }
    }

    fn dispatch(&mut self, message: &MSG) {
        // SAFETY: the message is from the queue of this thread.
        unsafe {
            let _ = TranslateMessage(message);
            DispatchMessageW(message);
        }
        while let Some(event) = self.queue.pop() {
            self.handle(event);
        }
    }

    fn popovers(&self) -> [&PopoverWindow; 9] {
        [
            self.preview.window(),
            self.control_center.window(),
            self.calendar.window(),
            self.project.window(),
            self.clipboard.window(),
            self.launcher.window(),
            self.switcher.window(),
            self.overview.window(),
            // Last, because it may open above the launcher.
            self.menu.window(),
        ]
    }

    fn popover_is_moving(&self) -> bool {
        let mut popovers = self.popovers().into_iter();
        popovers.any(PopoverWindow::needs_animation_tick)
            || self.control_center.needs_animation_tick()
            || self.launcher.needs_animation_tick()
            || self.clipboard.needs_animation_tick()
            || self.popover_ink.needs_animation_tick()
    }

    fn settings_are_moving(&self) -> bool {
        let settings = self.settings.as_ref();
        settings.is_some_and(SettingsWindow::needs_animation_tick)
    }

    fn is_animating(&self) -> bool {
        self.state.needs_animation_tick()
            || self.encores > 0
            || self.wave_is_sinking()
            || self.ink.needs_animation_tick()
            || self.popover_is_moving()
            || self.settings_are_moving()
            || self.osd.needs_animation_tick()
            || self.loupe_is_moving()
            || self.genie_is_moving()
    }

    fn genie_is_moving(&self) -> bool {
        let genie = self.genie.as_ref();
        self.past_genie.is_some() || genie.is_some_and(GenieWindow::needs_animation_tick)
    }

    fn loupe_is_moving(&self) -> bool {
        let eyedropper = self.eyedropper.as_ref();
        eyedropper.is_some_and(Eyedropper::needs_animation_tick)
    }

    /// Brings windows, raw input and pixels in line with the state.
    fn after_events(&mut self) {
        let window = self.window.hwnd();
        // Windows may refuse the focus. These two then work like the others.
        let typed = [self.launcher.window(), self.overview.window()];
        let is_unfocused = typed.iter().any(|open| open.is_open() && !open.has_focus());
        let watch = self.state.raw_input_should_be_active() || is_unfocused;
        self.outside_clicks.sync(window, watch);
        let keys = match self.state.popover() {
            _ if self.eyedropper.is_some() => Watched::Escape,
            // The key that has closed the popover is still down, and belongs to it.
            None if self.hand_off.is_some() => Watched::Hub,
            // The hook has the keys for Alt+Tab.
            None | Some(Popover::Preview(_) | Popover::Switcher) => Watched::Nothing,
            Some(Popover::Launcher | Popover::Overview) if !is_unfocused => Watched::Nothing,
            Some(Popover::ControlCenter) if self.control_center.needs_keys() => Watched::Nothing,
            Some(Popover::ControlCenter) if self.control_center.view() != ControlView::Main => {
                Watched::Page
            }
            Some(
                Popover::ControlCenter | Popover::Calendar | Popover::Launcher | Popover::Overview,
            ) => Watched::Escape,
            Some(Popover::PowerMenu | Popover::AppMenu(_) | Popover::Project) => Watched::Menu,
            Some(Popover::Clipboard) if self.clipboard.window().has_focus() => Watched::Nothing,
            Some(Popover::Clipboard) if self.clipboard.shows_clips() => Watched::Clips,
            Some(Popover::Clipboard) => Watched::Hub,
        };
        self.keys.sync(window, keys);
        self.look_ahead_of_dock();
        self.sync_wave();
        self.present_wave();
        if self.is_animating() {
            return; // The next animation frame presents.
        }
        self.draw_popover_and_settings();
        self.last_frame = None;
        if std::mem::take(&mut self.dirty) {
            self.present();
            // A lost GPU device was replaced meanwhile. The loop is about to
            // block, so the redraw cannot wait for the next event.
            if std::mem::take(&mut self.dirty) {
                self.present();
            }
            self.schedule_trim();
        }
    }

    fn animation_frame(&mut self) {
        const FALLBACK_FRAME: Duration = Duration::from_millis(16);
        const MIN_FRAME: Duration = Duration::from_millis(4);
        let now = Instant::now();
        let elapsed = self.last_frame.map_or(FALLBACK_FRAME, |last| now - last);
        if elapsed < MIN_FRAME {
            // `Present` does not wait for vsync while the display is off.
            std::thread::sleep(MIN_FRAME - elapsed);
        }
        self.last_frame = Some(now);
        let dt = elapsed.max(MIN_FRAME).as_secs_f32();
        // The dock is drawn with it, because its pictures wait for the display.
        let is_sinking = self.wave_is_sinking();
        self.wave_dirty |= is_sinking;
        self.dirty |= self.state.needs_animation_tick() || self.encores > 0 || is_sinking;
        self.encores = self.encores.saturating_sub(1);
        self.state.tick(dt);
        if self.ink.needs_animation_tick() {
            self.ink.tick(dt);
            self.dirty = true;
            self.settings_dirty = true; // Their sample of the dock.
        }
        if self.popover_is_moving() {
            self.preview.tick(dt);
            self.control_center.tick(dt);
            self.calendar.tick(dt);
            self.menu.tick(dt);
            self.project.tick(dt);
            self.clipboard.tick(dt);
            self.launcher.tick(dt);
            self.switcher.tick(dt);
            self.overview.tick(dt);
            self.popover_ink.tick(dt);
            self.request_icons(); // For what has scrolled into view.
            self.render_popover();
        }
        if self.settings_are_moving() {
            if let Some(settings) = &mut self.settings {
                settings.tick(dt);
            }
            self.settings_dirty = true;
        }
        if self.osd.needs_animation_tick() {
            self.renderer.set_waiting(!self.has_something_to_draw());
            if self.osd.tick(dt) {
                self.trim_soon();
            } else {
                self.render_osd();
            }
        }
        if self.loupe_is_moving() {
            if let Some(eyedropper) = &mut self.eyedropper {
                eyedropper.tick(dt);
            }
            self.loupe_dirty = true;
        }
        self.flow_on(dt);
        self.draw_popover_and_settings();
        // The last tick settles the springs. `after_events` then draws the
        // resting frame on whole pixels.
        if self.is_animating() && std::mem::take(&mut self.dirty) {
            self.present();
        }
    }

    // ----- presentation ---------------------------------------------------

    fn viewport(&self) -> (f32, f32) {
        let dpi = self.monitor.dpi_scale();
        (
            self.canvas.width() as f32 / dpi,
            self.canvas.height() as f32 / dpi,
        )
    }

    fn rest_centers(&self) -> Vec<f32> {
        rest_centers(&self.state, &self.frame, self.viewport().0)
    }

    fn update_layout(&mut self) {
        self.layout = compute_dock_layout(&self.state, &self.frame, self.viewport());
        let dpi = self.monitor.dpi_scale();
        self.drop_map
            .replace(self.layout.drop_map(&self.state, dpi));
    }

    fn present(&mut self) {
        self.update_layout();
        let dpi = self.monitor.dpi_scale();
        if self.state.is_fully_hidden() {
            self.surface.set_shown(false);
            if let Some(wave) = &mut self.wave_window {
                wave.rest();
            }
            if let Some(shadow) = &mut self.shadow {
                shadow.hide();
            }
            let can_peek = self.state.phase() == DockPhase::AutoHidden;
            if can_peek {
                self.window.set_region(&[self.layout.edge_strip_px(dpi)]);
            }
            self.window.set_visible(can_peek);
            return;
        }
        self.last_draw = Instant::now();
        self.renderer.set_dark_ink(self.ink.share());
        let bent = self.wave_window.as_ref().filter(|window| window.is_up());
        // The dock slides, or has got another width. Its glass follows in the same frame.
        let has_moved = bent.is_some_and(|window| !window.is_at(self.canvas, &self.scene()));
        let rendered = self.renderer.render_dock(
            &mut self.surface,
            &self.state,
            &self.layout,
            &self.island,
            bent.is_some(),
        );
        if let Err(error) = rendered {
            self.recover_from(&error);
            return;
        }
        if has_moved {
            self.bend_glass();
        }
        let engaged = self.state.is_engaged();
        self.window
            .set_region(&self.layout.region_rects_px(dpi, engaged));
        self.surface.set_shown(true);
        self.window.set_visible(true);
        self.present_shadow();
    }

    fn present_shadow(&mut self) {
        let Some(shadow) = &mut self.shadow else {
            return;
        };
        let dpi = self.monitor.dpi_scale();
        let scale = self.layout.scale * dpi;
        let on_screen = |pill: RectF| {
            let pane = pill.to_px(dpi).offset(self.canvas.left, self.canvas.top);
            (pane, theme::DOCK_CORNER_RADIUS * scale)
        };
        let shade = Shade {
            panes: self.layout.pills().into_iter().map(on_screen).collect(),
            rise: if self.config.dock_audio_wave {
                wave::rise(scale) as i32
            } else {
                0
            },
            depth: Depth::PANE,
            scale,
            // It fades while the dock slides out behind the taskbar.
            opacity: 1.0 - self.state.slide(),
            // The canvas ends at the top of a visible taskbar, which must not
            // be darkened.
            screen: RectPx {
                bottom: self.canvas.bottom,
                ..self.monitor.bounds
            },
        };
        let bent = self.wave_window.as_ref().and_then(WaveWindow::bent);
        if shadow.show_or_hide(&shade, bent) {
            self.encores = AFTER_SHADOW;
        }
    }

    /// Puts everything above other topmost windows. From top to bottom: the pill of a
    /// key, the open popover, the dock, its bent glass, and the shadows of all.
    fn raise(&self) {
        self.window.raise();
        if let Some(shadow) = &self.shadow {
            shadow.place_below(self.window.hwnd());
        }
        if let Some(wave) = &self.wave_window {
            wave.place_below(self.window.hwnd());
        }
        for popover in self.popovers() {
            if popover.is_open() {
                popover.raise(self.window.hwnd());
            }
        }
        if self.osd.window().is_open() {
            self.osd.window().raise(self.window.hwnd());
        }
        if let Some(eyedropper) = &self.eyedropper {
            eyedropper.raise();
        }
    }

    /// Besides the loupe and the pill for the keys, which are always drawn first.
    fn has_something_to_draw(&self) -> bool {
        self.dirty || self.settings_dirty || self.popover_dirty
    }

    /// Draws them if something has changed, and the loupe. Whatever is drawn last for a
    /// frame waits for the display, and that may still be the dock.
    fn draw_popover_and_settings(&mut self) {
        self.settings_dirty &= self.settings.is_some();
        self.renderer.set_waiting(!self.has_something_to_draw());
        if std::mem::take(&mut self.loupe_dirty) {
            self.draw_loupe();
        }
        self.renderer
            .set_waiting(!self.dirty && !self.settings_dirty);
        if self.popover_dirty {
            self.draw_popover();
        }
        self.renderer.set_waiting(!self.dirty);
        self.render_settings();
        self.renderer.set_waiting(true);
    }

    /// Something above the dock has changed. It is drawn once for the next frame.
    fn render_popover(&mut self) {
        self.popover_dirty = true;
    }

    /// Draws what is open above the dock, if anything.
    fn draw_popover(&mut self) {
        self.popover_dirty = false;
        self.renderer.set_dark_ink(self.popover_ink.share());
        let rendered = match self.state.popover() {
            None => return,
            Some(Popover::Preview(_)) => self.preview.render(&mut self.renderer),
            Some(Popover::ControlCenter) => {
                let content = content(
                    &self.config,
                    &self.controls,
                    &self.power,
                    &self.playing,
                    &self.keep_awake,
                    &self.found,
                );
                self.control_center.render(&mut self.renderer, &content)
            }
            Some(Popover::Calendar) => self.calendar.render(&mut self.renderer),
            Some(Popover::Launcher) => {
                let launcher = self.launcher.render(&mut self.renderer);
                launcher.and_then(|()| match self.item_menu {
                    Some(_) => self.menu.render(&mut self.renderer),
                    None => Ok(()),
                })
            }
            Some(Popover::PowerMenu | Popover::AppMenu(_)) => self.menu.render(&mut self.renderer),
            Some(Popover::Project) => self.project.render(&mut self.renderer),
            Some(Popover::Clipboard) => self.clipboard.render(&mut self.renderer, &self.copies),
            Some(Popover::Switcher) => self.switcher.render(&mut self.renderer),
            Some(Popover::Overview) => self.overview.render(&mut self.renderer),
        };
        self.last_draw = Instant::now();
        if let Err(error) = rendered {
            self.recover_from(&error);
        }
    }

    fn recover_from(&mut self, error: &windows::core::Error) {
        tracing::warn!(%error, "rendering failed");
        if !is_device_lost(error) {
            return;
        }
        self.stop_eyedropper();
        self.close_popover();
        self.close_settings();
        self.osd.hide();
        self.end_flow();
        self.past_genie = None;
        self.wave_window = None;
        self.surface.invalidate();
        let recovered = self.renderer.recover().and_then(|()| self.resize_surface());
        match recovered {
            Ok(()) => {
                self.forget_icons();
                self.request_icons();
                self.dirty = true;
            }
            Err(error) => {
                // Without a GPU device there is nothing to show. Autostart or
                // the user brings the dock back.
                tracing::error!(%error, "cannot recover the GPU device");
                self.exiting = true;
            }
        }
    }

    fn resize_surface(&mut self) -> Result<()> {
        self.renderer.resize_surface(
            &mut self.surface,
            self.canvas.width() as u32,
            self.canvas.height() as u32,
            self.monitor.dpi,
        )
    }

    /// Points the icon springs at the wave for the current pointer.
    fn retarget_icons(&mut self) {
        // The launcher and the island are buttons, not a part of the wave.
        let on_button = matches!(
            self.state.hovered(),
            Some(target) if !matches!(target, DockTarget::App(_))
        );
        let pointer = self
            .pointer_x
            .filter(|_| !on_button && self.state.dragging().is_none());
        let sizes = icon_sizes(&self.state, &self.frame, self.viewport().0, pointer);
        self.state.set_icon_targets(&sizes);
        self.dirty = true;
    }

    // ----- windows, icons and environment ---------------------------------

    fn refresh_windows(&mut self, force: bool) {
        let windows = self.tracker.enumerate();
        self.places
            .retain(|id| windows.iter().any(|window| window.id == id));
        for window in windows.iter().filter(|window| !window.minimized) {
            self.note_place(window.id);
        }
        let typed = [
            self.launcher.window(),
            self.control_center.window(),
            self.overview.window(),
        ];
        let foreground = if typed.into_iter().any(PopoverWindow::has_focus) {
            self.foreground // It only stands in front of that app.
        } else {
            win_tracker::foreground_window()
        };
        if !force && windows == self.windows && foreground == self.foreground {
            return;
        }
        self.windows = windows;
        self.foreground = foreground;
        self.reconcile();
    }

    fn reconcile(&mut self) {
        self.state
            .reconcile(self.store.pinned(), &self.windows, self.foreground);
        self.request_icons();
        self.update_layout();
        self.retarget_icons();
        self.refresh_open_windows();
        self.sync_popover();
    }

    /// Asks for what the dock and the launcher have to show, but do not have yet.
    fn request_icons(&mut self) {
        let listed = self.launcher.missing_icons(&self.renderer);
        let items = self.state.items().iter();
        let missing = items.filter(|item| {
            !self.renderer.has_icon(item.key()) || self.outdated_icons.contains(item.key())
        });
        let on_dock = missing.map(|item| {
            let window = item.windows.first().map(|window| window.id);
            IconRequest::new(&item.app, window, self.icon_pixels)
        });
        let playing = self.found.sounds.sounds().apps.iter();
        let playing = playing.filter_map(|app| app.icon.as_ref());
        let playing = playing.filter(|icon| !self.renderer.has_icon(&icon.key));
        let playing = playing.map(|icon| IconRequest {
            key: icon.key.clone(),
            path: icon.path.clone(),
            aumid: icon.aumid.clone(),
            icon: None,
            window: None,
            size: self.icon_pixels,
        });
        // The last one is served first: the dock, and then what is open above it from
        // the top. An app that is on both gets the larger icon.
        let requests: Vec<_> = on_dock.chain(playing).chain(listed).collect();
        let is_new = |request: &IconRequest| self.requested_icons.insert(request.key.clone());
        let requests: Vec<_> = requests.into_iter().filter(is_new).collect();
        for request in requests.into_iter().rev() {
            self.icon_worker.request(request);
        }
    }

    /// Keeps only the icons that the dock itself shows.
    fn release_icons(&mut self) {
        self.renderer
            .retain_icons(|key| key == ARTWORK_KEY || self.state.index_of(key).is_some());
        self.forget_icons();
        self.request_icons();
    }

    /// Everything that was asked for has another size now, or is not wanted.
    fn forget_icons(&mut self) {
        self.icon_worker.forget();
        self.requested_icons.clear();
    }

    fn receive_icons(&mut self) {
        for result in self.icon_worker.drain() {
            self.requested_icons.remove(&result.key);
            self.outdated_icons.remove(&result.key);
            let uploaded = self
                .renderer
                .upload_icon(&result.key, result.image.as_ref());
            if let Err(error) = uploaded {
                self.recover_from(&error);
                return;
            }
        }
        self.dirty = true;
        self.settings_dirty = true;
        self.render_popover();
    }

    fn update_environment(&mut self) {
        let dock = resting_bounds(&self.state, &self.frame, self.viewport())
            .to_px(self.monitor.dpi_scale())
            .offset(self.canvas.left, self.canvas.top);
        let Some(environment) = probe_foreground(&self.monitor, &dock) else {
            return;
        };
        let before = self.state.phase();
        self.state
            .set_environment(environment.fullscreen, environment.overlapped);
        self.sync_key_hook();
        self.sync_animation();
        if self.state.phase() != before {
            tracing::debug!(?environment, phase = ?self.state.phase(), "dock phase changed");
            if self.state.phase() != DockPhase::Visible {
                self.pointer_x = None;
                self.retarget_icons();
            }
            self.sync_popover();
            self.dirty = true;
        }
    }

    fn display_changed(&mut self) {
        // A remote session starts and ends with a display change.
        self.renderer.refresh_settings();
        self.sync_backdrop();
        self.monitor = primary_monitor();
        self.stop_eyedropper(); // Its net has the size of the old screen.
        self.end_flow();
        self.hide_osd();
        self.place_dock();
        self.tray.refresh(self.monitor.dpi);
    }

    /// Fits the dock to the monitor, the taskbar and the settings.
    fn place_dock(&mut self) {
        let hidden = self.taskbar_guard.is_some();
        let room = self.island_room();
        let is_roomy = self.settings.is_some();
        (self.frame, self.canvas) = dock_place(&self.config, &self.monitor, hidden, room, is_roomy);
        self.close_popover();
        self.window.set_bounds(&self.canvas);
        self.raise();
        if let Err(error) = self.resize_surface() {
            self.recover_from(&error);
        }
        let icon_pixels = icon_pixels(&self.frame, &self.monitor);
        if std::mem::replace(&mut self.icon_pixels, icon_pixels) != icon_pixels {
            let items = self.state.items().iter();
            self.outdated_icons = items.map(|item| item.app.id.clone()).collect();
            self.forget_icons();
        }
        self.reconcile();
        self.update_environment();
        self.light_changed();
    }

    fn island_room(&mut self) -> IslandRoom {
        let dpi_scale = self.monitor.dpi_scale();
        island_room(&mut self.renderer, &self.config, &self.power, dpi_scale)
    }

    /// Changes the running dock. No window is created again, and what is open above
    /// the dock stays open unless the dock itself gets another shape.
    fn apply_config(&mut self, config: Config) {
        self.config = config;
        self.sync_workers();
        self.sync_island();
        self.sync_clock();
        self.calendar
            .set_now(&clock::now(), clock_look(&self.config));
        self.sync_shortcuts();
        self.sync_animation();
        self.state.set_mode(self.config.visibility_mode);
        self.renderer.set_style(GlassStyle::of(&self.config));
        self.sync_backdrop();
        let room = self.island_room();
        let frame = DockFrame::of(&self.config, self.frame.above_taskbar, room);
        if self.config.hide_windows_taskbar != self.taskbar_guard.is_some() {
            self.set_taskbar_hidden(self.config.hide_windows_taskbar);
        } else if !frame.differs_only_in_the_clock(&self.frame) {
            self.place_dock();
        } else if frame != self.frame {
            // The calendar stays open, with its button for the clock below the pointer.
            self.frame = frame;
            self.reconcile();
            self.light_changed();
        }
        self.render_popover();
        self.dirty = true;
    }

    /// Starts and stops the threads that the settings ask for.
    fn sync_workers(&mut self) {
        let (has_center, shows_keys) = (
            self.config.enable_control_center,
            self.config.show_hardware_osd,
        );
        // The wave needs to know whether the sound is muted.
        let is_wanted = has_center || shows_keys || self.config.dock_audio_wave;
        if is_wanted != self.system.is_some() {
            let window = window_id(self.window.hwnd());
            self.system = is_wanted.then(|| SystemControls::start(Some(window)));
            self.controls = ControlState::default();
            self.notices = Notices::default();
        }
        if let Some(system) = &mut self.system {
            system.listen(shows_keys);
        }
        if shows_keys != self.flyout_guard.is_some() {
            self.flyout_guard = shows_keys.then(flyout::Guard::start);
        }
        if !shows_keys {
            self.hide_osd();
        }
        if !(has_center && self.config.control_center_media) {
            self.media = None;
            self.playing = Media::Unknown;
        }
        if !self.config.launcher_search_files {
            self.local_files = None;
            self.files = FileList::default();
        }
        self.sync_clipboard_watch();
    }

    /// Hears of what is copied only as long as the user wants a history of it. Without
    /// one, nothing of it is left, except for the pins on the disk.
    fn sync_clipboard_watch(&mut self) {
        let is_wanted = self.config.enable_clipboard_history;
        if !is_wanted {
            self.clipboard_watch = None;
            self.pins = None;
            self.awaited = None;
            self.copies.forget();
            if self.state.popover() == Some(&Popover::Clipboard) {
                self.close_popover();
            }
            return;
        }
        if self.pins.is_none() {
            let list = self.config_path.with_file_name("clipboard_pins.json");
            let window = window_id(self.window.hwnd());
            let (pins, copies) = ClipboardStore::open(list, Some(window));
            (self.pins, self.copies) = (Some(pins), copies);
        }
        if self.clipboard_watch.is_none() {
            self.clipboard_watch = ClipboardWatch::start(self.window.hwnd())
                .map_err(|error| tracing::error!(%error, "no history of the clipboard"))
                .ok();
        }
    }

    // ----- light behind the glass -----------------------------------------

    /// Looks at the light only while the ink follows it. The tint may be another one now.
    fn sync_backdrop(&mut self) {
        let is_wanted = self.renderer.follows_light();
        if is_wanted != self.backdrop.is_some() {
            let window = window_id(self.window.hwnd());
            self.backdrop = is_wanted.then(|| Backdrop::start(Some(window)));
        }
        self.light_changed();
    }

    /// Something else may be behind the glass now. Waits until it is quiet there.
    fn light_changed(&mut self) {
        if self.backdrop.is_some() {
            self.looks = 0;
            self.window.start_timer(TimerId::Backdrop, LOOKS_MS[0]);
        }
    }

    /// Asks for the light at some places on the screen, which is also behind the glass of
    /// this window.
    fn look(&self, window: WindowId, parts: Vec<RectPx>, wants_map: bool) {
        let Some(backdrop) = &self.backdrop else {
            return;
        };
        let tint = self.renderer.style().tint;
        let film = Film {
            rgb: [tint.r, tint.g, tint.b],
            alpha: tint.a,
        };
        backdrop.look(Look {
            window,
            parts,
            film,
            wants_map,
        });
    }

    /// Looks around the dock, and around what is open above it. Returns `false` if there
    /// is nothing to look for.
    fn look_around(&self) -> bool {
        let is_up = self.state.phase() == DockPhase::Visible;
        let popovers = self.popovers().into_iter().chain([self.osd.window()]);
        let open: Vec<_> = popovers.filter(|popover| popover.is_open()).collect();
        let settings = self.settings.as_ref().and_then(SettingsWindow::bounds);
        let tooltip = self.layout.tooltip.map(|tooltip| self.on_screen(&tooltip));
        let eyedropper = self.eyedropper.as_ref();
        let loupe = eyedropper.map(|eyedropper| eyedropper.loupe().bounds());
        let others = |window: WindowId| -> Vec<RectPx> {
            let open = open.iter();
            let others = open.filter(|popover| window_id(popover.hwnd()) != window);
            let others = others.map(|popover| popover.bounds());
            let others = others.chain(settings).chain(tooltip).chain(loupe);
            others.collect()
        };
        let ask = |window: WindowId, pane: &RectPx, rise: i32| {
            let MonitorInfo { bounds, .. } = self.monitor;
            let (covers, dpi) = (others(window), self.monitor.dpi_scale());
            let parts = surroundings(pane, rise, &bounds, dpi, &covers);
            self.look(window, parts, false);
        };
        if is_up {
            let is_bent = self.wave_window.as_ref().is_some_and(WaveWindow::is_up);
            let scale = self.layout.scale * self.monitor.dpi_scale();
            let rise = if is_bent { wave::rise(scale) as i32 } else { 0 };
            ask(window_id(self.window.hwnd()), &self.dock_place(), rise);
        }
        for popover in &open {
            ask(window_id(popover.hwnd()), &popover.bounds(), 0);
        }
        is_up || !open.is_empty()
    }

    /// Where the dock rests, in screen pixels.
    fn dock_place(&self) -> RectPx {
        self.on_screen(&resting_bounds(&self.state, &self.frame, self.viewport()))
    }

    /// The dock begins to come up. What will be behind it can still be seen.
    fn look_ahead_of_dock(&mut self) {
        let is_up = self.state.phase() == DockPhase::Visible;
        if std::mem::replace(&mut self.was_up, is_up) || !is_up {
            return;
        }
        if self.window.is_visible() && self.state.slide() < 0.9 {
            return self.light_changed(); // It would see itself there.
        }
        let dock = window_id(self.window.hwnd());
        self.look(dock, vec![self.dock_place()], false);
    }

    /// The same for something above the dock. Until the answer is there, it has the ink of
    /// the dock.
    fn look_ahead_of_popover(&mut self) {
        let is_there = |popover: &&PopoverWindow| popover.has_gpu_resources();
        let Some(popover) = self.popovers().into_iter().find(is_there) else {
            return;
        };
        let (window, bounds) = (window_id(popover.hwnd()), popover.bounds());
        let (is_new, is_wide) = (!popover.is_open(), popover.is_wide());
        if is_new {
            self.popover_ink.start(self.ink.is_dark());
            self.look(window, vec![bounds], is_wide);
            if self.osd.window().bounds().intersects(&bounds) {
                self.hide_osd(); // It would shine through the glass.
            }
        } else if bounds != self.popover_bounds {
            self.light_changed();
        }
        self.popover_bounds = bounds;
    }

    /// Takes how bright the glass of a window is.
    fn light_seen(&mut self, seen: Seen) {
        let luminance = seen.luminance;
        if seen.window == window_id(self.window.hwnd()) {
            // Nobody sees the change below the edge of the screen.
            let at_once = self.state.slide() > 0.5;
            self.dirty |= self.ink.see(luminance, at_once);
            return;
        }
        let is_it =
            |popover: &PopoverWindow| popover.is_open() && window_id(popover.hwnd()) == seen.window;
        if is_it(self.osd.window()) {
            if self.osd_ink.see(luminance, true) {
                self.render_osd();
            }
            return;
        }
        let popover = self.popovers().into_iter().find(|popover| is_it(popover));
        let Some(popover) = popover else {
            return;
        };
        // Nor while it is only about to appear.
        let at_once = popover.opacity() < 0.5;
        let mut is_new = self.popover_ink.see(luminance, at_once);
        if let Some(map) = seen.map {
            if self.switcher.window().is_open() {
                self.switcher.set_light(map);
            } else {
                self.overview.set_light(map);
            }
            is_new = true;
        }
        if is_new {
            self.render_popover();
        }
    }

    // ----- music and keys -------------------------------------------------

    /// Listens to the music only while somebody can see the wave.
    fn sync_wave(&mut self) {
        let window = self.window.hwnd();
        let volume = self.controls.status().volume;
        let stage = Stage {
            is_enabled: self.config.dock_audio_wave,
            is_visible: self.display_is_on && !self.state.is_fully_hidden(),
            is_muted: volume.is_some_and(Volume::is_silent),
            saves_power: self.power.is_saving(),
        };
        if stage.is_open() != self.wave.is_some() {
            let start = || AudioWave::start(Some(window_id(window)));
            self.wave = stage.is_open().then(start);
            if self.wave.is_some() {
                self.ripple = Ripple::default();
            }
            self.wave_dirty = true;
        }
    }

    /// Nobody listens any more, and the glass comes to rest without the music.
    fn wave_is_sinking(&self) -> bool {
        let is_bent = self.wave_window.as_ref().is_some_and(WaveWindow::is_up);
        is_bent && self.wave.is_none()
    }

    /// What the wave stands on right now.
    fn scene(&self) -> Scene {
        Scene {
            pills: self.layout.pills(),
            scale: self.layout.scale,
            dpi_scale: self.monitor.dpi_scale(),
            // It sinks while the dock slides out behind the taskbar.
            room: self.wave_room.share() * (1.0 - self.state.slide()),
        }
    }

    /// Bends the glass as the music wants it, in the next frame of the composition. This
    /// frame also has everything else that changes before the message loop goes on. Returns
    /// whether the glass is not flat.
    fn bend_glass(&mut self) -> bool {
        let scene = self.scene();
        let Some(bodies) = wave::bodies(&self.ripple, &scene) else {
            return false;
        };
        let (dock, queue) = (self.window.hwnd(), self.queue.clone());
        let shown = match &mut self.wave_window {
            Some(window) => window.show(&self.renderer, self.canvas, &scene, &bodies),
            // It shows something from the next beat on.
            None => WaveWindow::new(&self.renderer, self.canvas, dock, queue)
                .map(|window| self.wave_window = Some(window)),
        };
        if let Err(error) = shown {
            self.wave_window = None;
            self.dirty = true;
            self.recover_from(&error);
        }
        true
    }

    /// Something is open where the wave would rise.
    fn is_open_above_dock(&self) -> bool {
        let popovers = self.popovers().into_iter();
        let mut all = popovers.chain([self.osd.window()]);
        all.any(PopoverWindow::is_open)
    }

    /// Follows the music. The dock itself is only drawn again when its glass begins to bend,
    /// and when it is flat again.
    fn present_wave(&mut self) {
        if !std::mem::take(&mut self.wave_dirty) {
            return;
        }
        let elapsed = self.last_wave.elapsed();
        self.last_wave += elapsed;
        let room = match &self.wave {
            None => 0.0,
            Some(_) if self.is_open_above_dock() => wave::LOW,
            Some(_) => 1.0,
        };
        let room = room * wave::lift(self.controls.status().volume);
        self.wave_room.follow(room, elapsed.as_secs_f32());
        if self.wave.is_none() && self.wave_room.is_flat() {
            self.ripple = Ripple::default();
        }
        let is_up = |app: &Self| app.wave_window.as_ref().is_some_and(WaveWindow::is_up);
        let was_up = is_up(self);
        if !self.bend_glass() {
            self.wave_room.rest();
            if let Some(window) = &mut self.wave_window {
                window.rest();
                self.trim_soon(); // The music is over. The window goes as well.
            }
        }
        if is_up(self) != was_up {
            self.present();
        }
    }

    /// Shows for a moment what was changed with a key.
    fn show_change(&mut self, notice: Notice) {
        if self.config.show_hardware_osd {
            // First, because the first frame of the pill takes some time.
            flyout::expect();
            self.show_notice(notice);
        }
    }

    fn show_notice(&mut self, notice: Notice) {
        let (dpi, screen) = (self.monitor.dpi_scale(), self.monitor.bounds);
        let place = self.popover_place(&Popover::ControlCenter, self.viewport().0 / 2.0);
        let popovers = self.popovers();
        let open = popovers.iter().find(|popover| popover.is_open());
        let open = open.map(|popover| {
            let bounds = popover.bounds().offset(-screen.left, -screen.top);
            RectF::new(
                bounds.left as f32 / dpi,
                bounds.top as f32 / dpi,
                bounds.width() as f32 / dpi,
                bounds.height() as f32 / dpi,
            )
        });
        if let Err(error) = self.osd.show(&mut self.renderer, &place, open, notice) {
            self.osd.hide();
            return self.recover_from(&error);
        }
        // It would show from below the pill.
        if self.state.tooltip().is_some() {
            self.state.end_label();
            self.dirty = true;
        }
        let pill = self.osd.window();
        if !pill.is_open() {
            self.look(window_id(pill.hwnd()), vec![pill.bounds()], false);
            self.osd_ink.start(self.ink.is_dark());
        }
        self.window
            .start_timer(TimerId::HideOsd, notice.shown_for().as_millis() as u32);
        self.render_osd();
    }

    fn render_osd(&mut self) {
        self.last_draw = Instant::now();
        self.renderer.set_dark_ink(self.osd_ink.share());
        if let Err(error) = self.osd.render(&mut self.renderer) {
            self.recover_from(&error);
        }
    }

    fn hide_osd(&mut self) {
        if self.osd.window().is_open() {
            self.osd.hide();
            self.trim_soon();
        }
    }

    /// Shows the current minute, and wakes up again when it is over. That is the
    /// only timer of an idle dock.
    fn sync_clock(&mut self) {
        if !self.config.show_clock {
            self.window.stop_timer(TimerId::Clock);
            return;
        }
        let now = clock::now();
        self.window
            .start_timer(TimerId::Clock, now.millis_to_next_minute());
        let shown = dock_clock(&self.config, &now);
        if shown == self.island.clock {
            return;
        }
        self.island.clock = shown;
        self.dirty = true;
        self.calendar.set_now(&now, clock_look(&self.config));
        self.render_popover();
    }

    /// Takes the hotkeys that the settings ask for.
    fn sync_shortcuts(&mut self) {
        let config = &self.config;
        let settings = self.settings.as_ref();
        let is_recording = settings.is_some_and(SettingsWindow::is_recording);
        let wanted = Shortcut::ALL.map(|shortcut| match shortcut {
            // The keys that are pressed now are for the settings.
            _ if is_recording => "",
            Shortcut::PowerMenu => config.power_menu_hotkey.as_str(),
            Shortcut::Launcher => config.launcher_hotkey.as_str(),
            Shortcut::Project => config.project_hotkey.as_str(),
            Shortcut::Clipboard if !config.enable_clipboard_history => "",
            Shortcut::Clipboard => config.clipboard_hotkey.as_str(),
            Shortcut::Overview => config.overview_hotkey.as_str(),
        });
        self.shortcuts.sync(self.window.hwnd(), wanted);
        self.sync_key_hook();
    }

    /// Replaces the Windows key and Alt+Tab if the settings ask for that, but only while
    /// there is something to open. A game never sees the hook.
    fn sync_key_hook(&mut self) {
        let settings = self.settings.as_ref();
        let is_recording = settings.is_some_and(SettingsWindow::is_recording);
        let offer = Offer {
            win_key: self.config.intercept_win_key,
            control_center: self.config.enable_control_center,
            clipboard: self.config.enable_clipboard_history,
            switcher: self.config.replace_alt_tab,
        };
        let is_wanted = offer.is_anything() && self.state.can_summon() && !is_recording;
        let wanted = is_wanted.then_some(offer);
        if wanted == self.key_hook.as_ref().map(KeyHook::offer) {
            return;
        }
        // Never two at a time.
        self.key_hook = None;
        if self.switcher.is_on() {
            self.close_popover(); // Nobody would tell it when Alt goes up.
        }
        let window = window_id(self.window.hwnd());
        self.key_hook = wanted.map(|offer| KeyHook::start(window, offer));
    }

    fn schedule_trim(&mut self) {
        if self.trim_pending {
            return;
        }
        self.trim_pending = true;
        let since_trim = self.last_trim.map(|last| last.elapsed());
        let since_draw = if self.is_animating() {
            Duration::ZERO
        } else {
            self.last_draw.elapsed()
        };
        let delay = trim_delay(since_trim, since_draw, self.popover_closed);
        self.window
            .start_timer(TimerId::IdleTrim, delay.as_millis() as u32);
    }

    /// What a large popover, a list of apps or the wave leaves behind goes soon, also if
    /// the last trim was only a moment ago.
    fn trim_soon(&mut self) {
        self.popover_closed = true;
        self.trim_pending = false; // Restarts the timer.
        self.schedule_trim();
    }

    /// Returns cold driver and shell pages to the system.
    fn trim_working_set(&mut self) {
        self.trim_pending = false;
        // A pointer that rests on the dock counts as idle as well.
        if self.is_animating() || self.last_draw.elapsed() < TRIM_SETTLE {
            self.schedule_trim();
            return;
        }
        self.last_trim = Some(Instant::now());
        self.popover_closed = false;
        // Not at the end of the music, or it could go a moment before the dock has its own
        // glass again.
        self.wave_window.take_if(|window| !window.is_up());
        self.renderer.trim();
        trim_working_set();
    }

    // ----- events ---------------------------------------------------------

    fn handle(&mut self, event: AppEvent) {
        match event {
            AppEvent::PointerMove(Surface::Dock, x, y) => self.dock_pointer_moved(x, y),
            AppEvent::PointerMove(Surface::Popover, x, y) => {
                self.window.stop_timer(TimerId::Leave);
                self.state.pointer_entered();
                let hit = self.preview.hit_test(x, y);
                if self.preview.set_hover(hit) {
                    self.render_popover();
                }
            }
            AppEvent::PointerMove(Surface::ControlCenter, x, y) => {
                let (is_new, command) = self.control_center.moved(x, y);
                self.control_center_used(is_new, command);
            }
            AppEvent::PointerMove(Surface::Calendar, x, y) => {
                if self.calendar.moved(x, y) {
                    self.render_popover();
                }
            }
            AppEvent::PointerMove(Surface::Menu, x, y) => {
                if self.menu.moved(x, y) {
                    self.render_popover();
                }
            }
            AppEvent::PointerMove(Surface::Project, x, y) => {
                if self.project.moved(x, y) {
                    self.render_popover();
                }
            }
            AppEvent::PointerMove(Surface::Clipboard, x, y) => {
                if self.clipboard.moved(x, y) {
                    self.render_popover();
                }
            }
            AppEvent::PointerMove(Surface::Switcher, x, y) => {
                if self.switcher.moved(x, y) {
                    self.render_popover();
                }
            }
            AppEvent::PointerMove(Surface::Overview, x, y) => {
                if self.overview.moved(x, y) {
                    self.render_popover();
                }
            }
            // What the menu is about stays marked.
            AppEvent::PointerMove(Surface::Launcher, ..) if self.item_menu.is_some() => {}
            AppEvent::PointerMove(Surface::Launcher, x, y) => {
                let is_new = self.launcher.moved(x, y);
                self.launcher_used(Reaction::of(is_new));
            }
            AppEvent::PointerLeave(Surface::Dock) => self.dock_pointer_left(),
            AppEvent::PointerLeave(Surface::Popover) => {
                if self.preview.set_hover(None) {
                    self.render_popover();
                }
                self.window.start_timer(TimerId::Leave, LEAVE_GRACE_MS);
            }
            AppEvent::PointerLeave(Surface::ControlCenter) => {
                let is_new = self.control_center.left();
                self.control_center_used(is_new, None);
            }
            AppEvent::PointerLeave(Surface::Calendar) => {
                if self.calendar.left() {
                    self.render_popover();
                }
            }
            AppEvent::PointerLeave(Surface::Menu) => {
                if self.menu.left() {
                    self.render_popover();
                }
            }
            AppEvent::PointerLeave(Surface::Project) => {
                if self.project.left() {
                    self.render_popover();
                }
            }
            AppEvent::PointerLeave(Surface::Clipboard) => {
                if self.clipboard.left() {
                    self.render_popover();
                }
            }
            AppEvent::PointerLeave(Surface::Switcher) => {
                if self.switcher.left() {
                    self.render_popover();
                }
            }
            AppEvent::PointerLeave(Surface::Overview) => {
                if self.overview.left() {
                    self.render_popover();
                }
            }
            // The selection stays, for the keys.
            AppEvent::PointerLeave(Surface::Launcher) => {
                if self.launcher.left() {
                    self.render_popover();
                }
            }
            AppEvent::PointerMove(Surface::Eyedropper, x, y) => {
                if let Some(eyedropper) = &mut self.eyedropper {
                    self.loupe_dirty |= eyedropper.moved(x, y);
                }
            }
            // Not before the button is up, or the app below would get that.
            AppEvent::PointerUp(Surface::Eyedropper, x, y) => {
                if let Some(eyedropper) = &mut self.eyedropper {
                    eyedropper.click(x, y);
                }
            }
            AppEvent::ContextMenu(Surface::Eyedropper, ..) => self.stop_eyedropper(),
            AppEvent::PointerDown(Surface::Eyedropper, ..)
            | AppEvent::PointerLeave(Surface::Eyedropper) => {}
            AppEvent::PointerMove(Surface::Settings, x, y) => {
                self.use_settings(|settings| settings.moved(x, y));
            }
            AppEvent::PointerLeave(Surface::Settings) => self.use_settings(SettingsWindow::left),
            AppEvent::PointerDown(Surface::Settings, x, y) => {
                self.use_settings(|settings| settings.press(x, y));
            }
            AppEvent::PointerUp(Surface::Settings, x, y) => {
                self.use_settings(|settings| settings.release(x, y));
            }
            AppEvent::PointerDown(Surface::Dock, x, y) => {
                self.window.stop_timer(TimerId::PreviewIntent);
                let (x, y) = self.to_dips(x, y);
                let target = self.layout.hit_test(x, y);
                if self.state.is_dismissed_by(target) {
                    self.close_popover();
                    // The launcher has given the focus back, and with it the
                    // pointer that is pressed.
                    self.window.capture_pointer();
                }
                if let Some(target) = target {
                    self.state.press(target, x);
                }
                if let Some(DockTarget::App(index)) = target {
                    self.expect_click(index);
                }
            }
            AppEvent::PointerDown(Surface::ControlCenter, x, y) => {
                let command = self.control_center.press(x, y);
                self.control_center_used(true, command);
            }
            AppEvent::PointerDown(Surface::Calendar, x, y) => {
                self.calendar.press(x, y);
                self.render_popover();
            }
            AppEvent::PointerDown(Surface::Menu, x, y) => {
                self.menu.press(x, y);
                self.render_popover();
            }
            AppEvent::PointerDown(Surface::Project, x, y) => {
                self.project.press(x, y);
                self.render_popover();
            }
            AppEvent::PointerDown(Surface::Clipboard, x, y) => {
                self.clipboard.press(x, y);
                self.render_popover();
            }
            AppEvent::PointerDown(Surface::Switcher, x, y) => {
                self.switcher.press(x, y);
                self.render_popover();
            }
            AppEvent::PointerDown(Surface::Overview, x, y) => {
                self.overview.press(x, y);
                self.render_popover();
            }
            // As with every menu, the first click beside it only closes it.
            AppEvent::PointerDown(Surface::Launcher, x, y) => {
                if self.close_item_menu().is_none() {
                    self.launcher.press(x, y);
                }
                self.render_popover();
            }
            AppEvent::PointerUp(Surface::Dock, x, y) => {
                let (x, y) = self.to_dips(x, y);
                if let Some(action) = self.state.release(self.layout.hit_test(x, y)) {
                    self.perform(action);
                }
                self.retarget_icons();
            }
            AppEvent::PointerUp(Surface::Popover, x, y) => self.preview_clicked(x, y),
            AppEvent::PointerUp(Surface::ControlCenter, x, y) => {
                let command = self.control_center.release(x, y);
                self.control_center_used(true, command);
            }
            AppEvent::PointerUp(Surface::Calendar, x, y) => {
                match self.calendar.release(x, y) {
                    Some(Button::Notifications) => {
                        self.close_popover();
                        system_controls::open_notifications();
                    }
                    Some(Button::Style) => self.change_config(Config {
                        calendar_clock_style: self.config.calendar_clock_style.next(),
                        ..self.config.clone()
                    }),
                    _ => {}
                }
                self.render_popover();
            }
            AppEvent::PointerUp(Surface::Menu, x, y) => {
                let chosen = self.menu.release(x, y);
                self.menu_used(chosen);
            }
            AppEvent::PointerUp(Surface::Project, x, y) => {
                let chosen = self.project.release(x, y);
                self.project_used(chosen);
            }
            AppEvent::PointerUp(Surface::Clipboard, x, y) => {
                let (renderer, copies) = (&mut self.renderer, &self.copies);
                let chosen = self.clipboard.release(renderer, x, y, copies);
                self.clipboard_used(chosen);
            }
            AppEvent::PointerUp(Surface::Launcher, x, y) => {
                let chosen = self.launcher.release(x, y);
                self.launcher_used(match chosen {
                    Some((action, choice)) => Reaction::Use(action, choice),
                    None => Reaction::Changed,
                });
            }
            AppEvent::PointerUp(Surface::Switcher, x, y) => {
                let wish = self.switcher.release(x, y);
                self.switcher_used(wish);
            }
            AppEvent::PointerUp(Surface::Overview, x, y) => {
                let reaction = self.overview.release(x, y);
                self.overview_used(reaction);
            }
            AppEvent::MiddleClick(Surface::Switcher, x, y) => {
                let wish = self.switcher.middle_click(x, y);
                self.switcher_used(wish);
            }
            AppEvent::MiddleClick(Surface::Overview, x, y) => {
                let reaction = self.overview.middle_click(x, y);
                self.overview_used(reaction);
            }
            AppEvent::ContextMenu(Surface::Dock, x, y) => {
                let (x, y) = self.to_dips(x, y);
                let target = self.layout.hit_test(x, y);
                match target.and_then(|target| self.state.menu_of(target)) {
                    Some(menu) => self.toggle(menu),
                    None => self.close_popover(),
                }
            }
            AppEvent::ContextMenu(Surface::Launcher, x, y) => {
                let subject = self.launcher.subject(Some((x, y)));
                self.open_item_menu(subject);
            }
            AppEvent::MiddleClick(Surface::Dock, x, y) => {
                let (x, y) = self.to_dips(x, y);
                let target = self.layout.hit_test(x, y);
                let action = target.and_then(|target| self.state.middle_click_action(target));
                if let Some(action) = action {
                    self.perform(action);
                }
            }
            AppEvent::PointerDown(Surface::Popover, ..)
            | AppEvent::ContextMenu(..)
            | AppEvent::MiddleClick(..) => {}
            // The dock may have it back already.
            AppEvent::CaptureLost if self.window.has_pointer() => {}
            AppEvent::CaptureLost => {
                self.control_center.cancel();
                self.calendar.cancel();
                self.menu.cancel();
                self.project.cancel();
                self.clipboard.cancel();
                self.launcher.cancel();
                self.switcher.cancel();
                self.overview.cancel();
                if let Some(settings) = &mut self.settings {
                    settings.cancel();
                    self.settings_dirty = true;
                }
                if self.state.is_pressed() {
                    self.state.cancel_drag();
                    self.retarget_icons();
                }
            }
            AppEvent::GlobalMouseDown => {
                let is_outside = !self.cursor_is_on_us() && !self.cursor_is_on_settings();
                if self.state.popover().is_some() && is_outside {
                    self.close_popover();
                    self.state.leave_grace_elapsed();
                    self.dirty = true;
                }
            }
            AppEvent::DropHover(intent) => {
                self.window.stop_timer(TimerId::Leave);
                if self.state.hold_files(intent) {
                    self.measure_label();
                    self.dirty = true;
                }
            }
            AppEvent::DropLeave => self.files_gone(),
            AppEvent::Dropped(files, intent) => {
                self.files_gone();
                match intent {
                    Some(DropIntent::OpenWith(index)) => self.open_files(index, files),
                    Some(DropIntent::Pin(slot)) => self.pin_files(&files, slot),
                    None => {}
                }
            }
            AppEvent::MinimizePressed => {
                if let Some(window) = win_tracker::take_pressed() {
                    self.get_ready(window, Direction::In);
                    let genie = self.genie.as_mut();
                    if let Some(genie) = genie.filter(|genie| !genie.is_started()) {
                        genie.cover();
                    }
                }
            }
            AppEvent::MinimizeLetGo => {
                /// An app that minimizes its window does so by then.
                const DECIDED_MS: u32 = 250;
                if self.genie.as_ref().is_some_and(|genie| !genie.is_started()) {
                    self.window.start_timer(TimerId::Genie, DECIDED_MS);
                }
            }
            AppEvent::WindowsMinimized => self.windows_minimized(),
            AppEvent::WindowsChanged => {
                if !std::mem::replace(&mut self.refresh_pending, true) {
                    self.window.start_timer(TimerId::Refresh, REFRESH_DELAY_MS);
                }
            }
            AppEvent::ForegroundChanged => {
                self.hooks.follow_foreground();
                if let Some(window) = win_tracker::foreground_window() {
                    self.recent.used(window);
                    self.note_place(window);
                }
                // The user went on in another app, which must get its keys. The
                // taskbar only gets the focus when one of its flyouts closes.
                let with_keys = [
                    self.menu.window(),
                    self.project.window(),
                    self.clipboard.window(),
                    self.launcher.window(),
                    self.overview.window(),
                ];
                let takes_keys = with_keys.iter().any(|popover| popover.is_open());
                let is_same = win_tracker::foreground_window() == self.behind_popover
                    || self.clipboard.window().has_focus();
                if takes_keys && !is_same && !system_controls::taskbar_has_focus() {
                    self.close_popover();
                }
                if self.taskbar_in_use {
                    self.taskbar_shown();
                }
                self.update_environment();
                self.check_geometry_soon();
                self.light_changed();
                // Also while the dock is hidden, or it would come back below a
                // topmost window that was activated meanwhile.
                self.raise();
            }
            AppEvent::ForegroundMoved => {
                if let Some(window) = win_tracker::foreground_window() {
                    self.note_place(window);
                }
                self.check_geometry_soon();
                self.light_changed();
            }
            AppEvent::TaskbarShown => self.taskbar_shown(),
            // A key was pressed, perhaps without any effect.
            AppEvent::FlyoutShown => {
                let status = self.controls.status();
                if let Some(notice) = self.notices.repeat(status, Instant::now()) {
                    self.show_change(notice);
                }
            }
            AppEvent::DisplayChanged => self.display_changed(),
            AppEvent::SettingsChanged => {
                self.renderer.refresh_settings();
                self.sync_backdrop(); // Also for another wallpaper.
                self.sync_clock();
                self.sync_animation();
                self.animation_guard.check();
                if primary_monitor() == self.monitor {
                    self.tray.refresh(self.monitor.dpi);
                    self.dirty = true;
                    self.render_popover();
                } else {
                    self.display_changed();
                }
            }
            AppEvent::ExplorerRestarted => {
                self.tray.refresh(self.monitor.dpi);
                self.reapply_taskbar();
                self.flyout_guard = None; // It has watched the Explorer that is gone.
                self.sync_workers();
                self.refresh_windows(true);
                if primary_monitor() != self.monitor {
                    self.display_changed();
                }
            }
            AppEvent::IconsReady => self.receive_icons(),
            AppEvent::SystemChanged => self.receive_reports(),
            AppEvent::WaveMoved => {
                if let Some(wave) = &self.wave {
                    self.ripple = wave.read();
                    self.wave_dirty = true;
                }
            }
            AppEvent::ClipboardChanged => {
                let room = self.thumbnail_room();
                if let Some(watch) = &self.clipboard_watch {
                    watch.changed(room);
                }
            }
            AppEvent::PixelsSeen => self.pixels_seen(),
            AppEvent::DisplayPower(is_on) => {
                self.display_is_on = is_on;
                self.notices.stir(Instant::now());
            }
            AppEvent::PowerChanged => {
                self.look_at_power();
                self.sync_animation();
                self.settle_saver();
                // The PC may have slept through a few minutes.
                self.sync_clock();
            }
            AppEvent::TimeChanged => self.sync_clock(),
            AppEvent::Key(Key::Escape) if self.eyedropper.is_some() => self.stop_eyedropper(),
            AppEvent::Key(Key::Escape) => self.step_back(),
            AppEvent::Key(Key::Backspace) => self.turn_to(ControlView::Main),
            AppEvent::Key(key) if self.project.window().is_open() => {
                let chosen = self.project.key(key);
                self.project_used(chosen);
            }
            AppEvent::Key(key) if self.clipboard.window().is_open() => self.clipboard_key(key),
            AppEvent::Key(key) => {
                let chosen = self.menu.key(key);
                self.menu_used(chosen);
            }
            AppEvent::Shortcut(shortcut) => {
                match shortcut {
                    Shortcut::PowerMenu => self.toggle(Popover::PowerMenu),
                    Shortcut::Launcher => self.toggle(Popover::Launcher),
                    Shortcut::Project => self.toggle(Popover::Project),
                    Shortcut::Clipboard => self.toggle(Popover::Clipboard),
                    Shortcut::Overview => self.toggle(Popover::Overview),
                }
                // Not before that: Windows lets only the app take the focus that
                // got the last key, and this one goes to the app in front.
                system_controls::press_unassigned_key();
            }
            AppEvent::WinKey(key) => {
                // The hook only looks at a key that goes to the app in front, so the dock
                // needs one of its own to take the focus.
                system_controls::press_unassigned_key();
                self.toggle(match key {
                    WinKey::Launcher => Popover::Launcher,
                    WinKey::PowerMenu => Popover::PowerMenu,
                    WinKey::Project => Popover::Project,
                    WinKey::ControlCenter => Popover::ControlCenter,
                    WinKey::Clipboard => Popover::Clipboard,
                    WinKey::Overview => Popover::Overview,
                });
            }
            AppEvent::Switch { key, is_repeated } => self.switch(key, is_repeated),
            AppEvent::Typed(Surface::Settings, c) => {
                self.use_settings(|settings| settings.typed(c));
            }
            AppEvent::KeyDown(Surface::Settings, press) => {
                self.use_settings(|settings| settings.key(press));
            }
            AppEvent::Wheel(Surface::Settings, notches) => {
                self.use_settings(|settings| settings.wheel(notches));
            }
            AppEvent::Activated(_) => {
                self.state.set_held(true);
                self.refresh_windows(false);
                self.dirty = true;
            }
            AppEvent::Deactivated(Surface::Settings) => {
                self.state.set_held(false);
                self.use_settings(SettingsWindow::deactivated);
                self.dirty = true;
            }
            AppEvent::DpiChanged(_) => {
                if let Some(settings) = &mut self.settings {
                    if let Err(error) = settings.rescale(&self.renderer) {
                        self.recover_from(&error);
                    }
                    self.settings_dirty = true;
                }
            }
            AppEvent::CloseRequested(_) => self.close_settings(),
            AppEvent::ConfigPreviewChanged(config) => self.preview_config(*config),
            AppEvent::Typed(Surface::ControlCenter, c) => {
                let is_new = self.control_center.typed(c);
                self.control_center_used(is_new, None);
            }
            AppEvent::KeyDown(Surface::ControlCenter, press) => {
                let (is_new, command) = self.control_center.key(press);
                self.control_center_used(is_new, command);
            }
            AppEvent::KeyUp(Surface::ControlCenter) => self.control_center.key_up(),
            AppEvent::KeyUp(_) => {}
            // Without the keys, nobody can finish the password.
            AppEvent::Deactivated(Surface::ControlCenter) => {
                if self.control_center.is_typing() {
                    self.close_popover();
                }
                self.control_center.key_up();
            }
            AppEvent::Typed(Surface::Clipboard, c) => {
                if self.clipboard.typed(c, &self.copies) {
                    self.render_popover();
                }
            }
            AppEvent::KeyDown(Surface::Clipboard, press) => {
                let (renderer, copies) = (&mut self.renderer, &self.copies);
                match self.clipboard.edit(renderer, press, copies) {
                    Some(Key::Escape) => self.step_back(),
                    Some(key) => self.clipboard_key(key),
                    None => self.render_popover(),
                }
            }
            AppEvent::Typed(Surface::Overview, c) => {
                let reaction = self.overview.typed(c);
                self.overview_used(reaction);
            }
            AppEvent::KeyDown(Surface::Overview, press) => {
                let reaction = self.overview.key(press);
                self.overview_used(reaction);
            }
            AppEvent::Typed(_, c) => {
                let is_new = self.launcher.typed(c);
                self.launcher_used(Reaction::of(is_new));
            }
            AppEvent::KeyDown(_, press) => {
                if !self.item_menu_key(press) {
                    let reaction = self.launcher.key(press);
                    self.launcher_used(reaction);
                }
            }
            AppEvent::Wheel(Surface::Launcher, notches) => {
                self.close_item_menu(); // What it is about moves away.
                let is_new = self.launcher.wheel(notches);
                self.launcher_used(Reaction::of(is_new));
            }
            AppEvent::Wheel(Surface::Clipboard, notches) => {
                if self.clipboard.wheel(notches) {
                    self.render_popover();
                }
            }
            AppEvent::Wheel(Surface::ControlCenter, notches) => {
                let is_new = self.control_center.wheel(notches);
                self.control_center_used(is_new, None);
            }
            AppEvent::Wheel(Surface::Dock, notches) => {
                if self.state.hovered() == Some(DockTarget::Controls) {
                    self.turn_volume(notches);
                }
            }
            AppEvent::Wheel(..) => {}
            AppEvent::Deactivated(surface) => {
                let is_open = match self.state.popover() {
                    Some(Popover::Launcher) => surface == Surface::Launcher,
                    Some(Popover::Clipboard) => surface == Surface::Clipboard,
                    Some(Popover::Overview) => surface == Surface::Overview,
                    _ => false,
                };
                if is_open {
                    self.close_popover();
                }
            }
            AppEvent::TrayMenu => self.show_tray_menu(),
            AppEvent::Timer(timer) => self.timer_elapsed(timer),
            AppEvent::SessionEnding | AppEvent::Exit => self.exiting = true,
        }
    }

    fn timer_elapsed(&mut self, timer: TimerId) {
        match timer {
            TimerId::PreviewIntent => {
                let hovered = self.state.hovered().filter(|_| !self.state.is_pressed());
                if let Some(DockTarget::App(index)) = hovered {
                    let key = self.state.items()[index].app.id.clone();
                    self.open_preview(&key);
                }
            }
            TimerId::Leave => self.leave_grace_elapsed(),
            TimerId::Refresh => {
                self.refresh_pending = false;
                self.refresh_windows(false);
            }
            TimerId::Geometry => {
                self.geometry_pending = false;
                self.update_environment();
            }
            TimerId::IdleTrim => self.trim_working_set(),
            TimerId::Clock => self.sync_clock(),
            TimerId::SaveConfig => self.save_config(),
            TimerId::HideOsd => self.osd.fade_out(),
            TimerId::HandOff => self.go_on_with_hand_off(),
            TimerId::Switcher => self.look_at_alt(),
            TimerId::Genie => {
                self.window.stop_timer(TimerId::Genie);
                if self.genie.as_ref().is_some_and(|genie| !genie.is_started()) {
                    self.end_flow();
                }
            }
            TimerId::Backdrop => {
                let is_seen = self.look_around();
                self.looks += 1;
                if let Some(delay) = LOOKS_MS.get(self.looks).filter(|_| is_seen) {
                    self.window.start_timer(TimerId::Backdrop, *delay);
                }
            }
        }
    }

    fn check_geometry_soon(&mut self) {
        if !std::mem::replace(&mut self.geometry_pending, true) {
            self.window
                .start_timer(TimerId::Geometry, GEOMETRY_DELAY_MS);
        }
    }

    /// A part of the dock, in screen pixels.
    fn on_screen(&self, part: &RectF) -> RectPx {
        let part = part.to_px(self.monitor.dpi_scale());
        part.offset(self.canvas.left, self.canvas.top)
    }

    fn to_dips(&self, x: i32, y: i32) -> (f32, f32) {
        let dpi = self.monitor.dpi_scale();
        // Pixel centers, so that the last row still counts as inside.
        ((x as f32 + 0.5) / dpi, (y as f32 + 0.5) / dpi)
    }

    /// The cursor in dock canvas pixels.
    fn cursor_on_canvas(&self) -> (i32, i32) {
        let (x, y) = cursor_position().unwrap_or_default();
        (x - self.canvas.left, y - self.canvas.top)
    }

    fn cursor_is_on_popover(&self) -> bool {
        let (x, y) = self.cursor_on_canvas();
        let (x, y) = (x + self.canvas.left, y + self.canvas.top);
        let mut popovers = self.popovers().into_iter();
        popovers.any(|popover| popover.bounds().contains(x, y))
    }

    fn cursor_is_on_us(&self) -> bool {
        let (x, y) = self.cursor_on_canvas();
        let (x, y) = self.to_dips(x, y);
        self.cursor_is_on_popover()
            || (self.state.phase() == DockPhase::Visible && self.layout.is_over_dock(x, y))
    }

    // ----- pointer --------------------------------------------------------

    fn dock_pointer_moved(&mut self, x: i32, y: i32) {
        let (x, y) = self.to_dips(x, y);
        if self.state.is_pressed() {
            let was_dragging = self.state.dragging().is_some();
            if self.state.drag_to(x, &self.rest_centers()) {
                if !was_dragging {
                    self.sync_popover();
                    self.retarget_icons();
                }
                self.dirty = true;
            }
            return;
        }
        if self.state.phase() == DockPhase::AutoHidden || self.state.slide() > 0.0 {
            // The pointer touched the edge strip, or waits for the dock to
            // arrive. The timer checks where it is once the dock is up.
            self.state.pointer_entered();
            self.window.start_timer(TimerId::Leave, LEAVE_GRACE_MS);
            self.dirty = true;
        }
        if !self.layout.is_over_dock(x, y) {
            if self.pointer_x.is_some() {
                self.dock_pointer_left();
            }
            return;
        }
        self.window.stop_timer(TimerId::Leave);
        self.state.pointer_entered();
        if self.pointer_x.is_none() {
            // Another tab of a browser is another page, but Windows tells nobody.
            self.light_changed();
        }
        self.pointer_x = Some(x);
        self.hover(self.layout.hit_test(x, y));
        self.retarget_icons();
    }

    fn hover(&mut self, target: Option<DockTarget>) {
        if !self.state.set_hovered(target) {
            return;
        }
        self.window.stop_timer(TimerId::PreviewIntent);
        let Some(target) = target else {
            return;
        };
        if target == DockTarget::Battery {
            self.look_at_power(); // Windows does not tell when the time that is left changes.
        }
        self.measure_label();
        let has_windows = |index: usize| !self.state.items()[index].windows.is_empty();
        let key = match target {
            DockTarget::App(index) if has_windows(index) => {
                Some(self.state.items()[index].app.id.clone())
            }
            _ => None,
        };
        if self.state.popover().is_some_and(|open| !open.is_preview()) {
            return; // It stays until it is closed.
        }
        match (self.state.preview().is_some(), key) {
            // An open preview follows the pointer from app to app.
            (true, Some(key)) => self.open_preview(&key),
            (true, None) => self.close_popover(),
            (false, Some(_)) => self
                .window
                .start_timer(TimerId::PreviewIntent, PREVIEW_INTENT_MS),
            (false, None) => {}
        }
    }

    fn measure_label(&mut self) {
        if let Some(target) = self.state.named() {
            let label = self.state.label(target);
            let width = self.renderer.measure(label, TextStyle::Label);
            self.state.set_label_width(width);
        }
    }

    fn dock_pointer_left(&mut self) {
        self.window.stop_timer(TimerId::PreviewIntent);
        self.window.start_timer(TimerId::Leave, LEAVE_GRACE_MS);
        self.pointer_x = None;
        self.state.set_hovered(None);
        self.retarget_icons();
    }

    fn leave_grace_elapsed(&mut self) {
        if self.cursor_is_on_us() {
            // The dock arrived under a pointer that did not move since.
            let (x, y) = self.cursor_on_canvas();
            if self.pointer_x.is_none() && !self.cursor_is_on_popover() {
                self.dock_pointer_moved(x, y);
            }
            return;
        }
        self.pointer_x = None;
        if self.state.preview().is_some() {
            self.close_popover();
        }
        self.state.leave_grace_elapsed();
        self.retarget_icons();
    }

    // ----- popover --------------------------------------------------------

    fn open_preview(&mut self, key: &str) {
        if self.state.open(Popover::Preview(key.to_owned())) {
            self.sync_popover();
            self.dirty = true;
        }
    }

    /// Opens what was asked for by a click, or closes it if it is open.
    fn toggle(&mut self, popover: Popover) {
        if self.state.popover() == Some(&popover) {
            self.close_popover();
            return;
        }
        self.window.stop_timer(TimerId::PreviewIntent);
        self.stop_eyedropper();
        self.hand_off = None;
        // The dock never takes the focus, so Windows would leave them open.
        system_controls::close_tray();
        if popover == Popover::Overview && self.state.can_summon() {
            self.refresh_windows(false);
            let windows = self.open_windows();
            self.overview
                .begin(OverviewState::new(windows, self.foreground));
        }
        if self.state.summon(popover) {
            self.sync_popover();
            self.behind_popover = win_tracker::foreground_window();
            // An icon under the pointer could reach the popover.
            self.retarget_icons();
        }
    }

    fn close_popover(&mut self) {
        if self.state.close_popover() {
            self.sync_popover();
            self.retarget_icons();
        }
    }

    /// Opens, updates or closes the windows above the dock to match the state.
    fn sync_popover(&mut self) {
        let popover = self.state.popover().cloned();
        if !matches!(popover, Some(Popover::Preview(_)))
            && self.preview.window().has_gpu_resources()
        {
            self.preview.hide();
            self.dirty = true;
        }
        if popover != Some(Popover::ControlCenter)
            && self.control_center.window().has_gpu_resources()
        {
            self.hide_control_center();
        }
        if popover != Some(Popover::Calendar) && self.calendar.window().has_gpu_resources() {
            self.calendar.hide();
            self.popover_was_closed();
        }
        let is_menu = match popover {
            Some(Popover::PowerMenu | Popover::AppMenu(_)) => true,
            Some(Popover::Launcher) => self.item_menu.is_some(),
            _ => false,
        };
        if !is_menu && self.menu.window().has_gpu_resources() {
            self.item_menu = None;
            self.menu.hide();
            self.popover_was_closed();
        }
        if popover != Some(Popover::Project) && self.project.window().has_gpu_resources() {
            self.project.hide();
            self.displays = None;
            self.popover_was_closed();
        }
        if popover != Some(Popover::Clipboard) && self.clipboard.window().has_gpu_resources() {
            self.clipboard.hide();
            self.popover_was_closed();
        }
        if popover != Some(Popover::Launcher) && self.launcher.window().has_gpu_resources() {
            self.hide_launcher();
        }
        if popover != Some(Popover::Switcher) && self.switcher.is_on() {
            self.hide_switcher();
        }
        if popover != Some(Popover::Overview) && self.overview.window().has_gpu_resources() {
            self.overview.hide();
            self.popover_was_closed();
        }
        let shown = match popover {
            None => return,
            Some(Popover::Preview(key)) => self.show_preview(&key),
            Some(popover @ Popover::ControlCenter) => {
                if !self.control_center.window().is_open() {
                    self.wake_controls();
                    tracing::debug!(view = ?self.control_center.view(), "the Control Center opens");
                }
                let place = self.popover_place(&popover, self.viewport().0 / 2.0);
                let content = content(
                    &self.config,
                    &self.controls,
                    &self.power,
                    &self.playing,
                    &self.keep_awake,
                    &self.found,
                );
                self.control_center.show(&self.renderer, &place, &content)
            }
            Some(popover @ Popover::Calendar) => {
                let place = self.popover_place(&popover, self.viewport().0 / 2.0);
                let look = clock_look(&self.config);
                self.calendar
                    .show(&self.renderer, &place, &clock::now(), look)
            }
            Some(Popover::Launcher) => return self.show_launcher(),
            Some(popover @ Popover::Project) => {
                let window = window_id(self.window.hwnd());
                let displays = self
                    .displays
                    .get_or_insert_with(|| DisplaySwitch::start(Some(window)))
                    .read();
                let place = self.popover_place(&popover, self.viewport().0 / 2.0);
                self.project.show(&self.renderer, &place, displays)
            }
            Some(popover @ Popover::Clipboard) => {
                let place = self.popover_place(&popover, self.viewport().0 / 2.0);
                let room = self.thumbnail_room();
                if let Some(pins) = &mut self.pins {
                    if !self.clipboard.window().is_open() {
                        pins.show_all(&self.copies, room);
                    }
                }
                let renderer = &mut self.renderer;
                self.clipboard.show(renderer, &place, &self.copies)
            }
            Some(popover @ Popover::Switcher) => {
                let place = self.popover_place(&popover, self.viewport().0 / 2.0);
                self.switcher.show(&self.renderer, &place)
            }
            Some(Popover::Overview) => return self.show_overview(),
            Some(menu @ (Popover::PowerMenu | Popover::AppMenu(_))) => self.show_menu(&menu),
        };
        self.popover_shown(shown);
    }

    fn popover_shown(&mut self, shown: Result<()>) {
        match shown {
            Ok(()) => {
                self.look_ahead_of_popover();
                // At once, because only a window that can be seen may take the focus.
                self.draw_popover();
            }
            Err(error) => {
                self.close_popover();
                self.recover_from(&error);
            }
        }
    }

    /// The space above the dock, for a popover that is centered on `anchor_x`.
    fn popover_place(&self, popover: &Popover, anchor_x: f32) -> Placement {
        let dpi = self.monitor.dpi_scale();
        let canvas_top = self.canvas.top - self.monitor.bounds.top;
        let bottom = popover_bottom(&self.state, &self.frame, self.viewport(), popover);
        Placement {
            monitor: self.monitor,
            anchor_x,
            // Rounded like the top edge of the pill.
            bottom: canvas_top as f32 / dpi + (bottom * dpi).floor() / dpi,
            scale: readable_scale(self.layout.scale),
            dock: self.window.hwnd(),
        }
    }

    fn show_preview(&mut self, key: &str) -> Result<()> {
        let Some(index) = self.state.index_of(key) else {
            return Ok(());
        };
        let popover = Popover::Preview(key.to_owned());
        let place = self.popover_place(&popover, self.rest_centers()[index]);
        let item = &self.state.items()[index];
        self.preview.show(
            &self.renderer,
            &place,
            item.key(),
            item.name(),
            &item.windows,
        )
    }

    fn preview_clicked(&mut self, x: i32, y: i32) {
        match self.preview.hit_test(x, y) {
            Some(PopoverHit::Card(index)) => {
                if let Some(id) = self.preview.window_at(index) {
                    self.show_window(id);
                }
            }
            // The window event that follows updates the preview.
            Some(PopoverHit::Close(index)) => {
                if let Some(id) = self.preview.window_at(index) {
                    win_tracker::close_window(id);
                }
            }
            None => {}
        }
    }

    // ----- open windows ---------------------------------------------------

    /// All of them, the one that was used last first.
    fn open_windows(&self) -> Vec<OpenWindow> {
        let mut windows = open_windows::collect(&self.windows, self.state.items());
        self.recent.sort(&mut windows);
        windows
    }

    /// A window was opened, closed or renamed while something shows all of them.
    fn refresh_open_windows(&mut self) {
        let windows = self.open_windows();
        if let Some(state) = self.switcher.state() {
            if !state.refresh(windows) {
                self.state.close_popover();
            }
        } else if let Some(state) = self.overview.state() {
            state.refresh(windows);
        }
    }

    /// Closes what is open above the dock and brings a window to the front.
    fn show_window(&mut self, id: WindowId) {
        self.close_popover();
        // After Alt+Tab, the pointer may still rest on an icon. That is no new visit, which
        // would open a preview.
        if self.pointer_x.is_none() {
            self.state.leave_grace_elapsed();
        }
        self.bring_back(id);
    }

    /// Alt+Tab, or a key that was pressed while Alt is still held.
    fn switch(&mut self, key: SwitchKey, is_repeated: bool) {
        // As for the Windows key, or the chosen window could not take the focus.
        system_controls::press_unassigned_key();
        let Some(state) = self.switcher.state() else {
            if matches!(key, SwitchKey::Next | SwitchKey::Previous) {
                self.open_switcher(key == SwitchKey::Previous);
            }
            return;
        };
        match key {
            SwitchKey::Next => state.step(true, is_repeated),
            SwitchKey::Previous => state.step(false, is_repeated),
            SwitchKey::Up => self.switcher.step_row(Key::Up),
            SwitchKey::Down => self.switcher.step_row(Key::Down),
            // The window event that follows takes its card away.
            SwitchKey::Close => {
                if let Some(id) = self.switcher.chosen() {
                    win_tracker::close_window(id);
                }
            }
            SwitchKey::Cancel => return self.close_popover(),
            SwitchKey::Commit => return self.switcher_used(self.switcher.chosen().map(Wish::Open)),
        }
        self.render_popover();
    }

    fn open_switcher(&mut self, is_backwards: bool) {
        self.refresh_windows(false);
        let windows = self.open_windows();
        let Some(state) = SwitcherState::new(windows, self.foreground, is_backwards) else {
            return;
        };
        self.toggle(Popover::Switcher);
        if self.state.popover() == Some(&Popover::Switcher) {
            self.switcher.begin(state);
            self.window.start_timer(TimerId::Switcher, SWITCHER_MS);
        }
    }

    /// Alt is still held, or it went up where the hook sees nothing.
    fn look_at_alt(&mut self) {
        match self.switcher.state().map(|state| state.look(is_alt_held())) {
            Some(Moment::Appear) => self.sync_popover(),
            Some(Moment::Cancel) => self.close_popover(),
            Some(Moment::Nothing) => {}
            None => self.window.stop_timer(TimerId::Switcher),
        }
    }

    fn hide_switcher(&mut self) {
        let was_seen = self.switcher.window().has_gpu_resources();
        self.switcher.hide();
        self.window.stop_timer(TimerId::Switcher);
        if was_seen {
            self.popover_was_closed();
        }
    }

    fn switcher_used(&mut self, wish: Option<Wish>) {
        match wish {
            Some(Wish::Open(id)) => self.show_window(id),
            // The window event that follows takes its card away.
            Some(Wish::Close(id)) => win_tracker::close_window(id),
            None => {}
        }
        self.render_popover();
    }

    fn show_overview(&mut self) {
        let is_open = self.overview.window().is_open();
        let place = self.popover_place(&Popover::Overview, self.viewport().0 / 2.0);
        let shown = self.overview.show(&self.renderer, &place);
        self.popover_shown(shown);
        if !is_open && self.overview.window().is_open() {
            self.overview.take_focus();
        }
    }

    fn overview_used(&mut self, reaction: overview_window::Reaction) {
        use overview_window::Reaction;
        match reaction {
            Reaction::Nothing => {}
            Reaction::Changed => self.render_popover(),
            Reaction::Open(id) => self.show_window(id),
            // The window event that follows takes its card away.
            Reaction::Close(id) => win_tracker::close_window(id),
            Reaction::Desktops => {
                self.close_popover();
                system_controls::show_desktops();
            }
            Reaction::Leave => self.close_popover(),
        }
    }

    // ----- minimized windows ----------------------------------------------

    /// Windows says nothing of where a minimized window was, so the dock remembers it.
    fn note_place(&mut self, id: WindowId) {
        if let Some(place) = win_tracker::visible_frame(id) {
            self.places.seen(id, place);
        }
    }

    /// Windows animates windows that are minimized whenever the dock does not.
    fn sync_animation(&mut self) {
        let is_wanted = self.config.minimize_animation;
        let can_play =
            self.state.can_summon() && !self.power.is_saving() && anim_guard::has_animations();
        self.animation_guard.sync(is_wanted, can_play);
        self.hooks.watch_presses(self.animation_guard.is_held());
        if !(is_wanted && can_play) {
            self.end_flow();
        }
    }

    /// The picture of the window comes first, so that nobody sees the window go.
    fn minimize(&mut self, id: WindowId) {
        if !self.flow(id, Direction::In, false) {
            win_tracker::minimize_window(id);
        }
    }

    /// Brings a window to the front. A minimized one flows out of its icon before that.
    fn bring_back(&mut self, id: WindowId) {
        let is_away = win_tracker::is_minimized(id) || self.flows(id).is_some();
        if !(is_away && self.flow(id, Direction::Out, false)) {
            win_tracker::activate_window(id);
        }
    }

    /// Whether this window is on its way, and where to.
    fn flows(&self, id: WindowId) -> Option<Direction> {
        let genie = self.genie.as_ref();
        let genie = genie.filter(|genie| genie.is_started() && genie.window_id() == id);
        genie.map(GenieWindow::direction)
    }

    /// What a click on the icon of a window does with it: the one in front goes, and one
    /// that is minimized comes back. Any other one is only brought to the front.
    fn way_of(&self, id: WindowId) -> Option<Direction> {
        let is_in_front = win_tracker::foreground_window() == Some(id);
        match self.flows(id) {
            Some(Direction::In) => Some(Direction::Out),
            Some(Direction::Out) => Some(Direction::In),
            None if win_tracker::is_minimized(id) => Some(Direction::Out),
            None => is_in_front.then_some(Direction::In),
        }
    }

    /// An icon is held down. What a click does to its window can get ready now.
    fn expect_click(&mut self, index: usize) {
        if let Some(UiAction::ToggleWindow(id)) = self.state.click_action(index) {
            if let Some(direction) = self.way_of(id) {
                self.get_ready(id, direction);
            }
        }
    }

    /// Gets the picture of a window that will probably go, or come back, in a moment.
    /// Nobody sees that, and it is forgotten soon if nothing happens.
    fn get_ready(&mut self, id: WindowId, direction: Direction) {
        /// Longer than anybody holds a button down before a click.
        const FORGOTTEN_MS: u32 = 1000;
        if self.genie.as_ref().is_some_and(GenieWindow::is_started) {
            return; // It can only turn around.
        }
        self.end_flow();
        self.note_place(id);
        let Some(journey) = self.journey(id, direction) else {
            return;
        };
        if !self.animation_guard.check() {
            return;
        }
        let dock = self.window.hwnd();
        match GenieWindow::prepare(&self.renderer, self.queue.clone(), journey, dock) {
            Ok(genie) => {
                self.genie = Some(genie);
                self.window.start_timer(TimerId::Genie, FORGOTTEN_MS);
            }
            Err(error) => self.recover_from(&error),
        }
    }

    /// Windows were minimized, perhaps by the button in their title bar. The dock hears
    /// of its own ones as well.
    fn windows_minimized(&mut self) {
        /// Nobody clicks that fast. Windows can minimize all of them at once, and that
        /// has to stay quick.
        const ALL_AT_ONCE: Duration = Duration::from_millis(150);
        let minimized = win_tracker::take_minimized();
        let last = self.last_minimized.replace(Instant::now());
        let is_alone = last.is_none_or(|last| last.elapsed() > ALL_AT_ONCE);
        match minimized[..] {
            [id] if is_alone || self.flows(id).is_some() => {
                self.flow(id, Direction::In, true);
            }
            _ => self.end_flow(),
        }
    }

    /// Lets a window flow into its icon, or out of it. Returns whether it does. `is_asked`
    /// is whether the window goes already. Otherwise, `follow` tells it what it has to do.
    fn flow(&mut self, id: WindowId, direction: Direction, is_asked: bool) -> bool {
        let genie = self.genie.as_mut();
        match genie.filter(|genie| genie.window_id() == id) {
            Some(genie) if genie.is_started() => {
                let cue = genie.turn(direction);
                self.follow(id, cue);
                return true;
            }
            Some(genie) if genie.direction() == direction => {}
            _ => {
                self.end_flow(); // Of another window. There is never more than one.
                self.get_ready(id, direction);
            }
        }
        let genie = self.genie.as_mut();
        genie.map(|genie| genie.start(is_asked)).is_some()
    }

    /// `None` for a window without an icon, or without a place on this screen.
    fn journey(&self, window: WindowId, direction: Direction) -> Option<Journey> {
        let index = self.state.owner_of(window)?;
        let item = &self.state.items()[index];
        let title = item.windows.iter().find(|own| own.id == window);
        let place = self.places.of(window);
        let place = place.or_else(|| win_tracker::resting_place(window, &self.monitor))?;
        let monitor = self.monitor.bounds;
        let icon = self.icon_on_screen(index)?;
        let dock = resting_bounds(&self.state, &self.frame, self.viewport());
        can_flow(&place, &monitor).then(|| Journey {
            window,
            direction,
            place,
            icon,
            room: RectPx {
                left: icon.left - icon.width(),
                top: self.on_screen(&dock).top.min(icon.top),
                right: icon.right + icon.width(),
                bottom: monitor.bottom,
            },
            monitor,
            dpi_scale: self.monitor.dpi_scale(),
            app: (item.key().to_owned(), item.name().to_owned()),
            title: title.map(|own| own.title.clone()).unwrap_or_default(),
        })
    }

    /// Where an icon is now, also while the dock slides or is below the edge.
    fn icon_on_screen(&self, index: usize) -> Option<RectPx> {
        self.layout
            .icons
            .get(index)
            .map(|icon| self.on_screen(icon))
    }

    /// The next frame of the window that is on its way.
    fn flow_on(&mut self, dt: f32) {
        if let Some(mut past) = self.past_genie.take() {
            past.tick(&mut self.renderer, dt, None);
            // One of them has to, or Windows would see only the last of the empty frames.
            let waits = self.genie.is_none() && !self.has_something_to_draw();
            self.renderer.set_waiting(waits);
            let is_drawn = past.render(&mut self.renderer).is_ok();
            self.past_genie = Some(past).filter(|past| is_drawn && !past.is_over());
        }
        let Some(mut genie) = self.genie.take() else {
            return;
        };
        let id = genie.window_id();
        let index = self.state.owner_of(id);
        let icon = index.and_then(|index| self.icon_on_screen(index));
        let mut cue = genie.tick(&mut self.renderer, dt, icon);
        self.renderer.set_waiting(!self.has_something_to_draw());
        let drawn = genie.render(&mut self.renderer);
        if genie.is_over() {
            cue = cue.or(genie.owed());
            drop(genie);
            self.trim_soon();
        } else {
            self.genie = Some(genie);
        }
        self.last_draw = Instant::now();
        self.follow(id, cue);
        if let Err(error) = drawn {
            self.recover_from(&error);
        }
    }

    /// Something has to happen at this moment of the flow.
    fn follow(&mut self, id: WindowId, cue: Option<Cue>) {
        match cue {
            Some(Cue::Leave) => win_tracker::minimize_window(id),
            Some(Cue::Catch) => self.state.catch(id),
            Some(Cue::Return) => {
                // The click that asked for it was a moment ago. Only who got the last
                // input can give the focus to another window.
                system_controls::press_unassigned_key();
                win_tracker::activate_window(id);
            }
            None => {}
        }
    }

    /// The picture of a window goes at once. The window itself comes back if it has to.
    fn end_flow(&mut self) {
        if let Some(mut genie) = self.genie.take() {
            self.follow(genie.window_id(), genie.owed());
            genie.clear();
            self.past_genie = Some(genie).filter(|genie| !genie.is_over());
            self.trim_soon();
        }
    }

    // ----- control center -------------------------------------------------

    /// The Control Center opens. Its workers look at everything once more.
    fn wake_controls(&mut self) {
        if let Some(system) = &self.system {
            system.refresh();
        }
        self.look_at_power();
        if self.config.control_center_media {
            let window = window_id(self.window.hwnd());
            let media = self
                .media
                .get_or_insert_with(|| MediaWatch::start(Some(window)));
            media.wake();
        }
    }

    /// Shows a page in the place of the cards, or the cards again. What a page needs
    /// from Windows exists as long as the page is open.
    fn turn_to(&mut self, view: ControlView) {
        if !self.control_center.window().is_open() || view == self.control_center.view() {
            return;
        }
        self.close_pages();
        let window = Some(window_id(self.window.hwnd()));
        match view {
            ControlView::Main => {}
            ControlView::WiFi => {
                let wifi = self.joining.take();
                let wifi = wifi.unwrap_or_else(|| WifiScan::start(window));
                wifi.scan();
                self.wifi = Some(wifi);
            }
            ControlView::Bluetooth => {
                let bluetooth = BluetoothDevices::start(window);
                bluetooth.look();
                self.bluetooth = Some(bluetooth);
            }
            ControlView::Sound => self.mixer = Some(AudioMixer::start(window)),
            ControlView::Battery => {} // See `sync_vitals`.
        }
        let content = content(
            &self.config,
            &self.controls,
            &self.power,
            &self.playing,
            &self.keep_awake,
            &self.found,
        );
        tracing::debug!(?view, "the Control Center turns");
        let turned = self.control_center.turn_to(view, &self.renderer, &content);
        self.sync_vitals();
        self.popover_shown(turned);
    }

    /// Ends what the pages of the Control Center have started.
    fn close_pages(&mut self) {
        if let Some(wifi) = self.wifi.take() {
            self.joining = Some(wifi).filter(|wifi| wifi.read().activity.is_joining);
            self.found.networks = wifi_scan::Report::default();
            self.trim_soon();
        }
        if self.bluetooth.take().is_some() {
            self.found.paired = bluetooth_devices::Report::default();
            self.trim_soon();
        }
        if self.mixer.take().is_some() {
            self.found.sounds = MixerState::default();
            self.release_icons();
            self.trim_soon();
        }
    }

    fn hide_control_center(&mut self) {
        self.close_pages();
        self.control_center.hide(&mut self.renderer);
        self.sync_vitals();
        if let Some(system) = &self.system {
            system.rest();
        }
        if let Some(media) = &self.media {
            media.rest();
        }
        self.popover_was_closed();
    }

    /// After a popover that was opened by a click, not by the pointer.
    fn popover_was_closed(&mut self) {
        // The dock was held up. It may hide again, unless the pointer is on it.
        self.window.start_timer(TimerId::Leave, LEAVE_GRACE_MS);
        self.trim_soon();
        self.dirty = true;
    }

    /// Takes what the workers have found.
    fn receive_reports(&mut self) {
        let seen = self.backdrop.as_ref().map(Backdrop::take);
        for seen in seen.unwrap_or_default() {
            self.light_seen(seen);
        }
        let mut is_new = false;
        if let Some(system) = &self.system {
            let report = system.read();
            let now = Instant::now();
            let notice = self.notices.take(report.changes, &report.status, now);
            is_new |= self.controls.update(report.status, report.handled);
            if let Some(notice) = notice {
                self.show_change(notice);
            }
        }
        if let Some(media) = &self.media {
            let playing = media.read();
            is_new |= playing != self.playing;
            self.playing = playing;
        }
        if is_new {
            self.sync_island();
        }
        if let Some(wifi) = &self.wifi {
            let mut networks = wifi.read();
            if self.control_center.is_typing() {
                networks.hold_still(&self.found.networks);
            }
            is_new |= networks != self.found.networks;
            self.found.networks = networks;
        }
        self.joining = self
            .joining
            .take()
            .filter(|wifi| wifi.read().activity.is_joining);
        if let Some(bluetooth) = &self.bluetooth {
            let paired = bluetooth.read();
            if paired.activity.refused.is_some() {
                return self.control_clicked(Control::BluetoothSettings);
            }
            is_new |= paired != self.found.paired;
            self.found.paired = paired;
        }
        if let Some(mixer) = &self.mixer {
            is_new |= self.found.sounds.update(mixer.read());
            if self.found.sounds.take_refusal() {
                return self.control_clicked(Control::SoundSettings);
            }
            self.request_icons();
        }
        if let Some(vitals) = &self.vitals {
            let vitals = vitals.read();
            is_new |= self.power.update(vitals, power::read());
            self.sync_island();
            if self.power.refusal().is_some() {
                self.turn_to(ControlView::Battery); // It says why, and where else to go.
            }
            // Not before that, because it may forget the refusal.
            self.sync_vitals();
        }
        if is_new {
            self.render_popover();
        }
        self.receive_copies();
        self.receive_pins();
        if let Some(displays) = &self.displays {
            if self.project.update(displays.read()) {
                self.close_popover();
            } else {
                self.render_popover();
            }
        }
        let installed = self.launcher_index.installed();
        let files = self.local_files.as_ref().map(LocalFiles::files);
        let files = files.unwrap_or_default();
        let has_new_apps = !Arc::ptr_eq(&installed.apps, &self.installed.apps);
        let has_new_files = files != self.files;
        self.files = files;
        if has_new_apps {
            // Listing them leaves a lot of the shell behind.
            self.trim_soon();
            self.apps_listed(installed);
        }
        if (has_new_apps || has_new_files) && self.launcher.window().is_open() {
            self.sync_popover();
        }
    }

    /// There is a new list of what is installed. It says as well which app the window of a
    /// web app belongs to.
    fn apps_listed(&mut self, installed: Installed) {
        self.tracker.set_installed(installed.identities.clone());
        if self.store.adopt(&installed.identities) {
            if let Err(error) = self.store.save() {
                tracing::error!(%error, "cannot save dock.json");
            }
            self.reconcile();
        }
        self.installed = installed;
        self.refresh_windows(false);
        self.dirty = true;
    }

    fn sync_island(&mut self) {
        let controls = island_symbols(self.controls.status());
        let power = self.power.power();
        let shows_percent = self.config.dock_battery_percent;
        let island = &mut self.island;
        let before = (island.controls, island.power, island.shows_percent);
        if before != (controls, power, shows_percent) {
            (island.controls, island.power) = (controls, power);
            island.shows_percent = shows_percent;
            self.dirty = true;
        }
        if self.state.set_battery_label(power.summary()) {
            self.measure_label();
        }
    }

    // ----- battery --------------------------------------------------------

    /// Shows what Windows says about the power supply now.
    fn look_at_power(&mut self) {
        let is_plugged_in = |battery: Option<Battery>| battery.map(|battery| battery.plugged_in);
        let before = self.power.battery();
        if self.power.set_power(power::read()) {
            self.sync_island();
            self.render_popover();
        }
        let battery = self.power.battery();
        if is_plugged_in(battery) != is_plugged_in(before) {
            self.notices.stir(Instant::now()); // Windows changes the brightness now.
        }
        if battery.is_some() != before.is_some() {
            self.place_dock();
        }
    }

    fn vitals(&mut self) -> &mut PowerVitals {
        let window = window_id(self.window.hwnd());
        let file = &self.saver_file;
        self.vitals
            .get_or_insert_with(|| PowerVitals::start(Some(window), file.clone()))
    }

    /// Looks at the memory and the power mode only while somebody can see them, and lets
    /// the thread end when it has finished what the user wants.
    fn sync_vitals(&mut self) {
        let is_shown = self.control_center.window().is_open()
            && self.control_center.view() == ControlView::Battery;
        if is_shown {
            self.vitals().watch(true);
        } else if let Some(vitals) = &mut self.vitals {
            vitals.watch(false);
            if vitals.is_idle() {
                self.vitals = None;
                self.power.forget_vitals();
            }
        }
        // The Control Center has a button of its own if there is no battery on the dock.
        let has_button = self.layout.zone(DockTarget::Battery).is_some();
        self.dirty |= self.state.set_shows_battery(is_shown && has_button);
    }

    /// The battery is charged, or full. What the dock has changed about Energy Saver ends.
    fn settle_saver(&mut self) {
        let is_plugged_in = self.power.battery().is_none_or(|b| b.plugged_in);
        let is_over = is_plugged_in && !self.power.is_saving();
        if is_over && power_vitals::has_loan(&self.saver_file) {
            self.vitals().settle();
        }
    }

    /// Opens the page about the battery, or closes it if it is open.
    fn toggle_battery(&mut self) {
        if !self.config.enable_control_center {
            self.close_popover();
            return win_tracker::open(POWER_SETTINGS);
        }
        let (page, first) = (ControlView::Battery, ControlView::Main);
        if self.control_center.window().is_open() && self.control_center.view() != page {
            return self.turn_to(page);
        }
        self.begin_with(page);
        self.toggle(Popover::ControlCenter);
        self.begin_with(first); // Only if it did not open.
        self.sync_vitals();
    }

    fn begin_with(&mut self, view: ControlView) {
        let content = content(
            &self.config,
            &self.controls,
            &self.power,
            &self.playing,
            &self.keep_awake,
            &self.found,
        );
        self.control_center.begin_with(view, &content);
    }

    // ----- what the pointer does in the control center --------------------

    /// Follows the pointer in the Control Center.
    fn control_center_used(&mut self, mut is_new: bool, command: Option<Command>) {
        match command {
            Some(Command::Change(change)) => is_new |= self.change_system(change),
            Some(Command::Mix(change)) => is_new |= self.change_sound(change),
            Some(Command::Click(control)) => self.control_clicked(control),
            None => {}
        }
        if is_new {
            self.render_popover();
        }
    }

    /// Returns whether something looks different.
    fn change_system(&mut self, change: Change) -> bool {
        let Some(system) = &mut self.system else {
            return false;
        };
        let number = system.change(change);
        let is_new = self.controls.request(number, change);
        self.sync_island();
        is_new
    }

    /// The same for an app or an output.
    fn change_sound(&mut self, change: MixerChange) -> bool {
        let Some(mixer) = &self.mixer else {
            return false;
        };
        mixer.change(self.found.sounds.request(change), change);
        true
    }

    fn control_clicked(&mut self, control: Control) {
        if let Some(change) = control.change(self.controls.status()) {
            self.change_system(change);
            return;
        }
        let command = match control {
            Control::Previous => Some(MediaCommand::Previous),
            Control::PlayPause => Some(MediaCommand::PlayPause),
            Control::Next => Some(MediaCommand::Next),
            _ => None,
        };
        if let Some(command) = command {
            if let Some(media) = &self.media {
                media.send(command);
            }
            return;
        }
        match control {
            Control::Mute | Control::Volume | Control::Brightness | Control::AppVolume(_) => return,
            Control::KeepAwake => {
                self.keep_awake = match self.keep_awake.take() {
                    Some(_) => None,
                    None => KeepAwake::start(),
                };
                return self.render_popover();
            }
            Control::Project => return self.toggle(Popover::Project),
            // Without a radio, the page says what is wrong.
            Control::Wifi | Control::Networks => return self.turn_to(ControlView::WiFi),
            Control::Bluetooth | Control::BluetoothDevices => {
                return self.turn_to(ControlView::Bluetooth);
            }
            Control::Sounds => return self.turn_to(ControlView::Sound),
            Control::Battery => return self.turn_to(ControlView::Battery),
            Control::EnergySaver => {
                let on = !self.power.is_saving();
                let number = self.vitals().switch_saver(on);
                self.power.request_saver(number, on);
                self.sync_island();
                return self.render_popover();
            }
            Control::Mode(mode) => {
                let number = self.vitals().choose_mode(mode);
                self.power.request_mode(number, mode);
                return self.render_popover();
            }
            Control::Back => return self.turn_to(ControlView::Main),
            Control::Output(id) => {
                self.change_sound(MixerChange::Output(id));
                return self.render_popover();
            }
            Control::AppMute(id) => {
                if let Some(app) = self.found.sounds.app(id) {
                    self.change_sound(MixerChange::Muted(id, !app.is_muted));
                }
                return self.render_popover();
            }
            Control::Rescan => {
                if let Some(wifi) = &self.wifi {
                    wifi.scan();
                }
                if let Some(bluetooth) = &self.bluetooth {
                    bluetooth.look();
                }
                return;
            }
            Control::Disconnect => {
                if let Some(wifi) = &self.wifi {
                    wifi.disconnect();
                }
                return;
            }
            Control::Device(id) if self.choose_device(id) => {
                self.receive_reports();
                return self.render_popover();
            }
            Control::Network(ssid) if self.choose_network(ssid) => {
                self.receive_reports();
                return self.render_popover();
            }
            Control::Join => {
                if let Some((ssid, password)) = self.control_center.take_password() {
                    if let Some(wifi) = &self.wifi {
                        wifi.join(ssid, password);
                    }
                }
                self.receive_reports();
                return self.render_popover();
            }
            Control::CancelPassword => {
                self.control_center.stop_typing();
                self.receive_reports(); // The list may move again.
                return self.render_popover();
            }
            Control::ShowPassword => {
                self.control_center.turn_password_shown();
                return self.render_popover();
            }
            Control::Password => return,
            _ => {}
        }
        // Everything else happens outside of the Control Center.
        self.close_popover();
        let open = win_tracker::open;
        match control {
            Control::Screenshot => open("ms-screenclip:"),
            // For example with an account. Windows asks for it there.
            Control::Network(_) | Control::WifiSettings => open("ms-settings:network-wifi"),
            Control::LocationSettings => open("ms-settings:privacy-location"),
            Control::SoundSettings => open("ms-settings:sound"),
            Control::PowerSettings => open(POWER_SETTINGS),
            Control::Device(_) | Control::BluetoothSettings => open("ms-settings:bluetooth"),
            Control::Lock => system_controls::lock_screen(),
            Control::Sleep => self.sleep(),
            Control::Settings => self.open_settings(Tab::General),
            _ => {}
        }
    }

    /// Connects to a network, or asks for its password in place. Returns `false` if only
    /// the settings of Windows can go on.
    fn choose_network(&mut self, ssid: Ssid) -> bool {
        let Networks::Found(networks) = &self.found.networks.networks else {
            return false;
        };
        let network = networks.iter().find(|network| network.ssid == ssid);
        let (Some(network), Some(wifi)) = (network, &self.wifi) else {
            return false;
        };
        if network.needs_password() {
            return network.security.takes_password() && self.control_center.ask_password(network);
        }
        self.control_center.stop_typing();
        wifi.connect(ssid);
        true
    }

    /// Connects a Bluetooth device, or disconnects it. Returns `false` if only the
    /// settings of Windows can go on.
    fn choose_device(&mut self, id: u32) -> bool {
        let (Devices::Found(devices), Some(bluetooth)) =
            (&self.found.paired.devices, &self.bluetooth)
        else {
            return false;
        };
        let device = devices.iter().find(|device| device.id == id);
        let device = device.filter(|device| device.can_connect);
        if let Some(device) = device {
            bluetooth.connect(id, !device.is_connected);
        }
        device.is_some()
    }

    // ----- settings -------------------------------------------------------

    /// Shows a page of the settings, in front of everything but the dock.
    fn open_settings(&mut self, tab: Tab) {
        self.close_popover();
        if let Some(settings) = &mut self.settings {
            settings.show_tab(tab);
            settings.activate();
            self.settings_dirty = true;
            return;
        }
        let dock = resting_bounds(&self.state, &self.frame, self.viewport());
        let canvas_top = self.canvas.top - self.monitor.bounds.top;
        let opened = SettingsWindow::open(
            &self.renderer,
            self.queue.clone(),
            &self.monitor,
            canvas_top as f32 / self.monitor.dpi_scale() + dock.y,
            tab,
            &self.config,
        );
        match opened {
            Ok(mut settings) => {
                settings.set_status(self.settings_status());
                self.settings = Some(settings);
                self.settings_dirty = true;
                self.render_settings();
                if let Some(settings) = &self.settings {
                    settings.activate();
                }
            }
            Err(error) => self.recover_from(&error),
        }
    }

    /// Destroys the window of the settings, and with it everything that they needed.
    fn close_settings(&mut self) {
        if self.settings.take().is_none() {
            return;
        }
        self.save_config();
        self.sync_shortcuts();
        self.state.set_held(false);
        // The canvas may have grown for them.
        let hidden = self.taskbar_guard.is_some();
        let room = IslandRoom::default();
        let canvas = dock_place(&self.config, &self.monitor, hidden, room, false).1;
        if canvas != self.canvas {
            self.place_dock();
        }
        self.popover_was_closed();
    }

    fn settings_status(&self) -> settings_window::Status {
        settings_window::Status {
            autostart: tray::autostart_enabled(),
            taskbar_hidden: self.taskbar_guard.is_some(),
            problems: Shortcut::ALL.map(|shortcut| self.shortcuts.problem(shortcut)),
        }
    }

    /// Something was clicked, typed or scrolled in the settings.
    fn use_settings(&mut self, act: impl FnOnce(&mut SettingsWindow) -> settings_window::Reaction) {
        use settings_window::Reaction;
        let Some(settings) = &mut self.settings else {
            return;
        };
        match act(settings) {
            Reaction::Nothing => return,
            Reaction::Changed | Reaction::Applied => {}
            Reaction::Close => return self.close_settings(),
            Reaction::OpenFolder => self.open_config_folder(),
            Reaction::SetAutostart(on) => {
                if let Err(error) = tray::set_autostart(on) {
                    tracing::error!(%error, "cannot change autostart");
                }
            }
        }
        // They are free as long as the settings wait for a new one.
        self.sync_shortcuts();
        self.refresh_settings();
    }

    /// Shows in the settings what has changed elsewhere.
    fn refresh_settings(&mut self) {
        let status = self.settings_status();
        if let Some(settings) = &mut self.settings {
            settings.set_status(status);
            self.settings_dirty = true;
        }
    }

    fn render_settings(&mut self) {
        if !std::mem::take(&mut self.settings_dirty) {
            return;
        }
        let Some(settings) = &mut self.settings else {
            return;
        };
        let sample = Sample {
            items: self.state.items(),
            island: &self.island,
        };
        self.renderer.set_dark_ink(self.ink.share());
        let rendered = settings.render(&mut self.renderer, &sample);
        self.last_draw = Instant::now();
        if let Err(error) = rendered {
            self.recover_from(&error);
        }
    }

    /// The dock follows the settings at once, and the file when they are left alone.
    fn preview_config(&mut self, config: Config) {
        self.apply_config(config);
        self.refresh_settings();
        self.window.start_timer(TimerId::SaveConfig, SAVE_DELAY_MS);
    }

    fn open_config_folder(&self) {
        match (
            config::ensure_exists(&self.config_path),
            self.config_path.parent(),
        ) {
            (Ok(()), Some(folder)) => win_tracker::open(&folder.to_string_lossy()),
            (Ok(()), None) => {}
            (Err(error), _) => tracing::error!(%error, "cannot create config.toml"),
        }
    }

    /// The Control Center and the calendar may stay open beside the settings, to see
    /// how they change. Below them, the settings could not be used.
    fn cursor_is_on_settings(&self) -> bool {
        let stays = matches!(
            self.state.popover(),
            Some(Popover::ControlCenter | Popover::Calendar)
        );
        let settings = self.settings.as_ref().filter(|_| stays);
        let Some(bounds) = settings.and_then(SettingsWindow::bounds) else {
            return false;
        };
        let mut popovers = self.popovers().into_iter();
        let is_covered = popovers.any(|popover| popover.bounds().intersects(&bounds));
        let (x, y) = cursor_position().unwrap_or_default();
        self.state.is_held() && !is_covered && bounds.contains(x, y)
    }

    // ----- launcher -------------------------------------------------------

    fn show_launcher(&mut self) {
        let is_open = self.launcher.window().is_open();
        let place = self.popover_place(&Popover::Launcher, self.viewport().0 / 2.0);
        let shown = self.launcher.show(
            &self.renderer,
            &place,
            self.store.pinned(),
            self.installed.apps.clone(),
            self.config
                .launcher_search_files
                .then(|| self.files.clone()),
            self.config.launcher_web_search != WebSearch::Off,
        );
        self.popover_shown(shown);
        self.request_icons();
        if !is_open && self.launcher.window().is_open() {
            self.launcher.take_focus();
            self.launcher_index.refresh();
            match &self.local_files {
                Some(files) => files.refresh(),
                None if self.config.launcher_search_files => {
                    let window = window_id(self.window.hwnd());
                    self.local_files = Some(LocalFiles::start(Some(window)));
                }
                None => {}
            }
        }
    }

    fn hide_launcher(&mut self) {
        self.launcher.hide();
        self.release_icons();
        self.popover_was_closed();
    }

    /// Something was typed, chosen or scrolled in the launcher.
    fn launcher_used(&mut self, reaction: Reaction) {
        match reaction {
            Reaction::Nothing => {}
            Reaction::Changed => {
                self.request_icons();
                self.render_popover();
            }
            Reaction::Close => self.close_popover(),
            Reaction::Menu => {
                let subject = self.launcher.subject(None);
                self.open_item_menu(subject);
            }
            Reaction::Use(action, choice) => self.use_found(action, choice),
        }
    }

    fn use_choice(&mut self, choice: launcher_popover::Choice) {
        use launcher_popover::Choice;
        match choice {
            Choice::Launch(app) => win_tracker::launch_app(&app),
            Choice::System(entry) => self.use_system_entry(entry),
            Choice::OpenFile(path) => win_tracker::open(&path.to_string_lossy()),
            Choice::Copy(result) => self.copy(&result),
            Choice::SearchWeb(query) => {
                if let Some(url) = self.config.launcher_web_search.url(&query) {
                    win_tracker::open(&url);
                }
            }
        }
    }

    fn use_system_entry(&mut self, entry: &'static SystemEntry) {
        match &entry.action {
            Action::Page(target) | Action::Tool(target, "") => win_tracker::open(target),
            Action::Tool(program, arguments) => {
                win_tracker::launch_program(std::slice::from_ref(program), arguments, false);
            }
            Action::PickColor => self.start_eyedropper(),
            Action::Lock => system_controls::lock_screen(),
            Action::Sleep => self.sleep(),
            Action::SignOut => system_controls::end_session(SessionEnd::SignOut),
            Action::Restart => system_controls::end_session(SessionEnd::Restart),
            Action::ShutDown => system_controls::end_session(SessionEnd::ShutDown),
        }
    }

    // ----- menus ----------------------------------------------------------

    fn show_menu(&mut self, menu: &Popover) -> Result<()> {
        let (anchor_x, entries) = match menu {
            Popover::AppMenu(key) => {
                let Some(index) = self.state.index_of(key) else {
                    return Ok(());
                };
                let item = &self.state.items()[index];
                let actions = app_actions::on_dock(item, may_end(item));
                (self.rest_centers()[index], app_menu(&actions))
            }
            _ => {
                let button = self.layout.launcher.unwrap_or(self.layout.pill);
                (button.center_x(), power_menu())
            }
        };
        let place = self.popover_place(menu, anchor_x);
        self.menu.show(&self.renderer, &place, None, entries)
    }

    /// The pointer or a key did something in the open menu.
    fn menu_used(&mut self, chosen: Option<glass_menu::Command>) {
        let Some(command) = chosen else {
            return self.render_popover();
        };
        if let Some(subject) = self.close_item_menu() {
            if let glass_menu::Command::App(action) = command {
                self.use_found(action, subject.choice);
            }
            return;
        }
        let app = match self.state.popover() {
            Some(Popover::AppMenu(key)) => self.state.index_of(key),
            _ => None,
        };
        let app = app.map(|index| self.state.items()[index].clone());
        self.close_popover();
        match (command, app) {
            (glass_menu::Command::App(action), Some(app)) => self.use_app(action, app),
            _ => self.run_power_command(command),
        }
    }

    /// Opens the menu of something in the launcher, which stays open below it and keeps the
    /// focus. Without anything, it only closes the one that is open.
    fn open_item_menu(&mut self, subject: Option<Subject>) {
        self.close_item_menu();
        let Some(subject) = subject else {
            return;
        };
        let place = self.popover_place(&Popover::Launcher, 0.0);
        let entries = app_menu(&subject.actions);
        let corner = Some(subject.corner);
        let shown = self.menu.show(&self.renderer, &place, corner, entries);
        self.item_menu = Some(subject);
        if let Err(error) = shown {
            self.close_popover();
            return self.recover_from(&error);
        }
        self.render_popover();
    }

    /// Returns what the menu was about.
    fn close_item_menu(&mut self) -> Option<Subject> {
        let subject = self.item_menu.take()?;
        self.menu.hide();
        self.render_popover();
        Some(subject)
    }

    /// The launcher has the focus, so it gets the keys of the menu that is open above it.
    /// Returns whether the menu has used one. Every other key closes it first.
    fn item_menu_key(&mut self, press: KeyPress) -> bool {
        if self.item_menu.is_none() || hotkeys::is_modifier(press) {
            return self.item_menu.is_some();
        }
        match hotkeys::key_of(press) {
            Some(Key::Escape) => {
                self.close_item_menu();
            }
            // Whoever holds Enter has not read what the line asks.
            Some(Key::Enter) if press.is_repeated => {}
            Some(key) if key == Key::Enter || key.is_arrow() => {
                let chosen = self.menu.key(key);
                self.menu_used(chosen);
            }
            _ => {
                self.close_item_menu();
                return false;
            }
        }
        true
    }

    /// Does something with what the launcher has found.
    fn use_found(&mut self, action: AppAction, found: launcher_popover::Choice) {
        use launcher_popover::Choice;
        if let (AppAction::Pin | AppAction::Unpin, Choice::Launch(app)) = (action, &found) {
            // The launcher stays open, and shows at once that it has worked.
            self.set_pinned(app, action == AppAction::Pin);
            return self.sync_popover();
        }
        match (action, found) {
            (action, choice) if action.is_main() => self.use_choice(choice),
            (action, Choice::Launch(app)) => self.use_installed(action, &app),
            (AppAction::RunAsAdmin, Choice::System(entry)) => {
                if let Some(file) = entry.action.elevated() {
                    win_tracker::open_as_admin(file);
                }
            }
            (AppAction::ShowInFolder, Choice::OpenFile(path)) => {
                win_tracker::show_in_folder(&path.to_string_lossy());
            }
            (AppAction::CopyPath, Choice::OpenFile(path)) => self.copy(&path.to_string_lossy()),
            _ => {}
        }
        self.close_popover();
    }

    /// Copies a text of the dock itself, and says so.
    fn copy(&mut self, text: &str) {
        let copied = clipboard::set_text(self.window.hwnd(), text);
        if let Err(error) = &copied {
            tracing::warn!(%error, "cannot copy a text");
        }
        self.show_notice(Notice::Clip(if copied.is_ok() {
            Outcome::Copied
        } else {
            Outcome::Busy
        }));
    }

    /// Does what the menu of an app on the dock offers.
    fn use_app(&mut self, action: AppAction, item: DockItem) {
        match action {
            AppAction::CloseWindows(_) => {
                let windows = item.windows.iter();
                windows.for_each(|window| win_tracker::close_window(window.id));
            }
            // The menu has asked twice. What must not be ended was never offered, and is
            // refused here once more.
            AppAction::EndTask => {
                if let Some(plan) = end_plan(&item.windows) {
                    end_task::end(plan);
                }
            }
            _ => self.use_installed(action, &item.app),
        }
    }

    /// Does what works with every app, whether it runs or not.
    fn use_installed(&mut self, action: AppAction, app: &PinnedApp) {
        match action {
            AppAction::Open | AppAction::NewWindow => win_tracker::launch_app(app),
            AppAction::RunAsAdmin if app.can_elevate() => win_tracker::launch_as_admin(app),
            AppAction::ShowInFolder => {
                if let Some(file) = app.location() {
                    win_tracker::show_in_folder(file);
                }
            }
            AppAction::AppSettings => win_tracker::open(app_actions::APP_SETTINGS),
            AppAction::Pin | AppAction::Unpin => self.set_pinned(app, action == AppAction::Pin),
            _ => {}
        }
    }

    fn set_pinned(&mut self, app: &PinnedApp, is_pinned: bool) {
        let has_changed = if is_pinned {
            self.store.pin(app.clone())
        } else {
            self.store.unpin(&app.id)
        };
        if has_changed {
            self.save_pins();
        }
    }

    fn run_power_command(&mut self, command: glass_menu::Command) {
        use glass_menu::Command;
        match command {
            Command::Open(target) => win_tracker::open(target),
            Command::Terminal { as_admin } => {
                win_tracker::launch_program(&["wt.exe", "powershell.exe"], "", as_admin);
            }
            Command::Run => win_tracker::launch_program(&["explorer.exe"], RUN_DIALOG, false),
            Command::Search => self.toggle(Popover::Launcher),
            Command::Lock => system_controls::lock_screen(),
            Command::Sleep => self.sleep(),
            Command::SignOut => system_controls::end_session(SessionEnd::SignOut),
            Command::Restart => system_controls::end_session(SessionEnd::Restart),
            Command::ShutDown => system_controls::end_session(SessionEnd::ShutDown),
            Command::ShowDesktop => system_controls::show_desktop(),
            Command::App(_) => {}
        }
    }

    // ----- displays -------------------------------------------------------

    /// The pointer or a key did something in the choices for a second display.
    fn project_used(&mut self, chosen: Option<project_popover::Choice>) {
        use project_popover::Choice;
        match chosen {
            None => self.render_popover(),
            Some(Choice::Switch(topology)) => {
                if let Some(displays) = &self.displays {
                    displays.request(topology);
                }
                self.render_popover();
            }
            Some(Choice::Settings) => {
                self.close_popover();
                win_tracker::open("ms-settings:display");
            }
            Some(Choice::Close) => self.close_popover(),
        }
    }

    // ----- clipboard ------------------------------------------------------

    /// Takes the texts and pictures that were copied in other apps.
    fn receive_copies(&mut self) {
        let Some(watch) = &self.clipboard_watch else {
            return;
        };
        let mut is_new = false;
        for clip in watch.take() {
            is_new |= self.copies.copy(clip, SystemTime::now());
        }
        if is_new {
            self.clips_changed();
        }
    }

    /// The size that a thumbnail in the clipboard popover can have, in pixels.
    fn thumbnail_room(&self) -> clipboard_history::Room {
        let scale = readable_scale(self.layout.scale) * self.monitor.dpi_scale();
        clipboard_popover::thumbnail_room(scale)
    }

    /// Brings the disk and the popover in line with what was copied and pinned.
    fn clips_changed(&mut self) {
        let room = self.thumbnail_room();
        if let Some(pins) = &mut self.pins {
            pins.follow(&self.copies, room);
        }
        if self.clipboard.window().is_open() {
            self.clipboard.update(&self.copies);
            self.render_popover();
        }
    }

    /// Takes the pictures that have come out of their files.
    fn receive_pins(&mut self) {
        let Some(pins) = &mut self.pins else {
            return;
        };
        let Some(fetched) = pins.deliver(&mut self.copies) else {
            return;
        };
        self.clips_changed();
        for (id, image) in fetched {
            if self.awaited != Some(id) {
                continue;
            }
            self.awaited = None;
            match image {
                Some(image) => self.copy_clip(id, &ClipKind::Image(image)),
                None => self.show_notice(Notice::Clip(Outcome::Missing)),
            }
        }
    }

    /// Escape leads out of the note that is typed, or else closes what is open.
    fn step_back(&mut self) {
        if self.clipboard.cancel_note() {
            self.render_popover();
        } else {
            self.close_popover();
        }
    }

    fn clipboard_key(&mut self, key: Key) {
        let chosen = self.clipboard.key(&mut self.renderer, key);
        self.clipboard_used(chosen);
    }

    /// The pointer or a key did something in the clipboard popover.
    fn clipboard_used(&mut self, chosen: Option<clipboard_popover::Choice>) {
        use clipboard_popover::Choice;
        let is_new = match chosen {
            None => false,
            Some(Choice::Copy(id)) => return self.copy_again(id),
            Some(Choice::Insert(catalog, item)) => return self.insert(catalog, item),
            Some(Choice::OpenGifs) => return self.hand_over(Press::Picker),
            Some(Choice::PickColor) => return self.start_eyedropper(),
            Some(Choice::SaveNote) => return self.save_note(),
            Some(Choice::TogglePin(id)) => {
                let has_room = self.copies.toggle_pin(id);
                if !has_room {
                    self.show_notice(Notice::Clip(Outcome::NoRoom));
                }
                has_room
            }
            Some(Choice::Delete(id)) => self.copies.delete(id),
            Some(Choice::Clear) => self.copies.clear(),
            Some(Choice::ClearPins) => self.copies.clear() | self.copies.clear_pins(),
        };
        if is_new {
            self.clips_changed();
        } else {
            self.render_popover();
        }
    }

    /// The note becomes the first of the pins.
    fn save_note(&mut self) {
        let note = self.clipboard.note().unwrap_or_default();
        if self.copies.add_note(note, SystemTime::now()).is_none() {
            return self.show_notice(Notice::Clip(Outcome::NoRoom));
        }
        self.clipboard.note_saved(&self.copies);
        self.clips_changed();
    }

    /// Puts something older on the clipboard, and nothing else: the user pastes it wherever
    /// it belongs.
    fn copy_again(&mut self, id: ClipId) {
        let Some(clip) = self.copies.get(id) else {
            return;
        };
        let is_in_a_file = |image: &ClipImage| image.dib().is_none();
        if matches!(&clip.content, ClipKind::Image(image) if is_in_a_file(image)) {
            // `receive_pins` goes on with it in a moment.
            self.awaited = Some(id);
            let room = self.thumbnail_room();
            if let Some(pins) = &mut self.pins {
                pins.fetch(id, room);
            }
            return;
        }
        let content = clip.content.clone();
        self.copy_clip(id, &content);
    }

    /// The popover stays if another app is in the way, so the user can try it again.
    fn copy_clip(&mut self, id: ClipId, content: &ClipKind) {
        self.awaited = None;
        let Some(watch) = &mut self.clipboard_watch else {
            return;
        };
        let outcome = match watch.copy_again(content) {
            Ok(()) if content.is_image() => Outcome::PictureCopied,
            Ok(()) => Outcome::Copied,
            Err(error) => {
                tracing::warn!(%error, "cannot copy it again");
                Outcome::Busy
            }
        };
        if outcome != Outcome::Busy {
            self.copies.copy_again(id, SystemTime::now());
            if self.state.popover() == Some(&Popover::Clipboard) {
                self.close_popover();
            }
            self.clips_changed();
        }
        self.show_notice(Notice::Clip(outcome));
    }

    /// The same for an emoji, a face or a symbol, which leaves no trace in the history.
    fn insert(&mut self, catalog: Catalog, item: input_catalog::Item) {
        let Some(watch) = &mut self.clipboard_watch else {
            return;
        };
        if let Err(error) = watch.copy_in_passing(item) {
            tracing::warn!(%error, "cannot copy it");
            return self.show_notice(Notice::Clip(Outcome::Busy));
        }
        self.clipboard.remember(catalog, item);
        if self.config.clipboard_auto_paste {
            // The app in front gets it at once.
            self.hand_over(Press::Paste);
        } else {
            self.close_popover();
            self.show_notice(Notice::Clip(Outcome::Copied));
        }
    }

    /// Closes the popover, and presses a few keys in the app that was there before it.
    fn hand_over(&mut self, press: Press) {
        // It has the focus, or gets it back as soon as the popover is gone.
        let target = self.behind_popover;
        self.close_popover();
        self.hand_off = target.map(|target| HandOff::new(press, target));
        self.go_on_with_hand_off();
    }

    fn go_on_with_hand_off(&mut self) {
        let Some(hand_off) = &mut self.hand_off else {
            return;
        };
        if hand_off.go_on() {
            self.hand_off = None;
        } else {
            self.window.start_timer(TimerId::HandOff, hand_off::LOOK_MS);
        }
    }

    // ----- eyedropper -----------------------------------------------------

    /// Lets the user pick a color from the screen.
    fn start_eyedropper(&mut self) {
        self.close_popover();
        let dock = window_id(self.window.hwnd());
        match Eyedropper::start(self.queue.clone(), dock) {
            Ok(eyedropper) => self.eyedropper = Some(eyedropper),
            Err(error) => tracing::warn!(%error, "cannot pick a color"),
        }
    }

    /// Nothing of it is left, whether a color was picked or not.
    fn stop_eyedropper(&mut self) {
        if self.eyedropper.take().is_some() {
            self.trim_soon();
        }
    }

    fn draw_loupe(&mut self) {
        let Some(eyedropper) = &mut self.eyedropper else {
            return;
        };
        self.last_draw = Instant::now();
        if let Err(error) = eyedropper.render(&mut self.renderer) {
            self.recover_from(&error);
        }
    }

    fn pixels_seen(&mut self) {
        let Some(eyedropper) = &mut self.eyedropper else {
            return;
        };
        let Some(rgb) = eyedropper.update() else {
            self.loupe_dirty = true;
            return;
        };
        self.stop_eyedropper();
        let copied = clipboard::set_text(self.window.hwnd(), &config::format_rgb(rgb));
        if let Err(error) = &copied {
            tracing::warn!(%error, "cannot copy a color");
        }
        let is_copied = copied.is_ok();
        self.show_notice(Notice::Color { rgb, is_copied });
    }

    // ----- actions --------------------------------------------------------

    fn perform(&mut self, action: UiAction) {
        match action {
            UiAction::Launch(app) => win_tracker::launch_app(&app),
            UiAction::ToggleWindow(id) => {
                self.close_popover();
                match self.way_of(id) {
                    Some(Direction::In) => self.minimize(id),
                    Some(Direction::Out) | None => self.bring_back(id),
                }
            }
            UiAction::OpenPreview(key) => self.open_preview(&key),
            UiAction::Reorder { from, to } => {
                if self.store.reorder(from, to) {
                    self.save_pins();
                }
            }
            UiAction::OpenTray => self.open_tray(),
            UiAction::Toggle(popover) => self.toggle(popover),
            UiAction::ToggleBattery => self.toggle_battery(),
            UiAction::ToggleMute => {
                if let Some(change) = Control::Mute.change(self.controls.status()) {
                    self.change_system(change);
                    self.show_volume();
                }
            }
        }
    }

    /// The wheel was turned above the symbols of the island.
    fn turn_volume(&mut self, notches: f32) {
        let Some(volume) = self.controls.status().volume else {
            return;
        };
        if let Some(change) = self.volume_wheel.turn(volume, notches) {
            self.change_system(change);
        }
        // Also at the end of the scale, or nobody would know why nothing happens.
        self.show_volume();
    }

    /// Shows the pill with the volume. Windows shows nothing for a change of ours, so the
    /// setting for its own keys does not matter.
    fn show_volume(&mut self) {
        if let Some(volume) = self.controls.status().volume {
            self.show_notice(Notice::Volume(volume));
        }
    }

    fn sleep(&mut self) {
        // The user has changed their mind. A laptop must not stay awake in a bag.
        self.keep_awake = None;
        system_controls::sleep(window_id(self.window.hwnd()));
    }

    /// Shows the hidden tray icons above their button.
    fn open_tray(&self) {
        let Some(zone) = self.layout.zone(DockTarget::Tray) else {
            return;
        };
        let dpi = self.monitor.dpi_scale();
        let px = |dips: f32| (dips * dpi).round() as i32;
        let dock = resting_bounds(&self.state, &self.frame, self.viewport());
        system_controls::toggle_tray(TrayAnchor {
            monitor: self.monitor.bounds,
            x: self.canvas.left + px(zone.area.center_x()),
            bottom: self.canvas.top + px(dock.y - theme::POPOVER_GAP),
            top: self.monitor.bounds.top + px(NUSA_ZONE_HEIGHT),
            margin: px(TRAY_MARGIN),
        });
    }

    fn save_pins(&mut self) {
        if let Err(error) = self.store.save() {
            tracing::error!(%error, "cannot save dock.json");
        }
        self.reconcile();
        self.dirty = true;
    }

    /// The files that were held above the dock were dropped, or went away again.
    fn files_gone(&mut self) {
        if self.state.forget_files() {
            self.measure_label();
            self.dirty = true;
        }
        self.window.start_timer(TimerId::Leave, LEAVE_GRACE_MS);
    }

    fn open_files(&self, app: usize, files: Vec<PathBuf>) {
        if let Some(item) = self.state.items().get(app) {
            open_with(item.app.launch_target(), item.app.aumid.as_deref(), files);
        }
    }

    fn pin_files(&mut self, files: &[PathBuf], slot: usize) {
        let mut changed = false;
        for app in files.iter().filter_map(|file| resolve_pin(file)) {
            if self.store.pin(app) {
                let last = self.store.pinned().len() - 1;
                self.store.reorder(last, slot.min(last));
                changed = true;
            }
        }
        if changed {
            self.save_pins();
        }
    }

    /// The menu of the tray icon is one of Windows, because it has to work while the
    /// dock is hidden as well.
    fn show_tray_menu(&mut self) {
        let entries = tray::tray_menu(&TrayMenuState {
            dock_hidden: self.state.user_hidden(),
            mode: self.state.mode(),
            taskbar_hidden: self.taskbar_guard.is_some(),
            autostart: tray::autostart_enabled(),
        });
        self.window.stop_timer(TimerId::PreviewIntent);
        self.close_popover();
        self.state.set_menu_open(true);
        self.present();
        let chosen = self.tray.popup_at_cursor(&entries);
        self.state.set_menu_open(false);
        self.window.start_timer(TimerId::Leave, LEAVE_GRACE_MS);
        self.dirty = true;
        if let Some(command) = chosen.and_then(tray::command_from_id) {
            self.run_tray_command(command);
        }
    }

    fn run_tray_command(&mut self, command: TrayCommand) {
        match command {
            TrayCommand::ToggleDock => {
                self.state.set_user_hidden(!self.state.user_hidden());
                self.sync_key_hook();
                self.sync_animation();
                self.sync_popover();
            }
            TrayCommand::SetMode(mode) => self.change_config(Config {
                visibility_mode: mode,
                ..self.config.clone()
            }),
            TrayCommand::ToggleTaskbar => self.change_config(Config {
                hide_windows_taskbar: self.taskbar_guard.is_none(),
                ..self.config.clone()
            }),
            TrayCommand::ToggleAutostart => {
                if let Err(error) = tray::set_autostart(!tray::autostart_enabled()) {
                    tracing::error!(%error, "cannot change autostart");
                }
                self.refresh_settings();
            }
            TrayCommand::OpenSettings => self.open_settings(Tab::General),
            TrayCommand::OpenConfig => match config::ensure_exists(&self.config_path) {
                Ok(()) => win_tracker::open(&self.config_path.to_string_lossy()),
                Err(error) => tracing::error!(%error, "cannot create config.toml"),
            },
            TrayCommand::ReloadConfig => {
                self.renderer.clear_icons();
                self.forget_icons();
                self.saved = Config::load(&self.config_path);
                self.apply_config(self.saved.clone());
                self.place_dock();
                self.show_new_config();
            }
            TrayCommand::Exit => self.exiting = true,
        }
        self.dirty = true;
    }

    /// Changes the settings from the tray menu.
    fn change_config(&mut self, config: Config) {
        self.apply_config(config);
        self.save_config();
        self.show_new_config();
    }

    /// The settings were changed, but not in their window.
    fn show_new_config(&mut self) {
        let status = self.settings_status();
        if let Some(settings) = &mut self.settings {
            settings.update(&self.config, status);
            self.settings_dirty = true;
        }
    }

    /// Writes what has changed since the settings were read or written last.
    fn save_config(&mut self) {
        let changes = self.config.changes_since(&self.saved);
        match config::persist_keys(&self.config_path, &changes) {
            Ok(true) => self.saved = self.config.clone(),
            Ok(false) => tracing::warn!("config.toml is invalid, the changes are temporary"),
            Err(error) => tracing::error!(%error, "cannot update config.toml"),
        }
    }

    /// Also lays out the dock again, because it stands on a visible taskbar.
    fn set_taskbar_hidden(&mut self, hidden: bool) {
        if !hidden {
            self.taskbar_guard = None;
        } else if self.taskbar_guard.is_none() {
            self.taskbar_guard = hide_taskbar();
        }
        self.taskbar_in_use = false;
        self.place_dock();
    }

    /// Hides the taskbar again, but not while the user works with Start, the
    /// tray or a flyout. In that case, it waits for the next app window.
    fn taskbar_shown(&mut self) {
        self.taskbar_in_use =
            self.taskbar_guard.is_some() && foreground_kind() == Some(ForegroundKind::Transient);
        if !self.taskbar_in_use {
            self.reapply_taskbar();
        }
    }

    fn reapply_taskbar(&mut self) {
        self.taskbar_in_use = false;
        if let Some(guard) = &mut self.taskbar_guard {
            if let Err(error) = guard.reapply() {
                tracing::error!(%error, "the taskbar stays visible");
                self.taskbar_guard = None;
                self.place_dock();
            }
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        /// Everything that can be seen is gone much sooner. This is for a shell or a driver
        /// that does not answer.
        const AT_THE_LATEST: Duration = Duration::from_millis(120);
        // At once, not after the icon worker has finished a slow request. The
        // guard and its watchdog stay until the end.
        taskbar::restore_taskbar();
        anim_guard::restore_animation();
        worker::hurry();
        // Whoever closes the dock sees it go now. Windows may need longer for the process,
        // which cannot end while one of its threads waits for a page from a busy disk.
        self.window.set_visible(false);
        self.wave_window = None;
        self.key_hook = None;
        self.end_flow();
        self.past_genie = None;
        self.launcher_index.stop();
        self.save_config();
        // These three save something, or give something back to Windows.
        self.pins = None;
        self.vitals = None;
        self.flyout_guard = None;
        worker::end_at_the_latest(AT_THE_LATEST);
        // Their GPU surfaces must go before the renderer does.
        self.eyedropper = None;
        self.settings = None;
        self.preview.hide();
        self.control_center.hide(&mut self.renderer);
        self.calendar.hide();
        self.menu.hide();
        self.project.hide();
        self.clipboard.hide();
        self.launcher.hide();
        self.switcher.hide();
        self.overview.hide();
    }
}

/// What the Control Center shows. Not a method, because the Control Center is
/// borrowed at the same time.
fn content<'a>(
    config: &Config,
    controls: &'a ControlState,
    power: &'a PowerState,
    playing: &'a Media,
    keep_awake: &Option<KeepAwake>,
    found: &'a Found,
) -> Content<'a> {
    Content {
        status: controls.status(),
        power,
        media: config.control_center_media.then_some(playing),
        keep_awake: keep_awake.is_some(),
        networks: &found.networks,
        devices: &found.paired,
        sounds: found.sounds.sounds(),
    }
}

/// The shape of the dock, and the rectangle of its window in screen pixels.
///
/// A roomy window has space for a dock of any size. While the settings are open, the
/// dock can grow in it as fast as the pointer moves.
fn dock_place(
    config: &Config,
    monitor: &MonitorInfo,
    taskbar_hidden: bool,
    room: IslandRoom,
    is_roomy: bool,
) -> (DockFrame, RectPx) {
    let above_taskbar = monitor.has_taskbar_below(taskbar_hidden);
    let frame = DockFrame::of(config, above_taskbar, room);
    let height = if is_roomy {
        DockFrame::max_canvas_height()
    } else {
        frame.canvas_height()
    };
    (frame, dock_canvas_rect(monitor, height, above_taskbar))
}

fn clock_look(config: &Config) -> ClockLook {
    ClockLook {
        is_24h: config.clock_24h,
        style: config.calendar_clock_style,
    }
}

fn dock_clock(config: &Config, now: &LocalTime) -> DockClock {
    let date = config.show_dock_date;
    DockClock {
        style: config.calendar_clock_style,
        reading: now.reading(config.clock_24h),
        time: now.clock(config.clock_24h),
        date: date.then(|| clock::format_date(now.date, clock::SHORT_DATE)),
    }
}

/// How wide the parts of the island can get.
fn island_room(
    renderer: &mut Renderer,
    config: &Config,
    power: &PowerState,
    dpi_scale: f32,
) -> IslandRoom {
    let percent = if config.dock_battery_percent {
        theme::BATTERY_GAP + renderer.measure("100%", TextStyle::Label)
    } else {
        0.0
    };
    IslandRoom {
        clock: DockLook::of(config).measure(renderer, config.scale * dpi_scale),
        battery: power.battery().map(|_| theme::BATTERY_WIDTH + percent),
    }
}

/// The bitmap size for icons that stay sharp at the peak of the wave.
fn icon_pixels(frame: &DockFrame, monitor: &MonitorInfo) -> u32 {
    let peak = ICON_REST * frame.magnification * frame.scale;
    let pixels = (peak * monitor.dpi_scale()).ceil() as u32;
    // The shell scales these sizes from the best matching source image.
    [64, 96, 128, 256]
        .into_iter()
        .find(|size| *size >= pixels)
        .unwrap_or(256)
}

fn hide_taskbar() -> Option<TaskbarGuard> {
    TaskbarGuard::hide()
        .map_err(|error| tracing::error!(%error, "the taskbar stays visible"))
        .ok()
}

/// Whether the menu of an app offers to end it: nothing that Windows or other apps need, and
/// nothing that Windows keeps from the dock, such as an app that runs as administrator.
fn may_end(item: &DockItem) -> bool {
    let mut processes = item.windows.iter().map(|window| &window.process);
    end_plan(&item.windows).is_some()
        && processes.all(|process| process.is_host || end_task::may_end(process.id))
}

/// A new dock starts with File Explorer, so that it is never empty.
fn first_run_pins() -> Vec<PinnedApp> {
    let exe_path = explorer_path();
    vec![PinnedApp {
        id: app_key(&exe_path, None),
        exe_path,
        display_name: "File Explorer".to_owned(),
        ..PinnedApp::default()
    }]
}
