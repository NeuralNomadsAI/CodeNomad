use super::{
    clamp::{
        MAX_FORM_EDITOR_UTF16, build_bounded_text_edit, clamp_text_edit_utf16, edit_exceeds_cap,
    },
    non_empty,
};
use crate::{Space, layout, tokens};
use rune::{El, col};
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
    if !required {
        return kit_textarea(
            key,
            edit,
            label,
            None,
            description,
            disabled,
            invalid,
            MAX_FORM_EDITOR_UTF16,
            on_edit,
        );
    }
    required_text_field_fallback(
        key,
        edit,
        label,
        None,
        description,
        disabled,
        invalid,
        false,
        InputSemantics::default(),
        MAX_FORM_EDITOR_UTF16,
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
/// `InputMode::Decimal`, `Autofill::Off`, LTR direction) backed by `rune_kit::TextInput` (when
/// optional) or the required-editor fallback.
///
/// Pinned `rune-kit` (`51bc5b5`) `NumberField` cannot replace this field yet:
/// - `rune-headless/src/number_field/wiring.rs:122-144` does not propagate `aria-required`;
/// - `rune-headless/src/number_field/wiring.rs:351-417` omits `Escape` draft cancellation in `f64`
///   mode (only `bind_codec_input` cancels on `Escape`);
/// - `rune-headless/src/number_field/spec.rs:217-253` clamps out-of-bounds values, rounds
///   non-integers, and reverts invalid text on blur/Enter instead of preserving user input for
///   form-level validation errors (`NotNumber`, `NotInteger`, `BelowMin`, `AboveMax`);
/// - `rune-kit-core/src/controls/number_field/mod.rs:332-361` does not expose `input_budget`,
///   `input_mode`, `autofill`, or `dir`.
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
    if !required {
        return kit_text_input(
            key,
            edit,
            label,
            Some(placeholder),
            description,
            semantics,
            disabled,
            invalid,
            MAX_FORM_EDITOR_UTF16,
            on_edit,
        );
    }
    required_text_field_fallback(
        key,
        edit,
        label,
        Some(placeholder),
        description,
        disabled,
        invalid,
        true,
        semantics,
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
    invalid: bool,
    max_utf16: usize,
    on_edit: impl Fn(&mut S) -> &mut rune::TextEdit + 'static,
) -> El {
    let dark = layout::dark();
    let k = crate::field_kit(dark);
    let shown_edit = display_edit(edit, disabled, max_utf16);
    let mut area = rune_kit::TextArea::new(&shown_edit)
        .width(None)
        .auto_grow(1, 1)
        .label(label)
        .disabled(disabled)
        .invalid(invalid)
        .selection_style(form_selection_style(dark));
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

// Temporary fallback for `required == true`: pinned `rune-kit` (`51bc5b5`) `TextInput`,
// `TextArea`, and `rune_headless::TextField` do not expose `.required(bool)` to set
// `aria-required` on the inner `key("input")` editor (setting `.required(true)` on the
// built outer `role("textbox")` does not propagate). Remove once `rune-kit` adds `.required(bool)`.
#[allow(clippy::too_many_arguments)]
fn required_text_field_fallback<S: 'static>(
    key: &str,
    edit: &rune::TextEdit,
    label: &str,
    placeholder: Option<&str>,
    description: Option<&str>,
    disabled: bool,
    invalid: bool,
    compact: bool,
    semantics: InputSemantics,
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
    let focus_color = t.color("focus-ring-color");
    let metrics = k
        .metrics
        .text_area
        .unwrap_or_else(|| rune_kit::TextAreaMetrics::kit(&k));
    let shown_edit = display_edit(edit, disabled, max_utf16);
    let mut input = rune::text_input(&shown_edit, metrics.style)
        .key("input")
        .w_full()
        .color(ink)
        .caret(ink, sel_bg)
        .selection_style(form_selection_style(dark))
        .label(label)
        .required(true)
        .invalid(invalid)
        .disabled(disabled);
    if compact {
        input = input.single_line();
    }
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
    let content = if compact {
        // Match `rune_kit::TextInput`'s `{key}/value/input` path so toggling `required` on a field
        // (e.g. a multiselect custom entry when options arrive) preserves inner editor focus.
        rune::row()
            .key("value")
            .w_full()
            .min_w(0.0)
            .center_y()
            .child(input.grow(1.0).shrink().min_w(0.0))
    } else {
        rune::auto_grow(input, 1, 1)
    };
    let mut box_el = col()
        .key(key.to_string())
        .w_full()
        .role("textbox")
        .radius(fm.radius)
        .fill(fill)
        .border(1.0, border)
        .child(content);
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
