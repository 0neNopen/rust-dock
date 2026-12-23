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

    ╭─────────┬──────────────────────────┬──────────╮  ╭─────────────────╮
    │ [⊞ App] │  [Pinned Apps]  │ [Open] │  (wave)  │  │  Wi-Fi · Vol · ≡ │
    ╰─────────┴──────────────────────────┴──────────╯  ╰─────────────────╯
                  Main Dock Pill                       Mini Control Island
             (wave magnification, 6 DIP                (detached 8–10 DIP by default:
              bottom margin when taskbar                anti-wobble; optional "attached")
              is hidden — configurable)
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

#### FR-2.0: Grounded Bottom Positioning & Seamless Windows Taskbar Replacement
- Add configurable `bottom_margin_dip` (`0.0..=24.0`, default **`6.0 DIP`**) in `config.toml` so once the default Windows Taskbar is hidden, the dock sits low and firmly anchored near the bottom edge while preserving its bottom specular rim and soft `PaneShadow`.
- Support seamless replacement of the default Windows Taskbar via `hide_windows_taskbar = true` (paired cleanly with Windows' native "Automatically hide the taskbar" so maximized windows reclaim full 1920×1200 screen height with zero 48px empty strip, while `TaskbarGuard` prevents the Windows taskbar from popping up accidentally on bottom hover).
- Keep a quick fallback trigger in the Control Center (`System Tray` / `Win+B`) so hidden background tray icons remain one click away even while `Shell_TrayWnd` is hidden.

#### FR-2.1 (Phase 2A): Mini Control Island & Modular Liquid-Glass Control Center
- **Mini Control Island (Bottom-Center, Right of Main Dock Pill):**
  - Configurable `control_pill_style = "detached" | "attached"` (default **`"detached"`**, floating `8–10 DIP` right of the Main Dock Pill so hover magnification waves on app icons **never** wobble system triggers; `"attached"` joins it seamlessly into a single pill with a vertical engraved separator).
  - Displays crisp monochrome Direct2D vector triggers (zero emoji): **Wi-Fi status**, **Volume status**, **Control Center sliders** (plus optional compact **Battery %** tabular readout).
  - Clicking anywhere on the Mini Control Island toggles the **Glass Control Center Popover** centered above the dock/island.
- **Modular Liquid-Glass Control Center Popover (Inspired by Simple Island):**
  - Rendered as **individual floating rounded glass pill/squircle cards** (`radius = 16–20 DIP`) arranged in a compact modular grid with crisp `1px` specular borders, ultra-clear backdrop blur, and lazy-allocated `PaneShadow` (all GPU resources dropped immediately on close -> **0 MB idle GPU**).
  - **Top Mini Utility Pills:** `Screenshot` (launches Windows Snipping overlay `ms-screenclip:`), `Settings` (opens the built-in Phase 2C `rust-dock` Settings GUI), and `Tray` (opens hidden system tray overflow).
  - **Connectivity & Quick Toggle Pills:**
    - `Wi-Fi` pill (shows live connected SSID + active badge + click toggles radio via WinRT `Windows.Devices.Radios.Radio` + `>` chevron opens `ms-availablenetworks:` for SSID picking).
    - `Bluetooth` pill (shows `On`/`Off` + click toggles radio via WinRT `Radio` + `>` chevron opens `ms-settings:bluetooth` for device pairing).
    - Quick action tiles: `Night Light / Focus`, `Lock` (`LockWorkStation`), `Sleep` (`SetSuspendState`).
  - **Optional Media Mini-Card** (`control_center_media = false` by default so it does not duplicate Nusa's music notch; toggleable ON in Settings): WinRT SMTC playback controls + title/artist + FNV-1a artwork refresh (never displaying `Brave.UserData.Profile*`).
  - **Full-Width Glass Sliders:**
    - **Display Brightness:** Smooth drag slider via WMI `WmiMonitorBrightnessMethods` (gracefully hidden/disabled on unsupported external monitors).
    - **Sound Volume:** Smooth drag slider + click speaker icon to mute/unmute via Windows Core Audio (`IAudioEndpointVolume`, event-synced when volume changes externally).
  - **Compact Footer:** Battery percentage + charging state (`GetSystemPowerStatus`, tabular figures `tnum`) + `Customize` pill jumping straight to Settings → Control Center.
  - Dismisses cleanly via outside click (`RIDEV_INPUTSINK` Raw Input, active only while open) or `Escape`.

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

### Phase 3 — Hardware & Optical Polish

- **FR-3.1: AirPods Pro / Max BLE Battery Card:** Passive `BluetoothLEAdvertisementWatcher` decoding Apple Continuity (`0x004C`, type `0x07`) into a centered/above-dock Liquid Glass popup showing Left, Right, and Case battery rings. Gracefully disabled if Bluetooth is off.
- **FR-3.2: Optional Optical Refraction Edge Shader:** Optional `glass_style = "clear" | "liquid"` D3D11/D2D subtle edge refraction highlight while preserving `0%` idle GPU cost.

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
