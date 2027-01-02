//! Rune presentation layer for the Status -> Automations section.

use super::{
    AutomationsPanel,
    model::{
        NAME_DISPLAY_LIMIT, bounded_text, can_run_now_item, collapsed_summary, detail_rows,
        format_meta, format_tooltip, partition_and_sort,
    },
};
use crate::{
    State, screen,
    strings::{format_locale, t},
};
use codenomad_client::automations::{
    Action, AutomationOutcome, AutomationStatus, SessionAutomation,
};
use rune::{El, Tx};
use rune_theme_codenomad::{
    Space, layout, primitives, shell,
    status_panel::{self, AutomationBadgeTone},
    window_control::{CloseKind, close_button},
    window_frame::InlineConfirm,
};
use std::collections::HashSet;

const AUTOMATIONS_INFO_KEY: &str = "automations";

fn badge_tone(item: &SessionAutomation) -> AutomationBadgeTone {
    if item.last_outcome == Some(AutomationOutcome::Failed) {
        return AutomationBadgeTone::Failed;
    }
    match item.status {
        AutomationStatus::Active => AutomationBadgeTone::Active,
        AutomationStatus::Paused => AutomationBadgeTone::Paused,
        AutomationStatus::Done => AutomationBadgeTone::Done,
    }
}

fn render_row(
    s: &State,
    panel: &AutomationsPanel,
    item: &SessionAutomation,
    show_divider: bool,
) -> El {
    let loc = format_locale();
    let id = item.id.clone();
    let busy = panel.is_busy(&id);
    let name = bounded_text(&item.name, NAME_DISPLAY_LIMIT);
    let meta = format_meta(item, loc);
    let tooltip = format_tooltip(item, loc);
    let status_label = t(if item.running {
        "instanceShell.automations.status.running"
    } else {
        item.status.i18n_key()
    });
    let tone = badge_tone(item);

    let detail_id = id.clone();
    let scope_detail = s.input_scope.clone();
    let on_detail = move |s: &mut State, _tx: &mut Tx| {
        if s.current_scope(&scope_detail) {
            let panel = &mut s.status_services.automations;
            panel.detail_id = if panel.detail_id.as_deref() == Some(detail_id.as_str()) {
                None
            } else {
                Some(detail_id.clone())
            };
        }
    };

    let run_action = can_run_now_item(panel.can_run_now, item).then(|| {
        let target_id = id.clone();
        let scope_run = s.input_scope.clone();
        let handler: Box<dyn Fn(&mut State, &mut Tx)> = Box::new(move |s: &mut State, _tx| {
            if s.current_scope(&scope_run) {
                let wake = s.wake.clone();
                s.status_services
                    .automations
                    .run_action(target_id.clone(), Action::Run, &wake);
            }
        });
        (t("instanceShell.automations.actions.runNow"), handler)
    });

    let pause_action = (item.status != AutomationStatus::Done).then(|| {
        let paused = item.status == AutomationStatus::Paused;
        let toggle_label = t(if paused {
            "instanceShell.automations.actions.resume"
        } else {
            "instanceShell.automations.actions.pause"
        });
        let target_id = id.clone();
        let next_action = if paused {
            Action::Resume
        } else {
            Action::Pause
        };
        let scope_toggle = s.input_scope.clone();
        let handler: Box<dyn Fn(&mut State, &mut Tx)> = Box::new(move |s: &mut State, _tx| {
            if s.current_scope(&scope_toggle) {
                let wake = s.wake.clone();
                s.status_services
                    .automations
                    .run_action(target_id.clone(), next_action, &wake);
            }
        });
        (paused, toggle_label, handler)
    });

    let edit_action = (panel.can_edit && item.draft().is_some()).then(|| {
        let target_id = id.clone();
        let scope_edit = s.input_scope.clone();
        let handler: Box<dyn Fn(&mut State, &mut Tx)> = Box::new(move |s: &mut State, tx| {
            if s.current_scope(&scope_edit) {
                s.status_services.automations.open_edit(&target_id, tx);
            }
        });
        (t("instanceShell.automations.actions.edit"), handler)
    });

    let delete_id = id.clone();
    let scope_del = s.input_scope.clone();
    let on_delete = move |s: &mut State, _tx: &mut Tx| {
        if s.current_scope(&scope_del) {
            s.status_services.automations.confirm_delete_id = Some(delete_id.clone());
        }
    };

    status_panel::automation_row(
        &id,
        status_label,
        tone,
        &name,
        &meta,
        &tooltip,
        show_divider,
        busy,
        on_detail,
        run_action,
        pause_action,
        edit_action,
        t("instanceShell.automations.actions.delete"),
        on_delete,
    )
}

fn confirm_delete_card(s: &State, item: &SessionAutomation, busy: bool) -> El {
    let title = t("instanceShell.automations.delete.title");
    let message = t("instanceShell.automations.delete.message")
        .replace("{name}", &bounded_text(&item.name, 120));
    let target_id = item.id.clone();
    let return_key = format!("automation-delete-{}", item.id);
    InlineConfirm::new("automation-delete-confirm", title)
        .message(message)
        .busy(busy)
        .focus_return(return_key)
        .cancel_tx(
            t("alertDialog.actions.cancel"),
            screen::action_tx(&s.input_scope, |s, tx| {
                s.status_services.automations.cancel_delete_confirm(tx);
            }),
        )
        .cancel_key("automation-delete-cancel")
        .confirm_danger(
            t("instanceShell.automations.actions.delete"),
            screen::action(&s.input_scope, move |s| {
                let wake = s.wake.clone();
                s.status_services
                    .automations
                    .run_action(target_id.clone(), Action::Delete, &wake);
            }),
        )
        .confirm_key("automation-delete-accept")
        .build()
}

fn detail_card(s: &State, item: &SessionAutomation) -> El {
    let rows = detail_rows(item, format_locale());
    rune_theme_codenomad::card::Card::inset()
        .key("automation-detail-card")
        .separate(Space::Xs)
        .role("region")
        .label(item.name.as_str())
        .child(shell::service_heading_row(
            &item.name,
            [close_button(
                CloseKind::Dismiss,
                t("settings.providers.actions.close"),
                screen::action_tx(&s.input_scope, |s, _| {
                    s.status_services.automations.detail_id = None;
                }),
            )
            .key("automation-detail-close")],
        ))
        .child(primitives::caption(rows.join("\n")))
        .build()
}

fn confirm_clear_done_card(s: &State, count: usize, busy: bool) -> El {
    let title = t("instanceShell.automations.clearDone.title");
    let message =
        t("instanceShell.automations.clearDone.message").replace("{count}", &count.to_string());
    InlineConfirm::new("automation-clear-done-confirm", title)
        .message(message)
        .busy(busy)
        .focus_return("status-automations-clear-done")
        .cancel_tx(
            t("alertDialog.actions.cancel"),
            screen::action_tx(&s.input_scope, |s, tx| {
                s.status_services.automations.cancel_clear_done_confirm(tx);
            }),
        )
        .cancel_key("automation-clear-done-cancel")
        .confirm_danger(
            t("instanceShell.automations.clearDone.confirm"),
            screen::action(&s.input_scope, |s| {
                let wake = s.wake.clone();
                s.status_services.automations.clear_done(&wake);
            }),
        )
        .confirm_key("automation-clear-done-accept")
        .build()
}

pub(in crate::shell) fn view(s: &State) -> Option<El> {
    let panel = &s.status_services.automations;
    if panel.items.is_empty() && panel.error.is_none() && !panel.load_failed {
        return None;
    }

    let (live, done) = partition_and_sort(&panel.items);
    let title = t("instanceShell.automations.label");
    let info = super::super::right_panel::section_info_tip(
        s,
        "status-automations-info",
        AUTOMATIONS_INFO_KEY,
        title,
        t("instanceShell.rightPanel.sections.automations.tooltip"),
    );

    let collapsed = if panel.expanded {
        None
    } else {
        collapsed_summary(&live, done.len())
    };

    let body = if panel.expanded {
        let mut children = Vec::new();
        let mut seen = HashSet::new();
        for (idx, item) in live.iter().enumerate() {
            if seen.insert(item.id.clone()) {
                children.push(render_row(s, panel, item, idx > 0));
            }
        }

        if !done.is_empty() {
            let done_label = t("instanceShell.automations.doneToggle")
                .replace("{count}", &done.len().to_string());
            let scope = s.input_scope.clone();
            let clear_scope = s.input_scope.clone();
            let clearing = panel.actions_disabled();
            children.push(status_panel::automations_done_toggle_with_clear(
                &done_label,
                panel.show_done,
                !live.is_empty(),
                move |s: &mut State, _tx| {
                    if s.current_scope(&scope) {
                        s.status_services.automations.show_done =
                            !s.status_services.automations.show_done;
                    }
                },
                Some((
                    t("instanceShell.automations.actions.clearDone"),
                    clearing,
                    Box::new(move |s: &mut State, _tx| {
                        if s.current_scope(&clear_scope) {
                            s.status_services.automations.confirm_delete_id = None;
                            s.status_services.automations.confirm_delete_done = true;
                        }
                    }),
                )),
            ));
            if panel.confirm_delete_done {
                children.push(confirm_clear_done_card(s, done.len(), clearing));
            }
            if panel.show_done {
                for item in &done {
                    if seen.insert(item.id.clone()) {
                        children.push(render_row(s, panel, item, true));
                    }
                }
            }
        }

        if panel.load_failed {
            children.push(rune_theme_codenomad::feedback::retry_row(
                t("integrations.line.failed"),
                layout::button(
                    t("instanceShell.rightPanel.actions.refresh"),
                    !panel.online || panel.read.is_some(),
                    screen::action(&s.input_scope, |s| {
                        s.status_services.automations.invalidate()
                    }),
                ),
            ));
        }
        if let Some(err) = &panel.error {
            children
                .push(rune_theme_codenomad::feedback::inline_error(err).key("automations-error"));
        }

        if let Some(confirm_id) = &panel.confirm_delete_id
            && let Some(item) = panel.items.iter().find(|i| &i.id == confirm_id)
        {
            children.push(confirm_delete_card(s, item, panel.is_busy(confirm_id)));
        }

        if let Some(detail_id) = &panel.detail_id
            && let Some(item) = panel.items.iter().find(|i| &i.id == detail_id)
        {
            children.push(detail_card(s, item));
        }

        Some(status_panel::automations_block(title, children))
    } else {
        None
    };

    Some(super::super::right_panel::status_section_with_header(
        s,
        "status-automations",
        title,
        panel.expanded,
        None,
        collapsed.as_deref(),
        Some(info),
        body,
        screen::action(&s.input_scope, |s| {
            s.status_services.automations.expanded = !s.status_services.automations.expanded;
            super::super::right_panel::close_info_tip(s, AUTOMATIONS_INFO_KEY);
        }),
    ))
}
