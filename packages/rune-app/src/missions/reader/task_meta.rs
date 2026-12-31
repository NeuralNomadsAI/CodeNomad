//! Shared attempt metadata, profile formatting, and exact assignment disclosure for task views.
use super::{
    super::directory::Panel, sections::remote_section, task_view::disclosure_trigger, view::Scoped,
};
use crate::strings::{role_label, t};
use codenomad_client::missions::{
    AssignmentState, AttemptState, ContentSelector, ExecutionProfile, Report, Task,
};
use rune::{El, col};
use rune_theme_codenomad::{
    Space,
    layout::Layout,
    missions::{self as mtheme, StatusTone},
};

fn attempt_state_key(state: AttemptState) -> &'static str {
    match state {
        AttemptState::Running => "missions.workflow.attemptState.running",
        AttemptState::Unconfirmed => "missions.workflow.attemptState.unconfirmed",
        AttemptState::Succeeded => "missions.workflow.attemptState.succeeded",
        AttemptState::Failed => "missions.workflow.attemptState.failed",
        AttemptState::Cancelled => "missions.workflow.attemptState.cancelled",
    }
}

fn assignment_state_key(state: AssignmentState) -> &'static str {
    match state {
        AssignmentState::Upcoming => "missions.workflow.assignment.upcoming",
        AssignmentState::Prepared => "missions.workflow.assignment.prepared",
        AssignmentState::Delivered => "missions.workflow.assignment.delivered",
        AssignmentState::Unrecorded => "missions.workflow.assignment.unrecorded",
    }
}

fn format_model_short(profile: &ExecutionProfile) -> Option<String> {
    let model = profile.model.as_ref()?;
    match model.variant.as_deref().filter(|v| !v.is_empty()) {
        Some(variant) => Some(format!("{}/{}#{variant}", model.provider_id, model.id)),
        None => Some(format!("{}/{}", model.provider_id, model.id)),
    }
}

fn format_profile(profile: &ExecutionProfile) -> String {
    let mut parts = Vec::new();
    if let Some(agent) = profile.agent.as_deref().filter(|a| !a.is_empty()) {
        parts.push(agent.to_owned());
    }
    if let Some(model) = format_model_short(profile) {
        parts.push(model);
    }
    parts.join(" · ")
}

/// Concise role and effective model label for workflow cards and drawer subtitles.
pub(super) fn format_role_model(task: &Task) -> String {
    let role = role_label(task.role());
    let model = task
        .profile()
        .and_then(|profile| profile.model.as_ref())
        .map(|model| model.id.as_str())
        .filter(|id| !id.is_empty());
    match (role.is_empty(), model) {
        (true, Some(m)) => m.to_owned(),
        (true, None) => String::new(),
        (false, Some(m)) => format!("{role} · {m}"),
        (false, None) => role.into_owned(),
    }
}

/// Distinct semantic tone for business verdicts, kept independent from technical status.
pub(super) fn verdict_tone(verdict: &str, fallback: StatusTone) -> StatusTone {
    let v = verdict.trim();
    if v.eq_ignore_ascii_case("changes-required")
        || v.eq_ignore_ascii_case("changes_required")
        || v.eq_ignore_ascii_case("blocked")
        || v.eq_ignore_ascii_case("failed")
        || v.eq_ignore_ascii_case("fail")
        || v.eq_ignore_ascii_case("rejected")
    {
        StatusTone::Blocked
    } else if v.eq_ignore_ascii_case("approved")
        || v.eq_ignore_ascii_case("pass")
        || v.eq_ignore_ascii_case("passed")
        || v.eq_ignore_ascii_case("ok")
        || v.eq_ignore_ascii_case("succeeded")
    {
        StatusTone::Completed
    } else {
        fallback
    }
}

/// Structured attempt facts (number/state, verdict, effect, frozen vs current profile).
pub(super) fn render_attempt_facts(task: &Task, current: Option<&Report>) -> Option<El> {
    let mut rows: Vec<(&str, String)> = Vec::new();
    let number = task
        .attempt_number()
        .or_else(|| current.and_then(Report::attempt_number));
    let state = task
        .attempt_state()
        .or_else(|| current.and_then(Report::attempt_state));
    let attempt_value = match (number, state) {
        (Some(n), Some(st)) => Some(format!("#{n} · {}", t(attempt_state_key(st)))),
        (Some(n), None) => Some(format!("#{n}")),
        (None, Some(st)) => Some(t(attempt_state_key(st)).to_owned()),
        (None, None) => None,
    };
    if let Some(value) = attempt_value {
        rows.push((t("missions.workflow.attempt"), value));
    }
    if let Some(verdict) = task
        .verdict()
        .or_else(|| current.and_then(Report::verdict))
        .filter(|s| !s.is_empty())
    {
        rows.push((t("missions.compare.verdict"), verdict.to_owned()));
    }
    if let Some(effect) = task
        .recorded_effect()
        .or_else(|| current.and_then(Report::recorded_effect))
        .filter(|s| !s.is_empty())
    {
        rows.push((t("missions.workflow.effect"), effect.to_owned()));
    }
    if let Some(profile) = task.profile().or_else(|| current.and_then(Report::profile)) {
        let formatted = format_profile(profile);
        if !formatted.is_empty() {
            let frozen = task.profile_frozen() || current.is_some_and(Report::profile_frozen);
            let tag = t(if frozen {
                "missions.workflow.profile.frozen"
            } else {
                "missions.workflow.profile.live"
            });
            rows.push((
                t("missions.workflow.profile"),
                format!("{formatted} ({tag})"),
            ));
        }
    }
    if rows.is_empty() {
        return None;
    }
    let refs: Vec<(&str, &str)> = rows.iter().map(|(k, v)| (*k, v.as_str())).collect();
    Some(mtheme::schedule_facts(&refs))
}

/// Collapsible disclosure exposing the exact frozen or live assignment message without
/// fabricating missing historical prompts.
pub(super) fn render_assignment_disclosure<S: 'static>(
    panel: &Panel,
    project_id: &str,
    mission_id: &str,
    task: &Task,
    scoped: &Scoped<S>,
) -> Option<El> {
    if task.is_sub_mission() {
        return None;
    }
    let state = task.assignment_state();
    let has_body = task.body("assignment").is_some_and(|b| b.characters > 0);
    if state.is_none() && !has_body {
        return None;
    }
    let label = match state {
        Some(st) => format!(
            "{} · {}",
            t("missions.playbook.assignment"),
            t(assignment_state_key(st))
        ),
        None => t("missions.playbook.assignment").to_owned(),
    };
    let disc_id = "task-assignment";
    let open = panel.reader.is_disclosure_open(disc_id);
    let mut block = col()
        .full_width()
        .separate(Space::Xs)
        .child(disclosure_trigger(disc_id, &label, open, scoped));
    if open {
        if state == Some(AssignmentState::Unrecorded) || !has_body {
            block = block.child(mtheme::reader_status_line(t(
                "missions.workflow.assignment.unrecorded",
            )));
        } else {
            block = block.child(remote_section(
                panel,
                scoped,
                "assignment",
                "missions.playbook.assignment",
                project_id,
                mission_id,
                ContentSelector::task(task.key.clone(), "assignment"),
                false,
            ));
        }
    }
    Some(block)
}
