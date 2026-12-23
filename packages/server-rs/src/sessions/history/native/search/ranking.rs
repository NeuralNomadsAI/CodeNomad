//! The text rules of both searches: `history-ranking.ts`, `history-ranked-prefilter.ts` and the
//! excerpts of `history-store.ts` and `history-content.ts`. Offsets follow JavaScript's UTF-16.
use crate::shared::{js_space, js_trim};
use regex::{Regex, RegexBuilder, RegexSet, RegexSetBuilder};
use std::cmp::Reverse;

pub(super) const PREFILTER_BYTES: usize = 64 * 1024;
const MAX_TERMS: usize = 6;

fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// `sliceUtf16Safe`: at most `max` units from `start`, never half a surrogate pair.
pub(super) fn slice_utf16(text: &str, start: usize, max: usize) -> String {
    let (mut at, mut begin, mut out) = (0, None, String::new());
    for c in text.chars() {
        let width = c.len_utf16();
        if at >= start {
            let begin = *begin.get_or_insert(at);
            if at + width > begin + max {
                break;
            }
            out.push(c);
        }
        at += width;
    }
    out
}

/// Both substitutions keep UTF-16 offsets.
fn fold(text: &str) -> String {
    text.to_lowercase().replace('\u{3c2}', "\u{3c3}").replace('\u{17f}', "s")
}

pub(super) fn literal_query(query: &str) -> String {
    fold(js_trim(query))
}

pub(super) fn literal_excerpt(text: &str, query: &str) -> Option<String> {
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
    let slice = slice_utf16(text, start, 320);
    slice.split(js_space).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ")
}

fn insensitive(pattern: &str) -> Option<Regex> {
    RegexBuilder::new(pattern).case_insensitive(true).build().ok()
}

/// `searchTerms`: the longest distinct words of the query.
fn words(query: &str) -> Option<Vec<String>> {
    let word = Regex::new(r"[\p{L}\p{N}_]{2,}").ok()?;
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
    let number = Regex::new(r"\p{N}").ok()?;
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
    word: Regex,
    needles: Option<regex::bytes::Regex>,
    unicode_escape: regex::bytes::Regex,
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
            word: insensitive(r"^[\p{L}\p{N}_]$")?,
            needles: needles(&terms, technical),
            unicode_escape: regex::bytes::Regex::new(r"\\u").ok()?,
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
        raw.len() > PREFILTER_BYTES
            || needles.is_match(raw)
            || self.unicode_escape.find_iter(raw).any(|escape| {
                self.technical
                    || raw
                        .get(escape.end()..escape.end() + 4)
                        .and_then(|hex| std::str::from_utf8(hex).ok())
                        .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
                        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                        .is_none_or(|code| code >= 32)
            })
    }

    /// The first occurrence with no word character on either side.
    fn whole(&self, pattern: &Regex, text: &str) -> Option<usize> {
        let is_word = |c: char| self.word.is_match(c.encode_utf8(&mut [0; 4]));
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
