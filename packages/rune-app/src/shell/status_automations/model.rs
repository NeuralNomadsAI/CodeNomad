//! Pure domain rules, refresh-schedule decisions, and text formatting for session automations.

#[cfg(not(target_arch = "wasm32"))]
use crate::platform;
use crate::{backend::Backend, strings::t};
use codenomad_client::automations::{self, AutomationAction, AutomationStatus, SessionAutomation};
use std::{collections::HashMap, time::Duration};

pub(super) const NAME_DISPLAY_LIMIT: usize = 160;
pub(super) const TOOLTIP_OUTPUT_LIMIT: usize = 240;
pub(super) const DUE_REFRESH_GRACE_MS: f64 = 1_500.0;
pub(super) const DUE_REFRESH_RETRY_MS: f64 = 5_000.0;
pub(super) const DUE_REFRESH_MAX_ATTEMPTS: u8 = 3;
pub(super) const SHELL_EXIT_SETTLE_MS: f64 = 1_500.0;
pub(super) const RUNNING_REFRESH_MS: f64 = 2_000.0;

pub(super) type ShellOutputs = HashMap<String, Option<String>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TimerDecision {
    Idle,
    TriggerNow,
    WakeAfter(Duration),
}

pub(super) fn is_valid_session_scope(backend: &Backend) -> bool {
    backend.session.starts_with("ses")
        && backend.session.len() > 3
        && !backend.session.starts_with("ses_cn_schedule_")
        && !backend.workspace.is_empty()
}

pub(super) fn tracked_shells(
    items: &[SessionAutomation],
) -> impl Iterator<Item = &SessionAutomation> {
    items.iter().filter(|item| {
        matches!(item.action, AutomationAction::Shell { .. })
            && (item.status == AutomationStatus::Active
                || (item.status == AutomationStatus::Done
                    && item.last_output.is_none()
                    && item.last_outcome.is_none()))
    })
}

pub(super) fn snapshot_tracked_shells(items: &[SessionAutomation]) -> ShellOutputs {
    tracked_shells(items)
        .map(|item| (item.id.clone(), item.last_output.clone()))
        .collect()
}

/// Returns whether any tracked shell still lacks updated output relative to `before`.
/// Run can publish its new count before the shell output arrives.
pub(super) fn should_arm_shell_settle(items: &[SessionAutomation], before: &ShellOutputs) -> bool {
    tracked_shells(items).any(|item| {
        before
            .get(&item.id)
            .is_some_and(|old| item.last_output.is_none() || old == &item.last_output)
    })
}

pub(super) fn earliest_active_due(items: &[SessionAutomation]) -> Option<f64> {
    items
        .iter()
        .filter(|item| item.status == AutomationStatus::Active)
        .filter_map(|item| item.next_due_at.filter(|due| due.is_finite() && *due > 0.0))
        .reduce(f64::min)
}

pub(super) fn done_ids(items: &[SessionAutomation]) -> Vec<String> {
    items
        .iter()
        .filter(|item| item.status == AutomationStatus::Done)
        .map(|item| item.id.clone())
        .collect()
}

pub(super) fn can_run_now_item(can_run_now: bool, item: &SessionAutomation) -> bool {
    can_run_now
        && !item.running
        && item.status == AutomationStatus::Active
        && !item.trigger.is_event()
}

pub(super) fn partition_and_sort(
    items: &[SessionAutomation],
) -> (Vec<SessionAutomation>, Vec<SessionAutomation>) {
    let mut live: Vec<SessionAutomation> = items
        .iter()
        .filter(|item| item.status != AutomationStatus::Done)
        .cloned()
        .collect();
    let mut done: Vec<SessionAutomation> = items
        .iter()
        .filter(|item| item.status == AutomationStatus::Done)
        .cloned()
        .collect();
    automations::sort_live(&mut live);
    automations::sort_done(&mut done);
    (live, done)
}

pub(super) fn collapsed_summary(live: &[SessionAutomation], done_count: usize) -> Option<String> {
    let mut parts = Vec::new();
    let active = live
        .iter()
        .filter(|item| item.status == AutomationStatus::Active)
        .count();
    if active > 0 {
        parts.push(format!(
            "{} {}",
            active,
            t("instanceShell.automations.status.active")
        ));
    }
    if done_count > 0 {
        parts.push(
            t("instanceShell.automations.doneToggle").replace("{count}", &done_count.to_string()),
        );
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

pub(super) fn resolve_error_message(message: Option<String>, upstream: bool) -> String {
    let fallback = t("instanceShell.automations.error");
    if upstream {
        message.unwrap_or_else(|| fallback.to_owned())
    } else {
        fallback.to_owned()
    }
}

pub(super) fn shell_settle_decision(target_ms: &mut Option<f64>, wall_ms: f64) -> TimerDecision {
    let Some(target) = *target_ms else {
        return TimerDecision::Idle;
    };
    if wall_ms >= target {
        *target_ms = None;
        TimerDecision::TriggerNow
    } else {
        let wait_ms = (target - wall_ms).clamp(50.0, SHELL_EXIT_SETTLE_MS);
        TimerDecision::WakeAfter(Duration::from_millis(wait_ms.ceil() as u64))
    }
}

pub(super) fn running_refresh_decision(
    any_running: bool,
    target_ms: &mut Option<f64>,
    wall_ms: f64,
) -> TimerDecision {
    if !any_running {
        *target_ms = None;
        return TimerDecision::Idle;
    }
    let target = *target_ms.get_or_insert(wall_ms + RUNNING_REFRESH_MS);
    if wall_ms >= target {
        *target_ms = None;
        TimerDecision::TriggerNow
    } else {
        let wait_ms = (target - wall_ms).clamp(50.0, RUNNING_REFRESH_MS);
        TimerDecision::WakeAfter(Duration::from_millis(wait_ms.ceil() as u64))
    }
}

pub(super) fn due_refresh_decision(
    earliest_due: Option<f64>,
    watermark_ms: &mut Option<f64>,
    attempts: &mut u8,
    next_wall_ms: &mut Option<f64>,
    wall_ms: f64,
) -> TimerDecision {
    let Some(due) = earliest_due else {
        *watermark_ms = None;
        *attempts = 0;
        *next_wall_ms = None;
        return TimerDecision::Idle;
    };
    if *watermark_ms != Some(due) {
        *watermark_ms = Some(due);
        *attempts = 0;
        *next_wall_ms = Some(due + DUE_REFRESH_GRACE_MS);
    }
    if *attempts >= DUE_REFRESH_MAX_ATTEMPTS {
        return TimerDecision::Idle;
    }
    let Some(target_ms) = *next_wall_ms else {
        return TimerDecision::Idle;
    };
    if wall_ms >= target_ms {
        *attempts += 1;
        *next_wall_ms =
            (*attempts < DUE_REFRESH_MAX_ATTEMPTS).then_some(wall_ms + DUE_REFRESH_RETRY_MS);
        TimerDecision::TriggerNow
    } else {
        let wait_ms = (target_ms - wall_ms).clamp(50.0, 3_600_000.0);
        TimerDecision::WakeAfter(Duration::from_millis(wait_ms.ceil() as u64))
    }
}

pub(super) fn bounded_text(input: &str, limit: usize) -> String {
    let mut chars = input.chars();
    let head: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

pub(super) fn format_short_due(epoch_ms: f64, loc: &str) -> String {
    if !epoch_ms.is_finite() || epoch_ms <= 0.0 {
        return String::new();
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let secs = (epoch_ms / 1000.0).floor() as i64;
        let now_secs = (platform::storage::unix_millis() / 1000) as i64;
        if let Some((y, m, d, h, min)) = codenomad_host_process::local_clock(secs) {
            let same_day = codenomad_host_process::local_clock(now_secs)
                .is_some_and(|(ny, nm, nd, _, _)| ny == y && nm == m && nd == d);
            if same_day {
                let civil_loc = crate::strings::civil_date_locale(loc);
                let mut stamp = if civil_loc == "en" {
                    format!(
                        "{}:{min:02} {}",
                        (h + 11) % 12 + 1,
                        if h < 12 { "AM" } else { "PM" }
                    )
                } else if matches!(civil_loc, "es" | "he" | "ja") {
                    format!("{h}:{min:02}")
                } else {
                    format!("{h:02}:{min:02}")
                };
                if civil_loc == "ne" {
                    stamp = stamp
                        .chars()
                        .map(|ch| {
                            ch.to_digit(10)
                                .and_then(|d| char::from_u32('०' as u32 + d))
                                .unwrap_or(ch)
                        })
                        .collect();
                }
                return stamp;
            }
        }
    }
    super::super::status_usage::date::short_local(epoch_ms, loc).unwrap_or_default()
}

pub(super) fn format_meta(item: &SessionAutomation, loc: &str) -> String {
    let schedule = if item.status == AutomationStatus::Active
        && let Some(due) = item.next_due_at
    {
        let short = format_short_due(due, loc);
        if short.is_empty() {
            item.trigger.summary()
        } else {
            short
        }
    } else {
        item.trigger.summary()
    };
    if item.run_count > 0 {
        let runs = t("instanceShell.automations.runsShort")
            .replace("{count}", &item.run_count.to_string());
        format!("{schedule} · {runs}")
    } else {
        schedule
    }
}

pub(super) fn format_tooltip(item: &SessionAutomation, loc: &str) -> String {
    let mut lines = vec![bounded_text(&item.name, NAME_DISPLAY_LIMIT)];
    let mut trig = item.trigger.summary();
    if !item.trigger.is_event() && !item.tz.is_empty() {
        trig.push_str(&format!(" ({})", item.tz));
    }
    lines.push(trig);
    if let Some(due) = item.next_due_at
        && let Some(date) = super::super::status_usage::date::short_local(due, loc)
    {
        lines.push(t("instanceShell.automations.tooltip.nextRun").replace("{date}", &date));
    }
    if let Some(last) = item.last_run_at
        && let Some(date) = super::super::status_usage::date::short_local(last, loc)
    {
        let mut line = t("instanceShell.automations.tooltip.lastRun").replace("{date}", &date);
        if let Some(outcome) = item.last_outcome {
            line.push_str(" · ");
            line.push_str(t(outcome.i18n_key()));
        }
        lines.push(line);
    } else if let Some(outcome) = item.last_outcome {
        lines.push(t(outcome.i18n_key()).to_owned());
    }
    if let Some(output) = item.last_output.as_deref().filter(|s| !s.is_empty()) {
        lines.push(bounded_text(output, TOOLTIP_OUTPUT_LIMIT));
    }
    lines.join("\n")
}

pub(super) fn detail_rows(item: &SessionAutomation, loc: &str) -> Vec<String> {
    let mut rows = vec![
        format!(
            "{}: {}",
            t("instanceShell.automations.detail.status"),
            t(item.status.i18n_key())
        ),
        format!(
            "{}: {}",
            t("instanceShell.automations.detail.trigger"),
            item.trigger.summary()
        ),
        format!(
            "{}: {}",
            t("instanceShell.automations.detail.runs"),
            item.run_count
        ),
    ];
    if let Some(due) = item.next_due_at
        && let Some(date) = super::super::status_usage::date::short_local(due, loc)
    {
        rows.push(format!(
            "{}: {date}",
            t("instanceShell.automations.detail.nextRun")
        ));
    }
    if let Some(last) = item.last_run_at
        && let Some(date) = super::super::status_usage::date::short_local(last, loc)
    {
        rows.push(format!(
            "{}: {date}",
            t("instanceShell.automations.detail.lastRun")
        ));
    }
    if let Some(outcome) = item.last_outcome {
        rows.push(format!(
            "{}: {}",
            t("instanceShell.automations.detail.lastOutcome"),
            t(outcome.i18n_key())
        ));
    }
    let action_detail = match &item.action {
        AutomationAction::Prompt { prompt, .. } => format!(
            "{}: {}",
            t("instanceShell.automations.detail.action.prompt"),
            bounded_text(prompt, 240)
        ),
        AutomationAction::Shell { command } => format!(
            "{}: {}",
            t("instanceShell.automations.detail.action.shell"),
            bounded_text(command, 240)
        ),
        AutomationAction::Code { code } => format!(
            "{}: {}",
            t("instanceShell.automations.detail.action.code"),
            bounded_text(code, 240)
        ),
    };
    rows.push(action_detail);
    if let Some(output) = item.last_output.as_deref().filter(|s| !s.is_empty()) {
        rows.push(format!(
            "{}: {}",
            t("instanceShell.automations.detail.lastOutput"),
            bounded_text(output, 240)
        ));
    }
    rows
}
