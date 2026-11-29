//! Theme primitives for the Missions left dependency rail (exact parity with
//! `packages/ui/src/components/mission-graph.tsx` and `mission-graph.css`).
use crate::{
    layout::{Layout, dark},
    tokens,
};
use rune::{Color, El, col, el};

/// Base gutter width (`MISSION_GRAPH_WIDTH` in `mission-graph.tsx`).
pub const MISSION_GRAPH_WIDTH: f32 = 30.0;
/// Inline-start offset of lane 0 (`FIRST_LANE` in `mission-graph.tsx`).
pub const FIRST_LANE: f32 = 14.0;
/// Spacing between adjacent parallel lanes (`LANE_STEP` in `mission-graph.tsx`).
pub const LANE_STEP: f32 = 6.0;
/// Breathing room between the last lane and the task status glyph (`LANE_MARGIN`).
pub const LANE_MARGIN: f32 = 10.0;
/// Dashed omitted-stub vertical length (`STUB` in `mission-graph.tsx`).
pub const STUB_LEN: f32 = 8.0;
/// Dashed omitted-stub lane offset (`STUB_LANE` in `mission-graph.tsx`).
pub const STUB_LANE: f32 = 10.0;
/// Vertical center of the `task_card` header status glyph (`py(2) + min_h(30) / 2`).
pub const ROW_ANCHOR_Y: f32 = 17.0;

const STROKE_WIDTH: f32 = 1.0;
const DASH_LEN: f32 = 2.0;
const DASH_STRIDE: f32 = 4.0;
const NORMAL_OPACITY: f32 = 0.35;
const CYCLE_OPACITY: f32 = 0.65;

/// Vertical extent of a dependency rail lane within one task row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RailVertical {
    /// Lane passes straight through this row from top edge to bottom edge.
    Through,
    /// Lane enters from the top edge and terminates at this row's status anchor.
    TopToAnchor,
    /// Lane originates at this row's status anchor and descends to the bottom edge.
    AnchorToBottom,
}

/// One vertical lane segment drawn inside a task row's left dependency rail.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RailLane {
    pub x: f32,
    pub span: RailVertical,
    pub cycle: bool,
}

/// Precomputed left dependency rail geometry for a single task row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowRail {
    pub width: f32,
    pub lanes: Vec<RailLane>,
    /// Leftmost lane `x` connecting horizontally into this row's status glyph, plus cycle flag.
    pub horizontal_from: Option<(f32, bool)>,
    /// Dashed upward stub for dependencies outside the loaded window.
    pub omitted_up: bool,
    /// Dashed downward stub for dependents outside the loaded window.
    pub omitted_down: bool,
}

/// Mirror a horizontal segment `[x, x + w]` when rendering in RTL (`dir="rtl"`).
pub fn mirror_x(width: f32, x: f32, seg_w: f32, rtl: bool) -> f32 {
    if rtl { (width - x - seg_w).max(0.0) } else { x }
}

/// Render the `aria-hidden` per-row dependency rail gutter matching `mission-graph.tsx` /
/// `mission-graph.css` (`stroke: var(--text-muted); stroke-width: 1; opacity: 0.35`,
/// dashed `2 2` omitted stubs, and RTL horizontal mirroring).
pub fn task_rail_gutter(key: String, rail: &RowRail, rtl: bool) -> El {
    let t = tokens(dark());
    let normal_color = t.color("text-muted");
    let cycle_color = t.color("status-warning");
    let width = rail.width.max(MISSION_GRAPH_WIDTH);

    let mut gutter = col()
        .key(key)
        .w(width)
        .min_w(width)
        .max_w(width)
        .a11y_hidden();

    for lane in &rail.lanes {
        let (color, alpha) = segment_paint(lane.cycle, normal_color, cycle_color);
        let lx = mirror_x(width, lane.x, STROKE_WIDTH, rtl);
        let seg = match lane.span {
            RailVertical::Through => el()
                .absolute(lx, 0.0)
                .w(STROKE_WIDTH)
                .full_height()
                .fill(color)
                .opacity(alpha),
            RailVertical::TopToAnchor => el()
                .absolute(lx, 0.0)
                .w(STROKE_WIDTH)
                .h(ROW_ANCHOR_Y + STROKE_WIDTH)
                .fill(color)
                .opacity(alpha),
            RailVertical::AnchorToBottom => col()
                .absolute(lx, 0.0)
                .w(STROKE_WIDTH)
                .full_height()
                .child(el().w(STROKE_WIDTH).h(ROW_ANCHOR_Y))
                .child(el().w(STROKE_WIDTH).remaining().fill(color).opacity(alpha)),
        };
        gutter = gutter.child(seg);
    }

    if let Some((arm_x, cycle)) = rail.horizontal_from {
        let (color, alpha) = segment_paint(cycle, normal_color, cycle_color);
        let arm_w = (width - arm_x).max(0.0);
        if arm_w > 0.0 {
            let hx = mirror_x(width, arm_x, arm_w, rtl);
            gutter = gutter.child(
                el().absolute(hx, ROW_ANCHOR_Y)
                    .w(arm_w)
                    .h(STROKE_WIDTH)
                    .fill(color)
                    .opacity(alpha),
            );
        }
    }

    if rail.omitted_up || rail.omitted_down {
        // Horizontal dashed stub from STUB_LANE to the status anchor (`M x y H STUB_LANE`).
        let mut cursor = STUB_LANE;
        while cursor < width {
            let seg_w = DASH_LEN.min(width - cursor);
            let dx = mirror_x(width, cursor, seg_w, rtl);
            gutter = gutter.child(
                el().absolute(dx, ROW_ANCHOR_Y)
                    .w(seg_w)
                    .h(STROKE_WIDTH)
                    .fill(normal_color)
                    .opacity(NORMAL_OPACITY),
            );
            cursor += DASH_STRIDE;
        }
        let sx = mirror_x(width, STUB_LANE, STROKE_WIDTH, rtl);
        if rail.omitted_up {
            // Vertical dashed rise (`V y - STUB`).
            let mut offset = DASH_LEN;
            while offset <= STUB_LEN {
                let seg_h = DASH_LEN.min(offset);
                let top = (ROW_ANCHOR_Y - offset).max(0.0);
                gutter = gutter.child(
                    el().absolute(sx, top)
                        .w(STROKE_WIDTH)
                        .h(seg_h)
                        .fill(normal_color)
                        .opacity(NORMAL_OPACITY),
                );
                offset += DASH_STRIDE;
            }
        }
        if rail.omitted_down {
            // Vertical dashed fall (`V y + STUB`).
            let mut offset = DASH_LEN;
            while offset <= STUB_LEN {
                let seg_h = DASH_LEN.min(STUB_LEN - offset + DASH_LEN);
                gutter = gutter.child(
                    el().absolute(sx, ROW_ANCHOR_Y + offset)
                        .w(STROKE_WIDTH)
                        .h(seg_h)
                        .fill(normal_color)
                        .opacity(NORMAL_OPACITY),
                );
                offset += DASH_STRIDE;
            }
        }
    }

    gutter
}

fn segment_paint(cycle: bool, normal: Color, warning: Color) -> (Color, f32) {
    if cycle {
        (warning, CYCLE_OPACITY)
    } else {
        (normal, NORMAL_OPACITY)
    }
}
