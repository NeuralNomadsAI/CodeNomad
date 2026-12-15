//! Vertical drag-reorder viewport for Status panel accordion sections.
//!
//! Composes `rune_kit::sortable` layout/hit-testing (`SortableLayout`, `SortableHitPolicy`,
//! `resolve_pointer_target_with_policy`), Rune's native `DragAutoScroll::on_pointer_drag`, and the
//! shared sibling-slide transform from `tabs::scroll`. Full `rune_kit::SortableList` (`50ee34cb1`,
//! tracked upstream in `anomalyco/rune#7912`) is not adopted directly because its `Lift`
//! presentation hardcodes an opaque fill and `elevation.raised` (conflicting with CodeNomad's flat
//! 0.72-opacity drag look), does not clamp a tall expanded section's header inside the viewport
//! (`visible_height`), and binds `Space`/`Enter` lift-move-drop or `Alt+Arrow` rather than direct
//! `ArrowUp`/`ArrowDown` stepping on the section grip.
use super::SectionDrag;
use crate::layout::Layout;
use rune::{DragAutoScroll, El, ElementInfo, ScrollSpec, col};
use rune_kit::sortable::{
    SortableGroupLayout, SortableHitPolicy, SortableItemLayout, SortableLayout,
    resolve_pointer_target_with_policy,
};

pub const STATUS_SECTIONS_SCROLL_KEY: &str = "status-sections-scroll";

const SECTION_EDGE_AUTOSCROLL_ZONE: f32 = 28.0;
const SECTION_EDGE_AUTOSCROLL_MIN_SPEED: f32 = 60.0;
const SECTION_EDGE_AUTOSCROLL_MAX_SPEED: f32 = 600.0;

/// App-owned pointer drag state for the sortable Status sections column.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SectionDragState {
    dragging: Option<&'static str>,
    preview: Option<SectionDropPreview>,
    pointer: Option<[f32; 2]>,
}

impl SectionDragState {
    pub fn is_dragging(&self, section_id: &str) -> bool {
        self.dragging == Some(section_id)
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
            SectionDrag::Move { preview, pointer } => {
                if self.dragging == Some(section_id) {
                    self.preview = Some(preview.at(pointer[1], self.preview));
                    self.pointer = Some(pointer);
                }
            }
            SectionDrag::Step(dir) => on_step(dir),
            SectionDrag::End => self.cancel(),
        }
    }
}

/// Offset the actual sections, keeping each layout slot fixed for hit testing during motion.
pub fn status_sections_viewport<S: 'static>(
    state: &SectionDragState,
    state_mut: fn(&mut S) -> &mut SectionDragState,
    sections: Vec<(&'static str, El)>,
    on_scroll: impl Fn(f32, f32) + 'static,
) -> El {
    let slots = sections
        .into_iter()
        .enumerate()
        .map(|(index, (id, section))| {
            let dragging = state.is_dragging(id);
            let offset = state.preview.map_or(0.0, |p| p.offset(index));
            let slot = col().key(format!("status-slot-{id}")).full_width().child(
                crate::tabs::scroll::drag_transform(section, dragging, 0.0, offset),
            );
            if dragging {
                slot.paint_order(crate::tabs::scroll::DRAGGED_TAB_PAINT_ORDER)
            } else {
                slot
            }
        });
    let mut sections_col = col().full_width().children(slots);
    if let (Some(section_id), Some(pointer)) = (state.dragging, state.pointer) {
        sections_col = sections_col.on_layout_tx(move |_: &mut S, _, tx| {
            tx.live_only();
            tx.read_elements(move |s: &mut S, elements, tx| {
                let drag = (state_mut)(s);
                if drag.dragging == Some(section_id)
                    && let Some(preview) = locate(elements, section_id, pointer)
                        .map(|slot| slot.at(pointer[1], drag.preview))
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
    col()
        .key("status-sections-viewport")
        .full_width()
        .child(scroller.hover_scrollbar())
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct SectionDropPreview {
    from: usize,
    to: usize,
    dy: f32,
    height: f32,
    grab: f32,
}

impl SectionDropPreview {
    fn offset(self, index: usize) -> f32 {
        if index == self.from {
            self.dy
        } else {
            crate::tabs::scroll::sibling_slide_offset(index, self.from, self.to, self.height, false)
        }
    }
}

pub(super) fn drop_distance(elements: &[ElementInfo], source: &str, [x, y]: [f32; 2]) -> isize {
    let Some(located) = locate(elements, source, [x, y]) else {
        return 0;
    };
    match located.target {
        Some(to) => to as isize - located.from as isize,
        None => 0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Located {
    from: usize,
    target: Option<usize>,
    rect: [f32; 4],
    viewport: [f32; 4],
    visible_height: f32,
}

impl Located {
    fn at(self, y: f32, previous: Option<SectionDropPreview>) -> SectionDropPreview {
        let grab = previous.map_or(y - self.rect[1], |p| p.grab);
        let top = self.viewport[1];
        let bottom = top + (self.viewport[3] - self.visible_height).max(0.0);
        SectionDropPreview {
            from: self.from,
            to: self.target.unwrap_or(self.from),
            dy: (y - grab).clamp(top, bottom) - self.rect[1],
            height: self.rect[3],
            grab,
        }
    }
}

pub(super) fn locate(elements: &[ElementInfo], source: &str, [x, y]: [f32; 2]) -> Option<Located> {
    let source_key = format!("status-slot-{source}");
    let header_key = format!("status-section-header-{source}");
    let source = elements
        .iter()
        .find(|e| e.key.as_deref() == Some(&source_key) && !e.exiting)?;
    let (container, _) = source.path.rsplit_once('/')?;
    let viewport = elements.iter().find(|el| {
        el.key.as_deref() == Some("status-sections-viewport")
            && !el.exiting
            && container.starts_with(&el.path)
    })?;
    let members = elements.iter().filter(|el| {
        el.key
            .as_deref()
            .is_some_and(|key| key.starts_with("status-slot-"))
            && !el.exiting
            && el
                .path
                .rsplit_once('/')
                .is_some_and(|(parent, _)| parent == container)
    });
    // Keep offscreen slots in the index space while auto-scrolling. Only the
    // viewport accepts a drop, including empty space below the last section.
    let items = members
        .map(|section| SortableItemLayout {
            id: section.key.clone().unwrap_or_default(),
            label: String::new(),
            rect: section.rect,
        })
        .collect();
    let layout = SortableLayout {
        viewport_rect: Some(viewport.rect),
        groups: vec![SortableGroupLayout {
            id: None,
            label: String::new(),
            header_rect: None,
            body_rect: None,
            collapsed: false,
            items,
        }],
        ..Default::default()
    };
    let (_, from) = layout.find_item(&source_key)?;
    const HORIZONTAL_TOLERANCE: f32 = 12.0;
    let [_, top, _, height] = viewport.rect;
    let target = layout
        .horizontal_bounds()
        .filter(|[left, right]| {
            x >= left - HORIZONTAL_TOLERANCE
                && x < right + HORIZONTAL_TOLERANCE
                && y >= top
                && y <= top + height
        })
        .and_then(|_| {
            resolve_pointer_target_with_policy(
                &layout,
                None,
                from,
                y,
                SortableHitPolicy::EdgeBand(0.0),
            )
        })
        .map(|target| target.index);
    // Keep the header under the pointer even when the body extends below the viewport.
    let visible_height = elements
        .iter()
        .find(|e| e.key.as_deref() == Some(&header_key) && !e.exiting)
        .map_or(0.0, |e| e.rect[3]);
    Some(Located {
        from,
        target,
        rect: source.rect,
        viewport: viewport.rect,
        visible_height,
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
            col().key("status-sections-viewport").w_full().children(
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
                        col()
                            .key(format!("status-slot-{name}"))
                            .w_full()
                            .child(status_section_item(name, header, Some(el().h(height))))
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
    fn drag_moves_the_section_and_slides_siblings_during_scroll() {
        use crate::status_panel::{
            STATUS_SECTIONS_SCROLL_KEY, SectionDragState, status_sections_viewport,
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
                items.push((
                    name,
                    status_section_item(name, header, Some(el().h(height))),
                ));
            }
            status_sections_viewport(
                &state.drag,
                |s: &mut DragState| &mut s.drag,
                items,
                |_, _| {},
            )
            .h_full()
        }

        // Hit testing stays on the original slots while siblings move.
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
        assert_eq!(rt.state.drag.preview.unwrap().to, 0);
        for _ in 0..12 {
            rt.frame(0.016);
        }
        assert!(rt.find("status-grip-Permissions").unwrap().1 > 40.0);
        rt.pointer_move(260.0, edge_inside_prev);
        rt.frame(0.01);
        rt.frame(0.01);
        assert_eq!(rt.state.drag.preview.unwrap().to, 1);
        // Moving back to the exact 1pt boundary and releasing commits the swap cleanly.
        rt.pointer_move(x, edge_inside_prev);
        rt.frame(0.01);
        rt.frame(0.01);
        rt.pointer_up(x, edge_inside_prev);
        rt.frame(0.01);
        rt.frame(0.01);
        assert_eq!(rt.state.order, [1, 0, 2]);
        assert!(rt.state.drag.preview.is_none());

        // The grip stays under the pointer while scrolled.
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
        let target_y = 84.0;
        scrolled.pointer_down(gx, gy + 6.0);
        scrolled.frame(0.01);
        assert!((scrolled.find("status-grip-Usage").unwrap().1 - gy).abs() < 1.0);
        scrolled.pointer_move(gx, target_y);
        scrolled.frame(0.01);
        scrolled.frame(0.01);
        let (_, actual_y) = scrolled.find("status-grip-Usage").unwrap();
        assert!(
            (actual_y + 6.0 - target_y).abs() <= 2.0,
            "{actual_y} vs {target_y}"
        );
        scrolled.pointer_move(gx, 199.0);
        scrolled.frame(0.01);
        scrolled.frame(0.01);
        let elements = scrolled.elements();
        let item = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("status-section-header-Usage"))
            .unwrap();
        assert!(item.rect[1] + item.rect[3] <= 200.5);
        scrolled.pointer_up(gx, 199.0);
        scrolled.frame(0.01);

        let mut tall = Runtime::new(
            DragState {
                order: vec![0, 1, 2],
                drag: SectionDragState::default(),
            },
            view,
            (240.0, 110.0),
            Env::new(true, 1.0),
        );
        tall.frame(0.0);
        let (x, y) = tall.find("status-grip-Permissions").unwrap();
        tall.pointer_down(x, y);
        tall.frame(0.01);
        tall.pointer_move(x, 70.0);
        tall.frame(0.01);
        tall.frame(0.01);
        assert!((tall.find("status-grip-Permissions").unwrap().1 - 70.0).abs() < 2.0);

        // 3. Wheel-scrolling mid-drag without pointer movement refreshes the destination so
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
        assert_eq!(mid_wheel.state.drag.preview.unwrap().to, 0);
        // Wheel down so Usage scrolls under the stationary pointer without any pointer_move.
        mid_wheel.wheel(px, hold_y, -80.0);
        for _ in 0..8 {
            mid_wheel.frame(0.016);
        }
        assert_eq!(mid_wheel.state.drag.preview.unwrap().to, 1);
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
        use crate::status_panel::{SectionDragState, status_sections_viewport};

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
                items.push((name, status_section_item(name, header, None)));
            }
            status_sections_viewport(
                &state.drag,
                |s: &mut DragState| &mut s.drag,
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
        // collapsed section keeps the destination and drops at the end of the list.
        let below_last_y = tokens_rect[1] + tokens_rect[3] + 40.0;
        rt.pointer_down(px, py);
        rt.frame(0.01);
        rt.pointer_move(248.0, below_last_y);
        rt.frame(0.01);
        rt.frame(0.01);
        assert_eq!(rt.state.drag.preview.unwrap().to, 2);
        rt.pointer_up(248.0, below_last_y);
        rt.frame(0.01);
        rt.frame(0.01);
        assert_eq!(
            rt.state.order,
            [1, 2, 0],
            "releasing below the last collapsed section must move Permissions to the end"
        );
    }

    #[test]
    fn keyboard_arrows_reorder_sections_and_cancel_resets_drag_state() {
        use crate::status_panel::{SectionDragState, status_sections_viewport};
        use rune::{Key, KeyEvent, Mods};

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
                    move |s: &mut DragState, drag, _| {
                        s.drag.handle(name, drag, |_| {});
                    },
                    move |s: &mut DragState, direction, _| {
                        let index = s.order.iter().position(|&entry| entry == id).unwrap();
                        if let Some(next) = index.checked_add_signed(isize::from(direction))
                            && next < s.order.len()
                        {
                            s.order.swap(index, next);
                        }
                    },
                );
                items.push((
                    name,
                    status_section_item(name, header, Some(el().h(height))),
                ));
            }
            status_sections_viewport(
                &state.drag,
                |s: &mut DragState| &mut s.drag,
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
        rt.update(|_, tx| tx.focus("status-grip-Usage", true));
        rt.frame(0.01);
        rt.key(KeyEvent {
            key: Key::Up,
            mods: Mods::default(),
        });
        rt.frame(0.01);
        assert_eq!(rt.state.order, [1, 0, 2]);
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        rt.frame(0.01);
        assert_eq!(rt.state.order, [0, 1, 2]);

        let (px, py) = rt.find("status-grip-Permissions").unwrap();
        rt.pointer_down(px, py);
        rt.frame(0.01);
        assert!(rt.state.drag.is_dragging("Permissions"));
        rt.state.drag.cancel();
        assert!(!rt.state.drag.is_dragging("Permissions"));
    }
}
