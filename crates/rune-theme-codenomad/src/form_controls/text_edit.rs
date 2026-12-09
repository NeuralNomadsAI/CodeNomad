use super::{
    clamp::{
        MAX_FORM_EDITOR_UTF16, build_bounded_text_edit, clamp_text_edit_utf16, edit_exceeds_cap,
        safe_edit_range, utf16_normalized_paste_prefix_byte_len,
    },
    contrast::{
        composite_linear, composite_srgb, contrasting_color, effective_backgrounds,
        try_contrasting_color, worst_contrast,
    },
    non_empty,
};
use crate::{Space, layout, tokens};
use rune::{Color, El, col};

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
    let base = composite_linear(t.color("surface-overlay"), Color::BLACK);
    let raw_fill = t.color("surface-field");
    let raw_bgs = effective_backgrounds(raw_fill, base);
    let mut fill =
        if try_contrasting_color(t, &["text-primary", "text-secondary"], &raw_bgs, 4.5).is_some() {
            raw_fill
        } else {
            composite_srgb(raw_fill, base)
        };
    let mut fill_bgs = effective_backgrounds(fill, base);
    // Prefer Solid `var(--border-base)` / `var(--border-strong)`, stepping to a discrete
    // muted-gray blend before brighter fallbacks so borders stay subtle yet >= 3:1 across themes.
    let border_candidates = [
        "border-base",
        "border-strong",
        "text-muted",
        "text-secondary",
        "text-primary",
    ];
    let subtle_gray = composite_srgb(
        t.color("text-muted").alpha(0.58),
        composite_linear(t.color("border-base"), base),
    );
    let border = if disabled {
        let disabled_candidates = [
            "border-muted",
            "border-base",
            "text-muted",
            "text-secondary",
            "text-primary",
        ];
        if worst_contrast(fill, &[base]) >= 3.0 {
            t.color("border-muted")
        } else if let Some(color) = try_contrasting_color(
            t,
            &disabled_candidates,
            &[base, fill_bgs[0], fill_bgs[1]],
            3.0,
        ) {
            color
        } else {
            fill = base;
            fill_bgs = effective_backgrounds(fill, base);
            contrasting_color(t, &disabled_candidates, &[base], 3.0)
        }
    } else if invalid {
        let err_candidates = ["status-error", "text-primary", "text-secondary"];
        if let Some(color) =
            try_contrasting_color(t, &err_candidates, &[base, fill_bgs[0], fill_bgs[1]], 3.0)
        {
            color
        } else {
            fill = base;
            fill_bgs = effective_backgrounds(fill, base);
            contrasting_color(t, &err_candidates, &[base], 3.0)
        }
    } else if worst_contrast(fill, &[base]) >= 3.0 {
        t.color("border-base")
    } else if let Some(color) = try_contrasting_color(
        t,
        &["border-base", "border-strong"],
        &[base, fill_bgs[0], fill_bgs[1]],
        3.0,
    ) {
        color
    } else if worst_contrast(subtle_gray, &[base, fill_bgs[0], fill_bgs[1]]) >= 3.0 {
        subtle_gray
    } else if let Some(color) = try_contrasting_color(
        t,
        &border_candidates,
        &[base, fill_bgs[0], fill_bgs[1]],
        3.0,
    ) {
        color
    } else {
        fill = base;
        fill_bgs = effective_backgrounds(fill, base);
        contrasting_color(t, &border_candidates, &[base], 3.0)
    };
    let ink = if disabled {
        contrasting_color(
            t,
            &["text-muted", "text-secondary", "text-primary"],
            &fill_bgs,
            4.5,
        )
    } else {
        contrasting_color(t, &["text-primary", "text-secondary"], &fill_bgs, 4.5)
    };
    let raw_sel = contrasting_color(
        t,
        &[
            "accent-primary",
            "focus-ring-color",
            "text-primary",
            "text-secondary",
        ],
        &[fill_bgs[0], fill_bgs[1]],
        3.0,
    );
    let sel_bg = composite_linear(raw_sel, fill_bgs[0]);
    let sel_ink = contrasting_color(
        t,
        &["text-on-accent", "text-primary", "surface-field"],
        &[sel_bg],
        4.5,
    );
    let focus_color = contrasting_color(
        t,
        &[
            "focus-ring-color",
            "accent-primary",
            "text-primary",
            "text-secondary",
        ],
        &[fill_bgs[0], fill_bgs[1]],
        3.0,
    );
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
        let hint_color = contrasting_color(
            t,
            &["text-muted", "text-secondary", "text-primary"],
            &fill_bgs,
            3.0,
        );
        input = input.placeholder(hint, hint_color);
    }
    if let Some(desc) = non_empty(description) {
        input = input.description(desc);
    }
    if !disabled {
        let access = std::rc::Rc::new(on_edit);
        let edit_access = std::rc::Rc::clone(&access);
        let key_access = std::rc::Rc::clone(&access);
        let paste_access = std::rc::Rc::clone(&access);
        let change_access = std::rc::Rc::clone(&access);
        input = input
            .on_edit(move |s: &mut S| edit_access(s))
            .on_input_key(move |s: &mut S, ev, _| {
                if ev.mods.ctrl || ev.mods.cmd {
                    return false;
                }
                let incoming: &str = match &ev.key {
                    rune::Key::Text(t) if !ev.mods.alt && !t.is_empty() => t.as_str(),
                    rune::Key::Enter if !compact && (ev.mods.shift || ev.mods.alt) => "\n",
                    rune::Key::Enter if compact => return true,
                    _ => return false,
                };
                let edit = key_access(s);
                clamp_text_edit_utf16(edit, max_utf16);
                let (sel_start, sel_end) = safe_edit_range(edit);
                let kept_utf16 = edit.text[..sel_start].encode_utf16().count()
                    + edit.text[sel_end..].encode_utf16().count();
                let remaining = max_utf16.saturating_sub(kept_utf16);
                let prefix_len = utf16_normalized_paste_prefix_byte_len(incoming, remaining);
                if prefix_len == incoming.len() {
                    return false;
                }
                if prefix_len > 0 {
                    edit.insert(&incoming[..prefix_len]);
                } else if sel_start != sel_end {
                    edit.insert("");
                }
                true
            })
            .on_input_paste(move |s: &mut S, content, _| {
                let raw = content.text();
                if raw.is_empty() {
                    return false;
                }
                let flattened: std::borrow::Cow<'_, str> =
                    if compact && (raw.contains('\n') || raw.contains('\r')) {
                        let mut out = String::with_capacity(raw.len());
                        let mut chars = raw.chars().peekable();
                        while let Some(ch) = chars.next() {
                            if ch == '\r' {
                                if chars.peek() == Some(&'\n') {
                                    chars.next();
                                }
                                out.push(' ');
                            } else if ch == '\n' {
                                out.push(' ');
                            } else {
                                out.push(ch);
                            }
                        }
                        std::borrow::Cow::Owned(out)
                    } else {
                        std::borrow::Cow::Borrowed(raw)
                    };
                let sanitized = flattened.as_ref();
                let edit = paste_access(s);
                clamp_text_edit_utf16(edit, max_utf16);
                let (sel_start, sel_end) = safe_edit_range(edit);
                let kept_utf16 = edit.text[..sel_start].encode_utf16().count()
                    + edit.text[sel_end..].encode_utf16().count();
                let remaining = max_utf16.saturating_sub(kept_utf16);
                let prefix_len = utf16_normalized_paste_prefix_byte_len(sanitized, remaining);
                let needs_override = compact && matches!(flattened, std::borrow::Cow::Owned(_));
                if !needs_override && prefix_len == sanitized.len() {
                    return false;
                }
                if prefix_len > 0 {
                    edit.paste(&sanitized[..prefix_len]);
                } else if sel_start != sel_end {
                    edit.insert("");
                }
                true
            })
            // Pinned Rune 4918969 routes native Ime::Commit directly to TextEdit::ime with no
            // pre-commit hook on text_input (App::on_ime only runs when no text_input has focus).
            // Browser replacements are bounded in capture phase before bridge.js reads the DOM
            // textarea; here clamp_text_edit_utf16 immediately drops any oversized native commit's
            // text, blocks, and undo history in the same event turn (upgrade path: add
            // on_input_ime or TextEdit max-length enforcement in Rune).
            .on_input_change(move |s: &mut S, _| {
                clamp_text_edit_utf16(change_access(s), max_utf16);
            });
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
