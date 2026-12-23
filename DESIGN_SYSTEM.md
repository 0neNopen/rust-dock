# Visual Design System — `rust-dock` (Anti-AI-Slop Clear Liquid Glass)

**Design North Star:** **Yadokari** (calm macOS Dock proportions, clean glass surfaces) + **Simple Island / SupremacyUI** (ultra-clear modular floating-pill Liquid Glass Control Center, crisp 1px specular outlines, live user-tunable transparency/tint/text contrast) — harmonized along a single **Center Vertical Axis** beneath **Nusa**'s obsidian top-center notch.

---

## 1. Core Aesthetic Principles

1. **Clear Liquid Glass, Not Flat Gray and Not Neon Cyber:**
   - **You can see through it.** Lines of text, code, wallpaper clouds, and shapes behind the glass stay recognizable as soft silhouettes in their own color. White stays white and black stays black: nothing dims, lifts, or grains the view.
   - Four restrained optical layers compose every glass pane:
     1. Live backdrop: `CreateBackdropBrush` -> Gaussian blur (`glass_blur_dip`, default `3.5 DIP`, user-tunable `2.0..=8.0 DIP`) -> saturation (`1.25`). Without a live blur (`EnableTransparency = 0`, RDP, or effect failure), panes fall back to opaque (`0.96`).
     2. A breath of neutral tint (`#121218` at `10%`, user-tunable `0%..=85%` opacity via `glass_opacity` / Settings Transparency slider; optional custom tint color in Settings GUI).
     3. Pane optics: subtle vertical glass sheen (`GLASS_SHEEN`) and a crisp two-part specular edge (`GLASS_EDGE_DARK` outer 1px + `GLASS_RIM` bright inner 1px hairline).
     4. Soft **neutral black** ambient shadow (`#000000` @ `35%`, blur `18 DIP`, offset `6 DIP`) in its own click-through window (`PaneShadow`). Never a colored glow.
2. **Modular Floating Pills for Control Center (Simple Island Principle):**
   - Rather than one heavy dark rectangle, the Phase 2A Control Center is composed of **individual floating rounded glass capsules/squircles** (`radius = 16–20 DIP`, `8 DIP` gaps between cards) so wallpaper/desktop details breathe cleanly between modules and every pill catches its own crisp `1px` specular rim.
3. **Adaptive Text & Icon Contrast (`Auto | Dark | Light`):**
   - **Light mode (default on Clear/Dark glass):** Light ink (`#F5F5F7`) + thin dark outline shadow (`TEXT_SHADOW`) keeps labels sharp even when clear glass floats over pure white windows.
   - **Dark mode (for bright/frost glass tints):** Crisp dark ink (`#141418`) without heavy dark halos.
   - **Auto mode:** Switches cleanly between Dark and Light ink based on the configured tint luminance and opacity.
4. **Calm Motion (Critically Damped Springs):**
   - Hover magnification, dock slide-in/out, and popover reveal settle crisply with zero cartoon overshoot; zero animations tick at idle (`0.0%` CPU).
5. **Color Earned Through Function:**
   - Default chrome stays neutral clear glass so app icons pop naturally.
   - Semantic colors appear ONLY for live system states (Active Wi-Fi/BT pill `#0A84FF`, Charging/Screenshot badge `#30D158`, Battery warning `#FF9F0A`, Close hover `#FF453A`).

---

## 2. Strict Anti-AI-Slop Rules (Review Gate)

**BANNED — Reject any PR/commit that introduces these:**
- Default neon purple/cyan/magenta gradients on dock backgrounds, borders, or buttons. *(User-chosen tint swatches in Settings GUI are allowed, but the default theme MUST remain neutral Clear Frosted Glass.)*
- Colored outer drop-shadow glows / "RGB underglow" beneath any pill or card.
- Rainbow progress bars or decorative glowing orbs.
- Unicode emoji (`🔊`, `🔋`, `🔍`, `📁`, `⚙️`, `📶`) anywhere in UI chrome — **100% of chrome icons MUST be crisp Direct2D vector geometry** (`src/ui/icons_vec.rs`, stroke width `1.5 DIP`, round caps/joins).
- Cluttered permanent text labels under dock icons (labels appear ONLY as a single floating glass tooltip above the hovered icon).
- Raw OS/browser identifiers like `Brave.UserData.Profile8` or `.exe` in user-facing UI.

---

## 3. Color Tokens (Straight sRGB Floats for Direct2D `D2D1_COLOR_F`)

| Token | Hex / Alpha | Usage |
| :--- | :--- | :--- |
| `GLASS_TINT_DARK` | `#121218` @ `0.10` | Default clear glass tint (`glass_opacity` `0.0..=0.85`; popovers `+0.04`, tooltips `+0.06`) |
| `GLASS_TINT_ELEVATED` | `#1A1A20` @ `0.16` | Tooltip pill, elevated card surface |
| `GLASS_OPAQUE_FALLBACK` | alpha `0.96` | Fallback opacity when live blur is unavailable |
| `GLASS_EDGE_DARK` | `#000000` @ `0.35` | Outer 1px separation hairline |
| `GLASS_RIM` | `#FFFFFF` @ `0.36` / `0.12` / `0.22` | Inner 1px specular rim: top / sides / bottom |
| `GLASS_RIM_PILL_CONTROL` | `#FFFFFF` @ `0.42` / `0.18` / `0.28` | Crisp rim on ultra-clear Control Center modular pills |
| `GLASS_SHEEN` | `#FFFFFF` @ `0.06` / `0.0` / `0.025` | Vertical sheen inside the pane: top / middle / bottom |
| `SHADOW` | `#000000` @ `0.35` | Ambient shadow, blur `18 DIP`, offset `(0, 6)` |
| `GLASS_SEPARATOR` | `#000000` @ `0.16` + `#FFFFFF` @ `0.16` | Engraved divider (`height = 30 DIP`) |
| `CARD_HIGHLIGHT` / `CARD_EDGE` | `#F5F5F7` @ `0.10` / `#000000` @ `0.16` | Hovered preview/launcher/control card |
| `TEXT_PRIMARY` | `#F5F5F7` @ `1.00` | Primary light text on glass |
| `TEXT_PRIMARY_DARK` | `#141418` @ `0.95` | Primary dark ink when `text_color_mode = "dark"` (or `auto` on bright glass) |
| `TEXT_SECONDARY` | `#A1A1A6` @ `1.00` | Subtitles, secondary Control Center labels (SSID, "Off") |
| `TEXT_ON_GLASS` | `#F5F5F7` @ `0.92` | Inactive labels directly on clear glass |
| `DOT_ACTIVE` / `DOT_RUNNING` | `#F5F5F7` @ `0.95` / `0.50` | Active (`4 DIP`) / background (`3.5 DIP`) running dots |
| `ACCENT_BLUE` | `#0A84FF` @ `1.00` | Active Wi-Fi / Bluetooth toggle badge, active slider fill, Launcher focus ring |
| `ACCENT_GREEN` | `#30D158` @ `1.00` | Charging battery, Screenshot badge, healthy AirPods ring |
| `ACCENT_AMBER` | `#FF9F0A` @ `1.00` | Battery `< 30%` warning |
| `ACCENT_RED` | `#FF453A` @ `1.00` | Close hover / critical battery `< 15%` |

**Default Backdrop Effect:** `BACKDROP_BLUR = 3.5 DIP` (user-tunable `2.0..=8.0 DIP`, multiplied by DPI scale) and `BACKDROP_SATURATION = 1.25`.

---

## 4. Center-Axis Geometry & Proportions (Logical DIPs)

```text
    ╭─────────┬──────────────────────────┬──────────╮  ╭─────────────────╮
    │ [⊞ App] │  [Pinned Apps]  │ [Open] │  (wave)  │  │  Wi-Fi · Vol · ≡ │
    ╰─────────┴──────────────────────────┴──────────╯  ╰─────────────────╯
                  Main Dock Pill        <-- 10 DIP --> Mini Control Island
                                         (detached)    (no wave wobble!)
```

| Dimension | Default Value (DIPs) | Notes |
| :--- | :--- | :--- |
| `DOCK_PILL_HEIGHT` | `62.0` | Balanced macOS-grade height on 1920×1200 |
| `DOCK_BOTTOM_MARGIN` | `6.0` *(configurable `0.0..=24.0`)* | Grounded close to bottom bezel when Windows taskbar is hidden (uses `10.0` min clearance only if an always-visible taskbar sits below, or user value) |
| `DOCK_CORNER_RADIUS` | `20.0` | Smooth squircle-like rounded pill |
| `CONTROL_ISLAND_GAP` | `10.0` | Horizontal gap between Main Dock Pill and Detached Mini Control Island |
| `CONTROL_ISLAND_HEIGHT` | `62.0` | Matches Main Dock Pill height exactly for clean horizontal alignment |
| `ICON_BASE_SIZE` / `MAX` | `44.0` / `62.0` (`1.41×`) | Crisp icon resting/magnified size (`MAGNIFY_RADIUS = 110.0`) |
| `LAUNCHER_ICON_SIZE` | `38.0` (inside `44.0` slot) | Monochrome vector grid icon on far-left of Main Dock Pill; subtle hover highlight, no wave displacement |
| `CONTROL_CENTER_WIDTH` | `348.0` | Compact modular two-column pill grid centered above Dock (`gap = 8 DIP` between cards, `y >= 240 DIP`) |
| `CONTROL_PILL_RADIUS` | `18.0` (sliders: full pill `h/2`) | Crisp Liquid Glass capsules matching Simple Island aesthetic |
| `LAUNCHER_WIDTH × MAX_H` | `580.0 × 440.0` | Centered Liquid Glass search + app grid (`y >= 240 DIP`, clamped cleanly above Dock) |
| `SETTINGS_WINDOW_SIZE` | `720.0 × 520.0` | Clean two-pane window (`190 DIP` left sidebar + scrollable right panel + live preview card) |

### Typography
- **Font Family:** `Segoe UI Variable Text` (`Segoe UI` fallback).
- **Antialiasing:** `D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE` on all transparent composition surfaces.
- **Numeric Readouts:** Enable `DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES` (`tnum`) for Battery %, sliders, Transparency %, and Launcher math results.
- **Truncation:** DirectWrite `CreateEllipsisTrimmingSign` (`…`) on every title, SSID, and app label.

---

## 5. Visual Verification Gate

Every UI milestone MUST capture cropped desktop screenshots over **white**, **dark**, and **colorful** backgrounds alongside active `nusa.exe`, verifying:
1. Clear frosted glass with recognizable blurred silhouettes, crisp `1px` specular rims, zero gray mud, zero grain, zero AI-slop.
2. Grounded bottom spacing (`bottom_margin_dip = 6.0` with taskbar hidden) + zero wobble on Detached Mini Control Island during dock wave hover.
3. Modular Control Center pills, App Launcher grid/search, and Settings GUI render crisply at 100%, 125%, and 150% DPI with zero clipping and strict `y >= 240 DIP` Nusa clearance.
