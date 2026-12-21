use super::{
    Dashboard, dates,
    state::{
        LIST_PAGE_SIZE, PageNav, PageSlice, format_duration, page_slice, scope_from_index,
        scope_index, tool_mode_from_index, tool_mode_index,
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

struct PageKeys {
    footer: &'static str,
    first: &'static str,
    prev: &'static str,
    next: &'static str,
    last: &'static str,
}

const MODEL_PAGE_KEYS: PageKeys = PageKeys {
    footer: "stats-models-pagination",
    first: "stats-models-first",
    prev: "stats-models-prev",
    next: "stats-models-next",
    last: "stats-models-last",
};

const TOOL_PAGE_KEYS: PageKeys = PageKeys {
    footer: "stats-tools-pagination",
    first: "stats-tools-first",
    prev: "stats-tools-prev",
    next: "stats-tools-next",
    last: "stats-tools-last",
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
            if let Some(stats) = access(s).filter(|stats| stats.visible)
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
            if let Some(stats) = access(s).filter(|stats| stats.visible)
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
    let day_key = if stats.window_anchor_to.is_some() {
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
        .disabled(controls_disabled)
        .open(stats.picker && !controls_disabled)
        .on_toggle(move |s| {
            if let Some(stats) = access(s).filter(|stats| stats.visible) {
                stats.picker = !stats.picker;
            }
        })
        .on_close(move |s| {
            if let Some(stats) = access(s) {
                stats.picker = false;
            }
        })
        .on_choose(move |s, value, _| {
            if let Some(stats) = access(s).filter(|stats| stats.visible)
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
        move |s, tx| {
            if let Some(stats) = access(s).filter(|stats| stats.visible) {
                let now = dates::now();
                stats.step_older(now);
                if !stats.can_step_older(now) {
                    tx.focus_when_shown("stats-period-next", tx.focus_visible());
                }
            }
        },
    );
    let next = style::next_period(
        t("settings.usage.periodNext"),
        next_disabled,
        move |s, tx| {
            if let Some(stats) = access(s).filter(|stats| stats.visible)
                && stats.step_newer() == 0
            {
                tx.focus_when_shown("stats-period-latest", tx.focus_visible());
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
    if stats.window_anchor_to.is_some() {
        period_actions.push(style::latest_period(
            t("settings.usage.periodLatest"),
            controls_disabled,
            move |s, tx| {
                if let Some(stats) = access(s).filter(|stats| stats.visible) {
                    stats.jump_latest();
                    tx.focus_when_shown("stats-period-prev", tx.focus_visible());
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
            stats.models_page,
            stats.tools_page,
            access,
        ));
    }
    chrome::card(body)
}

fn contents<S: 'static>(
    stats: &Stats,
    columns: usize,
    help: El,
    models_page: usize,
    tools_page: usize,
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

    if let Some(tools_section) = tools_section(stats, columns, tools_page, access) {
        sections.push(tools_section);
    }

    sections.push(models_section(stats, models_page, access));
    sections.push(activity_section(stats));
    sections
}

fn tools_section<S: 'static>(
    stats: &Stats,
    columns: usize,
    page: usize,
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
    let heading = t("settings.usage.toolsHeading");
    let mut section = col()
        .full_width()
        .separate(Space::Xs)
        .child(style::heading(heading))
        .child(style::tool_metrics(columns, summary_metrics));

    if let Tools::Detail { usage, .. } = tools {
        if usage.is_empty() {
            section = section.child(style::status_note(
                "stats-tools-empty",
                t("settings.usage.toolEmpty"),
            ));
        } else {
            let slice = page_slice(usage.len(), page, LIST_PAGE_SIZE);
            let header = [
                "settings.usage.tool",
                "settings.usage.toolCalls",
                "settings.usage.toolSucceeded",
                "settings.usage.toolFailed",
                "settings.usage.toolUnfinished",
                "settings.usage.toolDurationP50",
            ]
            .map(|key| t(key).to_owned());
            let rows = usage[slice.start..slice.end].iter().map(|row| {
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
            section = section.child(style::tool_table(heading, header, rows));
            if let Some(footer) = pagination_footer(
                &TOOL_PAGE_KEYS,
                heading,
                slice,
                usage.len(),
                move |s, nav| access(s).map(|stats| stats.navigate_tools_page(nav)),
            ) {
                section = section.child(footer);
            }
        }
    }
    Some(section)
}

fn models_section<S: 'static>(
    stats: &Stats,
    page: usize,
    access: fn(&mut S) -> Option<&mut Dashboard>,
) -> El {
    let loc = locale();
    let number = |value| numbers::exact(loc, value);
    let money = |value| numbers::dashboard_usd(loc, value);
    let labels = |key: &str| t(&format!("settings.usage.{key}"));
    let heading = labels("models");
    let header = ["model", "steps", "input", "output", "cost"].map(|key| labels(key).to_owned());
    let slice = page_slice(stats.models.len(), page, LIST_PAGE_SIZE);
    let mut model_rows = Vec::with_capacity(slice.end.saturating_sub(slice.start));
    for m in &stats.models[slice.start..slice.end] {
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
        .child(style::heading(heading))
        .child(style::model_table(heading, header, model_rows));
    if let Some(footer) = pagination_footer(
        &MODEL_PAGE_KEYS,
        heading,
        slice,
        stats.models.len(),
        move |s, nav| access(s).map(|stats| stats.navigate_models_page(nav)),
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

fn pagination_footer<S: 'static>(
    keys: &'static PageKeys,
    label: &str,
    slice: PageSlice,
    total: usize,
    navigate: impl Fn(&mut S, PageNav) -> Option<(usize, usize)> + Copy + 'static,
) -> Option<El> {
    if slice.total_pages <= 1 {
        return None;
    }
    let loc = locale();
    let start_text = numbers::exact(loc, (slice.start + 1) as u64);
    let end_text = numbers::exact(loc, slice.end as u64);
    let total_text = numbers::exact(loc, total as u64);
    let summary = catalogue::format(
        loc,
        "settings.usage.listRange",
        &[
            ("start", &start_text),
            ("end", &end_text),
            ("total", &total_text),
        ],
    );
    let at_start = slice.page == 0;
    let at_end = slice.page + 1 >= slice.total_pages;
    let first = style::list_action(
        keys.first,
        t("settings.usage.pageFirst"),
        at_start,
        move |s, tx| {
            if let Some((_, total_pages)) = navigate(s, PageNav::First)
                && total_pages > 1
            {
                tx.focus_when_shown(keys.next, tx.focus_visible());
            }
        },
    );
    let prev = style::list_action(
        keys.prev,
        t("settings.usage.pagePrevious"),
        at_start,
        move |s, tx| {
            if let Some((page, total_pages)) = navigate(s, PageNav::Prev)
                && page == 0
                && total_pages > 1
            {
                tx.focus_when_shown(keys.next, tx.focus_visible());
            }
        },
    );
    let next = style::list_action(
        keys.next,
        t("settings.usage.pageNext"),
        at_end,
        move |s, tx| {
            if let Some((page, total_pages)) = navigate(s, PageNav::Next)
                && page + 1 >= total_pages
                && total_pages > 1
            {
                tx.focus_when_shown(keys.prev, tx.focus_visible());
            }
        },
    );
    let last = style::list_action(
        keys.last,
        t("settings.usage.pageLast"),
        at_end,
        move |s, tx| {
            if let Some((_, total_pages)) = navigate(s, PageNav::Last)
                && total_pages > 1
            {
                tx.focus_when_shown(keys.prev, tx.focus_visible());
            }
        },
    );
    Some(style::list_footer(
        keys.footer,
        label,
        summary,
        [first, prev, next, last],
    ))
}
