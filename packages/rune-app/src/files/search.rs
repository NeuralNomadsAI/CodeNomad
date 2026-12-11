use rune::{TextEdit, Tx};
use std::ops::Range;

/// Cap recorded matches so searching a short query in a very large file stays
/// responsive and bounded in memory.
pub const MAX_SEARCH_MATCHES: usize = 5_000;

/// Intra-file search state for the open workspace document reader.
#[derive(Clone, Default)]
pub struct FileSearch {
    pub open: bool,
    pub query: TextEdit,
    matches: Vec<Range<usize>>,
    active: usize,
    cached_query: String,
    cached_revision: u64,
    cached_len: usize,
    cached_valid: bool,
}

impl FileSearch {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Recompute matches when the search bar is open and either the query or
    /// document content changed. Returns `true` if match state changed.
    pub fn sync(&mut self, text: &str, revision: u64) -> bool {
        if !self.open {
            return false;
        }
        if self.cached_valid
            && self.cached_query == self.query.text
            && self.cached_revision == revision
            && self.cached_len == text.len()
        {
            return false;
        }
        let next = find_matches(text, &self.query.text);
        let next_active = if next.is_empty() {
            0
        } else {
            self.active.min(next.len() - 1)
        };
        let changed = self.matches != next || self.active != next_active || !self.cached_valid;
        self.matches = next;
        self.active = next_active;
        self.cached_query = self.query.text.clone();
        self.cached_revision = revision;
        self.cached_len = text.len();
        self.cached_valid = true;
        changed
    }

    pub fn open(&mut self, text: &str, revision: u64, tx: &mut Tx) {
        self.open = true;
        self.cached_valid = false;
        self.sync(text, revision);
        let len = self.query.text.len();
        self.query.set_selection(0, len);
        tx.focus("file-search-input", true);
    }

    pub fn close(&mut self, tx: &mut Tx) {
        self.open = false;
        tx.focus("file-search-toggle", tx.focus_visible() || tx.by_keys());
    }

    pub fn on_query_changed(&mut self, text: &str, revision: u64) -> Option<usize> {
        self.cached_valid = false;
        self.active = 0;
        self.sync(text, revision);
        self.active_offset()
    }

    pub fn step(&mut self, text: &str, revision: u64, delta: isize) -> Option<usize> {
        self.sync(text, revision);
        let len = self.matches.len();
        if len == 0 {
            return None;
        }
        self.active = (self.active as isize + delta).rem_euclid(len as isize) as usize;
        self.active_offset()
    }

    pub fn ranges(&self) -> &[Range<usize>] {
        if self.open { &self.matches } else { &[] }
    }

    pub fn active_index(&self) -> Option<usize> {
        (self.open && !self.matches.is_empty()).then_some(self.active)
    }

    pub fn active_offset(&self) -> Option<usize> {
        self.active_index()
            .and_then(|index| self.matches.get(index))
            .map(|range| range.start)
    }

    pub fn count(&self) -> usize {
        if self.open { self.matches.len() } else { 0 }
    }

    pub fn query_empty(&self) -> bool {
        self.query.text.is_empty()
    }
}

fn fold_char(ch: char) -> char {
    match ch {
        '\u{17f}' => 's',
        'ς' => 'σ',
        _ => ch,
    }
}

/// Case-insensitive, non-overlapping substring search returning valid UTF-8
/// byte ranges into `haystack`, capped at [`MAX_SEARCH_MATCHES`].
pub fn find_matches(haystack: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() || haystack.is_empty() {
        return Vec::new();
    }
    if haystack.is_ascii() && needle.is_ascii() {
        let h_bytes = haystack.as_bytes();
        let n_lower: Vec<u8> = needle.bytes().map(|b| b.to_ascii_lowercase()).collect();
        let n_len = n_lower.len();
        if n_len > h_bytes.len() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut i = 0;
        let limit = h_bytes.len() - n_len;
        while i <= limit && out.len() < MAX_SEARCH_MATCHES {
            if h_bytes[i..i + n_len]
                .iter()
                .zip(&n_lower)
                .all(|(&a, &b)| a.to_ascii_lowercase() == b)
            {
                out.push(i..i + n_len);
                i += n_len;
            } else {
                i += 1;
            }
        }
        return out;
    }

    let folded_needle: String = needle
        .chars()
        .flat_map(|ch| ch.to_lowercase().map(fold_char))
        .collect();
    if folded_needle.is_empty() {
        return Vec::new();
    }
    let folded: String = haystack
        .chars()
        .flat_map(|ch| ch.to_lowercase().map(fold_char))
        .collect();
    // Stream source UTF-8 character byte bounds alongside folded offsets instead
    // of allocating a per-byte map table, and drop any overlapping mapping from
    // expanding folds (such as U+0130 'İ' -> "i\u{307}").
    let mut offsets = haystack
        .char_indices()
        .scan(0usize, |at, (source, ch)| {
            let start = *at;
            *at += ch
                .to_lowercase()
                .map(|c| fold_char(c).len_utf8())
                .sum::<usize>();
            Some((start, *at, source, source + ch.len_utf8()))
        })
        .peekable();
    let mut out = Vec::new();
    let mut last_end = 0usize;
    for (start, _) in folded.match_indices(&folded_needle) {
        if out.len() >= MAX_SEARCH_MATCHES {
            break;
        }
        let end = start + folded_needle.len();
        let mut first = None;
        let mut last = None;
        while let Some(&(from, to, left, right)) = offsets.peek() {
            if from >= end {
                break;
            }
            if to > start {
                first.get_or_insert(left);
                last = Some(right);
                if to >= end {
                    break;
                }
            }
            offsets.next();
        }
        if let (Some(orig_start), Some(orig_end)) = (first, last)
            && orig_start >= last_end
            && orig_start < orig_end
            && haystack.is_char_boundary(orig_start)
            && haystack.is_char_boundary(orig_end)
        {
            out.push(orig_start..orig_end);
            last_end = orig_end;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_search_is_case_insensitive_and_non_overlapping() {
        let text = "fn Alpha() { alpha(); ALPHA(); }";
        let ranges = find_matches(text, "alpha");
        let hits: Vec<&str> = ranges.iter().map(|r| &text[r.clone()]).collect();
        assert_eq!(hits, vec!["Alpha", "alpha", "ALPHA"]);
    }

    #[test]
    fn unicode_case_folding_stays_on_utf8_boundaries() {
        // 'İ' (U+0130) expands to two chars on to_lowercase(); ranges must stay
        // valid and strictly non-overlapping.
        let text = "Café ÉTÉ İstanbul café ſigma ς";
        let ranges = find_matches(text, "café");
        let hits: Vec<&str> = ranges.iter().map(|r| &text[r.clone()]).collect();
        assert_eq!(hits, vec!["Café", "café"]);
        let ranges_ete = find_matches(text, "été");
        assert_eq!(
            ranges_ete
                .iter()
                .map(|r| &text[r.clone()])
                .collect::<Vec<_>>(),
            vec!["ÉTÉ"]
        );
        let expanding = find_matches("İ", "i");
        assert_eq!(expanding, vec![0.."İ".len()]);
        for pair in expanding.windows(2) {
            assert!(pair[0].end <= pair[1].start);
        }
        assert_eq!(find_matches(text, "sigma").len(), 1);
    }

    #[test]
    fn search_respects_match_cap() {
        let text = "a ".repeat(MAX_SEARCH_MATCHES + 500);
        let ranges = find_matches(&text, "a");
        assert_eq!(ranges.len(), MAX_SEARCH_MATCHES);
    }

    #[test]
    fn stepping_wraps_forward_and_backward() {
        let mut search = FileSearch::default();
        search.open = true;
        search.query = TextEdit::new("foo");
        let text = "foo\nbar\nfoo\nbaz\nfoo";
        search.sync(text, 1);
        assert_eq!(search.count(), 3);
        assert_eq!(search.active_index(), Some(0));
        assert_eq!(search.step(text, 1, 1), Some(8));
        assert_eq!(search.active_index(), Some(1));
        assert_eq!(search.step(text, 1, 1), Some(16));
        assert_eq!(search.active_index(), Some(2));
        assert_eq!(search.step(text, 1, 1), Some(0));
        assert_eq!(search.active_index(), Some(0));
        assert_eq!(search.step(text, 1, -1), Some(16));
        assert_eq!(search.active_index(), Some(2));
    }
}
