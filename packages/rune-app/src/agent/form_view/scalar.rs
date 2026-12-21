use super::FieldContext;
use super::text::{bounded_option_description, join_notes, option_label};
use crate::{State, agent_forms, strings::t};
use rune::El;
use rune_theme_codenomad::form_controls;

pub(super) fn render_boolean(mut body: El, ctx: &FieldContext<'_>) -> El {
    const CHOICES: [(&str, &str); 2] = [("rune.yes", "true"), ("rune.no", "false")];
    let d = ctx.draft;
    let req_note = ctx.required.then(|| t("toolCall.question.status.required"));
    let group_desc = join_notes(&[ctx.field_desc, ctx.error_text]);
    let option_note = join_notes(&[
        Some(ctx.short_caption),
        ctx.short_desc,
        req_note,
        ctx.error_text,
    ]);
    let items = CHOICES
        .iter()
        .enumerate()
        .map(|(index, &(label_key, value))| {
            let id = ctx.identity.clone();
            form_controls::radio_option(
                &agent_forms::bool_option_key(ctx.key, value),
                t(label_key),
                None,
                option_note.as_deref(),
                d.edit.text == value,
                ctx.locked,
                false,
                (index + 1, CHOICES.len()),
                crate::screen::action(ctx.scope, move |s: &mut State| {
                    if let Some(d) = s
                        .agent
                        .as_mut()
                        .filter(|a| !a.forms_mutating())
                        .and_then(|a| a.drafts.get_mut(&id))
                    {
                        d.choose(value)
                    }
                }),
            )
        })
        .collect();
    body = body.child(form_controls::radio_group(
        ctx.group_key,
        ctx.field_name,
        group_desc.as_deref(),
        true,
        ctx.required,
        ctx.is_invalid,
        items,
    ));
    if let Some(msg) = ctx.error_text {
        body = body.child(form_controls::field_error(ctx.error_key, msg));
    }
    body
}

pub(super) fn render_string_options(ctx: &FieldContext<'_>) -> El {
    let d = ctx.draft;
    let valid = agent_forms::normalized_options(ctx.field);
    let allow_custom = ctx.field["custom"] == true;
    let custom_active = allow_custom && !d.custom.text.is_empty();
    let shared_required = ctx.required && !valid.is_empty() && allow_custom;
    let req_note = ctx.required.then(|| t("toolCall.question.status.required"));
    let shared_req_note = shared_required.then(|| t("toolCall.question.status.required"));
    let custom_invalid = allow_custom && (valid.is_empty() || custom_active) && ctx.is_invalid;
    let radio_invalid = !valid.is_empty() && ctx.is_invalid && !custom_active;
    let radio_note = join_notes(&[
        Some(ctx.short_caption),
        ctx.short_desc,
        req_note,
        radio_invalid.then_some(ctx.error_text).flatten(),
    ]);
    let radio_group_desc = join_notes(&[
        ctx.field_desc,
        shared_req_note,
        radio_invalid.then_some(ctx.error_text).flatten(),
    ]);
    let mut children = Vec::new();
    if !valid.is_empty() {
        let total = valid.len();
        let mut reveal_buttons = Vec::new();
        let items = valid
            .iter()
            .enumerate()
            .map(|(index, option)| {
                let label = option_label(*option, index);
                let selected = (!custom_active && d.choice.as_deref() == Some(option.value))
                    || (custom_active && d.custom.text == option.value);
                let value = option.value.to_string();
                let id = ctx.identity.clone();
                let (shown_desc, reveal_button) = bounded_option_description(
                    ctx.scope,
                    ctx.identity,
                    ctx.key,
                    option.value,
                    &label,
                    option.description,
                    d.option_description_reveals(option.value),
                    ctx.locked,
                    true,
                );
                if let Some(btn) = reveal_button {
                    reveal_buttons.push(btn);
                }
                form_controls::radio_option(
                    &agent_forms::string_option_key(ctx.key, &value),
                    &label,
                    shown_desc.as_deref(),
                    radio_note.as_deref(),
                    selected,
                    ctx.locked,
                    true,
                    (index + 1, total),
                    crate::screen::action(ctx.scope, move |s: &mut State| {
                        if let Some(a) = s.agent.as_mut() {
                            a.choose_form_option(&id.0, &id.1, &value);
                        }
                    }),
                )
            })
            .collect();
        children.push(form_controls::radio_group(
            ctx.group_key,
            ctx.field_name,
            radio_group_desc.as_deref(),
            false,
            ctx.required && !shared_required,
            radio_invalid,
            items,
        ));
        children.extend(reveal_buttons);
    }
    if allow_custom {
        let id = ctx.identity.clone();
        let (custom_hint, other_label) = if ctx.is_question {
            (
                t("toolCall.question.custom.placeholder"),
                t("toolCall.question.custom.label"),
            )
        } else {
            (
                t("formRequest.customValuesPlaceholder"),
                t("rune.other_values"),
            )
        };
        let custom_label = if !valid.is_empty() {
            format!("{} · {other_label}", ctx.field_name)
        } else {
            ctx.field_name.to_string()
        };
        let custom_desc = join_notes(&[
            ctx.field_desc,
            shared_req_note,
            custom_invalid.then_some(ctx.error_text).flatten(),
        ]);
        let key = agent_forms::custom_editor_key(ctx.key);
        let edit = crate::screen::edit(ctx.scope, crate::screen::Editor::Custom(id));
        let editor = if ctx.is_question {
            form_controls::question_custom_textarea(
                &key,
                &d.custom,
                &custom_label,
                custom_hint,
                custom_desc.as_deref(),
                ctx.locked,
                ctx.required && valid.is_empty(),
                custom_invalid,
                edit,
            )
        } else {
            form_controls::form_text_input(
                &key,
                &d.custom,
                &custom_label,
                custom_hint,
                custom_desc.as_deref(),
                ctx.locked,
                ctx.required && valid.is_empty(),
                custom_invalid,
                edit,
            )
        };
        children.push(editor);
    }
    let clear_empty = allow_custom
        && valid.is_empty()
        && d.custom.text.is_empty()
        && !d.is_dirty()
        && d.has_string_value;
    let clear_invalid = radio_invalid && (d.choice.is_some() || d.has_string_value);
    if !ctx.required && (clear_empty || clear_invalid) {
        let id = ctx.identity.clone();
        let focus_key = d.choice.as_deref().map_or_else(
            || agent_forms::custom_editor_key(ctx.key),
            |choice| agent_forms::string_option_key(ctx.key, choice),
        );
        let clear_label = t("sessionList.selection.clearLabel");
        let clear_accessible = format!("{} · {clear_label}", ctx.field_name);
        children.push(form_controls::clear_choice_button(
            &agent_forms::clear_option_key(ctx.key),
            clear_label,
            &clear_accessible,
            ctx.locked,
            crate::screen::action_tx(ctx.scope, move |s: &mut State, tx| {
                if let Some(a) = s.agent.as_mut().filter(|a| !a.forms_mutating()) {
                    a.note_question_interaction(&id.0);
                    if let Some(d) = a.drafts.get_mut(&id) {
                        d.clear_choice();
                        if clear_empty {
                            d.clear_server_rejected();
                        }
                        tx.focus(focus_key.clone(), tx.focus_visible());
                    }
                }
            }),
        ));
    }
    if let Some(msg) = ctx.error_text {
        children.push(form_controls::field_error(ctx.error_key, msg));
    }
    let container_desc = join_notes(&[shared_req_note, ctx.error_text]);
    form_controls::field_container(
        ctx.container_key,
        ctx.field_name,
        container_desc.as_deref(),
        shared_required,
        children,
    )
}

pub(super) fn render_free_input(mut body: El, ctx: &FieldContext<'_>) -> El {
    let d = ctx.draft;
    let id = ctx.identity.clone();
    let editor_desc = join_notes(&[ctx.field_desc, ctx.error_text]);
    let field_editor = if matches!(ctx.field["type"].as_str(), Some("number" | "integer")) {
        form_controls::form_number_input(
            &agent_forms::field_editor_key(ctx.key),
            &d.edit,
            ctx.field_name,
            "",
            editor_desc.as_deref(),
            ctx.field["type"] == "integer",
            ctx.locked,
            ctx.required,
            ctx.is_invalid,
            crate::screen::edit(ctx.scope, crate::screen::Editor::Form(id)),
        )
    } else {
        form_controls::form_textarea(
            &agent_forms::field_editor_key(ctx.key),
            &d.edit,
            ctx.field_name,
            editor_desc.as_deref(),
            ctx.locked,
            ctx.required,
            ctx.is_invalid,
            crate::screen::edit(ctx.scope, crate::screen::Editor::Form(id)),
        )
    };
    body = body.child(field_editor);
    if agent_forms::free_string_has_explicit_empty(ctx.field, d) {
        let id = ctx.identity.clone();
        let editor_key = agent_forms::field_editor_key(ctx.key);
        let clear_label = t("sessionList.selection.clearLabel");
        let clear_accessible = format!("{} · {clear_label}", ctx.field_name);
        body = body.child(form_controls::clear_choice_button(
            &agent_forms::clear_option_key(ctx.key),
            clear_label,
            &clear_accessible,
            ctx.locked,
            crate::screen::action_tx(ctx.scope, move |s: &mut State, tx| {
                if let Some(d) = s
                    .agent
                    .as_mut()
                    .filter(|a| !a.forms_mutating())
                    .and_then(|a| a.drafts.get_mut(&id))
                {
                    d.clear_free_string();
                    tx.focus(editor_key.clone(), tx.focus_visible());
                }
            }),
        ));
    }
    if let Some(msg) = ctx.error_text {
        body = body.child(form_controls::field_error(ctx.error_key, msg));
    }
    body
}
