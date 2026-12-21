use super::{
    clamp::{
        MAX_FORM_EDITOR_UTF16, build_bounded_text_edit, clamp_text_edit_utf16, edit_exceeds_cap,
    },
    non_empty,
};
use crate::{layout, tokens};
use rune::El;
use std::borrow::Cow;

/// Builds a `rune_kit::TextInput` against CodeNomad's active `field_kit` (`surface-field`,
/// square corners, inset border and focus ring).
pub fn build_text_input(input: rune_kit::TextInput) -> El {
    input.build(&crate::field_kit(layout::dark()))
}

/// Builds a `rune_kit::TextArea` against CodeNomad's active `field_kit` (`surface-field`,
/// square corners, inset border and focus ring).
pub fn build_textarea(area: rune_kit::TextArea) -> El {
    area.build(&crate::field_kit(layout::dark()))
}

#[derive(Clone, Copy, Default)]
struct InputSemantics {
    input_mode: Option<rune::InputMode>,
    autofill: Option<rune::Autofill>,
    ltr: bool,
}

#[derive(Clone, Copy)]
enum TextAreaKind {
    Compact,
    QuestionCustom,
}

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
    kit_textarea(
        key,
        edit,
        label,
        None,
        description,
        disabled,
        required,
        invalid,
        MAX_FORM_EDITOR_UTF16,
        TextAreaKind::Compact,
        on_edit,
    )
}

/// Auto-growing multiline editor (1 to 6 lines, then internal scroll) for a verified scalar
/// Question's single free-text "Other" answer.
#[allow(clippy::too_many_arguments)]
pub fn question_custom_textarea<S: 'static>(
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
    kit_textarea(
        key,
        edit,
        label,
        Some(placeholder),
        description,
        disabled,
        required,
        invalid,
        MAX_FORM_EDITOR_UTF16,
        TextAreaKind::QuestionCustom,
        on_edit,
    )
}

/// Multiline text area with placeholder and explicit UTF-16 length cap, built on
/// `rune_kit::TextArea` and `field_kit`.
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
    kit_textarea(
        key,
        edit,
        label,
        Some(placeholder),
        None,
        disabled,
        false,
        false,
        max_utf16,
        TextAreaKind::Compact,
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
    form_single_line_input(
        key,
        edit,
        label,
        placeholder,
        description,
        InputSemantics::default(),
        disabled,
        required,
        invalid,
        on_edit,
    )
}

/// Compact single-line numeric form input (`integer` -> `InputMode::Numeric`, decimal ->
/// `InputMode::Decimal`, `Autofill::Off`, LTR direction) backed by `rune_kit::TextInput` so
/// form callers can keep a plain `TextEdit` draft for schema-level validation errors.
#[allow(clippy::too_many_arguments)]
pub fn form_number_input<S: 'static>(
    key: &str,
    edit: &rune::TextEdit,
    label: &str,
    placeholder: &str,
    description: Option<&str>,
    integer: bool,
    disabled: bool,
    required: bool,
    invalid: bool,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
) -> El {
    let semantics = InputSemantics {
        input_mode: Some(if integer {
            rune::InputMode::Numeric
        } else {
            rune::InputMode::Decimal
        }),
        autofill: Some(rune::Autofill::Off),
        ltr: true,
    };
    form_single_line_input(
        key,
        edit,
        label,
        placeholder,
        description,
        semantics,
        disabled,
        required,
        invalid,
        on_edit,
    )
}

#[allow(clippy::too_many_arguments)]
fn form_single_line_input<S: 'static>(
    key: &str,
    edit: &rune::TextEdit,
    label: &str,
    placeholder: &str,
    description: Option<&str>,
    semantics: InputSemantics,
    disabled: bool,
    required: bool,
    invalid: bool,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
) -> El {
    kit_text_input(
        key,
        edit,
        label,
        Some(placeholder),
        description,
        semantics,
        disabled,
        required,
        invalid,
        MAX_FORM_EDITOR_UTF16,
        on_edit,
    )
}

fn display_edit<'a>(
    edit: &'a rune::TextEdit,
    disabled: bool,
    max_utf16: usize,
) -> Cow<'a, rune::TextEdit> {
    if edit_exceeds_cap(edit, max_utf16) {
        Cow::Owned(build_bounded_text_edit(edit, disabled, max_utf16))
    } else if disabled && edit.focused {
        let mut unfocused = edit.clone();
        unfocused.focused = false;
        Cow::Owned(unfocused)
    } else {
        Cow::Borrowed(edit)
    }
}

fn form_selection_style(dark: bool) -> rune::SelectionStyle {
    let t = tokens(dark);
    let sel_bg = t.color("accent-primary");
    let sel_ink = t.color("text-on-accent");
    rune::SelectionStyle::new(sel_bg)
        .ink(sel_ink)
        .inactive(sel_bg, Some(sel_ink))
}

#[allow(clippy::too_many_arguments)]
fn kit_textarea<S: 'static>(
    key: &str,
    edit: &rune::TextEdit,
    label: &str,
    placeholder: Option<&str>,
    description: Option<&str>,
    disabled: bool,
    required: bool,
    invalid: bool,
    max_utf16: usize,
    kind: TextAreaKind,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
) -> El {
    let dark = layout::dark();
    let k = crate::field_kit(dark);
    let shown_edit = display_edit(edit, disabled, max_utf16);
    let mut area = rune_kit::TextArea::new(&shown_edit)
        .width(None)
        .label(label)
        .disabled(disabled)
        .required(required)
        .invalid(invalid)
        .selection_style(form_selection_style(dark));
    area = match kind {
        TextAreaKind::Compact => area.auto_grow(1, 1),
        TextAreaKind::QuestionCustom => area
            .auto_grow(1, 6)
            .return_inserts_newline(true)
            .indent_with_tab(false)
            .scroll_bar_styled(layout::scroll_bar_style()),
    };
    if let Some(hint) = placeholder.filter(|h| !h.trim().is_empty()) {
        area = area.placeholder(hint);
    }
    if let Some(desc) = non_empty(description) {
        area = area.description(desc);
    }
    if !disabled {
        let access = std::rc::Rc::new(on_edit);
        let edit_access = access.clone();
        area = area
            .input_budget(rune::InputBudget::utf16_user(max_utf16))
            .on_edit(move |s: &mut S| edit_access(s))
            .on_change(move |s: &mut S, _| {
                clamp_text_edit_utf16(access(s), max_utf16);
            });
    }
    area.build(&k).key(key.to_string())
}

#[allow(clippy::too_many_arguments)]
fn kit_text_input<S: 'static>(
    key: &str,
    edit: &rune::TextEdit,
    label: &str,
    placeholder: Option<&str>,
    description: Option<&str>,
    semantics: InputSemantics,
    disabled: bool,
    required: bool,
    invalid: bool,
    max_utf16: usize,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
) -> El {
    let dark = layout::dark();
    let k = crate::field_kit(dark);
    let metrics = k
        .metrics
        .text_area
        .unwrap_or_else(|| rune_kit::TextAreaMetrics::kit(&k));
    let shown_edit = display_edit(edit, disabled, max_utf16);
    let mut input = rune_kit::TextInput::new(&shown_edit)
        .width(None)
        .text_style(metrics.style)
        .label(label)
        .disabled(disabled)
        .required(required)
        .invalid(invalid)
        .selection_style(form_selection_style(dark));
    if semantics.ltr {
        input = input.dir(rune::Direction::Ltr);
    }
    if let Some(mode) = semantics.input_mode {
        input = input.input_mode(mode);
    }
    if let Some(fill) = semantics.autofill {
        input = input.autofill(fill);
    }
    if let Some(hint) = placeholder.filter(|h| !h.trim().is_empty()) {
        input = input.placeholder(hint);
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
            .on_change(move |s: &mut S, _| {
                clamp_text_edit_utf16(change_access(s), max_utf16);
            })
            .on_key(|_: &mut S, ev, _| ev.key == rune::Key::Enter && !ev.mods.ctrl && !ev.mods.cmd)
            .on_input_paste(move |s: &mut S, content, _| {
                let raw = content.text();
                if !raw.contains(['\r', '\n']) {
                    return false;
                }
                access(s).paste(&raw.replace("\r\n", " ").replace(['\r', '\n'], " "));
                true
            });
    }
    input.build(&k).key(key.to_string())
}
