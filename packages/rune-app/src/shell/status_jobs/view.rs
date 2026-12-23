//! Rune presentation layer for the Status -> Background Jobs section.
//!
//! Renders the stable disclosure trigger (`trigger` inside `status-section-header-jobs`
//! under `status-jobs`) whenever the active session is admitted, even while empty or
//! unloaded, and verifies target identity before displaying cached rows.

use super::{
    model::{
        TITLE_DISPLAY_LIMIT, TOOLTIP_TEXT_LIMIT, collapsed_summary, format_detail, format_eta,
        format_tooltip_detail, kind_key, normalize_bounded, page_slice, real_progress, status_key,
        status_tone,
    },
    state::{JobsErrorKind, JobsTarget, resolve_target},
};
use crate::{
    State, screen,
    strings::{locale, t},
};
use codenomad_client::session_jobs::{SessionJob, SessionJobStatus};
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

fn render_job_row(s: &State, job: &SessionJob, loc: &str) -> El {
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
    let panel = &s.status_services.jobs;
    let stop = (panel.can_cancel && job.status == SessionJobStatus::Running).then(|| {
        let scope = s.input_scope.clone();
        let id = job.id.clone();
        status_panel::job_stop_button::<State>(
            &job.id,
            t("rune.stop"),
            &display_title,
            !panel.is_online() || panel.is_stopping(&job.id),
            move |s: &mut State, tx: &mut Tx| {
                if s.current_scope(&scope) {
                    s.status_services.jobs.stop(&id, &s.wake);
                    tx.instant();
                }
            },
        )
    });
    status_panel::job_row::<State>(
        JobRow {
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
        },
        stop,
    )
}

pub(in crate::shell) fn view(s: &State) -> Option<El> {
    let panel = &s.status_services.jobs;
    let target = match resolve_target(s) {
        JobsTarget::None | JobsTarget::Pending => return None,
        JobsTarget::AuthBlocked => {
            if !panel.expanded {
                return None;
            }
            None
        }
        JobsTarget::Ready(target) => {
            if panel.matches_target_ref(target) && panel.is_unsupported() {
                return None;
            }
            Some(target)
        }
    };

    let loc = locale();
    let title = t("jobStatus.title");
    let info = super::super::right_panel::section_info_tip(
        s,
        "status-jobs-info",
        JOBS_INFO_KEY,
        title,
        t("jobStatus.tooltip"),
    );

    let verified_items: Option<&[SessionJob]> = target
        .filter(|target| panel.matches_target_ref(*target))
        .and_then(|_| panel.snapshot.as_deref());

    let summary = (!panel.expanded)
        .then(|| verified_items.and_then(|rows| collapsed_summary(rows, loc)))
        .flatten();

    let body = if panel.expanded {
        let mut content = col().full_width().separate(Space::Xs);
        match target {
            None => {
                // AuthBlocked while expanded: never display stale rows or offer a retry read.
                content = content.child(status_panel::jobs_error_row::<State>(
                    t("jobStatus.error.unauthorized"),
                    None::<(&str, bool, fn(&mut State, &mut Tx))>,
                ));
            }
            Some(target) if !panel.matches_target_ref(target) => {
                content = content.child(status_panel::jobs_loading(t("jobStatus.loading")));
            }
            Some(_) => {
                if let Some(err_kind) = panel.error {
                    let retryable = matches!(
                        err_kind,
                        JobsErrorKind::Failed
                            | JobsErrorKind::TooLarge
                            | JobsErrorKind::Unauthorized
                    );
                    let retry = retryable.then(|| {
                        let scope = s.input_scope.clone();
                        (
                            t("jobStatus.retry"),
                            panel.loading() || !panel.is_online(),
                            move |s: &mut State, tx: &mut Tx| {
                                if s.current_scope(&scope) {
                                    s.status_services.jobs.retry();
                                    tx.instant();
                                }
                            },
                        )
                    });
                    content =
                        content.child(status_panel::jobs_error_row(t(error_key(err_kind)), retry));
                }

                if !panel.stop_failed.is_empty() && panel.error.is_none() {
                    content = content.child(status_panel::jobs_error_row::<State>(
                        t("jobStatus.error.stop"),
                        None::<(&str, bool, fn(&mut State, &mut Tx))>,
                    ));
                }

                if let Some(rows) = verified_items {
                    if rows.is_empty() {
                        if panel.error.is_none() {
                            content = content.child(status_panel::jobs_empty(t("jobStatus.empty")));
                        }
                    } else {
                        let (page_rows, cur_page, pages) = page_slice(rows, panel.page);
                        content = content.child(status_panel::jobs_list(
                            t("jobStatus.listLabel"),
                            panel.loading(),
                            page_rows.iter().map(|job| render_job_row(s, job, loc)),
                        ));
                        if pages > 1 {
                            let cur_label = (cur_page + 1).to_string();
                            let total_label = pages.to_string();
                            let page_status = catalogue::format(
                                loc,
                                "toolCall.permission.diff.page",
                                &[
                                    ("page", cur_label.as_str()),
                                    ("total", total_label.as_str()),
                                ],
                            );
                            let scope_prev = s.input_scope.clone();
                            let scope_next = s.input_scope.clone();
                            let prev_target = cur_page.saturating_sub(1);
                            let next_target = (cur_page + 1).min(pages - 1);
                            content = content.child(status_panel::jobs_pagination(
                                &page_status,
                                t("missionsPanel.pages.previous"),
                                t("missionsPanel.pages.next"),
                                cur_page > 0,
                                cur_page + 1 < pages,
                                move |s: &mut State, tx: &mut Tx| {
                                    if s.current_scope(&scope_prev) {
                                        s.status_services.jobs.set_page(prev_target);
                                        tx.instant();
                                    }
                                },
                                move |s: &mut State, tx: &mut Tx| {
                                    if s.current_scope(&scope_next) {
                                        s.status_services.jobs.set_page(next_target);
                                        tx.instant();
                                    }
                                },
                            ));
                        }
                    }
                } else if panel.error.is_none() {
                    if !panel.is_online() && !panel.loading() {
                        content = content.child(status_panel::jobs_error_row::<State>(
                            t("jobStatus.error.load"),
                            None::<(&str, bool, fn(&mut State, &mut Tx))>,
                        ));
                    } else {
                        content = content.child(status_panel::jobs_loading(t("jobStatus.loading")));
                    }
                }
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
