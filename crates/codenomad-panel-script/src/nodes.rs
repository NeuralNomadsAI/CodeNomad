//! Host UI nodes exposed to panel scripts (`ui.button`, `ui.choice`, `ui.badge`, `ui.section`,
//! `ui.image`, `ui.viewport`, and `ui.field`).

use std::rc::Rc;

use rune_psychoscript::{Data, HostNode, ScriptOptions};
use rune_theme_codenomad::{
    Space,
    layout::{self, Layout},
    panel_script,
    section_header::{HeaderScale, SectionHeader},
};

use crate::{
    api::Permission,
    fields::{Field, Fields, Shown},
    host::Services,
};

pub(crate) fn build_options<S: 'static>(
    name: &str,
    held: &[Permission],
    services: &Rc<dyn Services>,
    shown: &Shown,
    lens: Option<fn(&mut S) -> &mut Fields>,
) -> ScriptOptions {
    let mut options = ScriptOptions::new()
        .palette(Rc::new(panel_script::color))
        .scroll_wrap(panel_script::scroll_wrap)
        .node(button_node::<S>())
        .node(choice_node::<S>())
        .node(badge_node())
        .node(section_node::<S>());
    if held.contains(&Permission::SessionImagesRead) {
        options = options.node(image_node(services.clone()));
    }
    if held.contains(&Permission::IntegrationViewport) {
        options = options.node(viewport_node::<S>(services.clone()));
    }
    if let Some(lens) = lens {
        options = options.node(field_node::<S>(name.to_owned(), shown.clone(), lens));
    }
    options
}

fn button_node<S: 'static>() -> HostNode {
    HostNode::new("button", |args| {
        let name = args.string("label").map(str::to_owned);
        let caption = args
            .content()
            .map(str::to_owned)
            .or(name.clone())
            .unwrap_or_default();
        let press = args.press_later("onPress");
        let button = layout::button_tx::<S>(&caption, args.flag("disabled"), move |s, tx| {
            if let Some(press) = &press {
                press.run(s, tx, Vec::new());
            }
        });
        Ok(match name {
            Some(name) => button.label(name),
            None => button,
        })
    })
    .props(|name| matches!(name, "label" | "onPress"))
}

fn choice_node<S: 'static>() -> HostNode {
    HostNode::new("choice", |args| {
        let listed = match args.data("options") {
            Some(Data::List(items)) => items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        };
        let listed: Vec<&str> = listed.iter().map(String::as_str).collect();
        let selected = args
            .number("selected")
            .filter(|n| *n >= 0.0)
            .map(|n| n as usize);
        let press = args.press_later("onChange");
        Ok(panel_script::choice::<S>(
            args.string("label").unwrap_or_default(),
            &listed,
            selected,
            move |s, index, tx| {
                if let Some(press) = &press {
                    press.run(s, tx, vec![("index", Data::Integer(index as i64))]);
                }
            },
        ))
    })
    .props(|name| matches!(name, "label" | "options" | "selected" | "onChange"))
}

fn badge_node() -> HostNode {
    HostNode::new("badge", |args| {
        let label = args
            .content()
            .or_else(|| args.string("label"))
            .unwrap_or_default();
        let tone = args.string("tone").unwrap_or("neutral");
        Ok(panel_script::badge(label, tone))
    })
    .props(|name| matches!(name, "label" | "tone"))
}

fn section_node<S: 'static>() -> HostNode {
    HostNode::new("section", |args| {
        let title = args
            .content()
            .or_else(|| args.string("title"))
            .unwrap_or_default()
            .to_owned();
        let open = args.flag("open");
        let count = args.string("count").map(str::to_owned).or_else(|| {
            args.number("count")
                .filter(|n| n.is_finite() && *n >= 0.0)
                .map(|n| (n as u64).to_string())
        });
        let body = std::mem::take(&mut args.children);
        let Some(press) = args.press_later("onToggle") else {
            let mut header = SectionHeader::new(title).scale(HeaderScale::Label);
            if let Some(count) = count.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
                header = header.counter(count);
            }
            return Ok(rune::col()
                .separate(Space::Xs)
                .child(header.build())
                .children(body));
        };
        Ok(panel_script::section::<S>(
            &title,
            open,
            count.as_deref(),
            move |s, tx| {
                press.run(s, tx, Vec::new());
            },
            body,
        ))
    })
    .props(|name| matches!(name, "title" | "open" | "count" | "onToggle"))
}

fn image_node(lend: Rc<dyn Services>) -> HostNode {
    HostNode::new("image", move |args| {
        let target = args.data("target").unwrap_or_default();
        let image = lend.image(&target, args.flag("thumbnail"));
        let Some((image, [width, height])) =
            image.and_then(|image| image.size().map(|size| (image, size)))
        else {
            return Ok(rune::col().children(std::mem::take(&mut args.children)));
        };
        let picture = rune::el()
            .pixels_fit(image.pixels(), rune::SurfaceFit::Fit)
            .role("img")
            .label(args.string("label").unwrap_or_default().to_owned());
        let ratio = width as f32 / height.max(1) as f32;
        Ok(
            match args
                .number("size")
                .map(|side| side as f32)
                .filter(|side| side.is_finite() && *side > 0.0)
            {
                Some(side) => picture.w(side).h(side),
                None if args.flag("contain") => picture.w_full().aspect_fit(ratio),
                None => picture.w_full().aspect_ratio(ratio),
            },
        )
    })
    .props(|name| matches!(name, "target" | "thumbnail" | "label" | "size" | "contain"))
}

fn viewport_node<S: 'static>(lend: Rc<dyn Services>) -> HostNode {
    HostNode::new("viewport", move |args| {
        let integration = args.string("integration").unwrap_or("default").to_owned();
        let label = args
            .string("label")
            .unwrap_or(integration.as_str())
            .to_owned();
        let on_press = args.press_later("onPress");
        let on_drag = args.press_later("onDrag");
        let on_zoom = args.press_later("onZoom");
        let Some((pixels, [width, height])) = lend
            .viewport_frame(&integration)
            .and_then(|surface| surface.resolve())
        else {
            return Ok(rune::col().children(std::mem::take(&mut args.children)));
        };
        let ratio = args
            .number("aspect")
            .filter(|value| value.is_finite() && *value > 0.1)
            .map(|value| value as f32)
            .unwrap_or_else(|| width as f32 / height.max(1) as f32);
        let mut picture = rune::el()
            .pixels_fit(&pixels, rune::SurfaceFit::Fit)
            .w_full()
            .aspect_ratio(ratio)
            .role("img")
            .label(label);
        if on_drag.is_some() || on_press.is_some() {
            let last_delta = std::cell::Cell::new((0.0f32, 0.0f32));
            picture = picture
                .pointer_buttons([rune::PointerButton::Secondary, rune::PointerButton::Middle])
                .on_drag(move |s: &mut S, d: &mut rune::Drag, tx| {
                    let w = d.w.max(1.0);
                    let h = d.h.max(1.0);
                    let nx = (d.x / w).clamp(0.0, 1.0) as f64;
                    let ny = (d.y / h).clamp(0.0, 1.0) as f64;
                    let button = match tx.button() {
                        rune::PointerButton::Secondary => "right",
                        rune::PointerButton::Middle => "middle",
                        _ => "left",
                    };
                    let mods = tx.mods();
                    match d.phase {
                        rune::Phase::Down => {
                            last_delta.set((0.0, 0.0));
                            if let Some(drag) = &on_drag {
                                drag.run(
                                    s,
                                    tx,
                                    vec![
                                        ("phase", Data::from("down")),
                                        ("button", Data::from(button)),
                                        ("shift", Data::Bool(mods.shift)),
                                        ("alt", Data::Bool(mods.alt)),
                                        ("ctrl", Data::Bool(mods.ctrl)),
                                        ("x", Data::Number(nx)),
                                        ("y", Data::Number(ny)),
                                        ("dx", Data::Number(0.0)),
                                        ("dy", Data::Number(0.0)),
                                        ("totalDx", Data::Number(0.0)),
                                        ("totalDy", Data::Number(0.0)),
                                        ("width", Data::Number(w as f64)),
                                        ("height", Data::Number(h as f64)),
                                    ],
                                );
                            }
                        }
                        rune::Phase::Move => {
                            let (prev_x, prev_y) = last_delta.get();
                            let step_x = d.dx - prev_x;
                            let step_y = d.dy - prev_y;
                            last_delta.set((d.dx, d.dy));
                            if let Some(drag) = &on_drag
                                && (step_x != 0.0 || step_y != 0.0)
                            {
                                drag.run(
                                    s,
                                    tx,
                                    vec![
                                        ("phase", Data::from("move")),
                                        ("button", Data::from(button)),
                                        ("shift", Data::Bool(mods.shift)),
                                        ("alt", Data::Bool(mods.alt)),
                                        ("ctrl", Data::Bool(mods.ctrl)),
                                        ("x", Data::Number(nx)),
                                        ("y", Data::Number(ny)),
                                        ("dx", Data::Number(step_x as f64)),
                                        ("dy", Data::Number(step_y as f64)),
                                        ("totalDx", Data::Number(d.dx as f64)),
                                        ("totalDy", Data::Number(d.dy as f64)),
                                        ("width", Data::Number(w as f64)),
                                        ("height", Data::Number(h as f64)),
                                    ],
                                );
                            }
                        }
                        rune::Phase::Up => {
                            if let Some(drag) = &on_drag {
                                drag.run(
                                    s,
                                    tx,
                                    vec![
                                        ("phase", Data::from("up")),
                                        ("button", Data::from(button)),
                                        ("shift", Data::Bool(mods.shift)),
                                        ("alt", Data::Bool(mods.alt)),
                                        ("ctrl", Data::Bool(mods.ctrl)),
                                        ("cancelled", Data::Bool(d.cancelled())),
                                        ("x", Data::Number(nx)),
                                        ("y", Data::Number(ny)),
                                        ("dx", Data::Number(0.0)),
                                        ("dy", Data::Number(0.0)),
                                        ("totalDx", Data::Number(d.dx as f64)),
                                        ("totalDy", Data::Number(d.dy as f64)),
                                        ("width", Data::Number(w as f64)),
                                        ("height", Data::Number(h as f64)),
                                    ],
                                );
                            }
                            if !d.cancelled()
                                && button == "left"
                                && d.dx.hypot(d.dy) <= 4.0
                                && let Some(press) = &on_press
                            {
                                press.run(
                                    s,
                                    tx,
                                    vec![
                                        ("x", Data::Number(nx)),
                                        ("y", Data::Number(ny)),
                                        ("width", Data::Number(w as f64)),
                                        ("height", Data::Number(h as f64)),
                                    ],
                                );
                            }
                        }
                    }
                });
        }
        if let Some(zoom) = on_zoom {
            picture = picture.on_wheel(move |s: &mut S, ev: rune::WheelEvent, tx| {
                let factor = (-ev.dy * 0.0025).exp().clamp(0.5, 2.0) as f64;
                zoom.run(
                    s,
                    tx,
                    vec![
                        ("dx", Data::Number(ev.dx as f64)),
                        ("dy", Data::Number(ev.dy as f64)),
                        ("factor", Data::Number(factor)),
                        ("x", Data::Number(ev.x as f64)),
                        ("y", Data::Number(ev.y as f64)),
                    ],
                );
                true
            });
        }
        Ok(picture)
    })
    .props(|name| {
        matches!(
            name,
            "integration" | "label" | "aspect" | "onPress" | "onDrag" | "onZoom"
        )
    })
}

fn field_node<S: 'static>(panel: String, view: Shown, lens: fn(&mut S) -> &mut Fields) -> HostNode {
    HostNode::new("field", move |args| {
        let key = args.string("key").ok_or("ui.field needs a key")?.to_owned();
        let given = args.string("value").unwrap_or_default().to_owned();
        let edit = {
            let mut shown = view.borrow_mut();
            let field = shown
                .entry(key.clone())
                .or_insert_with(|| Field::new(&given));
            field.give(&given);
            field.edit.clone()
        };
        let rows = args
            .number("rows")
            .filter(|n| (1.0..=40.0).contains(n))
            .map_or(3, |n| n as usize);
        let press = args.press_later("onChange");
        let focus_view = view.clone();
        let focus_key = key.clone();
        let (bound, changed) = (
            (panel.clone(), key.clone(), given.clone()),
            (panel.clone(), key, given),
        );
        let view = view.clone();
        Ok(panel_script::field::<S>(
            &edit,
            args.string("label").unwrap_or_default(),
            args.string("placeholder").unwrap_or_default(),
            rows,
            args.flag("disabled"),
            move |s: &mut S| &mut lens(s).field(&bound.0, &bound.1, &bound.2).edit,
            move |s: &mut S, tx| {
                let (panel, key, given) = &changed;
                let field = lens(s).field(panel, key, given).clone();
                let text = field.edit.text.clone();
                view.borrow_mut().insert(key.clone(), field);
                if let Some(press) = &press {
                    press.run(s, tx, vec![("text", Data::String(text))]);
                }
            },
            move |_, focused, _| {
                // A redraw can precede sync_fields. A stale focused bit
                // would ask Rune to restore the editor we just left.
                if let Some(field) = focus_view.borrow_mut().get_mut(&focus_key) {
                    field.edit.focused = focused;
                }
            },
        ))
    })
    .props(|name| {
        matches!(
            name,
            "value" | "label" | "placeholder" | "rows" | "disabled" | "onChange"
        )
    })
}
