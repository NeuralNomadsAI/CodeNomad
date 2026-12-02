use super::{Replacement, fenced_math_block, format_math_multiline};
use pulldown_cmark::{Event, Options, Parser, Tag};
use std::ops::Range;

pub(super) fn standalone_display_blocks(source: &str, options: Options) -> Vec<Replacement> {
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

pub(super) fn display_block_lines(source: &str, range: Range<usize>) -> Option<Vec<Range<usize>>> {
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

pub(super) fn scan_inline_run(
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

pub(super) fn escaped(s: &[u8], i: usize) -> bool {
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
