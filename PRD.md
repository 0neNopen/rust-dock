# Product Requirements Document (PRD) — `rust-dock`

**Version:** 1.0 (Initial Specification for Phase 1–3)  
**Date:** 2026-12-23  
**Platform:** Windows 11 x86_64 (Primary target: Windows 11 Home 26H2)  
**Author / Owner:** `0neNopen`  
**Implementation Language:** Rust (Pure Native — Zero WebView2 / Zero Electron)

---

## 1. Executive Summary & Product Vision

`rust-dock` is a personal daily-driver **Windows 11 Glassmorphism Dockbar & macOS-inspired Desktop Shell Companion** written in pure Rust.

### Inspiration & Coexistence Strategy
- **Visual & Functional Reference:** Inspired by **Yadokari** (real frosted/liquid glass bottom dock, macOS-style menu bar, Spotlight launcher, Control Center flyout, and AirPods battery card) and **Aya Notch** (clean desktop utility polish).
- **Coexistence with Nusa (`nusa.exe`):** The user already runs **Nusa** (`C:\Users\user\AppData\Local\Programs\Nusa\nusa.exe`, ~18 MB working set) for the top-center Dynamic Notch and File Shelf. **`rust-dock` MUST NOT build a competing notch** and MUST explicitly preserve a top-center safe exclusion zone so Nusa's notch expands, hovers, and accepts drag-and-drop with zero visual or pointer conflict.

### Target Hardware & Performance Constraints
- **Reference Machine:** Acer Aspire A514-56P — Intel Core i5-1335U, **Intel Iris Xe integrated GPU**, **8 GB RAM (~7.9 GB usable, routinely 6.5–7.4 GB occupied)**, **1920×1200 (16:10)** primary display.
- **Combined Footprint Budget:** Since `nusa.exe` (~18 MB) runs alongside `rust-dock`, `rust-dock` must remain ultra-lean:
  - **Idle Working Set RAM:** `< 30 MB` (target ~10–25 MB after idle working-set trim).
  - **Idle CPU:** `0.0%` (strictly event-driven `GetMessageW` loop; frame timer stops immediately when spring animations settle).
  - **Idle GPU:** Zero frame commits when animations are settled; native Windows DWM/Composition handles live backdrop blur behind the dock without polling or screen capture.
  - **Release Binary:** `< 3 MB` (`lto = true`, `strip = true`, `opt-level = "s"`).
  - **Zero WebView2 / Chromium / Electron processes.**

---

## 2. Nusa Coexistence Contract (Non-Negotiable)

| Screen Region | Owner | Contract |
| :--- | :--- | :--- |
| **Top-Center (`x = center ± 290 DIP`, `y = 0..240 DIP`)** | **Nusa (`nusa.exe`)** | `rust-dock` never renders a notch here. Phase 2's Top Menu Bar MUST split into a **Left Glass Wing** and **Right Glass Wing** with a configurable center gap (default `340 DIP` compact clearance; gracefully yields z-order below Nusa's expanded notch). |
| **Bottom-Center (`y = monitor_bottom - 10 DIP`)** | **`rust-dock` (Glass Dock)** | Owned exclusively by `rust-dock`. Works either alongside Windows auto-hidden taskbar (default safe mode) or with optional crash-safe `Shell_TrayWnd` hiding. |
| **Top-Right Flyout / Center Screen Overlay** | **`rust-dock` (Control Center / Spotlight / AirPods Card)** | Anchored cleanly away from Nusa's notch (`Control Center` / `AirPods` under Right Wing; `Spotlight` at upper-center `y ≈ 22%` screen height). |

---

## 3. Phased Functional Requirements

### Phase 1 — MVP: Daily-Driver Glassmorphism Dock (Priority 1)

#### FR-1.1: Floating Glassmorphism Dockbar
- Anchored at bottom-center of the **primary monitor** (`PerMonitorV2` DPI-aware, resilient to `WM_DPICHANGED` and `WM_DISPLAYCHANGE`).
- Real, clear frosted glass using native Windows 11 composition (`Windows.UI.Composition` backdrop brush with a light blur, so that text and shapes behind the dock stay recognizable) with rounded pill geometry (`r = 20 DIP`), subtle specular top-rim highlight, and 1px translucent hairline border.
- **Zero click hijacking:** Transparent area outside the painted dock pill MUST pass cross-process clicks and Explorer drags cleanly to underlying windows (kernel-level tight `SetWindowRgn` / exact-fit window geometry, never same-thread-only `WM_NCHITTEST` `HTTRANSPARENT`).
- **No focus stealing:** Hovering the dock never steals focus (`WS_EX_NOACTIVATE`); clicking an app icon activates, restores, or minimizes that app cleanly (matching macOS/Windows taskbar muscle memory).

#### FR-1.2: Pinned + Running App Reconciliation & High-Res Icons
- Displays **Pinned Apps** (persisted atomically in `%APPDATA%\rust-dock\dock.json`, separated from human-edited `config.toml`), a thin vertical hairline separator (`1px`), and **Unpinned Running Apps** (live window tracking via Win32 `SetWinEventHook` + `EnumWindows`).
- Strictly filters out non-user windows: cloaked UWP background processes (`DWMWA_CLOAKED`), tool windows (`WS_EX_TOOLWINDOW`), invisible windows, zero-size helper windows, owned popups, desktop shell (`Progman`, `WorkerW`, `Shell_TrayWnd`), `nusa.exe`, and `rust-dock`'s own overlays.
- Groups multiple windows of the same application (by AppUserModelID / executable path) under a single dock icon, showing subtle active/running indicator dots beneath running apps.
- Extracts crisp high-resolution application icons (`>= 64×64` premultiplied BGRA via `IShellItemImageFactory` / UWP package logo / `SHGetFileInfoW` fallback) asynchronously on a background STA COM worker with a byte-budgeted LRU cache (`<= 8 MiB`).
- **Right-click context menu** on any dock icon: Open / New Window, Pin to Dock / Unpin from Dock, Close Window(s).
- **Drag-to-reorder** pinned icons horizontally on the dock, plus **drag `.exe`/`.lnk` from Explorer onto the dock** to pin it.

#### FR-1.3: macOS-Style Spring Magnification & Hover Tooltips
- Smooth Gaussian/cosine wave icon magnification when hovering across the dock (`base = 44 DIP` → `peak = 62 DIP`, smooth neighbor falloff across `±2` adjacent icons), driven by critically damped springs (zero cartoon overshoot) with configurable enable/intensity in `config.toml`.
- Crisp floating glass label pill above the hovered icon showing the application name (only when hovered, never permanently cluttered).

#### FR-1.4: Live Window Thumbnail Previews (`DwmRegisterThumbnail`)
- Hovering a running app icon (after brief ~250ms intent delay) or right-clicking / clicking a multi-window group opens a sleek frosted glass preview popover above the icon displaying **live hardware-accelerated DWM window thumbnails** (`DwmRegisterThumbnail`) with window titles and a subtle close `×` button per window.
- Clicking a preview card activates/brings that exact window to front; clicking outside dismisses via expanded-only Raw Input (`RIDEV_INPUTSINK`).

#### FR-1.5: Smart Auto-Hide & Rock-Solid Fullscreen Detection
- Supports three configurable dock visibility modes in `config.toml`:
  1. `always_visible` (hides only in true fullscreen)
  2. `dodge_active` (**Default Recommended** — stays visible over desktop and non-overlapping windows; slides smoothly off-screen when a maximized or overlapping window reaches the bottom dock zone, and peeks back smoothly when the cursor touches the bottom screen edge `y >= monitor_bottom - 2`, or the 10 DIP gap above a taskbar that is always visible)
  3. `auto_hide` (hidden until cursor touches bottom edge)
- **True Primary-Monitor Fullscreen Auto-Hide:** MUST reliably hide for Brave/Chrome/Edge `F11` and YouTube fullscreen, games, and slide presentations — even when Chromium retains `WS_CAPTION`/`IsZoomed` — while NEVER falsely hiding for desktop shell windows (`Progman`/`WorkerW`).

#### FR-1.6: Crash-Safe Windows Taskbar Hiding (Opt-In)
- Default mode (`hide_windows_taskbar = false`): User can simply enable Windows 11's built-in "Automatically hide the taskbar" setting — zero risk of taskbar lockouts.
- Opt-in mode (`hide_windows_taskbar = true`): Hides `Shell_TrayWnd` (`SW_HIDE`) ONLY when backed by a **crash-safe recovery guard** (restores taskbar on clean exit, tray exit, `WM_CLOSE`, `WM_ENDSESSION`, panic hook, AND a tiny detached parent-PID watchdog process that immediately executes `ShowWindow(Shell_TrayWnd, SW_SHOW)` if `rust-dock.exe` is ever terminated forcefully via Task Manager!).

#### FR-1.7: System Tray & Configuration
- Win32 `Shell_NotifyIconW` tray icon with context menu: `Show / Hide Dock`, `Visibility Mode (Dodge / Auto-Hide / Always)`, `Hide Windows Taskbar`, `Start with Windows` (`HKCU\...\Run`), `Open Config`, `Reload Config`, `Exit`.
- Human-edited `%APPDATA%\rust-dock\config.toml` (corrupted TOML falls back to defaults without ever overwriting the user's file).
- Single-instance enforcement via named local mutex (`Local\RustDockSingleInstance`).

---

### Phase 2 — Yadokari Companion Modules (Modular & Independently Toggleable)

Every Phase 2 module can be enabled/disabled in `config.toml`; disabled modules consume **0 MB RAM and 0% CPU**.

#### FR-2.1: Split Top Glass Menu Bar (Nusa-Safe Wings)
- Two slim frosted glass wings (`height = 28 DIP`) anchored at `y = 0` on the top-left and top-right of the primary monitor, leaving a configurable **center gap (`>= 340 DIP`)** completely untouched for `nusa.exe`.
- **Left Wing:** Active foreground app icon + name + quick window actions (Minimize / Maximize / Close / Workspace switch).
- **Right Wing:** Compact monochrome status icons (Wi-Fi, Bluetooth, Volume, Control Center toggle, Battery icon + %, Clock) in crisp tabular `Segoe UI Variable`.

#### FR-2.2: Glass Control Center Flyout
- Opens beneath the Right Wing (or via tray/hotkey) as a cohesive frosted glass bento card:
  - Quick toggle tiles: **Wi-Fi**, **Bluetooth** (WinRT `Radio` API), **Focus / Quiet** toggle.
  - Smooth horizontal glass sliders: **Sound Volume** (Windows Core Audio `IAudioEndpointVolume`) and **Display Brightness** (WMI `WmiMonitorBrightnessMethods` for laptop panel + DDC/CI fallback for external monitors).
  - Compact **Now Playing** mini-card (WinRT SMTC — title, artist, album art with FNV-1a thumbnail refresh so Chromium/Brave browser placeholders update automatically to real cover art, NEVER displaying `Brave.UserData.Profile*`!).

#### FR-2.3: Glass Spotlight Launcher
- Summoned via global hotkey (`Alt+Space`, configurable via `RegisterHotKey` — no `WH_KEYBOARD_LL` hook!).
- Frosted glass floating command bar at upper-center (`y ≈ 22%`) with instant fuzzy search (`nucleo-matcher` or lightweight pure-Rust scorer) across:
  - Installed Start Menu `.lnk` shortcuts + UWP/MSIX apps (indexed asynchronously at low priority, cached).
  - Quick inline math expressions (e.g., `18406 * 15`).
  - Fallback web search in the user's default browser.
- Dismisses on `Escape`, launch, or outside click.

---

### Phase 3 — Hardware & Optical Polish

#### FR-3.1: AirPods Pro / Max BLE Battery Card
- Passive Bluetooth Low Energy scanner (`BluetoothLEAdvertisementWatcher`) filtering Apple Continuity packets (`Company ID 0x004C`, message type `0x07`).
- Displays a frosted glass popup card beneath the top-right wing showing **Left**, **Right**, and **Case** circular battery rings when AirPods connect or case opens. Gracefully disabled if Bluetooth radio is off.

#### FR-3.2: Optional Optical "Liquid Glass" Specular Rim & Refraction Mode
- Optional toggle (`glass_style = "acrylic" | "liquid"`) adding subtle specular directional edge shading over the glass pill without breaking `< 35 MB` RAM or `0%` idle CPU.

---

## 4. Non-Goals & Anti-Goals

### Non-Goals
- Top-center Dynamic Notch or File Shelf (explicitly delegated to `nusa.exe`).
- Windows notification interception (`UserNotificationListener`, which requires MSIX/Sparse Package identity — deferred unless user later adopts MSIX).
- Multi-monitor dock duplication in Phase 1 (primary monitor only in Phase 1; multi-monitor optional in Phase 3+).
- Cross-platform Linux/macOS support or Microsoft Store / commercial code signing.

### Anti-Goals (Immediate Review Rejection Triggers)
- Embedding WebView2, Chromium, Tauri, or Electron.
- Exceeding `35 MB` idle Working Set or burning non-zero CPU/GPU when settled at idle.
- Installing permanent global low-level mouse/keyboard hooks (`WH_MOUSE_LL` / `WH_KEYBOARD_LL`) that cause cursor lag or anti-cheat conflicts.
- Leaving `Shell_TrayWnd` hidden after a crash, panic, or `taskkill`.
- AI-slop visuals (neon purple/cyan gradients, rainbow progress bars, glowing drop shadows, Unicode emoji used as UI icons).

---

## 5. Acceptance Criteria (Phase 1 MVP)

1. `cargo test` passes 100% (pure logic + Win32 helper tests), `cargo clippy --all-targets -- -D warnings` passes with 0 warnings, `cargo fmt --check` passes.
2. Release binary (`target\release\rust-dock.exe`) runs alongside `nusa.exe` on Windows 11 26H2 (1920×1200, Intel Iris Xe) with:
   - Idle `WorkingSet64 < 30 MB`, `0.0%` idle CPU over 5s, `0` WebView2 child processes.
   - Visually verified via cropped desktop screenshots showing authentic frosted glass backdrop, smooth rounded corners, sharp icons, active dots, zero text overlap, and zero AI-slop.
   - Verified coexistence with `nusa.exe` (both active simultaneously with zero click or visual overlap).
   - Verified true fullscreen auto-hide on Brave `F11` / YouTube fullscreen and clean restore on exit.
   - Verified taskbar watchdog restores `Shell_TrayWnd` even after `Stop-Process -Name rust-dock -Force` when `hide_windows_taskbar = true`.
