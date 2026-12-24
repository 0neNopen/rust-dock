# Implementation Plan — `rust-dock`

> **For AI Agents & Developers:** Execute sequentially task-by-task on a local feature branch (e.g., `feat/phase2-unified-glass`) using strict TDD (RED -> GREEN -> `cargo fmt --check` -> `cargo clippy --all-targets -- -D warnings` -> `cargo build --release`). **Do NOT run `git commit` or `git push`** — leave verified changes in the working tree on the feature branch for the lead reviewer to audit, commit, and push. Read `AGENTS.md`, `PRD.md`, `ARCHITECTURE.md`, and `DESIGN_SYSTEM.md` before writing code.

**Repository Root:** `D:\rust-dock`  
**Toolchain:** Rust stable (`x86_64-pc-windows-msvc`), MSVC Build Tools 2022 + Windows 11 SDK (`10.0.26100.0`) — already installed on this machine.

---

## Phase 1 — MVP: Daily-Driver Clear Frosted Glass Dock *(Completed & Shipped on `main` @ `f82382f`)*

- Tasks 1–8 shipped: `config.rs`, `dock_store.rs`, `core/*` springs/wave/state machine, `taffy` `dock_layout.rs`, `glass_effect.rs` (`CreateBackdropBrush` -> `Blur(3.5)` -> `Saturation(1.25)`), `shadow.rs`, `compositor.rs`, `preview_popover.rs` (`DwmRegisterThumbnail`, `y >= 240 DIP` Nusa zone), `win_tracker.rs` (`DWMWA_CLOAKED`), `icons.rs`, `fullscreen.rs` (Brave `F11` safe), `taskbar.rs` (detached trampoline watchdog), `drag_drop.rs`, `tray.rs`, and `main.rs` (`0.72 MiB` release binary, `142/142` tests passing).

---

## Phase 2 — Unified Center-Axis Liquid Glass Shell Replacement (Tasks 9–13)

*Replaces Windows Taskbar, Quick Settings, Calendar, Power Menu (`Win+X`), Display Projection (`Win+P`), and Start Menu along the center vertical axis beneath Nusa — 100% pure Rust, zero Windhawk, zero WebView2, `< 30 MB` idle Working Set.*

### Phase 2A — Tasks 9, 10, 10.5 *(Completed & Shipped on `main` @ `b51c555` — 281/281 tests, `0.90 MiB` binary)*
- **Task 9:** Grounded layout (`bottom_margin_dip = 6.0`, `scale = 0.88` range `0.70..=1.40`), adaptive Clear Glass config (`glass_opacity = 0.06`, `glass_blur_dip`, `glass_tint_rgb`, `text_color_mode`), Direct2D vector chrome iconography (`icons_vec.rs`), far-left Launcher slot, and 3-Zone Mini Control & Status Island (`detached`/`attached`).
- **Task 10 & 10.5:** Native background `system_controls.rs` worker (Core Audio, WMI Brightness, WinRT Wi-Fi/BT Radios, Battery, native `Keep Awake`, `Lock`/`Sleep`/Power, Screenshot, repositioned Tray Overflow `^`), Modular Liquid-Glass Control Center with crisp per-card `PaneShadow` (`blur 8`, `y 2`, `0.20`), pure-Rust Glass Calendar popover (`calendar_popover.rs` + `Notifications`), reusable `GlassMenu` (`Win+X` via right-click `⊞` / `Alt+X` + Glass App Context Menu), and fast post-close Working Set trim (`0.2 MB` Working Set 5s after close, `0 ms` idle CPU).

---

### Phase 2B — Tasks 11, 12, 12.5, 13 *(Completed & Ready to Ship on `main` — 403/403 tests, `1.10 MiB` binary)*

### Task 11 (Phase 2B): Glass App Launcher / Spotlight & Unplated UWP Icons
- **Files:** `src/core/launcher_state.rs`, `src/platform/{launcher_index,icons,hotkeys}.rs`, `src/ui/launcher_popover.rs`, `src/main.rs`
- **Requirements:**
  - `platform/launcher_index.rs`: Asynchronous low-priority (`THREAD_PRIORITY_BELOW_NORMAL`) indexer scanning user & machine Start Menu `.lnk` entries + UWP/MSIX apps (`shell:AppsFolder`), deduplicating by app key, reusing `IconWorker` + `BitmapCache` for icons.
  - `platform/icons.rs` (**Unplated UWP Icons**): For UWP/MSIX apps (`aumid: Some(...)`), resolve installed AppX package path (`GetPackagePathByFullName` / `IPropertyStore`) and locate the highest matching `altform-unplated` PNG icon asset (decoded via WIC `IWICImagingFactory` into premultiplied BGRA) before falling back to `IShellItemImageFactory::GetImage`, removing dark opaque square tiles on apps like Calculator and Settings.
  - `core/launcher_state.rs`:
    - Pure-Rust fuzzy scorer (prefix > word-boundary > subsequence match, case-insensitive) returning ranked app matches.
    - Pure-Rust safe inline arithmetic evaluator (`+`, `-`, `*`, `/`, `%`, parentheses, decimals — no `eval`, zero panics on division-by-zero/overflow) so typing `18406 * 15` displays the instant result with click/Enter-to-copy.
    - Dual-mode state: empty query → **Pinned & All Apps scrollable icon grid**; non-empty query → ranked search rows + inline calculator result + optional fallback web search.
  - `ui/launcher_popover.rs`:
    - Triggered by clicking the far-left **Launcher Icon** on the Dock OR global hotkey **`Alt+Space`** (`RegisterHotKey` via `hotkeys.rs`, zero `WH_KEYBOARD_LL`).
    - Centered Clear Liquid Glass panel (`580 × <= 440 DIP`, strictly `y >= 240 DIP` Nusa safe zone, anchored cleanly above the dock) accepting keyboard focus (`WM_CHAR`, `WM_KEYDOWN` for `Up`/`Down`/`Left`/`Right`/`Enter`/`Escape`/`Backspace`, mouse wheel scroll on grid) and dismissing cleanly on `WM_ACTIVATE(WA_INACTIVE)`, `Escape`, or app launch — dropping its `GlassSurface` & `PaneShadow` on close + scheduling fast post-close trim!
- **TDD Tests:** Fuzzy ranking accuracy & edge cases; inline math parser/evaluator (operator precedence, parens, div-by-zero, overflow, non-math strings); unplated UWP icon selector/fallback unit tests; grid/list keyboard navigation & scroll bounds; `y >= 240 DIP` clamping across DPIs; `Alt+Space` hotkey wiring & cleanup.

### Task 12 (Phase 2B): Built-in On-Demand Visual Settings Control Panel (Pure Native, 0 MB Closed)
- **Files:** `src/ui/settings_window.rs`, `src/config.rs` (multi-key comment-preserving atomic persist), `src/core/events.rs`, `src/main.rs`
- **Requirements:**
  - Pure-native Win32 + Direct2D/DirectWrite window (`760 × 540 DIP`, `760 × 648 DIP` since Phase 3B, DPI-aware, dark/light chrome, **zero WebView2**).
  - **Strict On-Demand Lifecycle:** Instantiated ONLY when opened (`Control Center → Settings/Customize`, `Glass Power Menu → Settings` optional or `Tray → Settings...`) and **completely destroyed (`DestroyWindow` + drop struct = `None`)** on close, scheduling fast post-close trim so RAM returns to `< 30 MB` baseline immediately (`0 MB` idle overhead).
  - **Sidebar Navigation:** `General`, `Dock`, `Appearance`, `Control Center & Clock`, `Launcher & Hotkeys`.
  - **Interactive Native Controls (all drawn cleanly with Direct2D vector UI, zero emoji):**
    - `General`: `Start with Windows` toggle, `Hide Windows Taskbar` toggle (with live status + brief safety note), `Debug Log` toggle, `Open Config Folder` button, and **2-click `Reset to Defaults`** button (restores `Config::default()` live while keeping pinned apps intact).
    - `Dock`: `Visibility Mode` segmented control (`Dodge | Auto-Hide | Always`), `Dock Size Scale` slider (`70%–140%`, default `88%`), `Bottom Margin` slider (`0–24 DIP`, default `6 DIP`), `Icon Magnification` toggle + peak intensity slider (`1.0×–1.6×`), `Control Island Style` (`Detached | Attached`).
    - `Appearance`: **1-Click Theme Presets** (`Pure Clear`, `Simple Island Frost`, `Obsidian Glass`, `Midnight Glass`), **Glass Transparency slider (`0%–100%` clarity → `glass_opacity 0.0..=0.85`)**, **Blur Intensity slider (`2.0–8.0 DIP`)**, **Glass Tint Swatches** + custom `#RRGGBB` hex input, **Text & Icon Color** (`Auto | Dark | Light`), and a **Live Mini Preview** bar.
    - `Control Center & Clock`: Enable Mini Control Island toggle, Show Dedicated Tray `^` button toggle, Show Clock & Calendar toggle, 24-hour clock toggle, Show Media Card toggle (note: off by default for Nusa).
    - `Launcher & Hotkeys`: Enable Launcher Icon on Dock toggle, configurable hotkeys (`launcher_hotkey` `Alt+Space`, `power_menu_hotkey` `Alt+X`, `project_hotkey` `Alt+P`) with live validation & enable/disable toggles.
  - Every control applies **live 60fps** to the running Dock/Control Center immediately, and persists via debounced (300ms) comment-preserving atomic `config.toml` write.
  - **Visual polish after the audit:** smoked glass (`DIALOG_OPACITY = 0.70`, `DIALOG_BLUR = 14 DIP`, text `>= 4.5:1` on every layer above any desktop), a floating inset sidebar, frosted pill for the active tab, specular rim + check badge on the chosen preset, ring and dot inside the chosen swatch, page subtitles, and cards with a specular upper edge (`theme::Layers`, `Canvas::layer`). `ACCENT_BLUE` only marks switches that are on, slider fills, the caret and the keyboard focus. The Launcher search field has the same `Rim::Control` as the glass around it instead of a blue border.
- **TDD Tests:** Theme preset values & round-trips; control hit-testing & value-to-slider mapping across DPI; multi-key comment-preserving atomic persist; open/close lifecycle leaves `settings_window.is_none()` and leaks zero handles.

### Task 12.5 (Phase 2B): Glass Display Projection (`Project` / `Alt+P`) & 2-Click Power Confirmation
- **Files:** `Cargo.toml` (add `Win32_Devices_Display`), `src/platform/display_project.rs`, `src/ui/{project_popover,control_center,glass_menu,icons_vec}.rs`, `src/config.rs`, `src/platform/hotkeys.rs`, `src/main.rs`
- **Requirements:**
  - `config.rs` & `hotkeys.rs`: Add `project_hotkey = "Alt+P"` (empty string disables; parsed via existing `Hotkey::parse`, registered via `RegisterHotKey`, zero `WH_KEYBOARD_LL`).
  - `platform/display_project.rs`: Native Win32 `QueryDisplayConfig` (detect current active topology: `Internal`, `Clone`, `Extend`, `External`) + `SetDisplayConfig(None, None, SDC_APPLY | topology)` executed safely with graceful error reporting when only one display is attached (never panics or blacks out primary display).
  - `ui/project_popover.rs`: Clear Liquid Glass popover (`276 DIP` wide, anchored `10 DIP` above dock, `y >= 240 DIP`, lazy GPU surface dropped on close + fast 3s trim) with crisp dual-display Direct2D vector icons (`icons_vec.rs`), active `#0A84FF` left accent indicator, keyboard navigation (`KeyWatch::Menu`), click-outside dismiss (`RIDEV_INPUTSINK`), 4 topology rows (`PC screen only`, `Duplicate`, `Extend`, `Second screen only`), and bottom `More Display settings` (`ms-settings:display`).
  - `ui/control_center.rs`: Top utility row `[Screenshot | Project]` + single deduplicated `Settings` pill in footer alongside `Battery` (`[Battery | Settings]`); `system_controls::sleep` checks `GetPwrCapabilities` so Modern Standby (S0) laptops enter instant display-off sleep instead of silently hibernating (S4).
  - `ui/glass_menu.rs`: Add **2-click inline safety confirmation** on `Restart` and `Shut down` buttons (1st click arms the button in `#FF453A` red and changes the hint line below to `"Click again to Restart"` / `"Click again to Shut down"`; 2nd click executes; moving to another item or closing resets the armed state).
- **TDD Tests:** `project_hotkey` config parsing & default; `DisplayTopology` classification & error handling; `ProjectPopover` layout, hit-testing, keyboard navigation, and `y >= 240 DIP` clamping; `GlassMenu` 2-click confirm state machine (`Restart`/`Shut down` require 2 confirmations, `Lock`/`Sleep`/`Sign out` stay 1-click, hover/selection change or close disarms).

### Task 13: Phase 2 End-to-End Integration, Memory Audit & Visual Verification
- **Files:** `src/main.rs`, docs sync (`README.md`, `ARCHITECTURE.md`, `DESIGN_SYSTEM.md`, `PRD.md`, `IMPLEMENTATION_PLAN.md`)
- **Requirements:**
  - Run all 4 Cargo gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release` (`< 3.5 MB`).
  - **Live Verification alongside `nusa.exe` (Windows 11 26H2, 1920×1200):**
    - Measure idle RAM (`WorkingSet64 < 30 MB`), RAM with Settings GUI open (`+4..8 MB`), RAM 5s after closing Settings/Control Center/Launcher/Project (back to `< 30 MB`, ideally `< 10 MB`), 5s idle CPU (`0.0%`), `0` WebView2 processes, flat GPU memory across 20+ open/close cycles.
    - Test `hide_windows_taskbar = true` + `bottom_margin_dip = 6.0` + `taskkill /T /F` watchdog recovery (`< 100 ms`).
    - Capture & visually inspect cropped screenshots of: (1) Dock with unplated UWP icons over white/dark/colorful desktops, (2) Control Center `[Screenshot | Project | Settings]` + Glass Display Projection (`Alt+P`) popover, (3) Glass Power Menu showing armed red 2-click `Shut down` state, (4) Glass App Launcher empty grid & active fuzzy search + inline math, (5) Built-in Visual Settings Control Panel (Appearance presets + live preview), (6) Full coexistence with active `nusa.exe`.

---

## Phase 3 — Optical, Audio & Anti-Mainstream Daily-Driver Polish (Tasks 14–20)

*All Phase 3 modules strictly preserve `< 30 MB` idle Working Set, `0.0%` idle CPU, zero WebView2, and zero global keyboard hooks by default (the opt-in `intercept_win_key` of Task 16.5 is the only one).*

**Phase 3A status (Tasks 14–16): Completed & Shipped on `main` @ `3fd333f` (`502/502` tests, `1.25 MiB` binary, default `Attached` dock).** New config keys: `dock_audio_wave = false`, `show_hardware_osd = true`, `control_pill_style = "attached"`.

### Phase 3A+ — Shell & Connectivity Polish *(Completed & Shipped on `main` @ `3ae1a66` — `616/616` tests, `1.39 MiB` binary)*

**Phase 3A+ status (Tasks 16.1–16.5): Completed on the feature branch (`616/616` tests, `1.39 MiB` binary).** New config keys: `launcher_search_files = true`, `intercept_win_key = false`. What was built differently from the text below, and why:
- **16.2:** `System.Devices.Aep.BatteryLevel` does not exist, so the battery comes from the PnP property of the device. Windows lets a program connect and disconnect audio devices only; all others open `ms-settings:bluetooth`.
- **16.3:** `EnumWindows` does not list the pop-up of Windows, `FindWindowExW` does. Hiding alone left it on the screen for one frame with about every twentieth key, so it is transparent as well while our pill is there. A guard thread does both (`ARCHITECTURE.md`, Rule 1).
- **16.4:** The catalog has `132` entries. The file search takes up to `1,500` entries, because the three folders of the test PC alone hold about `1,320`. `Care Center` was in the index already; missing were the name of its maker (`acer care`) and two shortcuts beside the folder `Programs`.
- **16.5:** The hook does not only rest while an app fills the screen, it is removed.
- **Beyond the tasks:** Several messages are now drawn as one picture, because the launcher was up to `450 ms` behind quick typing. The guard of the pop-up starts again with Explorer.

- **Task 16.1 — Inline Wi-Fi Password Input (`platform/wifi_scan.rs`, `ui/control_center/wifi.rs`):** Clicking an unsaved WPA2/WPA3-Personal network expands an in-place Clear Glass password row (`•` masked input + Show/Hide eye + `Connect`/`Cancel`) inside `← Wi-Fi` (temporarily taking keyboard focus cleanly like Launcher, zeroizing password buffer immediately after `WlanSetProfile` + `WlanConnect`, never logging passwords). WPA-Enterprise (802.1X) still links cleanly to `ms-settings:network-wifi`.
- **Task 16.2 — In-Place Clear Liquid-Glass `← Bluetooth` Sub-Page (`platform/bluetooth_devices.rs`, `ui/control_center/bluetooth.rs`):** Clicking `Bluetooth >` transitions Control Center **in-place** to `ControlView::Bluetooth` (`← Bluetooth` header + Refresh + ON/OFF toggle + paired Bluetooth Classic/BLE devices via WinRT `DeviceInformation` / Win32 Bluetooth showing `Connected`/`Paired`, device-type icon, optional battery %, 1-click Connect/Disconnect where supported, and `Add device / More Bluetooth settings` footer). Zero background handles when closed (`0 MB` idle).
- **Task 16.3 — Bulletproof Windows Volume/Brightness Flyout Suppression (`platform/flyout.rs`, `platform/win_tracker.rs`, `main.rs`):** Eliminate double OS volume/brightness pills on Windows 11 26H2 by also watching `EVENT_OBJECT_UNCLOAKED` + performing a targeted `EnumWindows` lookup for visible small `XamlExplorerHostIslandWindow` (`< 420×110 DIP`, `explorer.exe` PID only) on `osd.show()` and right after — zero effect when `show_hardware_osd = false`.
- **Task 16.4 — Deeper Glass Launcher Search: System Settings Catalog, OEM UWP Fix & Shallow Local File Search (`core/system_catalog.rs`, `core/launcher_state.rs`, `platform/launcher_index.rs`, `ui/launcher_popover.rs`):**
  - Add curated ~65+ Windows System Settings & Admin Tools catalog (`Mobile hotspot`, `Cast`, `Wi-Fi`, `Bluetooth`, `Display`, `Sound`, `Battery`, `Power`, `Storage`, `Windows Update`, `Installed apps`, `Startup apps`, `Personalization`, `Privacy`, `Location`, `Device Manager`, `Disk Management`, `Task Manager`, `Control Panel`, `Environment Variables`, `Registry Editor`, `Services`, `Snipping Tool`, `Sleep`/`Lock`/`Restart`/`Shut down`) with rich synonyms & crisp vector icons.
  - Audit & fix OEM UWP app indexing (e.g., `Care Center`) so all installed `shell:AppsFolder` UWP apps resolve accurately by user-visible `SIGDN_NORMALDISPLAY`.
  - Add toggleable (`launcher_search_files = true` in Settings → Launcher & Hotkeys) lightweight on-demand shallow (depth 1–2, capped) file & folder search across `Desktop`, `Downloads`, and `Documents` refreshed lazily only when Launcher opens (`0%` idle CPU).
- **Task 16.5 — Opt-In Native `Win` Key Replacement (`platform/win_key.rs`, `config.rs`, `ui/settings_window.rs`, `main.rs`):**
  - Config `intercept_win_key = false` default, exposed in Settings → Launcher & Hotkeys with a clear 1-line note about game anti-cheat/Defender.
  - When `true`, spawns a dedicated ultra-thin `WH_KEYBOARD_LL` thread inspecting strictly `VK_LWIN`/`VK_RWIN` + `S`/`X`/`P`/`A` (never logging typed text!): lone `Win` tap -> Glass Launcher, `Win+S` -> Glass Launcher, `Win+X` -> Glass Power Menu, `Win+P` -> Glass Project, `Win+A` -> Glass Control Center; passes all other `Win+*` chords untouched; unhooks immediately on `false` or exit.

---

### Phase 3B — Custom Clock, Dock Battery, Energy Saver & Anti-Mainstream Daily-Driver Polish *(Completed & Shipped on `main` @ `ce651d4` — `742/742` tests, `1.53 MiB` binary)*

**Phase 3B status (Tasks 17–20): Completed & Shipped on `main` @ `ce651d4` (`742/742` tests, `1.53 MiB` binary).** New config keys: `show_dock_battery = true`, `dock_battery_percent = false`, `calendar_clock_style = "clean"`, `adaptive_auto_contrast = true`, `enable_clipboard_history = true`, `clipboard_hotkey = "Alt+V"`. What was built differently from the text below, and why:
- **17, Energy Saver:** On the test PC (build 26300), Windows takes the threshold for AC without an error, but starts Energy Saver only on battery. While plugged in, the tile therefore goes back within about `2 s`, and the Control Center turns to `← Battery & Power`, which says why and links to the settings of Windows. The switch of Windows itself for AC is not documented and is not used.
  - Switched on by the user, it lasts until the PC is plugged in. Then the user's own thresholds come back. They are kept in `energy-saver.toml` beside `config.toml` meanwhile, not in the config itself.
  - If the user switches it off while the charge is below their own threshold, the threshold is `0` until the PC is plugged in. Otherwise Windows would start it again at once.
- **17, battery:** Below `20%`, the whole symbol has the color, not only its charge. The tile for Energy Saver is hidden together with the battery on a PC that has none. The dock in the preview of the Settings does not show a battery.
- **17, clock:** The calendar is `390 DIP` high, and the Settings window `648 DIP`, so that the new rows fit without scrolling.
- **18:** The light is measured on strips beside the dock and above it, not behind it, and `WDA_EXCLUDEFROMCAPTURE` is not used (`ARCHITECTURE.md`, Rule 6). The dock also looks when the pointer reaches it, and a second and third time after each change. A window that ends exactly at the edge of the dock can therefore be judged wrongly, and another tab in the same browser window counts only when the pointer reaches the dock.
- **19.1:** It is in `platform/drag_drop.rs` (there is no `drop_target.rs`). Documents and folders have the whole width of an icon and not only its middle, because documents cannot be pinned, so the gaps have no use for them.
- **20, clipboard:** `Clipboard Viewer Ignore` with spaces, as KeePass writes it, counts as well as the name without them. A text above `256 KB` is not kept at all. Only what is marked can be left out: many password managers that run as an extension of a browser cannot mark what they copy. The scrolling list of the pages moved to `ui/list.rs` and is used by both.
- **20, eyedropper:** The loupe stands beside the pointer and is hidden for the last look, instead of `WDA_EXCLUDEFROMCAPTURE`. So it can be seen in recordings. The picked color also gets into the clipboard history, like every other text. The pill `Copied #0A84FF` also comes when `show_hardware_osd = false`.

Not tried on the real thing: everything that needs the battery to be in use (Energy Saver that really starts, amber, red, the time that is left), because the test PC was plugged in all the time; this has unit tests and pictures drawn with made-up values. The same goes for a second display and for `125%` and `150%`.

- **Task 17 — Dock Live Battery, 1-Click `Energy Saver` & Customizable Calendar Clock (`Clean` · `Pixel Matrix` · `Flip Glass`):**
  - Dockbar live battery icon (`show_dock_battery = true`, `dock_battery_percent = false` optional `%`): `#30D158` green + bolt `⚡` when charging, leaf badge on Energy Saver, `#FF9F0A` amber `<= 20%`, `#FF453A` red `<= 10%` (`WM_POWERBROADCAST`, `0%` idle CPU).
  - Native 1-click **`Energy Saver`** quick-toggle in Control Center (`[ Keep Awake | Energy Saver | Lock | Sleep ]`) via `PowerWriteDCValueIndex` / `PowerWriteACValueIndex` (`ESBATTTHRESHOLD` = `100` ON, restoring saved original threshold on OFF, fallback `ms-settings:powersleep`).
  - Customizable Big Calendar Clock (`calendar_clock_style = "clean" | "pixel" | "flip"`) in `ui/calendar_popover.rs` + Settings → Control Center & Clock + subtle header cycle button: pure Direct2D `5×7` rounded dot-matrix **`Pixel Matrix`** digits, split-card **`Flip Glass`** digits, and **`Clean`**.
- **Task 18 — Real-Time Screen-Edge Adaptive Auto-Contrast:** Event-driven (`EVENT_SYSTEM_FOREGROUND` / window move/display change, `0.0%` idle CPU) behind-dock desktop luminance probe with hysteresis so `text_color_mode = "auto"` flips cleanly between crisp dark ink over bright white windows and light ink over dark desktops without heavy halos (`adaptive_auto_contrast = true`).
- **Task 19 — Drag-File-Onto-App-Icon & In-Place `← Battery & Power` Vitals Micro-Card:**
  - Dragging a file/folder onto an existing dock app icon highlights it with a glass ring and opens that file directly in the target app (dropping between icons / empty space still pins!).
  - Clicking Control Center's `Battery` pill transitions in-place (`ControlView::Battery`) to show live RAM usage (`GlobalMemoryStatusEx`), battery time estimate, Energy Saver status, and 1-click **Windows Power Mode switcher** (`Best Power Efficiency / Balanced / Best Performance` via `PowerSetActiveOverlayScheme`, `0%` idle CPU).
- **Task 20 — Opt-In Clear Glass Clipboard History (`Alt+V` / `Win+V`) + Quick Color Eyedropper (`Pick Color`):**
  - Event-driven `AddClipboardFormatListener` (`0.0%` idle CPU, `< 2 MB` capped ring buffer, strictly honoring `ExcludeClipboardContentFromMonitorProcessing` / `CanIncludeInClipboardHistory` to ignore password managers!) + Clear Glass history popover (`Alt+V`, or `Win+V` when `intercept_win_key = true`) + 1-click **Screen Color Eyedropper** (`Pick Color`, circular glass loupe copying `#RRGGBB` to clipboard).
---

### Phase 3C — Top-Edge Rhythm Liquid Wave, Direct Dockbar Custom Clock & Offline Clipboard/Emoji Hub *(Next Active Wave — branch `feat/phase3c-wave-dockclock-hub`)*

- **Task 21 — Top-Edge Rhythm-Reactive Liquid Music Wave (`core/spectrum.rs`, `ui/wave.rs`, `ui/compositor.rs`, `main.rs`):**
  - Upgrade DSP in `core/spectrum.rs`: couple band output to **true RMS loudness envelope** + **bass/kick spectral-flux beat punch (`45–180 Hz`)** instead of flat AGC normalization; speed up attack/decay (`RISE ~0.03s`, `FALL ~0.16s`), remove fake `calm` idle sway so quiet music stays gentle and loud beats jump crisply with the rhythm.
  - Move `WaveLayer` from inside `panes[0].container` to **`surface.root` positioned behind `surface.foreground`** so the wave crests `~22–28 DIP` above the **top rim** of the dock pill (inside existing canvas height, `100%` click-through, behind magnified icons & tooltips), ducking smoothly while any popover is open above the dock.
  - **Multi-Pane `Attached` & `Detached` Continuity:** Render a single synchronized global spectrum field across all visible dock glass panes (`surface.panes`), tapering smoothly to `0` at the rounded corners of **each** pill (never bridging across empty space in `Detached` mode; future-proof for 1, 2, or N pills), adaptive to Light/Dark glass ink, `30 FPS` active / `0 FPS` idle.
- **Task 22 — Direct Dockbar Custom Digital Clock (`ui/clock_face.rs`, `ui/dock_layout.rs`, `ui/compositor.rs`, `config.rs`, `ui/settings_window.rs`):**
  - Render `calendar_clock_style = "clean" | "pixel" | "flip"` **directly inside the dockbar's `DockTarget::Clock` slot** (in sync with the Calendar popover header, labeled **`Clock style`** in Settings → Control Center & Clock), plus `show_dock_date = true` toggle in Settings.
  - Compact Direct2D `5×7` dot-matrix **`Pixel Matrix`** capsule and twin split-card **`Flip Glass`** tiles fit cleanly inside `ICON_REST = 44 DIP` height (with crisp optional `24 Dec` date beneath, or larger clock face when `show_dock_date = false`), with fixed per-style `IslandRoom::clock` width so minute ticks never shift the dock.
- **Task 23 — Full Offline Clear Liquid-Glass Clipboard & Input Hub (`core/clipboard_state.rs`, `core/input_catalog.rs`, `platform/clipboard.rs`, `platform/clipboard_history.rs`, `ui/clipboard_popover.rs`, `ui/compositor.rs`, `config.rs`, `main.rs`):**
  - Upgrade `ClipboardPopover` into a **4-tab offline hub** (`Clipboard` · `Emoji` · `Kaomoji` · `Symbols`) + subtle header **`GIF ↗`** button launching Windows' native `Win+.` GIF picker on demand (100% offline, zero telemetry/API keys).
  - **Image Clipboard Capture:** Support `CF_DIB` / `CF_DIBV5` screenshots/images (up to `5` images capped `<= 12 MB` total RAM, crisp preview thumbnails dropped on close, zero disk writes, strictly checking all 4 privacy formats BEFORE reading text or image!).
  - **1-Click Auto-Paste (`clipboard_auto_paste = true` default):** Selecting any clip/image/emoji/kaomoji/symbol copies it, closes the popover, ensures `behind_popover` has foreground focus if search input was active, and sends synthetic `Ctrl+V` (`SendInput`, `OWN_KEY`) — or copy-only when `clipboard_auto_paste = false`.
  - **Offline Emoji (Direct2D `D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT` + `Segoe UI Emoji`), Kaomoji & Symbols Tabs:** Instant search filter bar, category pills, session `Recent` emojis, keyboard navigation, and zero idle GPU/CPU when closed.
- **Task 24 (Future Optional) — Hardware & Packaging Extensions:** Optional Sparse MSIX Package Identity for native `UserNotificationListener` Glass Notifications, passive AirPods Pro/Max BLE Battery Card (`0x004C` type `0x07`), and optional `glass_style = "liquid"` D3D11/D2D subtle optical edge refraction (`0%` idle GPU).
