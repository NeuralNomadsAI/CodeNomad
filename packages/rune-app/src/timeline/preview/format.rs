//! Bounded formatting for resident and cached timeline hover previews.
use super::{Marker, MarkerKind};
use crate::{State, strings::t, timeline::ToolPreview, transcript_state::Display};
use std::borrow::Cow;

pub(super) const MAX_UNITS: usize = 4096;

pub(super) fn utf16_len(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        text.encode_utf16().count()
    }
}

pub(super) fn excerpt_prefix(text: &str) -> &str {
    let text = &text[..text.floor_char_boundary(text.len().min(MAX_UNITS * 4))];
    let mut left = MAX_UNITS;
    let end: usize = text
        .chars()
        .scan((), |_, ch| {
            left = left.checked_sub(ch.len_utf16())?;
            Some(ch.len_utf8())
        })
        .sum();
    text[..end].trim()
}

pub(super) fn safe_fence(body: &str, lang: &str, max_units: usize) -> String {
    let bounded = Display::preview_prefix(body.trim_end(), max_units);
    if bounded.is_empty() {
        return String::new();
    }
    let (mut longest, mut run) = (0usize, 0usize);
    for b in bounded.bytes() {
        if b == b'`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat(longest.max(2) + 1);
    let opening = format!("{fence}{lang}\n");
    let closing = format!("\n{fence}");
    let overhead = utf16_len(&opening).saturating_add(utf16_len(&closing));
    if overhead >= max_units {
        return bounded.to_owned();
    }
    let inner = Display::preview_prefix(bounded, max_units.saturating_sub(overhead));
    format!("{opening}{inner}{closing}")
}

fn sanitize_tool_name(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '\\' | '*' | '`' | '_'))
        .collect()
}

fn sanitize_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for ch in text.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !out.is_empty() {
                space = true;
            }
            continue;
        }
        if matches!(ch, '*' | '`') {
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(ch);
    }
    out
}

pub(super) fn format_subagent(agent: Option<&str>, prompt: &str, output: &str) -> String {
    let mut text = format!("**{}**", t("interruption.subagent"));
    if let Some(agent) = agent.map(sanitize_inline).filter(|a| !a.is_empty()) {
        text.push_str(" · ");
        text.push_str(&agent);
    }
    let mut remaining = MAX_UNITS.saturating_sub(utf16_len(&text));
    for (key, value, reserve) in [
        (
            "toolCall.task.sections.prompt",
            prompt,
            !output.trim().is_empty(),
        ),
        ("toolCall.task.sections.output", output, false),
    ] {
        let heading = format!("\n\n**{}**\n\n", t(key));
        let heading_units = utf16_len(&heading);
        let budget = if reserve { remaining / 2 } else { remaining };
        let value = Display::preview_prefix(value, budget.saturating_sub(heading_units)).trim();
        if !value.is_empty() && heading_units <= remaining {
            text.push_str(&heading);
            text.push_str(value);
            remaining = remaining.saturating_sub(heading_units.saturating_add(utf16_len(value)));
        }
    }
    text
}

pub(super) fn format_tool(
    name: &str,
    detail: Option<&str>,
    body: &str,
    fenced_lang: Option<&str>,
) -> String {
    let clean = sanitize_tool_name(name.trim());
    let mut text = if clean.is_empty() {
        String::new()
    } else {
        format!("**{clean}**")
    };
    if let Some(detail) = detail.map(sanitize_inline).filter(|d| !d.is_empty()) {
        let sep = if text.is_empty() { "" } else { " · " };
        let remain = MAX_UNITS.saturating_sub(utf16_len(&text).saturating_add(utf16_len(sep)));
        let shown = Display::preview_prefix(&detail, remain).trim();
        if !shown.is_empty() {
            text.push_str(sep);
            text.push_str(shown);
        }
    }
    let body = body.trim_end();
    if !body.trim().is_empty() {
        let sep = if text.is_empty() { "" } else { "\n\n" };
        let remain = MAX_UNITS.saturating_sub(utf16_len(&text).saturating_add(utf16_len(sep)));
        if remain > 0 {
            let rendered = match fenced_lang {
                Some(lang) => safe_fence(body, lang, remain),
                None => Display::preview_prefix(body, remain).trim_end().to_owned(),
            };
            if !rendered.is_empty() {
                text.push_str(sep);
                text.push_str(&rendered);
            }
        }
    }
    text
}

pub(super) fn preview_text<'a>(s: &'a State, marker: &Marker) -> Option<Cow<'a, str>> {
    if marker.kind == MarkerKind::Reasoning {
        return None;
    }
    if let Some(row) = s.messages.iter().find(|row| row.id == marker.message) {
        return match marker.kind {
            MarkerKind::Tool => {
                Display::resident_tool_preview(s, row, marker.ordinal).and_then(|item| {
                    let text = match item {
                        ToolPreview::Subagent {
                            agent,
                            prompt,
                            output,
                        } => format_subagent(agent.as_deref(), &prompt, &output),
                        ToolPreview::Tool {
                            name,
                            detail,
                            body,
                            fenced_lang,
                        } => format_tool(&name, detail.as_deref(), &body, fenced_lang),
                    };
                    (!text.trim().is_empty()).then_some(Cow::Owned(text))
                })
            }
            kind => Display::preview_text_run(
                row,
                s.transcript_display.message_steps(&row.id),
                kind,
                marker.ordinal,
                marker.continued,
                MAX_UNITS,
            )
            .map(Cow::Owned),
        };
    }
    let t = &s.transcript_display.timeline;
    let entry = s
        .rail_excerpts
        .get(t.previews.cache_scope, &marker.message)?
        .0
        .as_ref()?;
    let text = match marker.kind {
        MarkerKind::Tool => {
            let tools = excerpt_prefix(&entry.tools);
            if tools.is_empty() && marker.tool.as_deref() == Some("shell") {
                excerpt_prefix(&entry.text)
            } else {
                tools
            }
        }
        MarkerKind::Reasoning => return None,
        _ => excerpt_prefix(&entry.text),
    };
    (!text.is_empty()).then_some(Cow::Borrowed(text))
}
