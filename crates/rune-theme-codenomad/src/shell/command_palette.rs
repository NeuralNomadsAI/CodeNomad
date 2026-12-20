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

const MODAL_MAX_WIDTH: f32 = 672.0;
const MIN_ROW_TEXT_WIDTH: f32 = 180.0;
const SEARCH_ICON_SIZE: f32 = 20.0;
const TOOLBAR_HEIGHT: f32 = 57.0;

pub fn shortcut_key(row_key: &str) -> String {
    format!("{row_key}-shortcut")
}

fn modal_width(viewport_width: f32, inset: f32) -> f32 {
    let vw = if viewport_width.is_finite() && viewport_width > 0.0 {
        viewport_width
    } else {
        1400.0
    };
    (vw - inset * 2.0).clamp(0.0, MODAL_MAX_WIDTH)
}

fn shortcut_fits_modal(binding: &str, viewport_width: f32, dark: bool) -> bool {
    let t = tokens(dark);
    let k = kit(dark);
    let modal_w = modal_width(viewport_width, t.space(Space::Lg).px());
    let row_inner = (modal_w - 2.0 * t.space(Space::Md).px()).max(0.0);
    let gap = t.space(Space::Sm).px();
    let hint_w = rune_kit::Keybind::new(&[binding])
        .keep_case()
        .variant(rune_kit::KeybindVariant::Ghost)
        .measure_width(&k);
    row_inner - gap - hint_w >= MIN_ROW_TEXT_WIDTH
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
    let vw = if viewport.0.is_finite() && viewport.0 > 0.0 {
        viewport.0
    } else {
        1400.0
    };
    let vh = if viewport.1.is_finite() && viewport.1 > 0.0 {
        viewport.1
    } else {
        900.0
    };
    let width = modal_width(viewport.0, inset);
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
    selected: bool,
    disabled: bool,
    on_hover: impl Fn(&mut S, bool, &mut Tx) + 'static,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let shortcut = shortcut.map(str::trim).filter(|s| !s.is_empty());
    let accessible = match (description, shortcut) {
        (Some(desc), Some(binding)) if !desc.is_empty() => {
            format!("{label} · {desc} ({binding})")
        }
        (Some(desc), _) if !desc.is_empty() => format!("{label} · {desc}"),
        (_, Some(binding)) => format!("{label} ({binding})"),
        _ => label.to_owned(),
    };
    let help = match shortcut {
        Some(binding) => format!("{label} ({binding})"),
        None => label.to_owned(),
    };
    let trailing = shortcut
        .filter(|binding| shortcut_fits_modal(binding, layout::viewport_size().0, layout::dark()))
        .map(|binding| {
            crate::primitives::keybind_hint(binding)
                .key(shortcut_key(&key))
                .a11y_hidden()
        });
    crate::popup_list::palette_option_row(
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
    let width = crate::window_frame::clamped_modal_width(viewport.0, 440.0, 1400.0);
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
    let header = crate::window_frame::UtilityHeader::new(title)
        .surface(crate::window_frame::HeaderSurface::Chrome)
        .title_role(TextRole::Label)
        .pad_uniform(Space::Sm)
        .build();
    let mut choices = col().full_width().separate(Space::Sm).children(options);
    if !message.is_empty() {
        choices = choices.child(
            text(message)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap(),
        );
    }
    // Keep the irreversible-action warning immediately above the buttons,
    // including when the choices overflow a short viewport.
    choices = choices.child(crate::button::confirm_footer(cancel_btn, confirm_btn));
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
    let card = crate::window_frame::WindowFrame::new(title)
        .alert()
        .key(PRUNE_DIALOG)
        .width_px(width)
        .header(header)
        .child(body)
        .elevation(crate::window_frame::WindowElevation::Overlay)
        .build()
        .on_key(on_key);
    crate::window_frame::centered_dialog(PRUNE_DIALOG, "alertdialog", card, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::rune_json::Value;
    use rune::{Env, Runtime};

    fn find_a11y_by_key<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
        if node.get("key").and_then(Value::as_str) == Some(key) {
            return Some(node);
        }
        node.get("children")
            .and_then(Value::as_array)?
            .iter()
            .find_map(|child| find_a11y_by_key(child, key))
    }

    #[test]
    fn command_row_shows_shortcut_on_right_omits_unbound_and_hides_at_narrow_width() {
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    let inset = tokens(layout::dark()).space(Space::Lg).px();
                    let w = modal_width(layout::viewport_size().0, inset);
                    col()
                        .w(w)
                        .child(command_row(
                            "row-bound".into(),
                            "New Tab",
                            Some("Open a new project tab"),
                            Some("Ctrl+N"),
                            true,
                            false,
                            |_: &mut (), _, _| {},
                            |_: &mut (), _| {},
                        ))
                        .child(command_row(
                            "row-unbound".into(),
                            "Settings",
                            None,
                            None,
                            false,
                            false,
                            |_: &mut (), _, _| {},
                            |_: &mut (), _| {},
                        ))
                        .child(command_row(
                            "row-blank".into(),
                            "Compact Session",
                            None,
                            Some("   "),
                            false,
                            false,
                            |_: &mut (), _, _| {},
                            |_: &mut (), _| {},
                        ))
                })
            },
            (800.0, 240.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();

        let bound_row = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("row-bound"))
            .expect("bound command row");
        assert_eq!(
            bound_row.label.as_deref(),
            Some("New Tab · Open a new project tab (Ctrl+N)")
        );
        assert_eq!(bound_row.help.as_deref(), Some("New Tab (Ctrl+N)"));

        let bound_shortcut_key = shortcut_key("row-bound");
        let bound_shortcut = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(bound_shortcut_key.as_str()))
            .expect("bound shortcut hint rendered");
        assert_eq!(bound_shortcut.role, "group");
        assert_eq!(bound_shortcut.label.as_deref(), Some("Ctrl+N"));
        assert!(
            bound_shortcut.rect[0] > bound_row.rect[0] + bound_row.rect[2] * 0.5,
            "shortcut must sit on the right side of the row: shortcut={:?} row={:?}",
            bound_shortcut.rect,
            bound_row.rect,
        );
        assert!(
            bound_shortcut.rect[0] + bound_shortcut.rect[2]
                <= bound_row.rect[0] + bound_row.rect[2] + 1.0,
            "shortcut must stay inside the row bounds: shortcut={:?} row={:?}",
            bound_shortcut.rect,
            bound_row.rect,
        );

        let unbound_shortcut_key = shortcut_key("row-unbound");
        assert!(
            elements
                .iter()
                .all(|el| el.key.as_deref() != Some(unbound_shortcut_key.as_str())),
            "unbound row must render no shortcut hint"
        );
        let blank_shortcut_key = shortcut_key("row-blank");
        assert!(
            elements
                .iter()
                .all(|el| el.key.as_deref() != Some(blank_shortcut_key.as_str())),
            "blank shortcut string must render no shortcut hint"
        );

        let a11y = rt.accessibility_json();
        assert!(
            find_a11y_by_key(&a11y, &bound_shortcut_key).is_none(),
            "visual shortcut hint must stay hidden from AT so the option name is not duplicated"
        );
        let bound_a11y = find_a11y_by_key(&a11y, "row-bound").expect("bound option in AT");
        assert_eq!(
            bound_a11y.get("name").and_then(Value::as_str),
            Some("New Tab · Open a new project tab (Ctrl+N)")
        );

        // Narrow viewport hides the visual shortcut to protect command text while preserving AT + tooltip.
        rt.set_viewport((240.0, 240.0), 1.0);
        rt.frame(0.02);
        let narrow_elements = rt.elements();
        assert!(
            narrow_elements
                .iter()
                .all(|el| el.key.as_deref() != Some(bound_shortcut_key.as_str())),
            "narrow modal must omit the visual shortcut hint"
        );
        let narrow_row = narrow_elements
            .iter()
            .find(|el| el.key.as_deref() == Some("row-bound"))
            .expect("bound command row at narrow width");
        assert_eq!(
            narrow_row.label.as_deref(),
            Some("New Tab · Open a new project tab (Ctrl+N)")
        );
        assert_eq!(narrow_row.help.as_deref(), Some("New Tab (Ctrl+N)"));
    }
}
