use super::{SectionDrag, status_section_drag_ghost, status_section_drop_indicator};
use crate::layout::Layout;
use rune::{DragAutoScroll, El, ElementInfo, ScrollSpec, col};

pub const STATUS_SECTIONS_SCROLL_KEY: &str = "status-sections-scroll";

const SECTION_EDGE_AUTOSCROLL_ZONE: f32 = 28.0;
const SECTION_EDGE_AUTOSCROLL_MIN_SPEED: f32 = 60.0;
const SECTION_EDGE_AUTOSCROLL_MAX_SPEED: f32 = 600.0;

/// App-owned pointer drag state for the sortable Status sections column.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SectionDragState {
    dragging: Option<&'static str>,
    preview: Option<(Option<f32>, f32)>,
    pointer: Option<[f32; 2]>,
}

impl SectionDragState {
    pub fn dragging_id(&self) -> Option<&'static str> {
        self.dragging
    }

    pub fn is_dragging(&self, section_id: &str) -> bool {
        self.dragging == Some(section_id)
    }

    pub fn preview(&self) -> Option<(Option<f32>, f32)> {
        self.preview
    }

    pub fn cancel(&mut self) {
        self.dragging = None;
        self.preview = None;
        self.pointer = None;
    }

    pub fn handle(
        &mut self,
        section_id: &'static str,
        drag: SectionDrag,
        on_step: impl FnOnce(i8),
    ) {
        match drag {
            SectionDrag::Start => {
                self.dragging = Some(section_id);
                self.preview = None;
                self.pointer = None;
            }
            SectionDrag::Move {
                indicator_y,
                ghost_y,
                pointer,
            } => {
                if self.dragging == Some(section_id) {
                    self.preview = Some((indicator_y, ghost_y));
                    self.pointer = Some(pointer);
                }
            }
            SectionDrag::Step(dir) => on_step(dir),
            SectionDrag::End => self.cancel(),
        }
    }
}

/// Scrollable Status sections host with out-of-flow insertion preview, floating header drag ghost,
/// mid-drag scroll preview sync, and Rune's native vertical pointer-drag edge auto-scroll.
pub fn status_sections_viewport<S: 'static>(
    state: &SectionDragState,
    state_mut: fn(&mut S) -> &mut SectionDragState,
    dragging_label: Option<&str>,
    sections: Vec<El>,
    on_scroll: impl Fn(f32, f32) + 'static,
) -> El {
    let mut sections_col = col().full_width().children(sections);
    if let (Some(section_id), Some(pointer)) = (state.dragging, state.pointer) {
        sections_col = sections_col.on_layout_tx(move |_: &mut S, _, tx| {
            tx.live_only();
            tx.read_elements(move |s: &mut S, elements, tx| {
                let drag = (state_mut)(s);
                if drag.dragging == Some(section_id)
                    && let Some(preview) = section_drag_preview(elements, section_id, pointer)
                    && drag.preview != Some(preview)
                {
                    drag.preview = Some(preview);
                    tx.instant();
                } else {
                    tx.live_only();
                }
            });
        });
    }
    let mut scroller = col()
        .key(STATUS_SECTIONS_SCROLL_KEY)
        .full_width()
        .full_height()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .on_scroll_offset(move |at| on_scroll(at.offset[1], at.max[1]))
        .child(sections_col);
    if state.dragging.is_some() {
        scroller = scroller.scroll_drag_auto_scroll(
            DragAutoScroll::new(
                SECTION_EDGE_AUTOSCROLL_ZONE,
                SECTION_EDGE_AUTOSCROLL_MAX_SPEED,
            )
            .min_speed(SECTION_EDGE_AUTOSCROLL_MIN_SPEED)
            .on_pointer_drag(true),
        );
    }
    let drop_indicator = state
        .preview
        .and_then(|(indicator_y, _)| indicator_y)
        .map(status_section_drop_indicator);
    let drag_ghost = dragging_label
        .zip(state.preview)
        .map(|(title, (_, ghost_y))| status_section_drag_ghost(title, ghost_y));
    col()
        .key("status-sections-viewport")
        .full_width()
        .child(scroller)
        .children(drag_ghost)
        .children(drop_indicator)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SectionDropPreview {
    /// Local Y offset inside the drag overlay host for the out-of-flow insertion line,
    /// or `None` when the pointer is outside valid drop bounds or over the source section.
    pub(super) indicator_y: Option<f32>,
    /// Local Y offset inside the drag overlay host for rendering the floating drag ghost.
    pub(super) ghost_y: f32,
}

pub(super) fn drop_distance(elements: &[ElementInfo], source: &str, [x, y]: [f32; 2]) -> isize {
    let Some(located) = locate(elements, source, [x, y]) else {
        return 0;
    };
    match located.target {
        Some((to, _)) => to as isize - located.from as isize,
        None => 0,
    }
}

/// Recomputes `(indicator_y, ghost_y)` for an active section drag against the latest layout,
/// used to keep the drop indicator in sync when the Status viewport scrolls mid-drag.
pub fn section_drag_preview(
    elements: &[ElementInfo],
    section_id: &str,
    point: [f32; 2],
) -> Option<(Option<f32>, f32)> {
    let key = format!("status-grip-{section_id}");
    let preview = drop_preview(elements, &key, point)?;
    Some((preview.indicator_y, preview.ghost_y))
}

pub(super) fn drop_preview(
    elements: &[ElementInfo],
    source: &str,
    [x, y]: [f32; 2],
) -> Option<SectionDropPreview> {
    let located = locate(elements, source, [x, y])?;
    let indicator_y = located.target.and_then(|(target, rect)| {
        let boundary = if target > located.from {
            rect[1] + rect[3]
        } else if target < located.from {
            rect[1]
        } else {
            return None;
        };
        let max_top = (located.clamp_max_y - 2.0).max(located.clamp_min_y);
        Some((boundary - located.origin_y - 1.0).clamp(located.clamp_min_y, max_top))
    });
    let header_h = 30.0;
    let max_ghost = (located.clamp_max_y - header_h).max(located.clamp_min_y);
    let ghost_y = (y - located.origin_y - header_h * 0.5).clamp(located.clamp_min_y, max_ghost);
    Some(SectionDropPreview {
        indicator_y,
        ghost_y,
    })
}

struct Located {
    from: usize,
    target: Option<(usize, [f32; 4])>,
    origin_y: f32,
    clamp_min_y: f32,
    clamp_max_y: f32,
}

fn locate(elements: &[ElementInfo], source: &str, [x, y]: [f32; 2]) -> Option<Located> {
    let source = elements
        .iter()
        .find(|el| el.key.as_deref() == Some(source) && !el.exiting)
        // grip → trailing controls → header → section
        .and_then(|el| el.path.rsplitn(4, '/').nth(3))?;
    let (container, _) = source.rsplit_once('/')?;
    let viewport = elements.iter().find(|el| {
        el.key.as_deref() == Some("status-sections-viewport")
            && !el.exiting
            && container.starts_with(&el.path)
    });
    let (origin_y, clamp_min_y, clamp_max_y) = if let Some(vp) = viewport {
        (vp.rect[1], 0.0, vp.rect[3].max(0.0))
    } else if let Some(el) = elements.iter().find(|el| el.path == container) {
        let min_y = (el.visible[1] - el.rect[1]).max(0.0);
        let max_y = (el.visible[1] + el.visible[3] - el.rect[1]).max(min_y);
        (el.rect[1], min_y, max_y)
    } else {
        (0.0, 0.0, 0.0)
    };
    let members = elements
        .iter()
        .filter(|el| {
            el.key
                .as_deref()
                .is_some_and(|key| key.starts_with("status-section-header-"))
                && !el.exiting
                && !el.inert
        })
        .filter_map(|el| {
            let (section, _) = el.path.rsplit_once('/')?;
            let (parent, _) = section.rsplit_once('/')?;
            (parent == container).then_some(section)
        });
    // Tolerate slight horizontal drift past the trailing drag grip while still cancelling once
    // the pointer clearly leaves the panel horizontally.
    const HORIZONTAL_TOLERANCE: f32 = 12.0;
    let mut from = None;
    let mut target = None;
    let mut last_visible = None;
    for (position, path) in members.enumerate() {
        if path == source {
            from = Some(position);
        }
        let Some(section) = elements.iter().find(|el| el.path == path) else {
            continue;
        };
        let [left, top, width, height] = section.visible;
        if width > 0.0 && height > 0.0 {
            last_visible = Some((position, section.rect, section.visible));
            if x >= left - HORIZONTAL_TOLERANCE
                && x < left + width + HORIZONTAL_TOLERANCE
                && y >= top
                && y < top + height
            {
                target = Some((position, section.rect));
            }
        }
    }
    if target.is_none()
        && let Some((last_pos, last_rect, [left, top, width, height])) = last_visible
        && x >= left - HORIZONTAL_TOLERANCE
        && x < left + width + HORIZONTAL_TOLERANCE
        && y >= top + height
        && y <= origin_y + clamp_max_y
    {
        target = Some((last_pos, last_rect));
    }
    Some(Located {
        from: from?,
        target,
        origin_y,
        clamp_min_y,
        clamp_max_y,
    })
}

#[cfg(test)]
mod tests {
    use crate::status_panel::{SectionDrag, status_section_header, status_section_item};
    use rune::{Cx, El, Env, Runtime, col, el};

    const ROWS: [(&str, f32); 3] = [("Permissions", 112.0), ("Usage", 54.0), ("Tokens", 26.0)];

    #[test]
    fn drag_reorders_by_destination_in_both_directions_with_unequal_section_heights() {
        fn view(order: &Vec<usize>, _: &mut Cx<Vec<usize>>) -> El {
            col().w_full().children(
                order
                    .iter()
                    .map(|&id| {
                        let (name, height) = ROWS[id];
                        let header = status_section_header(
                            name,
                            name,
                            true,
                            None,
                            None,
                            None,
                            "Reorder",
                            false,
                            |_, _| {},
                            move |state: &mut Vec<usize>, drag, _| {
                                if let SectionDrag::Step(direction) = drag {
                                    let index =
                                        state.iter().position(|&entry| entry == id).unwrap();
                                    let next =
                                        index.checked_add_signed(isize::from(direction)).unwrap();
                                    state.swap(index, next);
                                }
                            },
                            |_, _, _| {},
                        );
                        status_section_item(name, header, Some(el().h(height)))
                    })
                    .collect::<Vec<_>>(),
            )
        }

        let mut rt = Runtime::new(vec![0, 1, 2], view, (240.0, 360.0), Env::new(true, 1.0));
        rt.frame(0.0);
        let drag = |rt: &mut Runtime<Vec<usize>>| {
            let (x, from) = rt.find("status-grip-Permissions").unwrap();
            let (_, to) = rt.find("status-grip-Usage").unwrap();
            rt.pointer_down(x, from);
            rt.frame(0.01);
            for step in 1..=6 {
                rt.pointer_move(x, from + (to - from) * step as f32 / 6.0);
                rt.frame(0.01);
            }
            rt.pointer_up(x, to);
            rt.frame(0.01);
        };
        drag(&mut rt);
        assert_eq!(
            rt.state,
            [1, 0, 2],
            "Permissions drops after Usage, before Tokens"
        );
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        drag(&mut rt);
        assert_eq!(rt.state, [0, 1, 2], "Permissions drops back before Usage");
    }

    #[test]
    fn drag_emits_live_drop_indicator_and_ghost_position_during_move() {
        use crate::status_panel::{
            STATUS_SECTIONS_SCROLL_KEY, SectionDragState, status_section_item_dragging,
            status_sections_viewport,
        };

        struct DragState {
            order: Vec<usize>,
            drag: SectionDragState,
        }

        fn view(state: &DragState, _: &mut Cx<DragState>) -> El {
            let mut items = Vec::with_capacity(state.order.len());
            for &id in &state.order {
                let (name, height) = ROWS[id];
                let dragging = state.drag.is_dragging(name);
                let header = status_section_header(
                    name,
                    name,
                    true,
                    None,
                    None,
                    None,
                    "Reorder",
                    dragging,
                    |_, _| {},
                    move |s: &mut DragState, drag, tx| {
                        let snap = matches!(drag, SectionDrag::Move { .. } | SectionDrag::End);
                        s.drag.handle(name, drag, |direction| {
                            let index = s.order.iter().position(|&entry| entry == id).unwrap();
                            let next = index.checked_add_signed(isize::from(direction)).unwrap();
                            s.order.swap(index, next);
                        });
                        if snap {
                            tx.instant();
                        }
                    },
                    |_, _, _| {},
                );
                items.push(status_section_item_dragging(
                    name,
                    header,
                    Some(el().h(height)),
                    dragging,
                ));
            }
            status_sections_viewport(
                &state.drag,
                |s: &mut DragState| &mut s.drag,
                state.drag.dragging_id(),
                items,
                |_, _| {},
            )
            .h_full()
        }

        // 1. Live indicator + ghost mount out of flow, boundary edge does not shift layout,
        //    and X bounds hide the indicator when pointer leaves the panel horizontally.
        let mut rt = Runtime::new(
            DragState {
                order: vec![0, 1, 2],
                drag: SectionDragState::default(),
            },
            view,
            (240.0, 360.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let usage_header = rt
            .elements()
            .iter()
            .find(|el| el.key.as_deref() == Some("status-section-header-Usage"))
            .unwrap()
            .rect;
        let (x, from_usage) = rt.find("status-grip-Usage").unwrap();
        // 1pt inside the bottom of the preceding section (Permissions): previously shifted out from
        // under the pointer when the indicator was inserted in-flow.
        let edge_inside_prev = usage_header[1] - 1.0;
        rt.pointer_down(x, from_usage);
        rt.frame(0.01);
        rt.pointer_move(x, edge_inside_prev);
        rt.frame(0.01);
        rt.frame(0.01);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("status-section-drop-indicator")),
            "out-of-flow drop indicator must mount at preceding-section boundary"
        );
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("status-section-drag-ghost")),
            "floating section drag ghost must mount during section drag"
        );
        // Moving outside X bounds must clear the drop indicator to match release hit testing.
        rt.pointer_move(260.0, edge_inside_prev);
        rt.frame(0.01);
        rt.frame(0.01);
        assert!(
            !rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("status-section-drop-indicator")),
            "drop indicator must clear outside X bounds"
        );
        // Moving back to the exact 1pt boundary and releasing commits the swap cleanly.
        rt.pointer_move(x, edge_inside_prev);
        rt.frame(0.01);
        rt.frame(0.01);
        rt.pointer_up(x, edge_inside_prev);
        rt.frame(0.01);
        rt.frame(0.01);
        assert_eq!(rt.state.order, [1, 0, 2]);
        assert!(
            !rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("status-section-drag-ghost"))
        );

        // 2. After scrolling the Status viewport, the floating drag ghost tracks the pointer Y
        //    instead of drifting upward by the scroll offset, and wheeling mid-drag without
        //    moving the pointer updates the drop indicator to match the release destination.
        let mut scrolled = Runtime::new(
            DragState {
                order: vec![0, 1, 2],
                drag: SectionDragState::default(),
            },
            view,
            (240.0, 200.0),
            Env::new(true, 1.0),
        );
        scrolled.frame(0.0);
        scrolled.update(|_, tx| tx.scroll_to_instant(STATUS_SECTIONS_SCROLL_KEY, 0.0, 52.0));
        scrolled.frame(0.01);
        let (gx, gy) = scrolled.find("status-grip-Usage").unwrap();
        let target_y = 156.0;
        scrolled.pointer_down(gx, gy);
        scrolled.frame(0.01);
        scrolled.pointer_move(gx, target_y);
        scrolled.frame(0.01);
        scrolled.frame(0.01);
        let ghost_rect = scrolled
            .elements()
            .iter()
            .find(|el| el.key.as_deref() == Some("status-section-drag-ghost"))
            .expect("drag ghost must render while scrolled")
            .rect;
        let ghost_center_y = ghost_rect[1] + ghost_rect[3] * 0.5;
        assert!(
            (ghost_center_y - target_y).abs() <= 2.0,
            "scrolled drag ghost must stay centered on pointer Y ({target_y}), got {ghost_rect:?}"
        );
        scrolled.pointer_up(gx, target_y);
        scrolled.frame(0.01);

        // 3. Wheel-scrolling mid-drag without pointer movement refreshes the drop indicator so
        //    it stays aligned with what Phase::Up commits.
        let mut mid_wheel = Runtime::new(
            DragState {
                order: vec![0, 1, 2],
                drag: SectionDragState::default(),
            },
            view,
            (240.0, 200.0),
            Env::new(true, 1.0),
        );
        mid_wheel.frame(0.0);
        let (px, py) = mid_wheel.find("status-grip-Permissions").unwrap();
        // Hold pointer near the bottom of Permissions (over the source section -> no indicator).
        let hold_y = 130.0;
        mid_wheel.pointer_down(px, py);
        mid_wheel.frame(0.01);
        mid_wheel.pointer_move(px, hold_y);
        mid_wheel.frame(0.01);
        mid_wheel.frame(0.01);
        assert!(
            mid_wheel
                .state
                .drag
                .preview()
                .and_then(|(ind, _)| ind)
                .is_none(),
            "while over the source section before scrolling, drop indicator must be absent"
        );
        // Wheel down so Usage scrolls under the stationary pointer without any pointer_move.
        mid_wheel.wheel(px, hold_y, -80.0);
        for _ in 0..8 {
            mid_wheel.frame(0.016);
        }
        assert!(
            mid_wheel
                .state
                .drag
                .preview()
                .and_then(|(ind, _)| ind)
                .is_some(),
            "wheel-scrolling Usage under the stationary pointer must mount the drop indicator"
        );
        mid_wheel.pointer_up(px, hold_y);
        mid_wheel.frame(0.01);
        mid_wheel.frame(0.01);
        assert_eq!(
            mid_wheel.state.order,
            [1, 0, 2],
            "releasing after mid-drag wheel scroll must commit the announced Usage destination"
        );

        // 4. Holding a dragged section near the bottom edge of a scrollable Status viewport
        //    auto-scrolls via Rune's DragAutoScroll::on_pointer_drag and drops past the fold.
        let mut edge_scroll = Runtime::new(
            DragState {
                order: vec![0, 1, 2],
                drag: SectionDragState::default(),
            },
            view,
            (240.0, 200.0),
            Env::new(true, 1.0),
        );
        edge_scroll.frame(0.0);
        let tokens_before = edge_scroll
            .elements()
            .iter()
            .find(|el| el.key.as_deref() == Some("status-section-header-Tokens"))
            .unwrap()
            .rect[1];
        let (px, py) = edge_scroll.find("status-grip-Permissions").unwrap();
        edge_scroll.pointer_down(px, py);
        edge_scroll.frame(0.01);
        edge_scroll.pointer_move(px, 192.0);
        for _ in 0..25 {
            edge_scroll.frame(1.0 / 60.0);
        }
        let tokens_after = edge_scroll
            .elements()
            .iter()
            .find(|el| el.key.as_deref() == Some("status-section-header-Tokens"))
            .unwrap()
            .rect[1];
        assert!(
            tokens_after < tokens_before - 20.0,
            "holding dragged section near bottom edge must auto-scroll Status viewport ({tokens_before} -> {tokens_after})"
        );
        edge_scroll.pointer_up(px, 192.0);
        edge_scroll.frame(0.01);
        edge_scroll.frame(0.01);
        assert_eq!(
            edge_scroll.state.order,
            [1, 2, 0],
            "releasing after vertical edge auto-scroll must drop Permissions after Tokens"
        );
    }

    #[test]
    fn drag_tolerates_small_right_drift_and_drops_below_last_collapsed_section() {
        use crate::status_panel::{
            SectionDragState, status_section_item_dragging, status_sections_viewport,
        };

        struct DragState {
            order: Vec<usize>,
            drag: SectionDragState,
        }

        fn view(state: &DragState, _: &mut Cx<DragState>) -> El {
            let mut items = Vec::with_capacity(state.order.len());
            for &id in &state.order {
                let (name, _) = ROWS[id];
                let dragging = state.drag.is_dragging(name);
                let header = status_section_header(
                    name,
                    name,
                    false,
                    None,
                    None,
                    None,
                    "Reorder",
                    dragging,
                    |_, _| {},
                    move |s: &mut DragState, drag, tx| {
                        let snap = matches!(drag, SectionDrag::Move { .. } | SectionDrag::End);
                        s.drag.handle(name, drag, |direction| {
                            let index = s.order.iter().position(|&entry| entry == id).unwrap();
                            let next = index.checked_add_signed(isize::from(direction)).unwrap();
                            s.order.swap(index, next);
                        });
                        if snap {
                            tx.instant();
                        }
                    },
                    |_, _, _| {},
                );
                items.push(status_section_item_dragging(name, header, None, dragging));
            }
            status_sections_viewport(
                &state.drag,
                |s: &mut DragState| &mut s.drag,
                state.drag.dragging_id(),
                items,
                |_, _| {},
            )
            .h_full()
        }

        let mut rt = Runtime::new(
            DragState {
                order: vec![0, 1, 2],
                drag: SectionDragState::default(),
            },
            view,
            (240.0, 360.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let (px, py) = rt.find("status-grip-Permissions").unwrap();
        let tokens_rect = rt
            .elements()
            .iter()
            .find(|el| el.key.as_deref() == Some("status-section-header-Tokens"))
            .unwrap()
            .rect;
        // Dragging slightly past the right edge (248px on a 240px panel) and below the last
        // collapsed section keeps the insertion indicator and drops at the end of the list.
        let below_last_y = tokens_rect[1] + tokens_rect[3] + 40.0;
        rt.pointer_down(px, py);
        rt.frame(0.01);
        rt.pointer_move(248.0, below_last_y);
        rt.frame(0.01);
        rt.frame(0.01);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("status-section-drop-indicator")),
            "drop indicator must stay visible within horizontal tolerance below last section"
        );
        rt.pointer_up(248.0, below_last_y);
        rt.frame(0.01);
        rt.frame(0.01);
        assert_eq!(
            rt.state.order,
            [1, 2, 0],
            "releasing below the last collapsed section must move Permissions to the end"
        );
    }
}
