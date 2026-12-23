# AI Agent Operating Manual (`AGENTS.md`) — `rust-dock`

Use this file as the primary briefing when handing `D:\rust-dock` to any AI coding agent (Claude Code, Codex, Antigravity, Cursor, Gemini CLI, etc.).

---

## 1. Mission & Context

You are building **`rust-dock`**, a pure-native **Windows 11 Glassmorphism Dockbar & macOS-inspired Shell Companion** in **Rust** (`windows-rs` + Win32 + `Windows.UI.Composition` backdrop effects + Direct2D/DirectWrite + `taffy`).

Read these project specs **before writing any code**:
1. `PRD.md` — Product scope, Nusa coexistence contract, Phase 1–3 requirements, acceptance criteria.
2. `ARCHITECTURE.md` — Native glassmorphism composition stack & **mandatory Win32 safety rules**.
3. `DESIGN_SYSTEM.md` — Exact Anti-AI-Slop glassmorphism tokens, proportions, and banned patterns.
4. `IMPLEMENTATION_PLAN.md` — Ordered TDD tasks (Phase 1 Tasks 1–8 first; do not jump to Phase 2 until Phase 1 passes live verification).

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

1. **Coexist with Nusa (`nusa.exe`):**
   - NEVER build a top-center notch or File Shelf.
   - Top-center (`center ± 290 DIP`) belongs to `nusa.exe`. Phase 2's Menu Bar MUST use split Left/Right wings.
   - Exclude `nusa.exe` from dock running-window lists and fullscreen detection.
2. **Zero WebView2 / Chromium / Electron:**
   - Pure native Rust + Windows SDK only. Idle Working Set MUST stay `< 30 MB` (use throttled `SetProcessWorkingSetSize(-1, -1)` after idle settle to release cold Intel `igc64.dll` pages), idle CPU `0.0%`, zero child browser processes.
3. **Never Repeat Known Win32 Bugs (See `ARCHITECTURE.md` Section 2):**
   - Never rely on `WM_NCHITTEST` `HTTRANSPARENT` for cross-process click-through — use tight `SetWindowRgn` (`CreateRectRgn`, freeing `HRGN` ONLY on `0` return).
   - Never install permanent `WH_MOUSE_LL` / `WH_KEYBOARD_LL` hooks — use bottom edge-peek region (2px at the screen edge) + popover-only `RIDEV_INPUTSINK` Raw Input + `RegisterHotKey`.
   - Never reject Chromium/Brave `F11` fullscreen via early `IsZoomed && WS_CAPTION` return — always check `DWMWA_EXTENDED_FRAME_BOUNDS` against `rcMonitor` and `rcWork` first!
   - Never hide `Shell_TrayWnd` without spawning the `--taskbar-watchdog <parent_pid>` process first.
   - Never hold `&mut [u8]` slices across Win32 `DrawIconEx` GDI calls (`noalias` UB).
   - Always use `D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE` on transparent composition surfaces.
   - Always intercept `WM_CLOSE` (return `LRESULT(0)`, emit `Exit`) and guard `GWLP_USERDATA` with `try_state()` + `IsWindow` so `Drop` is the sole owner of `DestroyWindow`.
   - Always enforce LIFO drop order (workers drop BEFORE `DropTarget`, `TrayIcon`, `Renderer`, `OverlayWindow`, `OleUninitialize`).
   - Always filter `DWMWA_CLOAKED == 0` when enumerating running Windows 11 apps.
   - Always use `cargo test` with a test-only `Mutex<()>` around concurrent live D3D11/Composition tests so parallel `cargo test` never flakes.
4. **Strict Anti-AI-Slop Visual Craft:**
   - Follow `DESIGN_SYSTEM.md` verbatim. Zero neon gradients, zero glowing outer halos, zero rainbow bars, zero Unicode emoji in UI chrome.
   - Capture and visually inspect cropped desktop screenshots before claiming any UI milestone done.

---

## 4. Workflow, Git Policy & Quality Gates

- **STRICT GIT & HANDOFF POLICY (External Agents):**
  - **DO NOT run `git commit`, `git push`, `git merge`, `git rebase`, or any `gh` CLI commands.**
  - **DO NOT modify branch `main` or remote settings.**
  - If currently on `main`, create and switch to a local feature branch first (e.g., `git checkout -b feat/phase1-glass-dock`), then leave all completed and verified changes **uncommitted in the working tree** on that feature branch.
  - The lead reviewer agent will independently audit the diff, verify tests/screenshots, create commits, and push to GitHub.
- Follow TDD: write failing unit tests for pure logic (`config`, `dock_store`, `animation`, `dock_state`, `dock_layout`, `fullscreen`, `win_tracker` filters) before implementing.
- Before handing off, ALL four checks MUST pass with exit code `0`:
  ```powershell
  cargo fmt --check
  cargo test
  cargo clippy --all-targets -- -D warnings
  cargo build --release
  ```
- Include in your handoff summary: branch name, `git status --short` file list, completed task numbers, verbatim `cargo test`/`clippy`/`build --release` results (with binary size), live runtime measurements (`WorkingSet64`, `Working Set - Private`, 5s idle CPU delta, screenshot paths when UI/Task 8 is reached), and any edge cases or open questions for the lead reviewer.

---

## 5. Recommended First Prompt When Handing to Another AI Agent

> "Read `AGENTS.md`, `PRD.md`, `ARCHITECTURE.md`, `DESIGN_SYSTEM.md`, and `IMPLEMENTATION_PLAN.md` in `D:\rust-dock`. Create branch `feat/phase1-glass-dock` and execute Phase 1 Tasks 1 through 8 sequentially using TDD, respecting every Win32 safety rule and Anti-AI-Slop visual constraint. Run `cargo fmt --check`, `cargo test`, `cargo clippy --all-targets -- -D warnings`, and `cargo build --release` (plus live verification & screenshots if Task 8 is reached). Do NOT run `git commit` or `git push` — leave your verified changes uncommitted on the feature branch and return a concise handoff summary for the lead reviewer."
