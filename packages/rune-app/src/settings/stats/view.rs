use super::{
    Dashboard, dates,
    state::{
        LIST_MAX_RENDERED, LIST_PAGE_SIZE, format_duration, scope_from_index, scope_index,
        tool_mode_from_index, tool_mode_index,
    },
};
use crate::strings::{locale, t};
use codenomad_client::settings::stats::{PERIODS, Stats, StatsScope, Tools};
use rune::{Cx, El, col};
use rune_theme_codenomad::{
    Space, catalogue, info_trigger,
    layout::Layout,
    settings::{self as chrome, stats as style},
    usage::numbers,
};

pub(in crate::settings) fn view<S: 'static>(
    cx: &Cx<S>,
    stats: &Dashboard,
    layers: &mut Vec<El>,
    access: fn(&mut S) -> Option<&mut Dashboard>,
) -> El {
    let scope_caption = match stats.scope_filter {
        StatsScope::Service => t("settings.usage.scope"),
        StatsScope::Project => t("settings.usage.scopeProjectDescription"),
    };
    let mut body = col()
        .full_width()
        .separate(Space::Sm)
        .child(chrome::card_title(t("settings.usage.title")))
        .child(style::caption(scope_caption));
    if stats.scope.is_none() {
        return chrome::card(body.child(style::status_note(
            "stats-no-project",
            t("settings.usage.noProject"),
        )));
    }

    let loc = locale();
    let controls_disabled = !stats.visible;
    let scope_options = [
        t("settings.usage.scopeService"),
        t("settings.usage.scopeProject"),
    ];
    let scope_control = style::filter_segments(
        "stats-scope",
        t("settings.usage.scopeLabel"),
        &scope_options,
        Some(scope_index(stats.scope_filter)),
        controls_disabled,
        loc,
        move |s, index| {
            if let Some(stats) = access(s)
                && let Some(scope) = scope_from_index(index)
            {
                stats.select_scope(scope);
            }
        },
    );

    let tool_options = [
        t("settings.usage.toolsNone"),
        t("settings.usage.toolsSummary"),
        t("settings.usage.toolsDetail"),
    ];
    let tools_control = style::filter_segments(
        "stats-tools",
        t("settings.usage.toolsLabel"),
        &tool_options,
        Some(tool_mode_index(stats.tools)),
        controls_disabled,
        loc,
        move |s, index| {
            if let Some(stats) = access(s)
                && let Some(mode) = tool_mode_from_index(index)
            {
                stats.select_tools(mode);
            }
        },
    );

    body = body.child(style::filter_bar([
        style::filter_field(t("settings.usage.scopeLabel"), scope_control),
        style::filter_field(t("settings.usage.toolsLabel"), tools_control),
    ]));

    let days = stats.active_days();
    let period = t("settings.usage.period");
    let day_key = if stats.window_offset > 0 {
        "settings.usage.windowDays"
    } else {
        "settings.usage.days"
    };
    let labels = PERIODS.map(|days| {
        let count = numbers::exact(loc, days.into());
        catalogue::format(loc, day_key, &[("count", &count)])
    });
    let options = labels.each_ref().map(String::as_str);
    let selected = PERIODS
        .iter()
        .position(|&d| d == days)
        .map(|index| options[index]);
    // Rune's web mirror exposes a Kit select as a button, without its current value.
    #[cfg(target_arch = "wasm32")]
    let name = format!("{period} · {}", selected.unwrap_or_default());
    #[cfg(not(target_arch = "wasm32"))]
    let name = period;
    let picker = chrome::stepping_picker("stats-period", name.as_ref(), &options)
        .current(selected)
        .open(stats.picker)
        .on_toggle(move |s| {
            if let Some(stats) = access(s) {
                stats.picker = !stats.picker;
            }
        })
        .on_close(move |s| {
            if let Some(stats) = access(s) {
                stats.picker = false;
            }
        })
        .on_choose(move |s, value, _| {
            if let Some(stats) = access(s)
                && let Some(index) = labels.iter().position(|label| label == value)
            {
                stats.select(PERIODS[index]);
            }
        });

    let now_ms = dates::now();
    let prev_disabled = controls_disabled || !stats.can_step_older(now_ms);
    let next_disabled = controls_disabled || stats.window_offset == 0;
    let prev = style::previous_period(
        t("settings.usage.periodPrevious"),
        prev_disabled,
        move |s, _| {
            if let Some(stats) = access(s).filter(|stats| stats.visible) {
                stats.step_older(dates::now());
            }
        },
    );
    let next = style::next_period(
        t("settings.usage.periodNext"),
        next_disabled,
        move |s, _| {
            if let Some(stats) = access(s).filter(|stats| stats.visible) {
                stats.step_newer();
            }
        },
    );
    let refresh = style::refresh(
        t("settings.providers.refresh"),
        stats.busy || !stats.visible,
        move |s, _| {
            if let Some(stats) = access(s).filter(|stats| !stats.busy && stats.visible) {
                stats.invalidate(0.0);
            }
        },
    );
    let mut period_actions = vec![prev, next];
    if stats.window_offset > 0 {
        period_actions.push(style::latest_period(
            t("settings.usage.periodLatest"),
            controls_disabled,
            move |s, _| {
                if let Some(stats) = access(s).filter(|stats| stats.visible) {
                    stats.jump_latest();
                }
            },
        ));
    }
    period_actions.push(refresh);
    body = body.child(style::period_controls(
        period,
        chrome::build_stacked_picker(picker, layers),
        period_actions,
    ));

    let timezone = stats.zone.as_deref().unwrap_or("UTC");
    if let Some((from_ms, to_ms)) = stats.active_range_preview() {
        let from = dates::date_time(from_ms, loc, timezone);
        let to = dates::date_time(to_ms, loc, timezone);
        body = body.child(style::caption(format!("{from} – {to} · {timezone}")));
    }
    if stats.busy && stats.snapshot.is_none() {
        body = body.child(style::status_note(
            "stats-loading",
            t("settings.usage.loading"),
        ));
    }
    if stats.stale && stats.snapshot.is_some() {
        body = body.child(style::status_note(
            "stats-cached",
            t("settings.usage.cached"),
        ));
    }
    if let Some(failure) = stats.failure {
        let label = t(failure.message_key());
        body = body.child(style::error_message("stats-error", label));
    }
    if let Some(snapshot) = &stats.snapshot {
        let hint = t("settings.usage.costHint");
        let help = info_trigger::tip(t("settings.usage.cost"), hint, stats.help, move |s| {
            if let Some(stats) = access(s) {
                stats.help = !stats.help;
            }
        })
        .key("stats-cost-info");
        let columns = cx
            .window_layout_with("stats-metrics", |rect| style::metric_columns(rect[2]))
            .unwrap_or(2);
        body = body.children(contents(
            &snapshot.stats,
            columns,
            help,
            stats.models_limit(),
            stats.tools_limit(),
            access,
        ));
    }
    chrome::card(body)
}

fn contents<S: 'static>(
    stats: &Stats,
    columns: usize,
    help: El,
    models_limit: usize,
    tools_limit: usize,
    access: fn(&mut S) -> Option<&mut Dashboard>,
) -> Vec<El> {
    let loc = locale();
    let number = |value| numbers::exact(loc, value);
    let money = |value| numbers::dashboard_usd(loc, value);
    let labels = |key: &str| t(&format!("settings.usage.{key}"));
    let metrics = [
        ("sessions", stats.sessions),
        ("subagents", stats.subagents),
        ("prompts", stats.prompts),
        ("steps", stats.steps),
        ("input", stats.tokens.input),
        ("output", stats.tokens.output),
        ("reasoning", stats.tokens.reasoning),
        ("cacheRead", stats.tokens.cache.read),
        ("cacheWrite", stats.tokens.cache.write),
        ("activeDays", stats.active_days),
        ("streak", stats.streak),
    ]
    .map(|(key, value)| style::metric(labels(key), number(value), None, None));
    let cost = style::metric(labels("cost"), money(stats.cost), Some(help), None);

    let mut sections = vec![style::metrics(columns, metrics.into_iter().chain([cost]))];

    if let Some(tools_section) = tools_section(stats, columns, tools_limit, access) {
        sections.push(tools_section);
    }

    sections.push(models_section(stats, models_limit, access));
    sections.push(activity_section(stats));
    sections
}

fn tools_section<S: 'static>(
    stats: &Stats,
    columns: usize,
    limit: usize,
    access: fn(&mut S) -> Option<&mut Dashboard>,
) -> Option<El> {
    let tools = stats.tools.as_ref()?;
    let totals = tools.totals()?;
    let loc = locale();
    let number = |value| numbers::exact(loc, value);
    let summary_metrics = [
        ("settings.usage.toolCalls", totals.calls),
        ("settings.usage.toolSucceeded", totals.succeeded),
        ("settings.usage.toolFailed", totals.failed),
        ("settings.usage.toolUnfinished", totals.unfinished),
    ]
    .map(|(key, value)| style::metric(t(key), number(value), None, None));
    let mut section = col()
        .full_width()
        .separate(Space::Xs)
        .child(style::heading(t("settings.usage.toolsHeading")))
        .child(style::tool_metrics(columns, summary_metrics));

    if let Tools::Detail { usage, .. } = tools {
        if usage.is_empty() {
            section = section.child(style::status_note(
                "stats-tools-empty",
                t("settings.usage.toolEmpty"),
            ));
        } else {
            let cap = limit.min(LIST_MAX_RENDERED);
            let shown = usage.len().min(cap);
            let header = [
                "settings.usage.tool",
                "settings.usage.toolCalls",
                "settings.usage.toolSucceeded",
                "settings.usage.toolFailed",
                "settings.usage.toolUnfinished",
                "settings.usage.toolDurationP50",
            ]
            .map(|key| t(key).to_owned());
            let rows = usage.iter().take(shown).map(|row| {
                let (duration, accessible) = format_duration(loc, row.duration_p50_ms);
                style::tool_row(
                    [
                        row.name.clone(),
                        number(row.calls),
                        number(row.succeeded),
                        number(row.failed),
                        number(row.unfinished),
                        duration,
                    ],
                    accessible,
                    false,
                )
            });
            section = section.child(style::tool_table(
                t("settings.usage.toolsHeading"),
                header,
                rows,
            ));
            if let Some(footer) = list_footer(
                "stats-tools",
                shown,
                usage.len(),
                limit,
                move |s, _| {
                    if let Some(stats) = access(s) {
                        stats.show_more_tools();
                    }
                },
                move |s, _| {
                    if let Some(stats) = access(s) {
                        stats.show_less_tools();
                    }
                },
            ) {
                section = section.child(footer);
            }
        }
    }
    Some(section)
}

fn models_section<S: 'static>(
    stats: &Stats,
    limit: usize,
    access: fn(&mut S) -> Option<&mut Dashboard>,
) -> El {
    let loc = locale();
    let number = |value| numbers::exact(loc, value);
    let money = |value| numbers::dashboard_usd(loc, value);
    let labels = |key: &str| t(&format!("settings.usage.{key}"));
    let header = ["model", "steps", "input", "output", "cost"].map(|key| labels(key).to_owned());
    let cap = limit.min(LIST_MAX_RENDERED);
    let shown = stats.models.len().min(cap);
    let mut model_rows = Vec::with_capacity(shown);
    for m in stats.models.iter().take(shown) {
        let mut name = format!("{}/{}", m.model.provider, m.model.id);
        if let Some(variant) = &m.model.variant {
            name.push_str(" · ");
            name.push_str(variant);
        }
        model_rows.push(style::model_row(
            [
                name,
                number(m.steps),
                number(m.tokens.input),
                number(m.tokens.output),
                money(m.cost),
            ],
            false,
        ));
    }
    let mut section = col()
        .full_width()
        .separate(Space::Xs)
        .child(style::heading(labels("models")))
        .child(style::model_table(labels("models"), header, model_rows));
    if let Some(footer) = list_footer(
        "stats-models",
        shown,
        stats.models.len(),
        limit,
        move |s, _| {
            if let Some(stats) = access(s) {
                stats.show_more_models();
            }
        },
        move |s, _| {
            if let Some(stats) = access(s) {
                stats.show_less_models();
            }
        },
    ) {
        section = section.child(footer);
    }
    section
}

fn activity_section(stats: &Stats) -> El {
    let loc = locale();
    let number = |value| numbers::exact(loc, value);
    let steps_label = t("settings.usage.steps");
    let max = stats
        .activity
        .iter()
        .map(|day| day.steps)
        .max()
        .unwrap_or(0)
        .max(1);
    let activity = stats.activity.iter().map(|day| {
        let steps = number(day.steps);
        let name = format!("{} · {steps_label}: {steps}", day.date);
        style::activity(&day.date, steps, day.steps as f32 / max as f32, name)
    });
    let mut section = col()
        .full_width()
        .separate(Space::Xs)
        .child(style::heading(t("settings.usage.activity")));
    if !stats.activity.is_empty() {
        section = section.child(style::activity_chart(activity));
    }
    section
}

fn list_footer<S: 'static>(
    prefix: &'static str,
    shown: usize,
    total: usize,
    limit: usize,
    on_more: impl Fn(&mut S, &mut rune::Tx) + 'static,
    on_less: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> Option<El> {
    if total <= LIST_PAGE_SIZE {
        return None;
    }
    let loc = locale();
    let shown_text = numbers::exact(loc, shown as u64);
    let total_text = numbers::exact(loc, total as u64);
    let summary = catalogue::format(
        loc,
        "settings.usage.listShowing",
        &[("shown", &shown_text), ("total", &total_text)],
    );
    let mut actions = Vec::new();
    let more_key = if prefix == "stats-models" {
        "stats-models-more"
    } else {
        "stats-tools-more"
    };
    let less_key = if prefix == "stats-models" {
        "stats-models-less"
    } else {
        "stats-tools-less"
    };
    if shown < total.min(LIST_MAX_RENDERED) {
        actions.push(style::list_action(
            more_key,
            t("settings.usage.showMore"),
            on_more,
        ));
    }
    if limit > LIST_PAGE_SIZE {
        actions.push(style::list_action(
            less_key,
            t("settings.usage.showLess"),
            on_less,
        ));
    }
    Some(style::list_footer(summary, actions))
}
