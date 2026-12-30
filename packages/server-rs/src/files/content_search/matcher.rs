//! Single-line UTF-8 literal matching and bounded excerpt slicing for workspace content search.
use memchr::{memchr, memchr2, memmem};
use serde::Serialize;
use std::ops::Range;

pub(super) const MAX_EXCERPT_BYTES: usize = 400;
pub(super) const MAX_SUBMATCHES_PER_LINE: usize = 32;
const EXCERPT_LEAD_BYTES: usize = 120;
const MAX_ANCHOR_MISSES: usize = 32;
const MAX_FILE_ANCHOR_MISSES: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(super) struct Submatch {
    pub(super) start: usize,
    pub(super) end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(super) struct ContentMatch {
    pub(super) path: String,
    pub(super) line: usize,
    pub(super) text: String,
    pub(super) submatches: Vec<Submatch>,
}

/// Iterates 1-based lines of a UTF-8 file after stripping an initial UTF-8 BOM.
/// Treats `\r\n`, `\n`, and standalone `\r` each as a single line break.
pub(super) struct LineIter<'a> {
    bytes: &'a [u8],
    text: &'a str,
    pos: usize,
}

impl<'a> LineIter<'a> {
    pub(super) fn new(text: &'a str) -> Self {
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        Self { bytes: text.as_bytes(), text, pos: 0 }
    }

    pub(super) fn text(&self) -> &'a str {
        self.text
    }
}

impl<'a> Iterator for LineIter<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        if self.pos >= self.bytes.len() {
            return None;
        }
        if let Some(rel) = memchr2(b'\n', b'\r', &self.bytes[self.pos..]) {
            let end = self.pos + rel;
            let line = &self.text[self.pos..end];
            if self.bytes[end] == b'\r' && self.bytes.get(end + 1) == Some(&b'\n') {
                self.pos = end + 2;
            } else {
                self.pos = end + 1;
            }
            Some(line)
        } else {
            let line = &self.text[self.pos..];
            self.pos = self.bytes.len();
            Some(line)
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct AsciiAnchor {
    idx: usize,
    lo: u8,
    hi: u8,
}

fn pick_ascii_anchor(needle: &[u8]) -> usize {
    let mut best_idx = 0;
    let mut best_score = u8::MAX;
    for (idx, &b) in needle.iter().enumerate() {
        let lower = b.to_ascii_lowercase();
        let score = if !lower.is_ascii_alphabetic() && lower != b' ' {
            0
        } else if matches!(lower, b'e' | b't' | b'a' | b'o' | b'i' | b'n' | b's' | b'r' | b' ') {
            2
        } else {
            1
        };
        if score < best_score {
            best_score = score;
            best_idx = idx;
            if score == 0 {
                break;
            }
        }
    }
    best_idx
}

impl AsciiAnchor {
    fn new(needle: &[u8]) -> Self {
        let idx = pick_ascii_anchor(needle);
        let lo = needle[idx].to_ascii_lowercase();
        let hi = lo.to_ascii_uppercase();
        Self { idx, lo, hi }
    }

    #[inline]
    fn find_byte(self, slice: &[u8]) -> Option<usize> {
        if self.lo == self.hi { memchr(self.lo, slice) } else { memchr2(self.lo, self.hi, slice) }
    }
}

#[derive(Default)]
pub(super) struct ScanScratch {
    ascii: Vec<u8>,
    folded: String,
    boundaries: Vec<usize>,
    ranges: Vec<Range<usize>>,
}

pub(super) enum Matcher {
    Exact(memmem::Finder<'static>),
    IgnoreCase { finder: memmem::Finder<'static>, ascii: Option<AsciiAnchor> },
}

impl Matcher {
    pub(super) fn new(query: &str, case_sensitive: bool) -> Self {
        if case_sensitive {
            Self::Exact(memmem::Finder::new(query.as_bytes()).into_owned())
        } else {
            // Fold each char consistently with the per-char Unicode scan path below so
            // context-sensitive lowercasing (e.g. final Greek sigma) never mismatches.
            let folded: String = query.chars().flat_map(char::to_lowercase).collect();
            let ascii = (query.is_ascii() && !folded.is_empty()).then(|| AsciiAnchor::new(folded.as_bytes()));
            Self::IgnoreCase { finder: memmem::Finder::new(folded.as_bytes()).into_owned(), ascii }
        }
    }

    pub(super) fn may_match_text(&self, text: &str, text_ascii: bool) -> bool {
        match self {
            Self::Exact(finder) => !finder.needle().is_empty() && finder.find(text.as_bytes()).is_some(),
            Self::IgnoreCase { finder, ascii: Some(anchor) } if text_ascii => {
                let bytes = text.as_bytes();
                let needle = finder.needle();
                let n = needle.len();
                if n == 0 || n > bytes.len() {
                    return false;
                }
                let tail = n - 1 - anchor.idx;
                let mut pos = 0;
                let mut misses = 0;
                while pos + n <= bytes.len() {
                    let search = &bytes[pos + anchor.idx..bytes.len() - tail];
                    let Some(rel) = anchor.find_byte(search) else {
                        return false;
                    };
                    let start = pos + rel;
                    if bytes[start..start + n].eq_ignore_ascii_case(needle) {
                        return true;
                    }
                    misses += 1;
                    if misses >= MAX_FILE_ANCHOR_MISSES {
                        return true;
                    }
                    pos = start + 1;
                }
                false
            }
            Self::IgnoreCase { .. } => true,
        }
    }

    #[cfg(test)]
    pub(super) fn match_line(&self, line: &str, scratch: &mut ScanScratch) -> Option<(String, Vec<Submatch>)> {
        self.match_line_ascii(line, line.is_ascii(), scratch)
    }

    pub(super) fn match_line_ascii(
        &self,
        line: &str,
        line_ascii: bool,
        scratch: &mut ScanScratch,
    ) -> Option<(String, Vec<Submatch>)> {
        scratch.ranges.clear();
        match self {
            Self::Exact(finder) => {
                let bytes = line.as_bytes();
                let needle_len = finder.needle().len();
                let mut pos = 0;
                while needle_len > 0
                    && pos + needle_len <= bytes.len()
                    && scratch.ranges.len() < MAX_SUBMATCHES_PER_LINE
                {
                    let Some(rel) = finder.find(&bytes[pos..]) else { break };
                    let start = pos + rel;
                    let end = start + needle_len;
                    scratch.ranges.push(start..end);
                    pos = end;
                }
            }
            Self::IgnoreCase { finder, ascii: Some(anchor) } if line_ascii => {
                let bytes = line.as_bytes();
                let needle = finder.needle();
                let n = needle.len();
                let tail = n - 1 - anchor.idx;
                let mut pos = 0;
                let mut misses = 0;
                let mut fell_back = false;
                while pos + n <= bytes.len() && scratch.ranges.len() < MAX_SUBMATCHES_PER_LINE {
                    let search = &bytes[pos + anchor.idx..bytes.len() - tail];
                    let Some(rel) = anchor.find_byte(search) else { break };
                    let start = pos + rel;
                    if bytes[start..start + n].eq_ignore_ascii_case(needle) {
                        let end = start + n;
                        scratch.ranges.push(start..end);
                        pos = end;
                    } else {
                        misses += 1;
                        pos = start + 1;
                        if misses >= MAX_ANCHOR_MISSES {
                            fell_back = true;
                            break;
                        }
                    }
                }
                if fell_back && scratch.ranges.len() < MAX_SUBMATCHES_PER_LINE {
                    let base = pos;
                    scratch.ascii.clear();
                    scratch.ascii.extend(bytes[base..].iter().map(u8::to_ascii_lowercase));
                    let mut sub_pos = 0;
                    while sub_pos + n <= scratch.ascii.len() && scratch.ranges.len() < MAX_SUBMATCHES_PER_LINE {
                        let Some(rel) = finder.find(&scratch.ascii[sub_pos..]) else { break };
                        let start = base + sub_pos + rel;
                        let end = start + n;
                        scratch.ranges.push(start..end);
                        sub_pos += rel + n;
                    }
                }
            }
            Self::IgnoreCase { finder, .. } => {
                scratch.folded.clear();
                scratch.boundaries.clear();
                scratch.boundaries.push(0);
                for (orig_start, ch) in line.char_indices() {
                    let orig_end = orig_start + ch.len_utf8();
                    let before = scratch.folded.len();
                    for lc in ch.to_lowercase() {
                        scratch.folded.push(lc);
                    }
                    let added = scratch.folded.len() - before;
                    scratch.boundaries.resize(before + added, usize::MAX);
                    scratch.boundaries.push(orig_end);
                }
                let haystack = scratch.folded.as_bytes();
                let needle_len = finder.needle().len();
                let mut pos = 0;
                while pos < haystack.len() && scratch.ranges.len() < MAX_SUBMATCHES_PER_LINE {
                    let Some(rel) = finder.find(&haystack[pos..]) else { break };
                    let m_start = pos + rel;
                    let m_end = m_start + needle_len;
                    let orig_start = scratch.boundaries[m_start];
                    let orig_end = scratch.boundaries[m_end];
                    if orig_start != usize::MAX && orig_end != usize::MAX && orig_start < orig_end {
                        scratch.ranges.push(orig_start..orig_end);
                        pos = m_end;
                    } else {
                        pos = m_start + 1;
                    }
                }
            }
        }
        if scratch.ranges.is_empty() {
            return None;
        }
        Some(build_excerpt(line, &scratch.ranges))
    }
}

fn floor_char_boundary(s: &str, mut index: usize) -> usize {
    index = index.min(s.len());
    while index > 0 && !s.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn ceil_char_boundary(s: &str, mut index: usize) -> usize {
    index = index.min(s.len());
    while index < s.len() && !s.is_char_boundary(index) {
        index += 1;
    }
    index
}

fn build_excerpt(line: &str, ranges: &[Range<usize>]) -> (String, Vec<Submatch>) {
    if line.len() <= MAX_EXCERPT_BYTES {
        let submatches = ranges.iter().map(|r| Submatch { start: r.start, end: r.end }).collect();
        return (line.to_owned(), submatches);
    }
    let first = &ranges[0];
    let window_budget = MAX_EXCERPT_BYTES.max(first.len());
    let lead = window_budget.saturating_sub(first.len()).min(EXCERPT_LEAD_BYTES);
    let mut win_start = ceil_char_boundary(line, first.start.saturating_sub(lead)).min(first.start);
    let win_end = floor_char_boundary(line, win_start.saturating_add(window_budget).min(line.len())).max(first.end);
    if win_end == line.len() && win_end - win_start < window_budget && win_start > 0 {
        let extra = window_budget - (win_end - win_start);
        win_start = ceil_char_boundary(line, win_start.saturating_sub(extra)).min(first.start);
    }
    let text = line[win_start..win_end].to_owned();
    let submatches = ranges
        .iter()
        .filter(|r| r.start >= win_start && r.end <= win_end)
        .map(|r| Submatch { start: r.start - win_start, end: r.end - win_start })
        .collect();
    (text, submatches)
}
