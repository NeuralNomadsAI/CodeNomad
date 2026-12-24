//! Theme primitives for the Missions left dependency rail (exact parity with
//! `packages/ui/src/components/mission-graph.tsx` and `mission-graph.css`).
use crate::{
    layout::{Layout, dark},
    tokens,
};
use rune::{El, col, el};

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
/// Vertical center of the `task_row` status glyph (`MISSION_ROW_HEIGHT = 37`, 36 px body / 2).
pub const ROW_ANCHOR_Y: f32 = 18.0;

const STROKE_WIDTH: f32 = 1.0;
const DASH_LEN: f32 = 2.0;
const DASH_STRIDE: f32 = 4.0;
const STROKE_OPACITY: f32 = 0.35;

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
}

/// Precomputed left dependency rail geometry for a single task row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowRail {
    pub width: f32,
    pub lanes: Vec<RailLane>,
    /// Leftmost lane `x` connecting horizontally into this row's status glyph.
    pub horizontal_from: Option<f32>,
    /// Dashed upward stub for dependencies outside the loaded window or lane cap.
    pub omitted_up: bool,
    /// Dashed downward stub for dependents outside the loaded window or lane cap.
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
    let color = tokens(dark()).color("text-muted");
    let width = rail.width.max(MISSION_GRAPH_WIDTH);

    // `mirror_x` already places every segment in physical gutter coordinates; keep the decorative
    // gutter's interior LTR so RTL layout does not mirror the absolute bars a second time.
    let mut gutter = col()
        .key(key)
        .dir(rune::Direction::Ltr)
        .w(width)
        .min_w(width)
        .max_w(width)
        .a11y_hidden();

    for lane in &rail.lanes {
        let lx = mirror_x(width, lane.x, STROKE_WIDTH, rtl);
        let seg = match lane.span {
            RailVertical::Through => el()
                .absolute(lx, 0.0)
                .w(STROKE_WIDTH)
                .full_height()
                .fill(color)
                .opacity(STROKE_OPACITY),
            RailVertical::TopToAnchor => el()
                .absolute(lx, 0.0)
                .w(STROKE_WIDTH)
                .h(ROW_ANCHOR_Y + STROKE_WIDTH)
                .fill(color)
                .opacity(STROKE_OPACITY),
            RailVertical::AnchorToBottom => col()
                .absolute(lx, 0.0)
                .w(STROKE_WIDTH)
                .full_height()
                .child(el().w(STROKE_WIDTH).h(ROW_ANCHOR_Y))
                .child(
                    el().w(STROKE_WIDTH)
                        .remaining()
                        .fill(color)
                        .opacity(STROKE_OPACITY),
                ),
        };
        gutter = gutter.child(seg);
    }

    if let Some(arm_x) = rail.horizontal_from {
        let arm_w = (width - arm_x).max(0.0);
        if arm_w > 0.0 {
            let hx = mirror_x(width, arm_x, arm_w, rtl);
            gutter = gutter.child(
                el().absolute(hx, ROW_ANCHOR_Y)
                    .w(arm_w)
                    .h(STROKE_WIDTH)
                    .fill(color)
                    .opacity(STROKE_OPACITY),
            );
        }
    }

    if rail.omitted_up || rail.omitted_down {
        // Horizontal dashed stub starting from the status anchor (or solid arm start so
        // dashed and solid strokes never stack opacity) out to STUB_LANE (`M x y H STUB_LANE`).
        let solid_start = rail.horizontal_from.unwrap_or(width).min(width);
        let mut cursor = solid_start;
        while cursor > STUB_LANE {
            let start = (cursor - DASH_LEN).max(STUB_LANE);
            let seg_w = cursor - start;
            if seg_w > 0.0 {
                let dx = mirror_x(width, start, seg_w, rtl);
                gutter = gutter.child(
                    el().absolute(dx, ROW_ANCHOR_Y)
                        .w(seg_w)
                        .h(STROKE_WIDTH)
                        .fill(color)
                        .opacity(STROKE_OPACITY),
                );
            }
            cursor -= DASH_STRIDE;
        }
        let sx = mirror_x(width, STUB_LANE, STROKE_WIDTH, rtl);
        if rail.omitted_up {
            // Symmetric vertical dashed rise (`V y - STUB`), 2px gap above ROW_ANCHOR_Y.
            let mut offset = DASH_LEN;
            while offset < STUB_LEN {
                let seg_h = DASH_LEN.min(STUB_LEN - offset);
                let top = (ROW_ANCHOR_Y - offset - seg_h).max(0.0);
                gutter = gutter.child(
                    el().absolute(sx, top)
                        .w(STROKE_WIDTH)
                        .h(seg_h)
                        .fill(color)
                        .opacity(STROKE_OPACITY),
                );
                offset += DASH_STRIDE;
            }
        }
        if rail.omitted_down {
            // Symmetric vertical dashed fall (`V y + STUB`), 2px gap below ROW_ANCHOR_Y + 1px bar.
            let mut offset = DASH_LEN;
            while offset < STUB_LEN {
                let seg_h = DASH_LEN.min(STUB_LEN - offset);
                gutter = gutter.child(
                    el().absolute(sx, ROW_ANCHOR_Y + STROKE_WIDTH + offset)
                        .w(STROKE_WIDTH)
                        .h(seg_h)
                        .fill(color)
                        .opacity(STROKE_OPACITY),
                );
                offset += DASH_STRIDE;
            }
        }
    }

    gutter
}
