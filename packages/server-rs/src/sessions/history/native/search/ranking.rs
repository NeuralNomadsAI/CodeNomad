//! The text rules of both searches: `history-ranking.ts`, `history-ranked-prefilter.ts` and the
//! excerpts of `history-store.ts` and `history-content.ts`. Offsets follow JavaScript's UTF-16.
use crate::shared::{js_space, js_trim};
use regex::{Regex, RegexBuilder, RegexSet, RegexSetBuilder};
use std::{cmp::Reverse, sync::OnceLock};

pub(super) const PREFILTER_BYTES: usize = 64 * 1024;
const MAX_TERMS: usize = 6;

fn utf16_len(text: &str) -> usize {
    if text.is_ascii() { text.len() } else { text.chars().map(char::len_utf16).sum() }
}

fn slice_utf16_str(text: &str, start: usize, max: usize) -> &str {
    if text.is_ascii() {
        let from = start.min(text.len());
        let to = from.saturating_add(max).min(text.len());
        return &text[from..to];
    }
    let (mut at, mut begin_byte, mut begin_u16) = (0, None, 0);
    for (byte, c) in text.char_indices() {
        let width = c.len_utf16();
        if at >= start {
            let begin = *begin_byte.get_or_insert_with(|| {
                begin_u16 = at;
                byte
            });
            if at + width > begin_u16.saturating_add(max) {
                return &text[begin..byte];
            }
        }
        at += width;
    }
    begin_byte.map_or("", |begin| &text[begin..])
}

/// `sliceUtf16Safe`: at most `max` units from `start`, never half a surrogate pair.
pub(super) fn slice_utf16(text: &str, start: usize, max: usize) -> String {
    slice_utf16_str(text, start, max).to_owned()
}

/// Both substitutions keep UTF-16 offsets.
fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let mut lower = text.to_lowercase();
    if lower.contains('\u{3c2}') {
        lower = lower.replace('\u{3c2}', "\u{3c3}");
    }
    if lower.contains('\u{17f}') {
        lower = lower.replace('\u{17f}', "s");
    }
    lower
}

fn find_ascii_case_insensitive(haystack: &str, needle_lower: &str) -> Option<usize> {
    let hay = haystack.as_bytes();
    let needle = needle_lower.as_bytes();
    let Some(&first) = needle.first() else { return Some(0) };
    if needle.len() > hay.len() {
        return None;
    }
    let upper = first.to_ascii_uppercase();
    let limit = hay.len() - needle.len();
    let mut at = 0;
    while at <= limit {
        let slice = &hay[at..=limit];
        let rel = if upper == first { memchr::memchr(first, slice) } else { memchr::memchr2(first, upper, slice) }?;
        let pos = at + rel;
        if hay[pos..pos + needle.len()].eq_ignore_ascii_case(needle) {
            return Some(pos);
        }
        at = pos + 1;
    }
    None
}

pub(super) fn literal_query(query: &str) -> String {
    fold(js_trim(query))
}

pub(super) fn literal_excerpt(text: &str, query: &str) -> Option<String> {
    if text.is_ascii() && query.is_ascii() && !query.bytes().any(|b| b.is_ascii_uppercase()) {
        let found = find_ascii_case_insensitive(text, query)?;
        return Some(slice_utf16_str(text, found.saturating_sub(80), 320).to_owned());
    }
    let lower = fold(text);
    let found = utf16_len(&lower[..lower.find(query)?]);
    let at = if utf16_len(&lower) == utf16_len(text) { found } else { original_offset(text, found) };
    Some(slice_utf16(text, at.saturating_sub(80), 320))
}

fn original_offset(text: &str, lower_at: usize) -> usize {
    let (mut lower, mut at) = (0, 0);
    for c in text.chars() {
        if lower >= lower_at {
            break;
        }
        let next = lower + c.to_lowercase().map(char::len_utf16).sum::<usize>();
        if next > lower_at {
            break;
        }
        lower = next;
        at += c.len_utf16();
    }
    at
}

pub(super) fn ranked_excerpt(text: &str, at_byte: usize) -> String {
    let start = utf16_len(&text[..at_byte]).saturating_sub(160);
    let slice = slice_utf16_str(text, start, 320);
    let mut out = String::with_capacity(slice.len());
    for word in slice.split(js_space).filter(|word| !word.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

fn insensitive(pattern: &str) -> Option<Regex> {
    RegexBuilder::new(pattern).case_insensitive(true).build().ok()
}

fn word_run_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[\p{L}\p{N}_]{2,}").ok()).as_ref()
}

fn number_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\p{N}").ok()).as_ref()
}

fn word_char_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| insensitive(r"^[\p{L}\p{N}_]$")).as_ref()
}

fn has_possible_unicode_escape(raw: &[u8], technical: bool) -> bool {
    let mut at = 0;
    while let Some(rel) = memchr::memchr(b'\\', &raw[at..]) {
        let slash = at + rel;
        if raw.get(slash + 1) == Some(&b'u') {
            if technical
                || raw
                    .get(slash + 2..slash + 6)
                    .and_then(|hex| std::str::from_utf8(hex).ok())
                    .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .is_none_or(|code| code >= 32)
            {
                return true;
            }
            at = slash + 2;
        } else {
            at = slash + 1;
        }
    }
    false
}

/// `searchTerms`: the longest distinct words of the query.
fn words(query: &str) -> Option<Vec<String>> {
    let word = word_run_regex()?;
    let mut found: Vec<&str> = word.find_iter(query).map(|found| found.as_str()).collect();
    found.sort_by_key(|word| Reverse(utf16_len(word)));
    let mut terms: Vec<(String, Regex)> = Vec::new();
    for word in found {
        if !terms.iter().any(|(_, same)| same.is_match(word)) {
            terms.push((word.to_owned(), insensitive(&format!("^(?:{})$", regex::escape(word)))?));
        }
        if terms.len() == MAX_TERMS {
            break;
        }
    }
    Some(terms.into_iter().map(|(term, _)| term).collect())
}

/// `mayContainHistoryTerms`: bytes a row must hold to mention a term. `None` when any row may.
fn needles(terms: &[String], technical: bool) -> Option<regex::bytes::Regex> {
    let number = number_regex()?;
    if technical
        && terms.iter().any(|term| {
            number.is_match(term) || insensitive(&regex::escape(term)).is_none_or(|term| term.is_match("null"))
        })
    {
        return None;
    }
    let (mut needles, mut kelvin, mut long_s) = (Vec::new(), false, false);
    for term in terms {
        let mut runs: Vec<&str> =
            term.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').filter(|run| !run.is_empty()).collect();
        runs.sort_by_key(|run| Reverse(run.len()));
        let run = runs.first()?;
        let start = run.len().saturating_sub(2) / 2;
        let pair = &run[start..(start + 2).min(run.len())];
        kelvin |= pair.contains(['k', 'K']);
        long_s |= pair.contains(['s', 'S']);
        let mut cases = vec![String::new()];
        for c in pair.chars() {
            let (low, up) = (c.to_ascii_lowercase(), c.to_ascii_uppercase());
            cases = cases
                .iter()
                .flat_map(|prefix| {
                    let other = (up != low).then(|| format!("{prefix}{up}"));
                    std::iter::once(format!("{prefix}{low}")).chain(other)
                })
                .collect();
        }
        needles.extend(cases);
    }
    if kelvin {
        needles.push("\u{212a}".into());
    }
    if long_s {
        needles.push("\u{17f}".into());
    }
    let pattern = needles.iter().map(|needle| regex::escape(needle)).collect::<Vec<_>>().join("|");
    regex::bytes::Regex::new(&pattern).ok()
}

/// What one text holds of the query; terms are bits.
pub(super) struct Found {
    pub(super) matched: u32,
    /// Byte offset of the rarest whole word found.
    pub(super) at: usize,
    pub(super) rarity: f64,
    pub(super) phrase: bool,
}

pub(super) struct Terms {
    set: RegexSet,
    each: Vec<Regex>,
    phrase: Regex,
    needles: Option<regex::bytes::Regex>,
    technical: bool,
}

impl Terms {
    /// `Some(None)` for a query without a word; `None` if a pattern cannot be built.
    pub(super) fn new(query: &str, technical: bool) -> Option<Option<Self>> {
        let terms = words(query)?;
        if terms.is_empty() {
            return Some(None);
        }
        let escaped: Vec<String> = terms.iter().map(|term| regex::escape(term)).collect();
        Some(Some(Self {
            set: RegexSetBuilder::new(&escaped).case_insensitive(true).build().ok()?,
            each: escaped.iter().map(|term| insensitive(term)).collect::<Option<_>>()?,
            phrase: insensitive(&regex::escape(js_trim(query)))?,
            needles: needles(&terms, technical),
            technical,
        }))
    }

    pub(super) fn len(&self) -> usize {
        self.each.len()
    }

    /// The terms present in `text`, inside a word or not.
    pub(super) fn mask(&self, text: &str) -> u32 {
        self.set.matches(text).iter().fold(0, |mask, term| mask | (1 << term))
    }

    /// False only when the stored JSON cannot hold any term.
    pub(super) fn possible(&self, raw: &[u8]) -> bool {
        let Some(needles) = &self.needles else { return true };
        raw.len() > PREFILTER_BYTES || needles.is_match(raw) || has_possible_unicode_escape(raw, self.technical)
    }

    /// The first occurrence with no word character on either side.
    fn whole(&self, pattern: &Regex, text: &str) -> Option<usize> {
        let is_word = |c: char| {
            if c.is_ascii() {
                c.is_ascii_alphanumeric() || c == '_'
            } else {
                word_char_regex().is_some_and(|re| re.is_match(c.encode_utf8(&mut [0; 4])))
            }
        };
        let mut from = 0;
        while let Some(found) = pattern.find_at(text, from) {
            if !text[..found.start()].chars().next_back().is_some_and(is_word)
                && !text[found.end()..].chars().next().is_some_and(is_word)
            {
                return Some(found.start());
            }
            from = found.start() + text[found.start()..].chars().next()?.len_utf8();
        }
        None
    }

    /// `textJudge`: `None` when no term stands in `text` as a word.
    pub(super) fn judge(&self, text: &str, weights: &[f64]) -> Option<Found> {
        let (mut matched, mut rarest) = (0, None::<(usize, usize)>);
        for term in self.set.matches(text).iter() {
            let Some(at) = self.whole(&self.each[term], text) else { continue };
            matched |= 1 << term;
            if rarest.is_none_or(|(best, _)| weights[term] > weights[best]) {
                rarest = Some((term, at));
            }
        }
        let (term, at) = rarest?;
        Some(Found { matched, at, rarity: weights[term], phrase: self.whole(&self.phrase, text).is_some() })
    }
}

/// `idfWeights` over the term masks of the candidates whose text was read.
pub(super) fn weights(known: &[u32], terms: usize) -> Vec<f64> {
    (0..terms)
        .map(|term| {
            let holding = known.iter().filter(|mask| **mask & (1u32 << term) != 0).count();
            (1.0 + known.len() as f64 / holding.max(1) as f64).ln()
        })
        .collect()
}

/// `termScore`
pub(super) fn score(matched: u32, weights: &[f64]) -> f64 {
    weights
        .iter()
        .enumerate()
        .fold(0.0, |sum, (term, weight)| sum + if matched & (1 << term) != 0 { *weight } else { 0.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slice_utf16_respects_ascii_and_surrogate_boundaries() {
        assert_eq!(slice_utf16("abcdef", 1, 3), "bcd");
        assert_eq!(slice_utf16("abcdef", 2, 0), "");
        assert_eq!(slice_utf16("abcdef", 9, 3), "");
        assert_eq!(slice_utf16("a😀b", 0, 2), "a");
        assert_eq!(slice_utf16("a😀b", 0, 3), "a😀");
        assert_eq!(slice_utf16("a😀b", 2, 2), "b");
    }

    #[test]
    fn ranked_excerpt_collapses_js_whitespace() {
        assert_eq!(ranked_excerpt("  foo\t\u{a0}bar\n  baz  ", 2), "foo bar baz");
    }

    #[test]
    fn literal_excerpt_handles_ascii_fast_path_and_unicode_folding() {
        assert_eq!(literal_excerpt("Hello World", "world").as_deref(), Some("Hello World"));
        assert_eq!(literal_excerpt("Hello World", "xyz"), None);
        assert_eq!(literal_excerpt("Hello", "").as_deref(), Some("Hello"));
        assert_eq!(literal_excerpt("Hello", "World"), None);
        assert_eq!(literal_excerpt("Hello World", "World"), None);
        assert_eq!(literal_excerpt("αβς", &literal_query("Σ")).as_deref(), Some("αβς"));
        assert_eq!(literal_excerpt("ſimple", &literal_query("S")).as_deref(), Some("ſimple"));
        assert_eq!(literal_excerpt("İzmir", &literal_query("i")).as_deref(), Some("İzmir"));
        assert_eq!(literal_excerpt("😀Hello", "hello").as_deref(), Some("😀Hello"));
    }

    #[test]
    fn possible_matches_unicode_escape_rules() {
        let plain = Terms::new("hello", false).unwrap().unwrap();
        assert!(!plain.possible(br#"{"text":"\u000a"}"#));
        assert!(plain.possible(br#"{"text":"\u0020"}"#));
        assert!(plain.possible(br#"{"text":"\\u0041"}"#));
        assert!(!plain.possible(br#"{"text":"\\u000a"}"#));
        assert!(plain.possible(br#"{"text":"\u00"}"#));
        assert!(!plain.possible(br#"{"text":"\"}"#));
        assert!(plain.possible(b"\\u00"));
        assert!(!plain.possible(b"\\"));
        let technical = Terms::new("hello", true).unwrap().unwrap();
        assert!(technical.possible(br#"{"text":"\u000a"}"#));
    }

    #[test]
    fn judge_checks_ascii_and_unicode_word_boundaries() {
        let terms = Terms::new("foo café", false).unwrap().unwrap();
        let weights = [1.0, 1.0];
        assert_eq!(terms.judge("bar foo!", &weights).map(|found| found.at), Some(4));
        assert!(terms.judge("foobar", &weights).is_none());
        assert!(terms.judge("éfoo", &weights).is_none());
        assert_eq!(terms.judge("un café!", &weights).map(|found| found.at), Some(3));
    }
}
