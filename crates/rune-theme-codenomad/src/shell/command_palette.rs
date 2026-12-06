use crate::{
    Space, TextRole, field_kit,
    floating_window::{self, FloatingWindow, WindowDrag},
    kit,
    layout::{self, Layout},
    tokens,
};
use rune::{Color, El, KeyEvent, ScrollSpec, TextStyle, Tx, col, icon, row, text};
use std::rc::Rc;

pub const TRIGGER: &str = "command-palette-toggle";
pub const LIST: &str = "command-palette-list";

const MODAL_MAX_WIDTH: f32 = 672.0;
const SEARCH_ICON_SIZE: f32 = 20.0;
const TOOLBAR_HEIGHT: f32 = 57.0;

fn modal_vertical_bounds(viewport_height: f32, inset: f32) -> (f32, f32) {
    let vh = if viewport_height > 0.0 {
        viewport_height
    } else {
        900.0
    };
    let visible_height = (vh - inset * 2.0).max(0.0);
    let modal_max_height = (vh * 0.60).min(visible_height);
    let max_top = (vh - inset - modal_max_height).max(inset);
    let top = (vh * 0.20).clamp(inset, max_top);
    let list_max_height = (modal_max_height - TOOLBAR_HEIGHT)
        .min((vh - top - inset - TOOLBAR_HEIGHT).max(0.0))
        .max(0.0);
    (top, list_max_height)
}

/// Borderless input kit for the command-palette search row, matching Solid `.modal-search-input`.
pub fn search_field_kit(dark: bool) -> rune_kit::Kit {
    let mut k = field_kit(dark).clone();
    k.c.bg_base = Color::TRANSPARENT;
    k.c.surface_base = Color::TRANSPARENT;
    k.c.border_base = Color::TRANSPARENT;
    k.c.border_hover = Color::TRANSPARENT;
    k.c.border_focus = Color::TRANSPARENT;
    k.c.border_active = Color::TRANSPARENT;
    k.c.std_border = Color::TRANSPARENT;
    k.elevation = k.elevation.with_input(Vec::new());
    if let Some(field) = &mut k.metrics.field {
        field.focus_width = 0.0;
        field.padding_x = 0.0;
    }
    k
}

pub fn trigger<S: 'static>(
    label: &'static str,
    help: String,
    open: bool,
    touch: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::icon_button::IconButton::toggle(&super::icons::COMMAND, label, open)
        .toggle_aria(crate::icon_button::ToggleAria::Expanded)
        .help(help)
        .control_size(if touch {
            rune_kit::ControlSize::Large
        } else {
            rune_kit::ControlSize::Regular
        })
        .key(TRIGGER)
        .activate_on_space(false)
        .on_press_tx(invoke)
        .build()
}

#[allow(clippy::too_many_arguments)]
pub fn modal<S: 'static>(
    title: &str,
    search_field: El,
    close_control: El,
    list: El,
    viewport: (f32, f32),
    floating: &FloatingWindow,
    on_drag: impl Fn(&mut S, WindowDrag, &mut Tx) + 'static,
    return_focus: &str,
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let inset = t.space(Space::Lg).px();
    let vw = if viewport.0 > 0.0 { viewport.0 } else { 1400.0 };
    let vh = if viewport.1 > 0.0 { viewport.1 } else { 900.0 };
    let width = (vw - inset * 2.0).clamp(0.0, MODAL_MAX_WIDTH);
    let default_left = ((vw - width) / 2.0).max(inset);
    let (default_top, _) = modal_vertical_bounds(vh, inset);
    let [left, top] = floating.pin_in([default_left, default_top], [vw, vh], width, inset);
    let toolbar = floating_window::drag_surface(
        row()
            .key("command-palette-drag")
            .full_width()
            .center_y()
            .pad(Space::Md)
            .gap(t.space(Space::Md).px())
            .fill(t.color("surface-field"))
            .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
            .border_layout()
            .child(
                icon(&super::icons::SEARCH, SEARCH_ICON_SIZE)
                    .color(t.color("text-muted"))
                    .a11y_hidden(),
            )
            .child(search_field.remaining())
            .child(close_control),
        on_drag,
    );
    let surface = floating
        .track_frame::<S>(
            col()
                .key("command-palette")
                .role("dialog")
                .label(title)
                .w(width)
                .fill(t.color("surface-overlay"))
                .border(1.0, t.color("border-base"))
                .border_layout(),
        )
        .child(toolbar)
        .child(list);
    k.elevate(surface, &k.elevation.overlay)
        .pin(Some(left), Some(top), None, None)
        .unmirrored()
        .on_key(on_key)
        .focus_return(return_focus)
        .modal_tx(true, close)
        .raise()
}

pub fn list(title: &str, viewport_height: f32, rows: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    let (_, max_height) = modal_vertical_bounds(viewport_height, t.space(Space::Lg).px());
    col()
        .key(LIST)
        .role("listbox")
        .label(title)
        .full_width()
        .max_h(max_height)
        .py(t.space(Space::Sm).px())
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(rows)
}

pub fn category_heading(label: &str) -> El {
    let t = tokens(layout::dark());
    let base = t.text(TextRole::Small);
    let style = TextStyle {
        weight: 600.0,
        tracking: 0.3,
        ..base
    };
    row()
        .full_width()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .child(
            text(label.to_uppercase())
                .font(style)
                .color(t.color("text-muted"))
                .role("heading")
                .label(label),
        )
}

#[allow(clippy::too_many_arguments)]
pub fn command_row<S: 'static>(
    key: String,
    label: &str,
    description: Option<&str>,
    shortcut: Option<&str>,
    selected: bool,
    disabled: bool,
    on_hover: impl Fn(&mut S, bool, &mut Tx) + 'static,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let accessible = match (description, shortcut) {
        (Some(desc), Some(binding)) if !desc.is_empty() && !binding.is_empty() => {
            format!("{label} · {desc} ({binding})")
        }
        (Some(desc), _) if !desc.is_empty() => format!("{label} · {desc}"),
        (_, Some(binding)) if !binding.is_empty() => format!("{label} ({binding})"),
        _ => label.to_owned(),
    };
    let label_style = TextStyle {
        weight: t.number("font-weight-medium").px(),
        ..t.text(TextRole::Label)
    };
    let mut details = col().grow(1.0).min_w(0.0).gap(2.0).child(
        text(label)
            .font(label_style)
            .color(t.color(if disabled {
                "text-muted"
            } else {
                "text-primary"
            }))
            .truncate()
            .a11y_hidden(),
    );
    if let Some(desc) = description.filter(|desc| !desc.is_empty()) {
        details = details.child(
            text(desc)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap()
                .a11y_hidden(),
        );
    }
    let help = match shortcut.filter(|s| !s.is_empty()) {
        Some(binding) => format!("{label} ({binding})"),
        None => label.to_owned(),
    };
    let mut item = row()
        .key(key)
        .role("option")
        .label(accessible)
        .help(help)
        .full_width()
        .center_y()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .gap(t.space(Space::Sm).px())
        .focus_selected(selected)
        .fill(if selected {
            t.color("selection-highlight-bg")
        } else {
            Color::TRANSPARENT
        })
        .child(details);
    if disabled {
        item = item.opacity(0.5).disabled(true);
    } else {
        item = item
            .hover(t.color("menu-item-hover-bg"))
            .on_hover_change(on_hover)
            .on_press_tx(on_press);
    }
    item
}

pub fn empty_state(message: &str) -> El {
    let t = tokens(layout::dark());
    row().full_width().pad(Space::Md).center().child(
        text(message)
            .text_role(TextRole::Small)
            .color(t.color("text-muted"))
            .role("status"),
    )
}

pub const PRUNE_DIALOG: &str = "command-palette-prune-dialog";
pub const PRUNE_CANCEL: &str = "command-palette-prune-cancel";
pub const PRUNE_CONFIRM: &str = "command-palette-prune-confirm";

pub fn prune_scan_status(label: &str) -> El {
    let t = tokens(layout::dark());
    row()
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .justify_center()
        .pad(Space::Md)
        .child(
            row()
                .pad(Space::Sm)
                .fill(t.color("surface-overlay"))
                .border(1.0, t.color("border-base"))
                .border_layout()
                .child(
                    crate::transcript::tool_status(crate::transcript::ToolStatus::Running, label)
                        .label(label),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
pub fn prune_confirm_dialog<S: 'static>(
    title: &str,
    message: &str,
    cancel_label: &str,
    confirm_label: &str,
    submitting: bool,
    viewport: (f32, f32),
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = crate::kit(dark);
    let inset = t.space(Space::Md).px();
    let vw = if viewport.0 > 0.0 { viewport.0 } else { 1400.0 };
    let width = (vw - inset * 2.0).clamp(0.0, 440.0);
    let on_cancel = Rc::new(on_cancel);
    let cancel_press = on_cancel.clone();
    let on_confirm = Rc::new(on_confirm);
    let confirm_press = on_confirm.clone();
    let cancel_btn = layout::button_tx(cancel_label, submitting, move |s, tx| cancel_press(s, tx))
        .key(PRUNE_CANCEL)
        .autofocus();
    let confirm_btn = rune_kit::Button::new(confirm_label)
        .variant(rune_kit::ButtonVariant::Danger)
        .disabled(submitting)
        .on_press_tx(move |s, tx| confirm_press(s, tx))
        .build(&k)
        .key(PRUNE_CONFIRM)
        .on_key(layout::enter_action(on_confirm));
    let header = row()
        .full_width()
        .center_y()
        .justify_between()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .fill(t.color("surface-chrome"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .border_layout()
        .child(
            text(title)
                .text_role(TextRole::Label)
                .color(t.color("text-primary"))
                .role("heading")
                .truncate(),
        );
    let body = col()
        .full_width()
        .pad(Space::Md)
        .separate(Space::Md)
        .child(
            text(message)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap(),
        )
        .child(
            row()
                .full_width()
                .justify_end()
                .separate(Space::Sm)
                .child(cancel_btn)
                .child(confirm_btn),
        );
    let surface = col()
        .key(PRUNE_DIALOG)
        .role("alertdialog")
        .label(title)
        .w(width)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(header)
        .child(body);
    let card = k
        .elevate(surface, &k.elevation.overlay)
        .on_key(on_key)
        .modal_tx(true, |_: &mut S, _: &mut Tx| {});
    super::dialogs::centered_modal_backdrop(PRUNE_DIALOG, card)
}
