use crate::{
    Space, TextRole,
    floating_window::{self, FloatingWindow, WindowDrag},
    kit,
    layout::{self, Layout},
    search_field::SearchField,
    tokens,
};
use rune::{El, KeyEvent, ScrollSpec, Tx, col, row, text};

pub const TRIGGER: &str = "command-palette-toggle";
pub const LIST: &str = "command-palette-list";

/// Delegates bounded subsequence scoring to Rune Kit's combobox matcher (`score_combobox_match`).
/// Callers must pass already-lowercased (and folded) query and value strings.
pub fn score_subsequence(folded_query: &str, folded_value: &str) -> Option<i32> {
    rune_kit::headless::score_combobox_match(folded_query, folded_value)
}

const MODAL_MAX_WIDTH: f32 = 672.0;
const MODAL_BORDER_X: f32 = 2.0;
const MIN_ROW_TEXT_WIDTH: f32 = 180.0;
const SEARCH_ICON_SIZE: f32 = 20.0;
const TOOLBAR_HEIGHT: f32 = 57.0;

pub fn shortcut_width_budget(viewport_width: f32) -> f32 {
    let t = tokens(layout::dark());
    let inset = t.space(Space::Lg).px();
    let vw = if viewport_width > 0.0 {
        viewport_width
    } else {
        1400.0
    };
    let modal_w = (vw - inset * 2.0).clamp(0.0, MODAL_MAX_WIDTH);
    let row_inner = (modal_w - MODAL_BORDER_X - 2.0 * t.space(Space::Md).px()).max(0.0);
    let gap = t.space(Space::Sm).px();
    (row_inner - gap - MIN_ROW_TEXT_WIDTH).max(0.0)
}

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

pub fn trigger<S: 'static>(
    label: &'static str,
    help: String,
    open: bool,
    touch: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::icon_button::IconButton::disclosure(&super::icons::COMMAND, label, open)
        .profile(crate::icon_button::IconButtonProfile::Header { touch })
        .help(help)
        .key(TRIGGER)
        .activate_on_space(false)
        .on_press_tx(invoke)
        .build()
}

#[allow(clippy::too_many_arguments)]
pub fn modal<S: 'static>(
    title: &str,
    search_field: rune_kit::TextInput,
    search_key: &str,
    clear_label: Option<&str>,
    on_clear: impl Fn(&mut S, &mut Tx) + 'static,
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
    let search_row = SearchField::row(search_field, search_key)
        .row_key("command-palette-drag")
        .row_pad_y(t.space(Space::Md).px())
        .row_gap(Space::Md)
        .leading_icon_size(SEARCH_ICON_SIZE)
        .clear_button(
            clear_label.is_some(),
            clear_label.unwrap_or_default(),
            on_clear,
        )
        .trailing(close_control)
        .bottom_border(crate::search_field::SearchBorder::Base)
        .build();
    let toolbar = floating_window::drag_surface(search_row, on_drag);
    let surface = floating
        .track_frame::<S>(
            crate::window_frame::WindowFrame::new(title)
                .key("command-palette")
                .width_px(width)
                .build_surface(),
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
    crate::popup_list::scrollable_listbox(
        LIST,
        title,
        max_height,
        Some(t.space(Space::Sm).px()),
        true,
        rows,
    )
}

pub fn category_heading(label: &str) -> El {
    let t = tokens(layout::dark());
    row()
        .full_width()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .child(crate::section_header::heading(
            label,
            crate::section_header::HeaderScale::Category,
        ))
}

#[allow(clippy::too_many_arguments)]
pub fn command_row<S: 'static>(
    key: String,
    label: &str,
    description: Option<&str>,
    shortcut: Option<&str>,
    shortcut_budget: f32,
    selected: bool,
    disabled: bool,
    on_hover: impl Fn(&mut S, bool, &mut Tx) + 'static,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let shortcut = shortcut.map(str::trim).filter(|s| !s.is_empty());
    let accessible = match description {
        Some(desc) if !desc.is_empty() => format!("{label} · {desc}"),
        _ => label.to_owned(),
    };
    let help = match shortcut {
        Some(binding) => format!("{label} ({binding})"),
        None => label.to_owned(),
    };
    let trailing = shortcut
        .and_then(|binding| crate::primitives::keybind_hint_within(binding, shortcut_budget))
        .map(El::a11y_hidden);
    let row = crate::popup_list::palette_option_row(
        key,
        None,
        label,
        description,
        trailing,
        accessible,
        help,
        false,
        selected,
        disabled,
        on_hover,
        on_press,
    )
    .description("");
    match shortcut {
        Some(binding) => row.shortcut_hint(crate::primitives::shortcut_keys(binding)),
        None => row,
    }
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
    options: [El; 3],
    can_confirm: bool,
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
    let cancel_btn = crate::button::Button::secondary(cancel_label)
        .disabled(submitting)
        .key(PRUNE_CANCEL)
        .autofocus(true)
        .on_press_tx(on_cancel)
        .build();
    let confirm_btn = crate::button::Button::danger(confirm_label)
        .disabled(submitting || !can_confirm)
        .key(PRUNE_CONFIRM)
        .on_press_tx(on_confirm)
        .build();
    let warning = (!message.is_empty()).then(|| {
        text(message)
            .text_role(TextRole::Small)
            .color(t.color("text-secondary"))
            .wrap()
    });
    let card = session_action_panel(
        PRUNE_DIALOG,
        title,
        viewport,
        options.into_iter().chain(warning),
        crate::button::confirm_footer(cancel_btn, confirm_btn),
    )
    .on_key(on_key);
    crate::window_frame::centered_dialog(PRUNE_DIALOG, "alertdialog", card, None)
}

/// Keep warnings and actions together in the scrollable body on short screens.
pub fn session_action_panel(
    key: &str,
    title: &str,
    viewport: (f32, f32),
    rows: impl IntoIterator<Item = El>,
    footer: El,
) -> El {
    let t = tokens(layout::dark());
    let width = crate::window_frame::clamped_modal_width(viewport.0, 440.0, 1400.0);
    let header = crate::window_frame::UtilityHeader::new(title)
        .surface(crate::window_frame::HeaderSurface::Chrome)
        .title_role(TextRole::Label)
        .pad_uniform(Space::Sm)
        .build();
    let mut choices = col()
        .full_width()
        .separate(Space::Sm)
        .children(rows)
        .child(footer);
    if viewport.1 > 0.0 {
        choices = choices
            .max_h(
                (viewport.1 - TOOLBAR_HEIGHT - 4.0 * t.space(Space::Md).px()).max(TOOLBAR_HEIGHT),
            )
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .hover_scrollbar();
    }
    let body = col().full_width().pad(Space::Md).child(choices);
    crate::window_frame::WindowFrame::new(title)
        .alert()
        .key(key)
        .width_px(width)
        .header(header)
        .child(body)
        .elevation(crate::window_frame::WindowElevation::Overlay)
        .build()
}
