# Product Requirements Document (PRD) — `rust-dock`

**Version:** 2.0 (Phase 1 Shipped · Phase 2 Unified Center-Axis Liquid Glass Blueprint)  
**Date:** 2026-12-23  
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
         │  • Glass App Launcher / Spotlight (Phase 2B)     │
         │  • Native Visual Settings GUI (Phase 2C)         │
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

#### FR-2.1 (Phase 2A): 3-Zone Mini Control & Status Island, Modular Liquid-Glass Control Center, Glass Calendar & Glass Power/Context Menus
- **3-Zone Mini Control & Status Island (Bottom-Center, Right of Main Dock Pill):**
  - Configurable `control_pill_style = "detached" | "attached"` (default **`"detached"`**, floating `10 DIP` right of the Main Dock Pill with zero wobble during app hover magnification).
  - Cleanly divided into up to 3 independent clickable zones separated by thin engraved glass dividers (each individually toggleable in Settings):
    1. **Dedicated Tray Trigger (`^`):** Direct 1-click access to Windows' System Tray Overflow (repositioned cleanly near the dock when permitted by Windows, with graceful fallback; guarded against double-click races).
    2. **Control Triggers (`Wi-Fi · Volume · Sliders`):** Crisp monochrome Direct2D vector icons (zero emoji); clicking toggles the **Modular Liquid-Glass Control Center** anchored tightly `10 DIP` above the dock pill.
    3. **Clock & Date (`20:42` / `23 Des` in tabular figures `tnum`):** Wakes only once per minute on the minute boundary (`0.0%` idle CPU); clicking toggles the **Clear Liquid-Glass Calendar Popover** directly above the dock.
- **Modular Liquid-Glass Control Center Popover (True Clear Glass + Per-Card Shadows):**
  - Rendered as **individual floating rounded glass pill/squircle cards** (`radius = 18 DIP`, `8 DIP` gaps) with **tight, subtle per-card shadows** (NEVER a single hollow outer-frame shadow box!) and **true clear glass optics** (default `glass_opacity = 0.06`, no forced `+0.04` dark-smoke darkening on cards, softer outer edge hairline so white & pastel backgrounds stay luminous instead of turning muddy gray). All GPU resources drop immediately on close (`0 MB` idle GPU) with a fast 3s post-close Working Set trim.
  - **Top Utility Pills:** `Screenshot` (`ms-screenclip:`), `Settings` (opens the built-in Phase 2C Visual Settings GUI).
  - **Connectivity & Quick Toggle Pills:**
    - `Wi-Fi` pill (live SSID + active badge + WinRT `Radio` toggle + `>` `ms-availablenetworks:`).
    - `Bluetooth` pill (`On`/`Off` + WinRT `Radio` toggle + `>` `ms-settings:bluetooth`).
    - Quick action tiles: **`Keep Awake`** (real 1-click native toggle via `SetThreadExecutionState` with active accent badge!), `Lock` (`LockWorkStation`), `Sleep` (`SetSuspendState` with Modern Standby display-off fallback).
  - **Optional Media Mini-Card** (`control_center_media = false` by default to avoid duplicating Nusa): WinRT SMTC playback controls + title/artist + FNV-1a artwork refresh (never displaying `Brave.UserData.Profile*`).
  - **Full-Width Glass Sliders:** **Display Brightness** (WMI `WmiMonitorBrightnessMethods`, gracefully hidden if unsupported) and **Sound Volume** + mute (Core Audio `IAudioEndpointVolume`, event-synced).
  - **Compact Footer:** Battery percentage + charging state (`GetSystemPowerStatus`, `tnum`) + `Customize` pill (opens Settings → Appearance/Control Center).
- **Clear Liquid-Glass Calendar Popover:**
  - Opens centered `10 DIP` above the dock pill (`y >= 240 DIP`, lazy GPU surface dropped on close): full local date + live clock header, `<` / `>` month navigation, `Today` jump button, 7-column monthly grid with `#0A84FF` today highlight, and a quick `Notifications` trigger (`Win+N`) at the bottom.
- **Clear Liquid-Glass Power Menu (`Win+X` Replacement) & Dock Context Menus:**
  - Reusable pure-Rust `GlassMenu` popover replacing opaque Win32 menus everywhere in `rust-dock`:
    1. **Glass Power Menu:** Triggered by **right-clicking the Launcher (`⊞`) icon** on the Dock OR pressing configurable hotkey **`Alt+X`** (`RegisterHotKey`, zero `WH_KEYBOARD_LL`; `Win+X` itself is reserved by Windows `explorer.exe`). Provides direct access to: *Installed apps, Power Options, Event Viewer, System, Device Manager, Network Connections, Disk Management, Computer Management, Terminal, Terminal (Admin), Task Manager, Settings, File Explorer, Search (opens Glass Launcher), Run, Shut down / Restart / Sleep / Lock / Sign out, and Show Desktop*.
    2. **Glass App Context Menu:** Right-clicking any app icon on the Dock opens a Clear Liquid Glass menu (`Open / New Window`, `Pin / Unpin from Dock`, `Close Window(s)`) matching the rest of the shell.

#### FR-2.2 (Phase 2B): Glass App Launcher / Spotlight (Windows Start Menu Replacement)
- **Dual Trigger:**
  1. Clicking the crisp monochrome **Launcher Icon** pinned at the far-left of the Main Dock Pill (before a vertical engraved separator; subtle hover highlight without participating in aggressive magnification displacement).
  2. Global hotkey **`Alt+Space`** via `RegisterHotKey` (configurable; **zero `WH_KEYBOARD_LL` hook**).
- **Dual-Mode Centered Liquid Glass Panel** (clamped strictly below `y = 240 DIP` Nusa safe zone; lazy GPU surface dropped on close):
  - **Top Glass Search Input Bar:** Instant pure-Rust fuzzy matching across Start Menu `.lnk` shortcuts + installed UWP/MSIX apps (indexed asynchronously at low background priority and cached; never blocks UI), **inline arithmetic calculator** (e.g., `18406 * 15`), and optional fallback web search in default browser.
  - **Bottom App Grid / Ranked Results:**
    - When query is empty: displays a clean **Pinned & All Apps icon grid** (scrollable, mouse-friendly Start Menu replacement).
    - When user types: transitions instantly to keyboard-navigable ranked results (`Up`/`Down`/`Enter`/`Esc`), launching the chosen app and closing immediately.

#### FR-2.3 (Phase 2C): Built-in On-Demand Visual Settings GUI (Zero Idle Overhead)
- Pure-native Direct2D/DirectWrite Win32 window inspired by Simple Island's Settings panel — **ZERO WebView2**.
- **Strict On-Demand Lifecycle:** Window, swapchain, and GPU objects exist **only while open** and are completely destroyed (`DestroyWindow` + drop) on close → **`+0.0 MB` RAM and `0.0%` CPU during daily idle** (`+4–8 MB` temporary while open).
- **Sidebar Categories:** `General`, `Dock`, `Control Center`, `Launcher`.
- **Real-Time Live Customization Controls** (updates actual Dock & Control Center live at 60fps; saves atomically to `config.toml` with 300ms debounce so SSD writes stay minimal):
  - **Glass Transparency / Opacity (`0%–100%` clarity → `glass_opacity = 0.0..=0.85`)**
  - **Backdrop Blur Intensity (`2.0..=8.0 DIP`, default `3.5`)**
  - **Glass Tint Color:** Curated restrained presets (`Clear / Neutral` default, `Obsidian`, `Frost Light`, `Midnight Blue`, `Slate`, plus custom `#RRGGBB` hex input).
  - **Text & Icon Color Mode (`Auto | Dark | Light`):** Eliminates heavy dark halos on light wallpapers/themes when set to `Dark` or `Auto`.
  - **Dock & Taskbar:** `bottom_margin_dip` (`0.0..=24.0`), `scale` (`0.85..=1.5`), `visibility_mode`, `magnification_enabled` & `magnification_scale`, `hide_windows_taskbar` toggle, `Start with Windows` toggle, `control_pill_style` (`detached | attached`).
  - **Module Toggles:** Enable/disable Mini Control Island, Launcher Icon & hotkey, Control Center Media card.
  - **Live Mini Preview Strip** inside the Settings panel reflecting current glass opacity, tint, blur, and text mode.

---

### Phase 3 — Hardware, Notifications & Optical Polish

- **FR-3.1: Glass Notification Center (Optional Sparse MSIX Identity):** Because Windows 11 restricts `UserNotificationListener` to packaged apps (blocking standalone `.exe` binaries), Phase 3 optionally supports a lightweight local Sparse MSIX Package registration so `rust-dock` can display and dismiss real Windows/WhatsApp/Discord notifications inside the Clear Liquid-Glass Calendar/Notification flyout without Windhawk.
- **FR-3.2: AirPods Pro / Max BLE Battery Card:** Passive `BluetoothLEAdvertisementWatcher` decoding Apple Continuity (`0x004C`, type `0x07`) into a centered/above-dock Liquid Glass popup showing Left, Right, and Case battery rings. Gracefully disabled if Bluetooth is off.
- **FR-3.3: Optional Optical Refraction Edge Shader:** Optional `glass_style = "clear" | "liquid"` D3D11/D2D subtle edge refraction highlight while preserving `0%` idle GPU cost.

---

## 4. Non-Goals & Anti-Goals

### Non-Goals
- Top-center Dynamic Notch, File Shelf, or Top Menu Bar (explicitly owned by `nusa.exe` / kept uncluttered).
- Windhawk or Explorer/StartMenuExperienceHost DLL injection.
- Windows notification interception (`UserNotificationListener` requiring MSIX/Sparse Package identity).
- Cross-platform Linux/macOS support.

### Anti-Goals (Immediate Review Rejection Triggers)
- Embedding WebView2, Chromium, Tauri, or Electron (including for the Settings GUI!).
- Exceeding `30 MB` idle Working Set (with popovers/Settings closed) or burning non-zero CPU/GPU when settled at idle.
- Keeping Settings GUI, Control Center, or Launcher GPU surfaces allocated when closed.
- Installing permanent global low-level mouse/keyboard hooks (`WH_MOUSE_LL` / `WH_KEYBOARD_LL`).
- Leaving `Shell_TrayWnd` hidden after a crash, panic, or `taskkill`.
- AI-slop visuals (neon purple/cyan default gradients, rainbow progress bars, glowing outer drop shadows, Unicode emoji used as UI icons).

---

## 5. Acceptance Criteria (Phase 2 Unified Center-Axis Liquid Glass)

1. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `cargo build --release` (`< 3.5 MB`) all exit `0` with zero warnings.
2. With `hide_windows_taskbar = true` and `bottom_margin_dip = 6.0`, the default Windows Taskbar is cleanly hidden (watchdog verified via `taskkill /T /F`), and the dock + Mini Control Island sit grounded near the bottom edge with zero wobble during icon hover magnification.
3. Control Center opens centered above the dock (`y >= 240 DIP`) as modular Liquid Glass pills; Volume, Brightness, Wi-Fi/BT toggles, Screenshot, Settings, and Battery readout all work live, and closing drops GPU resources completely.
4. App Launcher opens via far-left Launcher icon OR `Alt+Space`, shows Pinned/All Apps grid when empty, fuzzy-searches apps + evaluates inline math when typing, launches apps cleanly, and drops GPU resources on close.
5. Built-in Settings GUI opens live from Control Center or Tray, edits transparency/blur/tint/text-mode/bottom-margin/taskbar-hide live at 60fps, persists atomically to `config.toml`, and returns RAM to baseline (`< 30 MB` idle Working Set, `0.0%` idle CPU, `0` WebView2 processes) after closing.
6. Visually verified via cropped screenshots over white, dark, and colorful desktops alongside active `nusa.exe`.
