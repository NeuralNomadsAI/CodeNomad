//! Currency-safe inline and display math normalization for Markdown prose.
//!
//! Delimiter rules follow OpenCode's marked/KaTeX conventions so monetary amounts
//! (`$5`, `$10.00`, `$0.60 to $12.50`, `$5.00/$6.00`, `0,04 $US`), shell variables
//! (`$HOME/$USER`), escaped `\$`, code spans and fenced code blocks stay untouched.
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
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

fn standalone_display_blocks(source: &str, options: Options) -> Vec<Replacement> {
    if !source.contains("$$\n") && !source.contains("$$\r\n") && !source.contains("\\[") {
        return Vec::new();
    }
    let code: Vec<_> = Parser::new_ext(source, options)
        .into_offset_iter()
        .filter_map(|(event, range)| {
            matches!(event, Event::Start(Tag::CodeBlock(_))).then_some(range)
        })
        .collect();
    let mut blocks = Vec::new();
    let mut opener: Option<(usize, usize, &str)> = None;
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let candidate = code.partition_point(|range| range.end <= start);
        if code
            .get(candidate)
            .is_some_and(|range| range.start < offset)
        {
            opener = None;
            continue;
        }
        let delimiter = line.trim();
        if let Some((block_start, body_start, closer)) = opener {
            if delimiter == closer {
                opener = None;
                let rendered = format_math_multiline(&source[body_start..start]);
                if !rendered.is_empty() {
                    let mut content = fenced_math_block(&rendered);
                    if offset < source.len() || line.ends_with('\n') {
                        content.push('\n');
                    }
                    blocks.push(Replacement {
                        range: block_start..offset,
                        content,
                    });
                }
            }
        } else if matches!(line.trim_end(), "$$" | "\\[") {
            let closer = if delimiter == "$$" { "$$" } else { "\\]" };
            opener = Some((start, offset, closer));
        }
    }
    blocks
}

fn display_block_lines(source: &str, range: Range<usize>) -> Option<Vec<Range<usize>>> {
    let start = range.start;
    let end = range.end;
    let whole = source.get(start..end)?.trim();
    let (open, close) = if whole.starts_with("$$") && whole.ends_with("$$") && whole.len() > 4 {
        ("$$", "$$")
    } else if whole.starts_with("\\[") && whole.ends_with("\\]") && whole.len() > 4 {
        ("\\[", "\\]")
    } else {
        return None;
    };

    // Reject single-line paragraphs with two separate `$$...$$` spans like `$$a$$ and $$b$$`.
    let inner = whole.strip_prefix(open)?.strip_suffix(close)?;
    if open == "$$" && inner.contains("$$") {
        return None;
    }
    if open == "\\[" && inner.contains("\\]") {
        return None;
    }
    if inner.trim().is_empty() {
        return None;
    }

    let inner_start = start + (source[start..end].find(open)? + open.len());
    let inner_end = inner_start + inner.len();
    let mut lines = Vec::new();
    let mut cursor = inner_start;
    for line in source[inner_start..inner_end].split('\n') {
        let next = cursor + line.len();
        lines.push(cursor..next);
        cursor = (next + 1).min(inner_end);
    }
    Some(lines)
}

fn scan_inline_run(
    src: &str,
    run: Range<usize>,
    opaque: &[Range<usize>],
    out: &mut Vec<Range<usize>>,
) {
    let s = src.as_bytes();
    let end = run.end;
    let mut i = run.start;
    let mut next = opaque.partition_point(|o| o.end <= i);
    let mut no_close = 0usize;
    while i < end {
        while opaque.get(next).is_some_and(|o| o.end <= i) {
            next += 1;
        }
        if let Some(o) = opaque.get(next).filter(|o| o.start <= i) {
            i = o.end;
            continue;
        }
        if i == run.start && escaped(s, i) {
            i += 1;
            continue;
        }
        let found = match s[i] {
            b'\\' if s.get(i + 1) == Some(&b'(') && i + 2 <= no_close => None,
            b'\\' if s.get(i + 1) == Some(&b'(') => paren_at(s, i, end).unwrap_or_else(|stop| {
                no_close = stop;
                None
            }),
            b'\\' => {
                i += if s.get(i + 1).is_some_and(u8::is_ascii_punctuation) {
                    2
                } else {
                    1
                };
                continue;
            }
            b'$' if s.get(i + 1) == Some(&b'$') => display_inline_at(s, i, end),
            b'$' => inline_dollar_at(s, i, end),
            _ => None,
        };
        match found {
            Some(e) if !opaque.get(next).is_some_and(|o| o.start < e) => {
                out.push(i..e);
                i = e;
            }
            _ if s[i] == b'$' => {
                i += s[i..end].iter().take_while(|&&c| c == b'$').count();
            }
            _ => i += 1,
        }
    }
}

fn escaped(s: &[u8], i: usize) -> bool {
    s[..i].iter().rev().take_while(|&&c| c == b'\\').count() % 2 == 1
}

fn paren_at(s: &[u8], i: usize, end: usize) -> Result<Option<usize>, usize> {
    let mut j = i + 2;
    while j < end {
        match s[j] {
            b'\n' => return Err(j),
            b'\\' if s.get(j + 1) == Some(&b')') => {
                return Ok(s[i + 2..j]
                    .iter()
                    .any(|c| !c.is_ascii_whitespace())
                    .then_some(j + 2));
            }
            b'\\' => j += 2,
            _ => j += 1,
        }
    }
    Err(j)
}

fn display_inline_at(s: &[u8], i: usize, end: usize) -> Option<usize> {
    if s.get(i + 2) == Some(&b'$') {
        return None;
    }
    let mut j = i + 2;
    while j + 1 < end {
        match s[j] {
            b'\n' => return None,
            b'\\' if s[j + 1] == b'\n' => return None,
            b'\\' => j += 2,
            b'$' if s[j + 1] == b'$' => {
                let inner = &s[i + 2..j];
                return inner
                    .iter()
                    .any(|c| !c.is_ascii_whitespace())
                    .then_some(j + 2);
            }
            _ => j += 1,
        }
    }
    None
}

fn inline_dollar_at(s: &[u8], i: usize, end: usize) -> Option<usize> {
    if i > 0 && s[i - 1].is_ascii_alphanumeric() {
        return None;
    }
    let first = *s.get(i + 1)?;
    if first.is_ascii_whitespace() || first == b'$' {
        return None;
    }
    let mut j = i + 1;
    let mut solid = false;
    while j < end {
        match s[j] {
            b'\n' => return None,
            b'\\' => {
                let next = *s.get(j + 1).filter(|_| j + 1 < end)?;
                if next == b'\n' {
                    return None;
                }
                solid = !next.is_ascii_whitespace();
                j += 2;
            }
            b'$' => {
                let word = s
                    .get(j + 1)
                    .is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80);
                return (solid && !word).then_some(j + 1);
            }
            c => {
                solid = !c.is_ascii_whitespace();
                j += 1;
            }
        }
    }
    None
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

const MAX_MATH_DEPTH: usize = 64;

/// Convert common LaTeX math commands, fractions, roots, superscripts and subscripts into
/// readable Unicode math typography.
pub(crate) fn format_math(tex: &str) -> String {
    format_math_depth(tex, 0)
}

fn format_math_depth(tex: &str, depth: usize) -> String {
    if depth >= MAX_MATH_DEPTH {
        return tex.trim().to_owned();
    }
    let mut out = String::with_capacity(tex.len());
    let bytes = tex.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i += 1;
                if i >= bytes.len() {
                    break;
                }
                if !bytes[i].is_ascii_alphabetic() {
                    let Some(ch) = tex[i..].chars().next() else {
                        break;
                    };
                    match ch {
                        ',' | ';' | ':' | ' ' => push_space(&mut out),
                        '!' => {}
                        '\\' => out.push('\n'),
                        '{' | '}' | '$' | '%' | '#' | '_' | '&' => {
                            out.push(ch);
                        }
                        '|' => out.push('‖'),
                        _ => out.push(ch),
                    }
                    i += ch.len_utf8();
                    continue;
                }
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let cmd = &tex[start..i];
                match cmd {
                    "left" | "right" | "big" | "Big" | "bigg" | "Bigg" | "displaystyle"
                    | "textstyle" | "limits" | "nolimits" => {}
                    "quad" | "qquad" => push_space(&mut out),
                    "frac" | "dfrac" | "tfrac" | "cfrac" => {
                        let num = read_group(tex, &mut i)
                            .map(|g| format_math_depth(g, depth + 1))
                            .unwrap_or_default();
                        let den = read_group(tex, &mut i)
                            .map(|g| format_math_depth(g, depth + 1))
                            .unwrap_or_default();
                        let scripted = tex[i..].trim_start().starts_with(['^', '_']);
                        if scripted {
                            out.push('(');
                        }
                        if needs_parens(&num) {
                            out.push('(');
                            out.push_str(&num);
                            out.push(')');
                        } else {
                            out.push_str(&num);
                        }
                        out.push('/');
                        if needs_parens(&den) {
                            out.push('(');
                            out.push_str(&den);
                            out.push(')');
                        } else {
                            out.push_str(&den);
                        }
                        if scripted {
                            out.push(')');
                        }
                    }
                    "binom" | "dbinom" | "tbinom" => {
                        if let Some(n) = read_group(tex, &mut i)
                            && let Some(k) = read_group(tex, &mut i)
                        {
                            out.push_str("C(");
                            out.push_str(&format_math_depth(n, depth + 1));
                            out.push_str(", ");
                            out.push_str(&format_math_depth(k, depth + 1));
                            out.push(')');
                        }
                    }
                    "sqrt" => {
                        skip_spaces(bytes, &mut i);
                        if bytes.get(i) == Some(&b'[')
                            && let Some(end_bracket) = tex[i + 1..].find(']')
                        {
                            let deg =
                                format_math_depth(&tex[i + 1..i + 1 + end_bracket], depth + 1);
                            push_script(&mut out, &deg, true);
                            i += end_bracket + 2;
                        }
                        let arg = read_group(tex, &mut i)
                            .map(|g| format_math_depth(g, depth + 1))
                            .unwrap_or_default();
                        out.push('√');
                        if arg.chars().count() > 1 {
                            out.push('(');
                            out.push_str(&arg);
                            out.push(')');
                        } else {
                            out.push_str(&arg);
                        }
                    }
                    "text" | "textrm" | "mathrm" | "mathbf" | "mathit" | "mathsf" | "mathtt"
                    | "operatorname" | "mathcal" => {
                        if let Some(arg) = read_group(tex, &mut i) {
                            out.push_str(arg.trim());
                        }
                    }
                    "mathbb" => {
                        if let Some(arg) = read_group(tex, &mut i) {
                            for ch in arg.trim().chars() {
                                out.push(match ch {
                                    'R' => 'ℝ',
                                    'N' => 'ℕ',
                                    'Z' => 'ℤ',
                                    'Q' => 'ℚ',
                                    'C' => 'ℂ',
                                    'P' => 'ℙ',
                                    'E' => '𝔼',
                                    other => other,
                                });
                            }
                        }
                    }
                    "hat" | "bar" | "overline" | "tilde" | "vec" | "dot" => {
                        if let Some(arg) = read_group(tex, &mut i) {
                            let formatted = format_math_depth(arg, depth + 1);
                            out.push_str(&formatted);
                            if let Some(comb) = match cmd {
                                "hat" => Some('\u{0302}'),
                                "bar" | "overline" => Some('\u{0304}'),
                                "tilde" => Some('\u{0303}'),
                                "vec" => Some('\u{20D7}'),
                                "dot" => Some('\u{0307}'),
                                _ => None,
                            } && formatted.chars().count() == 1
                            {
                                out.push(comb);
                            }
                        }
                    }
                    _ => {
                        if let Some(sym) = latex_symbol(cmd) {
                            out.push_str(sym);
                        } else {
                            out.push_str(&tex[start - 1..i]);
                        }
                    }
                }
            }
            b'^' | b'_' => {
                let sup = bytes[i] == b'^';
                i += 1;
                if let Some(arg) = read_group(tex, &mut i) {
                    let formatted = format_math_depth(arg, depth + 1);
                    push_script(&mut out, &formatted, sup);
                }
            }
            b'{' => {
                if let Some(group) = read_group(tex, &mut i) {
                    let group = format_math_depth(group, depth + 1);
                    if group.chars().count() > 1 && tex[i..].trim_start().starts_with(['^', '_']) {
                        out.push('(');
                        out.push_str(&group);
                        out.push(')');
                    } else {
                        out.push_str(&group);
                    }
                }
            }
            b'}' => {
                i += 1;
            }
            b' ' | b'\t' | b'\r' | b'\n' => {
                push_space(&mut out);
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
            }
            _ => {
                let ch = tex[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out.trim().to_owned()
}

fn skip_spaces(bytes: &[u8], i: &mut usize) {
    while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

fn read_group<'a>(tex: &'a str, i: &mut usize) -> Option<&'a str> {
    let bytes = tex.as_bytes();
    skip_spaces(bytes, i);
    if *i >= bytes.len() {
        return None;
    }
    if bytes[*i] == b'{' {
        let start = *i + 1;
        let mut depth = 1usize;
        *i = start;
        while *i < bytes.len() {
            match bytes[*i] {
                b'\\' => {
                    *i += 1;
                    if let Some(ch) = tex[*i..].chars().next() {
                        *i += ch.len_utf8();
                    }
                }
                b'{' => {
                    depth += 1;
                    *i += 1;
                }
                b'}' => {
                    depth -= 1;
                    let end = *i;
                    *i += 1;
                    if depth == 0 {
                        return Some(&tex[start..end]);
                    }
                }
                _ => {
                    if let Some(ch) = tex[*i..].chars().next() {
                        *i += ch.len_utf8();
                    } else {
                        break;
                    }
                }
            }
        }
        return Some(&tex[start..]);
    }
    if bytes[*i] == b'\\' {
        let start = *i;
        *i += 1;
        if *i < bytes.len() && bytes[*i].is_ascii_alphabetic() {
            while *i < bytes.len() && bytes[*i].is_ascii_alphabetic() {
                *i += 1;
            }
        } else if let Some(ch) = tex[*i..].chars().next() {
            *i += ch.len_utf8();
        }
        return Some(&tex[start..*i]);
    }
    let ch = tex[*i..].chars().next()?;
    let start = *i;
    *i += ch.len_utf8();
    Some(&tex[start..*i])
}

fn needs_parens(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut depth = 0usize;
    for ch in trimmed.chars() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            ' ' | '+' | '-' | '=' if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

fn push_space(out: &mut String) {
    if !out.is_empty() && !out.ends_with([' ', '\n', '(']) {
        out.push(' ');
    }
}

fn push_script(out: &mut String, text: &str, sup: bool) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let mapped: Option<String> = trimmed
        .chars()
        .map(|c| if sup { superscript(c) } else { subscript(c) })
        .collect();
    if let Some(unicode) = mapped {
        out.push_str(&unicode);
    } else {
        out.push(if sup { '^' } else { '_' });
        if trimmed.chars().count() > 1 {
            out.push('(');
            out.push_str(trimmed);
            out.push(')');
        } else {
            out.push_str(trimmed);
        }
    }
}

fn superscript(c: char) -> Option<char> {
    Some(match c {
        '0' => '⁰',
        '1' => '¹',
        '2' => '²',
        '3' => '³',
        '4' => '⁴',
        '5' => '⁵',
        '6' => '⁶',
        '7' => '⁷',
        '8' => '⁸',
        '9' => '⁹',
        '+' => '⁺',
        '-' | '−' => '⁻',
        '=' => '⁼',
        '(' => '⁽',
        ')' => '⁾',
        'n' => 'ⁿ',
        'i' => 'ⁱ',
        _ => return None,
    })
}

fn subscript(c: char) -> Option<char> {
    Some(match c {
        '0' => '₀',
        '1' => '₁',
        '2' => '₂',
        '3' => '₃',
        '4' => '₄',
        '5' => '₅',
        '6' => '₆',
        '7' => '₇',
        '8' => '₈',
        '9' => '₉',
        '+' => '₊',
        '-' | '−' => '₋',
        '=' => '₌',
        '(' => '₍',
        ')' => '₎',
        'a' => 'ₐ',
        'e' => 'ₑ',
        'h' => 'ₕ',
        'i' => 'ᵢ',
        'j' => 'ⱼ',
        'k' => 'ₖ',
        'l' => 'ₗ',
        'm' => 'ₘ',
        'n' => 'ₙ',
        'o' => 'ₒ',
        'p' => 'ₚ',
        'r' => 'ᵣ',
        's' => 'ₛ',
        't' => 'ₜ',
        'u' => 'ᵤ',
        'v' => 'ᵥ',
        'x' => 'ₓ',
        _ => return None,
    })
}

fn latex_symbol(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        // Greek lowercase
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" | "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" | "vartheta" => "θ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" | "varpi" => "π",
        "rho" | "varrho" => "ρ",
        "sigma" | "varsigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" | "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        // Greek uppercase
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Upsilon" => "Υ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        // Operators & relations
        "sum" => "∑",
        "prod" => "∏",
        "int" => "∫",
        "iint" => "∬",
        "iiint" => "∭",
        "oint" => "∮",
        "infty" => "∞",
        "partial" => "∂",
        "nabla" => "∇",
        "pm" => "±",
        "mp" => "∓",
        "times" => "×",
        "div" => "÷",
        "cdot" => "·",
        "circ" => "∘",
        "star" => "⋆",
        "ast" => "∗",
        "le" | "leq" => "≤",
        "ge" | "geq" => "≥",
        "neq" | "ne" => "≠",
        "approx" => "≈",
        "equiv" => "≡",
        "sim" => "∼",
        "simeq" => "≃",
        "cong" => "≅",
        "propto" => "∝",
        "ll" => "≪",
        "gg" => "≫",
        // Logic & sets
        "forall" => "∀",
        "exists" => "∃",
        "nexists" => "∄",
        "neg" | "lnot" => "¬",
        "land" | "wedge" => "∧",
        "lor" | "vee" => "∨",
        "in" => "∈",
        "notin" => "∉",
        "ni" => "∋",
        "subset" => "⊂",
        "subseteq" => "⊆",
        "supset" => "⊃",
        "supseteq" => "⊇",
        "cup" => "∪",
        "cap" => "∩",
        "emptyset" | "varnothing" => "∅",
        "setminus" => "∖",
        // Arrows
        "to" | "rightarrow" => "→",
        "leftarrow" | "gets" => "←",
        "leftrightarrow" => "↔",
        "Rightarrow" | "implies" => "⇒",
        "Leftarrow" => "⇐",
        "Leftrightarrow" | "iff" => "⇔",
        "mapsto" => "↦",
        "uparrow" => "↑",
        "downarrow" => "↓",
        // Misc
        "ldots" | "dots" => "…",
        "cdots" => "⋯",
        "vdots" => "⋮",
        "ddots" => "⋱",
        "prime" => "′",
        "deg" | "degree" => "°",
        "angle" => "∠",
        "perp" => "⊥",
        "parallel" => "∥",
        "therefore" => "∴",
        "because" => "∵",
        "langle" => "⟨",
        "rangle" => "⟩",
        "lfloor" => "⌊",
        "rfloor" => "⌋",
        "lceil" => "⌈",
        "rceil" => "⌉",
        "sin" => "sin",
        "cos" => "cos",
        "tan" => "tan",
        "log" => "log",
        "ln" => "ln",
        "exp" => "exp",
        "lim" => "lim",
        "min" => "min",
        "max" => "max",
        "sup" => "sup",
        "inf" => "inf",
        "det" => "det",
        "mod" | "bmod" => "mod",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_inline_and_display_math_cleanly() {
        assert_eq!(
            rewrite("$$x$$\n##### Suite\n\nTexte."),
            "```math\nx\n```\n##### Suite\n\nTexte."
        );
        assert_eq!(
            rewrite("$$\na<b>c\n##### x\n$$\n##### Suite"),
            "```math\na<b>c\n##### x\n```\n##### Suite"
        );
        assert_eq!(
            rewrite("$\\frac{a}{b}^{2}+\\binom{n}{k}$"),
            "`(a/b)²+C(n, k)`"
        );
        assert_eq!(
            rewrite("See [$x^2$](https://example.test/$y$/z)."),
            "See [`x²`](https://example.test/$y$/z)."
        );
        assert_eq!(
            rewrite("Energy $E = mc^2$ and $\\alpha + \\beta \\le \\gamma$."),
            "Energy `E = mc²` and `α + β ≤ γ`."
        );
        assert_eq!(
            rewrite("Inline paren \\(x^2 + y^2 = z^2\\) works."),
            "Inline paren `x² + y² = z²` works."
        );
        assert_eq!(
            rewrite("$$\\sum_{i=1}^n i = \\frac{n(n+1)}{2}$$"),
            "```math\n∑ᵢ₌₁ⁿ i = n(n+1)/2\n```"
        );
        assert_eq!(
            rewrite("\\[\n\\int_0^\\infty e^{-x} dx = 1\n\\]"),
            "```math\n∫₀^∞ e^(−x) dx = 1\n```".replace("−", "-")
        );
        assert_eq!(
            rewrite("Root $\\sqrt{x + 1}$ and set $x \\in \\mathbb{R}$."),
            "Root `√(x + 1)` and set `x ∈ ℝ`."
        );
    }

    #[test]
    fn currency_shell_vars_and_code_stay_untouched() {
        for sample in [
            "Cost is $5 or $10.00 today.",
            "Range $0.60 to $12.50 per hour.",
            "Ratio $5.00/$6.00 and $HOME/$USER.",
            "Montant : 0,04 $US hors taxes.",
            "US$5 to US$10.",
            "Escaped \\$x^2$ stays plain.",
            "Inline code `$x^2 + 1$` stays verbatim.",
            "```sh\necho $HOME $USER\n```",
            "$$\n\n```bash\n$$\n```\n\n##### Suite",
        ] {
            assert_eq!(rewrite(sample), sample, "must not rewrite: {sample}");
        }
    }

    #[test]
    fn non_ascii_backslash_escapes_and_deep_nesting_never_panic() {
        assert_eq!(rewrite("$\\é$"), "`é`");
        assert_eq!(rewrite("\\(\\€\\)"), "`€`");
        assert_eq!(rewrite("$$\\°$$"), "```math\n°\n```");
        assert_eq!(rewrite("$\\frac{\\é}{\\€}$"), "`é/€`");
        assert_eq!(rewrite("$x^\\é + \\sqrt{\\°}$"), "`x^é + √°`");

        let mut deep = String::from("$x");
        for _ in 0..100 {
            deep.push_str("^{x");
        }
        for _ in 0..100 {
            deep.push('}');
        }
        deep.push('$');
        let rendered = rewrite(&deep);
        assert!(rendered.starts_with('`') && rendered.ends_with('`'));
    }
}
