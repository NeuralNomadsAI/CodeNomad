//! Programmed Missions ("calendars") inline detail (inside an expanded mission row)
//! and run history. Mirrors Solid `MissionProgramming` (`mission-programming.tsx`):
//! its toolbar (Barre 2) commands Pause/Resume, Stop programming, and Edit.
use super::{
    editor::is_retained_policy,
    editor_view::editor_view,
    summary::{
        describe_criteria, describe_rule_trigger, format_epoch_ms,
        format_history_entry_with_date_locale, next_due_label_key, next_due_millis, primary_zone,
    },
};
use crate::{
    missions::{directory::Panel, view::Scoped},
    strings::{format_locale, locale, t},
};
use codenomad_client::missions::{CalendarLaunch, CalendarView};
use rune::{El, Tx};
use rune_theme_codenomad::{feedback, layout, missions as mtheme};

fn criteria_text(calendar: &CalendarView, loc: &str) -> String {
    match &calendar.launch {
        Some(CalendarLaunch::Criteria(policy)) => describe_criteria(policy, loc).join("; "),
        Some(CalendarLaunch::Opaque(_)) | None => calendar
            .rules
            .iter()
            .map(|rule| describe_rule_trigger(&rule.trigger, loc))
            .collect::<Vec<_>>()
            .join("; "),
    }
}

fn append_live_controls<S: 'static>(
    mut detail: El,
    ui: &Panel,
    calendar: &CalendarView,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let busy = ui.calendars.busy_mutation();
    let editing = ui
        .calendars
        .editor
        .as_ref()
        .is_some_and(|ed| ed.calendar_id == calendar.id);
    if busy {
        detail = detail.child(feedback::status_note(t(
            "missions.control.mutation.pending",
        )));
    } else if let Some(message) = ui.calendars.feedback {
        detail = detail.child(feedback::error_note(t(message)).key("mission-calendar-feedback"));
    }

    if editing && let Some(editor) = ui.calendars.editor.as_ref() {
        detail = detail.child(editor_view(
            editor,
            busy || ui.briefs.mode.is_some(),
            owner,
            layers,
        ));
    }
    detail
}

/// Live calendar feedback and open inline editor rendered beneath a selected collapsed mission row.
pub(crate) fn collapsed_detail<S: 'static>(
    ui: &Panel,
    calendar: &CalendarView,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> Option<El> {
    let busy = ui.calendars.busy_mutation();
    let editing = ui
        .calendars
        .editor
        .as_ref()
        .is_some_and(|ed| ed.calendar_id == calendar.id);
    if !busy && ui.calendars.feedback.is_none() && !editing {
        return None;
    }
    let detail =
        mtheme::programming_section(t("missions.scheduling.title")).key("mission-calendar-detail");
    Some(append_live_controls(detail, ui, calendar, owner, layers))
}

/// Inline programming detail rendered inside an expanded programmed mission row
/// (mirrors Solid `MissionProgramming` inside `.mission-detail`).
pub(crate) fn inline_detail<S: 'static>(
    ui: &Panel,
    calendar: &CalendarView,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let loc = locale();
    let fmt_loc = format_locale();
    let zone = primary_zone(calendar);
    let criteria = criteria_text(calendar, loc);
    let desired_state = t(if calendar.paused {
        "missions.scheduleList.state.paused"
    } else {
        "missions.scheduleList.state.running"
    });
    let next_due = next_due_millis(calendar)
        .map(|ms| format_epoch_ms(ms, fmt_loc, zone))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| t("missions.scheduleList.none").to_owned());
    let launches = calendar
        .last
        .as_ref()
        .and_then(|last| last.launches)
        .unwrap_or(0)
        .to_string();

    let mut detail = mtheme::programming_section(t("missions.scheduling.title"))
        .key("mission-calendar-detail")
        .child(
            mtheme::schedule_facts(&[
                (t("missions.scheduling.when"), criteria.as_str()),
                (t("missions.scheduleList.desired"), desired_state),
                (t(next_due_label_key(calendar)), next_due.as_str()),
                (t("missions.scheduleList.launched"), launches.as_str()),
            ])
            .key("mission-calendar-launch"),
        );

    if is_retained_policy(calendar) {
        detail = detail.child(feedback::status_note(t(
            "missions.scheduling.retained.title",
        )));
    }

    detail = append_live_controls(detail, ui, calendar, owner, layers);
    let formatted: Vec<(String, Option<&str>)> = calendar
        .history()
        .iter()
        .rev()
        .map(|entry| {
            let failure_detail = matches!(
                entry.outcome.as_str(),
                "failed" | "interrupted" | "ended-without-report" | "not-started"
            )
            .then(|| {
                entry
                    .detail
                    .as_deref()
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
            })
            .flatten();
            (
                format_history_entry_with_date_locale(entry, loc, fmt_loc, zone),
                failure_detail,
            )
        })
        .collect();
    let runs: Vec<mtheme::PastRunRow<'_>> = formatted
        .iter()
        .map(|(label, detail)| mtheme::PastRunRow {
            label: label.as_str(),
            detail: *detail,
        })
        .collect();
    detail.child(mtheme::past_runs_section(
        t("missionsPanel.pastRuns"),
        t("missionsPanel.schedule.noRuns"),
        &runs,
    ))
}

pub(crate) fn delete_confirmation<S: 'static>(
    panel: &Panel,
    on_confirm: fn(&mut S, bool, &mut Tx),
) -> Option<El> {
    let _ = panel.calendars.pending_delete()?;
    Some(layout::confirmation_danger(
        t("missions.scheduling.stopConfirm"),
        t("missions.control.cancel"),
        t("missions.scheduling.stop"),
        on_confirm,
    ))
}
