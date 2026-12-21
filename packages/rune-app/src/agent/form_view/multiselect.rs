use super::FieldContext;
use super::text::{bounded_option_description, join_notes, option_label};
use crate::{State, agent_forms, strings::t};
use rune::El;
use rune_theme_codenomad::form_controls;

pub(super) fn render_multiselect(ctx: &FieldContext<'_>) -> El {
    let d = ctx.draft;
    let valid = agent_forms::normalized_options(ctx.field);
    let allow_custom = ctx.field["custom"] == true;
    let has_choices = !valid.is_empty() || (allow_custom && !d.preserved_custom.is_empty());
    let shared_required = ctx.required && has_choices && allow_custom;
    let checkbox_invalid = ctx.is_invalid;
    let req_note = (ctx.required && has_choices).then(|| t("toolCall.question.status.required"));
    let choice_note = join_notes(&[
        Some(ctx.short_caption),
        ctx.short_desc,
        req_note,
        checkbox_invalid.then_some(ctx.error_text).flatten(),
    ]);
    let group_desc = join_notes(&[ctx.field_desc, req_note, ctx.error_text]);
    let container_desc = join_notes(&[
        (!has_choices).then_some(ctx.field_desc).flatten(),
        req_note,
        ctx.error_text,
    ]);
    let custom_checked = if allow_custom {
        d.custom_multiselect_values()
    } else {
        std::collections::HashSet::new()
    };
    let multi_locked = ctx.locked || d.oversized_multiselect_default;
    let mut items: Vec<El> = Vec::new();
    for (index, option) in valid.into_iter().enumerate() {
        let label = option_label(option, index);
        let checked = d.selected.contains(option.value)
            || (!option.value.is_empty() && custom_checked.contains(option.value));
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
            false,
        );
        items.push(form_controls::checkbox_option(
            &agent_forms::multi_option_key(ctx.key, &value),
            &label,
            shown_desc.as_deref(),
            choice_note.as_deref(),
            checked,
            multi_locked,
            checkbox_invalid,
            crate::screen::action(ctx.scope, move |s: &mut State| {
                if let Some(a) = s.agent.as_mut().filter(|a| !a.forms_mutating()) {
                    a.note_question_interaction(&id.0);
                    if let Some(d) = a.drafts.get_mut(&id)
                        && (d.custom.focused || d.custom_was_focused)
                    {
                        d.custom.focused = false;
                        d.custom_was_focused = true;
                    }
                    a.reconcile_custom_focus();
                    if let Some(d) = a.drafts.get_mut(&id) {
                        d.toggle(&value)
                    }
                }
            }),
        ));
        if let Some(btn) = reveal_button {
            items.push(btn);
        }
    }
    if allow_custom {
        for (index, raw) in d.preserved_custom.iter().take(64).enumerate() {
            let checked = d.preserved_custom_selected.contains(raw);
            let value = raw.clone();
            let label = if raw.trim().is_empty()
                || super::super::string_constraints::trim_es(raw).is_empty()
            {
                format!("{} {}", t("rune.other_values"), index + 1)
            } else {
                raw.clone()
            };
            let id = ctx.identity.clone();
            items.push(form_controls::checkbox_option(
                &agent_forms::multi_option_key(ctx.key, raw),
                &label,
                None,
                choice_note.as_deref(),
                checked,
                multi_locked,
                checkbox_invalid,
                crate::screen::action(ctx.scope, move |s: &mut State| {
                    if let Some(a) = s.agent.as_mut().filter(|a| !a.forms_mutating()) {
                        a.note_question_interaction(&id.0);
                        if let Some(d) = a.drafts.get_mut(&id)
                            && (d.custom.focused || d.custom_was_focused)
                        {
                            d.custom.focused = false;
                            d.custom_was_focused = true;
                        }
                        a.reconcile_custom_focus();
                        if let Some(d) = a.drafts.get_mut(&id) {
                            d.toggle_preserved_custom(&value)
                        }
                    }
                }),
            ));
        }
    }
    let mut children = Vec::new();
    if has_choices {
        children.push(form_controls::checkbox_group(
            ctx.group_key,
            ctx.field_name,
            group_desc.as_deref(),
            items,
        ));
    }
    if d.oversized_multiselect_default {
        let clear_id = ctx.identity.clone();
        let clear_label = t("sessionList.selection.clearLabel");
        let clear_accessible = format!("{} · {clear_label}", ctx.field_name);
        children.push(form_controls::clear_choice_button(
            &agent_forms::clear_option_key(ctx.key),
            clear_label,
            &clear_accessible,
            ctx.locked,
            crate::screen::action_tx(ctx.scope, move |s: &mut State, _tx| {
                if let Some(d) = s
                    .agent
                    .as_mut()
                    .filter(|a| !a.forms_mutating())
                    .and_then(|a| a.drafts.get_mut(&clear_id))
                {
                    d.clear_multiselect();
                }
            }),
        ));
    }
    if allow_custom {
        let id = ctx.identity.clone();
        let custom_hint = t("formRequest.customValuesPlaceholder");
        let custom_label = if has_choices {
            format!("{} · {}", ctx.field_name, t("rune.other_values"))
        } else {
            ctx.field_name.to_string()
        };
        let custom_desc = join_notes(&[
            ctx.field_desc,
            Some(custom_hint),
            shared_required.then(|| t("toolCall.question.status.required")),
            ctx.error_text,
        ]);
        children.push(form_controls::form_text_input(
            &agent_forms::custom_editor_key(ctx.key),
            &d.custom,
            &custom_label,
            custom_hint,
            custom_desc.as_deref(),
            multi_locked,
            ctx.required && !has_choices,
            ctx.is_invalid,
            crate::screen::edit(ctx.scope, crate::screen::Editor::Custom(id)),
        ));
    }
    if let Some(msg) = ctx.error_text {
        children.push(form_controls::field_error(ctx.error_key, msg));
    }
    form_controls::field_container(
        ctx.container_key,
        ctx.field_name,
        container_desc.as_deref(),
        shared_required,
        children,
    )
}
