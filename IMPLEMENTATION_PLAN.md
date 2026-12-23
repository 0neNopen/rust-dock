# Implementation Plan — `rust-dock`

> **For AI Agents & Developers:** Execute sequentially task-by-task on a local feature branch (e.g., `feat/phase2-unified-glass`) using strict TDD (RED -> GREEN -> `cargo fmt --check` -> `cargo clippy --all-targets -- -D warnings` -> `cargo build --release`). **Do NOT run `git commit` or `git push`** — leave verified changes in the working tree on the feature branch for the lead reviewer to audit, commit, and push. Read `AGENTS.md`, `PRD.md`, `ARCHITECTURE.md`, and `DESIGN_SYSTEM.md` before writing code.

**Repository Root:** `D:\rust-dock`  
**Toolchain:** Rust stable (`x86_64-pc-windows-msvc`), MSVC Build Tools 2022 + Windows 11 SDK (`10.0.26100.0`) — already installed on this machine.

---

## Phase 1 — MVP: Daily-Driver Clear Frosted Glass Dock *(Completed & Shipped on `main` @ `f82382f`)*

- Tasks 1–8 shipped: `config.rs`, `dock_store.rs`, `core/*` springs/wave/state machine, `taffy` `dock_layout.rs`, `glass_effect.rs` (`CreateBackdropBrush` -> `Blur(3.5)` -> `Saturation(1.25)`), `shadow.rs`, `compositor.rs`, `preview_popover.rs` (`DwmRegisterThumbnail`, `y >= 240 DIP` Nusa zone), `win_tracker.rs` (`DWMWA_CLOAKED`), `icons.rs`, `fullscreen.rs` (Brave `F11` safe), `taskbar.rs` (detached trampoline watchdog), `drag_drop.rs`, `tray.rs`, and `main.rs` (`0.72 MiB` release binary, `142/142` tests passing).

---

## Phase 2 — Unified Center-Axis Liquid Glass Shell Replacement (Tasks 9–13)

*Replaces Windows Taskbar, Quick Settings, and Start Menu along the center vertical axis beneath Nusa — 100% pure Rust, zero Windhawk, zero WebView2, `< 30 MB` idle Working Set.*

### Task 9: Grounded Dock Layout, Adaptive Glass Config & Vector Icon Primitives
- **Files:** `src/config.rs`, `src/ui/{theme,icons_vec,glass_effect,compositor,dock_layout}.rs`, `src/core/events.rs`, `src/main.rs`
- **Requirements:**
  - Extend `Config` (backward-compatible with existing `config.toml`, non-destructive fallback):
    - `bottom_margin_dip: f32` (`0.0..=24.0`, default **`6.0`** so dock sits low and grounded when Windows taskbar is hidden).
    - `glass_blur_dip: f32` (`2.0..=8.0`, default `3.5`).
    - `glass_tint_rgb: u32` (default `0x121218`, parsed from `#RRGGBB` string in TOML).
    - `text_color_mode: TextColorMode` (`"auto"` | `"dark"` | `"light"`, default `"auto"`).
    - `control_pill_style: ControlPillStyle` (`"detached"` | `"attached"`, default `"detached"`).
    - Module toggles: `enable_control_center` (`true`), `enable_launcher` (`true`), `control_center_media` (`false` by default to avoid duplicating Nusa), `launcher_hotkey` (`"Alt+Space"`).
  - Update `glass_effect.rs` & `compositor.rs` so `glass_blur_dip`, `glass_tint_rgb`, and `text_color_mode` update live without recreating windows.
  - Create `src/ui/icons_vec.rs`: crisp Direct2D vector geometry icons (`1.5 DIP` stroke, round caps/joins — zero Unicode emoji) for: Launcher grid, Wi-Fi (on/off/bars), Bluetooth (on/off), Volume (mute/low/mid/high), Brightness sun, Battery + charging bolt, Sliders/Control Center, Screenshot crop, Gear/Settings, Moon/Focus, Lock, Sleep, Chevron `>`, Search magnifier, Tray overflow.
  - Update `dock_layout.rs`:
    - Optional far-left **Launcher slot** inside Main Dock Pill (separated by engraved divider; excluded from magnification wave displacement).
    - Optional **Mini Control Island** (`detached` `10 DIP` right of Main Dock Pill with its own `GlassPane` & click-through gap, OR `attached` inside Main Dock Pill after a divider). Total centered width of `[Main Dock Pill (+ gap + Control Island)]` stays symmetric along the screen center axis.
    - Respect `bottom_margin_dip` in `canvas_height`, `layout_row`, `edge_strip_px`, and `PaneShadow`.
- **TDD Tests:** Config parsing/clamping/round-trip for all new keys (including `#RRGGBB` validation & legacy Phase 1 `config.toml` compatibility); `TextColorMode::Auto` contrast selection; detached vs attached Control Island geometry, click-through gap exclusion in `region_rects_px`, zero overlap across `1..=25` icons, and `bottom_margin_dip = 0.0..=24.0` layout/shadow bounds.

### Task 10 (Phase 2A): Native System Controls Worker & Modular Liquid-Glass Control Center Popover
- **Files:** `Cargo.toml` (add `windows-future = "0.3"` + Audio/WMI/Radios/Power features), `src/core/control_state.rs`, `src/platform/{system_controls,media}.rs`, `src/ui/control_center.rs`, `src/main.rs`
- **Requirements:**
  - `platform/system_controls.rs` (background worker thread — never blocks UI loop; bounded `Condvar::wait_timeout` + cancel on WinRT async calls):
    - **Volume & Mute:** Core Audio `IAudioEndpointVolume` + `IAudioEndpointVolumeCallback` (zero polling, handles default audio device swap gracefully).
    - **Display Brightness:** WMI `WmiMonitorBrightness` / `WmiMonitorBrightnessMethods` (debounced ~30ms during drag; cleanly reports `supported: false` on unsupported external monitors).
    - **Wi-Fi & Bluetooth:** WinRT `Windows.Devices.Radios.Radio` for reading state and toggling on/off + reading active Wi-Fi SSID (graceful fallback if unavailable) + shell launch helpers for `ms-availablenetworks:` and `ms-settings:bluetooth`.
    - **Battery & Power:** `GetSystemPowerStatus` (percent, AC/charging flag), `LockWorkStation`, `SetSuspendState` (sleep), `ms-screenclip:` (Screenshot), `Win+B` / tray overflow helper.
  - `platform/media.rs` (only active when `control_center_media = true` AND Control Center is open!): WinRT SMTC playback info + play/pause/prev/next + FNV-1a album-art hash change detection, stripping raw browser profile IDs.
  - `ui/control_center.rs`:
    - Lazy-allocated `OverlayWindow` + multi-pane `GlassSurface` + `PaneShadow` (**dropped completely on `hide()` -> 0 MB idle GPU**).
    - Anchored centered above the dock/Mini Control Island (`y >= 240 DIP` Nusa safe zone!).
    - Modular floating Liquid Glass pills (`radius = 18 DIP`, `8 DIP` gaps, crisp `1px` specular rims):
      - Top mini pills: `Screenshot`, `Settings`, `Tray`.
      - Connectivity & toggles grid: `Wi-Fi` (toggle + `>`), `Bluetooth` (toggle + `>`), `Focus/Night`, `Lock`, `Sleep`.
      - Optional Media mini-card (only when `control_center_media = true`).
      - Full-width glass sliders: `Brightness` (when supported) & `Volume` (click icon = mute, drag = smooth live update).
      - Compact footer: Battery % + charging indicator (`tnum`) + `Customize` pill (opens Settings → Control Center).
    - Dismisses on outside click (`RIDEV_INPUTSINK`) or `Escape`.
- **TDD Tests:** `ControlState` pure state & slider drag clamping math; modular card grid hit-testing & strict `y >= 240 DIP` clamping across 96/120/144 DPI; SMTC browser-suffix sanitization; lazy GPU surface drop on `hide()`; worker prompt shutdown without hang.

### Task 10.5 (Phase 2A Audit Polish + 3-Zone Island + Glass Calendar + Glass Power & Context Menus)
- **Files:** `src/ui/{shadow,theme,compositor,dock_layout,popover,control_center,calendar_popover,glass_menu,icons_vec}.rs`, `src/platform/{system_controls,window}.rs`, `src/config.rs`, `src/core/{dock_state,events}.rs`, `src/main.rs`
- **Requirements:**
  - **Fix Shadow Leak (`shadow.rs` & `popover.rs`):** Replace hollow outer-frame `tiled` shadow with tight per-card shadows (`blur = 8 DIP`, `offset_y = 2 DIP`, `opacity = 0.20`) using actual card capsule masks + per-card interior holes so EVERY floating card casts crisp, even depth with zero outer box fog.
  - **Fix Clear Glass Clarity on White & Pastels (`theme.rs`, `control_center.rs`, `compositor.rs`):** Default `glass_opacity = 0.06` (no forced `+0.04` dark-smoke addition on Control Center cards), soften `GLASS_EDGE_DARK` (`0.18`), brighten `GLASS_RIM_PILL_CONTROL` (`0.48` top), reduce heavy dark `SYMBOL_SHADOW` (`0.42`) & remove harsh dark `MARK_SHADOW` around inactive circular badges / empty slider tracks so glass on white backgrounds reads as crisp luminous frosted crystal instead of muddy gray.
  - **Compact Dock Proportions & Tight Popover Anchor (`config.rs`, `dock_layout.rs`, `main.rs`):** Expand `scale` range to `0.70..=1.40` (sleeker default `0.88`), keep resting icon gaps compact (`~8–10 DIP`, not overly stretched `18 DIP`), keep detached right island stationary, and anchor Control Center / Calendar / GlassMenu tightly `10 DIP` above `layout.pill.y` (instead of reserving full magnified icon clearance).
  - **3-Zone Mini Control & Status Island:** `[ ^ (Tray) │ Wi-Fi · Vol · ≡ (Controls) │ 20:42 · 23 Des (Clock/Calendar) ]` with independent hover highlights, hit targets, config toggles (`show_tray_button`, `show_clock`, `clock_24h`), and a minute-aligned timer (wakes 1×/minute -> `0.0%` idle CPU).
  - **Dedicated Tray `^` Fix (`system_controls.rs`):** Add `AtomicBool` double-click guard, attempt clean repositioning of `TopLevelWindowForOverflowXamlIsland` / `NotifyIconOverflowWindow` right above the `^` button via `SetWindowPos` (with graceful fallback), and remove redundant `Tray` card from Control Center top row.
  - **Real 1-Click `Keep Awake` Toggle:** Replace the `Night Light` Settings-only shortcut in Control Center with a real 1-click native `Keep Awake` (`SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED)`) toggle with active accent badge (automatically released on exit/drop!).
  - **Clear Liquid-Glass Calendar Popover (`ui/calendar_popover.rs`):** Pure-Rust monthly calendar (zero external date crates), full local date + time header, `<` / `>` month navigation, `Today` button, `#0A84FF` active day badge, and a bottom `Notifications` button (`Win+N`); lazy GPU surface dropped on close + fast 3s post-close Working Set trim.
  - **Reusable `GlassMenu` (`ui/glass_menu.rs`) — Glass Power Menu (`Win+X` Style) + Glass App Context Menu:**
    - Right-clicking Launcher (`⊞`) OR pressing `Alt+X` (`RegisterHotKey`, configurable `power_menu_hotkey`) opens the Clear Liquid-Glass Power Menu (Installed apps, Power Options, Event Viewer, System, Device Manager, Network Connections, Disk Management, Computer Management, Terminal, Terminal Admin, Task Manager, Settings, File Explorer, Search, Run, Shut down / Restart / Sleep / Lock / Sign out, Show Desktop).
    - Right-clicking any Dock App icon uses the same Clear Liquid-Glass `GlassMenu` (`Open / New Window`, `Pin / Unpin`, `Close Window(s)`) instead of opaque Win32 `TrackPopupMenu`.
- **TDD Tests:** Per-card shadow shape/hole verification; true clear glass white-luminance check (`> 0.92` on white); 3-zone island hit-testing & clock minute math; pure-Rust calendar grid math (leap years, Feb 28/29, month wrap, weekday alignment); `Keep Awake` state & drop cleanup; `GlassMenu` layout, clamping (`y >= 240 DIP`), hover & keyboard/click selection.

### Task 11 (Phase 2B): Glass App Launcher / Spotlight (Start Menu Replacement)
- **Files:** `src/core/launcher_state.rs`, `src/platform/launcher_index.rs`, `src/ui/launcher_popover.rs`, `src/platform/window.rs` (`RegisterHotKey`), `src/main.rs`
- **Requirements:**
  - `platform/launcher_index.rs`: Asynchronous low-priority (`THREAD_PRIORITY_BELOW_NORMAL`) indexer scanning user & machine Start Menu `.lnk` entries + UWP/MSIX apps (`shell:AppsFolder`), deduplicating by app key, reusing `IconWorker` + `BitmapCache` for icons.
  - `core/launcher_state.rs`:
    - Pure-Rust fuzzy scorer (prefix > word-boundary > subsequence match, case-insensitive) returning ranked app matches.
    - Pure-Rust safe inline arithmetic evaluator (`+`, `-`, `*`, `/`, `%`, parentheses, decimals — no `eval`, zero panics on division-by-zero/overflow) so typing `18406 * 15` displays the instant result with click/Enter-to-copy.
    - Dual-mode state: empty query → **Pinned & All Apps scrollable icon grid**; non-empty query → ranked search rows + inline calculator result + optional fallback web search.
  - `ui/launcher_popover.rs`:
    - Triggered by clicking the far-left **Launcher Icon** on the Dock OR global hotkey **`Alt+Space`** (`RegisterHotKey`, zero `WH_KEYBOARD_LL`).
    - Centered Clear Liquid Glass panel (`580 × <= 440 DIP`, strictly `y >= 240 DIP` Nusa safe zone) that accepts keyboard focus (`WM_CHAR`, `WM_KEYDOWN` for `Up`/`Down`/`Left`/`Right`/`Enter`/`Escape`/`Backspace`, mouse wheel scroll on grid) and dismisses cleanly on `WM_ACTIVATE(WA_INACTIVE)`, `Escape`, or app launch — dropping its `GlassSurface` & `PaneShadow` on close!
- **TDD Tests:** Fuzzy ranking accuracy & edge cases; inline math parser/evaluator (operator precedence, parens, div-by-zero, overflow, non-math strings); grid/list keyboard navigation & scroll bounds; `y >= 240 DIP` clamping across DPIs; `RegisterHotKey` parsing & cleanup.

### Task 12 (Phase 2C): Built-in On-Demand Visual Settings GUI (Pure Native, 0 MB Closed)
- **Files:** `src/ui/settings_window.rs`, `src/config.rs` (multi-key atomic persist), `src/main.rs`
- **Requirements:**
  - Pure-native Win32 + Direct2D/DirectWrite window (`720 × 520 DIP`, DPI-aware, dark/light chrome, **zero WebView2**).
  - **Strict On-Demand Lifecycle:** Instantiated ONLY when opened (`Control Center → Settings/Customize` or `Tray → Settings...`) and **completely destroyed (`DestroyWindow` + drop struct = `None`)** on close, triggering `schedule_trim()` so RAM returns to `< 30 MB` baseline immediately.
  - **Sidebar Navigation:** `General`, `Dock`, `Control Center`, `Launcher`.
  - **Interactive Native Controls (all drawn cleanly with Direct2D vector UI, zero emoji):**
    - `General`: `Start with Windows` toggle, `Hide Windows Taskbar` toggle (with live status + brief safety note), `Debug Log` toggle, `Open Config Folder` button.
    - `Dock`: `Visibility Mode` segmented control (`Dodge | Auto-Hide | Always`), `Bottom Margin` slider (`0–24 DIP`), `Dock Size Scale` slider (`70%–140%`, default `88%`), `Icon Magnification` toggle + intensity slider (`1.0×–1.6×`), `Control Island Style` (`Detached | Attached`), **Glass Transparency slider (`0%–100%` clarity)**, **Blur Intensity slider (`2.0–8.0 DIP`)**, **Glass Tint Swatches** (`Pure Clear`, `Clear Frost #FFFFFF`, `Obsidian #121218`, `Midnight #1A2A4A`, `Slate #64748B`, + custom hex field), **Text & Icon Color** (`Auto | Dark | Light`), and a **Live Mini Preview** bar.
    - `Control Center & Clock`: Enable Mini Control Island toggle, Show Dedicated Tray `^` button toggle, Show Clock & Calendar on Island toggle, 24-hour clock toggle, Show Media Card toggle (note: off by default for Nusa).
    - `Launcher & Power Menu`: Enable Launcher Icon on Dock toggle, Enable `Alt+Space` Launcher hotkey toggle, Enable `Alt+X` Glass Power Menu hotkey toggle.
  - Every control applies **live 60fps** to the running Dock/Control Center immediately, and persists via debounced (300ms) atomic `config.toml` update preserving user comments.
- **TDD Tests:** Control hit-testing & value-to-slider mapping across DPI; live config diff/debounce persistence preserving comments; open/close lifecycle leaves `settings_window.is_none()` and leaks zero handles.

### Task 13: Phase 2 End-to-End Integration, Memory Audit & Visual Verification
- **Files:** `src/main.rs`, docs sync (`README.md`, `ARCHITECTURE.md`, `DESIGN_SYSTEM.md`, `PRD.md`, `IMPLEMENTATION_PLAN.md`)
- **Requirements:**
  - Run all 4 Cargo gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release` (`< 3.5 MB`).
  - **Live Verification alongside `nusa.exe` (Windows 11 26H2, 1920×1200):**
    - Measure idle RAM (`WorkingSet64 < 30 MB`), RAM with Settings GUI open (`+4..8 MB`), RAM 5s after closing Settings/Control Center/Launcher (back to `< 30 MB`), 5s idle CPU (`0.0%`), `0` WebView2 processes.
    - Test `hide_windows_taskbar = true` + `bottom_margin_dip = 6.0` + `taskkill /T /F` watchdog recovery.
    - Capture & visually inspect cropped screenshots of: (1) Grounded Dock + Detached Mini Control Island at `6 DIP` with taskbar hidden, (2) Modular Liquid-Glass Control Center over white/dark/colorful desktops, (3) Glass App Launcher empty grid & active fuzzy search + math, (4) Built-in Settings GUI live customization, (5) Full coexistence with active `nusa.exe`.

---

## Phase 3 — Hardware & Optical Polish (Tasks 14–15)

- **Task 14 — AirPods Pro/Max BLE Battery Card:** Passive `BluetoothLEAdvertisementWatcher` decoding Apple Continuity `0x004C` type `0x07` telemetry into a frosted glass popup card above the dock with Left/Right/Case battery rings.
- **Task 15 — Optional Liquid Glass Edge Refraction Shader:** Optional D3D11/Direct2D optical edge refraction highlight gated behind `glass_style = "liquid"`, verified for `0%` idle GPU cost.
