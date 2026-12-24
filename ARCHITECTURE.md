# System Architecture — `rust-dock`

**Target Stack:**
- **Phase 1 & 2A (Shipped on `main` @ `b51c555`):** Rust (stable `x86_64-pc-windows-msvc`), `windows` (`0.62`), `windows-core` (`0.62`), `windows-future` (`0.3`), `windows-collections` (`0.3`), `windows-numerics` (`0.3`), `taffy` (`0.7`), `serde` + `serde_json` + `toml` (`0.8`), `tracing` + `tracing-subscriber`; `tempfile` for tests.
- **Phase 3A+ Modules:** `ui/control_center/bluetooth.rs` + `platform/bluetooth_devices.rs` (in-place `← Bluetooth`), inline WPA2/WPA3-Personal `WlanSetProfile` in `wifi_scan.rs` (zeroized password buffer), hardened `platform/flyout.rs` (`EVENT_OBJECT_UNCLOAKED` + targeted `EnumWindows` suppression), `core/system_catalog.rs` + shallow on-demand `Desktop/Downloads/Documents` search in `launcher_index.rs`, and opt-in dedicated-thread `platform/win_key.rs` (`intercept_win_key = false` default, strictly `Win` chords only, zero keylogging).
- **Phase 3A Additions (no new crate, only features of `windows`):** `Win32_NetworkManagement_WiFi` + `_Ndis` (`Wlanapi`), `Win32_Devices_FunctionDiscovery` (names of audio devices), `Win32_Media_KernelStreaming` + `Win32_Media_Multimedia` (WASAPI loopback format), `Win32_System_Diagnostics_ToolHelp` (the app behind an embedded browser that plays its sound).

---

## 1. Core Architectural Choice: Pure Native Windows Composition (Zero WebView2)

To sustain `< 30 MB` idle RAM alongside `nusa.exe` (~18 MB) on an 8 GB Intel Iris Xe laptop while achieving **Clear Liquid Glass** across the Dock, Mini Control Island, Window Previews, Modular Control Center, App Launcher, and Settings GUI, `rust-dock` lets `dwm.exe` blur the live desktop and draws only the foreground itself:

```text
┌─────────────────────────────────────────────────────────────────────────┐
│ Overlay window (dock / preview / control center / launcher):            │
│ one Windows.UI.Composition visual tree                                  │
│                                                                         │
│   3. Foreground   D3D11 + DXGI flip-sequential swap chain (BGRA8,       │
│                   premultiplied), Direct2D / DirectWrite (grayscale     │
│                   AA): sheen, rim, icons, sliders, text, dots, dividers │
│   2. Tint         CompositionColorBrush (`glass_tint` @ `glass_opacity`)│
│   1. Backdrop     CreateBackdropBrush -> Gaussian blur (`blur_dip`*DPI) │
│                   -> saturation (1.25)                                  │
│                                                                         │
│   1 and 2 are clipped to per-card CompositionRoundedRectangleGeometry   │
│   (supports multi-pill layouts: Dock + Detached Control Island, and     │
│    modular floating-pill cards inside the Control Center!)              │
├─────────────────────────────────────────────────────────────────────────┤
│ Shadow window: click-through, neutral DropShadow around rounded hole(s) │
│ so translucent glass never darkens inside its own shadow                │
├─────────────────────────────────────────────────────────────────────────┤
│ Desktop and app windows, composed live by dwm.exe                       │
└─────────────────────────────────────────────────────────────────────────┘
```

### Why `CreateBackdropBrush` and Not `CreateHostBackdropBrush`
Clear glass needs a backdrop that still contains the text and colors behind it. Measured on Windows 11 build 26300 behind a black/white edge:

| Source | Extra blur (σ) | Total blur (σ) | 13 pt text behind it |
| :--- | :--- | :--- | :--- |
| `CreateHostBackdropBrush` | none | above `20 px` | gone, one flat color |
| `CreateHostBackdropBrush` | `1` to `8 px` | above `20 px` | gone; extra blur changes nothing |
| `ACCENT_ENABLE_BLURBEHIND` | none | above `20 px` | gone |
| **`CreateBackdropBrush`** | **`3.5 px` (configurable `2.0..=8.0`)** | **`3.5 px`** | **soft, recognizable silhouettes** |

- **DPI:** Gaussian blur deviation is `glass_blur_dip * dpi_scale`. Rebuilt whenever DPI or `glass_blur_dip` changes.
- **Fallback:** Any glass pane turns opaque (tint alpha `0.96`, backdrop hidden) when no effect brush exists, when `EnableTransparency = 0`, or in a remote session (`SM_REMOTESESSION`).
- **Known DWM limit:** Legacy unbuffered plain-GDI windows may occasionally retain a prior frame behind any DWM backdrop brush until they repaint; modern DirectX/WinUI/Chromium/Explorer windows compose cleanly in real time.

### Phase 2 Multi-Pane & On-Demand Memory Architecture
1. **Multi-Pill Support (`GlassSurface`):**
   - `GlassSurface` already holds `panes: Vec<GlassPane>`.
   - In Phase 2, the Dock window expands from 2 panes (`pill`, `tooltip`) to 3 panes (`main_pill`, `control_island_pill`, `tooltip`) — sharing ONE swapchain and ONE `OverlayWindow` when `control_pill_style = "detached"`!
   - The **Modular Liquid-Glass Control Center** (`ui/control_center.rs`) uses `N` independent `GlassPane`s (one per floating pill/squircle card: utility pills, connectivity pills, quick toggles, optional media card, brightness slider pill, volume slider pill, footer pill) inside ONE `OverlayWindow` + ONE `GlassSurface`, so empty gaps between cards are 100% transparent to the sharp desktop behind!
2. **Lazy GPU Lifecycle (0 MB Idle GPU for Popovers):**
   - `PreviewPopover`, `ControlCenterPopover`, `CalendarPopover`, `GlassMenu`, `ProjectPopover`, and `LauncherPopover` allocate `GlassSurface` + `PaneShadow` **only on `show()`** and drop them (`None`) immediately on `hide()`.
   - Only one top-level popover (`Preview`, `ControlCenter`, `Calendar`, `GlassMenu`, `Project`, or `Launcher`) may be open at a time (opening one automatically closes the others cleanly).
3. **On-Demand Native Settings GUI (`ui/settings_window.rs` — 0 MB Idle RAM):**
   - Regular movable Win32 window (`WS_OVERLAPPEDWINDOW` or custom DWM-framed dark/light glass window) drawn with Direct2D/DirectWrite — **ZERO WebView2**.
   - Created lazily on user request (`Settings` button / tray menu) and **completely destroyed (`DestroyWindow` + all state dropped)** on `WM_CLOSE` → `+0.0 MB` RAM when closed, `+4..8 MB` temporary while open.
   - Emits live `AppEvent::ConfigPreviewChanged(Config)` on every slider/swatch drag (re-rendering Dock & Control Center live at 60fps) and schedules a debounced 300ms atomic write to `config.toml`.
4. **Control Center Pages, Music Wave & Hardware OSD (Phase 3A):**
   - `ControlView::Main | WiFi | Sound` share ONE `PopoverWindow`. A page has three panes (header, list, footer) in the footprint of the cards, and its worker (`WifiScan` / `AudioMixer`) lives exactly as long as the page: `App::turn_to` starts it, `App::close_pages` drops it.
   - The wave is a layer of its own (`WaveLayer`) in the first pane of the dock, below everything that is drawn on it. `ui/wave.rs` paints the low strip on the CPU, and the renderer only copies it (`CopyFromMemory` + `Present(0)`). The dock itself is not drawn again: that alone took `547 ms` CPU in 5 s, and the strip takes `219 ms`.
   - The OSD is a `PopoverWindow::click_through` with a GPU surface only while it can be seen.
5. **Adaptive Text & Icon Contrast (`TextColorMode`):**
   - `Light`: Light ink (`#F5F5F7`) with thin dark halo (`TEXT_SHADOW`) for guaranteed legibility over bright/clear glass.
   - `Dark`: Crisp dark ink (`#141418`) with subtle light rim/no dark outline for bright frosted/white tints.
   - `Auto`: Selects `Dark` ink automatically when `glass_tint` luminance is bright (`> 0.55`) and `glass_opacity >= 0.25`, otherwise `Light` ink.

---

## 2. Hard-Won Win32 & Rust Invariants (Mandatory Rules)

Every rule below was validated empirically on Windows 11 26H2 (`windows-rs 0.62`, Intel Iris Xe) and MUST be enforced across Phase 1 and Phase 2:

### Rule 1: Cross-Process Hit-Testing, Shadows & Outside-Click Dismissal
- **NEVER rely on `WM_NCHITTEST` `HTTRANSPARENT` for cross-process click-through.** Use tight kernel `SetWindowRgn` (`CreateRectRgn` / `CombineRgn`, freeing `HRGN` ONLY on `0` return; never passing invalid/null `HRGN`).
- **Detached Mini Control Island:** Its rect is included in `DockLayoutSnapshot::region_rects_px()`, leaving the `8–10 DIP` gap between Main Dock Pill and Mini Control Island completely click-through!
- **Per-Card Shadows (`ui/shadow.rs`):** Every floating glass card casts its own crisp, tight shadow (`blur = 8 DIP`, `offset_y = 2 DIP`, `opacity = 0.20` for modular tiled cards; `blur = 18 DIP`, `offset_y = 6 DIP`, `opacity = 0.30` for single large panes like Dock/Launcher) with rounded interior holes cut per pane (`set_region_around`). **NEVER** substitute a single hollow outer bounding-box border stroke for tiled panels, as that leaves outer fog while stripping shadows from inner tiles.
- **Popover Vertical Anchoring:** Dock item `PreviewPopover` anchors above `icon_top` (clearing magnified icons), whereas `ControlCenter`, `CalendarPopover`, `GlassMenu`, and `ProjectPopover` anchor tightly **`10 DIP` above `layout.pill.y`** (since clicking buttons/island does not magnify icons) and clamp strictly to `y >= 240 DIP` (Nusa safe zone).
- **Post-Close Working-Set Trim:** Closing any heavyweight overlay (`ControlCenter`, `Calendar`, `GlassMenu`, `Project`, `Launcher`, or `SettingsWindow`) schedules a fast post-close Working Set trim after `3s` idle settle (5s post-close cooldown rather than the general 30s idle cooldown) so RAM drops immediately back below `< 10 MB` instead of lingering at 30–40 MB.
- **Display Projection (`Win+P` -> `Alt+P` / Control Center `Project`):** `Win+P` is reserved by `explorer.exe`. `platform/display_project.rs` uses native Win32 `QueryDisplayConfig` + `SetDisplayConfig` (`SDC_APPLY | SDC_TOPOLOGY_*`) triggered from Control Center's `Project` pill or `Alt+P` (`RegisterHotKey`), handling single-monitor errors gracefully without disrupting the primary panel.
- **Unplated UWP App Icons (`platform/icons.rs`):** For `shell:AppsFolder\<AUMID>` packages, attempt to resolve `altform-unplated` PNG icon assets from the installed AppX package path (decoded via WIC `IWICImagingFactory` into premultiplied BGRA) before falling back to `IShellItemImageFactory::GetImage`, removing opaque dark square UWP tile plates cleanly.
- **Notifications Reality (Windows 11):** Unpackaged `.exe` processes cannot access `UserNotificationListener` without Sparse MSIX Package Identity. Phase 2 provides a 1-click `Notifications` (`Win+N`) trigger inside `CalendarPopover`; full native Glass Notification interception is explicitly scoped to optional Phase 3 Sparse MSIX packaging.
- **Win+X / Power Menu Reality:** `Win+X` is reserved by `explorer.exe` (`RegisterHotKey` fails without `WH_KEYBOARD_LL`, which is banned). Phase 2 delivers a 100% Clear Liquid Glass Power Menu triggered by **right-clicking the Launcher (`⊞`) icon** on the Dock AND via configurable **`Alt+X`** (`RegisterHotKey`), sharing a unified `ui/glass_menu.rs` component with Dock App right-click context menus. Destructive `Restart` and `Shut down` actions require a 2-click inline confirmation.
- **Z-order from top to bottom:** Active overlay (`Launcher` / `ControlCenter` / `Calendar` / `GlassMenu` / `Project` / `Preview`) → `Dock` → Shadows. `App::raise` restores this order on every foreground change. (Note: `SettingsWindow` is a normal interactive top-level window that takes keyboard/mouse focus cleanly when opened.)
- **Alt Hotkeys & Focus:** After `Alt+Space` / `Alt+X` / `Alt+P`, a lone `Alt` release opens the menu of the app in front. Mask it with an unassigned key (`system_controls::mask_alt_key`), but only AFTER the popover has opened: sent earlier, it costs the dock the right to call `SetForegroundWindow`.
- **Frame Pacing Across Windows:** Each swap chain that calls `Present(1)` waits for its own vsync, so Dock + Settings together would drop to 30 fps. Only the last window drawn for a frame waits (`Renderer::set_waiting`), the others use `Present(0)`.
- **Modern Standby Sleep Safety (`platform/system_controls.rs`):** Always check `GetPwrCapabilities` before calling `SetSuspendState(false, false, false)`. On Modern Standby (`AoAc == true`) or S3-less laptops where Hibernate is enabled, `SetSuspendState` silently performs S4 Hibernate (feeling like a shutdown). Use `WM_SYSCOMMAND(SC_MONITORPOWER, 2)` on those systems so Windows enters instant S0 sleep.
- **Opt-In Windows Key Hook (`platform/win_key.rs`, `intercept_win_key = false` default):** Never install `WH_KEYBOARD_LL` by default. Only when the user explicitly turns on `intercept_win_key` in Settings, spawn a dedicated ultra-thin thread running `SetWindowsHookExW(WH_KEYBOARD_LL)` that inspects strictly `VK_LWIN`/`VK_RWIN` and chord keys (`S`, `X`, `P`, `A`), posts an `AppEvent` to the main window (never doing work inside the hook callback!), masks lone `Win` release with an unassigned sentinel (`0xE8`), passes every other `Win+*` chord (`E`, `D`, `L`, `R`, `Tab`, `Shift+S`, arrows, digits) untouched to Windows, and calls `UnhookWindowsHookEx` immediately on disable or exit.
- **Outside-Click Dismissal:** Register Win32 Raw Input (`RIDEV_INPUTSINK`, mouse only — NEVER global keyboard Raw Input!) strictly while a non-activating popover (`Preview`, `ControlCenter`, `Calendar`, `GlassMenu`, `Project`) is open, and unregister (`RIDEV_REMOVE`) immediately on close. For `Launcher` (which accepts keyboard input for search) and `ControlCenter` while typing an inline Wi-Fi password, use standard `WM_ACTIVATE(WA_INACTIVE)` dismissal + `Escape` key! **NEVER install `WH_MOUSE_LL`.**

- **Windows' Own Volume & Brightness Pop-Up (`platform/flyout.rs`, build 26300):** It is a window of the class `XamlExplorerHostIslandWindow` in `explorer.exe`, `234 × 62` pixels in the place of our OSD pill. `EVENT_OBJECT_SHOW` finds it, `EnumWindows` does not. Alt+Tab and Task View have the same class, so check its size as well. `ShowWindowAsync(SW_HIDE)` is safe: Explorer hides it in the same way and shows it again with the next key. Hide it only while the pill is open.
- **A Key at the End of Its Scale** changes nothing, so Windows reports nothing, but still shows its pop-up. That is the only sign of the key (`core::osd::Notices::repeat`).

### Rule 2: Bulletproof Primary-Monitor Fullscreen Detection (Chromium/Brave Safe)
- Always compare `DWMWA_EXTENDED_FRAME_BOUNDS` against BOTH `rcMonitor` and `rcWork` BEFORE checking `IsZoomed && WS_CAPTION` (`platform/fullscreen.rs`).
- Exclude desktop (`Progman`, `WorkerW`), own HWNDs, `nusa.exe`, and transient shell overlays (`SHELL_CLASSES`).

### Rule 3: Crash-Safe Windows Taskbar Hiding & Grounded Bottom Layout
- `TaskbarGuard` hides `Shell_TrayWnd` ONLY after the detached trampoline watchdog (`rust-dock-watchdog.exe --taskbar-watchdog <dock_pid>`) signals `Ready`.
- Bring `Shell_TrayWnd` back with `SW_SHOWNA`: `SW_SHOW` gives it the focus, which hides a dodging dock and takes the keyboard away from Settings.
- Always restores `Shell_TrayWnd` on clean exit, panic hook, `WM_QUERYENDSESSION`/`WM_ENDSESSION` (re-recording `HIDDEN = true` if shutdown is cancelled), and process crash/kill (`< 60 ms`).
- **Work-area note:** `rust-dock` intentionally does NOT mutate global `SPI_SETWORKAREA` (which risks corrupting app window placement if crashed). For full-height maximized windows with zero 48px bottom gap, pair `hide_windows_taskbar = true` with Windows' native *"Automatically hide the taskbar"* setting — `rust-dock` then sits grounded at `bottom_margin_dip` (default `6.0 DIP`) from the physical screen bottom while maximized apps use the full 1920×1200 display.

### Rule 4: Accurate Windows 11 Running Window Tracking (`SetWinEventHook` + `DWMWA_CLOAKED`)
- Filter `IsWindowVisible`, `GW_OWNER == 0`, `!WS_EX_TOOLWINDOW` (unless `WS_EX_APPWINDOW`), `DWMWA_CLOAKED == 0`, excluding `nusa.exe` and `rust-dock.exe` (including `SettingsWindow` if desired or keeping `SettingsWindow` clean).
- `EVENT_OBJECT_LOCATIONCHANGE` subscribed strictly to the foreground thread (`follow_foreground`).

### Rule 5: Bounded Async WinRT, System APIs & Strict LIFO Teardown
- **LIFO drop order in `main.rs`:** `App::drop` restores taskbar immediately and closes active popovers/Settings window before workers (`icon_worker`, `system_worker`, `launcher_indexer`), hooks, `DropTarget`, `TrayIcon`, `OutsideClickWatch`, `Renderer`, `OverlayWindow`s, `TaskbarGuard`, `OleUninitialize`, and `SingleInstanceMutex`.
- **Bounded WinRT Async (`windows-future`):** NEVER block the UI message loop on WinRT `IAsyncOperation` (`Radio::GetRadiosAsync`, `Radio::SetStateAsync`, SMTC). Run on a dedicated lightweight worker thread with `AsyncOperationCompletedHandler` + `Condvar::wait_timeout` (e.g. 2–3s timeout) + `op.Cancel()` on shutdown.
- **Core Audio (`IAudioEndpointVolume`):** Initialize COM audio endpoint on-demand or via lightweight notification callback (zero polling!); handle default audio device changes (`IMMNotificationClient`) cleanly without crashing when headphones plug/unplug.
- **WMI Brightness (`WmiMonitorBrightness` / `WmiMonitorBrightnessMethods`):** Execute on the system worker thread (never on the UI thread, as WMI COM calls take 10–40ms); debounce slider drags (`~30ms`) and gracefully hide/disable brightness slider if WMI returns unsupported (desktop/external monitors).
- **WLAN (`platform/wifi_scan.rs`):** Since Windows 11 24H2, the list of networks needs the consent for the location (`ERROR_ACCESS_DENIED`). Unregister the notifications before the handle is closed: that call waits for a callback that is still running.
- **Own Changes Are No News:** Pass the context `OWN_CHANGE` with every volume that this dock sets, and compare it in the callback. Brightness and radios have no context, so what they report shortly after an own change is taken for its echo (`OwnChange`).
- **Per-App Volume (`platform/audio_mixer.rs`):** The undocumented `IPolicyConfig` is the only way to change the default output. Take its absence as an ordinary error. Leave out our own process, because the loopback of the wave is a session as well.
- **WASAPI Loopback (`platform/audio_wave.rs`):** An output on which nobody plays delivers no packets at all, so silence is measured in time and not in samples. Listen in three steps: asleep without an active session, a look at the level meter every `500 ms` while an app plays silence, and the loopback only while something can be heard. A high-resolution waitable timer keeps the `30 FPS`; the usual timers stumble in steps of `16 ms`.
- **WMI Events (`WmiMonitorBrightnessEvent`):** An `IWbemObjectSink` of our own is enough, without `IUnsecuredApartment`. `CancelAsyncCall` takes about `650 ms`, so the dock does not wait for that thread when it exits.
- **App Indexer (`platform/launcher_index.rs`):** Scan `%PROGRAMDATA%\Microsoft\Windows\Start Menu\Programs`, `%APPDATA%\Microsoft\Windows\Start Menu\Programs`, and `shell:AppsFolder` UWP/MSIX entries asynchronously at `THREAD_PRIORITY_BELOW_NORMAL` into a compact in-memory list (`< 1 MB`), refreshing lazily on demand — zero startup freeze!
- **Idle Working-Set Trim:** Keep throttled `SetProcessWorkingSetSize(-1, -1)` 3s after idle settle (min 30s cooldown), including right after closing Control Center, Launcher, or Settings GUI, and after the OSD pill or the music wave has gone!

---

## 3. Target Directory & Module Layout

```text
D:\rust-dock\
├── Cargo.toml
├── README.md
├── PRD.md
├── ARCHITECTURE.md
├── DESIGN_SYSTEM.md
├── IMPLEMENTATION_PLAN.md
├── AGENTS.md
├── tests/
│   └── watchdog.rs                     # Integration test for detached trampoline + watchdog
└── src/
    ├── lib.rs                          # Exports testable modules
    ├── main.rs                         # Entrypoint, watchdog modes, LIFO wiring, GetMessageW loop
    ├── config.rs                       # %APPDATA%\rust-dock\config.toml (live-editable + atomic save)
    ├── dock_store.rs                   # %APPDATA%\rust-dock\dock.json (atomic pinned apps store)
    ├── core/
    │   ├── mod.rs
    │   ├── geometry.rs                 # RectF (DIPs) & RectPx (pixels)
    │   ├── events.rs                   # Unified AppEvent, UiAction & Phase 2 system/settings events
    │   ├── animation.rs                # Spring1D & cosine wave magnification math
    │   ├── dock_state.rs               # Pinned + running reconciliation, hover, auto-hide, popovers
    │   ├── calendar.rs                 # Pure-Rust monthly calendar grid math (zero date crates)
    │   ├── control_state.rs            # Control Center state (Wi-Fi/BT/Vol/Bright/Battery/Media)
    │   ├── mixer_state.rs              # (Phase 3A) Outputs & app volumes, own changes ahead of Windows
    │   ├── osd.rs                      # (Phase 3A) Which change is worth a pill, and what it says
    │   ├── spectrum.rs                 # (Phase 3A) Radix-2 FFT -> 20 calm bands, silence, when to listen
    │   ├── launcher_state.rs           # (Phase 2B) Fuzzy matcher, inline calculator, grid/search state
    │   └── settings_state.rs           # (Phase 2B) Settings pages: presets, sliders, toggles, hotkey fields
    ├── ui/
    │   ├── mod.rs
    │   ├── theme.rs                    # Clear Liquid Glass palette, adaptive ink & DIP tokens
    │   ├── icons_vec.rs                # Crisp Direct2D vector geometry chrome icons (zero emoji)
    │   ├── painter.rs                  # Shared Direct2D glass/text/symbol drawing helpers
    │   ├── popover.rs                  # Shared lazy PopoverWindow + Placement clamping (y >= 240 DIP)
    │   ├── dock_layout.rs              # taffy Flexbox Main Dock Pill + 3-Zone Control Island
    │   ├── glass_effect.rs             # CreateBackdropBrush -> Blur(blur_dip*DPI) -> Saturation(1.25)
    │   ├── compositor.rs               # Multi-pane Composition + D3D11/D2D1/DWrite renderer
    │   ├── shadow.rs                   # Click-through hollow PaneShadow (single & per-card tile)
    │   ├── preview_popover.rs          # DwmRegisterThumbnail live-preview popover
    │   ├── control_center.rs           # Modular Liquid-Glass Control Center popover
    │   ├── control_center/
    │   │   ├── page.rs                 # (Phase 3A) Header, scrollable list & footer of a page
    │   │   ├── wifi.rs                 # (Phase 3A) ← Wi-Fi
    │   │   └── sound.rs                # (Phase 3A) ← Sound
    │   ├── calendar_popover.rs         # Clear Liquid-Glass monthly Calendar + Notifications trigger
    │   ├── glass_menu.rs               # Clear Glass Power Menu (2-click Restart/Shut down) & App Menu
    │   ├── project_popover.rs          # (Phase 2B) Clear Glass Display Projection (Win+P / Alt+P)
    │   ├── launcher_popover.rs         # (Phase 2B) Centered Glass App Launcher / Spotlight popover
    │   ├── settings_window.rs          # (Phase 2B) On-demand pure-native Visual Settings GUI (0 MB closed)
    │   ├── hud_osd.rs                  # (Phase 3A) Clear Glass Volume/Mic/Brightness/Radio pill
    │   └── wave.rs                     # (Phase 3A) Paints the liquid music wave
    └── platform/
        ├── mod.rs
        ├── clock.rs                    # Minute-aligned local clock & date formatter (0% idle CPU)
        ├── hotkeys.rs                  # RegisterHotKey (Alt+Space, Alt+X, Alt+P) & popover KeyWatch
        ├── worker.rs                   # Lightweight dedicated background thread helper
        ├── window.rs                   # PerMonitorV2 overlay HWND, SetWindowRgn, mouse Raw Input
        ├── win_tracker.rs              # SetWinEventHook + EnumWindows + DWMWA_CLOAKED + AUMID
        ├── taskbar.rs                  # Crash-safe Shell_TrayWnd hide/restore + detached watchdog
        ├── icons.rs                    # Background high-res icon extractor (Shell + unplated UWP)
        ├── fullscreen.rs               # Chromium/Electron-safe fullscreen + dodge-active detector
        ├── drag_drop.rs                # Explorer drop-to-pin (IDropTarget)
        ├── tray.rs                     # Shell_NotifyIconW menu + HKCU\...\Run autostart
        ├── system_controls.rs          # Core Audio, WMI Brightness, WinRT Radio, Power, Keep Awake
        ├── wifi_scan.rs                # (Phase 3A) Native Wlanapi on-demand Wi-Fi list/connect/disconnect
        ├── audio_mixer.rs              # (Phase 3A) Core Audio output switcher + IAudioSessionManager2 per-app mixer
        ├── audio_events.rs             # (Phase 3A) Callbacks about outputs & sessions, OWN_CHANGE
        ├── power.rs                    # (Phase 3A) Battery Saver & display state notifications
        ├── flyout.rs                   # (Phase 3A) Hides Windows' own volume pop-up below our OSD pill
        ├── media.rs                    # Optional WinRT SMTC (FNV-1a artwork refresh, clean titles)
        ├── display_project.rs          # Native QueryDisplayConfig / SetDisplayConfig wrapper
        ├── launcher_index.rs           # Async Start Menu .lnk + UWP/MSIX app indexer
        ├── audio_wave.rs               # (Phase 3A opt-in) WASAPI Loopback + auto-sleep liquid wave DSP
        ├── clipboard.rs                # Text to & from the clipboard; (Phase 3B opt-in) ring buffer + eyedropper
        └── airpods_ble.rs              # (Phase 3) Passive Apple Continuity 0x004C BLE battery parser
```
