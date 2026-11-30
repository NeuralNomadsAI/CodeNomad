use rune::ElementInfo;

pub(super) fn drop_distance(elements: &[ElementInfo], source: &str, [x, y]: [f32; 2]) -> isize {
    let Some(source) = elements
        .iter()
        .find(|el| el.key.as_deref() == Some(source) && !el.exiting)
        // grip → trailing controls → header → section
        .and_then(|el| el.path.rsplitn(4, '/').nth(3))
    else {
        return 0;
    };
    let Some((container, _)) = source.rsplit_once('/') else {
        return 0;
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
    let mut from = None;
    let mut to = None;
    for (position, path) in members.enumerate() {
        if path == source {
            from = Some(position as isize);
        }
        let Some(section) = elements.iter().find(|el| el.path == path) else {
            continue;
        };
        let [left, top, width, height] = section.visible;
        if x >= left && x < left + width && y >= top && y < top + height {
            to = Some(position as isize);
        }
    }
    match (from, to) {
        (Some(from), Some(to)) => to - from,
        _ => 0,
    }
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
}
