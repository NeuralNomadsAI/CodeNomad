use super::{cancel_read, close, is_open, refresh};
use crate::{
    State, screen,
    shell::blocked_by_higher_modal,
    strings::{locale, t},
};
use codenomad_client::context_usage::{CacheTokens, ContextUsageError, SessionContextUsage};
use rune::{El, Key, KeyEvent, Mods, Tx};
use rune_theme_codenomad::{
    catalogue,
    shell::{
        CONTEXT_METER_KEY,
        context_inspector::{
            self as theme, BreakdownView, BucketRowView, CacheCompactionView, InspectorActions,
            InspectorBody, InspectorDialogProps, StepPointView, StepsView, WindowSummaryView,
        },
    },
    usage::numbers::exact,
};

const MAX_CHART_STEPS: usize = 48;

pub(crate) fn handle_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !s.shell.context_inspector.open || blocked_by_higher_modal(s) {
        return false;
    }
    if !is_open(s) {
        s.shell.context_inspector.dismiss();
        tx.instant();
        return false;
    }
    if event.mods == Mods::default() && event.key == Key::Escape {
        if !tx.key_repeat() {
            if s.shell.context_inspector.info_open {
                s.shell.context_inspector.info_open = false;
                tx.instant();
            } else {
                close(s, tx);
            }
        }
        return true;
    }
    false
}

fn is_empty_usage(usage: &SessionContextUsage) -> bool {
    usage.window.measured == 0
        && usage.estimated_total == 0
        && !usage.compacted
        && usage.compaction_count == 0
        && usage.buckets.is_empty()
        && usage.steps.is_empty()
        && usage.cache.last.input == 0
        && usage.cache.last.cache_read == 0
        && usage.cache.last.cache_write == 0
        && usage.cache.session.input == 0
        && usage.cache.session.cache_read == 0
        && usage.cache.session.cache_write == 0
        && usage.cache.misses == 0
}

fn bucket_label(id: &str) -> (String, bool) {
    let known = match id {
        "system" => Some("contextUsage.bucket.system"),
        "instructions" => Some("contextUsage.bucket.instructions"),
        "skills" => Some("contextUsage.bucket.skills"),
        "tools" => Some("contextUsage.bucket.tools"),
        "tool_calls" | "toolCalls" | "tool-calls" => Some("contextUsage.bucket.toolCalls"),
        "tool_results" | "toolResults" | "tool-results" => Some("contextUsage.bucket.toolResults"),
        "messages" => Some("contextUsage.bucket.messages"),
        "user" => Some("contextUsage.bucket.user"),
        "assistant" => Some("contextUsage.bucket.assistant"),
        "reasoning" => Some("contextUsage.bucket.reasoning"),
        "files" => Some("contextUsage.bucket.files"),
        "attachments" => Some("contextUsage.bucket.attachments"),
        "media" => Some("contextUsage.bucket.media"),
        "summary" => Some("contextUsage.bucket.summary"),
        "compaction" => Some("contextUsage.bucket.compaction"),
        "other" => Some("contextUsage.bucket.other"),
        _ => None,
    };
    match known {
        Some(key) => (t(key).to_owned(), false),
        None => (id.to_owned(), true),
    }
}

fn format_signed_exact(render_locale: &str, delta: i64) -> String {
    let abs = delta.unsigned_abs();
    let formatted = exact(render_locale, abs);
    if delta > 0 {
        format!("+{formatted}")
    } else if delta < 0 {
        format!("-{formatted}")
    } else {
        formatted
    }
}

fn format_cache_summary(render_locale: &str, tokens: &CacheTokens) -> String {
    let read = exact(render_locale, tokens.cache_read);
    let write = exact(render_locale, tokens.cache_write);
    let input = exact(render_locale, tokens.input);
    let summary = catalogue::format(
        render_locale,
        "contextUsage.cache.tokensSummary",
        &[("read", &read), ("write", &write), ("input", &input)],
    );
    let total = tokens
        .input
        .saturating_add(tokens.cache_read)
        .saturating_add(tokens.cache_write);
    if total == 0 {
        return summary;
    }
    let pct = ((tokens.cache_read as f64 / total as f64) * 100.0).round() as u64;
    let pct_text = exact(render_locale, pct);
    let hit_rate = catalogue::format(
        render_locale,
        "contextUsage.cache.hitRate",
        &[("percent", &pct_text)],
    );
    format!("{summary} · {hit_rate}")
}

fn error_copy(err: &ContextUsageError) -> (&'static str, bool) {
    match err {
        ContextUsageError::Unavailable => ("contextUsage.unavailable", false),
        ContextUsageError::Unauthorized => ("contextUsage.error.unauthorized", false),
        ContextUsageError::WorkspaceUnavailable => {
            ("contextUsage.error.workspaceUnavailable", false)
        }
        ContextUsageError::SessionUnavailable => ("contextUsage.error.sessionUnavailable", false),
        ContextUsageError::Forbidden(_) => ("contextUsage.error.forbidden", false),
        ContextUsageError::TooLarge => ("contextUsage.error.tooLarge", true),
        ContextUsageError::InvalidRequest(_) => ("contextUsage.error.invalidRequest", true),
        ContextUsageError::TemporaryUnavailable(_) => {
            ("contextUsage.error.temporaryUnavailable", true)
        }
        ContextUsageError::UnexpectedResponse => ("contextUsage.error.unexpectedResponse", true),
        ContextUsageError::Transport(_) => ("contextUsage.error.transport", true),
    }
}

fn project_window(usage: &SessionContextUsage, render_locale: &str) -> WindowSummaryView<'static> {
    let limit_known = usage.window.limit > 0;
    let (ratio, progress_value_text) = if limit_known {
        let raw = usage.window.measured as f64 / usage.window.limit as f64;
        let pct = (raw * 100.0).round() as u64;
        (
            Some(raw.min(1.0) as f32),
            Some(format!("{}%", exact(render_locale, pct))),
        )
    } else {
        (None, None)
    };
    let mut rows = vec![
        (
            t("contextUsage.window.measured"),
            exact(render_locale, usage.window.measured),
        ),
        (
            t("contextUsage.window.limit"),
            if limit_known {
                exact(render_locale, usage.window.limit)
            } else {
                t("contextUsage.window.limitUnknown").to_owned()
            },
        ),
        (
            t("contextUsage.window.lastOutput"),
            exact(render_locale, usage.window.last_output),
        ),
    ];
    if usage.window.last_reasoning > 0 {
        rows.push((
            t("contextUsage.window.lastReasoning"),
            exact(render_locale, usage.window.last_reasoning),
        ));
    }
    if let Some(trigger) = usage.window.compaction_trigger {
        rows.push((
            t("contextUsage.window.compactionTrigger"),
            exact(render_locale, trigger),
        ));
    }
    if let Some(reserve) = usage.window.reserve {
        rows.push((
            t("contextUsage.window.reserve"),
            exact(render_locale, reserve),
        ));
    }
    WindowSummaryView {
        section_title: t("contextUsage.window.title"),
        progress_label: t("contextUsage.window.measured"),
        progress_value_text,
        ratio,
        rows,
    }
}

fn project_breakdown(
    usage: &SessionContextUsage,
    render_locale: &str,
    info_open: bool,
) -> BreakdownView<'static> {
    let estimated_text = exact(render_locale, usage.estimated_total);
    let estimated_total_chip = catalogue::format(
        render_locale,
        "contextUsage.breakdown.estimatedTotal",
        &[("tokens", &estimated_text)],
    );
    let sum_buckets: u64 = usage
        .buckets
        .iter()
        .fold(0u64, |acc, b| acc.saturating_add(b.tokens));
    let denom = usage.estimated_total.max(sum_buckets);
    let buckets = usage
        .buckets
        .iter()
        .map(|bucket| {
            let (label, literal_label) = bucket_label(&bucket.id);
            let count_text = exact(render_locale, bucket.count);
            let count_key = if bucket.count == 1 {
                "contextUsage.bucket.count.one"
            } else {
                "contextUsage.bucket.count.other"
            };
            let count_label =
                catalogue::format(render_locale, count_key, &[("count", &count_text)]);
            let tokens_label = exact(render_locale, bucket.tokens);
            let (share, share_label) = if denom > 0 {
                let raw = bucket.tokens as f64 / denom as f64;
                let pct = (raw * 100.0).round() as u64;
                (
                    Some(raw.clamp(0.0, 1.0) as f32),
                    Some(format!("{}%", exact(render_locale, pct))),
                )
            } else {
                (None, None)
            };
            BucketRowView {
                label,
                literal_label,
                count_label,
                tokens_label,
                share,
                share_label,
            }
        })
        .collect();
    BreakdownView {
        section_title: t("contextUsage.breakdown.title"),
        estimated_total_chip,
        info_label: t("contextUsage.breakdown.infoLabel"),
        info_tip: t("contextUsage.breakdown.infoTip"),
        info_open,
        empty_label: t("contextUsage.breakdown.empty"),
        buckets,
    }
}

fn project_cache_compaction(
    usage: &SessionContextUsage,
    render_locale: &str,
) -> CacheCompactionView<'static> {
    let compacted = usage.compacted || usage.compaction_count > 0;
    let compaction_badge = if usage.compaction_count > 0 {
        let count_text = exact(render_locale, usage.compaction_count);
        let key = if usage.compaction_count == 1 {
            "contextUsage.compaction.count.one"
        } else {
            "contextUsage.compaction.count.other"
        };
        catalogue::format(render_locale, key, &[("count", &count_text)])
    } else if usage.compacted {
        let count_text = exact(render_locale, 1);
        catalogue::format(
            render_locale,
            "contextUsage.compaction.count.one",
            &[("count", &count_text)],
        )
    } else {
        t("contextUsage.compaction.none").to_owned()
    };

    let compaction_status = if usage.through_seq > 0 {
        let seq_text = exact(render_locale, usage.through_seq);
        let through = catalogue::format(
            render_locale,
            "contextUsage.compaction.throughSeq",
            &[("seq", &seq_text)],
        );
        format!("{compaction_badge} · {through}")
    } else {
        compaction_badge.clone()
    };

    let rows = vec![
        (
            t("contextUsage.cache.lastPrompt"),
            format_cache_summary(render_locale, &usage.cache.last),
        ),
        (
            t("contextUsage.cache.sessionTotal"),
            format_cache_summary(render_locale, &usage.cache.session),
        ),
        (
            t("contextUsage.cache.misses"),
            exact(render_locale, usage.cache.misses),
        ),
        (t("contextUsage.compaction.status"), compaction_status),
    ];

    CacheCompactionView {
        section_title: t("contextUsage.cache.title"),
        compaction_badge,
        compacted,
        rows,
    }
}

fn project_steps(
    usage: &SessionContextUsage,
    render_locale: &'static str,
    hovered_prompt: Option<usize>,
    hovered_delta: Option<usize>,
) -> StepsView<'static> {
    let total = usage.steps.len();
    let start = total.saturating_sub(MAX_CHART_STEPS);
    let slice = &usage.steps[start..];
    let tail_note = (start > 0).then(|| {
        let shown_text = exact(render_locale, slice.len() as u64);
        let total_text = exact(render_locale, total as u64);
        catalogue::format(
            render_locale,
            "contextUsage.steps.showingTail",
            &[("shown", &shown_text), ("total", &total_text)],
        )
    });
    let latest_summary = slice.last().map(|last| {
        let prompt = exact(render_locale, last.prompt);
        let delta = format_signed_exact(render_locale, last.delta);
        catalogue::format(
            render_locale,
            "contextUsage.steps.latest",
            &[("prompt", &prompt), ("delta", &delta)],
        )
    });
    let points = slice
        .iter()
        .map(|step| StepPointView {
            label: format!("#{}", exact(render_locale, step.seq)),
            prompt: step.prompt as f32,
            delta: step.delta as f32,
        })
        .collect();
    StepsView {
        section_title: t("contextUsage.steps.title"),
        prompt_series_label: t("contextUsage.steps.promptLabel"),
        delta_series_label: t("contextUsage.steps.deltaLabel"),
        empty_label: t("contextUsage.steps.empty"),
        latest_summary,
        tail_note,
        points,
        hovered_prompt,
        hovered_delta,
        locale: render_locale,
    }
}

pub(crate) fn overlay(s: &State) -> Option<El> {
    if !is_open(s) {
        return None;
    }
    let render_locale = locale();
    let host = &s.shell.context_inspector;
    let loading = host.is_loading();
    let scope = s.input_scope.clone();
    let focus_return = host.return_focus.as_deref().unwrap_or(CONTEXT_METER_KEY);
    let data = host.data.as_ref().filter(|usage| {
        host.bound
            .as_ref()
            .is_some_and(|bound| usage.session_id == bound.session)
    });

    let body = if let Some(usage) = data {
        if is_empty_usage(usage) && host.error.is_none() {
            if loading {
                InspectorBody::Loading {
                    message: t("contextUsage.loading"),
                }
            } else {
                InspectorBody::Empty {
                    message: t("contextUsage.empty"),
                }
            }
        } else {
            let error_banner = host.error.as_ref().map(|err| {
                let (key, retryable) = error_copy(err);
                (t(key), retryable.then(|| t("contextUsage.actions.retry")))
            });
            InspectorBody::Ready {
                loading_banner: loading.then(|| t("contextUsage.loading")),
                error_banner,
                window: project_window(usage, render_locale),
                breakdown: project_breakdown(usage, render_locale, host.info_open),
                cache_compaction: project_cache_compaction(usage, render_locale),
                steps: project_steps(
                    usage,
                    render_locale,
                    host.hovered_prompt,
                    host.hovered_delta,
                ),
            }
        }
    } else if loading {
        InspectorBody::Loading {
            message: t("contextUsage.loading"),
        }
    } else if host.cancelled {
        InspectorBody::Cancelled {
            message: t("contextUsage.loadingCancelled"),
            retry_label: t("contextUsage.actions.retry"),
        }
    } else if let Some(err) = host.error.as_ref() {
        if *err == ContextUsageError::Unavailable {
            InspectorBody::Unavailable {
                message: t("contextUsage.unavailable"),
            }
        } else {
            let (key, retryable) = error_copy(err);
            InspectorBody::Error {
                message: t(key),
                retry_label: retryable.then(|| t("contextUsage.actions.retry")),
            }
        }
    } else {
        InspectorBody::Empty {
            message: t("contextUsage.empty"),
        }
    };

    Some(theme::dialog(
        InspectorDialogProps {
            title: t("contextUsage.title"),
            close_label: t("contextUsage.actions.close"),
            refresh_label: t("contextUsage.actions.refresh"),
            cancel_label: t("contextUsage.actions.cancel"),
            loading,
            touch: s.shell.touch(),
            viewport: host.viewport,
            focus_return,
            body,
        },
        InspectorActions {
            on_close: Box::new(screen::action_tx(&scope, close)),
            on_refresh: Box::new(screen::action_tx(&scope, refresh)),
            on_cancel: Box::new(screen::action_tx(&scope, cancel_read)),
            on_toggle_info: Box::new({
                let scope = scope.clone();
                move |s: &mut State| {
                    if s.current_scope(&scope) && is_open(s) {
                        s.shell.context_inspector.info_open = !s.shell.context_inspector.info_open;
                    }
                }
            }),
            on_hover_prompt: Box::new({
                let scope = scope.clone();
                move |s: &mut State, i| {
                    if s.current_scope(&scope) && is_open(s) {
                        s.shell.context_inspector.hovered_prompt = i;
                    }
                }
            }),
            on_hover_delta: Box::new({
                let scope = scope.clone();
                move |s: &mut State, i| {
                    if s.current_scope(&scope) && is_open(s) {
                        s.shell.context_inspector.hovered_delta = i;
                    }
                }
            }),
            on_key: Box::new({
                let scope = scope.clone();
                move |s: &mut State, event, tx| s.current_scope(&scope) && handle_key(s, event, tx)
            }),
        },
    ))
}
