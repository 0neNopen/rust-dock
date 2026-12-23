# Implementation Plan — `rust-dock`

> **For AI Agents & Developers:** Execute sequentially task-by-task on a local feature branch (e.g., `feat/phase1-glass-dock`) using strict TDD (RED -> GREEN -> `cargo fmt --check` -> `cargo clippy --all-targets -- -D warnings` -> `cargo build --release`). **Do NOT run `git commit` or `git push`** — leave verified changes in the working tree on the feature branch for the lead reviewer to audit, commit, and push. Read `AGENTS.md`, `PRD.md`, `ARCHITECTURE.md`, and `DESIGN_SYSTEM.md` before writing code.

**Repository Root:** `D:\rust-dock`  
**Toolchain:** Rust stable (`x86_64-pc-windows-msvc`), MSVC Build Tools 2022 + Windows 11 SDK (`10.0.26100.0`) — already installed on this machine.

---

## Phase 1 — MVP: Daily-Driver Glassmorphism Dock (Tasks 1–8)

### Task 1: Crate Scaffold, `config.rs` & Atomic `dock_store.rs`
- **Files:** `Cargo.toml`, `src/lib.rs`, `src/main.rs` (stub), `src/config.rs`, `src/dock_store.rs`
- **Requirements:**
  - Configure `windows = "0.62"`, `windows-core = "0.62"`, `windows-numerics = "0.3"`, `taffy = "0.7"`, `serde`, `serde_json`, `toml = "0.8"`, `tracing`, `tracing-subscriber`, dev-dep `tempfile`. *(`windows-future` is added only in Phase 2/3, when WinRT async calls are first used.)*
  - `config.rs`: `%APPDATA%\rust-dock\config.toml` (`scale`, `visibility_mode` (`"dodge_active"` | `"auto_hide"` | `"always_visible"`), `magnification_enabled`, `magnification_scale`, `glass_opacity` (`0.0..=0.85`, default `0.10`), `hide_windows_taskbar` default `false`, `nusa_center_gap_dip` default `340.0`, `debug_log` default `false`). Never overwrite corrupted user `config.toml`; clamp numeric bounds.
  - `dock_store.rs`: Atomic `%APPDATA%\rust-dock\dock.json` (`.tmp` + `sync_all` + `rename`) storing pinned app entries (`id`, `exe_path`, `aumid`, `display_name`, optional `launch_path` of a shortcut with arguments), deduplicated case-insensitively, supporting `pin`, `unpin`, and `reorder(from, to)`.
- **TDD Tests:** Missing/corrupted `config.toml` fallback without clobber; clamping; `dock.json` atomic save/load, corrupted JSON fallback, case-insensitive dedup, and `reorder` bounds.

### Task 2: Magnification Math, Spring Physics & Dock State Machine (`src/core/*`)
- **Files:** `src/core/{mod,geometry,events,animation,dock_state}.rs`
- **Requirements:**
  - `geometry.rs`: `RectF` (DIPs) and `RectPx` (physical pixels) with one shared rounding rule (`RectF::to_px`), so that window regions, glass panes and shadows agree at 100%, 125% and 150%.
  - `Spring1D` critically damped spring with substepping & `is_settled()`.
  - Pure `compute_magnified_sizes(icon_count, cursor_x_opt, base_size, max_size, gap, radius) -> Vec<f32>` using smooth cosine falloff across `±2` neighbors.
  - `DockState`: Reconciles `pinned_apps` + `running_windows` (grouped by app key into pinned items with running window lists + unpinned running section separated by divider), manages visibility phase (`Visible`, `AutoHidden`, `FullscreenHidden`, `UserHidden` from the tray), hover tooltip target, live-preview popover open state, drag-reorder state, and `raw_input_should_be_active()` (strictly when popover/menu open) + `needs_animation_tick()`.
- **TDD Tests:** Spring convergence; cosine magnification symmetry & boundary behavior; pinned+running reconciliation (focused dot vs background running dot, closing unpinned app removes it, closing pinned app keeps it un-dotted); fullscreen & dodge-active transitions; zero idle tick when settled.

### Task 3: Glassmorphism Theme Tokens & `taffy` Dock Layout (`src/ui/{theme,dock_layout}.rs`)
- **Files:** `src/ui/{mod,theme,dock_layout}.rs`
- **Requirements:**
  - Exact color/DIP tokens from `DESIGN_SYSTEM.md` (straight sRGB `ColorRgba`).
  - `compute_dock_layout(state, viewport_w, viewport_h, scale) -> DockLayoutSnapshot`: computes pill rect (`height = 62 * scale`, centered at bottom with `10 * scale` margin), per-icon rects rising upward cleanly when magnified (bottom-aligned inside the pill so peaks float smoothly above `pill.y`), separator rect, active dot centers, hover tooltip pill rect (clamped inside monitor width), and tight `region_rects_px(dpi_scale, engaged)` / `edge_strip_px(dpi_scale)` for `SetWindowRgn`.
- **TDD Tests:** Zero icon overlap across 1..25 icons at `scale = 0.85..=1.5`; tooltip clamped inside viewport; magnified icon tops exceed `pill.y` while staying inside canvas `y >= 0`; hit-testing accuracy.

### Task 4: Win32 Overlay Window, `SetWindowRgn`, Raw Input & Crash-Safe Taskbar Watchdog (`src/platform/{window,taskbar,fullscreen}.rs`)
- **Files:** `src/platform/{mod,window,taskbar,fullscreen}.rs`, `tests/watchdog.rs`
- **Requirements:**
  - `window.rs`: `PerMonitorV2`, `WS_POPUP`, `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP`, bottom-center primary monitor positioning (10 DIP above an always-visible taskbar, otherwise above the screen edge), tight `SetWindowRgn` (proper `HRGN` ownership), `WM_CLOSE` interception + `try_state()` safety, expanded-only `RIDEV_INPUTSINK`, edge-peek detection when auto-hidden (`SetWindowRgn` strip that wakes the dock without `WH_MOUSE_LL`: 2px at the screen edge, the 10 DIP gap below the dock above an always-visible taskbar, where a moving pointer would jump over 2px).
  - `fullscreen.rs`: Implements **Rule 2 from `ARCHITECTURE.md`** — compares `DWMWA_EXTENDED_FRAME_BOUNDS` against BOTH `rcMonitor` and `rcWork` FIRST so Brave/Chrome/Electron `F11` & YouTube fullscreen always hide the dock, plus `dodge_active` overlap detection against bottom dock rect!
  - `taskbar.rs`: Implements **Rule 3 from `ARCHITECTURE.md`** — `TaskbarGuard` hiding `Shell_TrayWnd` ONLY after `Watchdog::start` confirms a running watchdog. A trampoline (`--taskbar-watchdog-spawn <dock_pid>`) starts the detached copy `rust-dock-watchdog.exe --taskbar-watchdog <dock_pid>` and exits, so that `taskkill /T` misses it. The watchdog holds `OpenProcess(SYNCHRONIZE)`, signals `Ready`, waits for the `Stop` event or the end of the dock (`WaitForMultipleObjects`) and restores `SW_SHOW`. `TaskbarGuard::drop` waits up to 500 ms for it. `run_watchdog(command)` is the entrypoint of both modes.
- **TDD Tests:** Bottom-edge monitor centering across DPI; Chromium/Brave `F11` fullscreen detection with `IsZoomed && WS_CAPTION` when `DwmRect` covers `rcMonitor > rcWork`; maximized window with visible taskbar NOT treated as fullscreen; taskbar-autohide maximized (`-8px` overhang) vs flush fullscreen (`0px`) discrimination; dodge-active bottom overlap math; the real trampoline and watchdog against a stand-in process (`tests/watchdog.rs`, never touches the real taskbar).

### Task 5: Live Window Tracker (`SetWinEventHook`) & Lazy High-Res App Icon Extractor (`src/platform/{win_tracker,icons}.rs`)
- **Files:** `src/platform/{win_tracker,icons}.rs`
- **Requirements:**
  - `win_tracker.rs`: `EnumWindows` + `SetWinEventHook` (`WINEVENT_OUTOFCONTEXT`) filtering by `IsWindowVisible`, `GW_OWNER == 0`, `!WS_EX_TOOLWINDOW` (unless `WS_EX_APPWINDOW`), **`DWMWA_CLOAKED == 0`**, excluding `nusa.exe`, `rust-dock.exe`, and desktop shell windows. Groups windows by normalized exe path / AUMID. Provides `activate_or_toggle_window(hwnd)`, `launch_app(exe_path_or_aumid)`, and `close_window(hwnd)`.
  - `icons.rs`: Background STA COM worker with `Arc<AtomicBool>` stop flag, extracting `64×64` premultiplied top-down BGRA via `IShellItemImageFactory` (and `SHGetFileInfoW` / UWP fallback) with `noalias`-safe DIB handling (`ptr::write_bytes` -> `DrawIconEx` -> `GdiFlush` -> scoped slice read).
- **TDD Tests:** Window eligibility filter (cloaked, toolwindow, owned, `nusa.exe`, normal Chrome/Explorer); app grouping & focus ordering; BGRA premultiplication & legacy opaque fallback; prompt stop flag on worker loop.

### Task 6: Native Glassmorphism Compositor & Direct2D/DirectWrite Renderer (`src/ui/{compositor,glass_effect,shadow}.rs`)
- **Files:** `src/ui/{compositor,glass_effect,shadow}.rs`
- **Requirements:**
  - `Windows.UI.Composition` `Compositor` (`CreateDesktopWindowTarget`) with one backdrop visual per pane, clipped to an animated `CompositionRoundedRectangleGeometry` matching the exact glass dock pill.
  - `glass_effect.rs`: **Clear Frosted Glass** — `CreateBackdropBrush` -> Gaussian blur (`3.5 DIP`, scaled by the DPI) -> saturation (`1.25`), described through `IGraphicsEffectD2D1Interop` and run by `dwm.exe`. No dimming, no grain. (`CreateHostBackdropBrush` is blurred by DWM beyond recognition already; see `ARCHITECTURE.md` Section 1.) Opaque fallback (`0.96`) without a live blur.
  - `shadow.rs`: neutral `DropShadow` in its own click-through window with a rounded hole, clipped at the top of a visible taskbar.
  - Foreground Direct3D11 + DXGI `SwapChainForComposition` (`B8G8R8A8_UNORM`, `PREMULTIPLIED`, `FLIP_SEQUENTIAL`) + Direct2D/DirectWrite (`D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE`, `Segoe UI Variable`, ellipsis trimmer) rendering:
    - Specular top-rim highlight & 1px glass hairline stroke.
    - A thin dark shadow around text, the `×` and dots, which keeps them readable on white without darker glass.
    - Magnified app icon bitmaps (byte-budgeted `<= 8 MiB` LRU cache).
    - Separator hairline, active/running dots, floating glass hover tooltip, and drag-reorder drop indicator.
  - Device-lost recovery (`DXGI_ERROR_DEVICE_REMOVED`/`RESET`, `D2DERR_RECREATE_TARGET`).
- **TDD Tests:** BitmapCache count + byte budget + removal; effect graph and blur per DPI; `glass_opacity = 0.0` is valid, and no blur always means opaque; closed dark outline of light marks at 96/120/144 DPI; shadow reach and clipping; live D3D11/Composition/D2D smoke render across idle, magnified hover, and resize (serialized via test `Mutex`).

### Task 7: Live Window Preview Popover (`DwmRegisterThumbnail`), Drop-to-Pin & System Tray (`src/ui/preview_popover.rs`, `src/platform/{drag_drop,tray}.rs`)
- **Files:** `src/ui/preview_popover.rs`, `src/platform/{drag_drop,tray}.rs`
- **Requirements:**
  - `preview_popover.rs`: Borderless glass popover window anchored cleanly above a hovered/clicked running app icon, registering live `DwmRegisterThumbnail` for each window in that app group (aspect-ratio preserving destination rects, hover highlight, window title ellipsis, crisp vector `×` close button, automatic `DwmUnregisterThumbnail` on close/hide). It never grows into Nusa's zone (`y < 240 DIP`), however many windows an app has, and stays above the dock in the z-order.
  - `drag_drop.rs`: `IDropTarget` accepting `.exe`/`.lnk` drops from Explorer onto the dock to pin them (`DROPEFFECT_COPY`/`LINK` respecting incoming mask).
  - `tray.rs`: `Shell_NotifyIconW` tray menu (`Show/Hide Dock`, `Visibility Mode`, `Hide Windows Taskbar`, `Start with Windows`, `Open Config`, `Reload Config`, `Exit`) with `SetForegroundWindow` + `TrackPopupMenu` + `WM_NULL` dismiss fix and `HKCU\...\Run\RustDock` autostart.
- **TDD Tests:** Thumbnail aspect-fit rect math; dozens of windows stay below `y = 240 DIP`; z-order after the dock is raised; `.exe`/`.lnk` drop validation; tray menu ID mapping & autostart path quoting (never mutating real Registry in tests).

### Task 8: End-to-End Wiring (`src/main.rs`), Release Profile & Live Coexistence Verification
- **Files:** `src/main.rs`, `Cargo.toml` (`[profile.release]`)
- **Requirements:**
  - Handle the `--taskbar-watchdog-spawn <pid>` and `--taskbar-watchdog <pid>` CLI branches BEFORE GUI init.
  - Wire full LIFO startup & teardown order (`_instance_guard` -> `_ole_guard` -> `taskbar_guard` -> `window` -> `popover` -> `renderer` -> `shadow` -> `surface` -> `tray` -> `_drop_target` -> `hooks` -> `icon_worker`; dropped in reverse, see `ARCHITECTURE.md` Rule 5).
  - Throttled 30s idle `SetProcessWorkingSetSize(-1, -1)` trim on settled idle.
  - Run `cargo fmt --check`, `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo build --release`.
  - **Live Verification alongside `nusa.exe`:** Measure idle RAM (`< 30 MB`), idle CPU (`0%`), 0 WebView2 children, inspect cropped desktop screenshots (resting dock, magnified hover + tooltip, live preview popover, Nusa top-center + `rust-dock` bottom coexistence), test Brave `F11` fullscreen hide/restore, and test taskbar watchdog recovery on forced kill!

---

## Phase 2 — Yadokari Companion Modules (Tasks 9–12)

- **Task 9 — Split Top Glass Menu Bar (Nusa-Safe Wings):** Left Wing (active foreground app + window controls) + Right Wing (Wi-Fi, Bluetooth, Volume, Control Center toggle, Battery, Clock) respecting `nusa_center_gap_dip` (default `340 DIP`).
- **Task 10 — Glass Control Center Flyout:** Core Audio `IAudioEndpointVolume` slider, WMI/DDC brightness slider, WinRT `Radio` Wi-Fi/Bluetooth toggles, Focus toggle, and compact SMTC Now Playing card (with FNV-1a thumbnail change detection so Chromium/Brave artwork refreshes to real album art, never showing browser profile names!).
- **Task 11 — Glass Spotlight Launcher (`Alt+Space`):** Async Start Menu `.lnk` + UWP indexer, fast fuzzy matcher, inline calculator, web search fallback, keyboard navigation (`Up`/`Down`/`Enter`/`Esc`), zero `WH_KEYBOARD_LL`.
- **Task 12 — Phase 2 Integration, Config Hot-Toggle & Memory Audit:** Verify combined footprint of all enabled Phase 2 modules stays `< 35 MB` idle and coexists cleanly with `nusa.exe`.

---

## Phase 3 — Hardware & Optical Polish (Tasks 13–14)

- **Task 13 — AirPods Pro/Max BLE Battery Card:** Passive `BluetoothLEAdvertisementWatcher` decoding Apple Continuity `0x004C` type `0x07` telemetry into a frosted glass popup card with Left/Right/Case battery rings.
- **Task 14 — Optional Liquid Glass Specular/Refraction Shader Mode:** Optional D3D11/Direct2D optical rim enhancement gated behind `glass_style = "liquid"`, verified for 0% idle GPU cost.
