//! Dock geometry: app icons between the launcher and the island, plus
//! hit-testing.
//!
//! Coordinates are DIPs inside the overlay canvas, whose bottom edge is the
//! bottom of the primary monitor, or the top of a visible taskbar.
//!
//! The pill never changes its width. The magnification wave takes its room from the
//! narrow gaps between the icons, which close up while it passes. So the launcher
//! and the island stay exactly where they are, and the whole row stays centered on
//! the screen. To keep them there to the last pixel, only the apps are laid out with
//! their current sizes, and all else as if the pointer was somewhere else.

use taffy::prelude::*;

use crate::config::{Config, ControlPillStyle};
use crate::core::animation::{largest_growth, magnified_sizes_at};
use crate::core::dock_state::{DockState, DockTarget, Popover, ICON_REST};
use crate::core::drop_map::{DropApp, DropMap};
use crate::core::geometry::{RectF, RectPx};
use crate::core::settings_state::Slider;
use crate::ui::theme;

/// Free space kept between the row and the monitor edges.
const SCREEN_MARGIN: f32 = 8.0;
const MAX_MAGNIFICATION: f32 = 1.6;
const DROP_INDICATOR_WIDTH: f32 = 2.0;
const DROP_INDICATOR_HEIGHT: f32 = 38.0;
/// Height of the strip that wakes a hidden dock, in physical pixels. The pointer
/// stops at the edge of the screen, so it cannot jump over this strip.
pub const EDGE_STRIP_PX: i32 = 2;
/// Extra width of that strip on each side of the row.
const EDGE_STRIP_OVERHANG: f32 = 40.0;

/// The least space between an icon and a popover that a click has opened.
const WAVE_CLEARANCE: f32 = 2.0;

/// The Mini Control & Status Island: up to four buttons side by side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IslandFrame {
    pub style: ControlPillStyle,
    /// The hidden tray icons.
    pub tray: bool,
    /// Wi-Fi, volume and the Control Center.
    pub controls: bool,
    /// The width of the battery at scale 1. `None` without one.
    pub battery: Option<f32>,
    /// The width of the time and the date at scale 1. `None` without a clock.
    pub clock: Option<f32>,
}

/// How wide the parts of the island get at scale 1, whatever they show. So the dock never
/// moves because of a new minute or another percentage.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct IslandRoom {
    /// The time and the date.
    pub clock: f32,
    /// The battery with its percentage. `None` on a PC without one.
    pub battery: Option<f32>,
}

/// Everything about the dock that does not depend on the apps in it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DockFrame {
    pub scale: f32,
    /// `bottom_margin_dip`. The scale does not change it.
    pub bottom_margin: f32,
    /// The canvas ends at a visible taskbar and not at the edge of the screen.
    pub above_taskbar: bool,
    /// Size of the icon under the pointer, relative to its resting size.
    pub magnification: f32,
    pub launcher: bool,
    pub island: Option<IslandFrame>,
}

impl DockFrame {
    pub fn of(config: &Config, above_taskbar: bool, room: IslandRoom) -> Self {
        let island = IslandFrame {
            style: config.control_pill_style,
            tray: config.show_tray_button,
            controls: config.enable_control_center,
            battery: room.battery.filter(|_| config.show_dock_battery),
            clock: config.show_clock.then_some(room.clock),
        };
        let has_text = island.battery.is_some() || island.clock.is_some();
        let has_zones = island.tray || island.controls || has_text;
        Self {
            scale: config.scale,
            bottom_margin: config.bottom_margin_dip,
            above_taskbar,
            magnification: if config.magnification_enabled {
                config.magnification_scale
            } else {
                1.0
            },
            launcher: config.enable_launcher,
            island: has_zones.then_some(island),
        }
    }

    /// Whether the other one differs at most in the width of its clock. Then only the pills
    /// have to move, and what is open above them can stay.
    pub fn differs_only_in_the_clock(&self, other: &Self) -> bool {
        let without_width = |mut frame: Self| {
            if let Some(clock) = frame.island.as_mut().and_then(|x| x.clock.as_mut()) {
                *clock = 0.0;
            }
            frame
        };
        without_width(*self) == without_width(*other)
    }

    /// Space between the dock and the bottom of the canvas.
    fn margin(&self) -> f32 {
        if self.above_taskbar {
            self.bottom_margin.max(theme::TASKBAR_CLEARANCE)
        } else {
            self.bottom_margin
        }
    }

    /// Height of the overlay canvas that fits the tallest icon and its tooltip.
    pub fn canvas_height(&self) -> f32 {
        let tallest =
            theme::ICON_BOTTOM_INSET + ICON_REST * MAX_MAGNIFICATION + theme::TOOLTIP_RISE + 4.0;
        (self.margin() + tallest * self.scale).ceil()
    }

    /// The same for the largest dock that the settings allow.
    pub fn max_canvas_height() -> f32 {
        let mut config = Config::default();
        for slider in [Slider::Scale, Slider::BottomMargin] {
            slider.set_share(&mut config, 1.0);
        }
        Self::of(&config, true, IslandRoom::default()).canvas_height()
    }
}

/// What tells below an icon how many windows its app has, up to three of them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dots {
    pub count: usize,
    /// The middle of all of them.
    pub cx: f32,
    pub cy: f32,
    pub diameter: f32,
    /// From the middle of one to that of the next.
    pub step: f32,
    pub focused: bool,
}

impl Dots {
    /// The middle of each one, from left to right. With a step of whole pixels, they all
    /// look the same.
    pub fn centers(&self, step: f32) -> impl Iterator<Item = f32> {
        let first = self.cx - (self.count - 1) as f32 * step / 2.0;
        (0..self.count).map(move |index| first + index as f32 * step)
    }
}

/// One of the buttons on the island.
#[derive(Debug, Clone, PartialEq)]
pub struct Zone {
    pub target: DockTarget,
    /// As high as the pill, and up to the dividers beside it.
    pub area: RectF,
    /// Its symbols, or the box for the battery or the text of the clock.
    pub content: Vec<RectF>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IslandLayout {
    pub area: RectF,
    /// The area is a pill of its own and not the right end of the dock.
    pub detached: bool,
    /// From left to right.
    pub zones: Vec<Zone>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DockLayoutSnapshot {
    /// The requested scale, reduced when the row would not fit the monitor.
    pub scale: f32,
    pub pill: RectF,
    pub launcher: Option<RectF>,
    pub icons: Vec<RectF>,
    /// The same without the wave, for files that are dropped.
    pub rest_icons: Vec<RectF>,
    /// Engraved lines between the launcher, pinned apps, running apps and the
    /// zones of the island.
    pub dividers: Vec<RectF>,
    pub island: Option<IslandLayout>,
    pub dots: Vec<Option<Dots>>,
    pub tooltip: Option<RectF>,
    pub drop_indicator: Option<RectF>,
    /// Around the app that would open the files that are held above it.
    pub drop_ring: Option<RectF>,
    /// Where the icon that is being dragged floats.
    pub drag_icon: Option<(usize, RectF)>,
    margin: f32,
    above_taskbar: bool,
    viewport_h: f32,
}

/// What a pill holds.
#[derive(Debug, Clone, Copy)]
enum Part {
    Launcher,
    App,
    /// Belongs to this zone of the island.
    Zone(DockTarget),
    Divider,
    /// Between pinned and running apps. It moves with them.
    AppDivider,
}

/// How the apps share their part of the row.
struct Spread {
    /// The gaps between the icons, and before and after them.
    slots: f32,
    /// The width of each gap while the icons rest.
    gap: f32,
    /// How much larger all icons can be together.
    room: f32,
    /// Size of the icon under the pointer.
    peak: f32,
}

impl Spread {
    fn new(count: usize, pinned: usize, magnification: f32) -> Self {
        let has_divider = pinned > 0 && pinned < count;
        let slots = (count + 1 + usize::from(has_divider)) as f32;
        let growth = ICON_REST * (magnification - 1.0).max(0.0);
        let wave = largest_growth(
            count,
            ICON_REST,
            ICON_REST + growth,
            theme::ICON_GAP,
            theme::MAGNIFY_RADIUS,
        );
        let wanted = theme::WAVE_GAP + wave / slots;
        let gap = wanted.clamp(theme::ICON_GAP, theme::ICON_GAP_MAX);
        // A few narrow gaps have no room for a large wave.
        let room = (gap - theme::WAVE_GAP_MIN) * slots;
        let share = if wave > room { room / wave } else { 1.0 };
        Self {
            slots,
            gap,
            room,
            peak: ICON_REST + growth * share,
        }
    }
}

/// The parts of a pill from left to right, with unscaled lengths.
struct Strip {
    /// Each part with the space before it, its width and its height.
    parts: Vec<(Part, f32, f32, f32)>,
    /// The space after the last part.
    end: f32,
    /// The space between two app icons.
    icon_gap: f32,
}

impl Strip {
    fn new(end: f32) -> Self {
        Self {
            parts: Vec::new(),
            end,
            icon_gap: theme::ICON_GAP,
        }
    }

    fn width(&self) -> f32 {
        let parts = self.parts.iter().map(|(_, gap, width, _)| gap + width);
        (parts.sum::<f32>() + self.end).max(theme::DOCK_PILL_HEIGHT)
    }

    /// Adds a square part.
    fn push(&mut self, part: Part, gap: f32, size: f32) {
        self.parts.push((part, gap, size, size));
    }

    fn push_divider(&mut self, part: Part, gap: f32) {
        let height = theme::SEPARATOR_HEIGHT;
        self.parts.push((part, gap, 1.0, height));
    }

    /// Adds the zones of the island, with dividers between them.
    fn push_island(&mut self, island: &IslandFrame) {
        const PAD: f32 = theme::ZONE_PAD_X;
        const GAP: f32 = theme::CONTROL_ICON_GAP;
        const ICON: f32 = theme::CONTROL_ICON_SIZE;
        let mut zones = Vec::new();
        if island.tray {
            const SIDE: f32 = theme::TRAY_ICON_SIZE;
            zones.push((DockTarget::Tray, vec![(PAD, SIDE, SIDE)]));
        }
        if island.controls {
            let icons = [PAD, GAP, GAP].map(|gap| (gap, ICON, ICON));
            zones.push((DockTarget::Controls, icons.to_vec()));
        }
        let boxes = [
            (DockTarget::Battery, island.battery),
            (DockTarget::Clock, island.clock),
        ];
        for (target, width) in boxes {
            zones.extend(width.map(|width| (target, vec![(PAD, width, ICON_REST)])));
        }
        for (index, (target, content)) in zones.into_iter().enumerate() {
            if index > 0 {
                self.push_divider(Part::Divider, PAD);
            }
            let parts = content.into_iter();
            let parts = parts.map(|(gap, w, h)| (Part::Zone(target), gap, w, h));
            self.parts.extend(parts);
        }
        self.end = PAD;
    }

    /// Adds the app icons with their current sizes. While the wave passes, all
    /// gaps close up by the same amount, so that nothing else moves.
    fn push_apps(&mut self, sizes: &[f32], pinned: usize, magnification: f32) {
        let spread = Spread::new(sizes.len(), pinned, magnification);
        let growth: f32 = sizes.iter().map(|size| size - ICON_REST).sum();
        // Icons can be larger than any wave, if the magnification was just turned
        // down, or if springs go too far.
        let share = if growth > spread.room {
            spread.room / growth
        } else {
            1.0
        };
        let gap = spread.gap - growth * share / spread.slots;
        self.icon_gap = gap;

        // The ends of the pill have a gap as well, on top of their padding.
        const PADDING: f32 = theme::DOCK_PAD_X - theme::ICON_GAP;
        let mut before = PADDING + gap;
        if !self.parts.is_empty() {
            self.push_divider(Part::Divider, theme::ICON_GAP);
            before = gap;
        }
        for (index, size) in sizes.iter().enumerate() {
            if index == pinned && index > 0 {
                self.push_divider(Part::AppDivider, gap);
            }
            let size = ICON_REST + (size - ICON_REST) * share;
            self.push(Part::App, before, size);
            before = gap;
        }
        self.end = PADDING + gap;
    }

    /// A pill is at least as wide as it is high. Moves short content to the middle.
    fn center(&mut self) {
        let parts = self.parts.iter().map(|(_, gap, width, _)| gap + width);
        let free = theme::DOCK_PILL_HEIGHT - parts.sum::<f32>() - self.end;
        if let Some(first) = self.parts.first_mut().filter(|_| free > 0.0) {
            first.1 += free / 2.0;
            self.end += free / 2.0;
        }
    }
}

/// The dock without a detached island.
fn dock_strip(sizes: &[f32], pinned: usize, frame: &DockFrame) -> Strip {
    let mut strip = Strip::new(theme::DOCK_PAD_X);
    if frame.launcher {
        strip.push(Part::Launcher, theme::DOCK_PAD_X, ICON_REST);
    }
    if !sizes.is_empty() {
        strip.push_apps(sizes, pinned, frame.magnification);
    }
    if let Some(island) = frame.island.filter(|island| !is_detached(island)) {
        if !strip.parts.is_empty() {
            // The end of the pill has moved away.
            let gap = strip.end - theme::DOCK_PAD_X + theme::ICON_GAP;
            strip.push_divider(Part::Divider, gap);
        }
        strip.push_island(&island);
    }
    strip.center();
    strip
}

fn is_detached(island: &IslandFrame) -> bool {
    island.style == ControlPillStyle::Detached
}

#[derive(Default)]
struct Row {
    scale: f32,
    pill: RectF,
    launcher: Option<RectF>,
    icons: Vec<RectF>,
    /// Between two neighboring icons, right now.
    icon_gap: f32,
    dividers: Vec<RectF>,
    app_divider: Option<RectF>,
    island: Option<IslandLayout>,
}

/// Lays out the row with the given unscaled icon sizes.
fn layout_row(
    sizes: &[f32],
    pinned: usize,
    frame: &DockFrame,
    (viewport_w, viewport_h): (f32, f32),
    slide: f32,
) -> Row {
    let mut strips = vec![dock_strip(sizes, pinned, frame)];
    let detached = frame.island.filter(is_detached);
    if let Some(island) = &detached {
        let mut strip = Strip::new(0.0);
        strip.push_island(island);
        strip.center();
        strips.push(strip);
    }
    let gaps = theme::CONTROL_ISLAND_GAP * (strips.len() - 1) as f32;
    let total = strips.iter().map(Strip::width).sum::<f32>() + gaps;
    let fit = (viewport_w - 2.0 * SCREEN_MARGIN) / total;
    let s = frame.scale.min(fit).max(0.1);

    // Leaves with definite sizes cannot fail to lay out.
    const VALID: &str = "a tree with definite sizes is always valid";
    let mut tree: TaffyTree<()> = TaffyTree::with_capacity(sizes.len() + 16);
    tree.disable_rounding();
    let pills: Vec<_> = strips
        .iter()
        .map(|strip| {
            let leaf = |(_, gap, w, h): &(Part, f32, f32, f32)| {
                let style = Style {
                    size: Size {
                        width: length(w * s),
                        height: length(h * s),
                    },
                    margin: Rect {
                        left: length(gap * s),
                        right: zero(),
                        top: zero(),
                        // Icons stand on a common baseline and grow upwards. All
                        // else is centered on icons at rest.
                        bottom: length(((ICON_REST - h) / 2.0).max(0.0) * s),
                    },
                    flex_shrink: 0.0,
                    ..Default::default()
                };
                tree.new_leaf(style).expect(VALID)
            };
            let leaves: Vec<_> = strip.parts.iter().map(leaf).collect();
            let style = Style {
                display: Display::Flex,
                align_items: Some(AlignItems::FlexEnd),
                padding: Rect {
                    left: zero(),
                    right: zero(),
                    top: zero(),
                    bottom: length(theme::ICON_BOTTOM_INSET * s),
                },
                size: Size {
                    width: length(strip.width() * s),
                    height: length(theme::DOCK_PILL_HEIGHT * s),
                },
                flex_shrink: 0.0,
                ..Default::default()
            };
            tree.new_with_children(style, &leaves).expect(VALID)
        })
        .collect();
    let style = Style {
        display: Display::Flex,
        gap: Size {
            width: length(theme::CONTROL_ISLAND_GAP * s),
            height: zero(),
        },
        ..Default::default()
    };
    let root = tree.new_with_children(style, &pills).expect(VALID);
    tree.compute_layout(root, Size::MAX_CONTENT).expect(VALID);

    let place = |node: NodeId, parent: &RectF| {
        let layout = tree.layout(node).expect(VALID);
        RectF::new(
            parent.x + layout.location.x,
            parent.y + layout.location.y,
            layout.size.width,
            layout.size.height,
        )
    };
    let margin = frame.margin();
    let hidden_by = (theme::DOCK_PILL_HEIGHT + ICON_REST * (MAX_MAGNIFICATION - 1.0)) * s + margin;
    let origin = RectF {
        x: (viewport_w - total * s) / 2.0,
        y: viewport_h - margin - theme::DOCK_PILL_HEIGHT * s + slide * hidden_by,
        ..Default::default()
    };
    let mut row = Row {
        scale: s,
        pill: place(pills[0], &origin),
        icon_gap: strips[0].icon_gap * s,
        ..Default::default()
    };
    let mut zones: Vec<Zone> = Vec::new();
    for (strip, pill) in strips.iter().zip(&pills) {
        let parent = place(*pill, &origin);
        // Where the next zone begins.
        let mut left = parent.x;
        let leaves = tree.children(*pill).expect(VALID);
        for ((part, ..), leaf) in strip.parts.iter().zip(leaves) {
            let rect = place(leaf, &parent);
            match *part {
                Part::Launcher => row.launcher = Some(rect),
                Part::App => row.icons.push(rect),
                Part::AppDivider => row.app_divider = Some(rect),
                Part::Divider => {
                    row.dividers.push(rect);
                    if let Some(zone) = zones.last_mut() {
                        zone.area.w = rect.x - zone.area.x;
                    }
                    left = rect.right();
                }
                Part::Zone(target) => match zones.last_mut() {
                    Some(zone) if zone.target == target => zone.content.push(rect),
                    // Up to the end of the pill, unless a divider follows.
                    _ => zones.push(Zone {
                        target,
                        area: RectF {
                            x: left,
                            w: parent.right() - left,
                            ..parent
                        },
                        content: vec![rect],
                    }),
                },
            }
        }
    }
    let areas = zones.iter().map(|zone| zone.area);
    row.island = areas.reduce(RectF::union).map(|area| IslandLayout {
        area,
        detached: detached.is_some(),
        zones,
    });
    row
}

fn resting_row(state: &DockState, frame: &DockFrame, viewport: (f32, f32), slide: f32) -> Row {
    let sizes = vec![ICON_REST; state.items().len()];
    layout_row(&sizes, state.pinned_count(), frame, viewport, slide)
}

/// Icon centers with no magnification. These are the stable anchors for the
/// magnification wave and for drag targets.
pub fn rest_centers(state: &DockState, frame: &DockFrame, viewport_w: f32) -> Vec<f32> {
    let row = resting_row(state, frame, (viewport_w, 0.0), 0.0);
    row.icons.iter().map(RectF::center_x).collect()
}

/// The size of an icon right under the pointer, in unscaled DIPs.
pub fn peak_size(state: &DockState, frame: &DockFrame) -> f32 {
    let count = state.items().len();
    Spread::new(count, state.pinned_count(), frame.magnification).peak
}

/// Unscaled icon sizes for a pointer above the icons.
pub fn wave(
    state: &DockState,
    frame: &DockFrame,
    viewport_w: f32,
    pointer_x: Option<f32>,
) -> Vec<f32> {
    let row = resting_row(state, frame, (viewport_w, 0.0), 0.0);
    let centers: Vec<f32> = row.icons.iter().map(RectF::center_x).collect();
    let s = row.scale;
    let mut peak = peak_size(state, frame);
    if state.popover().is_some_and(|open| !open.is_preview()) {
        // It stands so close to the pill that a large icon would touch it.
        let above = (theme::POPOVER_GAP - WAVE_CLEARANCE) / s;
        peak = peak.min(above + theme::DOCK_PILL_HEIGHT - theme::ICON_BOTTOM_INSET);
    }
    let radius = theme::MAGNIFY_RADIUS * s;
    magnified_sizes_at(&centers, pointer_x, ICON_REST, peak, radius)
}

/// The row as it rests on screen, whatever the dock is doing right now.
pub fn resting_bounds(state: &DockState, frame: &DockFrame, viewport: (f32, f32)) -> RectF {
    let row = resting_row(state, frame, viewport, 0.0);
    let island = row.island.map_or(row.pill, |island| island.area);
    row.pill.union(island)
}

/// Where the bottom edge of a popover goes: close to the pill. Only a preview
/// leaves room for the largest icon, because the pointer is on its app.
pub fn popover_bottom(
    state: &DockState,
    frame: &DockFrame,
    viewport: (f32, f32),
    popover: &Popover,
) -> f32 {
    let row = resting_row(state, frame, viewport, 0.0);
    if popover.is_preview() {
        let raised = theme::ICON_BOTTOM_INSET + peak_size(state, frame) + theme::PREVIEW_GAP;
        row.pill.bottom() - raised * row.scale
    } else {
        row.pill.y - theme::POPOVER_GAP
    }
}

pub fn compute_dock_layout(
    state: &DockState,
    frame: &DockFrame,
    viewport: (f32, f32),
) -> DockLayoutSnapshot {
    let (viewport_w, viewport_h) = viewport;
    let (sizes, pinned, slide) = (state.icon_sizes(), state.pinned_count(), state.slide());
    // The sizes never have exactly the same sum, and a hair more than before can be
    // the next pixel. So nothing but the apps depends on them.
    let Row {
        scale: s,
        pill,
        launcher,
        icons: rest_icons,
        mut dividers,
        island,
        ..
    } = resting_row(state, frame, viewport, slide);
    let Row {
        icons,
        icon_gap,
        app_divider,
        ..
    } = layout_row(&sizes, pinned, frame, viewport, slide);
    dividers.extend(app_divider);

    let dots = state
        .items()
        .iter()
        .zip(&icons)
        .map(|(item, icon)| {
            let count = item.windows.len().min(theme::MOST_DOTS);
            let diameter = match (count > 1, item.focused) {
                (false, false) => theme::DOT_SIZE_RUNNING,
                (false, true) => theme::DOT_SIZE_ACTIVE,
                (true, false) => theme::DOTS_SIZE_RUNNING,
                (true, true) => theme::DOTS_SIZE_ACTIVE,
            };
            (count > 0).then(|| Dots {
                count,
                cx: icon.center_x(),
                cy: pill.bottom() - (theme::DOT_BOTTOM_INSET + theme::DOT_SIZE_ACTIVE / 2.0) * s,
                diameter: diameter * s,
                step: theme::DOTS_STEP * s,
                focused: item.focused,
            })
        })
        .collect();

    let named = state.tooltip().and_then(|target| match target {
        DockTarget::App(index) => icons.get(index).copied(),
        DockTarget::Launcher => launcher,
        DockTarget::Tray | DockTarget::Controls | DockTarget::Battery | DockTarget::Clock => {
            let mut zones = island.iter().flat_map(|island| &island.zones);
            zones
                .find(|zone| zone.target == target)
                .map(|zone| zone.area)
        }
    });
    let tooltip = named.map(|named| {
        let widest = (viewport_w - 2.0 * SCREEN_MARGIN).min(theme::TOOLTIP_MAX_WIDTH * s);
        let w = ((state.label_width() + 2.0 * theme::TOOLTIP_PAD_X) * s).min(widest);
        let rightmost = viewport_w - SCREEN_MARGIN - w;
        RectF::new(
            (named.center_x() - w / 2.0)
                .min(rightmost)
                .max(SCREEN_MARGIN),
            // Above the icon, and also above the edge of the pill.
            named.y.min(pill.y) - theme::TOOLTIP_RISE * s,
            w,
            theme::TOOLTIP_HEIGHT * s,
        )
    });

    let drop_indicator = state.drop_slot().map(|slot| {
        let x = match (
            slot.checked_sub(1).and_then(|i| icons.get(i)),
            icons.first(),
        ) {
            (Some(left), _) => left.right() + icon_gap / 2.0,
            (None, Some(first)) => first.x - icon_gap / 2.0,
            (None, None) => pill.center_x(),
        };
        let (w, h) = (DROP_INDICATOR_WIDTH * s, DROP_INDICATOR_HEIGHT * s);
        let center_y = pill.bottom() - (theme::ICON_BOTTOM_INSET + ICON_REST / 2.0) * s;
        RectF::new(x - w / 2.0, center_y - h / 2.0, w, h)
    });
    let target = state.opens_with().and_then(|index| icons.get(index));
    let drop_ring = target.map(|icon| {
        let gap = theme::DROP_RING_GAP * s;
        icon.inset(-gap, -gap)
    });
    let drag_icon = state.dragging().map(|(index, x)| {
        let slot = icons[index];
        (index, RectF::new(x - slot.w / 2.0, slot.y, slot.w, slot.h))
    });

    DockLayoutSnapshot {
        scale: s,
        pill,
        launcher,
        icons,
        rest_icons,
        dividers,
        island,
        dots,
        tooltip,
        drop_indicator,
        drop_ring,
        drag_icon,
        margin: frame.margin(),
        above_taskbar: frame.above_taskbar,
        viewport_h,
    }
}

impl DockLayoutSnapshot {
    /// The part of the island with this button.
    pub fn zone(&self, target: DockTarget) -> Option<&Zone> {
        let mut zones = self.island.iter().flat_map(|island| &island.zones);
        zones.find(|zone| zone.target == target)
    }

    /// The pill of a detached island.
    pub fn island_pill(&self) -> Option<RectF> {
        let detached = self.island.as_ref().filter(|island| island.detached);
        detached.map(|island| island.area)
    }

    /// All pills of the dock from left to right.
    pub fn pills(&self) -> Vec<RectF> {
        let first = std::iter::once(self.pill);
        first.chain(self.island_pill()).collect()
    }

    /// What is at a point. Gaps belong to the nearest icon, and everything
    /// extends down to the screen edge, which is easy to hit.
    pub fn hit_test(&self, x: f32, y: f32) -> Option<DockTarget> {
        if y >= self.viewport_h {
            return None;
        }
        let in_pill = y >= self.pill.y;
        if let Some(IslandLayout { area, zones, .. }) = &self.island {
            if in_pill && x >= area.x && x < area.right() {
                // The divider belongs to the zone on its left side.
                let mut zones = zones.iter().rev();
                return zones.find(|zone| x >= zone.area.x).map(|zone| zone.target);
            }
        }
        let half_gap = theme::ICON_GAP * self.scale / 2.0;
        if let Some(launcher) = &self.launcher {
            if in_pill && x >= self.pill.x && x < launcher.right() + half_gap {
                return Some(DockTarget::Launcher);
            }
        }
        let between = |left: usize| (self.icons[left].right() + self.icons[left + 1].x) / 2.0;
        let last = self.icons.len().wrapping_sub(1);
        self.icons
            .iter()
            .enumerate()
            .position(|(index, icon)| {
                let left = if index == 0 {
                    icon.x - half_gap
                } else {
                    between(index - 1)
                };
                let right = if index == last {
                    icon.right() + half_gap
                } else {
                    between(index)
                };
                x >= left && x < right && y >= icon.y.min(self.pill.y)
            })
            .map(DockTarget::App)
    }

    /// Where files can be dropped, in pixels. For the same reason, an app reaches from the
    /// upper edge of the pill down to the edge of the screen.
    pub fn drop_map(&self, state: &DockState, dpi_scale: f32) -> DropMap {
        let (top, bottom) = (self.pill.y, self.viewport_h);
        let apps = self.rest_icons.iter().zip(state.items());
        let apps = apps.map(|(icon, item)| DropApp {
            area: RectF::new(icon.x, top, icon.w, bottom - top).to_px(dpi_scale),
            opens_files: item.app.is_program(),
        });
        DropMap {
            apps: apps.collect(),
            pinned: state.pinned_count(),
        }
    }

    /// The height of the edge strip in DIPs.
    ///
    /// Above a visible taskbar, the pointer passes the strip on its way down. The
    /// strip then fills the gap below the dock, which is more than a mouse moves
    /// between two reports. Two pixels would miss most quick movements.
    fn edge_strip_height(&self) -> f32 {
        if self.above_taskbar {
            self.margin
        } else {
            // A pixel is never larger than a DIP.
            EDGE_STRIP_PX as f32
        }
    }

    /// The horizontal range of the edge strip: the whole row and a bit more.
    fn edge_strip_x(&self) -> (f32, f32) {
        let overhang = EDGE_STRIP_OVERHANG * self.scale;
        let row = self.pill.union(self.island_pill().unwrap_or(self.pill));
        ((row.x - overhang).max(0.0), row.right() + overhang)
    }

    /// Whether the pointer is on a pill, an icon or the edge strip, not merely on
    /// a tooltip or in the gap beside the island.
    pub fn is_over_dock(&self, x: f32, y: f32) -> bool {
        let is_over =
            |pill: RectF| y >= pill.y && y < self.viewport_h && x >= pill.x && x < pill.right();
        let (left, right) = self.edge_strip_x();
        let strip_top = self.viewport_h - self.edge_strip_height();
        let on_strip = y >= strip_top && y < self.viewport_h && x >= left && x < right;
        is_over(self.pill)
            || self.island_pill().is_some_and(is_over)
            || on_strip
            || self.hit_test(x, y).is_some()
    }

    /// Rectangles that form the window region while the dock is shown. The gap
    /// between the two pills is in none of them, so clicks there reach the window
    /// below.
    ///
    /// `engaged` extends them to the edge strip, so that a pointer resting there
    /// does not count as having left the dock. The region is never empty, even
    /// while the pills are still below the canvas.
    pub fn region_rects_px(&self, dpi_scale: f32, engaged: bool) -> Vec<RectPx> {
        let down_to_the_edge = |mut pill: RectF| {
            if engaged {
                pill.h = pill.h.max(self.viewport_h - pill.y);
            }
            pill
        };
        let raised = self.icons.iter().filter(|i| i.y < self.pill.y);
        let raised = raised.copied().reduce(RectF::union);
        let dragged = self.drag_icon.map(|(_, rect)| rect);
        let canvas_bottom = (self.viewport_h * dpi_scale).round() as i32;
        let mut region: Vec<RectPx> = [
            Some(down_to_the_edge(self.pill)),
            self.island_pill().map(down_to_the_edge),
            raised,
            dragged,
            self.tooltip,
        ]
        .into_iter()
        .flatten()
        .map(|rect| {
            let px = rect.to_px(dpi_scale);
            RectPx {
                top: px.top.max(0),
                bottom: px.bottom.min(canvas_bottom),
                ..px
            }
        })
        .filter(|px| px.width() > 0 && px.height() > 0)
        .collect();
        if engaged || region.is_empty() {
            region.push(self.edge_strip_px(dpi_scale));
        }
        region
    }

    /// The strip that wakes the dock while it is hidden.
    ///
    /// It is only a little wider than the dock, so that the rest of the screen
    /// edge can still reveal an auto-hidden Windows taskbar.
    pub fn edge_strip_px(&self, dpi_scale: f32) -> RectPx {
        let bottom = (self.viewport_h * dpi_scale).round() as i32;
        let height = if self.above_taskbar {
            (self.edge_strip_height() * dpi_scale).round() as i32
        } else {
            EDGE_STRIP_PX
        };
        let (left, right) = self.edge_strip_x();
        RectPx {
            left: (left * dpi_scale).ceil() as i32,
            top: bottom - height,
            right: (right * dpi_scale).floor() as i32,
            bottom,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::VisibilityMode;
    use crate::core::dock_state::DockTarget::{App, Battery, Clock, Controls, Launcher, Tray};
    use crate::core::dock_state::{Process, RunningWindow};
    use crate::core::drop_map::{DropIntent, Payload};
    use crate::dock_store::PinnedApp;
    use ControlPillStyle::{Attached, Detached};

    const VW: f32 = 1920.0;
    /// The clock is about as wide as "20:42", and the battery shows its percentage.
    const ROOM: IslandRoom = IslandRoom {
        clock: 38.0,
        battery: Some(64.0),
    };

    fn dock(pinned: usize, running: usize) -> DockState {
        let pins: Vec<_> = (0..pinned)
            .map(|i| PinnedApp {
                id: format!("p{i}"),
                exe_path: format!("C:\\p{i}.exe"),
                display_name: format!("Pinned {i}"),
                ..PinnedApp::default()
            })
            .collect();
        let windows: Vec<_> = (0..running)
            .map(|i| RunningWindow {
                id: i as isize + 1,
                app: PinnedApp {
                    id: format!("r{i}"),
                    exe_path: format!("C:\\r{i}.exe"),
                    display_name: format!("Running {i}"),
                    ..PinnedApp::default()
                },
                window_key: None,
                title: String::new(),
                minimized: false,
                process: Process::default(),
            })
            .collect();
        let mut state = DockState::new(VisibilityMode::AlwaysVisible);
        state.reconcile(&pins, &windows, Some(1));
        state
    }

    /// The default dock on a screen without a taskbar, but at scale 1.
    fn frame() -> DockFrame {
        DockFrame {
            scale: 1.0,
            ..DockFrame::of(&Config::default(), false, ROOM)
        }
    }

    #[test]
    fn a_popover_only_stays_while_nothing_but_the_clock_gets_wider() {
        let before = frame();
        let with = |change: &dyn Fn(&mut Config, &mut IslandRoom)| {
            let (mut config, mut room) = (Config::default(), ROOM);
            change(&mut config, &mut room);
            DockFrame {
                scale: 1.0,
                ..DockFrame::of(&config, false, room)
            }
        };
        assert!(before.differs_only_in_the_clock(&before));
        let wider = with(&|_, room| room.clock = 74.0);
        assert!(wider != before && wider.differs_only_in_the_clock(&before));
        for other in [
            with(&|_, room| room.battery = Some(30.0)),
            with(&|config, _| config.bottom_margin_dip += 1.0),
            with(&|config, _| config.show_clock = false),
            with(&|config, _| config.enable_launcher = false),
            // Not even together with the clock.
            with(&|config, room| {
                room.clock = 74.0;
                config.bottom_margin_dip += 1.0;
            }),
        ] {
            assert!(!other.differs_only_in_the_clock(&before), "{other:?}");
        }
    }

    /// Only icons, as in Phase 1.
    fn bare() -> DockFrame {
        DockFrame {
            launcher: false,
            island: None,
            ..frame()
        }
    }

    /// The island with the zones whose bit is set: tray, controls, battery and clock.
    fn island(style: ControlPillStyle, zones: u8) -> Option<IslandFrame> {
        (zones != 0).then_some(IslandFrame {
            style,
            tray: zones & 1 != 0,
            controls: zones & 2 != 0,
            battery: ROOM.battery.filter(|_| zones & 4 != 0),
            clock: (zones & 8 != 0).then_some(ROOM.clock),
        })
    }

    fn layout(state: &DockState, frame: &DockFrame) -> DockLayoutSnapshot {
        compute_dock_layout(state, frame, viewport(frame, 1.0))
    }

    /// The canvas on this monitor. It has a whole number of pixels.
    fn viewport(frame: &DockFrame, dpi_scale: f32) -> (f32, f32) {
        let height = (frame.canvas_height() * dpi_scale).ceil();
        (VW / dpi_scale, height / dpi_scale)
    }

    /// Lets the wave settle for a pointer at `x`.
    fn point(state: &mut DockState, frame: &DockFrame, vw: f32, x: f32) {
        let sizes = wave(state, frame, vw, Some(x));
        state.set_icon_targets(&sizes);
        (0..300).for_each(|_| state.tick(1.0 / 60.0));
    }

    fn hide(state: &mut DockState) {
        state.set_mode(VisibilityMode::AutoHide);
        (0..300).for_each(|_| state.tick(1.0 / 60.0));
        assert!(state.is_fully_hidden());
    }

    fn every_frame() -> impl Iterator<Item = DockFrame> {
        [false, true].into_iter().flat_map(|launcher| {
            [
                None,
                island(Detached, 15),
                island(Attached, 15),
                island(Detached, 2),
                island(Attached, 9),
                island(Attached, 4),
            ]
            .into_iter()
            .map(move |island| DockFrame {
                launcher,
                island,
                ..frame()
            })
        })
    }

    /// Everything that must stay where it is while the wave passes.
    fn fixed_parts(layout: &DockLayoutSnapshot) -> Vec<RectF> {
        let zones = layout.island.iter().flat_map(|island| &island.zones);
        let zones = zones.flat_map(|zone| zone.content.iter().chain([&zone.area]));
        std::iter::once(layout.pill)
            .chain(layout.launcher)
            .chain(zones.copied())
            .collect()
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    fn assert_near(a: &[RectF], b: &[RectF], context: &str) {
        let same = |a: &RectF, b: &RectF| {
            near(a.x, b.x) && near(a.y, b.y) && near(a.w, b.w) && near(a.h, b.h)
        };
        let all = a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b));
        assert!(all, "{context}: {a:?} is not {b:?}");
    }

    /// Nothing in the row touches its neighbor, and nothing leaves its pill.
    fn assert_no_overlap(layout: &DockLayoutSnapshot, context: &str) {
        let zones = layout.island.iter().flat_map(|island| &island.zones);
        let mut parts: Vec<RectF> = layout.launcher.into_iter().collect();
        parts.extend(&layout.icons);
        parts.extend(&layout.dividers);
        parts.extend(zones.flat_map(|zone| &zone.content));
        parts.sort_by(|a, b| a.x.total_cmp(&b.x));
        for pair in parts.windows(2) {
            assert!(pair[1].x >= pair[0].right() + 1.0, "{context}: {pair:?}");
        }
        let pills: Vec<RectF> = [Some(layout.pill), layout.island_pill()]
            .into_iter()
            .flatten()
            .collect();
        for part in &parts {
            let holds = |pill: &RectF| part.x >= pill.x + 4.0 && part.right() <= pill.right() - 4.0;
            assert!(pills.iter().any(holds), "{context}: {part:?}");
        }
    }

    /// The settings change the dock while the window keeps its size.
    #[test]
    fn a_roomy_canvas_fits_every_dock() {
        let most = DockFrame::max_canvas_height();
        for scale in [0.7, 0.88, 1.4] {
            for bottom_margin_dip in [0.0, 6.0, 24.0] {
                for above_taskbar in [true, false] {
                    let config = Config {
                        scale,
                        bottom_margin_dip,
                        ..Config::default()
                    };
                    let height = DockFrame::of(&config, above_taskbar, ROOM).canvas_height();
                    assert!(height <= most, "{height} at {scale}");
                }
            }
        }
        assert!(most < 240.0, "it is not larger than it has to be: {most}");
    }

    #[test]
    fn the_resting_dock_matches_the_design_tokens() {
        let (state, frame) = (dock(8, 4), frame());
        let vh = frame.canvas_height();
        let layout = layout(&state, &frame);
        assert_eq!(layout.pill.h, 62.0);
        assert!(near(layout.pill.bottom(), vh - 6.0), "grounded");
        assert!(layout.icons.iter().all(|i| i.w == 44.0 && i.h == 44.0));
        let baseline = layout.pill.bottom() - 10.0;
        assert!(layout.icons.iter().all(|i| near(i.bottom(), baseline)));

        let launcher = layout.launcher.unwrap();
        assert!(near(launcher.x, layout.pill.x + 12.0));
        assert_eq!((launcher.w, launcher.h), (44.0, 44.0));
        assert!(near(launcher.y, layout.icons[0].y), "in line with the apps");

        // After the launcher, between pinned and running apps, and inside the
        // attached island (apps | tray | controls | battery | clock).
        let mut dividers = layout.dividers.clone();
        dividers.sort_by(|a, b| a.x.total_cmp(&b.x));
        let [first, second, third, fourth, fifth, sixth] = dividers[..] else {
            panic!("{dividers:?}");
        };
        assert!(near(first.x, launcher.right() + 8.0));
        assert!(first.right() < layout.icons[0].x);
        assert!(second.x > layout.icons[7].right() && second.right() < layout.icons[8].x);
        assert!(third.x > layout.icons[11].right());
        assert!(fourth.x > third.right() && fifth.x > fourth.right());
        assert!(sixth.x > fifth.right());
        for divider in dividers {
            assert_eq!((divider.w, divider.h), (1.0, 30.0));
            assert!(near(divider.y - layout.icons[0].y, 7.0), "centered");
        }

        let island_layout = layout.island.as_ref().unwrap();
        assert!(!island_layout.detached);
        assert!(layout.island_pill().is_none());
        assert_eq!(island_layout.area.h, 62.0);
        assert!(near(island_layout.area.y, layout.pill.y));
        assert!(near(island_layout.area.right(), layout.pill.right()));
        for rect in island_layout.zones.iter().flat_map(|zone| &zone.content) {
            let line = layout.icons[0].center_y();
            assert!(near(rect.center_y(), line), "in line with the apps");
        }

        // Detached remains available and sits 10 DIP right of the main pill.
        let detached_frame = DockFrame {
            island: island(Detached, 15),
            ..frame
        };
        let detached_layout = self::layout(&state, &detached_frame);
        let detached_island = detached_layout.island.as_ref().unwrap();
        assert!(detached_island.detached);
        assert!(near(
            detached_island.area.x,
            detached_layout.pill.right() + 10.0
        ));
    }

    /// 0.88 is the default scale.
    #[test]
    fn the_default_dock_is_sleek() {
        let frame = DockFrame::of(&Config::default(), false, ROOM);
        let layout = layout(&dock(8, 0), &frame);
        assert!(near(layout.pill.h, 54.56), "{}", layout.pill.h);
        assert!(near(layout.icons[0].w, 38.72));
        assert!(near(layout.icons[1].x - layout.icons[0].right(), 7.04));
        assert!(near(layout.pill.bottom(), frame.canvas_height() - 6.0));
    }

    /// No icon stands alone in a wide empty space, however few there are.
    #[test]
    fn resting_gaps_are_compact_and_even() {
        for frame in every_frame() {
            for magnification in [1.0, 1.32, 1.6] {
                let frame = DockFrame {
                    magnification,
                    ..frame
                };
                for count in 1..=25 {
                    let layout = layout(&dock(count, 0), &frame);
                    let pairs = layout.icons.windows(2);
                    let mut gaps: Vec<f32> =
                        pairs.map(|pair| pair[1].x - pair[0].right()).collect();
                    let first = layout.icons[0].x;
                    let before = layout.dividers.iter().rfind(|line| line.x < first);
                    gaps.extend(before.map(|line| first - line.right()));
                    for gap in &gaps {
                        let context = format!("{count} at {magnification}: {gaps:?}");
                        assert!(
                            (7.99..10.01).contains(gap) && near(*gap, gaps[0]),
                            "{context}"
                        );
                        // From the usual number of apps on, it is the token itself.
                        assert!(
                            count < 7 || magnification > 1.32 || near(*gap, 8.0),
                            "{context}"
                        );
                    }
                    if frame.launcher || frame.island.is_none() {
                        let last = layout.icons.last().unwrap();
                        let attached = layout.dividers.iter().find(|line| line.x > last.right());
                        let end = attached
                            .filter(|line| line.x < layout.pill.right())
                            .map_or(layout.pill.right() - 4.0, |line| line.x);
                        assert!((7.99..10.01).contains(&(end - last.right())), "{count}");
                    }
                }
            }
        }
        // Without magnification there is nothing to make room for.
        let still = DockFrame {
            magnification: 1.0,
            island: island(Detached, 15),
            ..frame()
        };
        for count in 1..=25 {
            let layout = layout(&dock(count, 0), &still);
            let divider = layout.dividers[0];
            assert!(near(layout.icons[0].x, divider.right() + 8.0));
            for pair in layout.icons.windows(2) {
                assert!(near(pair[1].x - pair[0].right(), 8.0));
            }
            let last = layout.icons.last().unwrap();
            assert!(near(layout.pill.right() - last.right(), 12.0));
        }
    }

    #[test]
    fn dividers_need_something_on_both_sides() {
        for (pinned, running, launcher, island, dividers) in [
            (0, 3, false, None, 0),
            (3, 0, false, None, 0),
            (2, 2, false, None, 1),
            (3, 0, true, None, 1),
            (3, 0, false, island(Detached, 2), 0),
            (3, 0, false, island(Detached, 3), 1),
            (3, 0, false, island(Detached, 15), 3),
            (3, 0, false, island(Attached, 1), 1),
            (2, 2, true, island(Attached, 15), 6),
            (2, 2, true, island(Attached, 11), 5),
            (0, 0, true, island(Detached, 4), 0),
            (0, 0, true, island(Attached, 10), 2),
            (0, 0, false, island(Attached, 2), 0),
            (0, 0, false, island(Attached, 9), 1),
        ] {
            let frame = DockFrame {
                launcher,
                island,
                ..frame()
            };
            let layout = layout(&dock(pinned, running), &frame);
            assert_eq!(
                layout.dividers.len(),
                dividers,
                "{pinned} {running} {frame:?}"
            );
            assert_no_overlap(&layout, "dividers");
        }
        let empty = layout(&dock(0, 0), &bare());
        assert!(near(empty.pill.w, 62.0), "an empty dock is still a pill");
        let launcher = layout(
            &dock(0, 0),
            &DockFrame {
                launcher: true,
                ..bare()
            },
        );
        assert!(near(launcher.pill.w, 68.0));
        assert!(near(
            launcher.launcher.unwrap().center_x(),
            launcher.pill.center_x()
        ));
    }

    #[test]
    fn the_margin_moves_the_whole_row() {
        let state = dock(3, 1);
        for style in [Detached, Attached] {
            for step in 0..=48 {
                let bottom_margin = step as f32 / 2.0;
                for (above_taskbar, scale) in [
                    (false, 0.7),
                    (false, 1.0),
                    (false, 1.4),
                    (true, 0.88),
                    (true, 1.4),
                ] {
                    let frame = DockFrame {
                        bottom_margin,
                        above_taskbar,
                        scale,
                        island: island(style, 15),
                        ..frame()
                    };
                    let expected = if above_taskbar {
                        bottom_margin.max(10.0)
                    } else {
                        bottom_margin
                    };
                    let vh = frame.canvas_height();
                    let layout = layout(&state, &frame);
                    let context = format!("{bottom_margin} {above_taskbar} {scale}");
                    assert!(near(vh - layout.pill.bottom(), expected), "{context}");
                    let area = layout.island.as_ref().unwrap().area;
                    assert!(near(area.bottom(), layout.pill.bottom()), "{context}");
                    let bounds = resting_bounds(&state, &frame, (VW, vh));
                    assert!(near(vh - bounds.bottom(), expected), "{context}");
                    // The strip is in the margin or, on the screen edge, below it.
                    let strip = layout.edge_strip_px(1.0);
                    let height = if above_taskbar {
                        expected.round() as i32
                    } else {
                        2
                    };
                    assert_eq!((strip.height(), strip.bottom), (height, vh as i32));
                }
            }
        }
    }

    /// The heart of the matter: a wave over the apps never moves the launcher,
    /// the controls or the pill, and never pushes two icons together.
    #[test]
    fn the_wave_moves_nothing_but_the_app_icons() {
        for frame in every_frame() {
            for count in [1, 2, 3, 4, 7, 12, 25] {
                let mut state = dock(count / 2, count - count / 2);
                let rest = layout(&state, &frame);
                let (left, right) = (rest.pill.x as i32, rest.pill.right() as i32);
                for x in (left..right).step_by(23) {
                    point(&mut state, &frame, VW, x as f32);
                    let layout = layout(&state, &frame);
                    let context = format!("{count} icons, pointer at {x}, {frame:?}");
                    assert_near(&fixed_parts(&layout), &fixed_parts(&rest), &context);
                    assert_no_overlap(&layout, &context);
                }
            }
        }
    }

    /// Springs of icons that shrink and of icons that grow overlap in time.
    #[test]
    fn the_wave_moves_nothing_else_while_it_is_in_motion() {
        for magnification in [1.32, 1.6] {
            let frame = DockFrame {
                magnification,
                ..frame()
            };
            let mut state = dock(5, 6);
            let rest = layout(&state, &frame);
            // Jumps between far apart places, at a pace that never lets it settle.
            for step in 0..400_u32 {
                if step % 5 == 0 {
                    let place = f32::from((step * 7919 % 997) as u16) / 997.0;
                    let x = rest.pill.x + rest.pill.w * place;
                    let pointer = (step % 35 != 0).then_some(x);
                    let sizes = wave(&state, &frame, VW, pointer);
                    state.set_icon_targets(&sizes);
                }
                state.tick(1.0 / 60.0);
                let layout = layout(&state, &frame);
                let context = format!("step {step}");
                assert_near(&fixed_parts(&layout), &fixed_parts(&rest), &context);
                assert_no_overlap(&layout, &context);
            }
        }
    }

    /// The user turns the magnification down while an icon is still large.
    /// The pixels that everything but the apps covers, as they are drawn.
    fn fixed_pixels(layout: &DockLayoutSnapshot, dpi_scale: f32) -> Vec<RectPx> {
        let zones = layout.island.iter().flat_map(|island| &island.zones);
        let symbols = zones.flat_map(|zone| zone.content.iter().chain([&zone.area]));
        let panes = std::iter::once(layout.pill).chain(layout.island_pill());
        let dividers = layout.dividers.iter().filter(|divider| {
            // The one between pinned and running apps belongs to the icons.
            let icons = (layout.icons.first(), layout.icons.last());
            !matches!(icons, (Some(a), Some(b)) if divider.x > a.x && divider.x < b.x)
        });
        let on_pixels = |rect: &RectF| rect.rounded(dpi_scale).to_px(dpi_scale);
        panes
            .map(|pane| pane.to_px(dpi_scale))
            .chain(layout.launcher.iter().map(on_pixels))
            .chain(symbols.map(on_pixels))
            .chain(dividers.map(on_pixels))
            .collect()
    }

    /// The sum of the icon sizes is never exactly the same, and springs can go too far.
    /// On the screen, both would make the clock tremble by a pixel.
    #[test]
    fn not_one_pixel_beside_the_apps_moves_with_the_wave() {
        let mut trembling = Vec::new();
        for style in [Attached, Detached] {
            for scale in [0.88, 1.0, 1.13] {
                for dpi_scale in [1.0, 1.25, 1.5] {
                    for (pinned, running) in [(5, 0), (6, 3), (9, 4)] {
                        let frame = DockFrame {
                            scale,
                            island: island(style, 15),
                            ..frame()
                        };
                        let mut state = dock(pinned, running);
                        let view = viewport(&frame, dpi_scale);
                        let rest = compute_dock_layout(&state, &frame, view);
                        let still = fixed_pixels(&rest, dpi_scale);
                        let (left, right) = (rest.icons[0].x, rest.icons.last().unwrap().right());
                        let mut moved = 0;
                        for step in 0..240_usize {
                            // From one end to the other, faster and faster, and then away.
                            let share = (step as f32 * 0.02 * (1.0 + step as f32 * 0.02)).sin();
                            let x = left + (right - left) * (share + 1.0) / 2.0;
                            let pointer = (step % 80 < 70).then_some(x);
                            let sizes = wave(&state, &frame, view.0, pointer);
                            state.set_icon_targets(&sizes);
                            state.tick(1.0 / 60.0);
                            let now = compute_dock_layout(&state, &frame, view);
                            moved += usize::from(fixed_pixels(&now, dpi_scale) != still);
                        }
                        if moved > 0 {
                            trembling.push(format!(
                                "{style:?}, scale {scale}, {dpi_scale}, {pinned}+{running}: {moved}"
                            ));
                        }
                    }
                }
            }
        }
        assert!(trembling.is_empty(), "frames that differ: {trembling:#?}");
    }

    #[test]
    fn icons_that_are_too_large_for_the_row_still_do_not_overlap() {
        let mut state = dock(4, 0);
        let large = DockFrame {
            magnification: 1.6,
            ..frame()
        };
        let x = rest_centers(&state, &large, VW)[1];
        point(&mut state, &large, VW, x);
        let still = DockFrame {
            magnification: 1.0,
            ..frame()
        };
        assert_no_overlap(&layout(&state, &still), "too large");
    }

    /// Narrow gaps hold a wave only if there are enough of them. Below that, the
    /// wave gets smaller instead of pushing icons onto each other.
    #[test]
    fn a_short_row_limits_the_wave() {
        let peak = |count, magnification| {
            let frame = DockFrame {
                magnification,
                ..frame()
            };
            peak_size(&dock(count, 0), &frame) / ICON_REST
        };
        for count in 1..=25 {
            assert_eq!(peak(count, 1.0), 1.0);
            assert!(near(peak(count, 1.32), 1.32), "the default always fits");
        }
        assert!((1.25..1.40).contains(&peak(1, 1.6)), "{}", peak(1, 1.6));
        assert!((1.32..1.45).contains(&peak(3, 1.6)), "{}", peak(3, 1.6));
        assert!(near(peak(7, 1.6), 1.6), "{}", peak(7, 1.6));
        for magnification in [1.32, 1.6] {
            let frame = DockFrame {
                magnification,
                ..frame()
            };
            for count in 1..=9 {
                let mut state = dock(count, 0);
                let rest = layout(&state, &frame);
                for x in (rest.pill.x as i32..rest.pill.right() as i32).step_by(17) {
                    point(&mut state, &frame, VW, x as f32);
                    let layout = layout(&state, &frame);
                    for pair in layout.icons.windows(2) {
                        let gap = pair[1].x - pair[0].right();
                        assert!(gap >= 1.49, "{count} at {magnification}: {gap}");
                    }
                }
            }
        }
    }

    /// Popovers stand close to the pill, so the wave must not reach them.
    #[test]
    fn popovers_stand_close_to_the_dock_and_never_on_an_icon() {
        for scale in [0.7, 0.88, 1.0, 1.4] {
            for magnification in [1.0, 1.32, 1.6] {
                let frame = DockFrame {
                    scale,
                    magnification,
                    ..frame()
                };
                let mut state = dock(8, 1);
                let viewport = viewport(&frame, 1.0);
                let rest = layout(&state, &frame);
                let x = rest_centers(&state, &frame, VW)[4];

                assert!(state.open(Popover::ControlCenter));
                let popover = state.popover().unwrap();
                let bottom = popover_bottom(&state, &frame, viewport, popover);
                assert!(near(bottom, rest.pill.y - 10.0), "{scale}: {bottom}");
                point(&mut state, &frame, VW, x);
                let top = layout(&state, &frame).icons[4].y;
                assert!(
                    top >= bottom + 1.99,
                    "{scale} {magnification}: {top} {bottom}"
                );

                // A live preview belongs to an icon that is as large as it gets.
                state.close_popover();
                assert!(state.open(Popover::Preview("r0".into())));
                let popover = state.popover().unwrap();
                let bottom = popover_bottom(&state, &frame, viewport, popover);
                point(&mut state, &frame, VW, x);
                let top = layout(&state, &frame).icons[4].y;
                let gap = top - bottom;
                assert!((7.0 * scale..9.0 * scale).contains(&gap), "{gap}");
            }
        }
    }

    #[test]
    fn the_island_is_divided_into_zones() {
        for style in [Detached, Attached] {
            for wanted in 1..=15_u8 {
                let frame = DockFrame {
                    island: island(style, wanted),
                    ..frame()
                };
                let layout = layout(&dock(3, 1), &frame);
                let island = layout.island.as_ref().unwrap();
                assert_eq!(island.detached, style == Detached);
                let all = [
                    (1, Tray, 1),
                    (2, Controls, 3),
                    (4, Battery, 1),
                    (8, Clock, 1),
                ];
                let expected = all.iter().filter(|(bit, ..)| wanted & bit != 0);
                let expected: Vec<_> = expected.map(|(_, zone, count)| (*zone, *count)).collect();
                let zones = island.zones.iter();
                let zones: Vec<_> = zones.map(|z| (z.target, z.content.len())).collect();
                assert_eq!(zones, expected);
                // Together they are the island, with nothing but dividers between.
                let (first, last) = (&island.zones[0], island.zones.last().unwrap());
                assert!(near(first.area.x, island.area.x));
                assert!(near(last.area.right(), island.area.right()));
                for pair in island.zones.windows(2) {
                    let (left, right) = (pair[0].area.right(), pair[1].area.x);
                    let mut dividers = layout.dividers.iter();
                    let line = dividers.find(|line| near(line.x, left)).unwrap();
                    assert!(near(line.right(), right));
                }
                for zone in &island.zones {
                    assert_eq!((zone.area.y, zone.area.h), (layout.pill.y, 62.0));
                    let content = zone.content.iter().copied().reduce(RectF::union).unwrap();
                    assert!(near(content.center_x(), zone.area.center_x()), "{zone:?}");
                    assert!(content.x - zone.area.x >= 13.99, "{zone:?}");
                    for pair in zone.content.windows(2) {
                        assert!(pair[1].x >= pair[0].right() + 12.0);
                    }
                }
                if style == Detached {
                    assert!(island.area.w >= 62.0, "at least as wide as high");
                }
            }
        }
        let nothing = Config {
            show_tray_button: false,
            enable_control_center: false,
            show_dock_battery: false,
            show_clock: false,
            ..Config::default()
        };
        assert_eq!(DockFrame::of(&nothing, false, ROOM).island, None);
        let some = |zones: u8, room| {
            let config = Config {
                show_tray_button: zones & 1 != 0,
                enable_control_center: zones & 2 != 0,
                show_dock_battery: zones & 4 != 0,
                show_clock: zones & 8 != 0,
                ..Config::default()
            };
            DockFrame::of(&config, false, room).island
        };
        for zones in [1, 2, 4, 8, 15] {
            assert_eq!(some(zones, ROOM), island(Attached, zones));
        }
        // A desktop PC, whatever the settings say.
        let desktop = IslandRoom {
            battery: None,
            ..ROOM
        };
        assert_eq!(some(15, desktop), island(Attached, 11));
        assert_eq!(some(4, desktop), None);
    }

    /// A new percentage or the charger must not move anything.
    #[test]
    fn the_battery_has_the_room_that_it_was_given() {
        for style in [Detached, Attached] {
            let frame = DockFrame {
                scale: 0.88,
                island: island(style, 15),
                ..frame()
            };
            let layout = layout(&dock(4, 1), &frame);
            let zone = layout.zone(Battery).unwrap();
            assert!(near(zone.content[0].w, 64.0 * 0.88));
            assert!(near(zone.area.w, (64.0 + 28.0) * 0.88));
            assert!(near(zone.content[0].center_y(), layout.icons[0].center_y()));
        }
    }

    #[test]
    fn the_row_is_centered_and_fits_every_monitor() {
        for frame in every_frame() {
            for count in 1..=25 {
                for scale in [0.7, 0.88, 1.0, 1.4] {
                    for vw in [1920.0, 1536.0, 1280.0] {
                        let frame = DockFrame { scale, ..frame };
                        let mut state = dock(count / 2, count - count / 2);
                        let x = rest_centers(&state, &frame, vw)[count / 2];
                        point(&mut state, &frame, vw, x);
                        let viewport = (vw, frame.canvas_height());
                        let layout = compute_dock_layout(&state, &frame, viewport);
                        let context = format!("{count} icons, scale {scale}, {vw}, {frame:?}");
                        assert_no_overlap(&layout, &context);
                        let island = layout.island_pill().unwrap_or(layout.pill);
                        let row = layout.pill.union(island);
                        assert!(near(row.center_x(), vw / 2.0), "{context}");
                        assert!(row.x >= 7.99 && row.right() <= vw - 7.99, "{context}");
                        assert!(layout.icons.iter().all(|icon| icon.y >= 0.0), "{context}");
                    }
                }
            }
        }
    }

    #[test]
    fn an_attached_island_is_the_end_of_the_dock() {
        let frame = DockFrame {
            island: island(Attached, 15),
            ..frame()
        };
        let layout = layout(&dock(3, 2), &frame);
        let island = layout.island.as_ref().unwrap();
        assert!(!island.detached && layout.island_pill().is_none());
        assert_eq!((island.area.y, island.area.h), (layout.pill.y, 62.0));
        assert!(near(island.area.right(), layout.pill.right()));
        let last = layout.icons.last().unwrap();
        let divider = layout.dividers.iter().find(|line| line.x > last.right());
        assert!(near(divider.unwrap().right(), island.area.x));
        for rect in island.zones.iter().flat_map(|zone| &zone.content) {
            assert!(near(rect.center_y(), last.center_y()), "in line");
        }
        assert!(near(layout.pill.center_x(), VW / 2.0));
    }

    #[test]
    fn magnified_icons_rise_above_the_pill_but_stay_on_the_canvas() {
        for scale in [0.7, 1.0, 1.4] {
            for bottom_margin in [0.0, 6.0, 24.0] {
                let frame = DockFrame {
                    scale,
                    bottom_margin,
                    magnification: 1.6,
                    ..frame()
                };
                let mut state = dock(9, 0);
                let x = rest_centers(&state, &frame, VW)[2];
                point(&mut state, &frame, VW, x);
                state.set_hovered(Some(App(2)));
                let layout = layout(&state, &frame);
                let baseline = layout.pill.bottom() - 10.0 * scale;
                assert!(near(layout.icons[2].w, 44.0 * 1.6 * scale));
                assert!(layout.icons[2].y < layout.pill.y);
                assert!(layout.icons.iter().all(|i| near(i.bottom(), baseline)));
                assert!(layout.tooltip.unwrap().y >= 0.0);
            }
        }
    }

    #[test]
    fn dots_sit_under_running_icons_only() {
        let layout = layout(&dock(1, 2), &frame());
        assert_eq!(layout.dots[0], None);
        let active = layout.dots[1].unwrap();
        let idle = layout.dots[2].unwrap();
        assert!(active.focused && !idle.focused);
        assert_eq!((active.diameter, idle.diameter), (4.0, 3.5));
        assert_eq!(active.cx, layout.icons[1].center_x());
        assert!(active.cy - 2.0 >= layout.icons[1].bottom());
        assert!((active.cy + 2.0 - (layout.pill.bottom() - 4.0)).abs() < 0.01);
    }

    #[test]
    fn there_is_a_dot_for_each_window_but_never_more_than_three() {
        let app = |name: &str| PinnedApp {
            id: name.to_owned(),
            ..PinnedApp::default()
        };
        let mut windows = Vec::new();
        for (name, count) in [("one", 1), ("two", 2), ("three", 3), ("many", 12)] {
            windows.extend((0..count).map(|_| app(name)));
        }
        let windows = windows.into_iter().zip(1..).map(|(app, id)| RunningWindow {
            id,
            app,
            ..RunningWindow::default()
        });
        let windows: Vec<_> = windows.collect();
        let pins = ["one", "two", "three", "many"].map(app);
        for scale in [1.0, 1.25] {
            let mut state = DockState::new(VisibilityMode::AlwaysVisible);
            state.reconcile(&pins, &windows, Some(2));
            let frame = DockFrame { scale, ..frame() };
            let layout = layout(&state, &frame);
            let dots: Vec<_> = layout.dots.iter().map(|dots| dots.unwrap()).collect();
            let counts: Vec<_> = dots.iter().map(|dots| dots.count).collect();
            assert_eq!(counts, [1, 2, 3, 3]);
            let focused: Vec<_> = dots.iter().map(|dots| dots.focused).collect();
            assert_eq!(
                focused,
                [false, true, false, false],
                "all dots of an app at once"
            );
            assert!(dots[1].diameter > dots[2].diameter, "larger with the focus");
            assert!(
                dots[2].diameter < dots[0].diameter,
                "several are smaller than one"
            );
            for (dots, icon) in dots.iter().zip(&layout.icons) {
                let centers: Vec<_> = dots.centers(dots.step).collect();
                assert_eq!(centers.len(), dots.count);
                let middle = centers.iter().sum::<f32>() / centers.len() as f32;
                assert!((middle - icon.center_x()).abs() < 0.01, "in the middle");
                for pair in centers.windows(2) {
                    let gap = pair[1] - pair[0] - dots.diameter;
                    assert!(gap >= 2.0 * scale, "they can be counted: {gap}");
                }
                let radius = dots.diameter / 2.0;
                let (first, last) = (centers[0], centers[dots.count - 1]);
                assert!(first - radius >= icon.x && last + radius <= icon.right());
                assert_eq!(dots.cy, layout.dots[0].unwrap().cy, "on one line");
            }
        }
    }

    #[test]
    fn the_tooltip_is_centered_and_clamped_to_the_viewport() {
        let (mut state, frame) = (dock(3, 0), frame());
        state.set_label_width(80.0);
        for target in [App(1), Launcher, Tray, Controls, Battery, Clock] {
            state.set_hovered(Some(target));
            state.set_label_width(80.0);
            let layout = layout(&state, &frame);
            let zone = |target| {
                let mut zones = layout.island.as_ref().unwrap().zones.iter();
                zones.find(|zone| zone.target == target).unwrap().area
            };
            let named = match target {
                App(index) => layout.icons[index],
                Launcher => layout.launcher.unwrap(),
                Tray | Controls | Battery | Clock => zone(target),
            };
            let tooltip = layout.tooltip.unwrap();
            assert_eq!(tooltip.w, 80.0 + 22.0);
            assert!(near(tooltip.center_x(), named.center_x()), "{target:?}");
            assert!(near(tooltip.y, layout.pill.y - 32.0), "{target:?}");
        }
        state.set_label_width(5000.0);
        for vw in [200.0, 320.0] {
            let tooltip = compute_dock_layout(&state, &frame, (vw, 200.0)).tooltip;
            let tooltip = tooltip.unwrap();
            assert!(tooltip.x >= 0.0 && tooltip.right() <= vw);
        }
    }

    #[test]
    fn hit_testing_maps_points_to_targets() {
        for style in [Detached, Attached] {
            let frame = DockFrame {
                island: island(style, 15),
                ..frame()
            };
            let layout = layout(&dock(3, 1), &frame);
            let (edge, row) = (frame.canvas_height() - 0.5, layout.pill.y + 20.0);
            for (index, icon) in layout.icons.iter().enumerate() {
                for x in [icon.x + 0.5, icon.center_x(), icon.right() - 0.5] {
                    assert_eq!(layout.hit_test(x, row), Some(App(index)));
                    assert_eq!(layout.hit_test(x, edge), Some(App(index)), "screen edge");
                }
                assert_eq!(layout.hit_test(icon.center_x(), 10.0), None);
                assert_eq!(layout.hit_test(icon.center_x(), edge + 1.0), None);
            }
            // Gaps have no dead zone, not even around the divider in the middle.
            let (first, last) = (layout.icons[0].x, layout.icons[3].right());
            let mut x = first;
            while x < last {
                assert!(matches!(layout.hit_test(x, row), Some(App(_))), "{x}");
                x += 0.5;
            }
            // The launcher includes the end of the pill, where it is easy to hit.
            let launcher = layout.launcher.unwrap();
            for x in [layout.pill.x + 0.5, launcher.center_x(), launcher.right()] {
                assert_eq!(layout.hit_test(x, row), Some(Launcher));
                assert_eq!(layout.hit_test(x, edge), Some(Launcher));
            }
            let island = layout.island.as_ref().unwrap();
            assert_eq!(island.zones.len(), 4);
            for Zone { target, area, .. } in &island.zones {
                for x in [area.x + 0.1, area.center_x(), area.right() - 0.1] {
                    assert_eq!(layout.hit_test(x, row), Some(*target));
                    assert_eq!(layout.hit_test(x, edge), Some(*target));
                }
            }
            // The dividers belong to one of their neighbors.
            let area = island.area;
            let mut x = area.x + 0.1;
            while x < area.right() {
                let hit = layout.hit_test(x, row);
                assert!(
                    matches!(hit, Some(Tray | Controls | Battery | Clock)),
                    "{x}"
                );
                x += 0.25;
            }
            assert_eq!(layout.hit_test(area.right() + 0.5, row), None);
            assert_eq!(layout.hit_test(area.center_x(), area.y - 1.0), None);
        }
    }

    #[test]
    fn the_gap_beside_the_island_belongs_to_the_window_below() {
        for dpi_scale in [1.0_f32, 1.25, 1.5] {
            let frame = DockFrame {
                island: island(Detached, 15),
                ..frame()
            };
            let (vw, vh) = viewport(&frame, dpi_scale);
            let mut state = dock(3, 1);
            // The last icon is as large as it gets, with its name above it.
            let x = rest_centers(&state, &frame, vw)[3];
            point(&mut state, &frame, vw, x);
            state.set_hovered(Some(App(3)));
            state.set_label_width(200.0);
            let layout = compute_dock_layout(&state, &frame, (vw, vh));
            let island = layout.island_pill().unwrap();
            let middle = (layout.pill.right() + island.x) / 2.0;
            assert!(near(island.x - layout.pill.right(), 10.0));
            for engaged in [false, true] {
                let rects = layout.region_rects_px(dpi_scale, engaged);
                let is_ours = |x: f32, y: f32| {
                    let (x, y) = ((x * dpi_scale) as i32, (y * dpi_scale) as i32);
                    rects.iter().any(|rect| rect.contains(x, y))
                };
                let (top, bottom) = (layout.pill.y + 1.0, layout.pill.bottom() - 1.0);
                for y in [top, layout.pill.y + 31.0, bottom] {
                    for x in [layout.pill.right() + 1.5, middle, island.x - 1.5] {
                        assert!(!is_ours(x, y), "{x},{y} at {dpi_scale}");
                        assert!(!layout.is_over_dock(x, y));
                        assert_eq!(layout.hit_test(x, y), None);
                    }
                    assert!(is_ours(layout.pill.right() - 1.5, y));
                    assert!(is_ours(island.x + 1.5, y) && is_ours(island.right() - 1.5, y));
                    assert!(layout.is_over_dock(island.x + 1.0, y));
                }
            }
        }
    }

    #[test]
    fn the_resting_region_is_exactly_the_pills() {
        for dpi_scale in [1.0, 1.25, 1.5] {
            for frame in every_frame() {
                let viewport = viewport(&frame, dpi_scale);
                let layout = compute_dock_layout(&dock(3, 1), &frame, viewport);
                let pills = std::iter::once(layout.pill).chain(layout.island_pill());
                let pills: Vec<_> = pills.map(|pill| pill.to_px(dpi_scale)).collect();
                assert_eq!(layout.region_rects_px(dpi_scale, false), pills);
            }
        }
    }

    #[test]
    fn the_region_grows_for_icons_tooltip_and_the_screen_edge() {
        let (mut state, frame) = (dock(3, 0), bare());
        let x = rest_centers(&state, &frame, VW)[1];
        point(&mut state, &frame, VW, x);
        state.set_hovered(Some(App(1)));
        let layout = layout(&state, &frame);
        let bottom = frame.canvas_height() as i32;
        let extent = |engaged| {
            let rects = layout.region_rects_px(1.0, engaged);
            assert!(rects.iter().all(|r| r.top >= 0 && r.width() < 330));
            rects.into_iter().reduce(RectPx::union).unwrap()
        };
        assert!(extent(false).top as f32 <= layout.tooltip.unwrap().y);
        assert_eq!(extent(false).bottom, bottom - 6);
        assert_eq!(extent(true).bottom, bottom);
    }

    #[test]
    fn a_hidden_dock_leaves_the_canvas_and_keeps_an_edge_strip() {
        for bottom_margin in [0.0, 6.0, 24.0] {
            for style in [Detached, Attached] {
                let frame = DockFrame {
                    bottom_margin,
                    island: island(style, 15),
                    ..frame()
                };
                let mut state = dock(3, 0);
                hide(&mut state);
                let vh = frame.canvas_height();
                let layout = layout(&state, &frame);
                assert!(layout.icons.iter().all(|i| i.y >= vh));
                assert!(layout.pill.y >= vh);
                assert!(layout.island.as_ref().unwrap().area.y >= vh);
                let strip = layout.edge_strip_px(1.0);
                assert_eq!((strip.top, strip.bottom), (vh as i32 - 2, vh as i32));
                let row = resting_bounds(&state, &frame, (VW, vh));
                assert!(near(strip.left as f32 + 40.0, row.x.ceil()));
                assert!(near(strip.right as f32 - 40.0, row.right().floor()));
            }
        }
    }

    /// `SetWindowRgn` with nothing in it makes Windows report that the pointer
    /// left, although it still rests on the screen edge.
    #[test]
    fn the_region_is_never_empty_while_the_dock_slides() {
        for dpi_scale in [1.0, 1.25, 1.5] {
            let (mut state, frame) = (dock(3, 0), frame());
            hide(&mut state);
            state.pointer_entered();
            let mut frames = 0;
            while state.needs_animation_tick() {
                let viewport = viewport(&frame, dpi_scale);
                let layout = compute_dock_layout(&state, &frame, viewport);
                let strip = layout.edge_strip_px(dpi_scale);
                let rects = layout.region_rects_px(dpi_scale, true);
                assert!(rects.contains(&strip), "slide {}", state.slide());
                assert!(!layout.region_rects_px(dpi_scale, false).is_empty());
                state.tick(1.0 / 60.0);
                frames += 1;
            }
            assert!(frames > 5);
        }
    }

    /// Otherwise a pointer that rests beside the pill would hide the dock and
    /// wake it again, over and over.
    #[test]
    fn the_whole_edge_strip_counts_as_the_dock() {
        for dpi_scale in [1.0_f32, 1.25, 1.5] {
            for above_taskbar in [false, true] {
                let frame = DockFrame {
                    above_taskbar,
                    ..frame()
                };
                let viewport = viewport(&frame, dpi_scale);
                let layout = compute_dock_layout(&dock(3, 1), &frame, viewport);
                let strip = layout.edge_strip_px(dpi_scale);
                let dip = |px: i32| (px as f32 + 0.5) / dpi_scale;
                for x in [strip.left, strip.right - 1] {
                    for y in [strip.top, strip.bottom - 1] {
                        assert!(layout.is_over_dock(dip(x), dip(y)), "{x},{y}");
                    }
                    assert!(!layout.is_over_dock(dip(x), dip(strip.top - 4)));
                }
                assert!(!layout.is_over_dock(dip(strip.left - 2), dip(strip.top)));
            }
        }
    }

    /// A mouse reports at least 125 times a second. At 1000 DIPs per second it
    /// moves 8 DIPs in between.
    #[test]
    fn a_quick_pointer_cannot_jump_over_the_strip_above_a_taskbar() {
        for dpi_scale in [1.0_f32, 1.25, 1.5] {
            for scale in [0.7, 1.0, 1.4] {
                for bottom_margin in [0.0, 6.0, 24.0] {
                    let frame = DockFrame {
                        scale,
                        bottom_margin,
                        above_taskbar: true,
                        ..frame()
                    };
                    let viewport = viewport(&frame, dpi_scale);
                    let layout = compute_dock_layout(&dock(3, 1), &frame, viewport);
                    let strip = layout.edge_strip_px(dpi_scale);
                    assert!(strip.height() as f32 >= 8.0 * dpi_scale);
                    // It never claims more than the gap below the resting dock.
                    assert!(strip.top >= layout.pill.to_px(dpi_scale).bottom - 1);
                }
            }
        }
    }

    #[test]
    fn dragging_shows_an_indicator_in_the_target_gap() {
        let (mut state, frame) = (dock(4, 2), frame());
        let centers = rest_centers(&state, &frame, VW);
        state.press(App(0), centers[0]);
        for (slot, x) in [(0, centers[0] - 30.0), (3, centers[2] + 4.0), (4, 5000.0)] {
            state.drag_to(x, &centers);
            assert_eq!(state.drop_slot(), Some(slot));
            let layout = layout(&state, &frame);
            let indicator = layout.drop_indicator.unwrap();
            let line = |left: f32, right: f32| {
                let inside = indicator.x > left && indicator.right() < right;
                assert!(inside, "slot {slot}: {indicator:?} in {left}..{right}");
            };
            let dividers = &layout.dividers;
            match slot {
                0 => line(dividers[0].right(), layout.icons[0].x),
                3 => line(layout.icons[2].right(), layout.icons[3].x),
                _ => line(layout.icons[3].right(), dividers[1].x),
            }
            let (index, floating) = layout.drag_icon.unwrap();
            assert_eq!(index, 0);
            assert!(near(floating.center_x(), x));
            assert_eq!(layout.tooltip, None);
        }
    }

    #[test]
    fn a_file_is_opened_by_the_icon_below_it_and_pinned_beside_it() {
        for (frame, scale) in every_frame().zip([0.7, 0.9, 1.0, 1.4].into_iter().cycle()) {
            let frame = DockFrame { scale, ..frame };
            for dpi in [1.0, 1.25, 1.5] {
                let state = dock(4, 2);
                let viewport = viewport(&frame, dpi);
                let layout = compute_dock_layout(&state, &frame, viewport);
                let map = layout.drop_map(&state, dpi);
                assert_eq!((map.apps.len(), map.pinned), (6, 4));
                let y = ((layout.pill.center_y()) * dpi) as i32;
                let intent = |x: f32| map.intent((x * dpi) as i32, y, Payload::Apps);
                for (index, icon) in layout.icons.iter().enumerate() {
                    let on_icon = intent(icon.center_x());
                    assert_eq!(on_icon, Some(DropIntent::OpenWith(index)));
                    let beside = intent(icon.x - theme::ICON_GAP / 2.0 * layout.scale);
                    assert_eq!(beside, Some(DropIntent::Pin(index.min(4))));
                    // Down to the edge of the screen, and up to the label.
                    let x = (icon.center_x() * dpi) as i32;
                    let edge = (viewport.1 * dpi).round() as i32 - 1;
                    let label = (layout.pill.y * dpi) as i32 - 2;
                    let at = |y| map.intent(x, y, Payload::Documents);
                    assert_eq!(at(edge), Some(DropIntent::OpenWith(index)));
                    assert_eq!(at(label), None);
                }
            }
        }
    }

    #[test]
    fn the_wave_moves_no_place_to_drop() {
        let (mut state, frame) = (dock(5, 1), frame());
        let still = layout(&state, &frame);
        point(&mut state, &frame, VW, still.icons[2].center_x());
        let waving = layout(&state, &frame);
        assert_ne!(waving.icons, still.icons);
        assert_eq!(waving.drop_map(&state, 1.0), still.drop_map(&state, 1.0));
    }

    #[test]
    fn a_dock_below_the_edge_opens_nothing() {
        let (mut state, frame) = (dock(3, 0), frame());
        hide(&mut state);
        let layout = layout(&state, &frame);
        let map = layout.drop_map(&state, 1.0);
        let edge = viewport(&frame, 1.0).1 as i32 - 1;
        let x = layout.rest_icons[1].center_x() as i32;
        assert_eq!(map.intent(x, edge, Payload::Documents), None);
    }

    #[test]
    fn a_ring_surrounds_the_app_that_opens_the_files() {
        for frame in every_frame() {
            let mut state = dock(4, 2);
            assert_eq!(layout(&state, &frame).drop_ring, None);
            for index in 0..6 {
                state.hold_files(Some(DropIntent::OpenWith(index)));
                state.set_label_width(120.0);
                let layout = layout(&state, &frame);
                let ring = layout.drop_ring.unwrap();
                let icon = &layout.icons[index];
                assert!(ring.x < icon.x && ring.right() > icon.right());
                assert!(near(ring.center_x(), icon.center_x()));
                assert!(near(ring.center_y(), icon.center_y()));
                // Inside of the dock, and beside its neighbors.
                assert!(ring.y > layout.pill.y + 1.0);
                assert!(ring.bottom() < layout.pill.bottom() - 1.0);
                for (other, icon) in layout.icons.iter().enumerate() {
                    let is_beside = ring.right() < icon.x || ring.x > icon.right();
                    assert!(other == index || is_beside);
                }
                // The label says what happens, instead of a line in a gap.
                let label = layout.tooltip.unwrap();
                assert!(label.bottom() < layout.pill.y);
                assert_eq!(layout.drop_indicator, None);
            }
            state.hold_files(Some(DropIntent::Pin(2)));
            let layout = layout(&state, &frame);
            assert_eq!((layout.drop_ring, layout.tooltip), (None, None));
            let line = layout.drop_indicator.unwrap();
            assert!(line.x > layout.icons[1].right() && line.right() < layout.icons[2].x);
        }
    }

    #[test]
    fn a_wave_needs_a_pointer_and_magnification() {
        let state = dock(5, 0);
        let rest = vec![ICON_REST; 5];
        assert_eq!(wave(&state, &frame(), VW, None), rest);
        let still = DockFrame {
            magnification: 1.0,
            ..frame()
        };
        let x = Some(VW / 2.0);
        assert_eq!(wave(&state, &still, VW, x), rest);
        for scale in [0.7, 1.4] {
            let frame = DockFrame { scale, ..frame() };
            let center = rest_centers(&state, &frame, VW)[2];
            let sizes = wave(&state, &frame, VW, Some(center));
            assert!(near(sizes[2], 44.0 * 1.32), "unscaled, like the springs");
            assert!(sizes[1] > 49.0 && near(sizes[1], sizes[3]));
        }
    }
}
