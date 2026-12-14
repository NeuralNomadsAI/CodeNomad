//! Currency-safe inline and display math normalization for Markdown prose.
//!
//! Delimiter rules follow OpenCode's marked/KaTeX conventions so monetary amounts
//! (`$5`, `$10.00`, `$0.60 to $12.50`, `$5.00/$6.00`, `0,04 $US`), shell variables
//! (`$HOME/$USER`), escaped `\$`, code spans and fenced code blocks stay untouched.
mod format;
mod scan;
mod symbols;
#[cfg(test)]
mod tests;

pub(crate) use format::format_math;

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use scan::escaped;
use std::borrow::Cow;
use std::ops::Range;

struct Replacement {
    range: Range<usize>,
    content: String,
}

struct HtmlCode {
    name: &'static str,
    depth: usize,
    start: usize,
}

#[derive(Default)]
struct Scan {
    runs: Vec<Range<usize>>,
    run: Option<Range<usize>>,
    opaque: Vec<Range<usize>>,
    elements: Vec<Range<usize>>,
}

impl Scan {
    fn end_run(&mut self) {
        if let Some(run) = self.run.take() {
            self.runs.push(run);
        }
    }
}

#[derive(Default)]
pub(crate) struct DisplayScan {
    protected: Vec<Range<usize>>,
    html_code: Option<HtmlCode>,
    paragraphs: Vec<Range<usize>>,
    containers: usize,
}

impl DisplayScan {
    // Links and images arrive at their opening event, HTML code at its closing
    // event. Keep the outer span in either nesting order.
    fn protect(&mut self, mut span: Range<usize>) {
        while let Some(last) = self.protected.last()
            && last.end > span.start
        {
            span.start = span.start.min(last.start);
            span.end = span.end.max(last.end);
            self.protected.pop();
        }
        self.protected.push(span);
    }

    // Both callers feed their existing CommonMark pass. Report a completed HTML
    // span so the inline math scan can protect its contents too.
    pub(crate) fn observe(
        &mut self,
        event: &Event<'_>,
        range: &Range<usize>,
    ) -> Option<Range<usize>> {
        match event {
            Event::Start(Tag::BlockQuote(_) | Tag::List(_)) => self.containers += 1,
            Event::End(TagEnd::BlockQuote(_) | TagEnd::List(_)) => {
                self.containers = self.containers.saturating_sub(1);
            }
            Event::End(TagEnd::Paragraph) => {
                self.html_code = None;
                if self.containers == 0 {
                    self.paragraphs.push(range.clone());
                }
            }
            Event::Start(Tag::CodeBlock(_) | Tag::HtmlBlock) => {
                self.html_code = None;
                self.protect(range.clone());
            }
            Event::Code(_) | Event::Start(Tag::Image { .. } | Tag::Link { .. }) => {
                self.protect(range.clone());
            }
            Event::InlineHtml(tag) => return self.inline_html(tag, range),
            Event::End(TagEnd::Heading(_) | TagEnd::TableCell | TagEnd::Item) => {
                self.html_code = None;
            }
            _ => {}
        }
        None
    }

    fn inline_html(&mut self, tag: &str, range: &Range<usize>) -> Option<Range<usize>> {
        // CommonMark emits the two tags separately, with ordinary text between them.
        let tag = tag.trim_end_matches('>').trim_end();
        if let Some(close) = tag.strip_prefix("</")
            && let Some(active) = &mut self.html_code
            && close.eq_ignore_ascii_case(active.name)
        {
            active.depth -= 1;
            if active.depth == 0 {
                let span = active.start..range.end;
                self.html_code = None;
                self.protect(span.clone());
                return Some(span);
            }
        } else if !tag.ends_with('/')
            && let Some(open) = tag
                .strip_prefix('<')
                .and_then(|s| s.split_ascii_whitespace().next())
            && let Some(name) = ["code", "kbd"]
                .into_iter()
                .find(|name| open.eq_ignore_ascii_case(name))
        {
            let active = self.html_code.get_or_insert(HtmlCode {
                name,
                depth: 0,
                start: range.start,
            });
            if active.name == name {
                active.depth += 1;
            }
        }
        None
    }
}

/// Normalize inline (`$...$`, `\(...\)`, single-line `$$...$$`) and display (`$$...$$`, `\[...\]`)
/// math into clean Unicode math while preserving code, HTML, images and monetary `$` text.
pub(crate) fn rewrite(source: &str) -> Cow<'_, str> {
    if !source.contains('$') && !source.contains("\\(") && !source.contains("\\[") {
        return Cow::Borrowed(source);
    }

    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut scan = Scan::default();
    let mut display = DisplayScan::default();
    let mut code_depth = 0usize;
    let mut image_depth = 0usize;
    let mut link = None;

    for (ev, r) in Parser::new_ext(source, options).into_offset_iter() {
        let html_span = if image_depth == 0 {
            display.observe(&ev, &r)
        } else {
            None
        };
        match &ev {
            Event::Start(Tag::CodeBlock(_)) => {
                code_depth += 1;
                scan.end_run();
                continue;
            }
            Event::End(TagEnd::CodeBlock) => {
                code_depth = code_depth.saturating_sub(1);
                continue;
            }
            _ if code_depth > 0 => continue,
            Event::Start(Tag::Image { .. }) => {
                image_depth += 1;
                scan.opaque.push(r.clone());
                continue;
            }
            Event::End(TagEnd::Image) => {
                image_depth = image_depth.saturating_sub(1);
                continue;
            }
            _ if image_depth > 0 => continue,
            _ => {}
        }

        let inline = match &ev {
            Event::Code(_)
            | Event::Html(_)
            | Event::Start(Tag::Link {
                link_type: LinkType::Autolink | LinkType::Email,
                ..
            }) => {
                scan.opaque.push(r.clone());
                true
            }
            Event::InlineHtml(_) => {
                if let Some(span) = html_span {
                    while scan
                        .opaque
                        .last()
                        .is_some_and(|inner| inner.start >= span.start)
                    {
                        scan.opaque.pop();
                    }
                    scan.opaque.push(span);
                } else {
                    scan.opaque.push(r.clone());
                }
                true
            }
            Event::Start(Tag::Link { .. }) => {
                link = Some((r.start + 1, r.end));
                scan.elements.push(r.clone());
                true
            }
            Event::End(TagEnd::Link) => {
                if let Some((label_end, link_end)) = link.take() {
                    scan.opaque.push(label_end..link_end);
                }
                true
            }
            Event::Start(Tag::Emphasis | Tag::Strong | Tag::Strikethrough) => {
                scan.elements.push(r.clone());
                true
            }
            Event::End(TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough) => true,
            Event::Text(_) | Event::SoftBreak | Event::HardBreak | Event::FootnoteReference(_) => {
                if let Some((label_end, _)) = &mut link {
                    *label_end = (*label_end).max(r.end);
                }
                true
            }
            _ => false,
        };

        if inline {
            let mut start = r.start;
            if start > 0
                && source.as_bytes().get(start) == Some(&b'(')
                && source.as_bytes()[start - 1] == b'\\'
                && !escaped(source.as_bytes(), start - 1)
            {
                start -= 1;
            }
            scan.run = Some(
                scan.run
                    .map_or(start..r.end, |run| run.start.min(start)..run.end.max(r.end)),
            );
        } else {
            scan.end_run();
        }
    }
    scan.end_run();
    scan.opaque.sort_by_key(|r| (r.start, r.end));

    let pairs = display.pairs(source);
    let mut inline_spans = Vec::new();
    for run in scan.runs {
        pairs.scan_inline(source, run, &scan.opaque, &mut inline_spans);
    }
    let mut replacements = pairs.render(source);

    let apart = |a: &Range<usize>, b: &Range<usize>| a.end <= b.start || b.end <= a.start;
    let holds = |a: &Range<usize>, b: &Range<usize>| a.start <= b.start && b.end <= a.end;
    inline_spans.retain(|span| {
        scan.elements
            .iter()
            .all(|el| apart(span, el) || holds(span, el) || holds(el, span))
    });

    for span in inline_spans {
        let raw = &source[span.clone()];
        let inner = strip_delimiters(raw);
        let rendered = format_math(inner);
        if !rendered.is_empty() {
            replacements.push(Replacement {
                range: span,
                content: inline_code_span(&rendered),
            });
        }
    }

    if replacements.is_empty() {
        return Cow::Borrowed(source);
    }

    replacements.sort_by_key(|item| item.range.start);
    let mut out = String::with_capacity(source.len());
    let mut last = 0usize;
    for rep in replacements {
        if rep.range.start < last || rep.range.end > source.len() {
            continue;
        }
        out.push_str(&source[last..rep.range.start]);
        out.push_str(&rep.content);
        last = rep.range.end;
    }
    out.push_str(&source[last..]);
    Cow::Owned(out)
}

fn strip_delimiters(raw: &str) -> &str {
    if let Some(inner) = raw.strip_prefix("$$").and_then(|s| s.strip_suffix("$$")) {
        inner.trim()
    } else if let Some(inner) = raw.strip_prefix("\\(").and_then(|s| s.strip_suffix("\\)")) {
        inner.trim()
    } else if let Some(inner) = raw.strip_prefix('$').and_then(|s| s.strip_suffix('$')) {
        inner.trim()
    } else {
        raw.trim()
    }
}

fn inline_code_span(text: &str) -> String {
    let mut max_run = 0usize;
    let mut cur = 0usize;
    for b in text.bytes() {
        if b == b'`' {
            cur += 1;
            max_run = max_run.max(cur);
        } else {
            cur = 0;
        }
    }
    let ticks = "`".repeat(max_run + 1);
    let pad = text.starts_with('`')
        || text.ends_with('`')
        || text.starts_with(' ')
        || text.ends_with(' ');
    if pad {
        format!("{ticks} {text} {ticks}")
    } else {
        format!("{ticks}{text}{ticks}")
    }
}

fn fenced_math_block(text: &str) -> String {
    let mut max_run = 2usize;
    let mut cur = 0usize;
    for b in text.bytes() {
        if b == b'`' {
            cur += 1;
            max_run = max_run.max(cur);
        } else {
            cur = 0;
        }
    }
    let fence = "`".repeat(max_run + 1);
    format!("{fence}math\n{text}\n{fence}")
}

fn format_math_multiline(tex: &str) -> String {
    tex.lines()
        .map(format_math)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}
