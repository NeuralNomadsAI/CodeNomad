//! Bounded, locale-aware ranking for Command Palette items.
//!
//! Contiguous Unicode matching (NFC/NFD, accents, Turkic casing, ligatures and widths) delegates
//! to Rune Kit's `Fold` / `FoldSearcher` / `FoldScratch`, and fuzzy subsequence scoring delegates
//! to Rune Kit's `score_combobox_match`, re-exported through `rune_theme_codenomad`.

use rune_theme_codenomad::shell::command_palette::{
    Fold, FoldScratch, FoldSearcher, score_combobox_match,
};
use std::{cmp::Reverse, ops::Range};

pub(super) const MAX_RAW_QUERY_BYTES: usize = 512;
pub(super) const MAX_QUERY_BYTES: usize = 256;
pub(super) const MAX_QUERY_CHARS: usize = 128;
pub(super) const MAX_QUERY_TOKENS: usize = 12;
pub(super) const MAX_FIELD_BYTES: usize = 512;
const MAX_SUBSEQUENCE_CHARS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum FieldRole {
    Primary,
    Alias,
    Secondary,
    Context,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum MatchKind {
    Subsequence = 1,
    Substring = 2,
    WordPrefix = 3,
    Prefix = 4,
    Exact = 5,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct FieldMatch {
    kind: MatchKind,
    quality: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct MatchRank {
    bucket: u8,
    worst_token_kind: MatchKind,
    role_score: i32,
    quality: i32,
}

impl MatchRank {
    pub(super) fn is_exact(self) -> bool {
        self.bucket >= 11
    }
}

#[derive(Default)]
pub(super) struct SearchScratch {
    fold: FoldScratch,
    ranges: Vec<Range<usize>>,
}

struct QueryTerm {
    searcher: FoldSearcher,
    lower: String,
    char_len: usize,
}

impl QueryTerm {
    fn new(fold: Fold, text: &str) -> Option<Self> {
        let searcher = FoldSearcher::new(fold, text);
        if searcher.is_empty() {
            return None;
        }
        Some(Self {
            searcher,
            lower: text.to_lowercase(),
            char_len: text.chars().count(),
        })
    }
}

pub(super) struct PreparedQuery {
    full: Option<QueryTerm>,
    tokens: Vec<QueryTerm>,
}

pub(super) enum QueryParse {
    Empty,
    NoMatch,
    Ready(PreparedQuery),
}

impl PreparedQuery {
    pub(super) fn parse(locale: &str, raw_query: &str) -> QueryParse {
        if raw_query.len() > MAX_RAW_QUERY_BYTES {
            return QueryParse::NoMatch;
        }
        let trimmed = raw_query.trim();
        if trimmed.is_empty() {
            return QueryParse::Empty;
        }
        if trimmed.len() > MAX_QUERY_BYTES
            || trimmed.chars().count() > MAX_QUERY_CHARS
            || !trimmed
                .chars()
                .any(|c| c.is_alphanumeric() || c.is_ascii_punctuation())
        {
            return QueryParse::NoMatch;
        }
        let fold = Fold::for_language(locale);
        let mut raw_tokens = Vec::new();
        for piece in trimmed.split_whitespace() {
            if raw_tokens.len() >= MAX_QUERY_TOKENS {
                return QueryParse::NoMatch;
            }
            raw_tokens.push(piece);
        }
        let mut tokens = Vec::with_capacity(raw_tokens.len());
        for piece in &raw_tokens {
            let Some(term) = QueryTerm::new(fold, piece) else {
                return QueryParse::NoMatch;
            };
            tokens.push(term);
        }
        let full = if raw_tokens.len() > 1 {
            let collapsed = raw_tokens.join(" ");
            let Some(term) = QueryTerm::new(fold, &collapsed) else {
                return QueryParse::NoMatch;
            };
            Some(term)
        } else {
            None
        };
        QueryParse::Ready(Self { full, tokens })
    }

    pub(super) fn score_fields(
        &self,
        fields: &[(FieldRole, &str)],
        scratch: &mut SearchScratch,
    ) -> Option<MatchRank> {
        let prefer_contiguous = self.full.is_some();
        let mut worst_token_kind = MatchKind::Exact;
        let mut best_role = FieldRole::Context;
        let mut worst_role = FieldRole::Primary;
        let mut role_score: i32 = 0;
        let mut token_quality: i32 = 0;
        let mut single_best_bucket: u8 = 0;

        for token in &self.tokens {
            let (bucket, role, fm) = best_field_match(fields, token, prefer_contiguous, scratch)?;
            if !prefer_contiguous {
                single_best_bucket = bucket;
            }
            worst_token_kind = worst_token_kind.min(fm.kind);
            best_role = best_role.min(role);
            worst_role = worst_role.max(role);
            role_score = role_score.saturating_add(role_weight(role));
            token_quality = token_quality.saturating_add(fm.quality);
        }

        let Some(full) = &self.full else {
            return Some(MatchRank {
                bucket: single_best_bucket,
                worst_token_kind,
                role_score,
                quality: token_quality,
            });
        };

        let all_contiguous = worst_token_kind >= MatchKind::Substring;
        let multi_bucket = match (best_role, worst_role, all_contiguous) {
            (_, FieldRole::Primary, true) => 7,
            (_, FieldRole::Alias, true) => 6,
            (FieldRole::Primary | FieldRole::Alias, _, true) => 5,
            (_, FieldRole::Primary, false) => 3,
            (_, _, true) | (_, FieldRole::Alias, false) => 2,
            (_, _, false) => 1,
        };
        let (full_bucket, full_quality) = match best_field_match(fields, full, true, scratch) {
            Some((bucket, _, fm)) if fm.kind >= MatchKind::Substring => (bucket, fm.quality.max(0)),
            Some((_, _, fm)) => (0, fm.quality.max(0)),
            None => (0, 0),
        };
        let avg_token_quality = token_quality / (self.tokens.len() as i32);

        Some(MatchRank {
            bucket: full_bucket.max(multi_bucket),
            worst_token_kind,
            role_score,
            quality: full_quality.saturating_add(avg_token_quality),
        })
    }

    pub(super) fn rank_scored<T>(
        &self,
        items: &[T],
        scratch: &mut SearchScratch,
        mut score_item: impl FnMut(&Self, &mut SearchScratch, &T) -> Option<MatchRank>,
    ) -> Vec<(usize, MatchRank)> {
        let mut ranked: Vec<(MatchRank, usize)> = items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| score_item(self, scratch, item).map(|rank| (rank, index)))
            .collect();
        ranked.sort_by_key(|&(rank, index)| (Reverse(rank), index));
        ranked
            .into_iter()
            .map(|(rank, index)| (index, rank))
            .collect()
    }
}

/// Scores and sorts matching `items` by `(Reverse(rank), index)`.
/// Returns `None` for empty/whitespace-only queries (caller preserves original order) and
/// `Some(Vec::new())` for non-empty unmatched, invalid or over-budget queries.
#[cfg(test)]
pub(super) fn rank_scored<T>(
    locale: &str,
    query: &str,
    items: &[T],
    score_item: impl FnMut(&PreparedQuery, &mut SearchScratch, &T) -> Option<MatchRank>,
) -> Option<Vec<(usize, MatchRank)>> {
    match PreparedQuery::parse(locale, query) {
        QueryParse::Empty => None,
        QueryParse::NoMatch => Some(Vec::new()),
        QueryParse::Ready(prepared) => {
            let mut scratch = SearchScratch::default();
            Some(prepared.rank_scored(items, &mut scratch, score_item))
        }
    }
}

/// Returns indices of matching `items` in ranked order.
/// Whitespace-only queries preserve original slice order; non-empty invalid or over-budget queries
/// return empty so explicit activation stays inert.
#[cfg(test)]
pub(super) fn rank_indices<T>(
    locale: &str,
    query: &str,
    items: &[T],
    score_item: impl FnMut(&PreparedQuery, &mut SearchScratch, &T) -> Option<MatchRank>,
) -> Vec<usize> {
    match rank_scored(locale, query, items, score_item) {
        None => (0..items.len()).collect(),
        Some(ranked) => ranked.into_iter().map(|(index, _)| index).collect(),
    }
}

fn best_field_match(
    fields: &[(FieldRole, &str)],
    term: &QueryTerm,
    prefer_contiguous: bool,
    scratch: &mut SearchScratch,
) -> Option<(u8, FieldRole, FieldMatch)> {
    let mut best: Option<(u8, FieldRole, FieldMatch)> = None;
    for &(role, raw) in fields {
        let field = bound_field(raw);
        if field.is_empty() {
            continue;
        }
        let allow_subsequence = matches!(role, FieldRole::Primary | FieldRole::Alias);
        let Some(fm) = match_field(term, field, allow_subsequence, scratch) else {
            continue;
        };
        let bucket = single_bucket(role, fm.kind);
        let rank_key = (
            prefer_contiguous && fm.kind >= MatchKind::Substring,
            bucket,
            fm.quality,
        );
        if best.is_none_or(|prev| {
            let prev_key = (
                prefer_contiguous && prev.2.kind >= MatchKind::Substring,
                prev.0,
                prev.2.quality,
            );
            rank_key > prev_key
        }) {
            best = Some((bucket, role, fm));
        }
    }
    best
}

fn match_field(
    term: &QueryTerm,
    field: &str,
    allow_subsequence: bool,
    scratch: &mut SearchScratch,
) -> Option<FieldMatch> {
    scratch.ranges.clear();
    term.searcher
        .find_into(field, &mut scratch.fold, &mut scratch.ranges);
    if !scratch.ranges.is_empty() {
        let first = &scratch.ranges[0];
        if first.start == 0 && first.end == field.len() {
            return Some(FieldMatch {
                kind: MatchKind::Exact,
                quality: 10_000,
            });
        }
        if first.start == 0 {
            let tail = field.len().saturating_sub(first.end).min(500) as i32;
            return Some(FieldMatch {
                kind: MatchKind::Prefix,
                quality: 8_000 - tail,
            });
        }
        if let Some(word) = scratch
            .ranges
            .iter()
            .find(|r| is_word_boundary(field, r.start))
        {
            let pos = word.start.min(500) as i32;
            let extra = field.len().saturating_sub(word.end - word.start).min(500) as i32;
            return Some(FieldMatch {
                kind: MatchKind::WordPrefix,
                quality: 6_000 - pos * 4 - extra,
            });
        }
        let pos = first.start.min(500) as i32;
        let extra = field.len().saturating_sub(first.end - first.start).min(500) as i32;
        return Some(FieldMatch {
            kind: MatchKind::Substring,
            quality: 4_000 - pos * 4 - extra,
        });
    }
    if !allow_subsequence || term.char_len > MAX_SUBSEQUENCE_CHARS {
        return None;
    }
    let score = score_combobox_match(&term.lower, field)?;
    Some(FieldMatch {
        kind: MatchKind::Subsequence,
        quality: score,
    })
}

fn bound_field(text: &str) -> &str {
    let trimmed = text.trim();
    if trimmed.len() <= MAX_FIELD_BYTES {
        return trimmed;
    }
    let mut end = MAX_FIELD_BYTES;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    &trimmed[..end]
}

fn is_word_boundary(text: &str, byte_index: usize) -> bool {
    let Some(prev) = text[..byte_index].chars().next_back() else {
        return true;
    };
    let Some(curr) = text[byte_index..].chars().next() else {
        return false;
    };
    !prev.is_alphanumeric()
        || (prev.is_lowercase() && curr.is_uppercase())
        || (prev.is_numeric() != curr.is_numeric()
            && prev.is_alphanumeric()
            && curr.is_alphanumeric())
}

fn role_weight(role: FieldRole) -> i32 {
    match role {
        FieldRole::Primary => 40,
        FieldRole::Alias => 30,
        FieldRole::Secondary => 12,
        FieldRole::Context => 8,
    }
}

fn single_bucket(role: FieldRole, kind: MatchKind) -> u8 {
    match (role, kind) {
        (FieldRole::Primary, MatchKind::Exact) => 12,
        (FieldRole::Alias, MatchKind::Exact) => 11,
        (FieldRole::Primary, MatchKind::Prefix) => 10,
        (FieldRole::Alias, MatchKind::Prefix) => 9,
        (FieldRole::Primary, MatchKind::WordPrefix) => 8,
        (FieldRole::Primary, MatchKind::Substring) => 7,
        (FieldRole::Alias, MatchKind::WordPrefix) => 6,
        (FieldRole::Primary, MatchKind::Subsequence) => 5,
        (FieldRole::Alias, MatchKind::Substring) => 4,
        (FieldRole::Secondary, MatchKind::Exact | MatchKind::Prefix) => 4,
        (FieldRole::Alias, MatchKind::Subsequence) => 3,
        (FieldRole::Secondary, MatchKind::WordPrefix | MatchKind::Substring) => 2,
        (FieldRole::Context, MatchKind::Exact | MatchKind::Prefix) => 2,
        (FieldRole::Context, MatchKind::WordPrefix | MatchKind::Substring) => 1,
        (FieldRole::Secondary | FieldRole::Context, MatchKind::Subsequence) => 0,
    }
}
