# rust-dock

A pure-native **Windows 11 Glassmorphism Dockbar & macOS-inspired Shell Companion** written in **Rust** — designed to coexist seamlessly alongside **Nusa** (`nusa.exe`) at the top-center notch while bringing clear frosted glass aesthetics, smooth icon magnification, live window previews, a Nusa-safe split Menu Bar, Control Center, and Spotlight launcher to Windows 11 with minimal RAM and zero WebView2 bloat.

## Why `rust-dock`?

- **Coexists with Nusa:** Instead of reinventing the top-center notch and File Shelf, `rust-dock` treats **Nusa** (`~18 MB` native DirectComposition) as the owner of the top-center notch zone and focuses 100% on the **bottom Glass Dock** and **companion shell modules** (Split Menu Bar, Control Center, Spotlight, AirPods BLE card).
- **Real Native Glassmorphism (Zero WebView2/Chromium):** Built directly on `windows-rs` (`0.62`), Win32, `Windows.UI.Composition`, Direct2D/DirectWrite, and `taffy` Flexbox. `dwm.exe` itself blurs the live desktop behind the glass, just enough that text and shapes stay recognizable, without any screen capture. Targets **< 30 MB idle Working Set**, **0% idle CPU**, and **0 child browser processes** on 8 GB RAM laptops (tested target: Acer Aspire A514-56P, Intel Iris Xe, Windows 11 26H2).
- **Crash-Safe Taskbar Handling:** Never strands the user without a Windows taskbar if the process crashes or exits unexpectedly.
- **Anti-AI-Slop Visual Craft:** Restrained, see-through frosted glass with specular top-rim lighting, hairline borders, crisp vector iconography, and critically damped spring physics — zero neon gradients, zero rainbow glows, zero emoji UI chrome.

## Documentation & Agent Handoff Suite

Every file below is written so either a human developer or another AI coding agent can pick up this repository cold and execute cleanly:

| File | Purpose |
| :--- | :--- |
| [`PRD.md`](PRD.md) | Product Requirements Document — vision, target hardware, Nusa coexistence contract, phased feature specs (Phase 1–3), non-goals, anti-goals, and acceptance criteria. |
| [`ARCHITECTURE.md`](ARCHITECTURE.md) | Technical architecture — native Windows 11 glass pipeline (Composition backdrop effect + Direct2D), crash-safe taskbar watchdog, window enumeration (`SetWinEventHook` + `DWMWA_CLOAKED`), live previews (`DwmRegisterThumbnail`), and hard-won Win32/COM rules. |
| [`DESIGN_SYSTEM.md`](DESIGN_SYSTEM.md) | Strict Anti-AI-Slop glassmorphism visual specification — exact colors, backdrop opacities, specular rim strokes, dock magnification curve, typography, spacing, and banned patterns. |
| [`IMPLEMENTATION_PLAN.md`](IMPLEMENTATION_PLAN.md) | Step-by-step TDD implementation plan across Phases 1–3 with exact module boundaries, interfaces, unit tests, and verification gates. |
| [`AGENTS.md`](AGENTS.md) | Operating manual & handoff rules for AI coding agents (Claude Code, Codex, Antigravity, Cursor) working on this repo. |

## Build & Configure

```powershell
cargo build --release
.\target\release\rust-dock.exe
```

Right-click the tray icon for the menu. `Open Config` creates `%APPDATA%\rust-dock\config.toml` with a comment for every setting, and `Reload Config` applies it. The clarity of the glass is `glass_opacity`: `0.10` by default, `0.0` for pure blurred glass, up to `0.85` for dense glass.

## Roadmap Summary

- **Phase 1 (MVP — Daily-Driver Glass Dock, implemented):** Floating bottom glass dock, pinned + running window reconciliation, real high-res Windows icons, smooth macOS spring magnification, live `DwmRegisterThumbnail` hover previews, smart auto-hide + fixed Chromium/Electron fullscreen detection, optional crash-safe Windows Taskbar hiding, and Win32 system tray.
- **Phase 2 (Yadokari Companion Modules):** Nusa-safe Split Top Menu Bar (left & right glass wings leaving top-center clear for Nusa), Glass Control Center (Core Audio volume, WMI/DDC brightness, WinRT Wi-Fi/Bluetooth, media controls), and Glass Spotlight Launcher (`Alt+Space` fuzzy app/calc/web launcher).
- **Phase 3 (Hardware & Optical Polish):** Passive AirPods Pro/Max BLE battery popup (`0x004C` Apple Continuity) and optional optical refraction edge shader.
