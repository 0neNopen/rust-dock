# System Architecture — `rust-dock`

**Target Stack:**
- **Phase 1 & 2A (Shipped on `main` @ `b51c555`):** Rust (stable `x86_64-pc-windows-msvc`), `windows` (`0.62`), `windows-core` (`0.62`), `windows-future` (`0.3`), `windows-collections` (`0.3`), `windows-numerics` (`0.3`), `taffy` (`0.7`), `serde` + `serde_json` + `toml` (`0.8`), `tracing` + `tracing-subscriber`; `tempfile` for tests.
- **Phase 4 Additions (no new crate, two more features of `windows`: `Win32_Storage_Xps` for `PrintWindow` and `Win32_Security_Cryptography`):** `core/open_windows.rs`, `core/switcher_state.rs` and `core/overview_state.rs` (which windows are open, how their cards share the screen, and which one is chosen), `ui/window_cards.rs`, `ui/switcher_popover.rs` and `ui/overview_window.rs` (glass `Alt+Tab` and Window Overview), `ui/tones.rs` (one ink for each place of a wide pane), `core/genie.rs` and `ui/genie_window.rs` (a window flows into its icon and out of it), `platform/snapshot.rs` and `platform/thumbnail.rs` (pictures of other windows), `platform/anim_guard.rs` and `platform/watchdog.rs` (the animation of Windows is off meanwhile, and comes back whatever ends the dock), and `platform/sealed.rs` (files that only the account of the user can read).
- **Phase 3D Additions (no new crate, no new feature of `windows`):** `core/app_identity.rs` (which app a window belongs to), `core/end_task.rs` and `platform/end_task.rs` (what `End task` may end, and how), `core/app_actions.rs` (what can be done with an app or a result, in the same words everywhere), `ui/launcher_popover/card.rs` (the card beside the results), `platform/clipboard_store.rs` and `platform/png.rs` (pins on the disk, pictures as PNG with WIC), and `ui/clipboard_popover/field.rs` (search field and note).
- **Phase 3C Additions (no new crate, no new feature of `windows`):** `ui/wave_window.rs` and `ui/glass_shape.rs` (a window of its own for the glass of the dock while music bends it, and its curved outline), `core/dib.rs` (pictures on the clipboard and their thumbnails), `core/input_catalog.rs` with three text files (emoji, kaomoji and symbols with their words), `core/text_field.rs` (one line that is typed into), `ui/clipboard_popover/history.rs` and `shelf.rs` (the tabs of the hub), `ui/emoji.rs` (a thread that draws emoji in color), and `platform/hand_off.rs` (presses `Ctrl+V` in the app that was in front).
- **Phase 3B Additions (no new crate, one more feature of `windows`: `Win32_UI_Shell_Common`):** `core/power_state.rs`, `core/energy_saver.rs`, `platform/power_vitals.rs` and `ui/control_center/battery.rs` (battery on the dock, Energy Saver, `← Battery & Power`), `ui/clock_face.rs` (`Pixel Matrix` and `Flip Glass`), `core/contrast.rs`, `platform/screen.rs` and `platform/backdrop.rs` (ink that follows the light), `core/drop_map.rs` and `platform/open_with.rs` (files on an app), `core/clipboard_state.rs`, `platform/clipboard_history.rs`, `ui/clipboard_popover.rs` and `ui/list.rs` (clipboard history), and `platform/pixel_probe.rs` and `ui/eyedropper.rs` (`Pick color`).
- **Phase 3A+ Additions (no new crate, one more feature of `windows`: `Devices_Enumeration`):** `ui/control_center/bluetooth.rs` + `platform/bluetooth_devices.rs` (in-place `← Bluetooth`), `core/password.rs` + `ui/control_center/prompt.rs` + `WlanSetProfile` in `wifi_scan.rs` (password in place, zeroized buffer), a guard thread in `platform/flyout.rs`, `core/system_catalog.rs` + `core/symbol.rs` (settings and tools in the launcher), `platform/local_files.rs` (shallow search of `Desktop`, `Downloads` and `Documents`), and `platform/win_key.rs` (`intercept_win_key = false` by default).
- **Phase 3A Additions (no new crate, only features of `windows`):** `Win32_NetworkManagement_WiFi` + `_Ndis` (`Wlanapi`), `Win32_Devices_FunctionDiscovery` (names of audio devices), `Win32_Media_KernelStreaming` + `Win32_Media_Multimedia` (WASAPI loopback format), `Win32_System_Diagnostics_ToolHelp` (the app behind an embedded browser that plays its sound).

---

## 1. Core Architectural Choice: Pure Native Windows Composition (Zero WebView2)

To sustain `< 30 MB` idle RAM alongside `nusa.exe` (~18 MB) on an 8 GB Intel Iris Xe laptop while achieving **Clear Liquid Glass** across the Dock, Mini Control Island, Window Previews, Modular Control Center, App Launcher, and Settings GUI, `rust-dock` lets `dwm.exe` blur the live desktop and draws only the foreground itself:

```text
┌─────────────────────────────────────────────────────────────────────────┐
│ Overlay window (dock / preview / control center / launcher):            │
│ one Windows.UI.Composition visual tree                                  │
│                                                                         │
│   3. Foreground   D3D11 + DXGI flip-sequential swap chain (BGRA8,       │
│                   premultiplied), Direct2D / DirectWrite (grayscale     │
│                   AA): sheen, rim, icons, sliders, text, dots, dividers │
│   2. Tint         CompositionColorBrush (`glass_tint` @ `glass_opacity`)│
│   1. Backdrop     CreateBackdropBrush -> Gaussian blur (`blur_dip`*DPI) │
│                   -> saturation (1.25)                                  │
│                                                                         │
│   1 and 2 are clipped to per-card CompositionRoundedRectangleGeometry   │
│   (supports multi-pill layouts: Dock + Detached Control Island, and     │
│    modular floating-pill cards inside the Control Center!)              │
├─────────────────────────────────────────────────────────────────────────┤
│ Wave window (only while music plays): click-through, directly below     │
│ the dock window. It has the glass (1 and 2) of the pills meanwhile, cut │
│ along the curve of the wave. Icons and names are always in front of it  │
├─────────────────────────────────────────────────────────────────────────┤
│ Shadow window: click-through, neutral DropShadow around rounded hole(s) │
│ so translucent glass never darkens inside its own shadow                │
├─────────────────────────────────────────────────────────────────────────┤
│ Genie window (only while a window is on its way): click-through, above  │
│ all apps and below everything that is always on top, also below Nusa    │
├─────────────────────────────────────────────────────────────────────────┤
│ Desktop and app windows, composed live by dwm.exe                       │
└─────────────────────────────────────────────────────────────────────────┘
```

### Why `CreateBackdropBrush` and Not `CreateHostBackdropBrush`
Clear glass needs a backdrop that still contains the text and colors behind it. Measured on Windows 11 build 26300 behind a black/white edge:

| Source | Extra blur (σ) | Total blur (σ) | 13 pt text behind it |
| :--- | :--- | :--- | :--- |
| `CreateHostBackdropBrush` | none | above `20 px` | gone, one flat color |
| `CreateHostBackdropBrush` | `1` to `8 px` | above `20 px` | gone; extra blur changes nothing |
| `ACCENT_ENABLE_BLURBEHIND` | none | above `20 px` | gone |
| **`CreateBackdropBrush`** | **`3.5 px` (configurable `2.0..=8.0`)** | **`3.5 px`** | **soft, recognizable silhouettes** |

- **DPI:** Gaussian blur deviation is `glass_blur_dip * dpi_scale`. Rebuilt whenever DPI or `glass_blur_dip` changes.
- **Fallback:** Any glass pane turns opaque (tint alpha `0.96`, backdrop hidden) when no effect brush exists, when `EnableTransparency = 0`, or in a remote session (`SM_REMOTESESSION`).
- **Known DWM limit:** Legacy unbuffered plain-GDI windows may occasionally retain a prior frame behind any DWM backdrop brush until they repaint; modern DirectX/WinUI/Chromium/Explorer windows compose cleanly in real time.

### Phase 2 Multi-Pane & On-Demand Memory Architecture
1. **Multi-Pill Support (`GlassSurface`):**
   - `GlassSurface` already holds `panes: Vec<GlassPane>`.
   - In Phase 2, the Dock window expands from 2 panes (`pill`, `tooltip`) to 3 panes (`main_pill`, `control_island_pill`, `tooltip`) — sharing ONE swapchain and ONE `OverlayWindow` when `control_pill_style = "detached"`!
   - The **Modular Liquid-Glass Control Center** (`ui/control_center.rs`) uses `N` independent `GlassPane`s (one per floating pill/squircle card: utility pills, connectivity pills, quick toggles, optional media card, brightness slider pill, volume slider pill, footer pill) inside ONE `OverlayWindow` + ONE `GlassSurface`, so empty gaps between cards are 100% transparent to the sharp desktop behind!
2. **Lazy GPU Lifecycle (0 MB Idle GPU for Popovers):**
   - `PreviewPopover`, `ControlCenterPopover`, `CalendarPopover`, `GlassMenu`, `ProjectPopover`, `ClipboardPopover`, `LauncherPopover`, `SwitcherPopover`, and `OverviewWindow` allocate `GlassSurface` + `PaneShadow` **only on `show()`** and drop them (`None`) immediately on `hide()`.
   - Only one top-level popover (`Preview`, `ControlCenter`, `Calendar`, `GlassMenu`, `Project`, `Clipboard`, `Launcher`, `Switcher`, or `Overview`) may be open at a time (opening one automatically closes the others cleanly). There is one exception since Phase 3D: the menu of an item opens above the launcher, which stays open and keeps the focus. `App::item_menu` knows what it is about.
3. **On-Demand Native Settings GUI (`ui/settings_window.rs` — 0 MB Idle RAM):**
   - Regular movable Win32 window (`WS_OVERLAPPEDWINDOW` or custom DWM-framed dark/light glass window) drawn with Direct2D/DirectWrite — **ZERO WebView2**.
   - Created lazily on user request (`Settings` button / tray menu) and **completely destroyed (`DestroyWindow` + all state dropped)** on `WM_CLOSE` → `+0.0 MB` RAM when closed, `+4..8 MB` temporary while open.
   - Emits live `AppEvent::ConfigPreviewChanged(Config)` on every slider/swatch drag (re-rendering Dock & Control Center live at 60fps) and schedules a debounced 300ms atomic write to `config.toml`.
4. **Control Center Pages, Music Wave & Hardware OSD (Phase 3A):**
   - `ControlView::Main | WiFi | Bluetooth | Sound | Battery` share ONE `PopoverWindow`. A page has three panes (header, list, footer) in the footprint of the cards, and its worker (`WifiScan` / `BluetoothDevices` / `AudioMixer` / `PowerVitals`) lives exactly as long as the page: `App::turn_to` starts it, `App::close_pages` drops it. There are two exceptions. A new Wi-Fi password that is still being tried: `App::joining` keeps the worker for at most `25 s`, because somebody has to take back a wrong one. And `PowerVitals` first finishes what the user has asked for (Energy Saver or a power mode), also from the tile on the first page (`App::sync_vitals`).
   - `← Battery & Power` reads the memory (`GlobalMemoryStatusEx`) and the power mode every `2 s`, and only while it is open. The battery itself needs no timer, see Rule 7.
   - The Control Center takes the focus only while a password is typed (`ControlCenter::needs_keys`), and gives it back to the window that had it before. It closes when it loses the focus meanwhile.
   - **While music plays, the glass of the dock is in a window of its own (`ui/wave_window.rs`, since Phase 3C)**, click-through (`WS_EX_LAYERED | WS_EX_TRANSPARENT`) and directly below that of the dock. A layer in the visual tree of the dock could not rise above the pills: Windows shows nothing of a window outside of its region, and that ends at the pills so that every click above them reaches the app there (Rule 1). The window opens one beat before the glass begins to bend, because a new window needs a moment to appear, and goes after the music.
   - **One pane of glass, never two.** The window holds the whole pill and not only the wave, and the dock shows no pane of its own meanwhile (`Renderer::render_dock` with `is_bent`). Two panes that meet at the upper edge of a pill do not look like one, although blur and tint are the same: each blurs up to its own border. Above text, that was a fold of `42` levels of brightness from one row of pixels to the next, and still `28` with a blur that reaches below the seam. With one pane it is `4`, as between any two rows. Both windows change with the same commit of the composition, so there is no frame with two panes or with none.
   - **The outline (`ui/glass_shape.rs`)** is a path of Direct2D for each pill (`ID2D1PathGeometry` → `IGeometrySource2D` → `CompositionPath`): its round corners, and between them the curve of `ui/wave.rs`. One `CompositionPathGeometry` cuts the glass and bends the shadow, two more carry the lines of the rim. So the light, the edge and the shadow always belong to the same curve. The dock leaves out the straight part of its own upper edge (`Canvas::open_glass`), and keeps its corners, sides and lower edge. The curve is level where the corners begin, and not even its bend changes suddenly there.
   - **The shadow (`PaneShadow::bend`)** gets the same curve as one more shape of its mask, and a geometric clip leaves out what is behind the glass. Its region could not do that: it consists of whole pixels, and Windows changes it a moment later than the glass. With `dock_audio_wave`, its window always has the room for the wave (`Shade::rise`).
   - **What it costs:** Nothing is painted on the CPU, and the dock is drawn again only when its glass begins to bend and when it is flat again. With loud music, the process takes `78–172 ms` CPU in 5 s and nothing of the GPU. `dwm.exe` blurs the glass and its shadow anew `30` times in a second, which takes `5.9–7.0 %` of the GPU (`0.7–1.4 %` without music) and `16–25 %` of one processor core. From `1.75 s` after the end of the music on, all of it is over.
   - **One wave for all pills:** `Scene::pills` is every visible pill from left to right (`DockLayoutSnapshot::pills`). The spectrum lies over the whole row, and each pill shows its own part, which goes down to nothing before its round corners. So a second or a third pill goes on with the same wave, and there is nothing above a gap.
   - **It follows the volume of Windows:** The height is multiplied by `0.25 + 0.75 × volume` (`wave::lift`). A volume of `0 %` counts as muted. A critically damped spring (`wave::Room`) takes the glass to its new height, also when music begins and when somebody mutes it. So the glass never jumps: it swells and sinks within about `0.15 s`.
   - **It makes room:** While a popover or the OSD pill is open above the dock, the wave sinks to a quarter of its height (`wave::LOW`). It also sinks while the dock slides out, and is cut off at the lower end of the canvas, so that nothing of it is ever above a visible taskbar.
   - The OSD is a `PopoverWindow::click_through` with a GPU surface only while it can be seen.
5. **Adaptive Text & Icon Contrast (`TextColorMode`):**
   - `Light`: Light ink (`#F5F5F7`) with thin dark halo (`TEXT_SHADOW`) for guaranteed legibility over bright/clear glass.
   - `Dark`: Crisp dark ink (`#141418`) with subtle light rim/no dark outline for bright frosted/white tints.
   - `Auto` with `adaptive_auto_contrast = true` (default): The ink follows the light behind the glass (Rule 6) and fades from one to the other in about a fifth of a second (`Ink::toward`). The dock, the open popover and the OSD pill each have an ink of their own (`core::contrast::AutoInk`), because each has something else behind it.
   - `Auto` without it, and always on opaque glass: Selects `Dark` ink when `glass_tint` luminance is bright (`> 0.55`) and `glass_opacity >= 0.25`, otherwise `Light` ink.
6. **Clipboard & Input Hub (`ui/clipboard_popover.rs`, Phase 3C):**
   - Four tabs share one `PopoverWindow`. `history.rs` lists what was copied, `field.rs` has the search field and the note above it (Phase 3D), and `shelf.rs` shows one of the catalogs (`core/input_catalog.rs`): `849` emoji, `94` kaomoji and `236` symbols in sections, with English and Indonesian words. They are three text files that are built into the program (`include_str!`), so nothing is ever loaded from a network.
   - **Emoji in color are drawn once, by a thread (`ui/emoji.rs`).** The emoji of Windows 11 have many layers with gradients. Direct2D needs `8–25 ms` for one of them the first time (`D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT`) and about `1 ms` every other time, so a page of them stopped the popover for `663 ms`, and each step of the wheel took `60 ms`. The thread draws them in memory instead (`ID2D1DCRenderTarget` in software, about `6.5 ms` each), first those that can be seen. Both pictures look the same: the largest difference was `16` of `255`. The popover shows them from sheets of `512 × 512` pixels, and no frame takes longer than about `17 ms`.
   - Without work, the thread forgets its Direct2D and DirectWrite objects after `0.4 s`: they hold `15–20 MB`. The sheets are gone when the popover closes. The first `128` emoji stay in memory (`0.5 MB` at `100%`), so that the tab is full at once the next time. The very first time, it fills from the top left within `0.6–0.8 s`.
   - **A new picture gets to a sheet through a bitmap of its own** (`CreateBitmap` + `CopyFromBitmap`). With `CopyFromMemory`, the driver kept `8 MB` more for itself after some hundred of them, and never gave them back.
   - Texts of the history show emoji in color only if they have at most eight of them, because these are drawn on the spot.
   - Thumbnails go to the GPU while the popover is open and are dropped with it. The pictures themselves stay in memory, and those with a pin on the disk (Rule 8).
   - **On the tab `Clipboard`, a click on a row only selects it (Phase 3D).** `Copy`, `Pin` and `Delete` stand at the end of the row that is selected or below the pointer. `Copy`, `Enter` and `Ctrl+C` put it on the clipboard, close the popover and show `Copied` or `Image copied` on the pill of the OSD (`core::osd::Notice::Clip`), also without `show_hardware_osd`. Nothing is pasted there. The other three tabs paste as before.
   - **The pane is as high as its rows need** (`Page::fit`), up to the height of the other tabs, and its lower edge stays above the dock. It never gets lower below a pointer that clicks: after a click it waits until the pointer has left or a key is used (`Page::hold`), or the second of two quick clicks on a cross would hit another row.
7. **Launcher in Two Columns (`ui/launcher_popover.rs`, `ui/launcher_popover/card.rs`, Phase 3D):**
   - The window always has the room for both columns (`650 DIP`), and a region that ends at the glass (`580 DIP` above the grid of apps). So nothing but the glass has to grow when a search begins, and a click beside the narrow grid reaches the app there.
   - `core/launcher_state.rs` puts the results into groups: the best match, then `Apps`, `Settings` (with the tools and session actions of Windows), `Files & Folders` and the web. On `All`, each group has `6` items at most, and its title leads to the rest (`4 more ›`). The tab `Files` is only there while the user wants to find files at all (`launcher_search_files`).
   - Names that only have the typed letters somewhere, one after the other (`Fit::Scattered`), are the last resort: they show up only when nothing else fits.
   - `core/app_actions.rs` has one list of actions for each kind of item. The menu of the dock, the menu of the launcher and the card all take theirs from there, so none of them can offer something that another one does not know.
   - **The way to the card:** A pointer that goes from a row to a button of the card crosses other rows. As long as its direction leads to the card, these are not chosen, unless it rests on one for `110 ms` (`REST`). Otherwise, the card would show something else by the time the pointer arrives.
   - `Pin to dock` and `Unpin from dock` change `dock.json` and the dock at once and leave the launcher open. A monitor that is too low for a card shows the results without one, and the menu has the same actions.
8. **Screen Color Eyedropper (`ui/eyedropper.rs`):**
   - Exists only between `Pick color` and the click: a net over the whole screen that gets the pointer, a click-through loupe, and a thread that copies `11 × 11` pixels (`PixelProbe`). `App::stop_eyedropper` drops all three at once. No hook, and no picture of the whole screen.

---

## 2. Hard-Won Win32 & Rust Invariants (Mandatory Rules)

Every rule below was validated empirically on Windows 11 26H2 (`windows-rs 0.62`, Intel Iris Xe) and MUST be enforced across Phase 1 and Phase 2:

### Rule 1: Cross-Process Hit-Testing, Shadows & Outside-Click Dismissal
- **NEVER rely on `WM_NCHITTEST` `HTTRANSPARENT` for cross-process click-through.** Use tight kernel `SetWindowRgn` (`CreateRectRgn` / `CombineRgn`, freeing `HRGN` ONLY on `0` return; never passing invalid/null `HRGN`).
- **A region that changes while the window is visible** needs a redraw (`SetWindowRgn(…, true)`), or the new ends of a wider dock stay cut off until something else is drawn. And Windows notices the new holes of the shadow window a moment later than the dock, so the glass would keep the old shadow at its ends: `App` draws the dock three more times after its shadow has moved (`AFTER_SHADOW`).
- **Detached Mini Control Island:** Its rect is included in `DockLayoutSnapshot::region_rects_px()`, leaving the `8–10 DIP` gap between Main Dock Pill and Mini Control Island completely click-through!
- **Per-Card Shadows (`ui/shadow.rs`):** Every floating glass card casts its own crisp, tight shadow (`blur = 8 DIP`, `offset_y = 2 DIP`, `opacity = 0.20` for modular tiled cards; `blur = 18 DIP`, `offset_y = 6 DIP`, `opacity = 0.30` for single large panes like Dock/Launcher) with rounded interior holes cut per pane (`set_region_around`). **NEVER** substitute a single hollow outer bounding-box border stroke for tiled panels, as that leaves outer fog while stripping shadows from inner tiles.
- **Popover Vertical Anchoring:** Dock item `PreviewPopover` anchors above `icon_top` (clearing magnified icons), whereas `ControlCenter`, `CalendarPopover`, `GlassMenu`, and `ProjectPopover` anchor tightly **`10 DIP` above `layout.pill.y`** (since clicking buttons/island does not magnify icons) and clamp strictly to `y >= 240 DIP` (Nusa safe zone).
- **Post-Close Working-Set Trim:** Closing any heavyweight overlay (`ControlCenter`, `Calendar`, `GlassMenu`, `Project`, `Clipboard`, `Launcher`, or `SettingsWindow`) schedules a fast post-close Working Set trim after `3s` idle settle (5s post-close cooldown rather than the general 30s idle cooldown) so RAM drops immediately back below `< 10 MB` instead of lingering at 30–40 MB.
- **Display Projection (`Win+P` -> `Alt+P` / Control Center `Project`):** `Win+P` is reserved by `explorer.exe`. `platform/display_project.rs` uses native Win32 `QueryDisplayConfig` + `SetDisplayConfig` (`SDC_APPLY | SDC_TOPOLOGY_*`) triggered from Control Center's `Project` pill or `Alt+P` (`RegisterHotKey`), handling single-monitor errors gracefully without disrupting the primary panel.
- **Unplated UWP App Icons (`platform/icons.rs`):** For `shell:AppsFolder\<AUMID>` packages, attempt to resolve `altform-unplated` PNG icon assets from the installed AppX package path (decoded via WIC `IWICImagingFactory` into premultiplied BGRA) before falling back to `IShellItemImageFactory::GetImage`, removing opaque dark square UWP tile plates cleanly.
- **Notifications Reality (Windows 11):** Unpackaged `.exe` processes cannot access `UserNotificationListener` without Sparse MSIX Package Identity. Phase 2 provides a 1-click `Notifications` (`Win+N`) trigger inside `CalendarPopover`; full native Glass Notification interception is explicitly scoped to optional Phase 3 Sparse MSIX packaging.
- **Win+X / Power Menu Reality:** `Win+X` is reserved by `explorer.exe` (`RegisterHotKey` fails, and only the opt-in `intercept_win_key` installs a hook for it). Phase 2 delivers a 100% Clear Liquid Glass Power Menu triggered by **right-clicking the Launcher (`⊞`) icon** on the Dock AND via configurable **`Alt+X`** (`RegisterHotKey`), sharing a unified `ui/glass_menu.rs` component with Dock App right-click context menus. Destructive `Restart` and `Shut down` actions require a 2-click inline confirmation, and so does `End task` (Rule 9). The second click only counts `300 ms` after the first one, so that a double click never does.
- **Z-order from top to bottom:** Loupe and net of the eyedropper → OSD pill → Menu of the launcher → Active overlay (`Launcher` / `ControlCenter` / `Calendar` / `GlassMenu` / `Project` / `Clipboard` / `Preview`) → `Dock` → Wave → Shadows. `App::raise` restores this order on every foreground change. (Note: `SettingsWindow` is a normal interactive top-level window that takes keyboard/mouse focus cleanly when opened.)
- **Alt Hotkeys & Focus:** After `Alt+Space` / `Alt+X` / `Alt+P` / `Alt+V`, a lone `Alt` release opens the menu of the app in front. Mask it with an unassigned key (`system_controls::press_unassigned_key`), but only AFTER the popover has opened: sent earlier, it costs the dock the right to call `SetForegroundWindow`, which `WM_HOTKEY` has given it. A hook gives no such right, so after a Windows key the dock presses the unassigned key BEFORE the popover opens.
- **Frame Pacing Across Windows:** Each swap chain that calls `Present(1)` waits for its own vsync, so Dock + Settings together would drop to 30 fps. Only the last window drawn for a frame waits (`Renderer::set_waiting`), the others use `Present(0)`.
- **One Picture for Many Messages:** An event only marks what has changed (`dirty`, `popover_dirty`, `settings_dirty`). The loop first takes every message that has come in (for at most `8 ms`, `LONGEST_BATCH`), and then draws once. Drawing after every message made each letter wait for a vsync of its own: after 12 quickly typed letters the launcher was `370–450 ms` behind, and now it is `8–45 ms`. Only a popover that opens is drawn at once, because a window has to be visible before it may take the focus.
- **Modern Standby Sleep Safety (`platform/system_controls.rs`):** Always check `GetPwrCapabilities` before calling `SetSuspendState(false, false, false)`. On Modern Standby (`AoAc == true`) or S3-less laptops where Hibernate is enabled, `SetSuspendState` silently performs S4 Hibernate (feeling like a shutdown). Use `WM_SYSCOMMAND(SC_MONITORPOWER, 2)` on those systems so Windows enters instant S0 sleep.
- **Opt-In Keyboard Hook (`platform/win_key.rs`, `intercept_win_key = false` and `replace_alt_tab = false` by default):** Never install `WH_KEYBOARD_LL` by default. Only when the user turns on one of the two in Settings, a dedicated thread runs `SetWindowsHookExW(WH_KEYBOARD_LL)`, and there is one thread for both. It inspects strictly `VK_LWIN`/`VK_RWIN` with the chord keys (`S`, `X`, `P`, `A`, `V`, and `Tab` since Phase 4), and `Alt` with `Tab`, and posts `WM_WIN_KEY` or `WM_SWITCH_KEY` to the dock. A unit test makes sure that no other file sets a hook.
  - **No hook where it could disturb:** `App::sync_key_hook` ends the thread (`UnhookWindowsHookEx` + join, `< 1 ms`) when both settings are off, while an app fills the screen, while the user has hidden the dock, while Settings records a hotkey, and first of all in `App::drop`.
  - **The Windows key itself always goes on to Windows**, so it can never be stuck, and so does `Alt`. An unassigned key (`0xE8`) before its release keeps Start closed, and the menu bar of the app in front as well. Only the five letters and `Tab` are swallowed, together with their repetitions and their release. `Win+Ctrl+Left`, `Right` and `D` stay with Windows, and so does `Ctrl+Alt+Tab`.
  - **While the switcher is open**, all keys but the modifiers, the volume, the music and `PrtScn` belong to it, or the app behind it would take them for shortcuts: `W` closes a window there, but `Alt+F4` would close the app. `App::look_at_alt` looks at `Alt` every `70 ms` as long as the switcher is there, and only then. The hook sees nothing while the PC is locked or while Windows asks about an administrator. Without that look, a switcher whose `Alt` was let go there would stay on the screen forever.
  - **Ask `GetAsyncKeyState` whether the Windows key is down** instead of remembering it: the hook sees nothing while the PC is locked (`Win+L`), and would take an `S` for `Win+S` afterwards.
  - The callback never waits, logs or stores a key. Between two keys it knows only whether the Windows key was pressed alone, and which of the five letters are still down. The dock marks the keys that it presses itself (`OWN_KEY`).
  - Without a Control Center (`enable_control_center = false`), `Win+A` stays with Windows, and so does `Win+V` without a clipboard history (`enable_clipboard_history = false`). While an app that runs as administrator is in front, Windows shows its keys to no hook of a normal process, so all shortcuts stay with Windows there.
- **Wheel and Middle Button on the Dock (Phase 3D):** `WM_MOUSEWHEEL` and `WM_MBUTTONUP` reach the dock without any hook, because Windows sends the wheel to the window below the pointer (*Scroll inactive windows when hovering over them*, on by default; without it, the wheel stays with the app in front). `core::control_state::VolumeWheel` adds up the small steps of a touchpad and makes `2 %` of each notch, only above `DockTarget::Controls`. Up also ends a mute, down does not.
- **Files Above the Dock (`core/drop_map.rs`, `platform/drag_drop.rs`, `platform/open_with.rs`):** OLE wants its answer inside of `DragOver`, so `App::update_layout` leaves a map of the icons at rest (`DropMap`) for the drop target, which decides on its own and tells the dock what a drop would do (`DropIntent::OpenWith` / `Pin` / nothing).
  - Documents and folders have the whole width of an icon, because nothing else can be done with them. Programs and shortcuts could be pinned as well, so only the middle half of an icon opens them, and the rest belongs to the gaps. A shortcut to a document or a web page on the dock takes no files.
  - Every path becomes one quoted argument, also with spaces or a backslash at its end. A shortcut stands for the document that it opens. Packaged apps get their files with `IApplicationActivationManager::ActivateForFile`, and if they have no contract for it, with `ActivateApplication` and the paths. File Explorer gets one path at a time, for at most `15` windows.
  - The dock comes up for files that it cannot take where they are, or a hidden dock would close the way to its icons. The names of files are never logged.
- **Outside-Click Dismissal:** Register Win32 Raw Input (`RIDEV_INPUTSINK`, mouse only — NEVER global keyboard Raw Input!) strictly while a non-activating popover (`Preview`, `ControlCenter`, `Calendar`, `GlassMenu`, `Project`, `Clipboard`) is open, and unregister (`RIDEV_REMOVE`) immediately on close. For `Launcher` (which accepts keyboard input for search), `ControlCenter` while typing an inline Wi-Fi password, and `Clipboard` once its search field was clicked, use standard `WM_ACTIVATE(WA_INACTIVE)` dismissal + `Escape` key! **NEVER install `WH_MOUSE_LL`.**

- **Windows' Own Volume & Brightness Pop-Up (`platform/flyout.rs`, build 26300):** It is a window of the class `XamlExplorerHostIslandWindow` in `explorer.exe`, `234 × 62` pixels in the place of our OSD pill (`169 × 61` before it has its size).
  - **Finding it:** `EVENT_OBJECT_SHOW` and `EVENT_OBJECT_UNCLOAKED` report it. `EnumWindows` never lists it, because Windows keeps it above all windows of apps, but `FindWindowExW(None, last, class, None)` does. Alt+Tab and Task View have the same class, but they are as large as the screen and have the focus: check both.
  - **Hiding it** is not enough. `SetWindowPos(SWP_HIDEWINDOW | SWP_NOSENDCHANGING)` from another thread hides it within `2 ms` (`ShowWindowAsync(SW_HIDE)` leaves that to Explorer and took up to `48 ms`), but Explorer shows it again with every key before anybody is told, and about every twentieth time the display takes a frame just then. Moving it away does not help either, because Explorer puts it back before it shows it.
  - **Making it transparent** closes that gap: `WS_EX_LAYERED` and `SetLayeredWindowAttributes` with an opacity of `0`. Explorer has to agree to the new style (`WM_STYLECHANGING`), and is busy while the pop-up opens (`3–12 ms`). So the window gets the style when the guard starts, with full opacity, which looks as before. The opacity then changes at once and without Explorer. The pop-up is hidden as well, so that it is not in the way of a click, and so that the next key is reported again.
  - **`flyout::Guard` is a thread of its own** (`THREAD_PRIORITY_HIGHEST`), because the dock is still busy with the first frame of the pill when the pop-up appears. The callbacks for volume and brightness call `flyout::expect()` as soon as a key has changed something. Until the pill is gone, the guard keeps the pop-up transparent, hides it on both events and looks again every `50 ms`; otherwise it sleeps and the pop-up has its full opacity, because Windows shows other things in it as well (airplane mode, camera). A window that grows gets its style back at once. Without `show_hardware_osd` there is no guard, no hook of it, and no changed window.
  - **Nothing stays behind:** The guard takes the style away at its end. After a crash, the panic hook and the watchdog of the taskbar do so (`flyout::repair`), or else the next dock. A guard knows only the Explorer that runs at its start, so `TaskbarCreated` starts a new one.
  - Measured: transparent before it was shown with 44 of 44 keys (every `40 ms`, and with pauses of `2.3 s`), and in no frame of the films. With hiding alone it was in 1 of 171 frames, and in 3 to 5 of 165 before this phase.
- **A Key at the End of Its Scale** changes nothing, so Windows reports nothing, but still shows its pop-up. That is the only sign of the key (`core::osd::Notices::repeat`).

### Rule 2: Bulletproof Primary-Monitor Fullscreen Detection (Chromium/Brave Safe)
- Always compare `DWMWA_EXTENDED_FRAME_BOUNDS` against BOTH `rcMonitor` and `rcWork` BEFORE checking `IsZoomed && WS_CAPTION` (`platform/fullscreen.rs`).
- Exclude desktop (`Progman`, `WorkerW`), own HWNDs, `nusa.exe`, and transient shell overlays (`SHELL_CLASSES`).

### Rule 3: Crash-Safe Windows Taskbar Hiding, Crash-Safe `iMinAnimate` & Grounded Bottom Layout
- `TaskbarGuard` hides `Shell_TrayWnd` ONLY after the detached trampoline watchdog (`rust-dock-watchdog.exe --taskbar-watchdog <dock_pid>`) signals `Ready`.
- Bring `Shell_TrayWnd` back with `SW_SHOWNA`: `SW_SHOW` gives it the focus, which hides a dodging dock and takes the keyboard away from Settings.
- Always restores `Shell_TrayWnd` on clean exit, panic hook, `WM_QUERYENDSESSION`/`WM_ENDSESSION` (re-recording `HIDDEN = true` if shutdown is cancelled), and process crash/kill (`< 60 ms`).
- **One watchdog with two duties (`platform/watchdog.rs`, since Phase 4):** The taskbar and the animation of Windows (`Duty::Taskbar`, `Duty::Animation`). There is an event of Windows for each, so the watchdog knows what is left to do when the dock is gone, and does nothing if the dock has done it. It starts with whatever needs it first, so with `minimize_animation = true` it also runs while the taskbar is visible.
- **`iMinAnimate` belongs to the user (`platform/anim_guard.rs`):** The dock turns it off only while it plays the animation itself, or people would see both. `SPI_SETANIMATION` without `SPIF_UPDATEINIFILE` changes it for this session and writes nothing to the profile. It comes back when the switch in the settings goes off, while an app fills the screen, with Energy Saver, while the dock is hidden by the user, at a clean exit, in the panic hook, at the end of the session, and through the watchdog.
  - The watchdog is told first, and the value is changed after that. Without a watchdog, nothing is changed and Windows animates as usual.
  - A dock whose watchdog was ended as well leaves a `0` behind. The next one looks into the profile (`MinAnimate`), sees that the user has it on, and puts that back at its end.
  - **It is one switch for minimizing, maximizing and restoring.** Windows has no other. So while the dock animates, a window that is maximized is at its place at once.
  - After `taskkill /T /F`: the taskbar was back after `40–48 ms` (4 of 4), and `iMinAnimate` after `45–53 ms` (6 of 6).
- **Work-area note:** `rust-dock` intentionally does NOT mutate global `SPI_SETWORKAREA` (which risks corrupting app window placement if crashed). For full-height maximized windows with zero 48px bottom gap, pair `hide_windows_taskbar = true` with Windows' native *"Automatically hide the taskbar"* setting — `rust-dock` then sits grounded at `bottom_margin_dip` (default `6.0 DIP`) from the physical screen bottom while maximized apps use the full 1920×1200 display.

### Rule 4: Accurate Windows 11 Running Window Tracking (`SetWinEventHook` + `DWMWA_CLOAKED`)
- Filter `IsWindowVisible`, `GW_OWNER == 0`, `!WS_EX_TOOLWINDOW` (unless `WS_EX_APPWINDOW`), `DWMWA_CLOAKED == 0`, excluding `nusa.exe` and `rust-dock.exe` (including `SettingsWindow` if desired or keeping `SettingsWindow` clean).
- `EVENT_OBJECT_LOCATIONCHANGE` subscribed strictly to the foreground thread (`follow_foreground`).
- **Where a minimized window was (`core/genie.rs`, Phase 4):** Windows does not say it, so the dock remembers `DWMWA_EXTENDED_FRAME_BOUNDS` of each window whenever one comes to the front, was moved, or the list is read again. `GetWindowPlacement` answers for a window that was minimized before the dock started. No timer.
- **The button that minimizes a window (Phase 4):** `EVENT_SYSTEM_CAPTURESTART` tells of every press that takes the pointer, and `EVENT_SYSTEM_CAPTUREEND` of its end. So the dock knows of a press on `—` (`DWMWA_CAPTION_BUTTON_BOUNDS`) before the window goes, without any hook for the mouse. It listens only while it plays the animation. An app that draws its own buttons elsewhere, a tap on a touchpad and a shortcut give no such warning.
- **The program of a window is not its app (`core/app_identity.rs`, Phase 3D).** A browser runs its own windows, those of its profiles, and all web apps that were installed with it. TikTok from the Microsoft Store is a window of the `msedge.exe` that was running before, and that process has no package identity. Only the AppUserModelID of the window (`SHGetPropertyStoreForWindow`, `PKEY_AppUserModel_ID`) tells them apart. So `own_app` looks at the window first:
  - `family!app` is an app of the Store, `*_crx_*` a web app of a browser, and `*PrivateBrowsing*` the private windows of Firefox. Each of them gets a key of its own (`aumid:…`), its own icon, its own name and its own pin. A pin of the browser never takes such a window.
  - Any other ID only counts if the Start Menu has an app with it, or if the window says how to start it again (`PKEY_AppUserModel_RelaunchCommand` with another program or with `--app`) and has a name for that.
  - **Profiles stay with their browser.** `Brave.UserData.Profile6` is the browser itself with other bookmarks. A web page in a window of its own has the name of the page there (`Chrome.example.org_/.UserData.Default`), and is no profile.
  - The relaunch properties are often empty, also those of TikTok. Then the name, the icon and the way to start it come from the index of the Start Menu (`Installed::identities`), and the icon from `shell:AppsFolder`, from the shortcut, or as a last resort from the window (`WM_GETICON` with a limit of `200 ms`, on the thread for icons).
- **Pins move along:** An older `dock.json` may know the same app by another key (its path or the ID of its shortcut), and it would be listed twice. As soon as the index is ready, such pins take over the key of today. `calc.exe` and `notepad.exe` only start the apps of the Store, so whoever has pinned one of them has pinned the app (`starters`).
- **Starting an app of the Store:** `IApplicationActivationManager::ActivateApplication` on a thread of its own, and `shell:AppsFolder\<AUMID>` if that fails. With the first one, TikTok opens in its own window and not as a page of Edge.

### Rule 5: Bounded Async WinRT, System APIs & Strict LIFO Teardown
- **LIFO drop order in `main.rs`:** `App::drop` restores taskbar immediately and closes active popovers/Settings window before workers (`icon_worker`, `system_worker`, `launcher_indexer`), hooks, `DropTarget`, `TrayIcon`, `OutsideClickWatch`, `Renderer`, `OverlayWindow`s, `TaskbarGuard`, `OleUninitialize`, and `SingleInstanceMutex`.
- **An exit takes less than `200 ms` (`platform/worker.rs`, Phase 4):** `App::drop` first gives back what belongs to the user (taskbar, animation), hides the dock, removes the hook, and saves the settings, the pins and the thresholds of Energy Saver. These threads are waited for as long as they need (`Worker::that_finishes`). All others have nothing to finish, and share `40 ms` from then on (`worker::hurry`), instead of a patience for each of them: Windows needs seconds to list all packaged apps or to read a large icon, and nothing interrupts that. Outside of an exit, `IconWorker` waits `150 ms` at most. `120 ms` after everything is saved, the process ends itself (`worker::end_at_the_latest`), whatever it still waits for. Measured in 20 exits, right after the start and in the middle of an animation as well: the dock was out of sight after `14–48 ms`, and the process had ended after `54–163 ms` in 19 of them. In the other one, the disk of the PC stood still for `1.4 s`, and the process ended after `710 ms`. Nothing in the dock can change that: it had ended itself after `123 ms`, but Windows keeps a process until a thread that waits in the kernel has its answer (seen in the reasons for waiting of its threads: `WrPageIn`, `WrResource`). So the window goes first, and not with the last field of `App`.
- **Bounded WinRT Async (`windows-future`):** NEVER block the UI message loop on WinRT `IAsyncOperation` (`Radio::GetRadiosAsync`, `Radio::SetStateAsync`, SMTC). Run on a dedicated lightweight worker thread with `AsyncOperationCompletedHandler` + `Condvar::wait_timeout` (e.g. 2–3s timeout) + `op.Cancel()` on shutdown.
- **Core Audio (`IAudioEndpointVolume`):** Initialize COM audio endpoint on-demand or via lightweight notification callback (zero polling!); handle default audio device changes (`IMMNotificationClient`) cleanly without crashing when headphones plug/unplug.
- **WMI Brightness (`WmiMonitorBrightness` / `WmiMonitorBrightnessMethods`):** Execute on the system worker thread (never on the UI thread, as WMI COM calls take 10–40ms); debounce slider drags (`~30ms`) and gracefully hide/disable brightness slider if WMI returns unsupported (desktop/external monitors).
- **WLAN (`platform/wifi_scan.rs`):** Since Windows 11 24H2, the list of networks needs the consent for the location (`ERROR_ACCESS_DENIED`). Unregister the notifications before the handle is closed: that call waits for a callback that is still running.
- **WLAN Profiles With a Password:** Only `RSNA_PSK` and `WPA3_SAE` with `CCMP` can be joined in place; everything else opens `ms-settings:network-wifi`. Put names and passwords into `CDATA`, because Windows trims spaces from plain XML text. 64 hexadecimal digits are a key (`networkKey`) and not a password. `WlanSetProfile` accepts a wrong password, so the worker waits for the result of `WlanConnect` and takes a profile that does not work back, or restores the one that was there before.
- **Passwords (`core/password.rs`):** `Password` has a fixed buffer that is overwritten when it is dropped, shows nothing of itself in `Debug`, and is moved instead of copied. The XML text is overwritten right after `WlanSetProfile`. Nothing of it reaches `tracing` or `config.toml`.
- **Bluetooth (`platform/bluetooth_devices.rs`):** `System.Devices.Aep.BatteryLevel` does not exist, and asking for it makes the whole search fail (`0x8002802B`). The battery is the property `{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2` of a device node with the same `ContainerId`, and only counts while the device is connected. A device with Classic and Low Energy has two endpoints with one `ContainerId`: list it once. Windows can connect and disconnect only audio devices (`KSPROPERTY_ONESHOT_RECONNECT` / `_DISCONNECT`); all others open `ms-settings:bluetooth`.
- **Own Changes Are No News:** Pass the context `OWN_CHANGE` with every volume that this dock sets, and compare it in the callback. Brightness and radios have no context, so what they report shortly after an own change is taken for its echo (`OwnChange`).
- **Per-App Volume (`platform/audio_mixer.rs`):** The undocumented `IPolicyConfig` is the only way to change the default output. Take its absence as an ordinary error. Leave out our own process, because the loopback of the wave is a session as well.
- **WASAPI Loopback (`platform/audio_wave.rs`):** An output on which nobody plays delivers no packets at all, so silence is measured in time and not in samples. Listen in three steps: asleep without an active session, a look at the level meter every `500 ms` while an app plays silence, and the loopback only while something can be heard. A high-resolution waitable timer keeps the `30 FPS`; the usual timers stumble in steps of `16 ms`.
- **What the Loopback Hears (`core/spectrum.rs`):** It is taken before the master volume, so it tells how loud the music is and not how loud the speakers are. `wave::lift` adds the volume of Windows afterwards. The height comes from the loudness (RMS from `-54` to `-13 dB`, with a curve, because ten decibels more are about twice as loud), the shape from the strongest part of the last seconds, and the punch from the drums (what gets stronger between `45` and `180 Hz`). It rises within `0.03 s` and falls within `0.16 s`. The sound driver of the test PC makes soft music louder and loud music softer before the loopback, so a real song has less of a range there than in its file.
- **WMI Events (`WmiMonitorBrightnessEvent`):** An `IWbemObjectSink` of our own is enough, without `IUnsecuredApartment`. `CancelAsyncCall` takes about `650 ms`, so the dock does not wait for that thread when it exits.
- **App Indexer (`platform/launcher_index.rs`):** Scan both folders `Microsoft\Windows\Start Menu` (of `%PROGRAMDATA%` and `%APPDATA%`) and the UWP/MSIX entries of `shell:AppsFolder` asynchronously at `THREAD_PRIORITY_BELOW_NORMAL` into a compact in-memory list (`< 1 MB`), refreshing lazily on demand — zero startup freeze! Not only their folder `Programs`: makers of PCs put shortcuts beside it. An entry without a name is left out instead of ending the list, and an incomplete list is read again the next time. Since Phase 3D, three more kinds of entries are left out: whatever removes an app (its name begins with `Uninstall `, or its program is in a folder `\uninstall\`), a second shortcut with the same name and program, and what Squirrel has left behind of an app that is in the Store now. The windows of an app that was left out as a double still belong to the one that stays.
- **Package Names (`core/launcher_state.rs`):** The visible name of a packaged app may lack the name of its maker: `Care Center` is the package `AcerIncorporated.AcerCareCenterS`. The search compares the words of the package as well, so `acer care` finds it.
- **Local Files (`platform/local_files.rs`):** `Desktop`, `Downloads`, `Documents` (known folders, which may be in OneDrive) and one level below, at most `1,500` entries, the newest first. The thread starts when the launcher opens for the first time and looks again only when it opens. It reads the folders again only if the modification time of one of them has changed. Hidden and system entries and names with a leading dot are left out, links are not followed, and no file is opened. `1,317` entries take `9–30 ms` and `0.5 MB`. A file is found only if every typed word stands in its name as it is: names of files have many words, so initials like `vsc` would be in most of them.
- **Idle Working-Set Trim:** Keep throttled `SetProcessWorkingSetSize(-1, -1)` 3s after idle settle (min 30s cooldown), including right after closing Control Center, Launcher, or Settings GUI, and after the OSD pill, the music wave or the eyedropper has gone!

### Rule 6: What the Dock Reads From the Screen (`platform/backdrop.rs`, `platform/pixel_probe.rs`)
- **A copy of the screen shows glass as it was.** What `BitBlt` returns for our own blurred glass is often the picture from before the last window came to the front, although the display shows the right one. So never measure behind a pane: `contrast::surroundings` takes a strip on both sides of the dock (`60 DIP`, `20 DIP` away) and one above it (`12 DIP`), without the other windows of the dock and their shadows. What is there goes on behind the pane. The strip above goes up while music bends the dock, because its glass is there then.
- **Never `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` for that.** The dock would disappear from every recording and every shared screen for as long, and flicker there.
- **A copy waits for the next frame of `dwm.exe`** (`13–16 ms`, however small it is, with about `1 ms` CPU), so only a worker thread may ask for one. `HALFTONE` averages `4 × 4` pixels on the way.
- **Nobody looks on a timer.** A look follows a change: another window in front, a foreground window that moves or changes its size, a new display, theme or wallpaper, the dock that comes up, a popover or pill that opens, and the pointer that reaches the dock (another tab of a browser is another page, but Windows tells nobody). The dock looks as soon as it has been quiet for `150 ms`, once more after `350 ms` (the animation of the window is over) and after `900 ms` (an app that has just started has painted something), and then not at all. A pane that is about to open looks at its own place, because nothing of it is there yet.
- **Hysteresis:** The average of the relative luminance below the tint turns the ink dark above `0.60` and light below `0.46`. In between, the ink stays. The dock and the small panes have one ink for all of it: if one covers a white window and a dark one at the same time, the ink suits the larger one, and text above the other one is harder to read.
- **A wide pane has one ink for each place (`ui/tones.rs`, Phase 4).** `Alt+Tab` and the Window Overview cover half of the screen, with several windows behind them. So the worker keeps the light in cells (`LightMap`) instead of an average, and each name, symbol and field asks for its own place. Where both kinds are behind one name, the ink that is lost above fewer cells wins. These two panes also blur at least `14 DIP`, or the text of the windows behind them would run through the names.
- Measured with two real windows, one white and one dark, that took turns `120` times every `350 ms`: the ink was right at the end of every turn and never went back and forth. It begins to change after about `200 ms` and is done after about `400 ms`. GDI objects and handles stay the same.
- **The net of the eyedropper is as large as the screen**, so the shell would take it for an app in full screen, lower the taskbar and hold back notifications. The window property `NonRudeHWND` tells it otherwise, and has to be there before the window is shown.
- **The loupe never covers the pixels that it shows.** It stands beside the pointer and changes sides at the edges. A quick pointer can still reach the place of the loupe, so the click hides it, waits for one frame (`DwmFlush`) and only then reads the pixel: right in `30` of `30` such clicks, about `60 ms` after the click. The click counts when the button goes up, so no app below gets half of it.

### Rule 7: Energy Saver & Power Mode (`core/energy_saver.rs`, `platform/power.rs`, `platform/power_vitals.rs`)
- **News:** `WM_POWERBROADCAST` for the power source, the charge, the display and Energy Saver (`GUID_POWER_SAVING_STATUS`, and since 24H2 `GUID_ENERGY_SAVER_STATUS`, which is in the SDK but not in the crate `windows`), then `GetSystemPowerStatus`. No timer. Only the time that is left has no message, so it is read when the pointer reaches the battery.
- **Energy Saver has no switch that a program may use.** But it begins as soon as the charge is not above `ESBATTTHRESHOLD` of the active power plan. The dock sets that to `100` and chooses the plan once more (`PowerSetActiveScheme`), or Windows would only look at the value later. Nobody has to be an administrator for it.
- **The thresholds belong to the user.** Before the dock writes any, it keeps theirs in `%APPDATA%\rust-dock\energy-saver.toml`, so that they survive a crash and a restart. They come back when the user switches it off, when the PC is plugged in and does not save any more, and at the next switch if another plan is in use by then. A threshold that was changed elsewhere meanwhile stays as it is. A `100` that nobody has explained counts as the usual `20`.
- **Off below the user's own threshold:** Windows would start it again at once, so the threshold is `0` until the PC is plugged in.
- **While plugged in**, Windows takes both values without an error and still does not start it (build 26300). The dock waits `1.2 s` at most, puts everything back, and turns to `← Battery & Power`, which says why and links to `ms-settings:powersleep`.
- **Power mode:** `PowerGetActualOverlayScheme` and `PowerSetActiveOverlayScheme` are in `powrprof.dll`, but in no library of the SDK. Look them up (`GetProcAddress`) and take their absence as an ordinary answer. The balanced mode is the GUID of zeros. While Energy Saver is on, the mode belongs to Windows.
- To choose a plan or a mode takes up to `0.1 s`: do it on the worker.

### Rule 8: The Clipboard Is Private (`platform/clipboard_history.rs`, `core/clipboard_state.rs`, `platform/clipboard_store.rs`)
- **First the marks, then the text or the picture.** One of these formats is enough, and nothing is read, kept, logged or told to the dock: `ExcludeClipboardContentFromMonitorProcessing`, `Clipboard Viewer Ignore` (with spaces, as KeePass and others write it), `ClipboardViewerIgnore`, or `CanIncludeInClipboardHistory` with a `0`. An answer that cannot be read is no permission. If Windows cannot register these names, there is no history. A copy without a mark cannot be recognized, whatever it is. Many password managers that run as an extension of a browser cannot set one (the same goes for `Win+V` of Windows).
- **Only in memory, unless the user pins it:** At most `25` texts with `256 KB` each and `1.9 MB` together, and one entry for the same text. Longer texts are left out, because half of one would be of no use. An entry is overwritten when it is forgotten (`PrivateText`), and each text gets all its room at once, because one that grows leaves copies of itself behind. What Windows needs to hand texts over and to draw them is out of reach.
- **Pictures (`core/dib.rs`, since Phase 3C):** At most `5` besides the texts, with `8 MB` each and `12 MB` together, thumbnails included. The oldest one that is not pinned makes room, so there may be fewer than five. A text wins if an app copies both, because many apps add a picture of their text. They are kept as Windows has them (`CF_DIB` / `CF_DIBV5`, the form that the app itself has written), with one exception: a picture above `8 MB` whose alpha channel is not used is kept with `24` bits, or a screenshot of the whole screen (`9.2 MB`) would never fit. Another app has written the header, so every number in it is checked before anything is read. Their memory is overwritten as well.
- **What is pinned stays (Phase 3D, `platform/clipboard_store.rs`):** Texts and notes are in `%APPDATA%\rust-dock\clipboard_pins.json`, and each picture is a PNG in the folder `clipboard_pins` beside it. Nothing else of the clipboard ever gets to the disk (`nothing_without_a_pin_is_ever_written_down`) or into the log.
  - **Only the Windows account of the user can read it (`platform/sealed.rs`, Phase 4).** The list and every picture are sealed with `CryptProtectData` (DPAPI, scope of the user, no window of Windows) and begin with `RDCP1\0`. A copy on another PC or for another account is noise. It is no protection against programs that run as the same user: Windows opens it for them as well. So the settings still say what stays, and nothing gets there without a click on the pin or on `Save`.
  - **Pins of Phase 3D are taken over.** A list that begins with `{` is read as it is, and all of it is sealed at once, at the first start: the pictures first and the list last. If the PC stops in between, the next start goes on, because the list is still plain. There is no way back: a dock of Phase 3D cannot read a sealed list and shows no pins. It leaves the file alone until something is pinned, and copies it to `clipboard_pins.json.corrupt` first. Every buffer with plain text is overwritten after it was sealed or read (`wipe`).
  - **Limits of their own:** `100` texts with `1.9 MB`, and `20` pictures with `24 MB` before they become PNG. They take no room from the history, and nothing pushes them out. When it is full, the pin says so on the pill of the OSD and nothing is lost.
  - **A pinned picture leaves the memory** as soon as its file is written. Its thumbnail comes from the file when the popover opens, and all of it only for a moment when it is copied again. The pixels are the same to the last bit (`platform/png.rs`, WIC, no crate).
  - **A thread does the work, and only once there is some** (`clipboard-pins`). At the start of the dock, only the list is read. Whoever has pins has no additional thread while the dock is idle.
  - **Deletions go first.** What has lost its pin is deleted before anything is written. A small file with `FlushFileBuffers` usually takes `2–7 ms`, but while the test PC was busy, about one of `600` took one to two seconds, and an earlier version of this phase let the deletion wait for that. Now the file is gone `1–5 ms` after the click.
  - **A crash can leave two things:** a file that no list names, or a name without a file. The next start forgets both. A list that nobody can read is kept as `clipboard_pins.json.corrupt` before a new one is written. A new pin never gets the number of a file that is still there, and the folder goes with its last picture.
- **Always open the clipboard with a window (`clipboard::Reader`).** `OpenClipboard(NULL)` works, but then Windows lets in every other program that has no window either. The clipboard is taken away from the first one in the middle of its work, and what was copied looks as if it were empty. That lost about four of ten copies while another program read them at the same moment. The worker has a message-only window for that.
- **Event-driven:** `AddClipboardFormatListener`, and a worker that waits `60 ms` before it opens the clipboard: an app puts several formats there, and a hasty reader would be in its way.
- **Own copies** are recognized by `GetClipboardSequenceNumber`, so nobody reads them again.
- **Off is off:** The listener, the thread, all texts and pictures in memory, `Alt+V` and `Win+V` are gone at once, and with them the other tabs of the hub. What was pinned stays on the disk and is there again when the history is switched on: a switch is no reason to delete somebody's notes. `Clear` does that, with a second click.
- **An emoji, a face or a symbol leaves no trace:** It goes through the clipboard as well, but with the mark `ExcludeClipboardContentFromMonitorProcessing`. So neither this history nor the one of Windows is filled with them. What was on the clipboard before is not put back; it is still in the history.
- The popover takes the focus only for its search field and for a note, after a click on them or with `Up` from the names of the sections. Everywhere else, the arrow keys, `Tab`, `Shift+Tab`, `Enter`, `Delete` and `Escape` are hotkeys, but only while it is open (`Watched::Hub`). `Ctrl+C` is one only on the tab `Clipboard` (`Watched::Clips`), so on the other tabs it still reaches the app in front.
- **Paste on click (`platform/hand_off.rs`, `clipboard_auto_paste`):** Since Phase 3D only for emoji, kaomoji and symbols. What comes from the history is only copied. The popover closes first, and gives the focus back if it had it. Then the dock looks every `15 ms` whether the window from before is in front. It presses `Ctrl+V` (`SendInput`, all strokes at once and marked with `OWN_KEY`) as soon as that window has been there for `30 ms` and the user holds neither `Enter` nor a modifier: a held `Enter` would repeat itself in the app. After `700 ms` it does not wait for that any longer, and lets go of the modifiers itself before `Ctrl+V`. If another window is in front by then, it presses nothing at all. What was chosen is on the clipboard in any case.
  - An app that runs as administrator takes no keys from a normal process, and Windows does not tell.
  - `GIF ↗` presses `Win+.` in the same way. There is no documented way to open its panel directly at the GIFs. What that panel loads from the network is the business of Windows; the dock itself loads nothing.

### Rule 9: What `End task` May End (`core/end_task.rs`, `platform/end_task.rs`)
- **No `taskkill.exe` and no console:** `CreateToolhelp32Snapshot` → `QueryFullProcessImageNameW` and `GetPackageFamilyName` → `OpenProcess(PROCESS_TERMINATE)` → `TerminateProcess`, on a thread of its own. An app goes with all processes of the same program or package, also those without a window. Those that have started others come first, and it looks up to three times, because some apps have a second process that starts the first one again.
- **Never:** `explorer.exe`, `ApplicationFrameHost.exe`, `rust-dock.exe` and its watchdog, `nusa.exe`, `dwm.exe`, `csrss.exe`, `winlogon.exe`, `svchost.exe`, `lsass.exe`, `smss.exe`, `services.exe`, and 25 more that Windows or all apps need (`PROTECTED`). Such an app has no `End task` in its menu at all.
- **Asked twice:** `plan` decides when the menu opens, and `is_wanted` again for each process right before it is ended, with the process already open, so that its number cannot have gone to another one meanwhile. The second answer counts, whatever the first one was.
- **An app of the Store in `ApplicationFrameHost.exe`:** Its own package is ended, never the frame, which belongs to all of these apps. In the package of Windows itself (`MicrosoftWindows.Client.*`, with the search and the keyboard on the screen), only the one process goes.
- **A web app that a browser shows (`Process::is_host`):** Its window is only asked to close (`WM_CLOSE`), because the process behind it is the whole browser. Edge can carry the package of a Store app that has started it, and still is the browser of the user, so `is_wanted` leaves out browsers when it looks for a package.
- **Programs that run something else each time** (`python.exe`, `cmd.exe`, `java.exe`, `node.exe` and others, `RUNNERS`): Only the process with the window goes. Another one of the same name may do something that nobody wants to lose.
- **An app that runs as administrator** has no `End task`: Windows does not let the dock end it (`may_end`), and nobody is offered something that does not happen.

### Rule 10: A Window on Its Way (`core/genie.rs`, `ui/genie_window.rs`, `platform/snapshot.rs`, Phase 4)
- **Its picture comes from `dwm.exe` and not from the app.** `DwmRegisterThumbnail` draws the window into a cloaked window of ours that is on no screen, and `PrintWindow(PW_RENDERFULLCONTENT)` copies that one. So an app that hangs holds up nothing, one that runs as administrator is no exception, and a window that is minimized already still has its last picture. It takes `25–60 ms` and has a thread of its own, because the call can wait up to `90 ms` while `dwm.exe` is busy.
  - Of a window that must not be copied (`SetWindowDisplayAffinity`), there is only the outline, and of one that began minimized only a small gray card. A card of glass with the icon and the name takes their place.
- **Windows tells of a minimized window when it is no longer on the screen.** `EVENT_SYSTEM_MINIMIZESTART` arrives between `10 ms` before and `35 ms` after the last frame with the window. A picture that is taken only then comes too late: the first version showed the window, nothing for one to three frames, and the whole window once more before it began to flow.
  - **A click on the dock:** Everything gets ready while the button of the mouse is down. The window is told to go only when its picture is above it.
  - **A click on `—`:** The picture is above the window as soon as it is there, while the button is still down (`GenieWindow::cover`). Both look the same, so nobody sees it, and it lets every click through. It goes `250 ms` after the button was let go if nothing has come of it. In the real frames, `16` of `16` clicks of `80` and `110 ms` had no gap at all, and `6` of `8` very quick ones of `65 ms`. The other two had one frame without the window.
  - **Without a warning** (a tap, a shortcut, a button that an app draws itself): The window has gone, and the stream joins about `0.1 s` later at a quarter of its way, and gets visible within three frames. It never shows the whole window again.
- **Where it is:** The window of the stream is above all apps and below everything that is always on top (`OverlayWindow::place_above_apps`), so it runs behind the glass and the icons of the dock, and never above the notch of Nusa, also from a window that fills the screen. `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE` lets every click through. There is never more than one stream. Several windows at once (`Win+D`, `Win+M`) go as Windows does it.
- **The glass of the dock keeps a trace.** `dwm.exe` does not blur the backdrop again when a window below it is destroyed, so the last picture stayed behind the icon as a blue haze until something else changed there. Some empty frames before the window goes are the cure (`Stage::Clearing`): `0` of `34` with a trace, and also `0` of `6` where another window cut the stream short. A change of the opacity of the glass instead still failed in 2 of 9.
- **The curve:** The picture is cut into rows. First the lower edge is pulled to the icon and the sides bend into a funnel, then the rows fall through it. Each row takes its pixels from a copy that is about as narrow as the row is on the screen, or text would flicker. All of that is one call of Direct2D per copy (`ID2D1SpriteBatch`).
- **The way back:** The window comes back below its picture shortly before that is in its place, and the picture stays until the window has painted itself. A click in the middle of the way turns it around, and the window is told once what it has to do (`Cue`).
- **Nothing stays:** The window, its swap chain and its pictures exist only from the press to the last frame.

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
│   └── watchdog.rs                     # Integration test for detached trampoline + watchdog
└── src/
    ├── lib.rs                          # Exports testable modules
    ├── main.rs                         # Entrypoint, watchdog modes, LIFO wiring, GetMessageW loop
    ├── config.rs                       # %APPDATA%\rust-dock\config.toml (live-editable + atomic save)
    ├── dock_store.rs                   # %APPDATA%\rust-dock\dock.json (atomic pinned apps store)
    ├── core/
    │   ├── mod.rs
    │   ├── geometry.rs                 # RectF (DIPs) & RectPx (pixels)
    │   ├── genie.rs                    # (Phase 4) How a window flows into its icon & back: funnel, timing, bounce, where windows were
    │   ├── events.rs                   # Unified AppEvent, UiAction & Phase 2 system/settings events
    │   ├── animation.rs                # Spring1D & cosine wave magnification math
    │   ├── app_actions.rs              # (Phase 3D) What can be done with an app or a result, for all menus & the card
    │   ├── app_identity.rs             # (Phase 3D) Which app a window belongs to: Store & web apps, profiles, private windows
    │   ├── dock_state.rs               # Pinned + running reconciliation, hover, auto-hide, popovers
    │   ├── calendar.rs                 # Pure-Rust monthly calendar grid math (zero date crates)
    │   ├── clipboard_state.rs          # (Phase 3B) The last 25 texts & 5 pictures, pins & notes, search, limits; overwritten when forgotten
    │   ├── contrast.rs                 # (Phase 3B) Luminance, hysteresis & where to look around a pane; (Phase 4) ink for each place
    │   ├── control_state.rs            # Control Center state (Wi-Fi/BT/Vol/Bright/Media)
    │   ├── dib.rs                      # (Phase 3C) Pictures of the clipboard: checked headers & thumbnails
    │   ├── drop_map.rs                 # (Phase 3B) Files above an icon: open with it, or pin beside it
    │   ├── end_task.rs                 # (Phase 3D) What "End task" may end, and what it must never touch
    │   ├── energy_saver.rs             # (Phase 3B) Switches Energy Saver & gives the thresholds back
    │   ├── input_catalog.rs            # (Phase 3C) Emoji, kaomoji & symbols: sections, search, what was used last
    │   ├── input_catalog/              #            emoji.txt, kaomoji.txt, symbols.txt (built in)
    │   ├── mixer_state.rs              # (Phase 3A) Outputs & app volumes, own changes ahead of Windows
    │   ├── open_windows.rs             # (Phase 4) All open windows by last use, and how their cards share the screen
    │   ├── osd.rs                      # (Phase 3A) Which change is worth a pill, and what it says
    │   ├── overview_state.rs           # (Phase 4) Window Overview: filter & choice
    │   ├── power_state.rs              # (Phase 3B) Battery, power mode & memory, own wishes ahead of Windows
    │   ├── spectrum.rs                 # (Phase 3A) Radix-2 FFT -> 20 bands, loudness, drums, silence, when to listen
    │   ├── text_field.rs               # (Phase 3C) One line that is typed into; a note may keep its line breaks
    │   ├── launcher_state.rs           # (Phase 2B) Fuzzy matcher, inline calculator, grid; (Phase 3D) tabs, groups & best match
    │   ├── switcher_state.rs           # (Phase 4) Alt+Tab: which window is next, and when the glass appears
    │   ├── system_catalog.rs           # (Phase 3A+) Windows settings, tools & session actions with synonyms
    │   ├── symbol.rs                   # (Phase 3A+) Names of all symbols, drawn by ui/icons_vec.rs
    │   ├── password.rs                 # (Phase 3A+) Password that is overwritten when it is dropped
    │   └── settings_state.rs           # (Phase 2B) Settings pages: presets, sliders, toggles, hotkey fields
    ├── ui/
    │   ├── mod.rs
    │   ├── theme.rs                    # Clear Liquid Glass palette, adaptive ink & DIP tokens
    │   ├── icons_vec.rs                # Crisp Direct2D vector geometry chrome icons (zero emoji)
    │   ├── painter.rs                  # Shared Direct2D glass/text/symbol/battery drawing helpers
    │   ├── list.rs                     # (Phase 3B) Scrollable list of rows, for the pages & the clipboard
    │   ├── popover.rs                  # Shared lazy PopoverWindow + Placement clamping (y >= 240 DIP)
    │   ├── dock_layout.rs              # taffy Flexbox Main Dock Pill + 3-Zone Control Island
    │   ├── glass_effect.rs             # CreateBackdropBrush -> Blur(blur_dip*DPI) -> Saturation(1.25)
    │   ├── compositor.rs               # Multi-pane Composition + D3D11/D2D1/DWrite renderer
    │   ├── shadow.rs                   # Click-through hollow PaneShadow (single & per-card tile)
    │   ├── preview_popover.rs          # DwmRegisterThumbnail live-preview popover
    │   ├── window_cards.rs             # (Phase 4) Cards with live pictures, for Alt+Tab & the overview
    │   ├── switcher_popover.rs         # (Phase 4 opt-in) Clear Glass Alt+Tab
    │   ├── overview_window.rs          # (Phase 4) Clear Glass Window Overview (Alt+` / Win+Tab) with a filter
    │   ├── genie_window.rs             # (Phase 4) Click-through window for a window that flows into its icon or out of it
    │   ├── tones.rs                    # (Phase 4) The ink for each place of a wide pane
    │   ├── control_center.rs           # Modular Liquid-Glass Control Center popover
    │   ├── control_center/
    │   │   ├── page.rs                 # (Phase 3A) Header & footer of a page around its list
    │   │   ├── wifi.rs                 # (Phase 3A) ← Wi-Fi
    │   │   ├── prompt.rs               # (Phase 3A+) Password field inside the row of a network
    │   │   ├── bluetooth.rs            # (Phase 3A+) ← Bluetooth
    │   │   ├── sound.rs                # (Phase 3A) ← Sound
    │   │   └── battery.rs              # (Phase 3B) ← Battery & Power
    │   ├── calendar_popover.rs         # Clear Liquid-Glass monthly Calendar + Notifications trigger
    │   ├── clock_face.rs               # (Phase 3B) Pixel Matrix & Flip Glass clocks of the dock & the calendar
    │   ├── clipboard_popover.rs        # (Phase 3B) Clear Glass Clipboard & Input Hub (Alt+V / Win+V)
    │   ├── clipboard_popover/
    │   │   ├── field.rs                # (Phase 3D) Search field & note
    │   │   ├── history.rs              # (Phase 3C) Rows with texts & thumbnails; Copy, Pin & Delete
    │   │   └── shelf.rs                # (Phase 3C) Emoji, kaomoji or symbols with search & sections
    │   ├── emoji.rs                    # (Phase 3C) Thread & sheets for emoji in color
    │   ├── eyedropper.rs               # (Phase 3B) Glass loupe that picks a color of the screen
    │   ├── glass_menu.rs               # Clear Glass Power Menu & App Menu (2-click Restart/Shut down/End task), also above the launcher
    │   ├── project_popover.rs          # (Phase 2B) Clear Glass Display Projection (Win+P / Alt+P)
    │   ├── launcher_popover.rs         # (Phase 2B) Centered Glass App Launcher: grid of apps, or results in two columns
    │   ├── launcher_popover/
    │   │   └── card.rs                 # (Phase 3D) What is selected, and everything that can be done with it
    │   ├── settings_window.rs          # (Phase 2B) On-demand pure-native Visual Settings GUI (0 MB closed)
    │   ├── hud_osd.rs                  # (Phase 3A) Clear Glass Volume/Mic/Brightness/Radio pill
    │   ├── wave.rs                     # (Phase 3A) The curve of the upper edge of all pills while music plays
    │   ├── glass_shape.rs              # (Phase 3C) Outline of bent glass: path of Direct2D for the composition
    │   └── wave_window.rs              # (Phase 3C) Click-through window with the glass of the dock while music bends it
    └── platform/
        ├── mod.rs
        ├── clock.rs                    # Minute-aligned local clock & date formatter (0% idle CPU)
        ├── hotkeys.rs                  # RegisterHotKey (Alt+Space, Alt+X, Alt+P, Alt+V, Alt+`) & popover KeyWatch
        ├── win_key.rs                  # (Phase 3A+ opt-in) The only keyboard hook: Win, Win+S/X/P/A/V/Tab, and Alt+Tab (Phase 4)
        ├── worker.rs                   # Lightweight background threads: with requests, or with messages
        ├── window.rs                   # PerMonitorV2 overlay HWND, SetWindowRgn, mouse Raw Input
        ├── win_tracker.rs              # SetWinEventHook + EnumWindows + DWMWA_CLOAKED + AUMID; starts & closes apps
        ├── end_task.rs                 # (Phase 3D) Ends an app with all of its processes
        ├── taskbar.rs                  # Crash-safe Shell_TrayWnd hide/restore
        ├── anim_guard.rs               # (Phase 4) Crash-safe iMinAnimate: off while the dock animates windows itself
        ├── watchdog.rs                 # Detached process that puts the taskbar & the animation back after a crash
        ├── snapshot.rs                 # (Phase 4) The picture of another window, also of a minimized one
        ├── thumbnail.rs                # (Phase 4) Live pictures of other windows (DwmRegisterThumbnail)
        ├── icons.rs                    # Background high-res icon extractor (Shell + unplated UWP)
        ├── fullscreen.rs               # Chromium/Electron-safe fullscreen + dodge-active detector
        ├── drag_drop.rs                # Files from Explorer (IDropTarget): open with an app, or pin
        ├── open_with.rs                # (Phase 3B) Starts an app with files, also a packaged one
        ├── screen.rs                   # (Phase 3B) Copies of small parts of the screen
        ├── backdrop.rs                 # (Phase 3B) Worker that measures the light around the glass
        ├── pixel_probe.rs              # (Phase 3B) Worker that reads the pixels around the pointer
        ├── tray.rs                     # Shell_NotifyIconW menu + HKCU\...\Run autostart
        ├── system_controls.rs          # Core Audio, WMI Brightness, WinRT Radio, Power, Keep Awake
        ├── wifi_scan.rs                # (Phase 3A) Native Wlanapi on-demand Wi-Fi list/connect/join/disconnect
        ├── bluetooth_devices.rs        # (Phase 3A+) Paired devices, battery, connect/disconnect of audio devices
        ├── audio_mixer.rs              # (Phase 3A) Core Audio output switcher + IAudioSessionManager2 per-app mixer
        ├── audio_events.rs             # (Phase 3A) Callbacks about outputs & sessions, OWN_CHANGE
        ├── power.rs                    # (Phase 3A) Battery, Energy Saver & display state notifications
        ├── power_vitals.rs             # (Phase 3B) Worker for Energy Saver, power mode & memory
        ├── flyout.rs                   # (Phase 3A) Guard thread that hides Windows' own volume pop-up
        ├── media.rs                    # Optional WinRT SMTC (FNV-1a artwork refresh, clean titles)
        ├── display_project.rs          # Native QueryDisplayConfig / SetDisplayConfig wrapper
        ├── launcher_index.rs           # Async Start Menu .lnk + UWP/MSIX app indexer; apps by the IDs of their windows
        ├── local_files.rs              # (Phase 3A+) Files & folders on the desktop, in Downloads & Documents
        ├── audio_wave.rs               # (Phase 3A opt-in) WASAPI Loopback + auto-sleep liquid wave DSP
        ├── clipboard.rs                # Text & pictures to and from the clipboard
        ├── clipboard_history.rs        # (Phase 3B) Hears what is copied, and skips what is private
        ├── clipboard_store.rs          # (Phase 3D) What is pinned, on the disk: one list, and a PNG for each picture
        ├── sealed.rs                   # (Phase 4) Files that only the Windows account of the user can read (DPAPI)
        ├── png.rs                      # (Phase 3D) Pictures to and from PNG with WIC
        ├── hand_off.rs                 # (Phase 3C) Ctrl+V or Win+. in the app that was in front
        └── airpods_ble.rs              # (Phase 3) Passive Apple Continuity 0x004C BLE battery parser
```
