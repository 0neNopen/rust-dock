//! Entry point: process modes, startup and teardown order, and the app loop.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{w, Result};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, POINT};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetCursorPos, GetMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
    WM_QUIT,
};

use rust_dock::config::{self, Config};
use rust_dock::core::animation::magnified_sizes_at;
use rust_dock::core::dock_state::{DockItem, DockPhase, DockState, RunningWindow, ICON_REST};
use rust_dock::core::events::{AppEvent, Surface, TimerId, TrayCommand, UiAction, WindowId};
use rust_dock::core::geometry::RectPx;
use rust_dock::dock_store::{app_key, DockStore, PinnedApp};
use rust_dock::platform::drag_drop::{resolve_pin, DropRegistration};
use rust_dock::platform::fullscreen::{foreground_kind, probe_foreground, ForegroundKind};
use rust_dock::platform::icons::{IconRequest, IconWorker};
use rust_dock::platform::taskbar::{self, TaskbarGuard};
use rust_dock::platform::tray::{self, MenuEntry, TrayIcon, TrayMenuState};
use rust_dock::platform::win_tracker::{self, WinEventHooks, WindowTracker};
use rust_dock::platform::window::{
    dock_canvas_rect, primary_monitor, EventQueue, MonitorInfo, OutsideClickWatch, OverlayWindow,
};
use rust_dock::platform::{trim_working_set, window_id, OleGuard, OwnedHandle};
use rust_dock::ui::compositor::{is_device_lost, GlassSurface, Renderer};
use rust_dock::ui::dock_layout::{
    canvas_height, compute_dock_layout, rest_centers, resting_pill, DockLayoutSnapshot,
};
use rust_dock::ui::preview_popover::{Placement, PopoverHit, PreviewPopover};
use rust_dock::ui::shadow::{PaneShadow, Shade};
use rust_dock::ui::theme;

const PREVIEW_INTENT_MS: u32 = 250;
/// Long enough to cross the gap between an icon and its preview.
const LEAVE_GRACE_MS: u32 = 350;
const REFRESH_DELAY_MS: u32 = 50;
const GEOMETRY_DELAY_MS: u32 = 80;
const TRIM_SETTLE: Duration = Duration::from_secs(3);
const TRIM_COOLDOWN: Duration = Duration::from_secs(30);
/// Space between a magnified icon and the preview above it.
const PREVIEW_GAP: f32 = 8.0;

const MENU_OPEN: u32 = 1;
const MENU_PIN: u32 = 2;
const MENU_CLOSE: u32 = 3;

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
    icon_worker: IconWorker,
    hooks: WinEventHooks,
    _drop_target: DropRegistration,
    tray: TrayIcon,
    outside_clicks: OutsideClickWatch,
    surface: GlassSurface,
    shadow: Option<PaneShadow>,
    renderer: Renderer,
    popover: PreviewPopover,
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
    layout: DockLayoutSnapshot,
    monitor: MonitorInfo,
    canvas: RectPx,
    pointer_x: Option<f32>,
    requested_icons: HashSet<String>,
    refresh_pending: bool,
    geometry_pending: bool,
    dirty: bool,
    last_frame: Option<Instant>,
    trim_pending: bool,
    last_trim: Option<Instant>,
    /// When something was last drawn, in either window.
    last_draw: Instant,
    exiting: bool,
}

impl App {
    fn new(config: Config, config_path: PathBuf) -> Result<Self> {
        let queue = Rc::new(EventQueue::default());
        let monitor = primary_monitor();
        let taskbar_guard = config.hide_windows_taskbar.then(hide_taskbar).flatten();
        let canvas = dock_canvas_rect(
            &monitor,
            canvas_height(config.scale),
            taskbar_guard.is_some(),
        );

        let window = OverlayWindow::new(Surface::Dock, queue.clone())?;
        window.set_bounds(&canvas);
        let popover = PreviewPopover::new(queue.clone())?;
        let renderer = Renderer::new()?;
        let mut surface = renderer.create_surface(window.hwnd(), 2)?;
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
        let mut app = Self {
            icon_worker,
            hooks,
            _drop_target: drop_target,
            tray,
            outside_clicks: OutsideClickWatch::default(),
            surface,
            shadow,
            renderer,
            popover,
            window,
            taskbar_guard,
            taskbar_in_use: false,
            queue,
            state: DockState::new(config.visibility_mode),
            config,
            config_path,
            store,
            tracker: WindowTracker::default(),
            windows: Vec::new(),
            foreground: None,
            layout: DockLayoutSnapshot::default(),
            monitor,
            canvas,
            pointer_x: None,
            requested_icons: HashSet::new(),
            refresh_pending: false,
            geometry_pending: false,
            dirty: true,
            last_frame: None,
            trim_pending: false,
            last_trim: None,
            last_draw: Instant::now(),
            exiting: false,
        };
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

    fn is_animating(&self) -> bool {
        self.state.needs_animation_tick() || self.popover.needs_animation_tick()
    }

    /// Brings windows, raw input and pixels in line with the state.
    fn after_events(&mut self) {
        let watch = self.state.raw_input_should_be_active();
        self.outside_clicks.sync(self.window.hwnd(), watch);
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
        if self.popover.needs_animation_tick() {
            self.popover.tick(dt);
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
        rest_centers(&self.state, self.viewport().0, self.config.scale)
    }

    fn update_layout(&mut self) {
        let (vw, vh) = self.viewport();
        self.layout = compute_dock_layout(&self.state, vw, vh, self.config.scale);
        self.layout.above_taskbar = self.canvas.bottom < self.monitor.bounds.bottom;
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
        let rendered = self.renderer.render_dock(
            &self.surface,
            &self.state,
            &self.layout,
            self.config.glass_opacity,
        );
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
        let shade = Shade {
            pane: self
                .layout
                .pill
                .to_px(dpi)
                .offset(self.canvas.left, self.canvas.top),
            radius: theme::DOCK_CORNER_RADIUS * scale,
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
        if self.popover.is_open() {
            self.popover.raise(self.window.hwnd());
        }
    }

    fn render_popover(&mut self) {
        self.last_draw = Instant::now();
        let opacity = self.config.glass_opacity;
        if let Err(error) = self.popover.render(&mut self.renderer, opacity) {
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
        let count = self.state.items().len();
        let pointer = self
            .pointer_x
            .filter(|_| self.config.magnification_enabled && self.state.dragging().is_none());
        let sizes = if pointer.is_some() {
            let s = self.layout.scale.max(0.1);
            magnified_sizes_at(
                &self.rest_centers(),
                pointer,
                ICON_REST * s,
                ICON_REST * s * self.config.magnification_scale,
                theme::MAGNIFY_RADIUS * s,
            )
            .iter()
            .map(|size| size / s)
            .collect()
        } else {
            vec![ICON_REST; count]
        };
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

    fn icon_pixels(&self) -> u32 {
        let peak = ICON_REST * self.config.magnification_scale * self.config.scale;
        let pixels = (peak * self.monitor.dpi_scale()).ceil() as u32;
        // The shell scales these sizes from the best matching source image.
        [64, 96, 128, 256]
            .into_iter()
            .find(|size| *size >= pixels)
            .unwrap_or(256)
    }

    fn request_icons(&mut self) {
        let size = self.icon_pixels();
        for item in self.state.items() {
            if !self.renderer.has_icon(&item.key) && self.requested_icons.insert(item.key.clone()) {
                self.icon_worker.request(IconRequest {
                    key: item.key.clone(),
                    path: item.launch_path.clone(),
                    aumid: item.aumid.clone(),
                    size,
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
        if self.popover.is_open() {
            self.render_popover();
        }
    }

    fn update_environment(&mut self) {
        let (vw, vh) = self.viewport();
        let dock = resting_pill(&self.state, vw, vh, self.config.scale)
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
        let icon_pixels = self.icon_pixels();
        // A remote session starts and ends with a display change.
        self.renderer.refresh_settings();
        self.monitor = primary_monitor();
        self.canvas = dock_canvas_rect(
            &self.monitor,
            canvas_height(self.config.scale),
            self.taskbar_guard.is_some(),
        );
        self.close_popover();
        self.window.set_bounds(&self.canvas);
        self.raise();
        if let Err(error) = self.resize_surface() {
            self.recover_from(&error);
        }
        if self.icon_pixels() != icon_pixels {
            self.renderer.clear_icons();
            self.requested_icons.clear();
        }
        self.tray.refresh(self.monitor.dpi);
        self.reconcile();
        self.update_environment();
    }

    fn schedule_trim(&mut self) {
        if self.trim_pending {
            return;
        }
        let cooldown = self.last_trim.map_or(Duration::ZERO, |last| {
            TRIM_COOLDOWN.saturating_sub(last.elapsed())
        });
        self.trim_pending = true;
        let delay = cooldown.max(TRIM_SETTLE).as_millis() as u32;
        self.window.start_timer(TimerId::IdleTrim, delay);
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
                let hit = self.popover.hit_test(x, y);
                if self.popover.set_hover(hit) {
                    self.render_popover();
                }
            }
            AppEvent::PointerLeave(Surface::Dock) => self.dock_pointer_left(),
            AppEvent::PointerLeave(Surface::Popover) => {
                if self.popover.is_open() && self.popover.set_hover(None) {
                    self.render_popover();
                }
                self.window.start_timer(TimerId::Leave, LEAVE_GRACE_MS);
            }
            AppEvent::PointerDown(Surface::Dock, x, y) => {
                self.window.stop_timer(TimerId::PreviewIntent);
                let (x, y) = self.to_dips(x, y);
                if let Some(index) = self.layout.hit_test(x, y) {
                    self.state.press(index, x);
                }
            }
            AppEvent::PointerUp(Surface::Dock, x, y) => {
                let (x, y) = self.to_dips(x, y);
                if self.state.dragging().is_none() && !self.layout.is_over_dock(x, y) {
                    self.state.cancel_drag();
                }
                if let Some(action) = self.state.release() {
                    self.perform(action);
                }
                self.retarget_icons();
            }
            AppEvent::PointerUp(Surface::Popover, x, y) => self.popover_clicked(x, y),
            AppEvent::PointerDown(Surface::Popover, ..)
            | AppEvent::ContextMenu(Surface::Popover, ..) => {}
            AppEvent::ContextMenu(Surface::Dock, x, y) => {
                let (x, y) = self.to_dips(x, y);
                if let Some(index) = self.layout.hit_test(x, y) {
                    self.show_item_menu(index);
                }
            }
            AppEvent::CaptureLost => {
                if self.state.is_pressed() {
                    self.state.cancel_drag();
                    self.retarget_icons();
                }
            }
            AppEvent::GlobalMouseDown => {
                if self.popover.is_open() && !self.cursor_is_on_us() {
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
                if primary_monitor() == self.monitor {
                    self.tray.refresh(self.monitor.dpi);
                    self.dirty = true;
                    if self.popover.is_open() {
                        self.render_popover();
                    }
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
            AppEvent::TrayMenu => self.show_tray_menu(),
            AppEvent::Timer(timer) => self.timer_elapsed(timer),
            AppEvent::SessionEnding | AppEvent::Exit => self.exiting = true,
        }
    }

    fn timer_elapsed(&mut self, timer: TimerId) {
        match timer {
            TimerId::PreviewIntent => {
                let hovered = self.state.hovered().filter(|_| !self.state.is_pressed());
                if let Some(index) = hovered {
                    let key = self.state.items()[index].key.clone();
                    self.open_popover(&key);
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
        let mut point = POINT::default();
        // SAFETY: valid out pointer.
        unsafe {
            let _ = GetCursorPos(&mut point);
        }
        (point.x - self.canvas.left, point.y - self.canvas.top)
    }

    fn cursor_is_on_us(&self) -> bool {
        let (x, y) = self.cursor_on_canvas();
        let bounds = self.popover.bounds();
        let (dip_x, dip_y) = self.to_dips(x, y);
        bounds.contains(x + self.canvas.left, y + self.canvas.top)
            || (self.state.phase() == DockPhase::Visible && self.layout.is_over_dock(dip_x, dip_y))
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
        self.retarget_icons();
        self.hover(self.layout.hit_test(x, y));
    }

    fn hover(&mut self, index: Option<usize>) {
        if !self.state.set_hovered(index) {
            return;
        }
        self.window.stop_timer(TimerId::PreviewIntent);
        let Some(index) = index else {
            return;
        };
        let DockItem {
            key, name, windows, ..
        } = &self.state.items()[index];
        let (key, has_windows) = (key.clone(), !windows.is_empty());
        let width = self.renderer.measure_label(name);
        self.state.set_label_width(width);
        match (self.popover.is_open(), has_windows) {
            // An open preview follows the pointer from app to app.
            (true, true) => self.open_popover(&key),
            (true, false) => self.close_popover(),
            (false, true) => self
                .window
                .start_timer(TimerId::PreviewIntent, PREVIEW_INTENT_MS),
            (false, false) => {}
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
            if self.pointer_x.is_none()
                && !self
                    .popover
                    .bounds()
                    .contains(x + self.canvas.left, y + self.canvas.top)
            {
                self.dock_pointer_moved(x, y);
            }
            return;
        }
        self.pointer_x = None;
        self.close_popover();
        self.state.leave_grace_elapsed();
        self.retarget_icons();
    }

    // ----- popover --------------------------------------------------------

    fn open_popover(&mut self, key: &str) {
        if self.state.open_popover(key) {
            self.sync_popover();
            self.dirty = true;
        }
    }

    fn close_popover(&mut self) {
        if self.state.close_popover() || self.popover.is_open() {
            self.popover.hide();
            self.dirty = true;
        }
    }

    /// Opens, updates or closes the preview window to match the state.
    fn sync_popover(&mut self) {
        let item = self
            .state
            .popover()
            .and_then(|key| self.state.index_of(key))
            .map(|index| (index, self.state.items()[index].clone()));
        let Some((index, item)) = item else {
            if self.popover.is_open() {
                self.popover.hide();
                self.dirty = true;
            }
            return;
        };
        let dpi = self.monitor.dpi_scale();
        let s = self.layout.scale;
        let pill = &self.layout.pill;
        let icon_top = pill.bottom()
            - (theme::ICON_BOTTOM_INSET + ICON_REST * self.config.magnification_scale) * s;
        let canvas_top = (self.canvas.top - self.monitor.bounds.top) as f32 / dpi;
        let place = Placement {
            monitor: self.monitor,
            anchor_x: self.layout.icons[index].center_x(),
            bottom: canvas_top + icon_top - PREVIEW_GAP * s,
            scale: s,
            dock: self.window.hwnd(),
        };
        let shown = self.popover.show(
            &mut self.renderer,
            &place,
            &item.key,
            &item.name,
            &item.windows,
        );
        match shown {
            Ok(()) => self.render_popover(),
            Err(error) => {
                self.close_popover();
                self.recover_from(&error);
            }
        }
    }

    fn popover_clicked(&mut self, x: i32, y: i32) {
        match self.popover.hit_test(x, y) {
            Some(PopoverHit::Card(index)) => {
                if let Some(id) = self.popover.window_at(index) {
                    self.close_popover();
                    self.state.leave_grace_elapsed();
                    win_tracker::activate_window(id);
                }
            }
            // The window event that follows updates the preview.
            Some(PopoverHit::Close(index)) => {
                if let Some(id) = self.popover.window_at(index) {
                    win_tracker::close_window(id);
                }
            }
            None => {}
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
            UiAction::OpenPreview(key) => self.open_popover(&key),
            UiAction::Reorder { from, to } => {
                if self.store.reorder(from, to) {
                    self.save_pins();
                }
            }
        }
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

    /// Runs `show` with the dock held up while a native menu is open.
    fn with_menu(&mut self, show: impl FnOnce(&TrayIcon) -> Option<u32>) -> Option<u32> {
        self.window.stop_timer(TimerId::PreviewIntent);
        self.close_popover();
        self.state.set_menu_open(true);
        self.present();
        let chosen = show(&self.tray);
        self.state.set_menu_open(false);
        self.window.start_timer(TimerId::Leave, LEAVE_GRACE_MS);
        self.dirty = true;
        chosen
    }

    fn show_item_menu(&mut self, index: usize) {
        let item = self.state.items()[index].clone();
        let mut entries = vec![
            MenuEntry::item(
                MENU_OPEN,
                if item.windows.is_empty() {
                    "Open"
                } else {
                    "New Window"
                },
            ),
            MenuEntry::item(
                MENU_PIN,
                if item.pinned {
                    "Unpin from Dock"
                } else {
                    "Pin to Dock"
                },
            ),
        ];
        match item.windows.len() {
            0 => {}
            1 => entries.extend([
                MenuEntry::Separator,
                MenuEntry::item(MENU_CLOSE, "Close Window"),
            ]),
            n => entries.extend([
                MenuEntry::Separator,
                MenuEntry::item(MENU_CLOSE, format!("Close {n} Windows")),
            ]),
        }
        let dpi = self.monitor.dpi_scale();
        let icon = self.layout.icons[index];
        let x = self.canvas.left + (icon.center_x() * dpi) as i32;
        let y = self.canvas.top + ((icon.y.min(self.layout.pill.y) - 6.0) * dpi) as i32;
        match self.with_menu(|tray| tray.popup(&entries, x, y)) {
            Some(MENU_OPEN) => {
                win_tracker::launch_app(&item.launch_path, item.aumid.as_deref());
            }
            Some(MENU_PIN) => {
                let changed = if item.pinned {
                    self.store.unpin(&item.key)
                } else {
                    self.store.pin(PinnedApp {
                        id: item.key,
                        // Only running apps can be pinned here.
                        exe_path: item.launch_path,
                        aumid: item.aumid,
                        display_name: item.name,
                        launch_path: None,
                    })
                };
                if changed {
                    self.save_pins();
                }
            }
            Some(MENU_CLOSE) => item
                .windows
                .iter()
                .for_each(|window| win_tracker::close_window(window.id)),
            _ => {}
        }
    }

    fn show_tray_menu(&mut self) {
        let entries = tray::tray_menu(&TrayMenuState {
            dock_hidden: self.state.user_hidden(),
            mode: self.state.mode(),
            taskbar_hidden: self.taskbar_guard.is_some(),
            autostart: tray::autostart_enabled(),
        });
        let chosen = self.with_menu(|tray| tray.popup_at_cursor(&entries));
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
                self.config = Config::load(&self.config_path);
                self.state.set_mode(self.config.visibility_mode);
                self.renderer.clear_icons();
                self.requested_icons.clear();
                self.set_taskbar_hidden(self.config.hide_windows_taskbar);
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
        self.display_changed();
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
                self.display_changed();
            }
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        // At once, not after the icon worker has finished a slow request. The
        // guard and its watchdog stay until the end.
        taskbar::restore_taskbar();
        // Its GPU surface must go before the renderer does.
        self.popover.hide();
    }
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
