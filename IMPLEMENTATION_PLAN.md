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
  - Pure-native Win32 + Direct2D/DirectWrite window (`760 × 540 DIP`, `760 × 648 DIP` since Phase 3B, `760 × 708 DIP` since Phase 3C, DPI-aware, dark/light chrome, **zero WebView2**).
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

### Phase 3C — Top-Edge Rhythm Liquid Wave, Direct Dockbar Custom Clock & Offline Clipboard/Emoji Hub *(Completed & Shipped on `main` — `821/821` tests, `1.67 MiB` binary)*

**Phase 3C status (Tasks 21–23): Completed & Shipped on `main` (`821/821` tests, `1.67 MiB` binary).** New config keys: `show_dock_date = true`, `clipboard_auto_paste = true`. `calendar_clock_style` keeps its name and is called `Clock style` in the Settings. What was built differently from the text below, and why:
- **21, place of the wave:** It is not a layer on `surface.root` but a click-through window of its own, directly below that of the dock (`ui/wave_window.rs`). Windows shows nothing of a window outside of its region, also nothing of its composition. So a layer above the pills would need a larger region, and that would take the clicks from the app behind. The result is what the text asks for: icons and names are in front, and every click above the pills goes through. The window exists only while music plays.
- **21, seamless glass (after the audit):** The wave is the frosted glass of the dock itself and no longer light water above a straight edge: the same blur, tint, sheen and rim, cut along the curve with a `CompositionPath` (`ui/glass_shape.rs`). The audit asked for a pane that ends at the upper edge of the pill, above the pane of the dock. That was built and measured first. On one color it is perfect, but above text there is a fold at the seam, because each pane blurs up to its own border: `42` levels of brightness from one row of pixels to the next, or `28` if the blur of the wave reaches below the seam. So the window has the whole glass of the pills while music plays, and the dock hides its own in the same frame: `4` levels, one blur, one tint and one outline.
- **21, the straight edge:** It does not fade, it is the edge that moves. While the glass is bent, the dock draws no line at all between its round corners, and the rim is on the curve. When the music ends, the curve sinks until it is the straight edge again, and only then the dock draws its own. When music begins, the glass swells from the straight edge within about `0.15 s`, and it sinks in the same way when somebody mutes it. In films of the beginning, of a mute and of the end, every column of pixels has exactly one line in each of the `228` frames.
- **21, shadow:** It has the same curve, and what is behind the glass is cut out of it by the composition instead of the region of its window. On white, the old shadow had a darker band there (`242`, `237`, `241`), and now all rows are the same.
- **21, making room:** The wave also sinks below the pill of the OSD, not only below popovers.
- **21, loudness:** The loopback hears the music before the master volume. The height is therefore multiplied by the volume of Windows (`0.25 + 0.75 × volume`), and `0 %` counts as muted. The sound driver of the test PC levels music out before that. Its quiet songs are therefore not as low, and its loud ones not as high, as their files would make them.
- **21, cost:** The process itself takes less than with the band of water (`78–172 ms` instead of `266–297 ms` CPU in 5 s, and nothing of the GPU instead of `1.2 %`). But `dwm.exe` has to blur the moving glass and its shadow anew `30` times in a second: `5.9–7.0 %` of the GPU instead of `2.4 %`, and `16–25 %` of one processor core instead of `7–14 %`. That is the price of real glass. Without music, nothing of it is left.
- **22, sizes:** Every dot has whole pixels, so the capsule of `Pixel Matrix` is `25–31 DIP` high with the date and `35–38 DIP` without it (at `scale = 1.0`), depending on the scale and the DPI. It always fits into the `44 DIP` of an icon.
- **22, width:** The room is that of the widest month and not of the current one, so that the dock does not move on the first day of a month either. The calendar stays open when its button changes the clock, although the dock below it gets another width. For that, the region of the dock is redrawn at once, and the dock is drawn three more times (`ARCHITECTURE.md`, Rule 1).
- **22 and 23, Settings:** The window is `708 DIP` high, so that the new rows fit without scrolling.
- **23, a bug from Phase 3B:** The history opened the clipboard without a window. Windows then lets in every other program that does the same, and the copy that was being read got lost: about four of ten while two docks ran side by side. Now it has a window for that, and every copy arrived.
- **23, pictures:** A screenshot of the whole screen has `9.2 MB` and would be above the limit of `8 MB`. Nearly always its alpha channel is not used, so it is kept with `24` bits (`6.9 MB`). With `12 MB` for all, there can be fewer than five pictures. If an app copies a text and a picture together, the text counts. The same picture is listed twice if it was copied once as `CF_DIB` and once as `CF_DIBV5`.
- **23, paste:** The dock always waits for `30 ms`, also if the app never lost the focus, and until the user holds neither `Enter` nor a modifier (at most `700 ms`). Is another window in front by then, nothing is pressed. An app that runs as administrator takes no keys from the dock.
- **23, emoji:** `849` instead of `500–800`. Direct2D needs `8–25 ms` for the first drawing of one of them, so a thread draws them beforehand (`ui/emoji.rs`). The very first opening of the tab fills within `0.6–0.8 s` from the top left, every later one is there at once. While the tab is open, the working set is about `30–39 MB`, and seconds after closing it is what it was before.
- **23, what is copied in passing:** Emoji, faces and symbols go through the clipboard with a mark that says private, so neither this history nor the one of Windows lists them. The former content is not put back on the clipboard, but can be chosen from the history.
- **23, hub:** It belongs to the clipboard history: with `enable_clipboard_history = false`, there is neither `Alt+V` nor any tab. It always opens on `Clipboard`. The search field takes the keyboard only after a click on it, or with `Up` from the names of the sections, so that the app in front keeps the focus.
- **23, `GIF ↗`:** `Win+.` opens the panel of Windows on its overview, with a section for GIFs. There is no documented way to open the GIFs directly.

Not tried on the real thing: `125%` and `150%` (there are pictures of the hub drawn at both, and unit tests for the dots of the clock and for the glass of the wave), a second display, an app that runs as administrator, and pasting into other apps than a small editor made for the test. One ink per pane is still the rule: if the hub covers a white window and a dark one at the same time, the text above one of them is harder to read.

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
---

### Phase 3D — True PWA Identity, Safe `End task`, Split-Pane Launcher & Persistent Pinned Clips *(Completed & Shipped on `main` — `931/931` tests, `1.80 MiB` binary)*

**Phase 3D status (Tasks 24–26): Completed & Shipped on `main` (`931/931` tests, `1.80 MiB` binary).** No new config key, no new crate. What was built differently from the text below, or decided on the way, and why:
- **24, TikTok:** Its window belongs to the `msedge.exe` that was running before, and that process has no package identity. The relaunch properties of the window are empty. Only its AppUserModelID says that it is TikTok, so its name, its icon and its start come from the Start Menu, by that ID (`core/app_identity.rs`). A pin of it opens the window of TikTok after about `0.4 s`.
- **24, profiles:** `Brave.UserData.Profile6` stays below the icon of Brave, because it is Brave itself with other bookmarks. Web apps never do. `Lynk.id` opens as an ordinary tab of Chrome on the test PC, so it is a part of Chrome there.
- **24, doubles:** `Google Chrome` was there twice because a pin knew it by its path and the index by the ID of its shortcut. Pins now take over the key of the index. `calc.exe` and `notepad.exe` only start the apps of the Store, and count as these.
- **24, `End task`:** More than the text asks for: `37` protected programs instead of `10`, checked when the menu opens and again right before each process ends. Of programs that run something else each time (`python.exe`, `cmd.exe`, `java.exe`, …), only the process with the window goes. An app that runs as administrator has no such entry, because it would do nothing.
- **24, wheel and middle click:** The pill comes also with `show_hardware_osd = false`, because nothing else would show the new volume. Turning up ends a mute.
- **25, results:** Six per group on `All`, with `4 more ›` at the end of the title. Without that, `Settings` would be far below twenty apps. Names in which the letters are only scattered show up when nothing else fits. The tab `Files` follows `launcher_search_files`.
- **25, the way to the card:** The pointer crosses other rows on its way to a button of the card. These are not chosen as long as its direction leads to the card, or the card would show another app by then.
- **25, menu:** Its glass is denser above the launcher (`MENU_DENSITY = 0.36`). In the first pictures, its text was hard to read above colored icons.
- **25, `App settings`:** Opens the list of all apps (`ms-settings:appsfeatures`), as the text says, and not the page of the one app.
- **26, selection:** A click on a row selects it, and so do the arrow keys. The three buttons also show up on the row below the pointer, so that copying takes one click.
- **26, `Clear`:** The first click removes what has no pin. If there are pins, it asks `Clear pins?` in red, and only the second click takes them, with their files.
- **26, limits:** Pins have their own (`100` texts, `20` pictures), so that they never push the history out, and the other way around.
- **26, order on the disk:** A deletion goes before everything that is written. Once in an earlier version, a deleted picture was still there half a second after the click. Most likely it waited for the list to be written: while the test PC was busy, about one of `600` small writes took one to two seconds. Now the file is gone after `1–5 ms`.
- **26, height:** The pane is as high as its rows need, but it never gets lower below a pointer that clicks. The first version did, and the second of two quick clicks on a cross hit another row.
- **26, switched off:** `enable_clipboard_history = false` keeps the pins on the disk. The text does not say it, and deleting somebody's notes with a switch would be a bad surprise.
- **A test from Phase 3C was unreliable:** The one about the memory of the driver after hundreds of emoji failed in about one of six runs, because it read the memory `2 ms` too early. It waits now, and still fails every time with the defect that it is for.

Measured with the release build beside Nusa and the dock of the user (`1920×1200`, `100%`). Zero child processes and zero WebView2 at all times:

| | Working Set | Private | CPU in 5 s | GPU memory |
| :--- | :--- | :--- | :--- | :--- |
| Idle | `2.9 MB` | `0.8 MB` | `0 ms` | `30.4 MB` |
| Idle after a restart with pins | `2.2 MB` | `0.6 MB` | `0 ms` | `30.4 MB` |
| Launcher with two columns | `52.7 MB` | `26.8 MB` | `0 ms` (once `359 ms` while icons load) | `43.9 MB` |
| 6 s after the launcher | `0.3 MB` | `0.1 MB` | `0 ms` | `38.2 MB` |
| Clipboard hub with pins from the disk | `23.9 MB` | `10.2 MB` | `0 ms` | `34.8 MB` |
| 6 s after the hub | `0.3 MB` | `0.1 MB` | `0 ms` | `32.3 MB` |

The memory of the GPU while idle is that of the dock itself. The rest after the launcher is a cache of the driver, which the build of Phase 3C has as well (`39.3 MB`).

Not tried on the real thing: `End task` on a web app inside the browser of the user (a small program that plays a browser with a web app took its place), `Restart` and `Shut down` (only unit tests, nobody pressed them in a running dock), `Run as administrator` and `App settings` (only shown, never clicked), `125%` and `150%`, and a second display. Four of `55` exits of a test dock took more than half a second, one of them more than four. While one of them was watched, the whole PC stood still for moments, and the thread for icons, whose end has not changed since Phase 3C, took the longest. The taskbar comes back before that.

- **Task 24 (Phase 3D) — True PWA / Store Web-App Identity, Safe `End task`, Full Dock Context Menu & Quick Ergonomics (`platform/win_tracker.rs`, `core/dock_state.rs`, `platform/icons.rs`, `platform/launcher_index.rs`, `ui/glass_menu.rs`, `ui/compositor.rs`, `main.rs`):**
  - Promote distinct window `PKEY_AppUserModel_ID` + `PKEY_AppUserModel_Relaunch*` properties so Store Edge PWAs (`TikTok`) and Brave/Chrome PWAs (`Gemini Notebook`, `Academic Hub`, `Lynk.id`, `Firefox Private Browsing`) never merge into or show the host browser's icon/launch target; activate `family!app` AUMIDs via `IApplicationActivationManager::ActivateApplication`; filter `Uninstall *` / `\uninstall\` shortcuts & deduplicate Start Menu entries.
  - Add `New window`, `Run as administrator` (desktop apps), `Open file location`, and 2-click red **`End task`** (native Win32 process/package termination including background processes, strictly blocking `explorer.exe`/`ApplicationFrameHost.exe`/`rust-dock.exe` and never killing a PWA's host browser) to dock app context menu + middle-click app icon = `New window`.
  - Add scroll-wheel volume adjustment (`±2%` + Glass OSD) & middle-click mute toggle on dock `Controls` zone + multi-window indicator dots (1–3 crisp dots) beneath dock icons.
- **Task 25 (Phase 3D) — Glass App Launcher Upgrade: Right-Click Context Menu & Split-Pane 2-Column Categorized Search (`core/launcher_state.rs`, `ui/launcher_popover.rs`, `ui/glass_menu.rs`, `main.rs`):**
  - Right-click context menu on every Launcher grid icon & search result (`Open`, live `Pin/Unpin to dock` without closing Launcher, `Run as administrator`, `Open file location`, `App settings`, `Copy path`).
  - Split-pane search layout (`~640–660 DIP`, `y >= 240 DIP`, `0 MB` closed): category tabs (`All` · `Apps` · `Settings` · `Files`), left column (`Best match` + grouped sections), right detail & quick-actions pane (`Open` + inline actions).
- **Task 26 (Phase 3D) — Clipboard Hub Upgrade: Explicit Copy Button + Toast, `+` Quick Notes, Search & Persistent Pinned Clips (`core/clipboard_state.rs`, `platform/clipboard_store.rs`, `ui/clipboard_popover/history.rs`, `ui/clipboard_popover.rs`, `ui/hud_osd.rs`, `main.rs`):**
  - Explicit `[ Copy | Pin | Delete ]` buttons per row (clicking row body only selects); Copy button / `Enter` / `Ctrl+C` copies only + shows brief `"Copied"` / `"Image copied"` Glass OSD toast (Emoji/Kaomoji/Symbols keep 1-click auto-paste).
  - Add search bar + inline **`+`** note composer to `Clipboard` tab (saves immediately as pinned); adapt empty/short list height cleanly.
  - Persist **all Pinned clips** (texts, `+` notes, and pinned images via lossless WIC PNG in `%APPDATA%\rust-dock\clipboard_pins\` + atomic `clipboard_pins.json`) across restarts, deleting PNG files immediately on Unpin/Delete/Clear, while keeping all unpinned history **100% RAM-only** with all 4 privacy guards.
---

### Phase 4 — Glass `Alt+Tab`, `Win+Tab` Mission Control & Liquid-Glass Minimize/Restore Physics *(Completed & Shipped on `main` — `1022/1022` tests, `1.90 MiB` binary)*

**Phase 4 status (Tasks 27–30): Completed & Shipped on `main` (`1022/1022` tests, `1.90 MiB` binary).** Three new config keys (`replace_alt_tab = false`, `overview_hotkey = "Alt+\`"`, `minimize_animation = true`), no new crate. What was built differently from the text below, or decided on the way, and why:
- **27, when it appears:** `0.07 s` after `Alt+Tab`. A quick press changes the window and shows nothing, as in Windows.
- **27, other keys:** While the switcher is open, they reach nobody. The app behind it would take `Alt+F4` for itself.
- **27, `Alt` that goes up unseen:** The hook sees nothing while the PC is locked or while Windows asks about an administrator. A timer asks every `70 ms` whether `Alt` is still down, and only while the switcher is there. If it is not, no window changes.
- **27 and 28, ink:** One ink for a pane that is as wide as the screen was lost above every second window. Each name, symbol and field now has the ink of its own place (`ui/tones.rs`), and these two panes blur a little more (`14 DIP`), because the text of the windows behind them ran through the names.
- **27 and 28, a pointer that rests on the dock:** After `Alt+Tab`, the dock took it for a new visit and opened a preview above the icon. It does not any more.
- **28, `Desktops ↗`:** Opens Task View with `Win+Tab`. The dock presses it itself, and its own hook lets that through.
- **28, height:** The pane keeps its size while somebody types, or the cards would jump below the pointer.
- **29, order:** Windows tells of a minimized window only when it is no longer on the screen. In the first films from the real display, there was a gap of one to three frames after a click on `—`, and then the whole window once more. The dock now hears the press on that button (`EVENT_SYSTEM_CAPTURESTART`, no hook for the mouse) and puts the same picture above the window while the button is still down: no gap in `16` of `16` clicks of `80` and `110 ms`, and one frame in `2` of `8` very quick ones (`65 ms`). What goes without a warning, such as a tap on a touchpad (`8 ms`), joins the stream on its way about `0.1 s` later, and never shows the whole window again.
- **29, copies of the screen are no proof:** `BitBlt` shows glass as it was, and neither the gap nor the trace below was in its pictures. The films of this phase come from Desktop Duplication.
- **29, trace on the glass:** After a minimized window, a blue haze stayed on the dock behind the icon. Windows does not blur the glass again when the window below it is destroyed. A few empty frames before that are the cure.
- **29, Energy Saver and full screen:** Windows animates by itself then, as the user has set it.
- **29, one switch:** `iMinAnimate` also belongs to maximizing, so a maximized window is at its place at once while the dock animates.
- **29, watchdog:** It has two duties now and starts with `minimize_animation`, also while the taskbar is visible.
- **29, no picture:** A window that must not be copied, and one that began minimized, flow as a card of glass with icon and name.
- **30, exit:** `IconWorker` was not the only one that could be slow. The list of packaged apps took its full `100 ms` when the dock was closed in its first seconds, and every thread had a patience of its own. All of them share `40 ms` now, and `120 ms` after everything is saved the process ends itself. The window of the dock went last, so it stayed on the screen for as long as Windows needed for the process. It goes first now.
- **30, pictures:** They are encrypted as well, because a pinned screenshot is no less private than a text. Files of Phase 3D are encrypted at the first start.

Measured with the release build beside Nusa and the dock of the user (`1920×1200`, `100%`). Zero child processes and zero WebView2 at all times, except for the watchdog:

| | Working Set | Private | CPU | GPU memory |
| :--- | :--- | :--- | :--- | :--- |
| Idle | `2.5 MB` | `0.7 MB` | `0 ms` in 5 s | `32.0 MB` |
| `Alt+Tab` open, 5 windows | `10–20 MB` | `5–9 MB` | `0–31 ms` in 5 s | `37.5 MB` |
| 6 s after it | `0.3–3.6 MB` | `0.1–1.3 MB` | `0–16 ms` in 5 s | `34.3 MB` |
| Window Overview open, 5 windows | `22.1 MB` | `8.6 MB` | `0 ms` in 5 s | `41.9 MB` (`52.0 MB` with 16) |
| 6 s after it | `3.8–10.9 MB` | `1.5–4.0 MB` | `0–16 ms` in 5 s | `34.6 MB` |
| A window that is minimized, at most | `38.3 MB` | | `78–188 ms` in `0.9 s` | `54.7 MB` |
| A window that comes back, at most | `44.9 MB` | | `141–188 ms` in `0.9 s` | `56.2 MB` |
| 6 s after both | `0.3–4.1 MB` | `0.1–2.0 MB` | `0 ms` in 5 s | `40.0 MB` |

The memory of the GPU while idle is that of the dock itself. The `2–9 MB` that stay afterwards are a cache of the driver, as in Phase 3C and 3D: `40.0 MB` after 2 of these flows and `40.5 MB` after 14.

Frames on the real display: one every `16–17 ms`, about `0.25 s` from the first frame that moves to the icon, whose width goes `35 → 38 → 36 → 34 → 35` pixels within `0.12 s`. Exit (20 of them, also right after the start and in the middle of a flow): out of sight after `14–48 ms`, and the process ended after `54–163 ms` in 19. `taskkill /T /F`: the taskbar after `40–48 ms` (4 of 4), `iMinAnimate` after `45–53 ms` (6 of 6).

**The test PC stands still at times**, also without a test dock: the disk for `0.8–1.9 s` several times in five minutes, and now and then the processor and `dwm.exe` with it (`7.7 GB` of memory, `85 %` full).
- *Exit:* 5 of about `70` took longer than `200 ms` (`402–1631 ms`). The disk stood still during 4 of them, and nobody watched the fifth. In the two whose threads were watched, the dock had ended itself after `123 ms`, and Windows waited for the disk. With the window going first, the dock is out of sight after `15 ms` in this case, too.
- *Flows:* `dwm.exe` stood still in the middle of 4 of about `545` flows, for `1.2–2.5 s`. It did not in `440` more that were watched for this, nor in `56` clicks without the animation, which are too few to tell. The cause is not known.
- *Keys:* 1 of `69` windows that were chosen in the overview by typing and `Enter` was not in front after `0.9 s`. Nobody watched the PC in that run. The dock also answered late to what came next, as it does in such a moment.

Not tried on the real thing: a locked PC and the question about an administrator while `Alt+Tab` is open (only unit tests, because both would have been in the way of the user), Energy Saver (only unit tests), a film with real DRM and a window of an administrator (a test window that forbids copies became a card of glass), a game in full screen with an anti-cheat, `125%` and `150%`, and a second display.

- **Task 27 — Glass `Alt+Tab` Live Switcher (`platform/win_key.rs`, `core/switcher_state.rs`, `ui/switcher_popover.rs`, `config.rs`, `ui/settings_window.rs`, `main.rs`):**
  - Opt-in config `replace_alt_tab = false` (Settings → Launcher & Hotkeys), sharing the dedicated non-blocking `WH_KEYBOARD_LL` thread (zero text logging, unhooked completely when `false` or during fullscreen apps / hidden dock).
  - Centered Clear Liquid Glass horizontal strip (`y >= 240 DIP`, lazy GPU dropped on close = `0 MB` idle) with live **`DwmRegisterThumbnail`** previews, app icon badges, window titles, specular selection ring, `Tab`/`Shift+Tab`/arrow/mouse selection, quick close (`Delete`/`×`), and instant focus/restore on `Alt` release.
- **Task 28 — Glass `Win+Tab` Window Overview / Mission Control (`core/overview_state.rs`, `ui/overview_window.rs`, `platform/win_key.rs`, `platform/hotkeys.rs`, `config.rs`, `main.rs`):**
  - Triggerable via configurable non-hook hotkey (`overview_hotkey = "Alt+\`"`) AND via **`Win+Tab`** when `intercept_win_key = true` (leaving `Win+Ctrl+Left/Right/D` untouched for native Windows Virtual Desktops).
  - Full-viewport Clear Liquid Glass Mission Control overlay (keeping top-center `nusa.exe` clear, `0 MB` idle GPU when closed): responsive masonry/grid of all open & minimized windows with live `DwmRegisterThumbnail`, app icon badges, titles, hover close `×`, arrow navigation, **instant type-to-filter** bar, and a `Desktops ↗` button (no fragile undocumented Virtual Desktop GUIDs).
- **Task 29 — Liquid-Glass Minimize & Restore ("Genie / Suck-In") Animation (`platform/anim_guard.rs`, `platform/taskbar.rs`, `ui/genie_window.rs`, `core/genie.rs`, `config.rs`, `main.rs`):**
  - Config `minimize_animation = true` (Settings → Dock; auto-disabled during fullscreen apps or Energy Saver).
  - GPU-accelerated curved Liquid-Glass funnel warp (`~260–280 ms`, 60 FPS) sucking minimizing windows (both dock-click minimize = 0-frame seamless AND titlebar `—` minimize via `EVENT_SYSTEM_MINIMIZESTART` using cached resting bounds + snapshot/live texture, with clean frosted-glass silhouette fallback for DRM/Admin windows) straight into the target dock icon's exact `(x, y)` center, plus subtle catch-bounce on the dock icon and **reverse "Flow Out" restore animation** on un-minimize (`0 MB` idle GPU/RAM once complete!).
  - Crash-safe `SPI_SETANIMATION` (`iMinAnimate = 0`) guard extending `rust-dock-watchdog.exe` so the user's original `iMinAnimate` is guaranteed restored on normal exit, toggle OFF, panic, or `taskkill /T /F`.
- **Task 30 — Instant Shutdown (`IconWorker` Bounded Patience) & Native DPAPI Pin Encryption (`platform/icons.rs`, `platform/clipboard_store.rs`):**
  - Bound `IconWorker` drop wait (`~150 ms`) so exiting or restarting `rust-dock` completes cleanly in `< 200 ms` without hanging on slow shell icon COM calls.
  - Encrypt `clipboard_pins.json` at rest via Win32 `CryptProtectData` / `CryptUnprotectData` (`0` extra crates, current-user scope) with seamless automatic read-migration of plain Phase 3D `clipboard_pins.json` files.
- **Task 31 (Future Optional) — Hardware & Packaging Extensions:** Optional Sparse MSIX Package Identity for native `UserNotificationListener` Glass Notifications, passive AirPods Pro/Max BLE Battery Card (`0x004C` type `0x07`), and optional `glass_style = "liquid"` D3D11/D2D subtle optical edge refraction (`0%` idle GPU).
