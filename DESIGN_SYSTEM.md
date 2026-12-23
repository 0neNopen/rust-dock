# Visual Design System — `rust-dock` (Anti-AI-Slop Glassmorphism)

**Design North Star:** **Yadokari** (crisp dark frosted/liquid glass, calm spacing, authentic macOS Dock proportions) harmonized to coexist beside **Nusa**'s deep obsidian top-center notch on Windows 11 Dark Mode.

---

## 1. Core Aesthetic Principles

1. **Tactile Frosted Glass, Not Flat Gray and Not Neon Cyber:**
   - The glass dock feels physically suspended above the wallpaper through **three restrained layers**:
     1. Live blurred backdrop (`Windows.UI.Composition` `HostBackdropBrush` / Acrylic blur).
     2. Dark tinted glass fill (`#101014` at `62%` opacity over blur — readable over both dark code editors and bright wallpapers).
     3. Crisp **specular top-rim light** (1px top inner highlight `#FFFFFF` at `16%` opacity tapering to `8%` hairline around the pill perimeter) — giving real optical edge depth without heavy shadows or glowing halos.
2. **Calm Motion (Critically Damped Springs):**
   - Hover magnification, dock slide-in/out, and popover reveal use critically damped spring physics (smooth acceleration, crisp zero-overshoot settle).
   - When settled, zero animations tick (`0%` CPU / `0` GPU commits).
3. **Color Earned Through Function:**
   - App icons themselves already bring rich color to the dock — therefore the dock container, tooltips, and chrome MUST remain **neutral frosted obsidian** so the user's app icons pop naturally!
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
| `GLASS_TINT_DARK` | `#101014` @ `0.62` | Primary frosted glass tint over `HostBackdropBrush` (Dock, Menu Wings, Spotlight, Control Center) |
| `GLASS_TINT_ELEVATED` | `#1A1A20` @ `0.78` | Hovered tile, tooltip pill, active Control Center card |
| `GLASS_BORDER_TOP` | `#FFFFFF` @ `0.18` | Specular top-rim 1px inner light catch |
| `GLASS_BORDER_HAIRLINE` | `#FFFFFF` @ `0.09` | Perimeter 1px glass edge stroke |
| `GLASS_SEPARATOR` | `#FFFFFF` @ `0.14` | 1px vertical divider between pinned apps and running apps (`height = 30 DIP`) |
| `TEXT_PRIMARY` | `#F5F5F7` @ `1.00` | App tooltips, active Spotlight query, primary labels |
| `TEXT_SECONDARY` | `#A1A1A6` @ `1.00` | Subtitles, secondary Control Center labels |
| `TEXT_TERTIARY` | `#6E6E73` @ `1.00` | Placeholder hints, muted status |
| `DOT_ACTIVE` | `#F5F5F7` @ `0.95` | Focused foreground running app indicator dot (`4 DIP`) |
| `DOT_RUNNING` | `#8E8E93` @ `0.70` | Background running app indicator dot (`3.5 DIP`) |
| `ACCENT_BLUE` | `#0A84FF` @ `1.00` | Active Wi-Fi / Bluetooth / Spotlight selected row tint (`@ 0.22` bg) |
| `ACCENT_GREEN` | `#30D158` @ `1.00` | Charging battery / AirPods healthy ring |
| `ACCENT_AMBER` | `#FF9F0A` @ `1.00` | Battery `< 30%` / RAM `>= 80%` warning |
| `ACCENT_RED` | `#FF453A` @ `1.00` | Destructive close hover / critical battery `< 15%` |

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
| `DOCK_BOTTOM_MARGIN` | `10.0` | Floating clearance above screen bottom |
| `DOCK_CORNER_RADIUS` | `20.0` | Smooth squircle-like rounded pill |
| `DOCK_PAD_X` | `12.0` | Horizontal breathing room inside pill |
| `ICON_BASE_SIZE` | `44.0` | Crisp icon resting size |
| `ICON_MAX_SIZE` | `62.0` | Peak hover magnification (`1.41×`, configurable `1.0..=1.6`) |
| `ICON_GAP` | `8.0` | Base spacing between icons |
| `MAGNIFY_RADIUS` | `110.0` | Cosine falloff radius (`cos(π * d / R) * 0.5 + 0.5`) affecting `±2` neighbors |
| `DOT_SIZE` | `4.0` | Centered beneath each running icon |
| `PREVIEW_CARD_W × H` | `200.0 × 132.0` | Live `DwmRegisterThumbnail` preview card above dock |

### Typography
- **Font Family:** `Segoe UI Variable` (`Segoe UI` fallback).
- **Antialiasing:** `D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE` (mandatory on premultiplied glass surfaces).
- **Numeric Readouts:** Enable `DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES` (`tnum`) for clocks, battery %, and Spotlight math results.
- **Truncation:** Always attach DirectWrite `CreateEllipsisTrimmingSign` (`…`) so window titles never clip mid-character or collide with close buttons.

---

## 5. Visual Verification Gate

Every UI milestone MUST capture cropped desktop screenshots of the live rendered overlay (resting dock, magnified hover + tooltip, live window preview popover, and coexistence alongside Nusa) and inspect actual pixels to verify:
1. Smooth rounded glass corners with live blurred desktop visible behind the pill.
2. Magnified icons rise cleanly above the glass top edge without clipping.
3. Zero text/button overlap across 100%, 125%, and 150% DPI.
4. Zero AI-slop artifacts (no neon glow, no emoji chrome, no harsh jagged `SetWindowRgn` clipping on curves).
