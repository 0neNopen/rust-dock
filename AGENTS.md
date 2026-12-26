# AI Agent Operating Manual (`AGENTS.md`) — `rust-dock`

Use this file as the primary briefing when handing `D:\rust-dock` to any AI coding agent (Claude Code, Codex, Antigravity, Cursor, Gemini CLI, etc.).

---

## 1. Mission & Context

You are building **`rust-dock`**, a pure-native **Windows 11 Clear Liquid Glass Dockbar & Unified Center-Axis Shell Replacement** in **Rust** (`windows-rs` + Win32 + `Windows.UI.Composition` `CreateBackdropBrush` + Direct2D/DirectWrite + `taffy`).

**Phase 1 (`f82382f`), Phase 2A (`b51c555`), Phase 2B (`46d4b7b`), Phase 3A (`3fd333f`), Phase 3A+ (`3ae1a66`), Phase 3B (`ce651d4`), Phase 3C (`6cc9c63`), Phase 3D (`22ea045`), and Phase 4 (Tasks 27–30, `1022/1022` tests, `1.90 MiB` binary) are complete and shipped on `main`**: Glass `Alt+Tab` Live Switcher, Glass `Win+Tab` Window Overview / Mission Control, Liquid-Glass Minimize & Restore ("Genie / Suck-In") Animation with crash-safe `SPI_SETANIMATION` watchdog guard, instant shutdown, and native Windows DPAPI encryption for pinned clipboard texts, notes, and pictures — **zero Windhawk, zero WebView2, 100% offline**. Future optional work is **Task 31**.

Read these project specs **before writing any code**:
1. `PRD.md` — Product scope, Center-Axis Nusa coexistence contract, Phase 2 requirements, acceptance criteria.
2. `ARCHITECTURE.md` — Native Clear Liquid Glass composition stack, multi-pane/lazy GPU architecture, & **mandatory Win32 safety rules**.
3. `DESIGN_SYSTEM.md` — Exact Anti-AI-Slop Clear Liquid Glass tokens, modular Control Center pills, adaptive text contrast, and banned patterns.
4. `IMPLEMENTATION_PLAN.md` — Ordered TDD tasks (Phase 2: Tasks 9–13).

---

## 2. Target Machine & Environment

- **OS:** Windows 11 Home Single Language (26H2 x86_64), 1920×1200 (16:10), `PerMonitorV2` DPI.
- **Hardware:** Acer Aspire A514-56P, Intel Core i5-1335U, Intel Iris Xe integrated GPU, **8 GB RAM** (tight budget — user also runs **Nusa** at ~18 MB RAM).
- **Toolchain:** Rust stable (`x86_64-pc-windows-msvc`), MSVC Build Tools 2022, and Windows 11 SDK (`10.0.26100.0`) are already installed.
  - On PowerShell sessions where Cargo is not yet on `PATH`, prepend:
    ```powershell
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
    ```
  - Note: Default shell on this host is Windows PowerShell 5.1 (do not use `&&`; use `;` and check `$LASTEXITCODE`).

---

## 3. Non-Negotiable Engineering Guardrails

1. **Coexist with Nusa (`nusa.exe`) — No Top Notch, No Top Menu Bar:**
   - NEVER build a top-center notch, File Shelf, or Top Menu Bar.
   - Top-center (`y = 0..240 DIP`) belongs exclusively to `nusa.exe`. Every popover (Previews, Control Center, Calendar, Project, Clipboard, App Launcher, `Alt+Tab`, Window Overview) MUST clamp strictly to `y >= 240 DIP` (only the temporary click-through Eyedropper loupe follows the cursor freely while picking a color, and a window that flows into its icon begins where it was, but always below the windows of Nusa).
   - Exclude `nusa.exe` from dock running-window lists and fullscreen detection.
2. **Zero WebView2 / Chromium / Electron / Windhawk:**
   - Pure native Rust + Windows SDK only — **including the Phase 2C Visual Settings GUI**.
   - Idle Working Set MUST stay `< 30 MB` (use throttled `SetProcessWorkingSetSize(-1, -1)` after idle settle and after closing popovers/Settings), idle CPU `0.0%`, zero child browser processes.
   - Popovers (`Preview`, `ControlCenter`, `Calendar`, `Project`, `Clipboard`, `Launcher`, `Switcher`, `Overview`, `HudOsd`), `Eyedropper` and `GenieWindow` MUST drop GPU surfaces on close (`0 MB` idle GPU). Settings GUI MUST call `DestroyWindow` and drop all state on close (`0 MB` idle RAM).
3. **Never Repeat Known Win32 Bugs (See `ARCHITECTURE.md` Section 2):**
   - Never rely on `WM_NCHITTEST` `HTTRANSPARENT` for cross-process click-through — use tight `SetWindowRgn` (`CreateRectRgn`, freeing `HRGN` ONLY on `0` return, never passing null/invalid `HRGN`).
   - Never install `WH_MOUSE_LL` or global keyboard Raw Input. Never install `WH_KEYBOARD_LL` by default — ONLY when the user explicitly opts into `intercept_win_key = true` or `replace_alt_tab = true`, running on one dedicated non-blocking hook thread for both (`platform/win_key.rs`, the only file that may set a hook) that inspects strictly `Win` chords (`Win`, `Win+S/X/P/A/V/Tab`) and `Alt+Tab` (with the keys of the switcher while that is open), never records typed text, and unhooks immediately on disable/exit/fullscreen. Otherwise use bottom edge-peek region + popover-only mouse `RIDEV_INPUTSINK` + `RegisterHotKey` (`Alt+Space`, `Alt+X`, `Alt+P`, `Alt+V`, ``Alt+` ``).
   - Never block the UI thread on WinRT `IAsyncOperation` or WMI brightness calls — run on a worker thread with bounded timeouts and cancellation on stop.
   - Never reject Chromium/Brave `F11` fullscreen via early `IsZoomed && WS_CAPTION` return — always check `DWMWA_EXTENDED_FRAME_BOUNDS` against `rcMonitor` and `rcWork` first.
   - Never hide `Shell_TrayWnd` or change `iMinAnimate` without spawning the detached `--taskbar-watchdog` trampoline process first (`platform/watchdog.rs`). Both belong to the user: after every live test, look whether they are as before.
   - Never let the user see a window go before its picture is on the screen (`ui/genie_window.rs`). `EVENT_SYSTEM_MINIMIZESTART` arrives when the window is gone already, so a picture that comes after it must not show the whole window again.
   - Never destroy a window that the glass of the dock has just blurred. Let it draw some empty frames first, or its last picture stays on the glass.
   - Never judge glass or an animation by a copy with `BitBlt`. It shows our glass as it was. Film the display with Desktop Duplication.
   - Never hold `&mut [u8]` slices across Win32 `DrawIconEx` GDI calls (`noalias` UB).
   - Always use `D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE` on transparent composition surfaces.
   - Always intercept `WM_CLOSE` on overlay windows (return `LRESULT(0)`, emit `Exit`) and guard `GWLP_USERDATA` with `try_state()` + `IsWindow` so `Drop` is the sole owner of `DestroyWindow`.
   - Always enforce LIFO drop order (workers drop BEFORE COM/UI objects, `Renderer`, `OverlayWindow`, `TaskbarGuard`, `OleUninitialize`).
   - Always filter `DWMWA_CLOAKED == 0` when enumerating running Windows 11 apps.
   - Never draw outside of the region of a window: Windows shows nothing there, also nothing of its composition. What has to rise above the pills without taking clicks (the glass while music bends it) needs a click-through window of its own, below that of the dock.
   - Never put two panes of blurred glass side by side where they should look like one. Each blurs up to its own border, and above text there is a fold where they touch. Use one pane with a curved clip (`ui/glass_shape.rs`).
   - Never call `OpenClipboard(NULL)`: Windows then lets in every other program that does the same, and the copy that is being read gets lost. Open it with a window of the calling thread (`clipboard::Reader`), and check all four private marks before anything is read, for texts and pictures.
   - Never draw a page of color emoji with `DrawText` on the UI thread (`8–25 ms` for each new one). Use the pictures of `ui/emoji.rs`.
   - Never take the program of a window for its app. TikTok is a window of `msedge.exe`, and only the AppUserModelID of the window says so. Ask `core/app_identity.rs`, and never let the pin of a browser take the window of a web app.
   - Never end a process in any other way than through `core/end_task.rs`, which is asked again right before each one (`is_wanted`). Never end `explorer.exe`, `ApplicationFrameHost.exe` or the browser behind a web app, and never try `End task` on the apps of the user: start a test program of your own.
   - Never write anything of the clipboard to the disk or into the log unless the user has pinned it, and then only sealed (`platform/sealed.rs`), and delete it at once when the pin is gone, before anything else is written (`platform/clipboard_store.rs`). Tests use a folder of their own, never `%APPDATA%\rust-dock`.
   - Always serialize live D3D11/Composition tests via `live_test_lock()` so parallel `cargo test` never flakes.
4. **Strict Anti-AI-Slop Visual Craft:**
   - Follow `DESIGN_SYSTEM.md` verbatim. Default theme MUST remain neutral Clear Liquid Glass (no default neon gradients, no colored outer drop shadows, no Unicode emoji in UI chrome — use `src/ui/icons_vec.rs`).
   - Capture and visually inspect cropped desktop screenshots (white, dark, colorful backgrounds + Nusa) before claiming any UI milestone done.

---

## 4. Workflow, Git Policy & Quality Gates

- **STRICT GIT & HANDOFF POLICY (External Agents):**
  - **DO NOT run `git commit`, `git push`, `git merge`, `git rebase`, or any `gh` CLI commands.**
  - **DO NOT modify branch `main` or remote settings.**
  - If currently on `main`, create and switch to a local feature branch first (e.g., `git checkout -b feat/phase2-unified-glass`), then leave all completed and verified changes **uncommitted in the working tree** on that feature branch.
  - The lead reviewer agent will independently audit the diff, verify tests/screenshots, create commits, and push to GitHub.
- Follow TDD: write failing unit tests for pure logic before implementing.
- Before handing off, ALL four checks MUST pass with exit code `0`:
  ```powershell
  cargo fmt --check
  cargo test
  cargo clippy --all-targets -- -D warnings
  cargo build --release
  ```
- Include in your handoff summary: branch name, `git status --short` file list, completed task numbers, verbatim `cargo test`/`clippy`/`build --release` results (with binary size), live runtime measurements (`WorkingSet64`, `Working Set - Private`, 5s idle CPU delta, screenshot paths), and any edge cases or open questions for the lead reviewer.

---

## 5. Recommended Prompt When Handing a Future Wave to Another AI Agent

> "Read `AGENTS.md`, `PRD.md`, `ARCHITECTURE.md`, `DESIGN_SYSTEM.md`, and `IMPLEMENTATION_PLAN.md` in `D:\rust-dock`. Create a local feature branch from `main` and implement the requested tasks sequentially using TDD, respecting every Win32 safety rule, zero-idle-overhead lifecycle, Nusa `y >= 240 DIP` coexistence rule, and Anti-AI-Slop Clear Liquid Glass constraint. Run `cargo fmt --check`, `cargo test`, `cargo clippy --all-targets -- -D warnings`, and `cargo build --release` (plus live verification & screenshots). Do NOT run `git commit` or `git push` — leave your verified changes uncommitted on the feature branch and return a concise handoff summary for the lead reviewer."
