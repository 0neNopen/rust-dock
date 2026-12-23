# rust-dock

A pure-native **Windows 11 Clear Liquid Glass Dockbar & Unified Center-Axis Shell Replacement** written in **Rust** — designed to coexist seamlessly beneath **Nusa** (`nusa.exe`) at the top-center notch while replacing the default Windows Taskbar, Quick Settings, and Start Menu with clear frosted glass, smooth icon magnification, live window previews, a modular Liquid Glass Control Center, an App Launcher / Spotlight, and an on-demand visual Settings GUI with `< 30 MB` idle RAM, zero Windhawk, and zero WebView2.

## Why `rust-dock`?

- **Unified Center-Axis Symmetry with Nusa:** **Nusa** (`~18 MB`) owns the top-center notch and File Shelf (`y = 0..240 DIP`). `rust-dock` keeps the top edge completely uncluttered and centers everything else cleanly at the bottom axis — Main Dock Pill + anti-wobble Mini Control Island + centered Liquid Glass popovers.
- **Real Clear Liquid Glass (Zero WebView2 / Zero Windhawk):** Built directly on `windows-rs` (`0.62`), Win32, `Windows.UI.Composition` (`CreateBackdropBrush` -> light Gaussian blur -> saturation), Direct2D/DirectWrite, and `taffy` Flexbox. `dwm.exe` blurs the live desktop behind the glass with zero screen capture, sustaining **< 30 MB idle Working Set**, **0.0% idle CPU**, and **0 child browser processes** on 8 GB RAM laptops (tested on Acer Aspire A514-56P, Intel Iris Xe, Windows 11 26H2).
- **Crash-Safe Windows Taskbar Replacement:** Optionally hides `Shell_TrayWnd` backed by a detached trampoline watchdog (`rust-dock-watchdog.exe`) that restores the Windows taskbar in `< 60 ms` even after `taskkill /T /F` or a crash.
- **Anti-AI-Slop Visual Craft:** Restrained Clear Liquid Glass with crisp 1px specular rims, modular floating pills, pure Direct2D vector chrome iconography, adaptive `Auto / Dark / Light` contrast, and critically damped spring physics — zero neon defaults, zero glowing halos, zero emoji UI chrome.

## Documentation & Agent Handoff Suite

Every file below is written so either a human developer or another AI coding agent can pick up this repository cold and execute cleanly:

| File | Purpose |
| :--- | :--- |
| [`PRD.md`](PRD.md) | Product Requirements Document — vision, target hardware, Center-Axis Nusa coexistence contract, Phase 1–3 specs, non-goals, and acceptance criteria. |
| [`ARCHITECTURE.md`](ARCHITECTURE.md) | Technical architecture — Clear Liquid Glass pipeline (`CreateBackdropBrush` + Direct2D), multi-pane lazy popovers, on-demand native Settings GUI, crash-safe taskbar watchdog, and mandatory Win32/COM safety rules. |
| [`DESIGN_SYSTEM.md`](DESIGN_SYSTEM.md) | Anti-AI-Slop Clear Liquid Glass design specification — color tokens, modular Control Center pills, adaptive contrast, dock proportions, typography, and banned patterns. |
| [`IMPLEMENTATION_PLAN.md`](IMPLEMENTATION_PLAN.md) | Step-by-step TDD implementation plan across Phase 1 (shipped) and Phase 2–3 with module boundaries, interfaces, tests, and verification gates. |
| [`AGENTS.md`](AGENTS.md) | Operating manual & handoff rules for AI coding agents working on this repo. |

## Build & Configure

```powershell
cargo build --release
.\target\release\rust-dock.exe
```

- Right-click the tray icon for quick controls (`Show/Hide Dock`, `Visibility Mode`, `Hide Windows Taskbar`, `Start with Windows`, `Open Config`, `Reload Config`, `Exit`).
- **Replacing the default Windows Taskbar cleanly (recommended):** Enable **Hide Windows Taskbar** in the `rust-dock` tray menu (and optionally turn on Windows Settings → Personalization → Taskbar → *Automatically hide the taskbar* so maximized windows reclaim full 100% screen height with zero bottom gap).
- `Open Config` creates `%APPDATA%\rust-dock\config.toml` with comments for every setting. Glass clarity is controlled by `glass_opacity` (`0.06` default, `0.0` pure clear frosted glass, up to `0.85`).

## Roadmap Summary

- **Phase 1 (Shipped — Daily-Driver Clear Frosted Glass Dock):** Floating bottom glass dock (`0.72 MiB` binary, `142` passing tests), pinned + running window reconciliation, high-res icons, macOS spring magnification, live `DwmRegisterThumbnail` hover previews, smart auto-hide + Chromium/Brave `F11` fullscreen detection, crash-safe taskbar watchdog, and Win32 system tray.
- **Phase 2A (Shipped @ `b51c555` — 3-Zone Island, Control Center, Calendar & Glass Menus):** Sleek grounded bottom proportions (`scale = 0.88`, `bottom_margin_dip = 6.0`), `0.90 MiB` binary, `281/281` tests passing, `< 1 MB` idle Working Set after trim, `0 ms` idle CPU. Includes 3-Zone Mini Control & Status Island (repositioned Tray `^`, Control Center, minute-aligned Clock), Modular Clear Glass Control Center (per-card shadows, Wi-Fi, Bluetooth, native `Keep Awake`, Volume, Brightness, Screenshot, Settings, Battery, Lock/Sleep, optional Media), pure-Rust Glass Calendar (`Notifications` shortcut), and reusable Clear Glass Power Menu (`Win+X` via right-click `⊞` / `Alt+X`) & App Context Menu.
- **Phase 2B (Next — Glass App Launcher, Visual Settings Control Panel & Display Projection):**
  - **Glass App Launcher / Spotlight (`Alt+Space` / `⊞`):** Centered Liquid Glass Start Menu replacement with async `.lnk` + UWP indexer, fuzzy search, inline calculator, Pinned/All Apps grid, and unplated UWP app icons.
  - **Built-in On-Demand Visual Settings GUI:** Pure-Direct2D Control Panel (1-click Theme Presets, Transparency 0–100%, Blur, Tint, Text `Auto/Dark/Light`, Dock Scale `70–140%`, Bottom Margin, Magnification, Taskbar Hide, Island/Clock/Hotkey toggles + Live Mini Preview) that drops to **0 MB RAM when closed**.
  - **Glass Display Projection (`Project` / `Alt+P`) & 2-Click Power Safety:** Native `SetDisplayConfig` display switcher (`PC screen only`, `Duplicate`, `Extend`, `Second screen only`) + 2-click red confirmation on `Restart` / `Shut down`.
- **Phase 3 (Planned — Optical, Audio & Hardware Polish):** Event-driven Clear Glass Hardware `Fn` OSD (Volume, Mic Mute, Brightness, Radio — zero keylogger hooks), Per-App Volume Mixer (`IAudioSessionManager2`), opt-in auto-sleeping WASAPI Liquid Music Wave on dock, opt-in Glass Clipboard History (`Alt+V`), optional Sparse MSIX Glass Notifications, passive AirPods BLE battery card (`0x004C`), and optional optical edge refraction mode.
