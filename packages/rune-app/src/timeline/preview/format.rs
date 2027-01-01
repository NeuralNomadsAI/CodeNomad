//! Bounded formatting for resident and cached timeline hover previews.
use super::{Marker, MarkerKind};
use crate::{State, strings::t, timeline::ToolPreview, transcript_state::Display};
use rune_theme_codenomad::{
    markdown,
    timeline::{self, preview as theme},
};
use std::borrow::Cow;

pub(super) const MAX_UNITS: usize = 4096;

pub(super) struct OwnedHeader {
    pub(super) icon: theme::HeaderIcon,
    pub(super) title: String,
    pub(super) detail: Option<String>,
    pub(super) chip: Option<String>,
}

impl OwnedHeader {
    pub(super) fn as_ref(&self) -> theme::Header<'_> {
        theme::Header {
            icon: self.icon,
            title: &self.title,
            detail: self.detail.as_deref(),
            chip: self.chip.as_deref(),
        }
    }
}

pub(super) struct PreviewContent<'a> {
    pub(super) header: Option<OwnedHeader>,
    pub(super) body: Cow<'a, str>,
}

impl PreviewContent<'_> {
    pub(super) fn header(&self) -> Option<theme::Header<'_>> {
        self.header.as_ref().map(OwnedHeader::as_ref)
    }
}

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
    if inner.is_empty() {
        return String::new();
    }
    format!("{opening}{inner}{closing}")
}

/// Collapses control and whitespace characters to single spaces without stripping punctuation.
fn single_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    }
    out
}

pub(super) fn format_subagent_body(prompt: &str, output: &str) -> String {
    let mut text = String::new();
    let mut remaining = MAX_UNITS;
    for (key, value, reserve) in [
        (
            "toolCall.task.sections.prompt",
            prompt,
            !output.trim().is_empty(),
        ),
        ("toolCall.task.sections.output", output, false),
    ] {
        let sep = if text.is_empty() { "" } else { "\n\n" };
        let heading = format!("{sep}**{}**\n\n", t(key));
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

pub(super) fn format_tool_body(files: &[String], body: &str, fenced_lang: Option<&str>) -> String {
    let mut text = String::new();
    for path in files {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            continue;
        }
        let sep = if text.is_empty() { "" } else { "\n" };
        let remain = MAX_UNITS.saturating_sub(
            utf16_len(&text)
                .saturating_add(utf16_len(sep))
                .saturating_add(2),
        );
        if remain == 0 {
            break;
        }
        let escaped = markdown::escape_inline(trimmed, remain);
        if escaped.is_empty() {
            break;
        }
        text.push_str(sep);
        text.push_str("- ");
        text.push_str(&escaped);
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

pub(super) fn preview_content<'a>(s: &'a State, marker: &Marker) -> Option<PreviewContent<'a>> {
    if marker.kind == MarkerKind::Reasoning {
        return None;
    }
    if let Some(row) = s.messages.iter().find(|row| row.id == marker.message) {
        return match marker.kind {
            MarkerKind::Tool => {
                Display::resident_tool_preview(s, row, marker.ordinal).map(|item| match item {
                    ToolPreview::Subagent {
                        agent,
                        prompt,
                        output,
                    } => {
                        let chip = agent.map(|a| single_line(&a)).filter(|a| !a.is_empty());
                        PreviewContent {
                            header: Some(OwnedHeader {
                                icon: &timeline::icons::BOT,
                                title: t("interruption.subagent").into(),
                                detail: None,
                                chip,
                            }),
                            body: Cow::Owned(format_subagent_body(&prompt, &output)),
                        }
                    }
                    ToolPreview::Tool {
                        icon_name,
                        name,
                        detail,
                        files,
                        body,
                        fenced_lang,
                    } => {
                        let title = single_line(&name);
                        let detail = detail.map(|d| single_line(&d)).filter(|d| !d.is_empty());
                        PreviewContent {
                            header: Some(OwnedHeader {
                                icon: timeline::tool_icon(Some(&icon_name)),
                                title,
                                detail,
                                chip: None,
                            }),
                            body: Cow::Owned(format_tool_body(&files, &body, fenced_lang)),
                        }
                    }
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
            .map(|text| PreviewContent {
                header: None,
                body: Cow::Owned(text),
            }),
        };
    }
    let tl = &s.transcript_display.timeline;
    let entry = s
        .rail_excerpts
        .get(tl.previews.cache_scope, &marker.message)?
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
    let header = (marker.kind == MarkerKind::Tool
        && marker
            .tool
            .as_deref()
            .is_some_and(Display::is_subagent_name))
    .then(|| OwnedHeader {
        icon: &timeline::icons::BOT,
        title: t("interruption.subagent").into(),
        detail: None,
        chip: None,
    });
    (!text.is_empty()).then_some(PreviewContent {
        header,
        body: Cow::Borrowed(text),
    })
}
