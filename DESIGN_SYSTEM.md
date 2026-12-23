# Visual Design System — `rust-dock` (Anti-AI-Slop Glassmorphism)

**Design North Star:** **Yadokari** (clear frosted/liquid glass, calm spacing, authentic macOS Dock proportions) harmonized to coexist beside **Nusa**'s deep obsidian top-center notch on Windows 11 Dark Mode.

---

## 1. Core Aesthetic Principles

1. **Clear Frosted Glass, Not Flat Gray and Not Neon Cyber:**
   - **You can see through it.** Lines of text, code and shapes behind the glass stay recognizable as soft silhouettes in their own color. White stays white and black stays black: nothing dims, lifts or grains the view.
   - The glass feels physically suspended above the wallpaper through **four restrained layers**:
     1. Live backdrop: `CreateBackdropBrush` -> Gaussian blur (`3.5 DIP`) -> saturation (`1.25`). Without a live blur ("Transparency effects" off, remote session, no effect support), the pane is opaque (`0.96`) instead of a clear hole.
     2. A breath of neutral tint (`#121218` at `10%`, set by `glass_opacity`; `0.0` is pure blurred glass).
     3. Optics inside the pane: a very faint vertical sheen and a two-part edge (dark outer hairline, bright inner specular rim).
     4. A soft **neutral black** ambient shadow (`#000000` at `35%`, blur `18 DIP`, offset `6 DIP`). It lives in its own click-through window, so the dock's window region stays tight. Never a colored glow.
   - **Marks bring their own contrast.** The glass never gets darker for the sake of white text. Text, the close cross, dots and the drop indicator carry a thin dark shadow that closes their outline, so they stay sharp on a white window and look unchanged on a dark one.
2. **Calm Motion (Critically Damped Springs):**
   - Hover magnification, dock slide-in/out, and popover reveal use critically damped spring physics (smooth acceleration, crisp zero-overshoot settle).
   - When settled, zero animations tick (`0%` CPU / `0` GPU commits).
3. **Color Earned Through Function:**
   - App icons themselves already bring rich color to the dock — therefore the dock container, tooltips, and chrome MUST remain **neutral clear glass** so the user's app icons pop naturally!
   - Semantic colors appear ONLY where they convey real system state (Control Center toggles, battery/thermal alerts, AirPods battery rings).

---

## 2. Strict Anti-AI-Slop Rules (Review Gate)

**BANNED — Reject any PR/commit that introduces these:**
- Neon purple/cyan/magenta gradients on dock backgrounds, borders, or buttons.
- Colored outer drop-shadow glows / "RGB underglow" beneath the dock.
- Rainbow progress bars or decorative glowing orbs.
- Unicode emoji (`🔊`, `🔋`, `🔍`, `📁`) anywhere in UI chrome — **100% of chrome icons MUST be crisp Direct2D vector geometry** (stroke width `1.5 DIP`, round caps/joins) or monochrome `Segoe Fluent Icons`.
- Cluttered permanent text labels under dock icons (labels appear ONLY as a single floating glass tooltip above the hovered icon).
- Displaying raw OS/browser identifiers like `Brave.UserData.Profile8` or `.exe` in user-facing UI.

---

## 3. Color Tokens (Straight sRGB Floats for Direct2D `D2D1_COLOR_F`)

| Token | Hex / Alpha | Usage |
| :--- | :--- | :--- |
| `GLASS_TINT_DARK` | `#121218` @ `0.10` | Primary glass tint over the blurred backdrop (Dock, Menu Wings, Spotlight, Control Center). `glass_opacity`, `0.0..=0.85`; popovers use `+0.04` (`0.14`) |
| `GLASS_TINT_ELEVATED` | `#1A1A20` @ `0.16` | Tooltip pill, active Control Center card (`glass_opacity + 0.06`) |
| `GLASS_OPAQUE_FALLBACK` | alpha `0.96` | Every tint without a live blur |
| `GLASS_EDGE_DARK` | `#000000` @ `0.35` | Outer 1px separation hairline |
| `GLASS_RIM` | `#FFFFFF` @ `0.36` / `0.12` / `0.22` | Inner 1px specular rim: top / sides / bottom |
| `GLASS_SHEEN` | `#FFFFFF` @ `0.06` / `0.0` / `0.025` | Vertical sheen inside the pane: top / middle / bottom |
| `SHADOW` | `#000000` @ `0.35` | Ambient shadow, blur `18 DIP`, offset `(0, 6)` |
| `GLASS_SEPARATOR` | `#000000` @ `0.16` + `#FFFFFF` @ `0.16` | Engraved divider between pinned apps and running apps: a dark and a light 1px line (`height = 30 DIP`) |
| `CARD_HIGHLIGHT` / `CARD_EDGE` | `#F5F5F7` @ `0.10` / `#000000` @ `0.16` | Preview card under the pointer: light film with a dark 1px edge |
| `TEXT_SHADOW` | `#000000` @ `0.60` below, `0.55` sides and top, `0.30` corners | Eight copies of the text, each moved by `1 DIP`, below every line of text |
| `CROSS_SHADOW` | `#000000` @ `0.55` | Close cross, `0.75 DIP` wider on each side |
| `MARK_SHADOW` | `#000000` @ `0.45` | Ring of `0.75 DIP` around dots and the drop indicator |
| `TEXT_PRIMARY` | `#F5F5F7` @ `1.00` | App tooltips, active Spotlight query, primary labels |
| `TEXT_SECONDARY` | `#A1A1A6` @ `1.00` | Subtitles, secondary Control Center labels |
| `TEXT_ON_GLASS` | `#F5F5F7` @ `0.92` | Inactive titles directly on glass (previews), where a fixed gray could vanish |
| `TEXT_TERTIARY` | `#6E6E73` @ `1.00` | Placeholder hints, muted status |
| `DOT_ACTIVE` | `#F5F5F7` @ `0.95` | Focused foreground running app indicator dot (`4 DIP`) |
| `DOT_RUNNING` | `#F5F5F7` @ `0.50` | Background running app indicator dot (`3.5 DIP`) |
| `ACCENT_BLUE` | `#0A84FF` @ `1.00` | Active Wi-Fi / Bluetooth / Spotlight selected row tint (`@ 0.22` bg) |
| `ACCENT_GREEN` | `#30D158` @ `1.00` | Charging battery / AirPods healthy ring |
| `ACCENT_AMBER` | `#FF9F0A` @ `1.00` | Battery `< 30%` / RAM `>= 80%` warning |
| `ACCENT_RED` | `#FF453A` @ `1.00` | Destructive close hover / critical battery `< 15%` |

**Backdrop effect:** `BACKDROP_BLUR = 3.5` DIP (standard deviation, multiplied by the DPI scale; keep it within `3.0..=5.0`: below, the desktop competes with labels, above, dark code melts into one color) and `BACKDROP_SATURATION = 1.25`.

---

## 4. Dock Geometry, Proportions & Magnification Math (Logical DIPs)

```text
                 [ Brave ]               <-- Floating Glass Tooltip (only on hover, y = icon_top - 32)
              ┌───┐
        ┌──┐  │   │  ┌──┐     │  ┌──┐    <-- Magnified icon rises cleanly ABOVE the glass pill!
   ╭────┼──┼──┼───┼──┼──┼─────┼──┼──┼────╮  <-- Top specular rim (r = 20 DIP)
   │    └──┘  └───┘  └──┘     │  └──┘    │  <-- Frosted Glass Pill (h = 62 DIP, bottom margin = 10 DIP)
   │     •      •             │    •     │  <-- Active/Running indicator dots (4 DIP from bottom)
   ╰─────────────────────────────────────╯
```

| Dimension | Default Value (DIPs) | Notes |
| :--- | :--- | :--- |
| `DOCK_PILL_HEIGHT` | `62.0` | Compact, balanced on 1920×1200 (16:10) |
| `DOCK_BOTTOM_MARGIN` | `10.0` | Floating clearance above the screen bottom, or above an always-visible taskbar |
| `DOCK_CORNER_RADIUS` | `20.0` | Smooth squircle-like rounded pill |
| `DOCK_PAD_X` | `12.0` | Horizontal breathing room inside pill |
| `ICON_BASE_SIZE` | `44.0` | Crisp icon resting size |
| `ICON_MAX_SIZE` | `62.0` | Peak hover magnification (`1.41×`, configurable `1.0..=1.6`) |
| `ICON_GAP` | `8.0` | Base spacing between icons |
| `MAGNIFY_RADIUS` | `110.0` | Cosine falloff radius (`cos(π * d / R) * 0.5 + 0.5`) affecting `±2` neighbors |
| `DOT_SIZE_ACTIVE` / `DOT_SIZE_RUNNING` | `4.0` / `3.5` | Centered beneath each running icon |
| `PREVIEW_CARD_W × H` | `200.0 × 132.0` | Live `DwmRegisterThumbnail` preview card above dock |

### Typography
- **Font Family:** `Segoe UI Variable` (`Segoe UI` fallback).
- **Antialiasing:** `D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE` (mandatory on premultiplied glass surfaces).
- **Numeric Readouts:** Enable `DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES` (`tnum`) for clocks, battery %, and Spotlight math results.
- **Truncation:** Always attach DirectWrite `CreateEllipsisTrimmingSign` (`…`) so window titles never clip mid-character or collide with close buttons.

---

## 5. Visual Verification Gate

Every UI milestone MUST capture cropped desktop screenshots of the live rendered overlay (resting dock, magnified hover + tooltip, live window preview popover, and coexistence alongside Nusa) and inspect actual pixels to verify:
1. Smooth rounded glass corners. Text and code behind the pill are visible as soft silhouettes, over a white page and over a dark editor: no gray box, no haze, no noise. Labels, `×` and dots stay readable on both.
2. Magnified icons rise cleanly above the glass top edge without clipping.
3. Zero text/button overlap across 100%, 125%, and 150% DPI.
4. Zero AI-slop artifacts (no neon glow, no emoji chrome, no harsh jagged `SetWindowRgn` clipping on curves).
