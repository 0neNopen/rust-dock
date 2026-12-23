//! Dock geometry: a `taffy` flex row with magnified icons, plus hit-testing.
//!
//! Coordinates are DIPs inside the overlay canvas, whose bottom edge is the
//! bottom of the primary monitor, or the top of a visible taskbar.

use taffy::prelude::*;

use crate::core::dock_state::{DockState, ICON_REST};
use crate::core::geometry::{RectF, RectPx};
use crate::ui::theme;

/// Free space kept between the pill and the monitor edges.
const SCREEN_MARGIN: f32 = 8.0;
/// Room for the widest possible magnification wave.
const WAVE_ALLOWANCE: f32 = 60.0;
const MAX_MAGNIFICATION: f32 = 1.6;
const DROP_INDICATOR_WIDTH: f32 = 2.0;
const DROP_INDICATOR_HEIGHT: f32 = 38.0;
/// Height of the strip that wakes a hidden dock, in physical pixels. The pointer
/// stops at the edge of the screen, so it cannot jump over this strip.
pub const EDGE_STRIP_PX: i32 = 2;
/// Extra width of that strip on each side of the pill.
const EDGE_STRIP_OVERHANG: f32 = 40.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dot {
    pub cx: f32,
    pub cy: f32,
    pub diameter: f32,
    pub focused: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DockLayoutSnapshot {
    /// The requested scale, reduced when the row would not fit the monitor.
    pub scale: f32,
    pub pill: RectF,
    pub icons: Vec<RectF>,
    pub separator: Option<RectF>,
    pub dots: Vec<Option<Dot>>,
    pub tooltip: Option<RectF>,
    pub drop_indicator: Option<RectF>,
    /// Where the icon that is being dragged floats.
    pub drag_icon: Option<(usize, RectF)>,
    /// The canvas ends at a visible taskbar and not at the edge of the screen.
    pub above_taskbar: bool,
    viewport_h: f32,
}

/// Height of the overlay canvas that fits the tallest icon and its tooltip.
pub fn canvas_height(scale: f32) -> f32 {
    let tallest = theme::DOCK_BOTTOM_MARGIN
        + theme::ICON_BOTTOM_INSET
        + ICON_REST * MAX_MAGNIFICATION
        + theme::TOOLTIP_RISE
        + 4.0;
    (tallest * scale).ceil()
}

struct Row {
    scale: f32,
    pill: RectF,
    icons: Vec<RectF>,
    separator: Option<RectF>,
}

/// Lays out one row of icons with the given unscaled sizes.
fn layout_row(
    sizes: &[f32],
    pinned: usize,
    viewport_w: f32,
    viewport_h: f32,
    scale: f32,
    slide: f32,
) -> Row {
    let count = sizes.len();
    let has_separator = pinned > 0 && pinned < count;
    let children = count + usize::from(has_separator);
    let rest_width = count as f32 * ICON_REST
        + children.saturating_sub(1) as f32 * theme::ICON_GAP
        + f32::from(u8::from(has_separator))
        + 2.0 * theme::DOCK_PAD_X;
    let fit = (viewport_w - 2.0 * SCREEN_MARGIN) / (rest_width + WAVE_ALLOWANCE);
    let s = scale.min(fit).max(0.1);

    let mut tree: TaffyTree<()> = TaffyTree::with_capacity(children + 1);
    tree.disable_rounding();
    let leaf = |w: f32, h: f32, margin_bottom: f32| Style {
        size: Size {
            width: length(w * s),
            height: length(h * s),
        },
        margin: Rect {
            left: zero(),
            right: zero(),
            top: zero(),
            bottom: length(margin_bottom * s),
        },
        flex_shrink: 0.0,
        ..Default::default()
    };
    // Leaves with definite sizes cannot fail to lay out.
    const VALID: &str = "a flat taffy tree is always valid";
    let mut nodes = Vec::with_capacity(children);
    for (index, size) in sizes.iter().enumerate() {
        if has_separator && index == pinned {
            // Center the hairline on the resting icons.
            let lift = (ICON_REST - theme::SEPARATOR_HEIGHT) / 2.0;
            nodes.push(
                tree.new_leaf(leaf(1.0, theme::SEPARATOR_HEIGHT, lift))
                    .expect(VALID),
            );
        }
        nodes.push(tree.new_leaf(leaf(*size, *size, 0.0)).expect(VALID));
    }
    let root = tree
        .new_with_children(
            Style {
                display: Display::Flex,
                // Icons stand on a common baseline and overflow upwards.
                align_items: Some(AlignItems::FlexEnd),
                gap: Size {
                    width: length(theme::ICON_GAP * s),
                    height: zero(),
                },
                padding: Rect {
                    left: length(theme::DOCK_PAD_X * s),
                    right: length(theme::DOCK_PAD_X * s),
                    top: zero(),
                    bottom: length(theme::ICON_BOTTOM_INSET * s),
                },
                size: Size {
                    width: auto(),
                    height: length(theme::DOCK_PILL_HEIGHT * s),
                },
                min_size: Size {
                    width: length(theme::DOCK_PILL_HEIGHT * s),
                    height: auto(),
                },
                ..Default::default()
            },
            &nodes,
        )
        .expect(VALID);
    tree.compute_layout(root, Size::MAX_CONTENT).expect(VALID);

    let size = tree.layout(root).expect(VALID).size;
    let travel =
        theme::DOCK_PILL_HEIGHT + theme::DOCK_BOTTOM_MARGIN + ICON_REST * (MAX_MAGNIFICATION - 1.0);
    let pill = RectF::new(
        (viewport_w - size.width) / 2.0,
        viewport_h - (theme::DOCK_BOTTOM_MARGIN + theme::DOCK_PILL_HEIGHT - slide * travel) * s,
        size.width,
        size.height,
    );
    let mut rects: Vec<RectF> = nodes
        .iter()
        .map(|node| {
            let l = tree.layout(*node).expect(VALID);
            RectF::new(
                pill.x + l.location.x,
                pill.y + l.location.y,
                l.size.width,
                l.size.height,
            )
        })
        .collect();
    let separator = has_separator.then(|| rects.remove(pinned));
    Row {
        scale: s,
        pill,
        icons: rects,
        separator,
    }
}

/// Icon centers with no magnification. These are the stable anchors for the
/// magnification wave and for drag targets.
pub fn rest_centers(state: &DockState, viewport_w: f32, scale: f32) -> Vec<f32> {
    let sizes = vec![ICON_REST; state.items().len()];
    layout_row(&sizes, state.pinned_count(), viewport_w, 0.0, scale, 0.0)
        .icons
        .iter()
        .map(RectF::center_x)
        .collect()
}

/// The pill as it rests on screen, whatever the dock is doing right now.
pub fn resting_pill(state: &DockState, viewport_w: f32, viewport_h: f32, scale: f32) -> RectF {
    let sizes = vec![ICON_REST; state.items().len()];
    let pinned = state.pinned_count();
    layout_row(&sizes, pinned, viewport_w, viewport_h, scale, 0.0).pill
}

pub fn compute_dock_layout(
    state: &DockState,
    viewport_w: f32,
    viewport_h: f32,
    scale: f32,
) -> DockLayoutSnapshot {
    let pinned = state.pinned_count();
    let Row {
        scale: s,
        pill,
        icons,
        separator,
    } = layout_row(
        &state.icon_sizes(),
        pinned,
        viewport_w,
        viewport_h,
        scale,
        state.slide(),
    );

    let dots = state
        .items()
        .iter()
        .zip(&icons)
        .map(|(item, icon)| {
            let diameter = if item.focused {
                theme::DOT_SIZE_ACTIVE
            } else {
                theme::DOT_SIZE_RUNNING
            };
            (!item.windows.is_empty()).then(|| Dot {
                cx: icon.center_x(),
                cy: pill.bottom() - (theme::DOT_BOTTOM_INSET + theme::DOT_SIZE_ACTIVE / 2.0) * s,
                diameter: diameter * s,
                focused: item.focused,
            })
        })
        .collect();

    let tooltip = state.tooltip_index().map(|index| {
        let icon = icons[index];
        let widest = (viewport_w - 2.0 * SCREEN_MARGIN).min(theme::TOOLTIP_MAX_WIDTH * s);
        let w = ((state.label_width() + 2.0 * theme::TOOLTIP_PAD_X) * s).min(widest);
        let rightmost = viewport_w - SCREEN_MARGIN - w;
        RectF::new(
            (icon.center_x() - w / 2.0)
                .min(rightmost)
                .max(SCREEN_MARGIN),
            icon.y - theme::TOOLTIP_RISE * s,
            w,
            theme::TOOLTIP_HEIGHT * s,
        )
    });

    let drop_indicator = state.drop_slot().map(|slot| {
        let half_gap = theme::ICON_GAP * s / 2.0;
        let x = match (
            slot.checked_sub(1).and_then(|i| icons.get(i)),
            icons.first(),
        ) {
            (Some(left), _) => left.right() + half_gap,
            (None, Some(first)) => first.x - half_gap,
            (None, None) => pill.center_x(),
        };
        let (w, h) = (DROP_INDICATOR_WIDTH * s, DROP_INDICATOR_HEIGHT * s);
        let center_y = pill.bottom() - (theme::ICON_BOTTOM_INSET + ICON_REST / 2.0) * s;
        RectF::new(x - w / 2.0, center_y - h / 2.0, w, h)
    });
    let drag_icon = state.dragging().map(|(index, x)| {
        let slot = icons[index];
        (index, RectF::new(x - slot.w / 2.0, slot.y, slot.w, slot.h))
    });

    DockLayoutSnapshot {
        scale: s,
        pill,
        icons,
        separator,
        dots,
        tooltip,
        drop_indicator,
        drag_icon,
        above_taskbar: false,
        viewport_h,
    }
}

impl DockLayoutSnapshot {
    /// The icon at a point. Gaps belong to the nearest icon, and so does the
    /// space below an icon, down to the screen edge.
    pub fn hit_test(&self, x: f32, y: f32) -> Option<usize> {
        let half_gap = theme::ICON_GAP * self.scale / 2.0;
        self.icons.iter().position(|icon| {
            x >= icon.x - half_gap
                && x < icon.right() + half_gap
                && y >= icon.y.min(self.pill.y)
                && y < self.viewport_h
        })
    }

    /// The height of the edge strip in DIPs.
    ///
    /// Above a visible taskbar, the pointer passes the strip on its way down. The
    /// strip then fills the gap below the dock, which is more than a mouse moves
    /// between two reports. Two pixels would miss most quick movements.
    fn edge_strip_height(&self) -> f32 {
        if self.above_taskbar {
            theme::DOCK_BOTTOM_MARGIN * self.scale
        } else {
            // A pixel is never larger than a DIP.
            EDGE_STRIP_PX as f32
        }
    }

    /// The horizontal range of the edge strip.
    fn edge_strip_x(&self) -> (f32, f32) {
        let overhang = EDGE_STRIP_OVERHANG * self.scale;
        (
            (self.pill.x - overhang).max(0.0),
            self.pill.right() + overhang,
        )
    }

    /// Whether the pointer is on the pill, an icon or the edge strip, not merely
    /// on a tooltip.
    pub fn is_over_dock(&self, x: f32, y: f32) -> bool {
        let below_top = y >= self.pill.y && y < self.viewport_h;
        let on_pill = below_top && x >= self.pill.x && x < self.pill.right();
        let (left, right) = self.edge_strip_x();
        let strip_top = self.viewport_h - self.edge_strip_height();
        let on_strip = y >= strip_top && y < self.viewport_h && x >= left && x < right;
        on_pill || on_strip || self.hit_test(x, y).is_some()
    }

    /// Rectangles that form the window region while the dock is shown.
    /// `engaged` extends them to the edge strip, so that a pointer resting there
    /// does not count as having left the dock. The region is never empty, even
    /// while the pill itself is still below the canvas.
    pub fn region_rects_px(&self, dpi_scale: f32, engaged: bool) -> Vec<RectPx> {
        let mut pill = self.pill;
        if engaged {
            pill.h = pill.h.max(self.viewport_h - pill.y);
        }
        let raised = self.icons.iter().filter(|i| i.y < self.pill.y);
        let raised = raised.copied().reduce(RectF::union);
        let dragged = self.drag_icon.map(|(_, rect)| rect);
        let canvas_bottom = (self.viewport_h * dpi_scale).round() as i32;
        let mut region: Vec<RectPx> = [Some(pill), raised, dragged, self.tooltip]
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

    pub fn outer_bounds_px(&self, dpi_scale: f32) -> RectPx {
        self.region_rects_px(dpi_scale, false)
            .into_iter()
            .reduce(RectPx::union)
            .unwrap_or_default()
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
    use crate::core::animation::magnified_sizes_at;
    use crate::core::dock_state::RunningWindow;
    use crate::dock_store::PinnedApp;

    const VW: f32 = 1920.0;

    fn dock(pinned: usize, running: usize) -> DockState {
        let pins: Vec<_> = (0..pinned)
            .map(|i| PinnedApp {
                id: format!("p{i}"),
                exe_path: String::new(),
                aumid: None,
                display_name: format!("Pinned {i}"),
                launch_path: None,
            })
            .collect();
        let windows: Vec<_> = (0..running)
            .map(|i| RunningWindow {
                id: i as isize + 1,
                app_key: format!("r{i}"),
                window_key: None,
                exe_path: String::new(),
                aumid: None,
                app_name: format!("Running {i}"),
                title: String::new(),
                minimized: false,
            })
            .collect();
        let mut state = DockState::new(VisibilityMode::AlwaysVisible);
        state.reconcile(&pins, &windows, Some(1));
        state
    }

    fn magnify(state: &mut DockState, index: usize, vw: f32, scale: f32, ratio: f32) {
        let centers = rest_centers(state, vw, scale);
        let layout = compute_dock_layout(state, vw, canvas_height(scale), scale);
        let s = layout.scale;
        let sizes: Vec<f32> = magnified_sizes_at(
            &centers,
            Some(centers[index]),
            ICON_REST * s,
            ICON_REST * ratio * s,
            theme::MAGNIFY_RADIUS * s,
        )
        .iter()
        .map(|size| size / s)
        .collect();
        state.set_icon_targets(&sizes);
        (0..300).for_each(|_| state.tick(1.0 / 60.0));
    }

    fn assert_no_overlap(layout: &DockLayoutSnapshot, context: &str) {
        for pair in layout.icons.windows(2) {
            assert!(pair[1].x >= pair[0].right() + 1.0, "{context}: {pair:?}");
        }
        if let (Some(first), Some(last)) = (layout.icons.first(), layout.icons.last()) {
            assert!(first.x >= layout.pill.x && last.right() <= layout.pill.right() + 0.01);
        }
    }

    #[test]
    fn the_resting_pill_matches_the_design_tokens() {
        let state = dock(3, 2);
        let vh = canvas_height(1.0);
        let layout = compute_dock_layout(&state, VW, vh, 1.0);
        assert_eq!(layout.pill.h, 62.0);
        assert!((layout.pill.bottom() - (vh - 10.0)).abs() < 0.01);
        assert!((layout.pill.center_x() - VW / 2.0).abs() < 0.01);
        // 5 icons, 4 gaps, 1 separator with its own gap, 2 pads.
        assert!((layout.pill.w - (5.0 * 44.0 + 5.0 * 8.0 + 1.0 + 24.0)).abs() < 0.01);
        assert!(layout.icons.iter().all(|i| i.w == 44.0 && i.h == 44.0));
        let separator = layout.separator.unwrap();
        assert_eq!((separator.w, separator.h), (1.0, 30.0));
        assert!(separator.x > layout.icons[2].right() && separator.right() < layout.icons[3].x);
    }

    #[test]
    fn the_separator_needs_both_sections() {
        for (pinned, running) in [(0, 3), (3, 0), (0, 0)] {
            let layout = compute_dock_layout(&dock(pinned, running), VW, 200.0, 1.0);
            assert_eq!(layout.separator, None);
        }
        let empty = compute_dock_layout(&dock(0, 0), VW, 200.0, 1.0);
        assert!(empty.pill.w >= 62.0, "an empty dock is still a pill");
    }

    #[test]
    fn icons_never_overlap_or_leave_the_monitor() {
        for count in 1..=25 {
            for scale in [0.85, 1.0, 1.25, 1.5] {
                for vw in [1920.0, 1536.0, 1280.0] {
                    let mut state = dock(count / 2, count - count / 2);
                    let context = format!("{count} icons, scale {scale}, width {vw}");
                    assert_no_overlap(
                        &compute_dock_layout(&state, vw, canvas_height(scale), scale),
                        &context,
                    );
                    magnify(&mut state, count / 2, vw, scale, 1.6);
                    let layout = compute_dock_layout(&state, vw, canvas_height(scale), scale);
                    assert_no_overlap(&layout, &context);
                    assert!(
                        layout.pill.x >= 0.0 && layout.pill.right() <= vw,
                        "{context}"
                    );
                }
            }
        }
    }

    #[test]
    fn magnified_icons_rise_above_the_pill_but_stay_on_the_canvas() {
        for scale in [0.85, 1.0, 1.5] {
            let mut state = dock(5, 0);
            magnify(&mut state, 2, VW, scale, 1.6);
            state.set_hovered(Some(2));
            let layout = compute_dock_layout(&state, VW, canvas_height(scale), scale);
            let rest_bottom = layout.pill.bottom() - 10.0 * scale;
            assert!(layout.icons[2].y < layout.pill.y);
            assert!(layout
                .icons
                .iter()
                .all(|i| (i.bottom() - rest_bottom).abs() < 0.01));
            assert!(layout.tooltip.unwrap().y >= 0.0);
        }
    }

    #[test]
    fn dots_sit_under_running_icons_only() {
        let layout = compute_dock_layout(&dock(1, 2), VW, 200.0, 1.0);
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
    fn the_tooltip_is_centered_and_clamped_to_the_viewport() {
        let mut state = dock(3, 0);
        state.set_hovered(Some(1));
        state.set_label_width(80.0);
        let layout = compute_dock_layout(&state, VW, 200.0, 1.0);
        let tooltip = layout.tooltip.unwrap();
        assert_eq!(tooltip.w, 80.0 + 22.0);
        assert!((tooltip.center_x() - layout.icons[1].center_x()).abs() < 0.01);
        assert_eq!(tooltip.y, layout.icons[1].y - 32.0);

        state.set_label_width(5000.0);
        for vw in [200.0, 320.0] {
            let tooltip = compute_dock_layout(&state, vw, 200.0, 1.0).tooltip.unwrap();
            assert!(tooltip.x >= 0.0 && tooltip.right() <= vw);
        }
    }

    #[test]
    fn hit_testing_maps_points_to_icons() {
        let layout = compute_dock_layout(&dock(3, 1), VW, 200.0, 1.0);
        for (index, icon) in layout.icons.iter().enumerate() {
            let y = icon.y + 5.0;
            assert_eq!(layout.hit_test(icon.center_x(), y), Some(index));
            assert_eq!(layout.hit_test(icon.x + 0.5, y), Some(index));
            assert_eq!(layout.hit_test(icon.right() - 0.5, y), Some(index));
            assert_eq!(
                layout.hit_test(icon.center_x(), 199.0),
                Some(index),
                "screen edge"
            );
        }
        let gap = (layout.icons[0].right() + layout.icons[1].x) / 2.0;
        assert!(
            layout.hit_test(gap, 160.0).is_some(),
            "gaps have no dead zone"
        );
        assert_eq!(layout.hit_test(layout.icons[0].center_x(), 20.0), None);
        assert_eq!(layout.hit_test(layout.pill.x + 2.0, 160.0), None, "padding");
        assert!(layout.is_over_dock(layout.pill.x + 2.0, 160.0));
        assert!(!layout.is_over_dock(layout.pill.x - 2.0, 160.0));
        assert!(!layout.is_over_dock(layout.icons[0].center_x(), 20.0));
    }

    #[test]
    fn the_resting_region_is_exactly_the_pill() {
        for dpi_scale in [1.0, 1.25, 1.5] {
            let layout = compute_dock_layout(&dock(3, 1), VW / dpi_scale, 200.0, 1.0);
            let rects = layout.region_rects_px(dpi_scale, false);
            assert_eq!(rects, [layout.pill.to_px(dpi_scale)]);
            assert_eq!(layout.outer_bounds_px(dpi_scale), rects[0]);
        }
    }

    #[test]
    fn the_region_grows_for_icons_tooltip_and_the_screen_edge() {
        let mut state = dock(3, 0);
        magnify(&mut state, 1, VW, 1.0, 1.41);
        state.set_hovered(Some(1));
        let layout = compute_dock_layout(&state, VW, 200.0, 1.0);
        let bounds = layout.outer_bounds_px(1.0);
        assert!(bounds.top as f32 <= layout.tooltip.unwrap().y);
        assert_eq!(bounds.bottom, 190);
        let engaged = layout.region_rects_px(1.0, true);
        assert_eq!(engaged.iter().map(|r| r.bottom).max(), Some(200));
        assert!(engaged.iter().all(|r| r.top >= 0 && r.width() < 300));
    }

    #[test]
    fn a_hidden_dock_leaves_the_canvas_and_keeps_an_edge_strip() {
        let mut state = dock(3, 0);
        state.set_mode(VisibilityMode::AutoHide);
        (0..300).for_each(|_| state.tick(1.0 / 60.0));
        assert!(state.is_fully_hidden());
        let layout = compute_dock_layout(&state, VW, 200.0, 1.0);
        assert!(layout.icons.iter().all(|i| i.y >= 200.0));
        assert!(layout.pill.y >= 200.0);
        let strip = layout.edge_strip_px(1.0);
        assert_eq!((strip.top, strip.bottom), (198, 200));
        assert!(strip.width() as f32 >= layout.pill.w && strip.width() < 400);
    }

    /// `SetWindowRgn` with nothing in it makes Windows report that the pointer
    /// left, although it still rests on the screen edge.
    #[test]
    fn the_region_is_never_empty_while_the_dock_slides() {
        for dpi_scale in [1.0, 1.25, 1.5] {
            let mut state = dock(3, 0);
            state.set_mode(VisibilityMode::AutoHide);
            (0..300).for_each(|_| state.tick(1.0 / 60.0));
            state.pointer_entered();
            let mut frames = 0;
            while state.needs_animation_tick() {
                let layout = compute_dock_layout(&state, VW / dpi_scale, 127.0, 1.0);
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
        for (dpi_scale, above_taskbar) in [
            (1.0_f32, false),
            (1.25, false),
            (1.5, false),
            (1.0, true),
            (1.25, true),
            (1.5, true),
        ] {
            let mut layout = compute_dock_layout(&dock(3, 1), VW / dpi_scale, 200.0, 1.0);
            layout.above_taskbar = above_taskbar;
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

    /// A mouse reports at least 125 times a second. At 1000 DIPs per second it
    /// moves 8 DIPs in between.
    #[test]
    fn a_quick_pointer_cannot_jump_over_the_strip_above_a_taskbar() {
        for dpi_scale in [1.0_f32, 1.25, 1.5] {
            for scale in [0.85, 1.0, 1.5] {
                let mut layout = compute_dock_layout(&dock(3, 1), VW, 200.0, scale);
                assert_eq!(layout.edge_strip_px(dpi_scale).height(), 2, "screen edge");
                layout.above_taskbar = true;
                let strip = layout.edge_strip_px(dpi_scale);
                assert!(strip.height() as f32 >= 8.0 * dpi_scale);
                // It never claims more than the gap below the resting dock.
                assert!(strip.top >= layout.pill.to_px(dpi_scale).bottom - 1);
            }
        }
    }

    #[test]
    fn dragging_shows_an_indicator_in_the_target_gap() {
        let mut state = dock(4, 0);
        let centers = rest_centers(&state, VW, 1.0);
        state.press(0, centers[0]);
        state.drag_to(centers[2] + 4.0, &centers);
        let layout = compute_dock_layout(&state, VW, 200.0, 1.0);
        let indicator = layout.drop_indicator.unwrap();
        assert!(indicator.x > layout.icons[2].right() && indicator.right() < layout.icons[3].x);
        let (index, floating) = layout.drag_icon.unwrap();
        assert_eq!(index, 0);
        assert!((floating.center_x() - (centers[2] + 4.0)).abs() < 0.01);
        assert_eq!(layout.tooltip, None);
    }
}
