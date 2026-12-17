use super::{cancel_prune, confirm_prune};
use crate::{
    State,
    strings::{locale, t, with_locale},
};
use codenomad_client::message_actions::CleanupSelection;
use rune_theme_codenomad::{catalogue, shell::command_palette as theme};

pub(in crate::shell::command_palette) fn prune_confirm_overlay(s: &State) -> Option<rune::El> {
    let confirm = s.command_palette.actions.prune_confirm.as_ref()?;
    if !s.current_scope(&confirm.scope) {
        return None;
    }
    let render_locale = locale();
    let scope = confirm.scope.clone();
    let choice = confirm.selection;
    let checkbox = |key: &'static str,
                    label: String,
                    checked: bool,
                    enabled: bool,
                    toggle: fn(&mut CleanupSelection)| {
        rune_theme_codenomad::selection_controls::Checkbox::setting_row(label, checked)
            .disabled(confirm.submitting || !enabled)
            .on_toggle_tx(crate::screen::action_tx(&scope, move |s, tx| {
                if let Some(c) = s.command_palette.actions.prune_confirm.as_mut()
                    && !c.submitting
                    && enabled
                {
                    toggle(&mut c.selection);
                    tx.instant();
                }
            }))
            .build()
            .key(key)
    };
    let label = |key: &'static str, count: Option<usize>| match count {
        Some(count) => format!("{} ({count})", t(key)),
        None => t(key).to_owned(),
    };
    let reasoning = confirm.counts.map(|v| v.0);
    let tools = confirm.counts.map(|v| v.1);
    let options = [
        checkbox(
            "prune-reasoning",
            label("commands.removeSessionTechnicalParts.reasoning", reasoning),
            choice.reasoning,
            reasoning != Some(0),
            |c| c.reasoning = !c.reasoning,
        ),
        checkbox(
            "prune-tools",
            label("commands.removeSessionTechnicalParts.tools", tools),
            choice.tools,
            tools != Some(0),
            |c| c.tools = !c.tools,
        ),
        checkbox(
            "prune-older",
            label("commands.removeSessionTechnicalParts.older", None),
            choice.older,
            confirm.older_count > 0,
            |c| c.older = !c.older,
        ),
    ];
    let message = if choice.older {
        catalogue::format(
            render_locale,
            "commands.removeSessionTechnicalParts.confirm.message",
            &[("count", &confirm.older_count.to_string())],
        )
    } else if let Some((_, _, skipped)) = confirm.counts.filter(|v| v.2 > 0) {
        catalogue::format(
            render_locale,
            "commands.removeSessionTechnicalParts.scanSkipped",
            &[("count", &skipped.to_string())],
        )
    } else {
        String::new()
    };
    Some(theme::prune_confirm_dialog(
        t("commands.removeSessionTechnicalParts.confirm.title"),
        options,
        confirm.plan.as_ref().is_some_and(|p| p.selected(choice)),
        &message,
        t("alertDialog.actions.cancel"),
        t("commands.removeSessionTechnicalParts.confirm.label"),
        confirm.submitting,
        s.command_palette.viewport,
        {
            let scope = scope.clone();
            move |s: &mut State, event, tx| {
                s.current_scope(&scope)
                    && with_locale(render_locale, || super::super::handle_key(s, event, tx))
            }
        },
        crate::screen::action_tx(&scope, move |s, tx| {
            with_locale(render_locale, || cancel_prune(s, tx));
        }),
        crate::screen::action_tx(&scope, move |s, tx| {
            with_locale(render_locale, || confirm_prune(s, tx));
        }),
    ))
}
