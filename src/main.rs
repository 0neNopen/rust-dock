//! Entry point: process modes, startup and teardown order, and the app loop.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{w, Result};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE, WM_QUIT,
};

use rust_dock::config::{self, Choice, Config};
use rust_dock::core::calendar::Date;
use rust_dock::core::control_state::{Change, ControlState};
use rust_dock::core::dock_state::{
    DockItem, DockPhase, DockState, DockTarget, Popover, RunningWindow, ICON_REST,
};
use rust_dock::core::events::{AppEvent, Key, Surface, TimerId, TrayCommand, UiAction, WindowId};
use rust_dock::core::geometry::{RectF, RectPx};
use rust_dock::dock_store::{app_key, DockStore, PinnedApp};
use rust_dock::platform::clock;
use rust_dock::platform::drag_drop::{resolve_pin, DropRegistration};
use rust_dock::platform::fullscreen::{foreground_kind, probe_foreground, ForegroundKind};
use rust_dock::platform::hotkeys::{self, GlobalHotkey, Hotkey, KeyWatch, Watched};
use rust_dock::platform::icons::{IconRequest, IconWorker};
use rust_dock::platform::media::{Media, MediaCommand, MediaWatch};
use rust_dock::platform::system_controls::{
    self, KeepAwake, SessionEnd, SystemControls, TrayAnchor,
};
use rust_dock::platform::taskbar::{self, TaskbarGuard};
use rust_dock::platform::tray::{self, TrayIcon, TrayMenuState};
use rust_dock::platform::win_tracker::{self, WinEventHooks, WindowTracker};
use rust_dock::platform::window::{
    cursor_position, dock_canvas_rect, primary_monitor, EventQueue, MonitorInfo, OutsideClickWatch,
    OverlayWindow,
};
use rust_dock::platform::{
    trim_delay, trim_working_set, window_id, OleGuard, OwnedHandle, TRIM_SETTLE,
};
use rust_dock::ui::calendar_popover::{Button, CalendarPopover};
use rust_dock::ui::compositor::{is_device_lost, GlassSurface, IslandContent, Renderer, TextStyle};
use rust_dock::ui::control_center::{island_symbols, Command, Content, Control, ControlCenter};
use rust_dock::ui::dock_layout::{
    compute_dock_layout, popover_bottom, rest_centers, resting_bounds, wave, DockFrame,
    DockLayoutSnapshot,
};
use rust_dock::ui::glass_menu::{self, app_menu, power_menu, GlassMenu};
use rust_dock::ui::popover::{readable_scale, Placement, PopoverWindow, NUSA_ZONE_HEIGHT};
use rust_dock::ui::preview_popover::{PopoverHit, PreviewPopover};
use rust_dock::ui::shadow::{Depth, PaneShadow, Shade};
use rust_dock::ui::theme::{self, GlassStyle};

const PREVIEW_INTENT_MS: u32 = 250;
/// Long enough to cross the gap between an icon and its preview.
const LEAVE_GRACE_MS: u32 = 350;
const REFRESH_DELAY_MS: u32 = 50;
const GEOMETRY_DELAY_MS: u32 = 80;
/// Windows leaves this much space around the hidden tray icons, in DIPs.
const TRAY_MARGIN: f32 = 12.0;

/// The dialog of Windows that runs a command.
const RUN_DIALOG: &str = "shell:::{2559a1f3-21d7-11d4-bdaf-00c04f60b9f0}";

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
    if let Some(command) = taskbar::parse_watchdog_args(std::env::args().skip(1)) {
        std::process::exit(taskbar::run_watchdog(command));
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

/// Fields drop in declaration order: workers and COM registrations go first,
/// then GPU objects, then the windows they belong to, then the taskbar guard.
struct App {
    /// `None` without a Control Center.
    system: Option<SystemControls>,
    /// `None` until a Control Center with a media card is opened.
    media: Option<MediaWatch>,
    icon_worker: IconWorker,
    hooks: WinEventHooks,
    _drop_target: DropRegistration,
    tray: TrayIcon,
    outside_clicks: OutsideClickWatch,
    keys: KeyWatch,
    /// `None` if the settings want no hotkey, or if another app has it.
    power_key: Option<GlobalHotkey>,
    /// The user wants the display to stay on.
    keep_awake: Option<KeepAwake>,
    surface: GlassSurface,
    shadow: Option<PaneShadow>,
    renderer: Renderer,
    preview: PreviewPopover,
    control_center: ControlCenter,
    calendar: CalendarPopover,
    menu: GlassMenu,
    window: OverlayWindow,
    taskbar_guard: Option<TaskbarGuard>,
    /// The taskbar came back while the user was using it.
    taskbar_in_use: bool,

    queue: Rc<EventQueue>,
    config: Config,
    config_path: PathBuf,
    store: DockStore,
    tracker: WindowTracker,
    windows: Vec<RunningWindow>,
    foreground: Option<WindowId>,
    state: DockState,
    controls: ControlState,
    playing: Media,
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
    refresh_pending: bool,
    geometry_pending: bool,
    dirty: bool,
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
        let clock_width = clock_width(&mut renderer, &config, clock::now().date);
        let hidden = taskbar_guard.is_some();
        let (frame, canvas) = dock_place(&config, &monitor, hidden, clock_width);

        let window = OverlayWindow::new(Surface::Dock, queue.clone())?;
        window.set_bounds(&canvas);
        let preview = PreviewPopover::new(queue.clone())?;
        let control_center = ControlCenter::new(queue.clone())?;
        let calendar = CalendarPopover::new(queue.clone())?;
        let menu = GlassMenu::new(queue.clone())?;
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
        let drop_target = DropRegistration::new(window.hwnd(), queue.clone())?;
        let hooks = WinEventHooks::install(window.hwnd());
        let icon_worker = IconWorker::start(Some(window_id(window.hwnd())));

        let store = DockStore::load(config_path.with_file_name("dock.json"), first_run_pins());
        let controls = ControlState::default();
        let mut app = Self {
            system: None,
            media: None,
            icon_worker,
            hooks,
            _drop_target: drop_target,
            tray,
            outside_clicks: OutsideClickWatch::default(),
            keys: KeyWatch::default(),
            power_key: None,
            keep_awake: None,
            surface,
            shadow,
            renderer,
            preview,
            control_center,
            calendar,
            menu,
            window,
            taskbar_guard,
            taskbar_in_use: false,
            queue,
            state: DockState::new(config.visibility_mode),
            island: IslandContent {
                controls: island_symbols(controls.status()),
                time: String::new(),
                date: String::new(),
            },
            controls,
            playing: Media::default(),
            config,
            config_path,
            store,
            tracker: WindowTracker::default(),
            windows: Vec::new(),
            foreground: None,
            layout: DockLayoutSnapshot::default(),
            icon_pixels: icon_pixels(&frame, &monitor),
            monitor,
            frame,
            canvas,
            pointer_x: None,
            requested_icons: HashSet::new(),
            refresh_pending: false,
            geometry_pending: false,
            dirty: true,
            last_frame: None,
            trim_pending: false,
            last_trim: None,
            popover_closed: false,
            last_draw: Instant::now(),
            exiting: false,
        };
        app.sync_workers();
        app.sync_clock();
        app.sync_power_key();
        app.refresh_windows(true);
        app.update_environment();
        app.raise();
        Ok(app)
    }

    // ----- message loop ---------------------------------------------------

    fn run(&mut self) {
        self.after_events();
        let mut message = MSG::default();
        while !self.exiting {
            // SAFETY: standard message loop on the thread that owns the windows.
            unsafe {
                if self.is_animating() {
                    while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                        if message.message == WM_QUIT {
                            return;
                        }
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                        self.drain_events();
                    }
                    self.animation_frame();
                } else {
                    // Blocks without any timer: an idle dock uses no CPU.
                    if GetMessageW(&mut message, None, 0, 0).0 <= 0 {
                        return;
                    }
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                    self.drain_events();
                }
            }
            self.after_events();
        }
    }

    fn drain_events(&mut self) {
        while let Some(event) = self.queue.pop() {
            self.handle(event);
        }
    }

    fn popovers(&self) -> [&PopoverWindow; 4] {
        [
            self.preview.window(),
            self.control_center.window(),
            self.calendar.window(),
            self.menu.window(),
        ]
    }

    fn is_animating(&self) -> bool {
        let mut popovers = self.popovers().into_iter();
        self.state.needs_animation_tick() || popovers.any(PopoverWindow::needs_animation_tick)
    }

    /// Brings windows, raw input and pixels in line with the state.
    fn after_events(&mut self) {
        let window = self.window.hwnd();
        let watch = self.state.raw_input_should_be_active();
        self.outside_clicks.sync(window, watch);
        let keys = match self.state.popover() {
            None | Some(Popover::Preview(_)) => Watched::Nothing,
            Some(Popover::ControlCenter | Popover::Calendar) => Watched::Escape,
            Some(Popover::PowerMenu | Popover::AppMenu(_)) => Watched::Menu,
        };
        self.keys.sync(window, keys);
        if self.is_animating() {
            return; // The next animation frame presents.
        }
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
        self.state.tick(dt);
        if self
            .popovers()
            .into_iter()
            .any(PopoverWindow::needs_animation_tick)
        {
            self.preview.tick(dt);
            self.control_center.tick(dt);
            self.calendar.tick(dt);
            self.menu.tick(dt);
            self.render_popover();
        }
        // The last tick settles the springs. `after_events` then draws the
        // resting frame on whole pixels.
        self.dirty = true;
        if self.is_animating() {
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
    }

    fn present(&mut self) {
        self.update_layout();
        let dpi = self.monitor.dpi_scale();
        if self.state.is_fully_hidden() {
            self.surface.set_shown(false);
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
        let rendered =
            self.renderer
                .render_dock(&mut self.surface, &self.state, &self.layout, &self.island);
        if let Err(error) = rendered {
            self.recover_from(&error);
            return;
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
        let pills = std::iter::once(self.layout.pill).chain(self.layout.island_pill());
        let on_screen = |pill: RectF| {
            let pane = pill.to_px(dpi).offset(self.canvas.left, self.canvas.top);
            (pane, theme::DOCK_CORNER_RADIUS * scale)
        };
        let shade = Shade {
            panes: pills.map(on_screen).collect(),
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
        shadow.show_or_hide(&shade);
    }

    /// Puts everything above other topmost windows. From top to bottom: the open
    /// popover, the dock, and the shadows of both.
    fn raise(&self) {
        self.window.raise();
        if let Some(shadow) = &self.shadow {
            shadow.place_below(self.window.hwnd());
        }
        for popover in self.popovers() {
            if popover.is_open() {
                popover.raise(self.window.hwnd());
            }
        }
    }

    /// Draws what is open above the dock, if anything.
    fn render_popover(&mut self) {
        let rendered = match self.state.popover() {
            None => return,
            Some(Popover::Preview(_)) => self.preview.render(&mut self.renderer),
            Some(Popover::ControlCenter) => {
                let content = content(
                    &self.config,
                    &self.controls,
                    &self.playing,
                    &self.keep_awake,
                );
                self.control_center.render(&mut self.renderer, &content)
            }
            Some(Popover::Calendar) => self.calendar.render(&mut self.renderer),
            Some(Popover::PowerMenu | Popover::AppMenu(_)) => self.menu.render(&mut self.renderer),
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
        self.close_popover();
        self.surface.invalidate();
        let recovered = self.renderer.recover().and_then(|()| self.resize_surface());
        match recovered {
            Ok(()) => {
                self.requested_icons.clear();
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
        let sizes = wave(&self.state, &self.frame, self.viewport().0, pointer);
        self.state.set_icon_targets(&sizes);
        self.dirty = true;
    }

    // ----- windows, icons and environment ---------------------------------

    fn refresh_windows(&mut self, force: bool) {
        let windows = self.tracker.enumerate();
        let foreground = win_tracker::foreground_window();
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
        self.sync_popover();
    }

    fn request_icons(&mut self) {
        for item in self.state.items() {
            if !self.renderer.has_icon(&item.key) && self.requested_icons.insert(item.key.clone()) {
                self.icon_worker.request(IconRequest {
                    key: item.key.clone(),
                    path: item.launch_path.clone(),
                    aumid: item.aumid.clone(),
                    size: self.icon_pixels,
                });
            }
        }
    }

    fn receive_icons(&mut self) {
        for result in self.icon_worker.drain() {
            self.requested_icons.remove(&result.key);
            let uploaded = self
                .renderer
                .upload_icon(&result.key, result.image.as_ref());
            if let Err(error) = uploaded {
                self.recover_from(&error);
                return;
            }
        }
        self.dirty = true;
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
        self.monitor = primary_monitor();
        self.place_dock();
        self.tray.refresh(self.monitor.dpi);
    }

    /// Fits the dock to the monitor, the taskbar and the settings.
    fn place_dock(&mut self) {
        let hidden = self.taskbar_guard.is_some();
        let clock_width = clock_width(&mut self.renderer, &self.config, clock::now().date);
        (self.frame, self.canvas) = dock_place(&self.config, &self.monitor, hidden, clock_width);
        self.close_popover();
        self.window.set_bounds(&self.canvas);
        self.raise();
        if let Err(error) = self.resize_surface() {
            self.recover_from(&error);
        }
        let icon_pixels = icon_pixels(&self.frame, &self.monitor);
        if std::mem::replace(&mut self.icon_pixels, icon_pixels) != icon_pixels {
            self.renderer.clear_icons();
            self.requested_icons.clear();
        }
        self.reconcile();
        self.update_environment();
    }

    /// Changes the running dock. No window is created again.
    fn apply_config(&mut self, config: Config) {
        self.config = config;
        self.sync_workers();
        self.sync_clock();
        self.sync_power_key();
        self.state.set_mode(self.config.visibility_mode);
        self.renderer.set_style(GlassStyle::of(&self.config));
        if self.config.hide_windows_taskbar == self.taskbar_guard.is_some() {
            self.place_dock();
        } else {
            self.set_taskbar_hidden(self.config.hide_windows_taskbar);
        }
        self.dirty = true;
    }

    /// Starts and stops the threads that the settings ask for.
    fn sync_workers(&mut self) {
        let is_wanted = self.config.enable_control_center;
        if is_wanted != self.system.is_some() {
            let window = window_id(self.window.hwnd());
            self.system = is_wanted.then(|| SystemControls::start(Some(window)));
            self.controls = ControlState::default();
        }
        if !(is_wanted && self.config.control_center_media) {
            self.media = None;
            self.playing = Media::Unknown;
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
        let time = now.clock(self.config.clock_24h);
        let date = clock::format_date(now.date, clock::SHORT_DATE);
        if (&time, &date) == (&self.island.time, &self.island.date) {
            return;
        }
        let is_new_day = date != self.island.date;
        (self.island.time, self.island.date) = (time, date);
        self.dirty = true;
        self.calendar.set_now(&now, self.config.clock_24h);
        self.render_popover();
        if is_new_day {
            // Another month may need another width.
            let width = clock_width(&mut self.renderer, &self.config, now.date);
            if let Some(island) = &mut self.frame.island {
                island.clock = Some(width);
            }
            self.retarget_icons();
        }
    }

    /// Takes the hotkey of the power menu that the settings ask for.
    fn sync_power_key(&mut self) {
        self.power_key = None; // First, or it would be in its own way.
        let text = &self.config.power_menu_hotkey;
        if text.trim().is_empty() {
            return;
        }
        let Some(hotkey) = Hotkey::parse(text) else {
            tracing::warn!(text, "power_menu_hotkey is not a hotkey");
            return;
        };
        let window = self.window.hwnd();
        self.power_key = GlobalHotkey::register(window, hotkeys::POWER_MENU, hotkey)
            .map_err(|error| tracing::warn!(%error, text, "another app has this hotkey"))
            .ok();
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

    /// What a large popover leaves behind goes soon, also if the last trim was
    /// only a moment ago.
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
            AppEvent::PointerDown(Surface::Dock, x, y) => {
                self.window.stop_timer(TimerId::PreviewIntent);
                let (x, y) = self.to_dips(x, y);
                let target = self.layout.hit_test(x, y);
                if self.state.is_dismissed_by(target) {
                    self.close_popover();
                }
                if let Some(target) = target {
                    self.state.press(target, x);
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
                if self.calendar.release(x, y) == Some(Button::Notifications) {
                    self.close_popover();
                    system_controls::open_notifications();
                }
                self.render_popover();
            }
            AppEvent::PointerUp(Surface::Menu, x, y) => {
                let chosen = self.menu.release(x, y);
                self.menu_used(chosen);
            }
            AppEvent::ContextMenu(Surface::Dock, x, y) => {
                let (x, y) = self.to_dips(x, y);
                let target = self.layout.hit_test(x, y);
                match target.and_then(|target| self.state.menu_of(target)) {
                    Some(menu) => self.toggle(menu),
                    None => self.close_popover(),
                }
            }
            AppEvent::PointerDown(Surface::Popover, ..) | AppEvent::ContextMenu(..) => {}
            AppEvent::CaptureLost => {
                self.control_center.cancel();
                self.calendar.cancel();
                self.menu.cancel();
                if self.state.is_pressed() {
                    self.state.cancel_drag();
                    self.retarget_icons();
                }
            }
            AppEvent::GlobalMouseDown => {
                if self.state.popover().is_some() && !self.cursor_is_on_us() {
                    self.close_popover();
                    self.state.leave_grace_elapsed();
                    self.dirty = true;
                }
            }
            AppEvent::DropHover(x) => {
                self.window.stop_timer(TimerId::Leave);
                let x = self.to_dips(x, 0).0;
                self.state.set_external_drop(Some(x), &self.rest_centers());
                self.dirty = true;
            }
            AppEvent::DropLeave => {
                self.state.set_external_drop(None, &[]);
                self.dirty = true;
            }
            AppEvent::Dropped(files, x) => {
                let x = self.to_dips(x, 0).0;
                let slot = self.state.set_external_drop(Some(x), &self.rest_centers());
                self.state.set_external_drop(None, &[]);
                self.pin_files(&files, slot.unwrap_or(usize::MAX));
            }
            AppEvent::WindowsChanged => {
                if !std::mem::replace(&mut self.refresh_pending, true) {
                    self.window.start_timer(TimerId::Refresh, REFRESH_DELAY_MS);
                }
            }
            AppEvent::ForegroundChanged => {
                self.hooks.follow_foreground();
                // The user went on in another app, which must get its keys. The
                // taskbar only gets the focus when one of its flyouts closes.
                if self.menu.window().is_open() && !system_controls::taskbar_has_focus() {
                    self.close_popover();
                }
                if self.taskbar_in_use {
                    self.taskbar_shown();
                }
                self.update_environment();
                self.check_geometry_soon();
                // Also while the dock is hidden, or it would come back below a
                // topmost window that was activated meanwhile.
                self.raise();
            }
            AppEvent::ForegroundMoved => self.check_geometry_soon(),
            AppEvent::TaskbarShown => self.taskbar_shown(),
            AppEvent::DisplayChanged => self.display_changed(),
            AppEvent::SettingsChanged => {
                self.renderer.refresh_settings();
                self.sync_clock();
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
                self.refresh_windows(true);
                if primary_monitor() != self.monitor {
                    self.display_changed();
                }
            }
            AppEvent::IconsReady => self.receive_icons(),
            AppEvent::SystemChanged => self.receive_reports(),
            AppEvent::PowerChanged => {
                if self.controls.set_battery(system_controls::battery()) {
                    self.render_popover();
                }
                // The PC may have slept through a few minutes.
                self.sync_clock();
            }
            AppEvent::TimeChanged => self.sync_clock(),
            AppEvent::Key(Key::Escape) => self.close_popover(),
            AppEvent::Key(key) => {
                let chosen = self.menu.key(key);
                self.menu_used(chosen);
            }
            AppEvent::PowerMenuKey => {
                system_controls::mask_alt_key();
                self.toggle(Popover::PowerMenu);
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
                    let key = self.state.items()[index].key.clone();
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
        }
    }

    fn check_geometry_soon(&mut self) {
        if !std::mem::replace(&mut self.geometry_pending, true) {
            self.window
                .start_timer(TimerId::Geometry, GEOMETRY_DELAY_MS);
        }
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
        let label = self.state.label(target);
        let width = self.renderer.measure(label, TextStyle::Label);
        self.state.set_label_width(width);
        let has_windows = |index: usize| !self.state.items()[index].windows.is_empty();
        let key = match target {
            DockTarget::App(index) if has_windows(index) => {
                Some(self.state.items()[index].key.clone())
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
        // The dock never takes the focus, so Windows would leave them open.
        system_controls::close_tray();
        if self.state.summon(popover) {
            self.sync_popover();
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
        let is_menu = matches!(popover, Some(Popover::PowerMenu | Popover::AppMenu(_)));
        if !is_menu && self.menu.window().has_gpu_resources() {
            self.menu.hide();
            self.popover_was_closed();
        }
        let shown = match popover {
            None => return,
            Some(Popover::Preview(key)) => self.show_preview(&key),
            Some(popover @ Popover::ControlCenter) => {
                if !self.control_center.window().is_open() {
                    self.wake_controls();
                }
                let place = self.popover_place(&popover, self.viewport().0 / 2.0);
                let content = content(
                    &self.config,
                    &self.controls,
                    &self.playing,
                    &self.keep_awake,
                );
                self.control_center.show(&self.renderer, &place, &content)
            }
            Some(popover @ Popover::Calendar) => {
                let place = self.popover_place(&popover, self.viewport().0 / 2.0);
                let is_24h = self.config.clock_24h;
                self.calendar
                    .show(&self.renderer, &place, &clock::now(), is_24h)
            }
            Some(menu) => self.show_menu(&menu),
        };
        match shown {
            Ok(()) => self.render_popover(),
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
        self.preview
            .show(&self.renderer, &place, &item.key, &item.name, &item.windows)
    }

    fn preview_clicked(&mut self, x: i32, y: i32) {
        match self.preview.hit_test(x, y) {
            Some(PopoverHit::Card(index)) => {
                if let Some(id) = self.preview.window_at(index) {
                    self.close_popover();
                    self.state.leave_grace_elapsed();
                    win_tracker::activate_window(id);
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

    // ----- control center -------------------------------------------------

    /// The Control Center opens. Its workers look at everything once more.
    fn wake_controls(&mut self) {
        if let Some(system) = &self.system {
            system.refresh();
        }
        self.controls.set_battery(system_controls::battery());
        if self.config.control_center_media {
            let window = window_id(self.window.hwnd());
            let media = self
                .media
                .get_or_insert_with(|| MediaWatch::start(Some(window)));
            media.wake();
        }
    }

    fn hide_control_center(&mut self) {
        self.control_center.hide(&mut self.renderer);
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
        let mut is_new = false;
        if let Some(system) = &self.system {
            let (status, handled) = system.read();
            is_new |= self.controls.update(status, handled);
        }
        if let Some(media) = &self.media {
            let playing = media.read();
            is_new |= playing != self.playing;
            self.playing = playing;
        }
        if is_new {
            self.sync_island();
            self.render_popover();
        }
    }

    fn sync_island(&mut self) {
        let symbols = island_symbols(self.controls.status());
        if std::mem::replace(&mut self.island.controls, symbols) != symbols {
            self.dirty = true;
        }
    }

    /// Follows the pointer in the Control Center.
    fn control_center_used(&mut self, mut is_new: bool, command: Option<Command>) {
        match command {
            Some(Command::Change(change)) => is_new |= self.change_system(change),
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
            Control::Mute | Control::Volume | Control::Brightness => return,
            Control::KeepAwake => {
                self.keep_awake = match self.keep_awake.take() {
                    Some(_) => None,
                    None => KeepAwake::start(),
                };
                return self.render_popover();
            }
            _ => {}
        }
        // Everything else happens outside of the Control Center.
        self.close_popover();
        let open = |target| win_tracker::launch_app(target, None);
        match control {
            Control::Screenshot => open("ms-screenclip:"),
            // Without a radio, Windows explains what is wrong.
            Control::Wifi | Control::Networks => open("ms-availablenetworks:"),
            Control::Bluetooth | Control::BluetoothDevices => open("ms-settings:bluetooth"),
            Control::Lock => system_controls::lock_screen(),
            Control::Sleep => self.sleep(),
            // Until there is a window for the settings.
            _ => self.run_tray_command(TrayCommand::OpenConfig),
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
                let entries = app_menu(item.pinned, item.windows.len());
                (self.rest_centers()[index], entries)
            }
            _ => {
                let button = self.layout.launcher.unwrap_or(self.layout.pill);
                (button.center_x(), power_menu())
            }
        };
        let place = self.popover_place(menu, anchor_x);
        self.menu.show(&self.renderer, &place, entries)
    }

    /// The pointer or a key did something in the open menu.
    fn menu_used(&mut self, chosen: Option<glass_menu::Command>) {
        let Some(command) = chosen else {
            return self.render_popover();
        };
        let app = match self.state.popover() {
            Some(Popover::AppMenu(key)) => self.state.index_of(key),
            _ => None,
        };
        let app = app.map(|index| self.state.items()[index].clone());
        self.close_popover();
        match app {
            Some(app) => self.run_app_command(command, app),
            None => self.run_power_command(command),
        }
    }

    fn run_app_command(&mut self, command: glass_menu::Command, app: DockItem) {
        use glass_menu::Command;
        match command {
            Command::Launch => win_tracker::launch_app(&app.launch_path, app.aumid.as_deref()),
            Command::TogglePin => {
                let changed = if app.pinned {
                    self.store.unpin(&app.key)
                } else {
                    self.store.pin(PinnedApp {
                        id: app.key,
                        // Only running apps can be pinned here.
                        exe_path: app.launch_path,
                        aumid: app.aumid,
                        display_name: app.name,
                        launch_path: None,
                    })
                };
                if changed {
                    self.save_pins();
                }
            }
            Command::CloseWindows => {
                let windows = app.windows.iter();
                windows.for_each(|window| win_tracker::close_window(window.id));
            }
            _ => {}
        }
    }

    fn run_power_command(&mut self, command: glass_menu::Command) {
        use glass_menu::Command;
        match command {
            Command::Open(target) => win_tracker::launch_app(target, None),
            Command::Terminal { as_admin } => {
                win_tracker::launch_program(&["wt.exe", "powershell.exe"], "", as_admin);
            }
            Command::Run => win_tracker::launch_program(&["explorer.exe"], RUN_DIALOG, false),
            Command::Search => self.perform(UiAction::OpenLauncher),
            Command::Lock => system_controls::lock_screen(),
            Command::Sleep => self.sleep(),
            Command::SignOut => system_controls::end_session(SessionEnd::SignOut),
            Command::Restart => system_controls::end_session(SessionEnd::Restart),
            Command::ShutDown => system_controls::end_session(SessionEnd::ShutDown),
            Command::ShowDesktop => system_controls::show_desktop(),
            Command::Launch | Command::TogglePin | Command::CloseWindows => {}
        }
    }

    // ----- actions --------------------------------------------------------

    fn perform(&mut self, action: UiAction) {
        match action {
            UiAction::Launch { path, aumid } => {
                win_tracker::launch_app(&path, aumid.as_deref());
            }
            UiAction::ToggleWindow(id) => {
                self.close_popover();
                win_tracker::activate_or_toggle_window(id);
            }
            UiAction::OpenPreview(key) => self.open_preview(&key),
            UiAction::Reorder { from, to } => {
                if self.store.reorder(from, to) {
                    self.save_pins();
                }
            }
            // Until rust-dock has its own.
            UiAction::OpenLauncher => system_controls::open_start_menu(),
            UiAction::OpenTray => self.open_tray(),
            UiAction::Toggle(popover) => self.toggle(popover),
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
                self.sync_popover();
            }
            TrayCommand::SetMode(mode) => {
                self.config.visibility_mode = mode;
                self.state.set_mode(mode);
                self.persist("visibility_mode", &format!("\"{}\"", mode.as_str()));
            }
            TrayCommand::ToggleTaskbar => {
                let hide = self.taskbar_guard.is_none();
                self.set_taskbar_hidden(hide);
                self.persist("hide_windows_taskbar", if hide { "true" } else { "false" });
            }
            TrayCommand::ToggleAutostart => {
                if let Err(error) = tray::set_autostart(!tray::autostart_enabled()) {
                    tracing::error!(%error, "cannot change autostart");
                }
            }
            TrayCommand::OpenConfig => match config::ensure_exists(&self.config_path) {
                Ok(()) => win_tracker::launch_app(&self.config_path.to_string_lossy(), None),
                Err(error) => tracing::error!(%error, "cannot create config.toml"),
            },
            TrayCommand::ReloadConfig => {
                self.renderer.clear_icons();
                self.requested_icons.clear();
                self.apply_config(Config::load(&self.config_path));
            }
            TrayCommand::Exit => self.exiting = true,
        }
        self.dirty = true;
    }

    fn persist(&self, key: &str, value: &str) {
        match config::persist_key(&self.config_path, key, value) {
            Ok(true) => {}
            Ok(false) => tracing::warn!(key, "config.toml is invalid, the change is temporary"),
            Err(error) => tracing::error!(%error, key, "cannot update config.toml"),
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
        // At once, not after the icon worker has finished a slow request. The
        // guard and its watchdog stay until the end.
        taskbar::restore_taskbar();
        // Their GPU surfaces must go before the renderer does.
        self.preview.hide();
        self.control_center.hide(&mut self.renderer);
        self.calendar.hide();
        self.menu.hide();
    }
}

/// What the Control Center shows. Not a method, because the Control Center is
/// borrowed at the same time.
fn content<'a>(
    config: &Config,
    controls: &'a ControlState,
    playing: &'a Media,
    keep_awake: &Option<KeepAwake>,
) -> Content<'a> {
    Content {
        status: controls.status(),
        battery: controls.battery(),
        media: config.control_center_media.then_some(playing),
        keep_awake: keep_awake.is_some(),
    }
}

/// The shape of the dock, and the rectangle of its window in screen pixels.
fn dock_place(
    config: &Config,
    monitor: &MonitorInfo,
    taskbar_hidden: bool,
    clock_width: f32,
) -> (DockFrame, RectPx) {
    let above_taskbar = monitor.has_taskbar_below(taskbar_hidden);
    let frame = DockFrame::of(config, above_taskbar, clock_width);
    let canvas = dock_canvas_rect(monitor, frame.canvas_height(), above_taskbar);
    (frame, canvas)
}

/// Room for every minute of this month, so that the dock never moves when one of
/// them is over. All digits have the same width.
fn clock_width(renderer: &mut Renderer, config: &Config, today: Date) -> f32 {
    let times: &[&str] = if config.clock_24h {
        &["00:00"]
    } else {
        &["00:00 AM", "00:00 PM"]
    };
    let date = clock::format_date(Date { day: 28, ..today }, clock::SHORT_DATE);
    let times = times.iter().map(|time| (*time, TextStyle::Time));
    times
        .chain([(date.as_str(), TextStyle::Date)])
        .map(|(text, style)| renderer.measure(text, style))
        .fold(0.0, f32::max)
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

/// A new dock starts with File Explorer, so that it is never empty.
fn first_run_pins() -> Vec<PinnedApp> {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_owned());
    let exe_path = format!("{windir}\\explorer.exe");
    vec![PinnedApp {
        id: app_key(&exe_path, None),
        exe_path,
        aumid: None,
        display_name: "File Explorer".to_owned(),
        launch_path: None,
    }]
}
