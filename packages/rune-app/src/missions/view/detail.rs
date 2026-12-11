use super::Scoped;
use crate::{
    missions::{
        calendars::summary as cal_summary, directory::Panel, questions::OpenQuestion, relative_time,
    },
    strings::{locale, t},
};
use codenomad_client::missions::{ActorState, CalendarView, RunState, Status, Summary, Template};
use rune::{El, Tx};
use rune_theme_codenomad::{
    catalogue,
    git_panel::{self as theme, ButtonLook::Flat},
    missions::{self as mtheme, CalloutTone, StatusTone},
};
use std::rc::Rc;

pub(super) fn collapsed_detail<S: 'static>(
    ui: &Panel,
    owner: Scoped<S>,
    actions: Option<El>,
    layers: &mut Vec<El>,
) -> Option<El> {
    let calendar_content = ui.selected.as_deref().and_then(|selected_id| {
        let calendar = ui
            .calendars
            .entries
            .iter()
            .find(|cal| cal.current_mission_id() == Some(selected_id))?;
        crate::missions::calendars::collapsed_detail(ui, calendar, owner, layers)
    });
    if calendar_content.is_none() && actions.is_none() {
        return None;
    }
    let mut result = mtheme::column()
        .key("mission-detail")
        .role("region")
        .label(t("missions.control.overview"));
    if let Some(calendar_content) = calendar_content {
        result = result.child(calendar_content);
    }
    if let Some(actions) = actions {
        result = result.child(actions);
    }
    Some(result)
}

pub(super) fn detail<S: 'static>(
    ui: &Panel,
    owner: Scoped<S>,
    actions: Option<El>,
    open_question: Option<OpenQuestion<S>>,
    on_reader_open: fn(&mut S, &mut Tx),
    layers: &mut Vec<El>,
) -> El {
    let detail = &ui.detail;
    let mut result = mtheme::column()
        .key("mission-detail")
        .role("region")
        .label(t("missions.control.overview"));
    if let Some(selected_id) = ui.selected.as_deref()
        && let Some(parent_id) = ui
            .summaries
            .iter()
            .find(|row| row.id == selected_id)
            .and_then(|row| row.parent_id.as_deref())
            .filter(|&pid| pid != selected_id)
    {
        let label = match ui.summaries.iter().find(|row| row.id == parent_id) {
            Some(parent) => format!(
                "{} · {}",
                t("missions.nav.parentMission"),
                display_row_title(parent)
            ),
            None => format!("{} · {}", t("missions.nav.parentMission"), parent_id),
        };
        let target_id = parent_id.to_owned();
        let nav_owner = owner.clone();
        result = result.child(
            mtheme::action_bar().child(
                theme::button(&label, Flat, false, move |s, tx| {
                    if let Some(panel) = nav_owner.get(s).0 {
                        let on_page = panel.summaries.iter().any(|row| row.id == target_id);
                        panel.select_mission(&target_id);
                        panel.follow_selected_conversation();
                        panel.ensure_ancestors_expanded(&target_id);
                        if !on_page {
                            panel.refresh();
                        }
                        tx.instant();
                    }
                })
                .key("mission-parent-nav")
                .description(t("missions.nav.parentMission")),
            ),
        );
    }
    if let Some(selected_id) = ui.selected.as_deref()
        && let Some(calendar) = ui
            .calendars
            .entries
            .iter()
            .find(|cal| cal.current_mission_id() == Some(selected_id))
    {
        result = result.child(crate::missions::calendars::inline_detail(
            ui,
            calendar,
            owner.clone(),
            layers,
        ));
    }
    if let Some(snapshot) = &detail.snapshot {
        let header = &snapshot.header.root;
        if !header.excerpt.is_empty() {
            result = result.description(&header.excerpt);
        }
        // Solid omits the scenario/playbook chip under every mission row, keeping
        // only live lifecycle callouts/unsettled controls when present.
        if let Some(actions) = actions {
            result = result.child(actions);
        }
        if let Some(attention) = &snapshot.header.tasks.page.attention {
            let (remaining, exact) = snapshot.attention_remaining();
            let counts = &attention.counts;
            if remaining > 0 {
                let count = remaining.to_string();
                let label = if exact {
                    catalogue::format(
                        locale(),
                        if remaining == 1 {
                            "missionsPanel.tasks.attention.one"
                        } else {
                            "missionsPanel.tasks.attention.other"
                        },
                        &[("count", &count)],
                    )
                } else {
                    t("missionsPanel.tasks.attention.show").into()
                };
                let help = catalogue::format(
                    locale(),
                    "missionsPanel.tasks.attention.counts",
                    &[
                        ("blocked", &counts.blocked.to_string()),
                        ("failed", &counts.failed.to_string()),
                        ("recovery", &counts.recovery.to_string()),
                        ("notifications", &counts.notifications.to_string()),
                    ],
                );
                let attention_owner = owner.clone();
                result = result.child(
                    mtheme::action_bar().child(
                        theme::button(
                            &label,
                            Flat,
                            detail.busy() || detail.failed,
                            move |s, tx| {
                                if let Some(panel) = attention_owner.get(s).0 {
                                    panel.detail.attention();
                                    tx.instant();
                                }
                            },
                        )
                        .key("mission-attention-more")
                        .help(&help)
                        .description(help),
                    ),
                );
            }
        }
        let selected_task_id = ui
            .selected_task
            .as_ref()
            .filter(|st| st.mission_id == header.id)
            .map(|st| st.task_id.clone());
        let task_owner = owner.clone();
        let mission_id = header.id.clone();
        let mark_owner = owner.clone();
        let mark_mission = mission_id.clone();
        let marks = crate::missions::task_rows::TaskMarks {
            mission: mission_id.clone(),
            seen: ui.task_seen.clone(),
            acknowledge: Rc::new(move |s, task_id, task_key, tx| {
                if let Some(panel) = mark_owner.get(s).0 {
                    panel.acknowledge_task(&mark_mission, &task_id, &task_key);
                    tx.instant();
                }
            }),
        };
        let on_select: crate::missions::task_rows::TaskSelect<S> = Rc::new(
            move |s: &mut S, task_id: String, task_key: String, tx: &mut Tx| {
                if let Some(panel) = task_owner.get(s).0 {
                    let followed = panel.select_task(&mission_id, &task_id, &task_key);
                    let question = if panel.follow_conversation {
                        panel.follow_selected_conversation();
                        None
                    } else if panel.selected.as_deref() == Some(mission_id.as_str()) {
                        panel.selected_question()
                    } else {
                        None
                    };
                    if followed {
                        on_reader_open(s, tx);
                    }
                    if let (Some(open), Some(question)) = (&open_question, question) {
                        open(s, question, tx);
                    }
                    tx.instant();
                }
            },
        );
        let mounted_children: std::collections::HashSet<String> =
            if ui.is_mission_expanded(&header.id) || !ui.filter.text.trim().is_empty() {
                ui.shown_rows()
                    .filter(|row| {
                        row.id != header.id && row.parent_id.as_deref() == Some(header.id.as_str())
                    })
                    .map(|row| row.id.clone())
                    .collect()
            } else {
                std::collections::HashSet::new()
            };
        result = result.child(snapshot.tasks.view_tasks_in_tree::<S>(
            selected_task_id,
            Some(on_select),
            Some((
                snapshot.header.root.coordinator_session_id().to_owned(),
                ui.observation.actor_states(),
            )),
            Some(marks),
            Rc::new(ui.questions().by_task.into_keys().collect()),
            &mounted_children,
        ));
    }
    if detail.busy() || detail.snapshot.is_none() && !detail.failed {
        result = result.child(theme::note(t("missions.control.loading"), "status"));
    } else if detail.failed {
        result = result
            .child(mtheme::callout(
                t("missionsPanel.pages.failed"),
                CalloutTone::Danger,
                "alert",
            ))
            .child(
                mtheme::action_bar().child(
                    theme::button(
                        t("missionsPanel.reader.retry"),
                        Flat,
                        false,
                        move |s, tx| {
                            if let Some(panel) = owner.get(s).0 {
                                panel.detail.retry();
                                tx.instant();
                            }
                        },
                    )
                    .key("mission-detail-retry"),
                ),
            );
    } else if detail
        .snapshot
        .as_ref()
        .is_some_and(|s| s.end < s.header.tasks.page.total)
    {
        result = result.child(
            mtheme::action_bar().child(
                theme::button(t("missionsPanel.pages.more"), Flat, false, move |s, tx| {
                    if let Some(panel) = owner.get(s).0 {
                        panel.detail.more();
                        tx.instant();
                    }
                })
                .key("mission-tasks-more"),
            ),
        );
    }
    result
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum MissionMark {
    Permission,
    Interrupted,
    Working,
    Paused,
    Done,
    Prepared,
    Waiting,
    Idle,
}

pub(super) fn mission_row_state<'a>(
    ui: &'a Panel,
    item: &Summary,
) -> (
    MissionMark,
    &'static str,
    StatusTone,
    &'static mtheme::Glyph,
    Option<&'a CalendarView>,
) {
    let activity = ui.row_activity(item);
    let question = if ui.selected.as_deref() == Some(item.id.as_str()) {
        ui.questions().mission.is_some()
            || !ui.observation.questions_complete() && ui.closed_row_question(&item.id).is_some()
    } else {
        ui.closed_row_question(&item.id).is_some()
    };
    let launch_mark = if question {
        MissionMark::Permission
    } else {
        let run = item.run_state.unwrap_or(RunState::Running);
        match item.status {
            Status::Failed => {
                if run == RunState::Running {
                    MissionMark::Interrupted
                } else {
                    MissionMark::Idle
                }
            }
            Status::Completed => {
                if ui.seen_completed.contains(&item.id) {
                    MissionMark::Idle
                } else {
                    MissionMark::Done
                }
            }
            Status::Stopped => MissionMark::Idle,
            Status::Active => match run {
                RunState::Paused => MissionMark::Paused,
                RunState::Prepared => MissionMark::Prepared,
                RunState::Stopped => MissionMark::Idle,
                RunState::Running => {
                    if activity.is_some_and(|a| a.has_working) {
                        MissionMark::Working
                    } else if activity.and_then(|a| a.coordinator_state)
                        == Some(ActorState::IdleWithoutReport)
                    {
                        MissionMark::Interrupted
                    } else {
                        MissionMark::Idle
                    }
                }
            },
        }
    };
    let programming = ui
        .calendars
        .entries
        .iter()
        .find(|cal| cal.current_mission_id() == Some(item.id.as_str()));
    let between = item.status != Status::Active || item.run_state == Some(RunState::Prepared);
    let mark = if let Some(cal) = programming {
        if !between || !matches!(launch_mark, MissionMark::Idle | MissionMark::Prepared) {
            launch_mark
        } else if cal.paused {
            MissionMark::Paused
        } else if cal_summary::next_due_millis(cal).is_some() {
            MissionMark::Waiting
        } else {
            launch_mark
        }
    } else {
        launch_mark
    };
    let state_text = if mark != launch_mark {
        t(if mark == MissionMark::Waiting {
            "missionsPanel.state.waiting"
        } else {
            "missions.scheduleList.state.paused"
        })
    } else if item.status == Status::Active
        && matches!(item.run_state, Some(RunState::Prepared | RunState::Paused))
    {
        t(match item.run_state {
            Some(RunState::Prepared) => "missions.control.run.prepared",
            _ => "missions.control.run.paused",
        })
    } else if item.status == Status::Active && mark == MissionMark::Interrupted {
        t("missionsPanel.state.interrupted")
    } else if item.status == Status::Active {
        t("missionsPanel.state.inProgress")
    } else {
        status(item.status, item.run_state)
    };
    let tone = match mark {
        MissionMark::Permission => StatusTone::Blocked,
        MissionMark::Interrupted | MissionMark::Paused => StatusTone::Paused,
        MissionMark::Working => StatusTone::Running,
        MissionMark::Done => StatusTone::Completed,
        MissionMark::Prepared | MissionMark::Waiting => StatusTone::Prepared,
        MissionMark::Idle => StatusTone::Idle,
    };
    let glyph = match mark {
        MissionMark::Paused => &mtheme::PAUSE,
        MissionMark::Waiting => &mtheme::HOURGLASS,
        MissionMark::Interrupted => &mtheme::ALERT_TRIANGLE,
        _ if programming.is_some() => &mtheme::REPEAT,
        _ => &mtheme::FLAG,
    };
    (mark, state_text, tone, glyph, programming)
}

/// Matches Solid `missionDisplayTitle` / `missionShortTitle`: an explicit title wins; otherwise
/// extract only the first line/sentence of the objective without trailing sentence punctuation.
pub(in crate::missions) fn display_row_title(item: &Summary) -> std::borrow::Cow<'_, str> {
    if let Some(explicit) = item.title.as_deref() {
        let collapsed = collapse_whitespace(explicit);
        if !collapsed.is_empty() {
            return collapsed;
        }
    }
    short_objective_title(&item.objective)
}

fn collapse_whitespace(raw: &str) -> std::borrow::Cow<'_, str> {
    let trimmed = raw.trim();
    if !trimmed.contains(['\n', '\r', '\t']) && !trimmed.contains("  ") {
        return std::borrow::Cow::Borrowed(trimmed);
    }
    std::borrow::Cow::Owned(trimmed.split_whitespace().collect::<Vec<_>>().join(" "))
}

pub(in crate::missions) fn short_objective_title(raw: &str) -> std::borrow::Cow<'_, str> {
    let trimmed = raw.trim();
    let mut end = trimmed.len();
    let mut chars = trimmed.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if ch == '\n' || ch == '\r' {
            end = idx;
            break;
        }
        if matches!(ch, '.' | '!' | '?' | '。' | '！' | '？') {
            match chars.peek() {
                None => {
                    end = idx;
                    break;
                }
                Some((_, next)) if next.is_whitespace() => {
                    end = idx;
                    break;
                }
                _ => {}
            }
        }
    }
    let head = trimmed[..end]
        .trim_end_matches(['.', '!', '?', '。', '！', '？'])
        .trim();
    collapse_whitespace(head)
}

pub(super) fn row_description(
    row_status: &str,
    item: &Summary,
    programming: Option<&CalendarView>,
) -> String {
    let loc = locale();
    let mut parts = vec![row_status.to_owned()];
    if let Some(cal) = programming {
        if let Some(policy) = cal.launch_policy() {
            let criteria = cal_summary::describe_criteria(policy, loc).join("; ");
            if !criteria.is_empty() {
                parts.push(criteria);
            }
        }
        if cal.paused {
            let paused = t("missions.scheduleList.state.paused");
            if row_status != paused {
                parts.push(paused.to_owned());
            }
        } else {
            let zone = cal_summary::primary_zone(cal);
            let next_label = t(cal_summary::next_due_label_key(cal));
            let next_val = cal_summary::next_due_millis(cal)
                .map(|ms| cal_summary::format_epoch_ms(ms, loc, zone))
                .unwrap_or_else(|| t("missions.scheduleList.none").to_owned());
            parts.push(format!("{next_label} · {next_val}"));
        }
    }
    if item.updated_at > 0.0
        && item.updated_at.is_finite()
        && item.updated_at <= relative_time::MAX_EPOCH_MS as f64
    {
        let now_ms = crate::launcher::recent::now_epoch_ms();
        // Empty zone uses the host's local timezone at `updated_at` itself (historical DST),
        // matching Solid's `Intl.DateTimeFormat(locale, { dateStyle: "medium" })` without timeZone.
        let stamp = relative_time::mission_relative_time(item.updated_at as u64, now_ms, loc, "");
        if !stamp.is_empty() {
            parts.push(stamp);
        }
    }
    parts.join(" · ")
}

pub(in crate::missions) fn mission_status_and_tone(
    ui: &Panel,
    id: &str,
    fallback_status: Status,
    fallback_run_state: Option<RunState>,
) -> (&'static str, StatusTone) {
    if let Some(item) = ui.summaries.iter().find(|row| row.id == id) {
        let (_, text, tone, _, _) = mission_row_state(ui, item);
        return (text, tone);
    }
    (
        status(fallback_status, fallback_run_state),
        status_tone(fallback_status, fallback_run_state),
    )
}

pub(in crate::missions) fn status(status: Status, run_state: Option<RunState>) -> &'static str {
    t(match (status, run_state) {
        (Status::Completed, _) => "missions.control.status.completed",
        (Status::Failed, _) => "missions.control.status.failed",
        (Status::Stopped, _) => "missions.control.status.stopped",
        (Status::Active, Some(RunState::Prepared)) => "missions.control.run.prepared",
        (Status::Active, Some(RunState::Paused)) => "missions.control.run.paused",
        (Status::Active, Some(RunState::Stopped)) => "missions.control.status.stopped",
        (Status::Active, _) => "missionsPanel.state.inProgress",
    })
}

pub(in crate::missions) fn status_tone(status: Status, run_state: Option<RunState>) -> StatusTone {
    match (status, run_state) {
        (Status::Completed, _) => StatusTone::Completed,
        (Status::Failed, _) => StatusTone::Failed,
        (Status::Stopped, _) | (Status::Active, Some(RunState::Stopped)) => StatusTone::Stopped,
        (Status::Active, Some(RunState::Prepared)) => StatusTone::Prepared,
        (Status::Active, Some(RunState::Paused)) => StatusTone::Paused,
        (Status::Active, _) => StatusTone::Running,
    }
}

pub(in crate::missions) fn template_label(template: Template) -> &'static str {
    t(cal_summary::template_label_key(template))
}
