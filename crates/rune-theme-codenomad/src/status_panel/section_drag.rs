use rune::ElementInfo;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SectionDropPreview {
    /// Insertion boundary index in `0..=section_count`, or `None` when pointing at a no-op slot.
    pub(super) insert_before: Option<usize>,
    /// Local Y offset inside the section container for rendering the floating drag ghost.
    pub(super) ghost_y: f32,
}

pub(super) fn drop_distance(elements: &[ElementInfo], source: &str, [x, y]: [f32; 2]) -> isize {
    let Some((from, to, _)) = locate(elements, source, [x, y], true) else {
        return 0;
    };
    match to {
        Some(to) => to as isize - from as isize,
        None => 0,
    }
}

pub(super) fn drop_preview(
    elements: &[ElementInfo],
    source: &str,
    [x, y]: [f32; 2],
) -> Option<SectionDropPreview> {
    let (from, to, container_rect) = locate(elements, source, [x, y], false)?;
    let insert_before = to.and_then(|target| {
        if target > from {
            Some(target + 1)
        } else if target < from {
            Some(target)
        } else {
            None
        }
    });
    let header_h = 30.0;
    let ghost_y = (y - container_rect[1] - header_h * 0.5)
        .clamp(0.0, (container_rect[3] - header_h).max(0.0));
    Some(SectionDropPreview {
        insert_before,
        ghost_y,
    })
}

fn locate(
    elements: &[ElementInfo],
    source: &str,
    [x, y]: [f32; 2],
    require_x_bounds: bool,
) -> Option<(usize, Option<usize>, [f32; 4])> {
    let source = elements
        .iter()
        .find(|el| el.key.as_deref() == Some(source) && !el.exiting)
        // grip → trailing controls → header → section
        .and_then(|el| el.path.rsplitn(4, '/').nth(3))?;
    let (container, _) = source.rsplit_once('/')?;
    let container_rect = elements
        .iter()
        .find(|el| el.path == container)
        .map(|el| el.visible)
        .unwrap_or([0.0; 4]);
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
    let mut from = None;
    let mut to = None;
    for (position, path) in members.enumerate() {
        if path == source {
            from = Some(position);
        }
        let Some(section) = elements.iter().find(|el| el.path == path) else {
            continue;
        };
        let [left, top, width, height] = section.visible;
        let x_ok = !require_x_bounds || (x >= left && x < left + width);
        if x_ok && y >= top && y < top + height {
            to = Some(position);
        }
    }
    Some((from?, to, container_rect))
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
            status_section_drag_ghost, status_section_drop_indicator, status_section_item_dragging,
        };

        struct DragState {
            order: Vec<usize>,
            dragging: Option<usize>,
            preview: Option<(Option<usize>, f32)>,
        }

        fn view(state: &DragState, _: &mut Cx<DragState>) -> El {
            let insert_before = state.preview.and_then(|(slot, _)| slot);
            let mut items = Vec::new();
            for (idx, &id) in state.order.iter().enumerate() {
                if insert_before == Some(idx) {
                    items.push(status_section_drop_indicator());
                }
                let (name, height) = ROWS[id];
                let dragging = state.dragging == Some(id);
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
                    move |s: &mut DragState, drag, tx| match drag {
                        SectionDrag::Start => s.dragging = Some(id),
                        SectionDrag::Move {
                            insert_before,
                            ghost_y,
                        } => {
                            s.preview = Some((insert_before, ghost_y));
                            tx.instant();
                        }
                        SectionDrag::Step(direction) => {
                            let index = s.order.iter().position(|&entry| entry == id).unwrap();
                            let next = index.checked_add_signed(isize::from(direction)).unwrap();
                            s.order.swap(index, next);
                        }
                        SectionDrag::End => {
                            s.dragging = None;
                            s.preview = None;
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
            if insert_before == Some(state.order.len()) {
                items.push(status_section_drop_indicator());
            }
            let ghost = state
                .dragging
                .zip(state.preview)
                .map(|(id, (_, y))| status_section_drag_ghost(ROWS[id].0, y));
            col().w_full().children(items).children(ghost)
        }

        let mut rt = Runtime::new(
            DragState {
                order: vec![0, 1, 2],
                dragging: None,
                preview: None,
            },
            view,
            (240.0, 360.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let (x, from) = rt.find("status-grip-Permissions").unwrap();
        let (_, to) = rt.find("status-grip-Usage").unwrap();
        rt.pointer_down(x, from);
        rt.frame(0.01);
        rt.pointer_move(x, to);
        rt.frame(0.01);
        rt.frame(0.01);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("status-section-drop-indicator")),
            "horizontal drop indicator must mount during section drag"
        );
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("status-section-drag-ghost")),
            "floating section drag ghost must mount during section drag"
        );
        rt.pointer_up(x, to);
        rt.frame(0.01);
        rt.frame(0.01);
        assert_eq!(rt.state.order, [1, 0, 2]);
        assert!(
            !rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("status-section-drag-ghost"))
        );
    }
}
