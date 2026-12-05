//! Headless test widget scene exercising real Rune pointer, drag, wheel, occlusion,
//! `rune_kit::Select`, `PopupMenu`, unkeyed button, unkeyed `ScrollSpec`, and unkeyed `TextEdit`
//! widgets for live automation tests (compiled only with `test-support`).
use crate::{
    Space, TextRole,
    layout::{self, Layout},
};
use rune::{
    Color, Cx, Drag, El, Phase, PopupItem, PopupMenu, ScrollSpec, TextEdit, Tx, col, el, row, text,
};
use rune_kit::{Kit, Select};

#[derive(Default)]
pub struct FullWidgetState {
    pub left_clicks: usize,
    pub unkeyed_clicks: usize,
    pub right_clicks: usize,
    pub hovered_target: bool,
    pub drag_phases: Vec<&'static str>,
    pub drag_total_dx: f32,
    pub wheel_deltas: Vec<(f32, f32)>,
    pub cover_interactive: bool,
    pub cover_opaque: bool,
    pub select_open: bool,
    pub selected_plan: String,
    pub popup_choice: Option<String>,
    pub unkeyed_input: TextEdit,
}

fn rgb(r: f32, g: f32, b: f32) -> Color {
    Color { r, g, b, a: 1.0 }
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> Color {
    Color { r, g, b, a }
}

pub fn full_widget_view(s: &FullWidgetState, _cx: &mut Cx<FullWidgetState>) -> El {
    let kit = Kit::neutral(true);
    let mut layers = Vec::new();
    let plan_select = Select::new("plan-select", &["Free", "Pro", "Enterprise"])
        .label("Billing plan")
        .current(if s.selected_plan.is_empty() {
            None
        } else {
            Some(s.selected_plan.as_str())
        })
        .open(s.select_open)
        .on_toggle(|st: &mut FullWidgetState| st.select_open = !st.select_open)
        .on_close(|st: &mut FullWidgetState| st.select_open = false)
        .on_choose(|st: &mut FullWidgetState, val, _| {
            st.selected_plan = val.to_owned();
            st.select_open = false;
        })
        .build(&kit, &mut layers);

    // Unkeyed scrollable list (vertical) + custom on_wheel target
    let mut unkeyed_scroll = col()
        .w(240.0)
        .h(80.0)
        .scroll(ScrollSpec::default())
        .role("region")
        .label("Unkeyed scroller");
    for i in 0..20 {
        unkeyed_scroll = unkeyed_scroll.child(
            text(format!("Line {i}"))
                .text_role(TextRole::Body)
                .pad(Space::Xs),
        );
    }

    let wheel_pad = el()
        .key("wheel-pad")
        .size(120.0, 40.0)
        .role("region")
        .label("Wheel pad")
        .fill(rgb(0.15, 0.15, 0.2))
        .on_wheel(|st: &mut FullWidgetState, ev, _| {
            st.wheel_deltas.push((ev.dx, ev.dy));
            true
        });

    let drag_src = el()
        .key("drag-source")
        .size(80.0, 32.0)
        .role("button")
        .label("Drag source")
        .focusable(true)
        .fill(rgb(0.2, 0.3, 0.5))
        .on_drag(|st: &mut FullWidgetState, drag: &mut Drag, _| {
            let phase = match drag.phase {
                Phase::Down => "down",
                Phase::Move => "move",
                Phase::Up => "up",
            };
            st.drag_phases.push(phase);
            if drag.phase == Phase::Up {
                st.drag_total_dx = drag.dx;
            }
        });

    let drag_dst = el()
        .key("drag-target")
        .size(80.0, 32.0)
        .role("region")
        .label("Drag target")
        .fill(rgb(0.2, 0.4, 0.2));

    let popup_trigger = el()
        .key("popup-select")
        .size(120.0, 28.0)
        .role("combobox")
        .label("Popup mode")
        .focusable(true)
        .fill(rgb(0.22, 0.22, 0.28))
        .on_press_tx(|_st: &mut FullWidgetState, tx: &mut Tx| {
            let menu = PopupMenu::new()
                .item(PopupItem::new("fast", "Fast"))
                .item(PopupItem::new("safe", "Safe"))
                .item(PopupItem::new("locked", "Locked").enabled(false));
            tx.popup_menu(
                menu,
                "popup-select",
                |st: &mut FullWidgetState, picked, _| {
                    if let Some(id) = picked {
                        st.popup_choice = Some(id.to_owned());
                    }
                },
            );
        });

    let content = col()
        .full_width()
        .full_height()
        .padding(8.0)
        .gap(6.0)
        .child(
            row()
                .gap(8.0)
                .child(
                    el().key("primary-btn")
                        .size(110.0, 32.0)
                        .role("button")
                        .label("Primary action")
                        .focusable(true)
                        .fill(rgb(0.2, 0.4, 0.7))
                        .on_press(|st: &mut FullWidgetState| st.left_clicks += 1)
                        .on_secondary_press(|st: &mut FullWidgetState, _, _| st.right_clicks += 1)
                        .on_hover_change(|st: &mut FullWidgetState, on, _| {
                            st.hovered_target = on;
                        }),
                )
                .child(
                    // Intentionally unkeyed button to prove bounds-based live click works.
                    el().size(110.0, 32.0)
                        .role("button")
                        .label("Unkeyed action")
                        .focusable(true)
                        .fill(rgb(0.3, 0.3, 0.5))
                        .on_press(|st: &mut FullWidgetState| st.unkeyed_clicks += 1),
                )
                .child(
                    el().key("disabled-btn")
                        .size(90.0, 32.0)
                        .role("button")
                        .label("Disabled action")
                        .disabled(true)
                        .fill(rgb(0.2, 0.2, 0.2)),
                ),
        )
        .child(
            row()
                .gap(20.0)
                .child(drag_src)
                .child(drag_dst)
                .child(wheel_pad),
        )
        .child(row().gap(12.0).child(plan_select).child(popup_trigger))
        .child(
            // Intentionally unkeyed editable text input to prove click-to-focus fallback in `type`.
            layout::input(&s.unkeyed_input)
                .label("Unkeyed note")
                .on_edit(|st: &mut FullWidgetState| &mut st.unkeyed_input),
        )
        .child(unkeyed_scroll);

    // Transparent full-screen passive overlay wrapper (mirroring real shell layers):
    // must never cause false occlusion.
    let mut root = el()
        .full_width()
        .full_height()
        .child(content)
        .child(el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)));

    if s.cover_interactive {
        root = root.child(
            el().key("blocking-scrim")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .role("dialog")
                .label("Blocking overlay")
                .fill(rgba(0.0, 0.0, 0.0, 0.5))
                .on_press(|_: &mut FullWidgetState| {}),
        );
    }
    if s.cover_opaque {
        root = root.child(
            el().key("opaque-banner")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .role("region")
                .label("Opaque cover")
                .fill(rgb(0.1, 0.1, 0.1)),
        );
    }
    for layer in layers {
        root = root.child(layer);
    }
    root
}
