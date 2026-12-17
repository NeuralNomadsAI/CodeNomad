use super::FieldContext;
use super::text::join_notes;
use crate::{State, agent_forms, strings::t};
use rune::El;
use rune_theme_codenomad::form_controls;

pub(super) fn render_external(ctx: &FieldContext<'_>) -> Option<El> {
    let url = agent_forms::external_url(ctx.field)?;
    let d = ctx.draft;
    let req_note = Some(t("toolCall.question.status.required"));
    let link_label = t("formRequest.openExternal");
    let link_accessible = format!("{} · {link_label}", ctx.field_name);
    let ack_label = t("alertDialog.actions.confirm");
    let ack_note = join_notes(&[
        Some(ctx.short_caption),
        ctx.short_desc,
        req_note,
        ctx.error_text,
    ]);
    let container_desc = join_notes(&[ctx.field_desc, req_note, ctx.error_text]);
    let link_id = ctx.identity.clone();
    let link_scope = ctx.scope.clone();
    let link_url = url.clone();
    let copy_url = url.clone();
    let can_open = agent_forms::external_url_launchable(&url);
    let copy_label = t("remoteControl.pairing.copy");
    let copy_accessible = format!("{}: {copy_label}", ctx.field_name);
    let ack_id = ctx.identity.clone();
    let mut children = Vec::new();
    if can_open {
        children.push(form_controls::clear_choice_button(
            &agent_forms::external_link_key(ctx.key),
            link_label,
            &link_accessible,
            ctx.locked,
            crate::screen::action_tx(ctx.scope, move |s: &mut State, tx| {
                let Some(seq) = s
                    .agent
                    .as_mut()
                    .filter(|a| !a.forms_mutating())
                    .and_then(|a| a.drafts.get_mut(&link_id))
                    .map(|d| {
                        d.external_link_seq = d.external_link_seq.wrapping_add(1);
                        d.external_link_failed = false;
                        d.external_link_seq
                    })
                else {
                    return;
                };
                let cb_id = link_id.clone();
                let cb_scope = link_scope.clone();
                if tx
                    .open_url_then(&link_url, move |s: &mut State, result, _| {
                        if s.current_scope(&cb_scope)
                            && let Some(d) = s.agent.as_mut().and_then(|a| a.drafts.get_mut(&cb_id))
                            && d.external_link_seq == seq
                        {
                            d.external_link_failed = result.is_err();
                        }
                    })
                    .is_err()
                    && let Some(d) = s.agent.as_mut().and_then(|a| a.drafts.get_mut(&link_id))
                    && d.external_link_seq == seq
                {
                    d.external_link_failed = true;
                }
            }),
        ));
    }
    if d.external_link_failed {
        children.push(form_controls::field_error(
            &format!("{}:link", ctx.error_key),
            t("toastHistory.openLinkError"),
        ));
    }
    if !can_open || d.external_link_failed {
        children.push(form_controls::clear_choice_button(
            &agent_forms::external_copy_key(ctx.key),
            copy_label,
            &copy_accessible,
            ctx.locked,
            crate::screen::action_tx(ctx.scope, move |s: &mut State, tx| {
                if s.agent.as_ref().is_some_and(|a| !a.forms_mutating()) {
                    tx.copy(copy_url.as_str());
                }
            }),
        ));
    }
    children.push(form_controls::checkbox_option(
        &agent_forms::external_ack_key(ctx.key),
        ack_label,
        None,
        ack_note.as_deref(),
        d.external_acknowledged,
        ctx.locked,
        ctx.is_invalid,
        crate::screen::action(ctx.scope, move |s: &mut State| {
            if let Some(d) = s
                .agent
                .as_mut()
                .filter(|a| !a.forms_mutating())
                .and_then(|a| a.drafts.get_mut(&ack_id))
            {
                d.toggle_external_acknowledged();
            }
        }),
    ));
    if let Some(msg) = ctx.error_text {
        children.push(form_controls::field_error(ctx.error_key, msg));
    }
    Some(form_controls::field_container(
        ctx.container_key,
        ctx.field_name,
        container_desc.as_deref(),
        true,
        children,
    ))
}
