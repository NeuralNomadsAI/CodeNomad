//! Pure projection, bounds, sorting, real progress calculation and ETA formatting
//! for read-only session background jobs (`subagent`, `image`, `video`, `codemode`).

use crate::backend::Backend;
use codenomad_client::{
    history::valid_id,
    session_jobs::{SessionJob, SessionJobKind, SessionJobProgress, SessionJobStatus},
};
use rune_theme_codenomad::{catalogue, status_panel::JobRowTone};
use std::cmp::Ordering;

pub(super) const JOBS_PAGE_SIZE: usize = 32;
pub(super) const TITLE_DISPLAY_LIMIT: usize = 96;
pub(super) const PHASE_DISPLAY_LIMIT: usize = 48;
pub(super) const MESSAGE_DISPLAY_LIMIT: usize = 140;
pub(super) const TOOLTIP_TEXT_LIMIT: usize = 256;
const MAX_EXACT_INT_F64: f64 = 9_007_199_254_740_992.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ProgressView {
    pub(super) ratio: Option<f32>,
    pub(super) text: Option<String>,
}

pub(super) fn is_valid_session_ids(workspace: &str, session: &str) -> bool {
    valid_id(workspace) && valid_id(session) && !session.starts_with("ses_cn_schedule_")
}

pub(super) fn is_valid_session_scope(backend: &Backend) -> bool {
    is_valid_session_ids(&backend.workspace, &backend.session)
        && !backend.client.attestation_revoked()
        && !backend.client.server_identity_mismatch()
}

fn status_rank(status: SessionJobStatus) -> u8 {
    match status {
        SessionJobStatus::Running => 0,
        SessionJobStatus::Error => 1,
        SessionJobStatus::Cancelled => 2,
        SessionJobStatus::Completed => 3,
    }
}

/// Orders running jobs first, then newest `started_ms` first, with `id` as a stable tie-breaker.
pub(super) fn sort_jobs(jobs: &mut [SessionJob]) {
    jobs.sort_by(|a, b| {
        status_rank(a.status)
            .cmp(&status_rank(b.status))
            .then_with(|| b.started_ms.cmp(&a.started_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
}

pub(super) fn total_pages(len: usize) -> usize {
    len.div_ceil(JOBS_PAGE_SIZE)
}

/// Returns the bounded slice for `page` (0-indexed), the clamped page index, and total page count.
pub(super) fn page_slice<T>(items: &[T], page: usize) -> (&[T], usize, usize) {
    let pages = total_pages(items.len());
    if pages == 0 {
        return (&[], 0, 0);
    }
    let clamped = page.min(pages - 1);
    let start = clamped * JOBS_PAGE_SIZE;
    let end = (start + JOBS_PAGE_SIZE).min(items.len());
    (&items[start..end], clamped, pages)
}

/// Collapses runs of whitespace into single spaces and bounds character count with an ellipsis.
pub(super) fn normalize_bounded(raw: &str, max_chars: usize) -> String {
    let mut normalized = String::new();
    for part in raw.split_whitespace() {
        if !normalized.is_empty() {
            normalized.push(' ');
        }
        normalized.push_str(part);
    }
    if max_chars == 0 || normalized.chars().count() <= max_chars {
        return normalized;
    }
    let keep = max_chars.saturating_sub(1);
    let mut clipped: String = normalized.chars().take(keep).collect();
    clipped.push('…');
    clipped
}

pub(super) fn kind_key(kind: SessionJobKind) -> &'static str {
    match kind {
        SessionJobKind::Subagent => "jobStatus.kind.subagent",
        SessionJobKind::Image => "jobStatus.kind.image",
        SessionJobKind::Video => "jobStatus.kind.video",
        SessionJobKind::CodeMode => "jobStatus.kind.codemode",
    }
}

pub(super) fn status_key(status: SessionJobStatus) -> &'static str {
    match status {
        SessionJobStatus::Running => "jobStatus.status.running",
        SessionJobStatus::Completed => "jobStatus.status.completed",
        SessionJobStatus::Error => "jobStatus.status.error",
        SessionJobStatus::Cancelled => "jobStatus.status.cancelled",
    }
}

pub(super) fn status_tone(status: SessionJobStatus) -> JobRowTone {
    match status {
        SessionJobStatus::Running => JobRowTone::Running,
        SessionJobStatus::Completed => JobRowTone::Completed,
        SessionJobStatus::Error => JobRowTone::Error,
        SessionJobStatus::Cancelled => JobRowTone::Cancelled,
    }
}

/// Computes a real determinate progress bar and label only when native progress data supports it.
/// Never fabricates `0%` when `progress` is absent, negative, non-finite, or lacks a valid scale.
pub(super) fn real_progress(progress: Option<&SessionJobProgress>) -> ProgressView {
    let Some(p) = progress else {
        return ProgressView::default();
    };
    let Some(current) = p.progress.filter(|v| v.is_finite() && *v >= 0.0) else {
        return ProgressView::default();
    };
    if let Some(total) = p.total {
        if !total.is_finite() || total <= 0.0 {
            return ProgressView::default();
        }
        let ratio = (current / total).clamp(0.0, 1.0);
        let pct = (ratio * 100.0).round() as u32;
        let text = if total > 1.0
            && (total - 100.0).abs() > 1e-9
            && current.fract() == 0.0
            && total.fract() == 0.0
            && current <= MAX_EXACT_INT_F64
            && total <= MAX_EXACT_INT_F64
        {
            format!("{}/{} · {}%", current as u64, total as u64, pct)
        } else {
            format!("{pct}%")
        };
        return ProgressView {
            ratio: Some(ratio as f32),
            text: Some(text),
        };
    }
    if (0.0..=1.0).contains(&current) {
        let pct = (current * 100.0).round() as u32;
        return ProgressView {
            ratio: Some(current as f32),
            text: Some(format!("{pct}%")),
        };
    }
    ProgressView::default()
}

/// Formats remaining ETA only while the job is running and reports a finite non-negative ETA.
pub(super) fn format_eta(
    status: SessionJobStatus,
    progress: Option<&SessionJobProgress>,
    loc: &str,
) -> Option<String> {
    if status != SessionJobStatus::Running {
        return None;
    }
    let seconds = progress?.eta_seconds?;
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    if seconds.partial_cmp(&1.0) == Some(Ordering::Less) {
        return Some(catalogue::format(loc, "jobStatus.eta.lessThanSecond", &[]));
    }
    let rounded = seconds.round() as u64;
    if rounded < 60 {
        let s = rounded.to_string();
        Some(catalogue::format(
            loc,
            "jobStatus.eta.seconds",
            &[("seconds", s.as_str())],
        ))
    } else if rounded < 3600 {
        let minutes = rounded / 60;
        let rem_seconds = rounded % 60;
        let m = minutes.to_string();
        if rem_seconds == 0 {
            Some(catalogue::format(
                loc,
                "jobStatus.eta.minutes",
                &[("minutes", m.as_str())],
            ))
        } else {
            let s = rem_seconds.to_string();
            Some(catalogue::format(
                loc,
                "jobStatus.eta.minutesSeconds",
                &[("minutes", m.as_str()), ("seconds", s.as_str())],
            ))
        }
    } else {
        let hours = rounded / 3600;
        let minutes = (rounded % 3600) / 60;
        let h = hours.to_string();
        let m = minutes.to_string();
        Some(catalogue::format(
            loc,
            "jobStatus.eta.hoursMinutes",
            &[("hours", h.as_str()), ("minutes", m.as_str())],
        ))
    }
}

pub(super) fn format_detail(progress: Option<&SessionJobProgress>) -> Option<String> {
    let p = progress?;
    let phase = p
        .phase
        .as_deref()
        .map(|s| normalize_bounded(s, PHASE_DISPLAY_LIMIT))
        .filter(|s| !s.is_empty());
    let message = p
        .message
        .as_deref()
        .map(|s| normalize_bounded(s, MESSAGE_DISPLAY_LIMIT))
        .filter(|s| !s.is_empty());
    match (phase, message) {
        (Some(ph), Some(msg)) => {
            if msg.eq_ignore_ascii_case(&ph) {
                Some(msg)
            } else {
                Some(format!("{ph} · {msg}"))
            }
        }
        (Some(ph), None) => Some(ph),
        (None, Some(msg)) => Some(msg),
        (None, None) => None,
    }
}

pub(super) fn format_tooltip_detail(
    kind_label: &str,
    status_label: &str,
    progress: Option<&SessionJobProgress>,
    progress_text: Option<&str>,
    eta: Option<&str>,
) -> String {
    let mut lines = Vec::new();
    let mut head = format!("{kind_label} · {status_label}");
    if let Some(pt) = progress_text.filter(|s| !s.is_empty()) {
        head.push_str(" · ");
        head.push_str(pt);
    }
    if let Some(e) = eta.filter(|s| !s.is_empty()) {
        head.push_str(" · ");
        head.push_str(e);
    }
    lines.push(head);
    if let Some(p) = progress {
        let phase = p
            .phase
            .as_deref()
            .map(|s| normalize_bounded(s, TOOLTIP_TEXT_LIMIT))
            .filter(|s| !s.is_empty());
        let message = p
            .message
            .as_deref()
            .map(|s| normalize_bounded(s, TOOLTIP_TEXT_LIMIT))
            .filter(|s| !s.is_empty());
        match (phase, message) {
            (Some(ph), Some(msg)) if !msg.eq_ignore_ascii_case(&ph) => {
                lines.push(format!("{ph}: {msg}"));
            }
            (Some(ph), _) => lines.push(ph),
            (None, Some(msg)) => lines.push(msg),
            (None, None) => {}
        }
    }
    lines.join("\n")
}

pub(super) fn collapsed_summary(jobs: &[SessionJob], loc: &str) -> Option<String> {
    if jobs.is_empty() {
        return None;
    }
    let running = jobs
        .iter()
        .filter(|job| job.status == SessionJobStatus::Running)
        .count();
    let total = jobs.len();
    if running > 0 && running == total {
        let count = running.to_string();
        Some(catalogue::format(
            loc,
            "jobStatus.summary.running",
            &[("count", count.as_str())],
        ))
    } else if running > 0 {
        let run = running.to_string();
        let tot = total.to_string();
        Some(catalogue::format(
            loc,
            "jobStatus.summary.runningOfTotal",
            &[("running", run.as_str()), ("total", tot.as_str())],
        ))
    } else {
        Some(total.to_string())
    }
}
