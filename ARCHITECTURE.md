# System Architecture — `rust-dock`

**Target Stack (Phase 1):** Rust (stable `x86_64-pc-windows-msvc`), `windows` (`0.62`), `windows-core` (`0.62`), `windows-numerics` (`0.3`, vector types of the Composition API), `taffy` (`0.7`), `serde` + `serde_json` + `toml` (`0.8`), `tracing` + `tracing-subscriber`; `tempfile` for tests.

*`windows-future` is not a dependency yet. It joins in Phase 2/3 together with the first WinRT async call.*

---

## 1. Core Architectural Choice: Pure Native Windows Composition (Zero WebView2)

To sustain `< 30 MB` idle RAM alongside `nusa.exe` (~18 MB) on an 8 GB Intel Iris Xe laptop while achieving **clear frosted glass**, `rust-dock` lets `dwm.exe` blur the live desktop and draws only the foreground itself:

```text
┌─────────────────────────────────────────────────────────────────────────┐
│ Overlay window (dock or popover): one Windows.UI.Composition tree       │
│                                                                         │
│   3. Foreground   D3D11 + DXGI flip-sequential swap chain (BGRA8,       │
│                   premultiplied), Direct2D / DirectWrite (grayscale     │
│                   AA): sheen, rim, icons, text, dots, separator         │
│   2. Tint         one CompositionColorBrush (`glass_opacity`, may be 0) │
│   1. Backdrop     CreateBackdropBrush -> Gaussian blur (3.5 DIP) ->     │
│                   saturation (1.25)                                     │
│                                                                         │
│   1 and 2 are clipped to a CompositionRoundedRectangleGeometry          │
├─────────────────────────────────────────────────────────────────────────┤
│ Shadow window: click-through, a neutral DropShadow around a rounded     │
│ hole, so that the glass never darkens in its own shadow                 │
├─────────────────────────────────────────────────────────────────────────┤
│ Desktop and app windows, composed by dwm.exe                            │
└─────────────────────────────────────────────────────────────────────────┘
```

### Why This Beats Both WebView2 and DXGI Screen-Capture Shaders
1. **True Live Glass at 0% Idle GPU:** DWM composites every window beneath the dock anyway. The effect graph (`ui/glass_effect.rs`) runs inside `dwm.exe`, and only when something behind the glass changed. There is no capture loop and no frame stutter when videos play behind the dock.
2. **Smooth Specular Rim & Crisp Icons:** Direct2D draws icons, running dots, the two-part glass edge and tooltips onto the foreground swap chain strictly on dirty state or active spring animation (`Present(1, 0)`).
3. **Why Not Window-Level `DWMSBT_TRANSIENTWINDOW`?** It fills the *entire* rectangular HWND, which breaks when icons magnify upward above the pill. A `SpriteVisual` clipped to the animated pill lets **magnified icons rise ABOVE the top edge of the glass** while the blur stays strictly inside the pill.

### Why `CreateBackdropBrush` and Not `CreateHostBackdropBrush`
Clear glass needs a backdrop that still contains the text behind it. DWM hands out its host backdrop *already blurred*. Measured on Windows 11 build 26300 behind a black/white edge:

| Source | Extra blur (σ) | Total blur (σ) | 13 pt text behind it |
| :--- | :--- | :--- | :--- |
| `CreateHostBackdropBrush` | none | above `20 px` | gone, one flat color |
| `CreateHostBackdropBrush` | `1` to `8 px` | above `20 px` | gone; the extra blur changes nothing |
| `ACCENT_ENABLE_BLURBEHIND` (undocumented) | none | above `20 px` | gone |
| **`CreateBackdropBrush`** | **`3.5 px`** | **`3.5 px`** | **soft, recognizable silhouettes** |

No API lowers the blur of the host backdrop. `CreateBackdropBrush` delivers the pixels below the visual unchanged. An overlay window is empty there, so these are the windows further down. It needs no `DWMWA_USE_HOSTBACKDROPBRUSH`, which therefore cannot fail at startup either.

- **DPI:** the deviation is `BACKDROP_BLUR * dpi_scale`. A brush is made per surface whenever its DPI changes.
- **Fallback:** a pane is opaque (tint alpha `0.96`, backdrop hidden) while no effect brush exists, when "Transparency effects" is off (`EnableTransparency = 0`), and in a remote session (`SM_REMOTESESSION`). A clear pane without blur must never appear, whatever `glass_opacity` says.
- **Known limit of DWM, for every kind of backdrop brush:** a window that erases and repaints itself with plain GDI inside one frame can leave an outdated picture behind the glass until it paints again (7 of 40 repaints of such a test window, 0 of 45 with double buffering).

---

## 2. Hard-Won Win32 & Rust Invariants (Mandatory Rules)

Every rule below was validated empirically on Windows 11 26H2 (`windows-rs 0.62`, Intel Iris Xe) and MUST be enforced across all modules:

### Rule 1: Cross-Process Hit-Testing & Outside-Click Dismissal
- **NEVER rely on `WM_NCHITTEST` returning `HTTRANSPARENT` for cross-process click-through.** In Win32, `HTTRANSPARENT` only bubbles to *same-thread* windows.
- Use a fixed max-bounds `WS_POPUP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP` HWND (preventing swapchain resize flicker) and dynamically sync the kernel hit-test mask via **`SetWindowRgn(hwnd, CreateRectRgn(...), false)`** tightly enclosing the active dock/popover bounds.
  - Remember GDI ownership: Windows owns `HRGN` when `SetWindowRgn` returns non-zero; call `DeleteObject(hrgn)` ONLY when `SetWindowRgn` returns `0`.
  - Never pass a null `HRGN` that comes from a failed `CreateRectRgn`: it removes the region, and the whole canvas swallows clicks.
- **The shadow** reaches beyond the region of its pane, so it lives in its own window (`ui/shadow.rs`) with `WS_EX_LAYERED | WS_EX_TRANSPARENT`, which passes clicks through across processes. It ends at the top of an always-visible taskbar, and it is hidden together with its pane or whenever it cannot be drawn.
- **Z-order from top to bottom:** open popover, dock, shadows of both. `App::raise` restores it on every foreground change, also while the dock is hidden.
- **Edge strip of a hidden dock:** 2 physical pixels at the edge of the screen, where the pointer stops. Above an always-visible taskbar the pointer only passes by, so the strip fills the gap below the dock there (`10 DIP`). At 1000 px/s, a 125 Hz mouse meets 2 px in one of four movements and 10 px in all of them.
- For dismissing popovers (live window preview / Control Center / Spotlight) on outside click under `WS_EX_NOACTIVATE` (which never receives `WM_KILLFOCUS`): register **Win32 Raw Input (`RIDEV_INPUTSINK`)** for mouse button down **strictly while a popover is open**, and unregister (`RIDEV_REMOVE`) immediately on close. **NEVER install `WH_MOUSE_LL` or `WH_KEYBOARD_LL`.**

### Rule 2: Bulletproof Primary-Monitor Fullscreen Detection (Chromium/Brave Safe!)
- **NEVER return `false` early on `IsZoomed(fg) && WS_CAPTION` before checking monitor coverage!** Chromium/Brave/Edge/Electron frequently retain `WS_CAPTION` and `IsZoomed` even during `F11` / YouTube fullscreen.
- Correct algorithm in `platform/fullscreen.rs`:
  1. Classify the foreground window first. The desktop (`Progman`, `WorkerW`) covers nothing. Own HWNDs, `nusa.exe`, the taskbars and shell overlays (Start, Search, Alt+Tab, Task View, flyouts: `SHELL_CLASSES`) only come and go above the real foreground window, so the previous verdict stays valid. Invisible and iconic windows cover nothing.
  2. Confirm `MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) == primary_mon`.
  3. Query `DWMWA_EXTENDED_FRAME_BOUNDS` (`dwm_rect`), `GetWindowRect` (`win_rect`), `mi.rcMonitor`, and `mi.rcWork`.
  4. **If taskbar is visible (`rcWork` is smaller than `rcMonitor` by `>= 8px`):** if `dwm_rect` covers full `rcMonitor`, it is **unambiguously fullscreen** (even if `IsZoomed` + `WS_CAPTION` are set!) → return `true`.
  5. **If taskbar is auto-hidden (`rcWork ≈ rcMonitor`):** distinguish normal maximized apps from true fullscreen using `win_rect` overhang: a normal maximized window with `IsZoomed && WS_CAPTION` has negative sizing border overhang (`win_rect.left < rcMonitor.left && win_rect.top < rcMonitor.top`, typically `-8px`), whereas true `F11`/borderless fullscreen sits flush (`win_rect.left >= rcMonitor.left && win_rect.top >= rcMonitor.top`) or lacks `WS_CAPTION`.
  6. Use `SHQueryUserNotificationState() == QUNS_RUNNING_D3D_FULL_SCREEN` only as an additional signal for non-captioned/borderless windows on the primary monitor.

### Rule 3: Crash-Safe Windows Taskbar Hiding (`Shell_TrayWnd` Watchdog)
- Default `hide_windows_taskbar = false` (works cleanly with Windows' native "Automatically hide the taskbar").
- When `hide_windows_taskbar = true`:
  - Never hide `Shell_TrayWnd` unless a **recovery guard** is active!
  - `rust-dock.exe` copies itself to `%APPDATA%\rust-dock\rust-dock-watchdog.exe` (only when the copy is outdated) and starts it as a short-lived **trampoline** (`--taskbar-watchdog-spawn <dock_pid>`). The trampoline starts the real watchdog (`--taskbar-watchdog <dock_pid>`) and exits. The watchdog is then nobody's child and has another image name, so "End process tree", `taskkill /T` and `Stop-Process -Name rust-dock` do not reach it.
  - Handshake through two named events: the watchdog opens the dock process (`OpenProcess(SYNCHRONIZE)`), signals `Ready`, and only then is the taskbar hidden. It waits with `WaitForMultipleObjects` for `Stop` or the end of the dock.
  - The instant the dock ends for *any* other reason (crash, `panic = "abort"`, forced kill), the watchdog shows `Shell_TrayWnd` and exits.
  - On a clean exit, `TaskbarGuard::drop` shows the taskbar, signals `Stop` and waits up to 500 ms for the watchdog, so that its file is free for the next start or build.
  - Also restore `Shell_TrayWnd` first thing in `Drop`, in the panic hook, and on `WM_QUERYENDSESSION` / `WM_ENDSESSION`. When the user cancels that shutdown, the dock hides the taskbar again *and records it*, or a later exit would leave it hidden.
  - Explorer shows the taskbar again now and then. The dock hides it again (`EVENT_OBJECT_SHOW`), but not while Start, the tray or a flyout has the focus. In that case it waits for the next app window.

### Rule 4: Accurate Windows 11 Running Window Tracking (`SetWinEventHook` + `DWMWA_CLOAKED`)
- Enumerate real taskbar-eligible windows with `EnumWindows` using the exact Alt+Tab / Taskbar shell criteria:
  - `IsWindowVisible(hwnd) == true`
  - `GetWindow(hwnd, GW_OWNER)` is null (no owned dialogs)
  - `(ex_style & WS_EX_TOOLWINDOW) == 0` (unless `WS_EX_APPWINDOW` is set)
  - **`DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED) == 0`** (CRITICAL on Windows 11 — filters out suspended UWP apps like Settings, Calculator, Photos, and windows on other Virtual Desktops!)
  - Exclude `nusa.exe`, `rust-dock.exe`, and `ApplicationFrameWindow` instances whose core child is cloaked.
- Subscribe to `SetWinEventHook` (`EVENT_OBJECT_CREATE`, `EVENT_OBJECT_DESTROY`, `EVENT_OBJECT_SHOW`, `EVENT_OBJECT_HIDE`, `EVENT_OBJECT_CLOAKED`, `EVENT_OBJECT_UNCLOAKED`, `EVENT_OBJECT_NAMECHANGE`, `EVENT_SYSTEM_FOREGROUND`, `EVENT_SYSTEM_MINIMIZESTART`, `EVENT_SYSTEM_MINIMIZEEND`, `EVENT_SYSTEM_MOVESIZEEND`) with `WINEVENT_OUTOFCONTEXT` on the UI message loop — zero polling required for window lists or active window focus!
- Maximizing, snapping and `F11` raise none of these. Subscribe to `EVENT_OBJECT_LOCATIONCHANGE` as well, but only for the thread of the current foreground window (`WinEventHooks::follow_foreground`). System-wide, it fires for every cursor movement.
- Group windows into dock items by normalized executable path (or UWP AUMID via `SHGetPropertyStoreForWindow` / `PKEY_AppUserModel_ID`). Read the AUMID of a window on every enumeration, because apps may set it long after the window appeared.

### Rule 5: Strict LIFO Teardown, `WM_CLOSE` Safety & Idle Working-Set Trim
- **LIFO order in `main.rs`:** the locals of `main` drop in reverse order: the app first, `_ole_guard` (`OleUninitialize`) next, `_instance_guard` (`Local\RustDockSingleInstance`) last. The fields of `App` drop in declaration order:
  1. `icon_worker` (joins its thread), `hooks` (`UnhookWinEvent`), `_drop_target` (`RevokeDragDrop`), `tray`, `outside_clicks` (Raw Input)
  2. `surface`, `shadow`, `renderer` (Composition + Direct3D 11 + Direct2D)
  3. `popover`, `window` (`DestroyWindow`)
  4. `taskbar_guard`
  - `App::drop` runs before all of them. It shows the taskbar at once and closes the popover, whose GPU surface must go before the renderer.
  - This order guarantees that workers join and COM targets release BEFORE `DestroyWindow` and `OleUninitialize`.
- **`WM_CLOSE` safety:** Intercept `WM_CLOSE` in `WndProc`, emit `AppEvent::Exit`, return `LRESULT(0)` without calling `DefWindowProcW`, and guard `GWLP_USERDATA` access via `try_state()` + `IsWindow`.
- **Idle Working-Set Trim:** On Intel Iris Xe (`igc64.dll` ~69 MB cold init), call `SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX)` 3 s after the last frame (at most every 30 s) to return those cold pages.
- **Direct2D & GDI Safety:**
  - Always set `D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE` on transparent premultiplied composition surfaces (never ClearType).
  - Never hold `&mut [u8]` across `DrawIconEx` GDI calls (`std::ptr::write_bytes` before, `GdiFlush()`, then scoped `std::slice::from_raw_parts` after).
  - Enforce a strict total byte budget (`<= 8 MiB`) and max dimension cap (`<= 512px`) on GPU/CPU bitmap caches; explicitly evict superseded dynamic bitmaps.
  - *(Phase 2/3)* Bound all WinRT `IAsyncOperation` waits with `AsyncOperationCompletedHandler` + `Condvar::wait_timeout` + `op.Cancel()` on stop.

---

## 3. Target Directory & Module Layout

```text
D:\rust-dock\
├── Cargo.toml
├── README.md
├── PRD.md
├── ARCHITECTURE.md
├── DESIGN_SYSTEM.md
├── IMPLEMENTATION_PLAN.md
├── AGENTS.md
├── tests/
│   └── watchdog.rs                 # Runs the real executable as trampoline + watchdog
└── src/
    ├── lib.rs                      # Exports testable modules
    ├── main.rs                     # Entrypoint, watchdog modes, LIFO wiring, GetMessageW loop
    ├── config.rs                   # %APPDATA%\rust-dock\config.toml (non-destructive fallback)
    ├── dock_store.rs               # %APPDATA%\rust-dock\dock.json (atomic pinned apps store)
    ├── core/
    │   ├── mod.rs
    │   ├── geometry.rs             # RectF (DIPs) and RectPx (pixels), the only place that converts them
    │   ├── events.rs               # Unified AppEvent & UiAction contracts
    │   ├── animation.rs            # Spring1D critically damped springs + magnification wave math
    │   ├── dock_state.rs           # Pinned + running window reconciliation, hover, auto-hide, popover state
    │   └── (Phase 2) shell_state.rs # State slices (menubar, control center, spotlight, airpods)
    ├── ui/
    │   ├── mod.rs
    │   ├── theme.rs                # Anti-AI-Slop glassmorphism palette & DIP tokens
    │   ├── dock_layout.rs          # taffy Flexbox row + magnification layout, regions & hit-testing
    │   ├── glass_effect.rs         # Backdrop effect graph: blur + saturation, run by dwm.exe
    │   ├── compositor.rs           # Composition tree + D3D11/D2D1/DWrite pipeline, Canvas primitives
    │   ├── shadow.rs               # Click-through shadow window of a pane
    │   └── preview_popover.rs      # DwmRegisterThumbnail glass live-preview window renderer
    └── platform/
        ├── mod.rs
        ├── window.rs               # PerMonitorV2 overlay HWND, tight SetWindowRgn, popover-only Raw Input
        ├── win_tracker.rs          # SetWinEventHook + EnumWindows + DWMWA_CLOAKED + AUMID grouping
        ├── taskbar.rs              # Crash-safe Shell_TrayWnd hide/restore, trampoline + watchdog
        ├── icons.rs                # Lazy background high-res app icon extractor (Shell + UWP logo)
        ├── fullscreen.rs           # Chromium/Electron-safe primary-monitor fullscreen + dodge-window detector
        ├── drag_drop.rs            # Explorer drop-to-pin (IDropTarget)
        ├── tray.rs                 # Shell_NotifyIconW context menu + HKCU\...\Run autostart
        └── (Phase 2/3)
            ├── audio_brightness.rs # Core Audio volume + WMI/DDC brightness + WinRT Radio Wi-Fi/BT
            ├── media.rs            # WinRT SMTC (FNV-1a artwork refresh, no browser profile suffix)
            ├── launcher.rs         # Start Menu .lnk + UWP async indexer + RegisterHotKey
            └── airpods_ble.rs      # Passive Apple Continuity 0x004C BLE battery parser
```
