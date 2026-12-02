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
use scan::{display_block_lines, escaped, scan_inline_run, standalone_display_blocks};
use std::borrow::Cow;
use std::ops::Range;

struct Replacement {
    range: Range<usize>,
    content: String,
}

#[derive(Default)]
struct Scan {
    runs: Vec<Range<usize>>,
    run: Option<Range<usize>>,
    opaque: Vec<Range<usize>>,
    elements: Vec<Range<usize>>,
    para_clean: Option<bool>,
    blocks: Vec<(Range<usize>, Vec<Range<usize>>)>,
}

impl Scan {
    fn end_run(&mut self) {
        if let Some(run) = self.run.take() {
            self.runs.push(run);
        }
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
    let mut code_depth = 0usize;
    let mut image_depth = 0usize;
    let mut quote_depth = 0usize;
    let mut list_depth = 0usize;
    let mut link = None;

    for (ev, r) in Parser::new_ext(source, options).into_offset_iter() {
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
                if let Some(clean) = &mut scan.para_clean {
                    *clean = false;
                }
                continue;
            }
            Event::End(TagEnd::Image) => {
                image_depth = image_depth.saturating_sub(1);
                continue;
            }
            _ if image_depth > 0 => continue,
            Event::Start(Tag::BlockQuote(_)) => {
                quote_depth += 1;
                scan.end_run();
                continue;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                quote_depth = quote_depth.saturating_sub(1);
                scan.end_run();
                continue;
            }
            Event::Start(Tag::List(_)) => {
                list_depth += 1;
                scan.end_run();
                continue;
            }
            Event::End(TagEnd::List(_)) => {
                list_depth = list_depth.saturating_sub(1);
                scan.end_run();
                continue;
            }
            _ => {}
        }

        let inline = match &ev {
            Event::Code(_) | Event::Html(_) => {
                scan.opaque.push(r.clone());
                if let Some(clean) = &mut scan.para_clean {
                    *clean = false;
                }
                true
            }
            Event::InlineHtml(_) => {
                scan.opaque.push(r.clone());
                true
            }
            Event::Start(Tag::Link {
                link_type: LinkType::Autolink | LinkType::Email,
                ..
            }) => {
                scan.opaque.push(r.clone());
                if let Some(clean) = &mut scan.para_clean {
                    *clean = false;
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
            Event::Start(Tag::Paragraph) => {
                if quote_depth == 0 && list_depth == 0 {
                    scan.para_clean = Some(true);
                }
                false
            }
            Event::End(TagEnd::Paragraph) => {
                scan.end_run();
                if scan.para_clean.take() == Some(true)
                    && let Some(lines) = display_block_lines(source, r.clone())
                {
                    scan.blocks.push((r, lines));
                }
                continue;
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

    let mut replacements = standalone_display_blocks(source, options);
    for (range, lines) in &scan.blocks {
        let tex = lines
            .iter()
            .map(|line| source[line.clone()].trim())
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let rendered = format_math_multiline(&tex);
        if !rendered.is_empty() {
            let mut content = fenced_math_block(&rendered);
            if range.end < source.len() && !source[range.end..].starts_with(['\n', '\r']) {
                content.push('\n');
            }
            replacements.push(Replacement {
                range: range.clone(),
                content,
            });
        }
    }

    let mut inline_spans = Vec::new();
    for run in scan.runs {
        if !scan
            .blocks
            .iter()
            .any(|(block, _)| block.start <= run.start && run.end <= block.end)
        {
            scan_inline_run(source, run, &scan.opaque, &mut inline_spans);
        }
    }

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
