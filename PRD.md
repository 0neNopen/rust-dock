# Product Requirements Document (PRD) — `rust-dock`

**Version:** 2.5 (Phase 1, 2, 3A, 3A+, 3B, 3C & 3D Shipped on `main` · Phase 4 Ready for Review)  
**Date:** 2026-12-26  
**Platform:** Windows 11 x86_64 (Primary target: Windows 11 Home 26H2)  
**Author / Owner:** `0neNopen`  
**Implementation Language:** Rust (Pure Native — Zero WebView2 / Zero Electron / Zero Windhawk)

---

## 1. Executive Summary & Product Vision

`rust-dock` is a personal daily-driver **Windows 11 Clear Liquid Glass Dockbar & Unified Center-Axis Shell Replacement** written in pure Rust.

### Inspiration & Coexistence Strategy
- **Visual & Functional References:**
  - **Yadokari** (real clear frosted glass dock, Spotlight launcher, calm macOS proportions, AirPods battery card).
  - **Simple Island / SupremacyUI** (ultra-clear modular floating-pill Liquid Glass Control Center with crisp 1px specular outlines, adaptive `Auto / Dark / Light` text contrast, and a clean built-in visual Settings GUI for live glass customization).
- **Coexistence with Nusa (`nusa.exe`):** The user runs **Nusa** (`C:\Users\user\AppData\Local\Programs\Nusa\nusa.exe`, ~18 MB working set) for the top-center Dynamic Notch and File Shelf. **`rust-dock` MUST NOT build a top notch or top menu bar** — the entire top edge belongs to Nusa (`y = 0..240 DIP` center exclusion zone).
- **Full Bottom Shell Replacement (Zero Windhawk):** Instead of relying on Windhawk DLL injection to restyle the Windows Start Menu and bottom-right Quick Settings, `rust-dock` replaces the default Windows Taskbar, Start Menu, and Quick Settings natively along the **center vertical axis** using one cohesive Clear Liquid Glass engine.

### Target Hardware & Performance Constraints
- **Reference Machine:** Acer Aspire A514-56P — Intel Core i5-1335U, **Intel Iris Xe integrated GPU**, **8 GB RAM (~7.9 GB usable, routinely 6.5–7.4 GB occupied)**, **1920×1200 (16:10)** primary display.
- **Combined Footprint Budget:** Since `nusa.exe` (~18 MB) runs alongside `rust-dock`, `rust-dock` must remain ultra-lean even with all Phase 2 modules enabled:
  - **Idle Working Set RAM:** `< 30 MB` (target `~15–27 MB` after idle working-set trim; on-demand Settings GUI = `0 MB` when closed; lazy Control Center & Launcher = `0 MB` GPU surfaces when closed).
  - **Idle CPU:** `0.0%` (strictly event-driven `GetMessageW` loop; frame timer stops immediately when spring animations settle).
  - **Idle GPU:** Zero frame commits when animations are settled; native Windows DWM/Composition handles live backdrop blur behind visible glass panes without polling or screen capture.
  - **Release Binary:** `< 3.5 MB` (`lto = true`, `strip = true`, `opt-level = "s"`).
  - **Zero WebView2 / Chromium / Electron processes. Zero Windhawk / shell DLL injection.**

---

## 2. Center-Axis Layout & Nusa Coexistence Contract (Non-Negotiable)

```text
                       ╭──────────────────────╮
                       │   Nusa (Top-Center)  │   <- 100% owned by nusa.exe (y = 0..240 DIP)
                       ╰──────────────────────╯

         ╭──────────────────────────────────────────────────╮
         │  On-Demand Centered Liquid Glass Overlays        │   <- strictly y >= 240 DIP
         │  • Window Preview Popover (Phase 1)              │      lazy GPU surface (0 MB closed)
         │  • Modular Liquid-Glass Control Center (Phase 2A)│
         │  • Glass Calendar & Power Menu (Phase 2A)        │
         │  • Glass Display Projection `Alt+P` (Phase 2B)   │
         │  • Glass App Launcher / Spotlight (Phase 2B)     │
         │  • Native Visual Settings GUI (Phase 2B)         │
         ╰──────────────────────────────────────────────────╯

    ╭─────────┬────────────────────────┬────────╮  ╭────┬──────────┬─────────────╮
    │ [⊞ App] │  [Pinned]  │  [Open]   │ (wave) │  │ ^  │ 📶 🔊 ≡  │ 20:42 23 Des│
    ╰─────────┴────────────────────────┴────────╯  ╰────┴──────────┴─────────────╯
                  Main Dock Pill                       Mini Control & Status Island
             (sleek default scale 0.88;                • ^        -> Tray Overflow (direct)
              right-click ⊞ -> Glass Power Menu)       • 📶 🔊 ≡  -> Modular Control Center
                                                       • Clock    -> Glass Calendar Popover
```

| Screen Region | Owner | Contract |
| :--- | :--- | :--- |
| **Top Edge & Top-Center (`y = 0..240 DIP`)** | **Nusa (`nusa.exe`)** | `rust-dock` never renders a notch or top menu bar. All `rust-dock` popovers, Control Center, and Launcher MUST clamp strictly to `y >= 240 DIP` so Nusa expands and accepts file drops with zero visual or pointer conflict. |
| **Bottom-Center (`y = bottom - bottom_margin_dip`)** | **`rust-dock` (Main Dock Pill + Mini Control Island)** | Owned exclusively by `rust-dock`. Default `bottom_margin_dip = 6.0 DIP` (configurable `0.0..=24.0 DIP`) so when the default Windows Taskbar is hidden, the dock sits low, grounded, and cleanly aligned to the bottom bezel without looking high/floating. |
| **Center Popover Zone (`240 DIP <= y < dock_top`)** | **`rust-dock` (Previews / Control Center / App Launcher / Settings)** | All flyouts open centered along the vertical symmetry axis using the exact same Clear Liquid Glass + `PaneShadow` engine, and drop GPU surfaces immediately on close. |

---

## 3. Phased Functional Requirements

### Phase 1 — MVP: Daily-Driver Clear Frosted Glass Dock *(Implemented & Shipped on `main`)*

- **FR-1.1:** Floating Clear Frosted Glass dock (`CreateBackdropBrush` -> `GaussianBlur(3.5 DIP * dpi)` -> `Saturation(1.25)`), specular rim, click-through `PaneShadow`, tight `SetWindowRgn`, `WS_EX_NOACTIVATE`.
- **FR-1.2:** Pinned (`dock.json`) + Running (`SetWinEventHook` + `DWMWA_CLOAKED == 0`) app reconciliation, high-res icons (`IShellItemImageFactory`), right-click context menu, drag-reorder, Explorer drop-to-pin.
- **FR-1.3:** Cosine wave icon magnification with critically damped springs + hover glass tooltip.
- **FR-1.4:** Live hardware-accelerated `DwmRegisterThumbnail` preview popover with close `×`, minimized placeholder fallback, and `y >= 240 DIP` Nusa clearance.
- **FR-1.5:** Visibility modes (`dodge_active`, `auto_hide`, `always_visible`) + Chromium/Brave `F11` fullscreen detection.
- **FR-1.6:** Crash-safe Windows Taskbar hiding (`hide_windows_taskbar`) backed by detached trampoline watchdog (`rust-dock-watchdog.exe`) surviving `taskkill /T /F` and cancelled shutdowns.
- **FR-1.7:** System tray (`Shell_NotifyIconW`), `Start with Windows`, non-destructive `config.toml`, single-instance mutex.

---

### Phase 2 — Unified Center-Axis Liquid Glass Shell Replacement (Modular & Toggleable)

Every Phase 2 module can be enabled/disabled in `config.toml` or via the Phase 2C Settings GUI; disabled modules consume **0 MB RAM and 0% CPU**.

#### FR-2.0: Grounded & Compact Dock Positioning + Seamless Taskbar Replacement
- Add configurable `bottom_margin_dip` (`0.0..=24.0`, default **`6.0 DIP`**) and sleeker default `scale` (`0.70..=1.40`, default **`0.88`**) in `config.toml` so once the default Windows Taskbar is hidden, the dock sits low, compact, and cleanly proportioned on 14" 1920×1200 displays while keeping tight natural resting icon gaps (`8 DIP`).
- Support seamless replacement of the default Windows Taskbar via `hide_windows_taskbar = true` (paired cleanly with Windows' native "Automatically hide the taskbar" so maximized windows reclaim full 1920×1200 screen height with zero 48px empty strip, while `TaskbarGuard` prevents the Windows taskbar from popping up accidentally on bottom hover).
- Provide a **dedicated `^` (System Tray Overflow) button directly on the Mini Control & Status Island** so background tray icons are one direct click away without opening the Control Center first.

#### FR-2.1 (Phase 2A — Shipped on `main` @ `b51c555`): 3-Zone Mini Control & Status Island, Modular Liquid-Glass Control Center, Glass Calendar & Glass Power/Context Menus
- **3-Zone Mini Control & Status Island (Bottom-Center, Right of Main Dock Pill):**
  - Configurable `control_pill_style = "attached" | "detached"` (default **`"attached"`**, unified single dock pill with engraved dividers and zero right-zone wobble during app hover magnification; optional `"detached"` pill `10 DIP` right).
  - Cleanly divided into up to 3 independent clickable zones separated by thin engraved glass dividers (each individually toggleable in Settings):
    1. **Dedicated Tray Trigger (`^`):** Direct 1-click access to Windows' System Tray Overflow (repositioned cleanly near the dock when permitted by Windows, with graceful fallback; guarded against double-click races).
    2. **Control Triggers (`Wi-Fi · Volume · Sliders`):** Crisp monochrome Direct2D vector icons (zero emoji); clicking toggles the **Modular Liquid-Glass Control Center** anchored tightly `10 DIP` above the dock pill.
    3. **Clock & Date (`20:42` / `23 Des` in tabular figures `tnum`):** Wakes only once per minute on the minute boundary (`0.0%` idle CPU); clicking toggles the **Clear Liquid-Glass Calendar Popover** directly above the dock.
- **Modular Liquid-Glass Control Center Popover (True Clear Glass + Per-Card Shadows):**
  - Rendered as **individual floating rounded glass pill/squircle cards** (`radius = 18 DIP`, `8 DIP` gaps) with **tight, subtle per-card shadows** (NEVER a single hollow outer-frame shadow box!) and **true clear glass optics** (default `glass_opacity = 0.06`, no forced `+0.04` dark-smoke darkening on cards, softer outer edge hairline so white & pastel backgrounds stay luminous instead of turning muddy gray). All GPU resources drop immediately on close (`0 MB` idle GPU) with a fast 3s post-close Working Set trim.
  - **Top Utility Pills:** `Screenshot` (`ms-screenclip:`), `Project` (opens the Phase 2B Glass Display Projection popover).
  - **Connectivity & Quick Toggle Pills:**
    - `Wi-Fi` pill (live SSID + active badge + WinRT `Radio` toggle + `>` `ms-availablenetworks:`).
    - `Bluetooth` pill (`On`/`Off` + WinRT `Radio` toggle + `>` `ms-settings:bluetooth`).
    - Quick action tiles: **`Keep Awake`** (real 1-click native toggle via `SetThreadExecutionState` with active accent badge!), `Lock` (`LockWorkStation`), `Sleep` (checks `GetPwrCapabilities` so Modern Standby S0 laptops enter instant display-off S0 sleep instead of silently hibernating via `SetSuspendState`).
  - **Optional Media Mini-Card** (`control_center_media = false` by default to avoid duplicating Nusa): WinRT SMTC playback controls + title/artist + FNV-1a artwork refresh (never displaying `Brave.UserData.Profile*`).
  - **Full-Width Glass Sliders:** **Display Brightness** (WMI `WmiMonitorBrightnessMethods`, gracefully hidden if unsupported) and **Sound Volume** + mute (Core Audio `IAudioEndpointVolume`, event-synced).
  - **Compact Footer:** Battery percentage + charging state (`GetSystemPowerStatus`, `tnum`) + single `Settings` pill (opens the built-in Phase 2B Visual Settings GUI; no duplicate Customize button).
- **Clear Liquid-Glass Calendar Popover:**
  - Opens centered `10 DIP` above the dock pill (`y >= 240 DIP`, lazy GPU surface dropped on close): full local date + live clock header, `<` / `>` month navigation, `Today` jump button, 7-column monthly grid with `#0A84FF` today highlight, and a quick `Notifications` trigger (`Win+N`) at the bottom.
- **Clear Liquid-Glass Power Menu (`Win+X` Replacement) & Dock Context Menus:**
  - Reusable pure-Rust `GlassMenu` popover replacing opaque Win32 menus everywhere in `rust-dock`:
    1. **Glass Power Menu:** Triggered by **right-clicking the Launcher (`⊞`) icon** on the Dock OR pressing configurable hotkey **`Alt+X`** (`RegisterHotKey`, zero `WH_KEYBOARD_LL`; `Win+X` itself is reserved by Windows `explorer.exe`). Provides direct access to: *Installed apps, Power Options, Event Viewer, System, Device Manager, Network Connections, Disk Management, Computer Management, Terminal, Terminal (Admin), Task Manager, Settings, File Explorer, Search (opens Glass Launcher), Run, Shut down / Restart / Sleep / Lock / Sign out, and Show Desktop*. Destructive power actions (**`Restart`** and **`Shut down`**) require a **2-click inline confirmation** (1st click highlights `#FF453A` with `"Click again to Restart/Shut down"`; 2nd click executes; leaving/closing disarms).
    2. **Glass App Context Menu:** Right-clicking any app icon on the Dock opens a Clear Liquid Glass menu (`Open / New Window`, `Pin / Unpin from Dock`, `Close Window(s)`) matching the rest of the shell.

#### FR-2.2 (Phase 2B): Glass App Launcher / Spotlight & Unplated UWP Icons
- **Dual Trigger:**
  1. Clicking the crisp monochrome **Launcher Icon** pinned at the far-left of the Main Dock Pill (before a vertical engraved separator; subtle hover highlight without participating in aggressive magnification displacement).
  2. Global hotkey **`Alt+Space`** via `RegisterHotKey` (configurable; **zero `WH_KEYBOARD_LL` hook**).
- **Dual-Mode Centered Liquid Glass Panel** (clamped strictly below `y = 240 DIP` Nusa safe zone; lazy GPU surface dropped on close + fast 3s post-close trim):
  - **Top Glass Search Input Bar:** Instant pure-Rust fuzzy matching across Start Menu `.lnk` shortcuts + installed UWP/MSIX apps (indexed asynchronously at low background priority and cached; never blocks UI), **inline arithmetic calculator** (e.g., `18406 * 15` with Enter/click-to-copy), and optional fallback web search in default browser.
  - **Bottom App Grid / Ranked Results:**
    - When query is empty: displays a clean **Pinned & All Apps icon grid** (scrollable, mouse-friendly Start Menu replacement).
    - When user types: transitions instantly to keyboard-navigable ranked results (`Up`/`Down`/`Enter`/`Esc`), launching the chosen app and closing immediately.
- **Unplated UWP App Icons:** Prefer Windows 11 `altform-unplated` transparent package icon assets for UWP/MSIX apps (e.g., Calculator, Settings) before falling back to `IShellItemImageFactory`, eliminating dark opaque square icon tiles on the Dock and Launcher.

#### FR-2.3 (Phase 2B): Glass Display Projection (`Project` / `Alt+P`)
- Replaces the opaque Windows 11 `Win+P` Display Projection flyout with a centered Clear Liquid Glass popover (`y >= 240 DIP`, lazy GPU surface dropped on close).
- **Dual Trigger:** Top-row `Project` pill in Control Center OR configurable global hotkey **`Alt+P`** (`project_hotkey = "Alt+P"` via `RegisterHotKey`; `Win+P` itself is reserved by `explorer.exe`).
- **Native Win32 Display Topology:** Queries active topology via `QueryDisplayConfig` (highlighting the active mode with `#0A84FF`) and switches modes natively via `SetDisplayConfig`:
  1. `PC screen only` (`SDC_TOPOLOGY_INTERNAL`)
  2. `Duplicate` (`SDC_TOPOLOGY_CLONE`)
  3. `Extend` (`SDC_TOPOLOGY_EXTEND`)
  4. `Second screen only` (`SDC_TOPOLOGY_EXTERNAL`)
  - Bottom action: `More Display settings` (`ms-settings:display`). Gracefully displays non-destructive inline feedback if no external monitor is connected.

#### FR-2.4 (Phase 2B): Built-in On-Demand Visual Settings Control Panel (Zero Idle Overhead)
- Pure-native Direct2D/DirectWrite Win32 window inspired by Simple Island's Settings panel — **ZERO WebView2**.
- **Strict On-Demand Lifecycle:** Window, swapchain, and GPU objects exist **only while open** and are completely destroyed (`DestroyWindow` + drop) on close + fast post-close Working Set trim → **`+0.0 MB` RAM and `0.0%` CPU during daily idle** (`+4–8 MB` temporary while open).
- **Sidebar Categories:** `General`, `Dock`, `Appearance`, `Control Center & Clock`, `Launcher & Hotkeys`.
- **Real-Time Live Customization Controls** (updates actual Dock & Control Center live at 60fps; saves atomically to `config.toml` with 300ms debounce preserving user comments):
  - **1-Click Theme Presets:** `Pure Clear` (default `#121218` @ `6%`, `3.5 DIP` blur, `Auto`), `Simple Island Frost` (`#FFFFFF` @ `18%`, `4.5 DIP`, `Dark`), `Obsidian Glass` (`#101016` @ `28%`, `4.0 DIP`, `Light`), `Midnight Glass` (`#1A2A4A` @ `22%`, `4.0 DIP`, `Light`).
  - **Glass Transparency / Opacity (`0%–100%` clarity → `glass_opacity = 0.0..=0.85`)**
  - **Backdrop Blur Intensity (`2.0..=8.0 DIP`, default `3.5`)**
  - **Glass Tint Color:** Curated restrained swatches + custom `#RRGGBB` hex input.
  - **Text & Icon Color Mode (`Auto | Dark | Light`):** Eliminates dark halos over bright backgrounds when switched to `Dark` or `Auto`.
  - **Dock & Taskbar:** `scale` (`0.70..=1.40`, default `0.88`), `bottom_margin_dip` (`0.0..=24.0`, default `6.0`), `visibility_mode`, `magnification_enabled` & `magnification_scale`, `hide_windows_taskbar` toggle, `Start with Windows` toggle, `control_pill_style` (`detached | attached`).
  - **Module & Hotkey Toggles:** Dedicated Tray `^`, Control Center, Battery & percentage, Clock & 24h format, Clock style, date on the dock, Media card, Launcher icon, Clipboard history, Paste on click, and hotkeys (`Alt+Space`, `Alt+X`, `Alt+P`, `Alt+V`).
  - **Safe 2-Click `Reset to Defaults`:** In `General`, restores `Config::default()` live while preserving pinned apps (`dock.json`), disabled when already at defaults and armed in `#FF453A` red on 1st click.
  - **Live Mini Preview Strip** inside the Settings panel reflecting current glass opacity, tint, blur, and text mode.

---

### Phase 3 — Optical, Audio & Anti-Mainstream Daily-Driver Polish (Strict `< 30 MB` Idle, `0.0%` Idle CPU)

Every Phase 3 feature is **opt-in / event-driven** so idle overhead remains `0.0%` CPU and `< 30 MB` Working Set:

- **FR-3.1: In-Place Control Center Sub-Pages — Native Clear Glass `← Wi-Fi`, `← Bluetooth` & `← Sound` (Zero Stacked Clutter, Zero Bottom-Right OS Flyout):**
  - Instead of stacking two panels in the center OR jumping to Windows 11's dark bottom-right flyouts, clicking `Wi-Fi >`, `Bluetooth >`, or `Volume >` transitions the Control Center **in-place** inside the exact same centered `348 DIP` Liquid Glass footprint with a `←` back header (`ControlView::Main | WiFi | Bluetooth | Sound`):
    - **`← Wi-Fi` (Native `Wlanapi` + Inline Personal Password):** Lists nearby SSIDs with signal bars, lock icon, `#0A84FF` Connected badge, Refresh scan button, 1-click Connect (for saved/open networks) / Disconnect, graceful `ERROR_ACCESS_DENIED` (Windows Location off) guidance, and `More Wi-Fi settings` (`ms-settings:network-wifi`). Clicking an unsaved **WPA2/WPA3-Personal** network expands an **in-place masked password row** (`•` + Show/Hide + `Connect`/`Cancel`) creating a Windows DPAPI-protected profile via `WlanSetProfile` + `WlanConnect` (zeroizing password memory immediately, never logging it). `Enter` submits, `Escape` closes only the row, and `Ctrl+V` pastes. The Control Center takes the keyboard only while a password is typed. A password that does not work is not kept: the row then says `Check the password`. Everything but `AES` with a personal password (WPA-Enterprise 802.1X, WEP, TKIP) gracefully opens `ms-settings:network-wifi`. All WLAN handles exist strictly while open (`0 MB` idle).
    - **`← Bluetooth` (Native Paired Devices Sub-Page):** Replaces jumping straight to `ms-settings:bluetooth`: lists paired Bluetooth Classic & BLE devices (via WinRT `DeviceInformation` / Win32 Bluetooth APIs) with device-type icon, `Connected`/`Paired` state, optional battery percentage when exposed by Windows, 1-click Connect/Disconnect (where supported by Windows APIs), Refresh, ON/OFF toggle, and `More Bluetooth settings` footer (`0 MB` idle). Connected devices come first. Windows lets a program connect and disconnect audio devices only, so a click on any other device opens `ms-settings:bluetooth`. A battery is shown only for a connected device that tells Windows its level.
    - **`← Sound` (Core Audio Output Switcher & Per-App Volume Mixer):** Clicking `>` on the Control Center Volume slider switches in-place to: (1) 1-click **Audio Output Device Switcher** (*Speakers / Bluetooth / Headphones* via `IMMDeviceEnumerator` + PolicyConfig) and (2) **Per-App Volume Sliders + Mute** (`IAudioSessionManager2`) with app icons (`0 MB` closed). Without PolicyConfig, a click on a device opens `ms-settings:sound`.
    - `Backspace` or `←` returns to the cards, `Escape` closes the Control Center, which always opens on the cards.
- **FR-3.2: Opt-In Liquid Music Wave on Dock (`dock_audio_wave = false` default) & Unified Attached Dock Polish:**
  - Stabilizes the right utility zone in `Attached` (unified 1-pill with divider) mode during left icon magnification so features scale smoothly in one bar.
  - Uses Core Audio **WASAPI Loopback** (`AUDCLNT_STREAMFLAGS_LOOPBACK`) to drive a translucent, neutral liquid-surface wave on the dock (since Phase 3C the upper edge of its glass, see FR-3.9; strictly Anti-AI-Slop — **NO neon RGB equalizer bars**), capped at `30 FPS` while music plays and **auto-sleeping to `0 FPS / 0.0% CPU`** when silent (`1.5s`), muted, on a hidden dock, while the display is off or on Windows **Battery Saver**. The switch is in Settings → Dock.
- **FR-3.3: Clear Liquid-Glass Hardware `Fn` OSD (Event-Driven, Zero Keylogger Hooks):**
  - Displays a sleek 1.5s Clear Liquid-Glass HUD pill `10 DIP` above the dock (lazy GPU surface dropped on hide) via native OS events: Volume (`IAudioEndpointVolumeCallback` render), Mic Mute (`IAudioEndpointVolumeCallback` capture), Brightness (`WmiMonitorBrightnessEvent`), and Wi-Fi/BT Radio (`Radio::StateChanged`).
  - Config key `show_hardware_osd = true` (Settings → Control Center & Clock). What the user changes in the Control Center itself shows no pill. Airplane mode is one pill for both radios. The pill moves above an open popover, and Windows' own `XamlExplorerHostIslandWindow` pop-up is reliably suppressed so volume/brightness never double-renders underneath: for as long as our pill is there, that window is transparent, and it is hidden on `EVENT_OBJECT_SHOW` and `EVENT_OBJECT_UNCLOAKED` and on a targeted look every `50 ms` (`FindWindowExW`, because `EnumWindows` does not list it). Afterwards it looks and works as always, because Windows shows other things in it as well. `show_hardware_osd = false` leaves it alone completely.
- **FR-3.3B: Deeper Glass Launcher Search & Opt-In Native `Win` Key Replacement (Phase 3A+):**
  - **System Settings & Admin Tools Catalog:** Built-in searchable catalog (~65+ curated Windows `ms-settings:` pages & tools: `Mobile hotspot`, `Cast`, `Wi-Fi`, `Bluetooth`, `Display`, `Sound`, `Battery`, `Storage`, `Windows Update`, `Installed apps`, `Startup apps`, `Personalization`, `Privacy`, `Device Manager`, `Disk Management`, `Task Manager`, `Control Panel`, `Environment Variables`, `Registry Editor`, `Services`, `Lock`, `Sleep`, `Restart`, `Shut down`) with rich synonyms + OEM UWP `SIGDN_NORMALDISPLAY` indexing fix (`Care Center`, etc.). A caption after the name says where an entry belongs (`Settings`, `Windows Tools`). `Restart` and `Shut down` need a second `Enter` or click here as well, and a held `Enter` does not count.
  - **Lightweight On-Demand Local File/Folder Search (`launcher_search_files = true`):** Shallow (depth 1–2, capped) scan of `Desktop`, `Downloads`, and `Documents` refreshed lazily only when Launcher opens (`0%` idle CPU), so typing a folder or document name surfaces matches alongside Apps & System Settings under `Files & Folders`. It starts at two letters, shows at most `12`, and every typed word has to stand in the name as it is. `Enter` or a click opens the file with its default app.
  - **Opt-In Native `Win` Key Interception (`intercept_win_key = false` default, Settings → Launcher & Hotkeys):** When explicitly enabled by the user (with a clear 1-line note regarding game anti-cheat / Defender), spawns a dedicated non-blocking `WH_KEYBOARD_LL` thread that inspects strictly `VK_LWIN`/`VK_RWIN` + `S`/`X`/`P`/`A` (and `V` since Phase 3B, never recording typed text!): lone `Win` tap -> Glass App Launcher, `Win+S` -> Launcher, `Win+X` -> Glass Power Menu, `Win+P` -> Glass Project, `Win+A` -> Glass Control Center, `Win+V` -> Glass Clipboard History, passing all other `Win+*` chords (`Win+E/D/L/R/Shift+S/1..9/Arrows`) untouched to Windows. Since Phase 4, `Win+Tab` opens the Window Overview as well (FR-4.2). Zero hook installed when `false`, immediate `UnhookWindowsHookEx` on toggle OFF or exit. There is no hook either while an app fills the screen or while the user has hidden the dock, so all shortcuts belong to Windows then. The `Win` key itself always goes on to Windows, and only the Start menu is kept closed.
  - **Intentional Exclusions:** Caps/Num/Scroll Lock OSD (requires keylogger-pattern hooks) and OEM EC keys (Acer Quick Access backlight/touchpad) are intentionally excluded; Media OSD stays owned by Nusa.
- **FR-3.4: Dock Live Battery Indicator, 1-Click `Energy Saver` & Customizable Big Calendar Clock (Phase 3B):**
  - **Live Dockbar Battery (`show_dock_battery = true`, `dock_battery_percent = false`):** Event-driven (`WM_POWERBROADCAST` + `GetSystemPowerStatus`, `0%` idle CPU) battery gauge directly in the dock's right utility section, between the Control Center and the clock: `#30D158` green + vector bolt when plugged in, leaf badge when Energy Saver is active, `#FF9F0A` amber at `<= 20%`, `#FF453A` red at `<= 10%`. The pointer shows a short text (`84% · Charging`, `62% · 3 h 12 min left`), and a click opens `← Battery & Power`, or closes it. Without a battery, neither the symbol nor the tile for Energy Saver is there.
  - **1-Click Native `Energy Saver` Toggle:** Added directly to the Control Center quick-toggle row (`[ Keep Awake | Energy Saver | Lock | Sleep ]`), toggling Windows 11's native Energy Saver via `PowerWriteDCValueIndex` / `PowerWriteACValueIndex` on `ESBATTTHRESHOLD` (`100` ON, restoring original threshold on OFF, graceful fallback to `ms-settings:powersleep`). The user's own thresholds are kept in `energy-saver.toml` beside `config.toml` for as long, so that a crash or a restart does not lose them, and they also come back when the PC is plugged in again. **On the test PC (build 26300), Windows starts Energy Saver only on battery:** while plugged in, the tile goes back within about `2 s`, and the Control Center turns to `← Battery & Power`, which says `Starts only on battery on this PC` and links to the settings of Windows.
  - **Customizable Big Calendar Clock (`calendar_clock_style = "clean" | "pixel" | "flip"`):** Switchable in Settings → Control Center & Clock and via a subtle header button inside Glass Calendar: `Clean` (modern Segoe UI Variable), **`Pixel Matrix`** (crisp Direct2D `5×7` rounded dot-matrix retro glass digits), and **`Flip Glass`** (split-card minimalist StandBy glass tiles); `0 MB` closed, 1×/min redraw.
- **FR-3.5: Real-Time Screen-Edge Adaptive Auto-Contrast (Anti-Mainstream #1):**
  - Event-driven (`EVENT_SYSTEM_FOREGROUND` / window changes, `0.0%` idle CPU, never per-frame polling) lightweight luminance sample of the desktop around the dock with hysteresis (dark above `0.60`, light below `0.46`) so `text_color_mode = "auto"` flips cleanly between crisp dark ink over bright white windows (Browser/Word) and crisp light ink over dark windows (VS Code/Desktop) without heavy halos.
  - Config key `adaptive_auto_contrast = true` (Settings → Appearance). `text_color_mode = "dark"` and `"light"` always win. The strips are beside the dock and above it, not behind it: a copy of the screen often shows our own glass as it was before the last window came to the front. The dock looks `150 ms` after a change, twice more within the next `1.3 s`, and then not at all. An open popover and the OSD pill have an ink of their own.
- **FR-3.6: Drag-File-Onto-App-Icon (Anti-Mainstream #2 — macOS Native Behavior):**
  - Complements Nusa's top File Shelf: dragging a file/folder over an existing dock app icon highlights the target app with a specular glass ring and opens that file directly in the target app instead of pinning the file to the dock (dropping between icons or on empty dock space still pins).
  - The label says `Open with <App>` meanwhile. Documents and folders have the whole width of an icon; programs and shortcuts, which could be pinned as well, only its middle half. Several files, spaces in paths, shortcuts with arguments of their own (profiles of a browser) and packaged apps work. Shortcuts to documents or web pages on the dock take no files.
- **FR-3.7: In-Place `← Battery & Power` Vitals Micro-Card (Anti-Mainstream #3):**
  - Clicking the `Battery` pill in the footer of the Control Center, or the battery on the dock, transitions in-place (`ControlView::Battery`) to a Clear Glass vitals view (`0%` CPU closed) showing live **RAM usage** (`GlobalMemoryStatusEx`), battery time estimate, Energy Saver toggle, and a 1-click **Windows Power Mode switcher** (`Efficiency` / `Balanced` / `Performance` via `PowerSetActiveOverlayScheme`). Memory and mode are read every `2 s`, only while the page is open. On a PC without power modes the row says so, and while Energy Saver is on it only shows what Windows has chosen. The footer links to `More power & battery settings`.
- **FR-3.8: Opt-In Glass Clipboard History (`Alt+V` / `Win+V`) + Quick Color Eyedropper (Anti-Mainstream #5):**
  - Event-driven `AddClipboardFormatListener` (`0.0%` idle CPU, capped `< 2 MB` ring buffer, strictly honoring `ExcludeClipboardContentFromMonitorProcessing` / `CanIncludeInClipboardHistory` / `ClipboardViewerIgnore`, also as `Clipboard Viewer Ignore`, so what a password manager marks as private is NEVER recorded!) opening a Clear Liquid-Glass history popover via `Alt+V` (or `Win+V` when `intercept_win_key = true`), plus a 1-click **Screen Color Eyedropper** (`Pick Color`, circular glass loupe) copying any pixel's `#RRGGBB` straight to clipboard.
  - Config keys `enable_clipboard_history = true` and `clipboard_hotkey = "Alt+V"` (Settings → Launcher & Hotkeys). At most `25` texts of at most `256 KB` each, in memory and nowhere else, until the dock ends. `Copy` or `Enter` copies a text again and closes the popover, and a click on a row selects it (since Phase 3D, see FR-3.14), `Delete` removes one, a pin keeps one while others go, and since Phase 3D also after a restart. `Clear` leaves the pins, and takes them when it is pressed once more. Switched off, all of it is gone at once.
  - `Pick color` is also in the launcher (`eyedropper`, `color picker`, `hex color`, …). A click copies the color and shows it on the pill of the OSD, `Escape` or a right click ends it without a change. The loupe follows the pointer wherever it goes: it is the only thing of the dock that can be in Nusa's zone, for that moment and without taking a click.
- **FR-3.9 (Phase 3C): Top-Edge Rhythm-Reactive Liquid Music Wave (Multi-Pane `Attached` & `Detached` Safe):**
  - Upgrades `dock_audio_wave` from a subtle bottom-rim ripple into an energetic, **top-edge cresting Clear Liquid Glass wave**: the frosted glass of the dock itself melts and moves at its upper edge, with the blur, the tint and the `1px` rim of the dock and without a straight line below the wave. It visibly pulses with true loudness (`RMS`) and bass/kick rhythm transients (`45–180 Hz`), rather than flat AGC or idle sway.
  - **Layering & Hit-Test Safety:** Rendered in a click-through window of its own **directly below the window of the dock** (so magnified app icons and hover tooltips always sit cleanly in front of the wave), cresting up to `28 DIP` above the top rim of the glass pill — zero `SetWindowRgn` expansion (`100%` click-through above the pill). It cannot be a layer of the dock window, because Windows shows nothing of a window outside of its region. The window exists only while music plays, and has all of the glass of the pills then. The dock shows none of its own meanwhile, because two panes that touch each other never look like one. Smoothly attenuates/ducks to a quarter while any popover or the OSD pill is open above the dock to prevent visual clash.
  - **What It Follows:** How loud the music is, and the volume of Windows: the height is multiplied by `0.25 + 0.75 × volume`, so whoever turns the volume down sees it at once. At `0 %` the glass rests, as while muted. The loopback hears the music before the master volume, and the sound driver may level it out first; on the test PC it does.
  - **Future-Proof Multi-Pane (`Attached` & `Detached`) Continuity:** Evaluates a single synchronized global spectrum field across all visible pills and tapers cleanly to `0` at the rounded corners of **each** pill. In `Attached` mode, one continuous wave spans the full unified dock; in `Detached` mode (2 pills), the Main Dock Pill (left) and Mini Control Island (right) display synchronized segments of the same wave without bridging across empty desktop space. The two lines of its rim, a dark and a bright one, are those of the dock and can be seen above dark and bright windows, strictly Anti-AI-Slop (no neon RGB bars), capped at `30 FPS` active and **`0 FPS / 0.0% CPU`** on silence/mute/hidden/display-off/Energy Saver.
- **FR-3.10 (Phase 3C): Direct Dockbar Custom Digital Clock (`Clean` · `Pixel Matrix` · `Flip Glass`):**
  - Applies `calendar_clock_style = "clean" | "pixel" | "flip"` **directly on the dockbar's own `DockTarget::Clock` slot** (synchronized live with the Calendar header, labeled **`Clock style`** in Settings → Control Center & Clock, plus optional `show_dock_date = true` toggle).
  - Compact native Direct2D `5×7` dot-matrix **`Pixel Matrix`** capsule and twin split-card **`Flip Glass`** tiles fit cleanly within the dock pill height (`ICON_REST = 44 DIP`) with pixel-snapped crispness across 100%/125%/150% DPI and fixed style-locked width in `IslandRoom::clock` so minute changes cause `0 px` layout shift. The room depends only on the style, the date and `24h`/`12h`, and has space for the widest month, so another month does not move the dock either. A change of the style in the header of the calendar changes the dock at once and leaves the calendar open.
- **FR-3.11 (Phase 3C): Offline Clear Liquid-Glass Clipboard & Input Hub (`Alt+V` / `Win+V`) with Auto-Paste, Images, Emoji, Kaomoji & Symbols:**
  - Expands the Clear Glass Clipboard popover into a **4-tab, 100% offline, zero-telemetry** `Win+V` replacement hub (`Clipboard` · `Emoji` · `Kaomoji` · `Symbols`) plus a subtle **`GIF ↗`** button in the header that hands off to Windows' native `Win+.` panel on demand (avoiding external API keys, network requests, or background animation bloat). Windows opens that panel on its overview, which has a section with GIFs, and there is no documented way to open the GIFs directly:
    - **`Clipboard` Tab:** Captures both **Text** (up to 25 items, `< 1.9 MB`, `PrivateText` volatile wipe) AND **Images/Screenshots** (`CF_DIB`/`CF_DIBV5`, up to `5` images strictly capped `<= 12 MB` total RAM, crisp preview thumbnails dropped on close, zero disk writes for anything without a pin, see FR-3.14), strictly honoring all 4 Windows privacy formats BEFORE reading text or image. Keeps `Pick color` (Eyedropper), Pin, Delete, and Clear. A picture may have `8 MB`; a screenshot of the whole screen (`1920 × 1200`) has less because its unused alpha channel is not kept. When `12 MB` are full, the oldest picture without a pin makes room, so it can be fewer than five.
    - **`Emoji` Tab:** Renders native Windows 11 3D Fluent color emojis via Direct2D (`D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT` + `Segoe UI Emoji`), offline curated dataset (`849`, with English and Indonesian words) with instant search filter, categories, and session Recent row (`0 MB` GPU when closed). They are drawn once by a thread, because Direct2D needs up to `25 ms` for each.
    - **`Kaomoji` & `Symbols` Tabs:** Curated offline categorized grids (`94` kaomoji; `236` arrows, math, currency incl. `Rp/$/€/¥`, checkmarks, punctuation, Greek) with instant search. A click on the search field gives it the keyboard; until then, the app in front keeps the focus, and the arrow keys, `Tab` and `Enter` work as hotkeys.
    - **1-Click Auto-Paste (`clipboard_auto_paste = true` default, Settings → Launcher & Hotkeys):** Clicking or pressing `Enter` on any emoji, kaomoji, or symbol (since Phase 3D no longer on a clip or an image, which are only copied, see FR-3.14) puts it on the clipboard, closes the popover, restores foreground focus to `behind_popover` if the search bar had focus, and sends a clean synthetic `Ctrl+V` (`SendInput`, `OWN_KEY`) so it inserts immediately into the active app just like native `Win+V` (or copy-only when `clipboard_auto_paste = false`). It waits until the app has had the focus for `30 ms` and no key is held any more. An emoji, a face or a symbol is marked as private on the way, so it fills neither this history nor the one of Windows. An app that runs as administrator takes no keys from the dock.
- **FR-3.12 (Phase 3D): True PWA / Store Web-App Identity, Safe `End task`, Full Dockbar Context Menu & Quick Controls:**
  - **PWA & Store Web-App Identity (`TikTok`, Brave/Chrome/Edge PWAs, Firefox Private Browsing):** Promotes distinct window `PKEY_AppUserModel_ID` + `PKEY_AppUserModel_Relaunch*` properties so browser-hosted PWAs and Store web apps NEVER fall back to the host browser (`msedge.exe`/`brave.exe`/`chrome.exe`) for icon, name, grouping, or relaunch; launches packaged `family!app` AUMIDs cleanly via `IApplicationActivationManager::ActivateApplication` and filters uninstall shortcuts (`Uninstall ...` / `\uninstall\`) + Start Menu duplicates. The relaunch properties are often empty (also those of TikTok), so the name, the icon and the way to start come from the Start Menu, by the ID of the window. The profiles of a browser stay together below its icon, because they are windows of the browser itself. Pins from older versions take over the identity of today.
  - **Safe `End task` (2-Click Red Confirm) & Full Dock Context Menu:** Dock right-click menu adds `New window`, `Run as administrator` (desktop apps), `Open file location`, and **`End task`** (2-click `#FF453A` confirmation; natively terminates the app + background/helper processes of the same executable/package via Win32 `TerminateProcess` with zero CMD flash). Strictly excluded for `explorer.exe`, `ApplicationFrameHost.exe`, `rust-dock.exe`, and host browsers of PWAs (ending a PWA closes only that PWA). `37` programs that Windows, Nusa or all apps need are never offered and never ended. Of `python.exe`, `cmd.exe`, `java.exe` and other programs that run something else each time, only the process with the window goes. An app that runs as administrator has no `End task`, because Windows does not let the dock end it. What an app cannot do is not in its menu: a Store app has neither `Run as administrator` nor `Open file location`.
  - **Dockbar Daily Ergonomics:** Middle-click app icon = **New window**; scroll-wheel over dock `Controls` (Volume/Control Island) = adjust volume (`±2%` + Glass OSD); middle-click `Controls` = 1-click **Mute/Unmute**; multi-window indicator dots (1–3 crisp dots beneath icons with multiple open windows). The pill comes for wheel and middle click also with `show_hardware_osd = false`, because nothing else would show the new volume. Turning up ends a mute, turning down does not.
- **FR-3.13 (Phase 3D): Glass App Launcher Upgrade — Right-Click Context Menu & Split-Pane Categorized Search:**
  - **Right-click anywhere in Launcher (Grid or Search):** Opens Clear Liquid Glass context menu (`Open`, `Pin/Unpin to dock` live without closing Launcher, `Run as administrator`, `Open file location`, `App settings`, `Copy path`). `Shift+F10` and the menu key open it as well.
  - **Split-Pane 2-Column Search (`~640–660 DIP`, `y >= 240 DIP`):** Empty query remains the 6-column All Apps grid; typing transitions smoothly to category filter tabs (`All` · `Apps` · `Settings` · `Files`), a left column grouped by **`Best match`**, **`Apps`**, **`Settings`**, **`Files & Folders`**, and a right **Detail & Quick Actions pane** (large icon, name, category, `Open`, `Pin/Unpin to dock`, `Run as administrator`, `Open file location`, `App settings`, `Copy path`). On `All`, each group has six results at most, and its title leads to the others. The tab `Files` is only there with `launcher_search_files`. A sum shows its result in large digits with `Copy result`. `Restart` and `Shut down` still ask for a second press, in the list as well as on the card. Names that only have the typed letters scattered in them are listed only if nothing else fits.
- **FR-3.14 (Phase 3D): Clipboard Hub Upgrade — Explicit Copy Button + Toast, `+` Saved Notes, Search & Persistent Pinned Clips (Text + Images):**
  - **Explicit Copy Button (`[ Copy | Pin | Delete ]`):** Clicking the row body in `Clipboard` tab selects/highlights the row without accidentally copying/pasting. Clicking the explicit **`Copy`** icon button (or pressing `Enter`/`Ctrl+C`) **copies ONLY** (never force-pastes on the `Clipboard` tab), closes the popover, and displays a brief Clear Glass OSD toast (`"Copied"` / `"Image copied"`, `1.1 s`, also with `show_hardware_osd = false`). `Ctrl+C` belongs to the hub only while this tab is open. Tabs `Emoji`, `Kaomoji`, and `Symbols` continue 1-click auto-paste when `clipboard_auto_paste = true`.
  - **Search Bar & `+` Quick Note Composer:** Inline search bar filters clipboard history & notes live; clicking **`+`** opens an inline glass note input that saves a new **Pinned** text note directly into the Clipboard tab (`Enter` or `Save`; `Escape` forgets it). A note that was pasted with several lines keeps them. The search ignores upper and lower case, and finds pictures by `picture`, `image`, `screenshot` or `gambar` and by their size. The pane is only as high as its rows need.
  - **Persistent Pinned Clips (Texts, `+` Notes & Pinned Images):** All **Pinned** items (including pinned screenshots/images stored as lossless WIC PNGs in `%APPDATA%\rust-dock\clipboard_pins\`, indexed in atomic `clipboard_pins.json`, both encrypted since Phase 4, see FR-4.4) survive restarts and are immediately deleted from disk on Unpin/Delete/Clear. All **unpinned** auto-captured clips stay **100% RAM-only** (`PrivateText` volatile wipe, all 4 password-manager privacy guards enforced BEFORE reading text or image).
  - **What a pin means:** A pin is on the disk, so the settings say what stays. In Phase 3D it was plain text in the profile of the user; since Phase 4 only their Windows account can read it. Pins have limits of their own (`100` texts with `1.9 MB`, `20` pictures with `24 MB` before they become PNG) and take no room from the history. A pinned picture leaves the memory as soon as it has its file. `Clear` first removes only what has no pin, asks `Clear pins?` in red, and takes the pins with a second click. Switching the history off (`enable_clipboard_history = false`) keeps them on the disk.
- **FR-4.1 (Phase 4): Glass `Alt+Tab` Live Switcher (`replace_alt_tab = false` opt-in):**
  - Clear Liquid Glass centered live-thumbnail switcher (`y >= 240 DIP`, lazy GPU dropped on close = `0 MB` idle, adaptive Light/Dark ink) using real **`DwmRegisterThumbnail`** previews, app icons, window titles, active specular selection ring, keyboard (`Tab`/`Shift+Tab`/Arrows) & mouse navigation, and inline close (`×`/`Delete`).
  - Uses the existing dedicated non-blocking `WH_KEYBOARD_LL` thread strictly when opted in (inspecting only `Alt`/`Tab`/`Shift`/arrows while open, zero text logging, completely unhooked when `false`, during fullscreen games/apps, or when dock is hidden).
  - **Keys:** `Alt+Tab` begins with the window that was used before the current one. `Tab`, `Right`, `Shift+Tab` and `Left` go on, `Up` and `Down` change the row, `Delete` or `W` closes the chosen window, `Escape` leaves everything as it was, and letting go of `Alt` opens the chosen window. A quick `Alt+Tab` changes the window without showing the glass. While the switcher is open, no other key reaches the app behind it.
  - **Never stuck:** If `Alt` goes up where nobody sees it (a locked PC, the question about an administrator), the switcher closes and no window changes.
  - Minimized windows are there as well, with a line `—` instead of the `×` until the pointer comes. More than six or seven windows get a second row.
- **FR-4.2 (Phase 4): Glass `Win+Tab` Window Overview / Mission Control (`overview_hotkey = "Alt+\`"` + opt-in `Win+Tab`):**
  - Clear Liquid Glass Mission Control / Exposé overlay (respecting `nusa.exe` top-center clearance, `0 MB` idle GPU when closed) laying out all open and minimized windows in a clean responsive grid with live `DwmRegisterThumbnail` previews, app icons, hover close `×`, arrow navigation, and **instant type-to-filter** search.
  - Zero fragile undocumented Virtual Desktop COM GUIDs: passes `Win+Ctrl+Left/Right/D` straight to Windows and provides a clean `Desktops ↗` shortcut when users want Windows' Virtual Desktop strip.
  - The pane reaches from `y = 240 DIP` to the dock and never covers the notch of Nusa. Windows of every shape keep their proportions, and the rows are as even as these allow. While somebody types, the pane keeps its size. `Desktops ↗` closes the overview and opens Task View of Windows (`Win+Tab`, pressed by the dock and left alone by its hook).
  - Each name, symbol and field has the ink of its own place (dark above white windows, light above dark ones), because several windows are behind the pane at once.
- **FR-4.3 (Phase 4): Liquid-Glass Minimize & Restore ("Genie / Suck-In") Animation (`minimize_animation = true`, Settings → Dock):**
  - Animates windows smoothly into (and back out of) the exact `(x, y)` center of their dockbar app icon via a `~260–280 ms` 60 FPS GPU-accelerated curved Liquid-Glass funnel warp + subtle spring catch-bounce on the dock icon (`0 MB` idle GPU/RAM once finished; graceful frosted glass card fallback for DRM/Admin windows; automatically skipped during fullscreen apps or Energy Saver).
  - Temporarily sets `SPI_SETANIMATION` (`iMinAnimate = 0`) while active to prevent double minimize animations, with crash-safe restoration of the user's original `iMinAnimate` value on exit, toggle OFF, panic, AND via the detached watchdog (`rust-dock-watchdog.exe`).
  - **What is on the screen:** `0.27 s` into the icon and `0.24 s` out of it. There is no moment without the window before its picture is there: a click on the dock waits for the picture, and with a click on `—` the picture is above the window while the button is still down. A window that goes without such a warning (a tap on a touchpad, a shortcut, a button that an app draws itself) joins the stream on its way, about `0.1 s` later.
  - A click in the middle of the way turns the window around. Several windows at once (`Win+D`) go as Windows does it.
  - **One switch for two things:** Windows has only `iMinAnimate` for minimizing and maximizing. While the dock animates, a window that is maximized is at its place at once.
- **FR-4.4 (Phase 4): Instant Shutdown & Windows DPAPI Pin Protection:**
  - Gives `IconWorker` bounded shutdown patience (`~150 ms`) so exiting or restarting `rust-dock` completes consistently in `< 200 ms`. All threads without anything to finish share `40 ms` at an exit, because several of them could be slow at once. What saves something, or gives something back to Windows, is always waited for. The dock is out of sight at once, also when a busy disk keeps the process for longer.
  - Encrypts `clipboard_pins.json` at rest using native Win32 **DPAPI (`CryptProtectData` / `CryptUnprotectData`, zero new crates)** scoped to the current Windows user, transparently migrating existing plain Phase 3D pin files without losing user pins. The pictures are encrypted as well, and the files of Phase 3D at the first start instead of the next change.
- **FR-4.5: Optional Future Extensions:** Local Sparse MSIX `UserNotificationListener` Glass Notifications, passive AirPods Pro/Max BLE battery popup (`0x004C`), and optional `glass_style = "liquid"` edge refraction (`0%` idle GPU).

---

## 4. Non-Goals & Anti-Goals

### Non-Goals
- Top-center Dynamic Notch, File Shelf, or Top Menu Bar (explicitly owned by `nusa.exe` / kept uncluttered).
- Windhawk or Explorer/StartMenuExperienceHost DLL injection.
- **Anti-Goals:** Do not intercept OEM EC/ACPI hardware keys or install global keyboard hooks (`WH_KEYBOARD_LL` / global keyboard `RIDEV_INPUTSINK`) for Caps Lock OSD.
- Windows notification interception (`UserNotificationListener`) is deferred to optional Phase 3 Sparse MSIX packaging (never via Windhawk/DLL injection).
- Cross-platform Linux/macOS support.

### Anti-Goals (Immediate Review Rejection Triggers)
- Embedding WebView2, Chromium, Tauri, or Electron (including for the Settings GUI!).
- Exceeding `30 MB` idle Working Set (with popovers/Settings closed) or burning non-zero CPU/GPU when settled at idle.
- Keeping Settings GUI, Control Center, or Launcher GPU surfaces allocated when closed.
- Installing **unrequested / always-on** global low-level mouse/keyboard hooks (`WH_MOUSE_LL` is banned; `WH_KEYBOARD_LL` is strictly forbidden unless the user explicitly opts into `intercept_win_key = true`, or `replace_alt_tab = true`, and even then MUST inspect only `Win` key chords and `Alt+Tab` without ever logging typed text).
- Leaving `Shell_TrayWnd` hidden, or `iMinAnimate` changed, after a crash, panic, or `taskkill`.
- AI-slop visuals (neon purple/cyan default gradients, rainbow progress bars, glowing outer drop shadows, Unicode emoji used as UI icons).

---

## 5. Acceptance Criteria (Phase 2 Unified Center-Axis Liquid Glass)

1. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `cargo build --release` (`< 3.5 MB`) all exit `0` with zero warnings.
2. With `hide_windows_taskbar = true` and `bottom_margin_dip = 6.0`, the default Windows Taskbar is cleanly hidden (watchdog verified via `taskkill /T /F`), and the dock + Mini Control Island sit grounded near the bottom edge with zero wobble during icon hover magnification.
3. Control Center, Glass Calendar, Glass Power Menu (with 2-click safety confirm on `Restart`/`Shut down`), and Glass Display Projection (`Project` / `Alt+P`) open centered `10 DIP` above the dock (`y >= 240 DIP`), work live, and drop GPU resources completely on close.
4. App Launcher opens via far-left Launcher icon OR `Alt+Space`, shows Pinned/All Apps grid (with unplated UWP icons) when empty, fuzzy-searches apps + evaluates inline math when typing, launches apps cleanly, and drops GPU resources on close.
5. Built-in Settings GUI opens live from Control Center or Tray, edits presets/transparency/blur/tint/text-mode/scale/bottom-margin/taskbar-hide/hotkeys live at 60fps, persists atomically to `config.toml` preserving user comments, and returns RAM to baseline (`< 30 MB` idle Working Set, `0.0%` idle CPU, `0` WebView2 processes) after closing.
6. Visually verified via cropped screenshots over white, dark, and colorful desktops alongside active `nusa.exe`.
7. (Phase 4) `Alt+Tab` (opt-in), `Win+Tab` (opt-in) and ``Alt+` `` show live pictures of all open windows, open the chosen one, drop their GPU resources on close, and leave no keyboard hook behind while both opt-ins are off, while an app fills the screen, or while the dock is hidden.
8. (Phase 4) A minimized window flows into its icon and back without a gap, a second window or a trace on the glass, and `iMinAnimate` is the one of the user again after every kind of end, `taskkill /T /F` included. An exit takes `< 200 ms` unless the disk of the PC stands still, the dock is out of sight at once in any case, and no pin is readable on the disk.
