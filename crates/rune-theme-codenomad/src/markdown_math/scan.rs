use super::{DisplayScan, Replacement, fenced_math_block, format_math_multiline};
use std::ops::Range;

struct Pair {
    range: Range<usize>,
    // Protected content makes a pair literal, but still consumes both delimiters.
    body: Option<Range<usize>>,
}

#[derive(Default)]
pub(crate) struct DisplayPairs {
    closed: Vec<Pair>,
    open: Option<usize>,
}

impl DisplayScan {
    pub(crate) fn pairs(self, source: &str) -> DisplayPairs {
        let mut pairs = DisplayPairs::default();
        if !source.contains("$$") && !source.contains("\\[") {
            return pairs;
        }
        let mut opener = None;
        let mut offset = 0;
        let mut protected = self.protected.iter().peekable();
        let mut paragraphs = self
            .paragraphs
            .into_iter()
            .filter_map(|range| display_paragraph(source, range, &self.protected))
            .peekable();
        let mut literal = false;
        for line in source.split_inclusive('\n') {
            let start = offset;
            offset += line.len();
            // A paragraph owns its delimiter lines unless an earlier opener closes
            // over it. Keep candidates provisional until that opener finds a match.
            if let Some(paragraph) = paragraphs.next_if(|p| p.range.start < offset) {
                pairs.closed.push(paragraph);
            }
            if opener.is_none() && pairs.closed.last().is_some_and(|p| start < p.range.end) {
                continue;
            }
            while protected.next_if(|range| range.end <= start).is_some() {}
            if protected.peek().is_some_and(|range| range.start < offset) {
                literal = true;
                continue;
            }
            if let Some((block_start, body_start, closer, confirmed)) = opener {
                if line.trim() == closer {
                    opener = None;
                    pairs.closed.truncate(confirmed);
                    pairs.closed.push(Pair {
                        range: block_start..offset,
                        body: (!literal).then_some(body_start..start),
                    });
                }
            } else if matches!(line.trim_end(), "$$" | "\\[") {
                let closer = if line.trim_end() == "$$" { "$$" } else { "\\]" };
                opener = Some((start, offset, closer, pairs.closed.len()));
                literal = false;
            }
        }
        pairs.open = opener.map(|(start, ..)| start);
        pairs
    }
}

impl DisplayPairs {
    pub(crate) fn crosses(&self, split: usize) -> bool {
        self.open.is_some_and(|start| start < split)
            || self
                .pairs_after(split)
                .first()
                .is_some_and(|pair| pair.range.start < split)
    }

    fn pairs_after(&self, start: usize) -> &[Pair] {
        let index = self.closed.partition_point(|pair| pair.range.end <= start);
        &self.closed[index..]
    }

    pub(super) fn scan_inline(
        &self,
        source: &str,
        mut run: Range<usize>,
        opaque: &[Range<usize>],
        out: &mut Vec<Range<usize>>,
    ) {
        // A single CommonMark run can straddle several display pairs.
        for pair in self.pairs_after(run.start) {
            if pair.range.start >= run.end {
                break;
            }
            if run.start < pair.range.start {
                scan_inline_run(source, run.start..pair.range.start, opaque, out);
            }
            run.start = pair.range.end;
        }
        if !run.is_empty() {
            scan_inline_run(source, run, opaque, out);
        }
    }

    pub(super) fn render(self, source: &str) -> Vec<Replacement> {
        let mut blocks = Vec::new();
        for Pair { range, body } in self.closed {
            let Some(body) = body else { continue };
            let rendered = format_math_multiline(&source[body]);
            if !rendered.is_empty() {
                let mut content = fenced_math_block(&rendered);
                if source[..range.end].ends_with('\n') {
                    content.push('\n');
                }
                blocks.push(Replacement { range, content });
            }
        }
        blocks
    }
}

fn display_paragraph(
    source: &str,
    range: Range<usize>,
    protected: &[Range<usize>],
) -> Option<Pair> {
    let raw = source.get(range.clone())?;
    let whole = raw.trim();
    let (open, close) = if whole.starts_with("$$") && whole.ends_with("$$") && whole.len() > 4 {
        ("$$", "$$")
    } else if whole.starts_with("\\[") && whole.ends_with("\\]") && whole.len() > 4 {
        ("\\[", "\\]")
    } else {
        return None;
    };

    let inner = whole.strip_prefix(open)?.strip_suffix(close)?;
    if inner.trim().is_empty() {
        return None;
    }

    let start = range.start + raw.find(open)? + open.len();
    let end = start + inner.len();
    // Protected content may contain delimiter text, but cannot supply either delimiter.
    let mut cursor = start;
    for span in &protected[protected.partition_point(|span| span.end <= range.start)..] {
        if span.start >= range.end {
            break;
        }
        if span.start < cursor || span.end > end || source[cursor..span.start].contains(close) {
            return None;
        }
        cursor = span.end;
    }
    if source[cursor..end].contains(close) {
        return None;
    }
    Some(Pair {
        range,
        body: (cursor == start).then_some(start..end),
    })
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
