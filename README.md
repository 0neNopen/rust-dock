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

- Right-click the tray icon for quick controls (`Show/Hide Dock`, `Visibility Mode`, `Hide Windows Taskbar`, `Start with Windows`, `Settings...`, `Open Config`, `Reload Config`, `Exit`).
- Global hotkeys: `Alt+Space` (App Launcher), `Alt+X` (Power Menu), `Alt+P` (Display Projection), `Alt+V` (Clipboard, Emoji, Kaomoji & Symbols). Change them or switch them off under `Settings...` → `Launcher & Hotkeys`, or in `config.toml`.
- `Replace Windows key shortcuts` (`intercept_win_key`, off by default) on the same page gives `Win`, `Win+S`, `Win+X`, `Win+P`, `Win+A` and `Win+V` to `rust-dock`. All other shortcuts stay with Windows. It uses a keyboard hook, which looks only at these keys and is gone while an app fills the screen; turn it off if a game anti-cheat objects.
- The launcher also finds files and folders on the desktop, in `Downloads` and in `Documents` (`launcher_search_files`, on by default). It reads only their names, and only when it opens.
- Right-click an app on the dock for `New window`, `Pin to dock`, `Run as administrator`, `Open file location`, `Close window` and `End task`. `End task` asks for a second click and then ends all processes of the app without saving anything. It is not there for File Explorer, for what Windows needs and for apps that run as administrator, and it only closes the window of a web app, never its browser. A middle click opens another window.
- Turn the wheel above the Wi-Fi and volume symbols of the dock for the volume (`2 %` per notch), or click them with the middle button to mute.
- In the launcher, a right click on any app or result opens its menu, and `Pin to dock` leaves the launcher open. While you type, `Tab` goes through `All`, `Apps`, `Settings` and `Files`, and the card on the right has the same actions as buttons.
- The clipboard history (`enable_clipboard_history`, on by default) keeps the last `25` texts and up to `5` pictures (`12 MB` at most) in memory, never on the disk, and forgets them when the dock ends. Only what you pin stays, with the notes that you write with `+`: as plain text in `%APPDATA%\rust-dock\clipboard_pins.json`, and as PNG in the folder `clipboard_pins` beside it. Unpin or delete it, and it leaves the disk at once. So do not pin passwords. What an app marks as private, as password managers do, is not even read. A copy without such a mark is kept like any other text. Many password managers that run as an extension of a browser cannot set one. Switch it off on the page `Launcher & Hotkeys`.
- On the tab `Clipboard`, a click selects a row, and the copy button, `Enter` or `Ctrl+C` copies it. A click or `Enter` on an emoji, kaomoji or symbol also presses `Ctrl+V` in the app in front (`Paste emoji and symbols at once`, `clipboard_auto_paste`, on by default). Emoji can be searched in English and Indonesian. Everything is offline; only `GIF ↗` opens the panel of Windows, which loads its GIFs from the network. Apps that run as administrator take no keys from the dock, so press `Ctrl+V` yourself there.
- `Clock style` (`Clean`, `Pixel Matrix`, `Flip Glass`) and `Show date on the dock` are on the page `Control Center & Clock`. The small button of the calendar changes the style as well.
- `Liquid music wave` on the page `Dock` (`dock_audio_wave`, off by default) lets the upper edge of the glass move with the music, as high as the volume of Windows allows. It rests in silence, while muted, on a hidden dock and with Energy Saver.
- Drop files on an app of the dock to open them with it, or between two apps to pin them.
- `Energy Saver` in the Control Center needs no administrator. It raises the threshold of the active power plan and gives your own one back, at the latest when the PC is plugged in. Windows may start it only on battery.
- The ink of the dock follows what is behind it (`adaptive_auto_contrast`, on by default), as long as the text color is `Auto`.
- **Replacing the default Windows Taskbar cleanly (recommended):** Enable **Hide Windows Taskbar** in the `rust-dock` tray menu (and optionally turn on Windows Settings → Personalization → Taskbar → *Automatically hide the taskbar* so maximized windows reclaim full 100% screen height with zero bottom gap).
- `Open Config` creates `%APPDATA%\rust-dock\config.toml` with comments for every setting. Glass clarity is controlled by `glass_opacity` (`0.06` default, `0.0` pure clear frosted glass, up to `0.85`).

## Roadmap Summary

- **Phase 1 (Shipped — Daily-Driver Clear Frosted Glass Dock):** Floating bottom glass dock (`0.72 MiB` binary, `142` passing tests), pinned + running window reconciliation, high-res icons, macOS spring magnification, live `DwmRegisterThumbnail` hover previews, smart auto-hide + Chromium/Brave `F11` fullscreen detection, crash-safe taskbar watchdog, and Win32 system tray.
- **Phase 2A (Shipped @ `b51c555` — 3-Zone Island, Control Center, Calendar & Glass Menus):** Sleek grounded bottom proportions (`scale = 0.88`, `bottom_margin_dip = 6.0`), `0.90 MiB` binary, `281/281` tests passing, `< 1 MB` idle Working Set after trim, `0 ms` idle CPU. Includes 3-Zone Mini Control & Status Island (repositioned Tray `^`, Control Center, minute-aligned Clock), Modular Clear Glass Control Center (per-card shadows, Wi-Fi, Bluetooth, native `Keep Awake`, Volume, Brightness, Screenshot, Settings, Battery, Lock/Sleep, optional Media), pure-Rust Glass Calendar (`Notifications` shortcut), and reusable Clear Glass Power Menu (`Win+X` via right-click `⊞` / `Alt+X`) & App Context Menu.
- **Phase 2B (Shipped — Glass App Launcher, Smoked Liquid Glass Settings Control Panel & Display Projection):** `1.10 MiB` binary, `403/403` tests passing, `< 1 MB` idle Working Set after trim, `0 ms` idle CPU.
  - **Glass App Launcher / Spotlight (`Alt+Space` / `⊞`):** Centered Liquid Glass Start Menu replacement with specular glass search bar, async `.lnk` + UWP indexer, fuzzy search, inline calculator, Pinned/All Apps grid, and unplated UWP app icons.
  - **Built-in On-Demand Smoked Liquid Glass Settings Control Panel:** Pure-Direct2D window with floating inset sidebar, 1-click Theme Presets, Transparency 0–100%, Blur, Tint, Text `Auto/Dark/Light`, Dock Scale `70–140%`, Bottom Margin, Magnification, Taskbar Hide, Island/Clock/Hotkey toggles, safe 2-click `Reset to Defaults`, and Live Mini Preview — drops to **0 MB RAM when closed**.
  - **Glass Display Projection (`Project` / `Alt+P`), Modern Standby Sleep Fix & 2-Click Power Safety:** Native `SetDisplayConfig` display switcher (`PC screen only`, `Duplicate`, `Extend`, `Second screen only`), Modern Standby S0 sleep check (`GetPwrCapabilities` avoiding accidental S4 hibernate), deduplicated single Control Center `Settings` button, and 2-click red confirmation on `Restart` / `Shut down`.
- **Phase 3A (Shipped @ `3fd333f` — In-Place Wi-Fi & Sound Pages, Liquid Music Wave, Hardware `Fn` OSD & Unified Attached Default):** `1.25 MiB` binary, `502/502` tests passing, `< 10 MB` Working Set 5 s after anything is closed, `0 ms` idle CPU.
  - **In-Place `← Wi-Fi` & `← Sound` Pages:** `Wi-Fi >` and `Volume >` turn the Control Center into a page of the same size: nearby networks with 1-click Connect / Disconnect, and the output devices with a volume slider and mute button for each app. `Backspace` goes back, `Escape` closes.
  - **Calm `Attached` Dock (Default) & Opt-In Liquid Music Wave (`dock_audio_wave`):** Unified single dock pill by default (`control_pill_style = "attached"`), synced live preview, zero right-side wobble during hover. A thin wave of white light follows the music along the bottom rim at `30 FPS`, and rests at `0%` CPU and GPU in silence, while muted, on a hidden dock and on Battery Saver.
  - **Hardware `Fn` OSD (`show_hardware_osd`):** A small glass pill above the dock for Volume, Microphone Mute, Brightness, Wi-Fi and Bluetooth.
- **Phase 3A+ (Shipped @ `3ae1a66` — Shell & Connectivity Polish):** `1.39 MiB` binary, `616/616` tests passing, `< 5 MB` Working Set 6 s after anything is closed, `0 ms` idle CPU.
  - **Wi-Fi Password In Place & `← Bluetooth` Page:** A new WPA2/WPA3-Personal network opens a password field in its own row (`•`, vector eye, `Enter` / `Escape` / `Ctrl+V`). The password goes only to Windows, which stores it encrypted, and is overwritten in memory right away. `Bluetooth >` lists the paired devices with their kind, state and battery, and connects or disconnects audio devices with one click.
  - **Deeper Launcher Search:** `132` settings and tools of Windows (`Mobile hotspot`, `Cast`, `Device Manager`, `Environment Variables`, …) with synonyms, packaged apps of PC makers also by the name of the maker, and local files and folders. `Restart` and `Shut down` ask for a second press.
  - **One Volume Pill:** Windows' own volume and brightness pop-up is transparent and hidden while the pill of `rust-dock` is there.
  - **Opt-In Windows Key (`intercept_win_key`, off by default):** `Win`, `Win+S`, `Win+X`, `Win+P` and `Win+A` open the glass windows of `rust-dock`.
- **Phase 3B (Shipped @ `ce651d4` — Battery, Adaptive Contrast, Open With & Clipboard):** `1.53 MiB` binary, `742/742` tests passing, `< 3 MB` Working Set 6 s after anything is closed, `0 ms` idle CPU.
  - **Battery on the Dock & `← Battery & Power` Page:** Vector battery with a bolt while plugged in, a leaf for Energy Saver, amber at `<= 20%` and red at `<= 10%`, on request with its percentage. A click opens the page with the time that is left, Energy Saver, the memory and the power mode of Windows.
  - **1-Click `Energy Saver`:** A tile in the Control Center that follows Windows in both directions.
  - **Three Clocks for the Calendar (`calendar_clock_style`):** `Clean`, `Pixel Matrix` (`5 × 7` dots) and `Flip Glass` (split cards), changed in the Settings or with the small button of the calendar.
  - **Adaptive Contrast (`adaptive_auto_contrast`):** Dark ink above white windows and light ink above dark ones, for the dock and for everything that opens above it. It looks only after something has changed.
  - **Open With:** Files dropped on an app of the dock open there, also several at once and with packaged apps.
  - **Glass Clipboard History (`Alt+V`, optionally `Win+V`) & `Pick color`:** The last `25` texts with pins, only in memory. A glass loupe picks the color of any pixel as `#RRGGBB`, from the clipboard history or from the launcher.
- **Phase 3C (Shipped @ `6cc9c63` — Seamless Liquid-Top Wave, Direct Dockbar Clock & Offline Clipboard/Emoji Hub):** `1.67 MiB` binary, `821/821` tests passing, `< 2 MB` Working Set 6 s after anything is closed (about `9 MB` for some seconds whenever the clock goes on), `0 ms` idle CPU.
  - **Liquid Music Wave on the Upper Edge:** The frosted glass of the dock itself melts at its upper edge and moves with the loudness of the music, its drums and the volume of Windows. One body of glass with one rim, one wave over all pills in `Attached` and `Detached`, always behind icons and names, and open for every click. About `6 %` of the GPU with music (in `dwm.exe`, which blurs the glass), nothing `1.75 s` after it.
  - **The Clock of the Calendar on the Dock:** `Clean`, `Pixel Matrix` or `Flip Glass`, with or without the date, in a room that never changes its width.
  - **Clipboard & Input Hub (`Alt+V`, optionally `Win+V`):** `Clipboard` with texts and pictures, `Emoji` in the 3D look of Windows 11, `Kaomoji` and `Symbols`, with search, sections and what was used last. One click pastes. `GIF ↗` hands over to Windows.
- **Phase 3D (Shipped @ `22ea045` — True PWA Identity, Split-Pane Launcher, Persistent Pinned Clips & Safe `End task`):** `1.80 MiB` binary, `931/931` tests passing, `< 1 MB` Working Set 6 s after the launcher or the clipboard is closed, `0 ms` idle CPU.
  - **Web Apps Are Apps:** TikTok from the Microsoft Store and the web apps of Brave, Chrome and Edge have their own icon, name and pin on the dock, and start in their own window instead of their browser.
  - **Full Menu for Every App:** `New window`, `Pin to dock`, `Run as administrator`, `Open file location`, `Close window` and a red two-click `End task` that also ends what runs in the background, but never Windows itself or the browser behind a web app.
  - **Quick Hands:** Middle click for another window, wheel for the volume, middle click to mute, and up to three dots for the windows of an app.
  - **Launcher in Two Columns:** Tabs for apps, settings and files, a best match, groups, and a card with everything that can be done with the result. A right click opens the same as a menu, also on the grid of apps.
  - **Clipboard That Remembers:** Copy, pin and delete on every row, a search, notes with `+`, and pins that are still there after a restart, pictures included (lossless PNG, written by Windows).
- **Phase 4 (Planned — Glass `Alt+Tab`, `Win+Tab` Mission Control & Liquid-Glass Genie Minimize/Restore):** Live `DwmRegisterThumbnail` Clear Liquid Glass `Alt+Tab` switcher and `Win+Tab` Mission Control with type-to-filter, GPU-accelerated Liquid-Glass Genie minimize/restore animation flowing into and out of dock icons (with crash-safe `SPI_SETANIMATION` watchdog guard), instant `< 200 ms` exit, and Windows DPAPI encryption for pinned clipboard notes.
