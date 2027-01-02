use crate::{
    Message, State,
    content::{Part, Usage},
    screen,
    strings::t,
};
use rune::El;
use rune_theme_codenomad::usage as theme;
use rune_theme_codenomad::{
    Space,
    layout::{self, Layout},
};
pub(crate) mod family;

fn non_blank(text: &str) -> bool {
    !text
        .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
        .is_empty()
}

fn text_part(part: &Part) -> bool {
    matches!(part, Part::Text(text) if non_blank(&text.text))
}

fn boundary(part: &Part) -> bool {
    text_part(part)
        || matches!(part, Part::File(file) if file.name.as_deref().is_some_and(|name| !name.is_empty()))
}

fn technical_part(part: &Part) -> bool {
    matches!(part, Part::Tool(_))
        || matches!(part, Part::Reasoning(reasoning) if reasoning.visible())
}

pub(super) fn last_text(row: &Message) -> Option<usize> {
    (row.role == "assistant" && row.usage.is_some())
        .then(|| row.parts.iter().rposition(text_part))
        .flatten()
}

// Visual runs can contain only usage-blank text. Before the first filtered
// part the broker leaves ordinals implicit, so count those runs as anchors do.
fn first_answer_run(parts: &[Part]) -> Option<usize> {
    let mut run = 0;
    let mut in_text = false;
    for part in parts {
        if let Part::Text(text) = part {
            if non_blank(&text.text) {
                return Some(text.text_run_ordinal.unwrap_or(run));
            }
            in_text |= !text.text.trim().is_empty();
        } else if in_text && technical_part(part) {
            run += 1;
            in_text = false;
        }
    }
    None
}

fn response_total_in(
    s: &State,
    rows: &[crate::history::Row],
    index: usize,
    final_text: usize,
) -> Option<Usage> {
    let row = rows.get(index)?;
    let mut usage = row.usage?;
    // Filtering may have removed the separator between two answers.
    if let Some(Part::Text(text)) = row.parts.get(final_text)
        && let Some(run) = text.text_run_ordinal
        && run > 0
        && first_answer_run(&row.parts[..final_text]).is_some_and(|first| first < run)
    {
        return Some(usage);
    }
    for (i, row) in rows[..=index].iter().enumerate().rev() {
        if row.starts_usage_turn() {
            break;
        }
        if row.role != "assistant" {
            continue;
        }
        // A step too large to be sent leaves the sum unknown, as on the server.
        if row.parts.contains(&Part::TooLarge) {
            return None;
        }
        let parts = row.display_parts();
        let projection = row.projection();
        if i == index && projection.is_some_and(|p| p.separated_answer) {
            break;
        }
        if i != index && parts.is_empty() && non_blank(&row.body) {
            break;
        }
        let (head, tail) = super::transcript::part_window(
            parts.len(),
            s.transcript_display.steps(&format!("parts-gap-{}", row.id)),
        );
        let mut end = if i == index {
            final_text.min(parts.len())
        } else {
            parts.len()
        };
        // Solid starts technical cleanup from the first part of the content block containing
        // the final text fragment, so consecutive text/file parts stay inside one answer block.
        if i == index {
            while end > 0 && !(head..tail).contains(&(end - 1)) && !technical_part(&parts[end - 1])
            {
                end -= 1;
            }
        }
        let hidden = projection.and_then(|p| p.hidden_technical_after);
        // Any file before this answer's block bounds it. On earlier steps only
        // the work following the last named file can contribute.
        let file = projection.and_then(|p| {
            let (first, last) = p.named_file_bounds?;
            if i == index {
                (first < end).then_some(first)
            } else {
                Some(last)
            }
        });
        let mut technical = hidden == Some(end);
        let mut reasoning = false;
        let mut stop = file.is_some();
        for at in (file.unwrap_or(0)..end).rev() {
            let part = &parts[at];
            if (head..tail).contains(&at) || boundary(part) {
                stop = true;
                break;
            }
            technical |= technical_part(part) || hidden == Some(at);
            reasoning |= matches!(part, Part::Reasoning(_));
        }
        if i != index
            && (technical || (!stop && reasoning))
            && let Some(previous) = row.usage
        {
            usage = usage.plus(previous);
        }
        if stop {
            break;
        }
        // A step can carry skipped usage even without work of its own.
        if let Some(p) = projection {
            usage = usage.plus(p.prior);
            if p.prior_turn_complete {
                break;
            }
        }
    }
    Some(usage)
}

pub(super) fn message_in(
    s: &State,
    rows: &[crate::history::Row],
    index: usize,
    final_text: usize,
) -> Option<El> {
    let visibility = crate::settings::message_usage_visibility(s);
    if visibility == "hidden" {
        return None;
    }
    let usage = response_total_in(s, rows, index, final_text)?;
    let key = format!("message-usage-{}", rows.get(index)?.id);
    Some(disclosure(
        s,
        key,
        usage,
        false,
        visibility == "expanded",
        false,
    ))
}

#[cfg(test)]
fn response_total(s: &State, index: usize, final_text: usize) -> Option<Usage> {
    response_total_in(s, &s.messages, index, final_text)
}

#[cfg(test)]
fn message(s: &State, index: usize, final_text: usize) -> Option<El> {
    message_in(s, &s.messages, index, final_text)
}

fn session_usage(s: &State) -> Option<(Usage, bool)> {
    if s.screen.is_launcher() {
        return None;
    }
    let agent = s.agent.as_ref()?;
    let mut usage = agent.usage.unwrap_or_default();
    let included = agent.current.as_ref().is_some_and(|model| {
        model["providerID"]
            .as_str()
            .zip(model["id"].as_str())
            .is_some_and(|(provider, id)| agent.includes_cost(provider, id))
    });
    if included {
        usage.cost = 0.0;
    }
    Some((usage, included))
}

fn session_cost(usage: Usage, included: bool) -> (&'static str, String, String) {
    let label = t("contextUsagePanel.labels.cost");
    if included {
        let value = t("contextUsagePanel.included");
        (label, value.into(), value.into())
    } else {
        money(label, usage.cost, true)
    }
}

/// Compact session token chips rendered directly on the `Tokens` section title line.
/// Collapsed shows Input / Output / Cost; expanded adds Reasoning.
pub(crate) fn session_header_chips(s: &State, expanded: bool) -> Option<(Vec<El>, String)> {
    let (usage, included) = session_usage(s)?;
    let mut entries = vec![
        token("input", usage.input, true),
        token("output", usage.output, true),
    ];
    if expanded {
        entries.push(token("reasoning", usage.reasoning, true));
    }
    entries.push(session_cost(usage, included));
    let summary = entries
        .iter()
        .map(|(label, _, full)| format!("{label}: {full}"))
        .collect::<Vec<_>>()
        .join(" · ");
    let chips = entries
        .into_iter()
        .enumerate()
        .map(|(idx, (name, value, full))| {
            theme::metric(name, &value, &full).key(format!("status-session-usage-chip-{idx}"))
        })
        .collect();
    Some((chips, summary))
}

/// Thread total metrics rendered inside the `Tokens` accordion body only when the
/// session has child/descendant sessions, or when loading thread totals failed.
/// Returns `None` for standalone or loading sessions.
pub(crate) fn session_thread_body(s: &State) -> Option<El> {
    let (usage, _included) = session_usage(s)?;
    let agent = s.agent.as_ref()?;
    let totals = &s.transcript_display.usage_family;
    let total_row = totals
        .including(usage, |provider, id| agent.includes_cost(provider, id))
        .map(|(total, complete)| {
            let mut block = rune::col().full_width().separate(Space::Xs);
            if !complete {
                block = block.child(theme::status_note(t("contextUsagePanel.partialTotal")));
            }
            let tokens = [
                counter(t("contextUsagePanel.labels.totalInput"), total.input),
                counter(t("contextUsagePanel.labels.totalOutput"), total.output),
                counter(
                    t("contextUsagePanel.labels.totalReasoning"),
                    total.reasoning,
                ),
                money(t("contextUsagePanel.labels.totalCost"), total.cost, true),
            ];
            block.child(
                rune_theme_codenomad::layout::action_row()
                    .key("status-thread-usage")
                    .children(
                        tokens
                            .into_iter()
                            .map(|(name, value, full)| theme::metric(name, &value, &full)),
                    ),
            )
        });
    let mut parts: Vec<El> = Vec::new();
    if let Some(row) = total_row {
        parts.push(row);
    }
    if totals.failed && !totals.loading() {
        parts.push(
            layout::action_row()
                .child(theme::status_note(t("contextUsagePanel.totalUnavailable")))
                .child(layout::button(
                    t("sessionList.loadError.retry"),
                    false,
                    screen::action(&s.input_scope, |s| {
                        s.transcript_display.usage_family.refresh()
                    }),
                )),
        );
    }
    if parts.is_empty() {
        None
    } else {
        Some(rune::col().full_width().separate(Space::Sm).children(parts))
    }
}

fn disclosure(
    s: &State,
    key: String,
    usage: Usage,
    session: bool,
    open: bool,
    included: bool,
) -> El {
    let expanded = if session {
        s.transcript_display.toggled(&key)
    } else {
        s.transcript_display.expanded(&key, open)
    };
    let toggle = key.clone();
    let mut entries = vec![
        token("input", usage.input, session),
        token("output", usage.output, session),
    ];
    if expanded {
        entries.push(token("reasoning", usage.reasoning, session));
        if !session {
            entries.push(token("cacheRead", usage.cache_read, false));
            entries.push(token("cacheWrite", usage.cache_write, false));
        }
    }
    let cost_label = t(if session {
        "contextUsagePanel.labels.cost"
    } else {
        "messageBlock.usage.cost"
    });
    entries.push(if included {
        let value = t("contextUsagePanel.included");
        (cost_label, value.into(), value.into())
    } else {
        money(cost_label, usage.cost, session)
    });
    let label = t(if expanded {
        "messageBlock.usage.collapseAriaLabel"
    } else {
        "messageBlock.usage.expandAriaLabel"
    });
    let title = session.then(|| t("instanceShell.rightPanel.sections.tokens"));
    let detail = entries
        .iter()
        .map(|(label, _, full)| format!("{label}: {full}"))
        .collect::<Vec<_>>()
        .join(", ");
    let accessible = if let Some(title) = title {
        format!("{title}. {label}. {detail}")
    } else {
        format!("{label}. {detail}")
    };
    let metrics: Vec<_> = entries
        .iter()
        .map(|(label, value, full)| theme::Metric { label, value, full })
        .collect();
    theme::disclosure(
        &key,
        &accessible,
        title,
        expanded,
        &metrics,
        screen::action(&s.input_scope, move |s| {
            if session {
                super::actions::Display::toggle(s, &toggle);
            } else {
                super::actions::Display::set_expanded(s, &toggle, !expanded);
            }
        }),
    )
}

fn token(kind: &str, count: u64, session: bool) -> (&'static str, String, String) {
    let prefix = if session && kind != "reasoning" {
        "contextUsagePanel.labels"
    } else {
        "messageBlock.usage"
    };
    counter(t(&format!("{prefix}.{kind}")), count)
}

fn money(label: &'static str, cost: f64, session: bool) -> (&'static str, String, String) {
    let value = theme::numbers::fixed_usd(cost, !session);
    (label, value.clone(), value)
}

fn counter(label: &'static str, count: u64) -> (&'static str, String, String) {
    let locale = crate::strings::format_locale();
    (
        label,
        theme::numbers::compact(locale, count),
        theme::numbers::exact(locale, count),
    )
}

#[cfg(test)]
mod tests;
