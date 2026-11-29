//! Programmed Missions ("calendars") inline detail (inside an expanded mission row)
//! and run history. Mirrors Solid `MissionProgramming` (`mission-programming.tsx`):
//! its toolbar (Barre 2) commands Pause/Resume, Stop programming, and Edit.
use super::{
    editor_view::editor_view,
    summary::{
        describe_criteria, describe_rule_trigger, display_status, format_epoch_ms,
        format_history_entry, next_due_label_key, next_due_millis, primary_zone, status_text,
        template_label_key,
    },
};
use crate::{
    missions::{directory::Panel, view::Scoped},
    strings::{locale, t},
};
use codenomad_client::missions::{CalendarLaunch, CalendarView};
use rune::{El, Tx, col, text};
use rune_theme_codenomad::{
    Space, TextRole,
    document_reader::editor as modal,
    git_panel as theme,
    layout::{self, Layout},
    missions::{self as mtheme, StatusTone},
    shell,
};

fn calendar_status_tone(status: super::summary::DisplayStatus) -> StatusTone {
    match status {
        super::summary::DisplayStatus::Paused => StatusTone::Paused,
        super::summary::DisplayStatus::AwaitingFirstLaunch => StatusTone::Prepared,
        super::summary::DisplayStatus::InProgress | super::summary::DisplayStatus::Running => {
            StatusTone::Running
        }
        super::summary::DisplayStatus::Waiting => StatusTone::Neutral,
    }
}

/// Inline programming detail rendered inside an expanded programmed mission row
/// (mirrors Solid `MissionProgramming` inside `.mission-detail`).
pub(crate) fn inline_detail<S: 'static>(
    ui: &Panel,
    calendar: &CalendarView,
    owner: Scoped<S>,
) -> El {
    let loc = locale();
    let busy = ui.calendars.busy_mutation();
    let editing = ui
        .calendars
        .editor
        .as_ref()
        .is_some_and(|ed| ed.calendar_id == calendar.id);

    let zone = primary_zone(calendar);
    let cal_status = display_status(calendar, &ui.summaries);
    let status = status_text(cal_status, loc);
    let status_tone = calendar_status_tone(cal_status);
    let next_due = next_due_millis(calendar)
        .map(|ms| format_epoch_ms(ms, loc, zone))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| t("missions.scheduleList.none").to_owned());
    let next_line = format!("{} · {next_due}", t(next_due_label_key(calendar)));

    let mut detail = mtheme::inset_box()
        .key("mission-calendar-detail")
        .role("region")
        .label(t("missions.scheduling.title"))
        .child(
            layout::action_row()
                .child(
                    text(&calendar.title)
                        .text_role(TextRole::Small)
                        .wrap_anywhere()
                        .remaining(),
                )
                .child(mtheme::status_badge(&status, status_tone)),
        )
        .child(text(next_line).text_role(TextRole::Small).wrap_anywhere());

    if busy {
        detail = detail.child(theme::note(
            t("missions.control.mutation.pending"),
            "status",
        ));
    } else if let Some(feedback) = ui.calendars.feedback {
        detail = detail.child(theme::note(t(feedback), "alert").key("mission-calendar-feedback"));
    }

    if let Some(template) = calendar.mission.template {
        let line = format!(
            "{} · {}",
            t("missions.control.template"),
            t(template_label_key(template))
        );
        detail = detail.child(text(line).text_role(TextRole::Small).wrap_anywhere());
    }
    if calendar.coordinator_goal() {
        detail = detail.child(
            text(t("missions.scheduling.coordinatorGoal"))
                .text_role(TextRole::Small)
                .wrap_anywhere(),
        );
    }

    detail = detail.child(launch_summary_block(calendar, loc));
    if editing && let Some(editor) = ui.calendars.editor.as_ref() {
        detail = detail.child(editor_view(editor, busy, owner));
    }
    detail = detail.child(history_block(calendar, loc, zone));
    detail
}

fn launch_summary_block(calendar: &CalendarView, loc: &str) -> El {
    let mut block = col()
        .full_width()
        .separate(Space::Xs)
        .key("mission-calendar-launch")
        .child(shell::panel_title(t("missions.scheduling.when")).role("heading"));
    match &calendar.launch {
        Some(CalendarLaunch::Criteria(policy)) => {
            for line in describe_criteria(policy, loc) {
                block = block.child(text(line).text_role(TextRole::Small).wrap_anywhere());
            }
        }
        Some(CalendarLaunch::Opaque(_)) => {
            block = block.child(theme::note(
                t("missions.scheduling.retained.title"),
                "status",
            ));
            for rule in &calendar.rules {
                block = block.child(
                    text(describe_rule_trigger(&rule.trigger, loc))
                        .text_role(TextRole::Small)
                        .wrap_anywhere(),
                );
            }
        }
        None => {
            for rule in &calendar.rules {
                block = block.child(
                    text(describe_rule_trigger(&rule.trigger, loc))
                        .text_role(TextRole::Small)
                        .wrap_anywhere(),
                );
            }
        }
    }
    block
}

fn history_block(calendar: &CalendarView, loc: &str, zone: &str) -> El {
    let heading = t("missionsPanel.pastRuns");
    let mut section = col()
        .full_width()
        .separate(Space::Xs)
        .key("mission-calendar-history")
        .role("region")
        .label(heading)
        .child(shell::panel_title(heading).role("heading"));
    let history = calendar.history();
    if history.is_empty() {
        section = section.child(
            text(t("missionsPanel.schedule.noRuns"))
                .text_role(TextRole::Small)
                .wrap_anywhere(),
        );
    } else {
        for (index, entry) in history.iter().rev().enumerate() {
            section = section.child(
                text(format_history_entry(entry, loc, zone))
                    .key(format!("mission-calendar-history-{index}"))
                    .text_role(TextRole::Small)
                    .wrap_anywhere(),
            );
        }
    }
    section
}

pub(crate) fn delete_confirmation<S: 'static>(
    panel: &Panel,
    on_confirm: fn(&mut S, bool, &mut Tx),
) -> Option<El> {
    let _ = panel.calendars.pending_delete()?;
    Some(modal::confirmation(
        layout::dark(),
        t("missions.scheduling.stopConfirm"),
        t("missions.control.cancel"),
        t("missions.scheduling.stop"),
        on_confirm,
    ))
}
