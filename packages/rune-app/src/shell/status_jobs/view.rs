//! Rune presentation layer for the read-only Status -> Background Jobs section.

use super::{
    model::{
        TITLE_DISPLAY_LIMIT, TOOLTIP_TEXT_LIMIT, collapsed_summary, format_detail, format_eta,
        format_tooltip_detail, kind_key, normalize_bounded, real_progress, status_key, status_tone,
        visible_slice,
    },
    state::JobsErrorKind,
};
use crate::{
    State, screen,
    strings::{locale, t},
};
use rune::{El, Tx, col};
use rune_theme_codenomad::{
    Space, catalogue,
    layout::Layout,
    status_panel::{self, JobRow},
};

const JOBS_INFO_KEY: &str = "jobs";

fn error_key(kind: JobsErrorKind) -> &'static str {
    match kind {
        JobsErrorKind::TooLarge => "jobStatus.error.tooLarge",
        JobsErrorKind::Forbidden => "jobStatus.error.forbidden",
        JobsErrorKind::Unauthorized => "jobStatus.error.unauthorized",
        JobsErrorKind::WorkspaceUnavailable | JobsErrorKind::SessionUnavailable => {
            "jobStatus.error.sessionUnavailable"
        }
        JobsErrorKind::Failed | JobsErrorKind::Unavailable => "jobStatus.error.load",
    }
}

pub(in crate::shell) fn view(s: &State) -> Option<El> {
    if crate::chat::reader::placement_pending(s) || s.screen.is_launcher() {
        return None;
    }
    let panel = &s.status_services.jobs;
    if !panel.has_backend() || panel.unsupported {
        return None;
    }
    if panel.items.is_empty() && panel.error.is_none() && !panel.show_loading() {
        return None;
    }

    let loc = locale();
    let title = t("jobStatus.title");
    let info = super::super::right_panel::section_info_tip(
        s,
        "status-jobs-info",
        JOBS_INFO_KEY,
        title,
        t("jobStatus.tooltip"),
    );
    let summary = (!panel.expanded)
        .then(|| collapsed_summary(&panel.items, loc))
        .flatten();

    let body = if panel.expanded {
        let mut content = col().full_width().separate(Space::Xs);

        if let Some(err_kind) = panel.error {
            let retryable = matches!(err_kind, JobsErrorKind::Failed | JobsErrorKind::TooLarge);
            let retry = retryable.then(|| {
                let scope = s.input_scope.clone();
                (
                    t("jobStatus.retry"),
                    panel.loading,
                    move |s: &mut State, tx: &mut Tx| {
                        if s.current_scope(&scope) {
                            s.status_services.jobs.retry();
                            tx.instant();
                        }
                    },
                )
            });
            content = content.child(status_panel::jobs_error_row(t(error_key(err_kind)), retry));
        } else if panel.show_loading() && panel.items.is_empty() {
            content = content.child(status_panel::jobs_loading(t("jobStatus.loading")));
        }

        if !panel.items.is_empty() {
            let (shown_jobs, overflow) = visible_slice(&panel.items);
            let rows = shown_jobs.iter().map(|job| {
                let kind_label = t(kind_key(job.kind));
                let status_label = t(status_key(job.status));
                let raw_title = job
                    .title
                    .as_deref()
                    .map(|raw| normalize_bounded(raw, TITLE_DISPLAY_LIMIT))
                    .filter(|s| !s.is_empty());
                let (display_title, badge_kind, tooltip_heading) = match raw_title {
                    Some(display) => {
                        let full = job
                            .title
                            .as_deref()
                            .map(|raw| normalize_bounded(raw, TOOLTIP_TEXT_LIMIT))
                            .unwrap_or_else(|| display.clone());
                        (display, Some(kind_label), full)
                    }
                    None => (kind_label.to_owned(), None, kind_label.to_owned()),
                };
                let progress = real_progress(job.progress.as_ref());
                let detail = format_detail(job.progress.as_ref());
                let eta = format_eta(job.status, job.progress.as_ref(), loc);
                let progress_label = progress.ratio.map(|_| {
                    catalogue::format(
                        loc,
                        "jobStatus.progressLabel",
                        &[("title", display_title.as_str())],
                    )
                });
                let tooltip_detail = format_tooltip_detail(
                    kind_label,
                    status_label,
                    job.progress.as_ref(),
                    progress.text.as_deref(),
                    eta.as_deref(),
                );
                status_panel::job_row::<State>(JobRow {
                    id: &job.id,
                    title: &display_title,
                    kind_label: badge_kind,
                    status_label,
                    tone: status_tone(job.status),
                    progress_ratio: progress.ratio,
                    progress_text: progress.text.as_deref(),
                    progress_label: progress_label.as_deref(),
                    detail: detail.as_deref(),
                    eta: eta.as_deref(),
                    tooltip_heading: &tooltip_heading,
                    tooltip_detail: &tooltip_detail,
                })
            });
            content = content.child(status_panel::jobs_list(
                t("jobStatus.listLabel"),
                panel.loading,
                rows,
            ));
            if overflow > 0 {
                let count = overflow.to_string();
                let more =
                    catalogue::format(loc, "jobStatus.moreCount", &[("count", count.as_str())]);
                content = content.child(status_panel::jobs_overflow_note(&more));
            }
        }

        Some(content)
    } else {
        None
    };

    Some(super::super::right_panel::status_section_with_header(
        s,
        "status-jobs",
        title,
        panel.expanded,
        None,
        summary.as_deref(),
        Some(info),
        body,
        screen::action(&s.input_scope, |s| {
            s.status_services.jobs.toggle_section();
            super::super::right_panel::close_info_tip(s, JOBS_INFO_KEY);
        }),
    ))
}
