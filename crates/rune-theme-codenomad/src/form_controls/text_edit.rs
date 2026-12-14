use super::{
    clamp::{
        MAX_FORM_EDITOR_UTF16, build_bounded_text_edit, clamp_text_edit_utf16, edit_exceeds_cap,
    },
    non_empty,
};
use crate::{Space, layout, tokens};
use rune::{El, col};

#[allow(clippy::too_many_arguments)]
pub fn form_textarea<S: 'static>(
    key: &str,
    edit: &rune::TextEdit,
    label: &str,
    description: Option<&str>,
    disabled: bool,
    required: bool,
    invalid: bool,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
) -> El {
    form_text_field_inner(
        key,
        edit,
        label,
        None,
        description,
        disabled,
        required,
        invalid,
        false,
        MAX_FORM_EDITOR_UTF16,
        on_edit,
    )
}

/// Multiline text area with placeholder and explicit UTF-16 length cap.
#[allow(clippy::too_many_arguments)]
pub fn bounded_textarea<S: 'static>(
    key: &str,
    edit: &rune::TextEdit,
    label: &str,
    placeholder: &str,
    disabled: bool,
    max_utf16: usize,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
) -> El {
    form_text_field_inner(
        key,
        edit,
        label,
        Some(placeholder),
        None,
        disabled,
        false,
        false,
        false,
        max_utf16,
        on_edit,
    )
}

/// Compact single-line text input with placeholder for custom form values ("Other values").
#[allow(clippy::too_many_arguments)]
pub fn form_text_input<S: 'static>(
    key: &str,
    edit: &rune::TextEdit,
    label: &str,
    placeholder: &str,
    description: Option<&str>,
    disabled: bool,
    required: bool,
    invalid: bool,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
) -> El {
    form_text_field_inner(
        key,
        edit,
        label,
        Some(placeholder),
        description,
        disabled,
        required,
        invalid,
        true,
        MAX_FORM_EDITOR_UTF16,
        on_edit,
    )
}

#[allow(clippy::too_many_arguments)]
fn form_text_field_inner<S: 'static>(
    key: &str,
    edit: &rune::TextEdit,
    label: &str,
    placeholder: Option<&str>,
    description: Option<&str>,
    disabled: bool,
    required: bool,
    invalid: bool,
    compact: bool,
    max_utf16: usize,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = crate::field_kit(dark);
    let fill = t.color("surface-field");
    let border = if disabled {
        t.color("border-muted")
    } else if invalid {
        t.color("status-error")
    } else {
        t.color("border-base")
    };
    let ink = if disabled {
        t.color("text-muted")
    } else {
        t.color("text-primary")
    };
    let sel_bg = t.color("accent-primary");
    let sel_ink = t.color("text-on-accent");
    let focus_color = t.color("focus-ring-color");
    let metrics = k
        .metrics
        .text_area
        .unwrap_or_else(|| rune_kit::TextAreaMetrics::kit(&k));
    let mut bounded_edit;
    let needs_clamp = edit_exceeds_cap(edit, max_utf16);
    let shown_edit = if needs_clamp {
        bounded_edit = build_bounded_text_edit(edit, disabled, max_utf16);
        &bounded_edit
    } else if disabled && edit.focused {
        bounded_edit = edit.clone();
        bounded_edit.focused = false;
        &bounded_edit
    } else {
        edit
    };
    let mut input = rune::text_input(shown_edit, metrics.style)
        .key("input")
        .w_full()
        .color(ink)
        .caret(ink, sel_bg)
        .selection_style(
            rune::SelectionStyle::new(sel_bg)
                .ink(sel_ink)
                .inactive(sel_bg, Some(sel_ink)),
        )
        .label(label)
        .required(required)
        .invalid(invalid)
        .disabled(disabled);
    if compact {
        input = input.single_line();
    }
    if let Some(hint) = placeholder.filter(|h| !h.trim().is_empty()) {
        input = input.placeholder(hint, t.color("text-muted"));
    }
    if let Some(desc) = non_empty(description) {
        input = input.description(desc);
    }
    if !disabled {
        let access = std::rc::Rc::new(on_edit);
        let edit_access = access.clone();
        let change_access = access.clone();
        input = input
            .input_budget(rune::InputBudget::utf16_user(max_utf16))
            .on_edit(move |s: &mut S| edit_access(s))
            .on_input_change(move |s: &mut S, _| {
                clamp_text_edit_utf16(change_access(s), max_utf16);
            });
        if compact {
            input = input
                .on_input_key(|_: &mut S, ev, _| {
                    ev.key == rune::Key::Enter && !ev.mods.ctrl && !ev.mods.cmd
                })
                .on_input_paste(move |s: &mut S, content, _| {
                    let raw = content.text();
                    if !raw.contains(['\r', '\n']) {
                        return false;
                    }
                    access(s).paste(&raw.replace("\r\n", " ").replace(['\r', '\n'], " "));
                    true
                });
        }
    }
    let fm = crate::kit::field_metrics(dark);
    let viewport = rune::auto_grow(input, 1, 1);
    let mut box_el = col()
        .key(key.to_string())
        .w_full()
        .role("textbox")
        .radius(fm.radius)
        .fill(fill)
        .border(1.0, border)
        .child(viewport);
    box_el = if compact {
        box_el.px(fm.padding_x).py(t.space(Space::Xs).px())
    } else {
        box_el.padding(metrics.padding)
    };
    if !disabled && edit.focused {
        box_el = box_el.outline(fm.focus_width, fm.focus_offset, focus_color);
    }
    box_el
}
