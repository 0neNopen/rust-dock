# System Architecture — `rust-dock`

**Target Stack:** Rust (stable `x86_64-pc-windows-msvc`), `windows` (`0.62`), `windows-core` (`0.62`), `windows-future` (`0.3`), `taffy` (`0.7`), `serde` + `serde_json` + `toml`, `tracing` + `tracing-subscriber`.

---

## 1. Core Architectural Choice: Pure Native Windows Composition (Zero WebView2)

To sustain `< 30 MB` idle RAM alongside `nusa.exe` (~18 MB) on an 8 GB Intel Iris Xe laptop while achieving authentic **Yadokari-grade frosted glassmorphism**, `rust-dock` uses a **two-layer native Windows 11 GPU composition pipeline**:

```text
┌─────────────────────────────────────────────────────────────────────────┐
│                    Windows 11 Desktop Window Manager (DWM)              │
├─────────────────────────────────────────────────────────────────────────┤
│ Layer 1 (Backdrop Blur):                                                │
│   Windows.UI.Composition Compositor + HostBackdropBrush (or DWM Acrylic │
│   via DWMWA_SYSTEMBACKDROP_TYPE / Composition Backdrop Effect) clipped  │
│   to a CompositionRoundedRectangleGeometry matching the animated dock   │
├─────────────────────────────────────────────────────────────────────────┤
│ Layer 2 (Foreground UI & Specular Glass Rim):                           │
│   Direct3D 11 + DXGI Flip-Sequential SwapChainForComposition (BGRA8     │
│   Premultiplied) + Direct2D / DirectWrite (Grayscale AA) layered ABOVE  │
│   the backdrop visual inside the SAME Composition ContainerVisual tree! │
└─────────────────────────────────────────────────────────────────────────┘
```

### Why This Beats Both WebView2 and DXGI Screen-Capture Shaders
1. **True Live Glass Blur at 0% Idle GPU:** DWM already composites every desktop window beneath the dock; `HostBackdropBrush` / DWM Acrylic samples the live desktop directly inside `dwm.exe` with hardware Gaussian blur + luminosity tint — zero continuous DXGI desktop capture loop, zero frame stutter when videos play behind the dock!
2. **Smooth Specular Rim & Crisp Icons:** Direct2D draws the magnified high-res icons, running dots, thin `1px` specular top-edge glass reflection, subtle inner hairline border, and hover tooltips onto the foreground `SwapChainForComposition` visual strictly on dirty state or active spring animation (`Present(1, 0)` + `Commit()`).
3. **Why Not DWM Window-Level `DWMSBT_TRANSIENTWINDOW` Alone?**
   - Window-level `DwmSetWindowAttribute(DWMWA_SYSTEMBACKDROP_TYPE)` applies blur to the *entire* rectangular HWND (which breaks when icons magnify upward above the glass dock pill!).
   - By using **`Windows.UI.Composition` `Compositor` + `CreateHostBackdropBrush()`** (with a `SpriteVisual` clipped to the exact animated dock pill `CompositionRoundedRectangleGeometry` sitting *behind* the Direct2D icon `SpriteVisual`), **magnified icons can smoothly rise ABOVE the top edge of the frosted glass pill** (just like macOS & Yadokari!) while the glass blur stays strictly bounded to the rounded dock pill!
   - *(Fallback option if `HostBackdropBrush` composition interop fails on any system: two synced HWNDs — an Acrylic `DWMSBT_TRANSIENTWINDOW` pill window beneath a `WS_EX_NOREDIRECTIONBITMAP` Direct2D icon overlay — keeping the exact same visual result!)*

---

## 2. Hard-Won Win32 & Rust Invariants (Mandatory Rules)

Every rule below was validated empirically on Windows 11 26H2 (`windows-rs 0.62`, Intel Iris Xe) and MUST be enforced across all modules:

### Rule 1: Cross-Process Hit-Testing & Outside-Click Dismissal
- **NEVER rely on `WM_NCHITTEST` returning `HTTRANSPARENT` for cross-process click-through.** In Win32, `HTTRANSPARENT` only bubbles to *same-thread* windows.
- Use a fixed max-bounds `WS_POPUP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP` HWND (preventing swapchain resize flicker) and dynamically sync the kernel hit-test mask via **`SetWindowRgn(hwnd, CreateRectRgn(...), false)`** tightly enclosing the active dock/popover bounds.
  - Remember GDI ownership: Windows owns `HRGN` when `SetWindowRgn` returns non-zero; call `DeleteObject(hrgn)` ONLY when `SetWindowRgn` returns `0`.
- For dismissing popovers (live window preview / Control Center / Spotlight) on outside click under `WS_EX_NOACTIVATE` (which never receives `WM_KILLFOCUS`): register **Win32 Raw Input (`RIDEV_INPUTSINK`)** for mouse button down **strictly while a popover is open**, and unregister (`RIDEV_REMOVE`) immediately on close. **NEVER install `WH_MOUSE_LL` or `WH_KEYBOARD_LL`.**

### Rule 2: Bulletproof Primary-Monitor Fullscreen Detection (Chromium/Brave Safe!)
- **NEVER return `false` early on `IsZoomed(fg) && WS_CAPTION` before checking monitor coverage!** Chromium/Brave/Edge/Electron frequently retain `WS_CAPTION` and `IsZoomed` even during `F11` / YouTube fullscreen.
- Correct algorithm in `platform/fullscreen.rs`:
  1. Ignore own HWNDs, `nusa.exe`, invisible/iconic windows, and desktop shell classes (`Progman`, `WorkerW`, `Shell_TrayWnd`, `Shell_SecondaryTrayWnd`, `DV2ControlHost`).
  2. Confirm `MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) == primary_mon`.
  3. Query `DWMWA_EXTENDED_FRAME_BOUNDS` (`dwm_rect`), `GetWindowRect` (`win_rect`), `mi.rcMonitor`, and `mi.rcWork`.
  4. **If taskbar is visible (`rcWork` is smaller than `rcMonitor` by `>= 8px`):** if `dwm_rect` covers full `rcMonitor`, it is **unambiguously fullscreen** (even if `IsZoomed` + `WS_CAPTION` are set!) → return `true`.
  5. **If taskbar is auto-hidden (`rcWork ≈ rcMonitor`):** distinguish normal maximized apps from true fullscreen using `win_rect` overhang: a normal maximized window with `IsZoomed && WS_CAPTION` has negative sizing border overhang (`win_rect.left < rcMonitor.left && win_rect.top < rcMonitor.top`, typically `-8px`), whereas true `F11`/borderless fullscreen sits flush (`win_rect.left >= rcMonitor.left && win_rect.top >= rcMonitor.top`) or lacks `WS_CAPTION`.
  6. Use `SHQueryUserNotificationState() == QUNS_RUNNING_D3D_FULL_SCREEN` only as an additional signal for non-captioned/borderless windows on the primary monitor.

### Rule 3: Crash-Safe Windows Taskbar Hiding (`Shell_TrayWnd` Watchdog)
- Default `hide_windows_taskbar = false` (works cleanly with Windows' native "Automatically hide the taskbar").
- When `hide_windows_taskbar = true`:
  - Never hide `Shell_TrayWnd` unless a **recovery guard** is active!
  - Spawn a minimal self-reinvoked watchdog (`rust-dock.exe --taskbar-watchdog <parent_pid>`) that holds a synchronized handle to the parent PID via `OpenProcess(SYNCHRONIZE, ...)` + `WaitForSingleObject(parent_handle, INFINITE)`.
  - The instant the parent exits for *any* reason (clean exit, crash, `panic = "abort"`, or `Stop-Process -Force` in Task Manager), the watchdog immediately restores `ShowWindow(FindWindowW("Shell_TrayWnd"), SW_SHOW)` and exits cleanly!
  - Also restore `Shell_TrayWnd` in `Drop` and on `WM_QUERYENDSESSION` / `WM_ENDSESSION`.

### Rule 4: Accurate Windows 11 Running Window Tracking (`SetWinEventHook` + `DWMWA_CLOAKED`)
- Enumerate real taskbar-eligible windows with `EnumWindows` using the exact Alt+Tab / Taskbar shell criteria:
  - `IsWindowVisible(hwnd) == true`
  - `GetWindow(hwnd, GW_OWNER)` is null (no owned dialogs)
  - `(ex_style & WS_EX_TOOLWINDOW) == 0` (unless `WS_EX_APPWINDOW` is set)
  - **`DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED) == 0`** (CRITICAL on Windows 11 — filters out suspended UWP apps like Settings, Calculator, Photos, and windows on other Virtual Desktops!)
  - Exclude `nusa.exe`, `rust-dock.exe`, and `ApplicationFrameWindow` instances whose core child is cloaked.
- Subscribe to `SetWinEventHook` (`EVENT_OBJECT_CREATE`, `EVENT_OBJECT_DESTROY`, `EVENT_OBJECT_SHOW`, `EVENT_OBJECT_HIDE`, `EVENT_OBJECT_CLOAKED`, `EVENT_OBJECT_UNCLOAKED`, `EVENT_OBJECT_NAMECHANGE`, `EVENT_SYSTEM_FOREGROUND`, `EVENT_SYSTEM_MINIMIZESTART`, `EVENT_SYSTEM_MINIMIZEEND`, `EVENT_SYSTEM_MOVESIZEEND`) with `WINEVENT_OUTOFCONTEXT` on the UI message loop — zero polling required for window lists or active window focus!
- Group windows into dock items by normalized executable path (or UWP AUMID via `SHGetPropertyStoreForWindow` / `PKEY_AppUserModel_ID`).

### Rule 5: Strict LIFO Teardown, `WM_CLOSE` Safety & Idle Working-Set Trim
- **LIFO declaration order in `main.rs`:**
  1. `_instance_guard` (`Local\RustDockSingleInstance`)
  2. `_ole_guard` (`OleInitialize(None)` / `OleUninitialize()`)
  3. `_taskbar_guard` (restores `Shell_TrayWnd` on drop)
  4. `dock_window` (and Phase 2 windows)
  5. `renderer` (Composition + Direct3D11 + Direct2D)
  6. `tray` (`Shell_NotifyIconW`)
  7. `_drop_target` (`RegisterDragDrop` / `RevokeDragDrop`)
  8. Background workers (`icon_worker`, `system_worker`, Phase 2 `media_worker`/`ble_worker`)
  - Reverse drop order guarantees all workers join and COM targets release BEFORE `DestroyWindow` and `OleUninitialize`.
- **`WM_CLOSE` safety:** Intercept `WM_CLOSE` in `WndProc`, emit `AppEvent::Exit`, return `LRESULT(0)` without calling `DefWindowProcW`, and guard `GWLP_USERDATA` access via `try_state()` + `IsWindow`.
- **Idle Working-Set Trim:** On Intel Iris Xe (`igc64.dll` ~69 MB cold init), call `SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX)` once after settling into idle (throttled `>= 30s` cooldown) to bring physical `WorkingSet64` down to ~10–20 MB.
- **Direct2D & GDI Safety:**
  - Always set `D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE` on transparent premultiplied composition surfaces (never ClearType).
  - Never hold `&mut [u8]` across `DrawIconEx` GDI calls (`std::ptr::write_bytes` before, `GdiFlush()`, then scoped `std::slice::from_raw_parts` after).
  - Enforce a strict total byte budget (`<= 8 MiB`) and max dimension cap (`<= 512px`) on GPU/CPU bitmap caches; explicitly evict superseded dynamic bitmaps.
  - Bound all WinRT `IAsyncOperation` waits with `AsyncOperationCompletedHandler` + `Condvar::wait_timeout` + `op.Cancel()` on stop.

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
└── src/
    ├── lib.rs                      # Exports testable modules
    ├── main.rs                     # Entrypoint, --taskbar-watchdog mode, LIFO wiring, GetMessageW loop
    ├── config.rs                   # %APPDATA%\rust-dock\config.toml (non-destructive fallback)
    ├── dock_store.rs               # %APPDATA%\rust-dock\dock.json (atomic pinned apps store)
    ├── core/
    │   ├── mod.rs
    │   ├── events.rs               # Unified AppEvent & UiAction contracts
    │   ├── animation.rs            # Spring1D critically damped springs + magnification wave math
    │   ├── dock_state.rs           # Pinned + running window reconciliation, hover, auto-hide, popover state
    │   └── shell_state.rs          # Phase 2+ state slices (menubar, control center, spotlight, airpods)
    ├── ui/
    │   ├── mod.rs
    │   ├── theme.rs                # Anti-AI-Slop glassmorphism palette & DIP tokens
    │   ├── dock_layout.rs          # taffy Flexbox + macOS Gaussian magnification layout & hit-testing
    │   ├── compositor.rs           # Windows.UI.Composition HostBackdropBrush + D3D11/D2D1/DWrite pipeline
    │   └── preview_popover.rs      # DwmRegisterThumbnail glass live-preview window renderer
    └── platform/
        ├── mod.rs
        ├── window.rs               # PerMonitorV2 overlay HWND, tight SetWindowRgn, expanded-only Raw Input
        ├── win_tracker.rs          # SetWinEventHook + EnumWindows + DWMWA_CLOAKED + AUMID grouping
        ├── taskbar.rs              # Crash-safe Shell_TrayWnd hide/restore + parent-PID watchdog helper
        ├── icons.rs                # Lazy background high-res app icon extractor (Shell + UWP logo)
        ├── fullscreen.rs           # Chromium/Electron-safe primary-monitor fullscreen + dodge-window detector
        ├── drag_drop.rs            # Explorer drop-to-pin (IDropTarget) + horizontal reorder
        ├── tray.rs                 # Shell_NotifyIconW context menu + HKCU\...\Run autostart
        └── (Phase 2/3)
            ├── audio_brightness.rs # Core Audio volume + WMI/DDC brightness + WinRT Radio Wi-Fi/BT
            ├── media.rs            # WinRT SMTC (FNV-1a artwork refresh, no browser profile suffix)
            ├── launcher.rs         # Start Menu .lnk + UWP async indexer + RegisterHotKey
            └── airpods_ble.rs      # Passive Apple Continuity 0x004C BLE battery parser
```
