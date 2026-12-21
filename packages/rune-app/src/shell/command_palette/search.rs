//! Bounded, locale-aware fuzzy and multi-word ranking for Command Palette items.
//!
//! Commands supply label (`Primary`), aliases/keywords (`Alias`), description (`Secondary`) and
//! category/section context (`Context`). Subsequence scoring delegates to Rune Kit's
//! `score_combobox_match` through `rune_theme_codenomad::shell::command_palette::score_subsequence`.
//! Future local palette providers (such as sessions) can score their own fields through the same
//! `PreparedQuery` and `rank_indices` entry points while keeping server-side path ranking intact.

use rune_theme_codenomad::shell::command_palette as theme;
use std::cmp::Reverse;

pub(super) const MAX_QUERY_CHARS: usize = 160;
pub(super) const MAX_QUERY_TOKENS: usize = 12;
const MAX_FIELD_CHARS: usize = 256;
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
    exact_diacritics: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct MatchRank {
    bucket: u8,
    worst_token_kind: MatchKind,
    role_score: i32,
    quality: i32,
    exact_diacritics: u8,
}

#[derive(Clone, Debug)]
struct FoldedText {
    text: String,
    chars: Vec<char>,
    word_start: Vec<bool>,
    raw_lower: String,
    truncated: bool,
}

#[derive(Clone, Debug)]
struct QueryToken {
    text: String,
    chars: Vec<char>,
    raw_lower: String,
}

#[derive(Clone, Debug)]
pub(super) struct PreparedQuery {
    full_text: String,
    full_chars: Vec<char>,
    full_raw_lower: String,
    tokens: Vec<QueryToken>,
}

enum QueryParse {
    Empty,
    TooLong,
    Ready(PreparedQuery),
}

impl PreparedQuery {
    fn parse(raw_query: &str) -> QueryParse {
        let trimmed = raw_query.trim();
        if trimmed.is_empty() {
            return QueryParse::Empty;
        }
        let mut raw_tokens = Vec::new();
        for piece in trimmed.split_whitespace() {
            if raw_tokens.len() >= MAX_QUERY_TOKENS {
                return QueryParse::TooLong;
            }
            raw_tokens.push(piece);
        }
        if raw_tokens.is_empty() {
            return QueryParse::Empty;
        }
        let full = FoldedText::fold(trimmed, MAX_QUERY_CHARS);
        if full.truncated {
            return QueryParse::TooLong;
        }
        if full.chars.is_empty() {
            return QueryParse::Empty;
        }
        let mut tokens = Vec::with_capacity(raw_tokens.len());
        for piece in raw_tokens {
            let folded = FoldedText::fold(piece, MAX_QUERY_CHARS);
            if folded.truncated {
                return QueryParse::TooLong;
            }
            if !folded.chars.is_empty() {
                tokens.push(QueryToken {
                    text: folded.text,
                    chars: folded.chars,
                    raw_lower: folded.raw_lower,
                });
            }
        }
        if tokens.is_empty() {
            return QueryParse::Empty;
        }
        QueryParse::Ready(Self {
            full_text: full.text,
            full_chars: full.chars,
            full_raw_lower: full.raw_lower,
            tokens,
        })
    }

    pub(super) fn score_fields(&self, fields: &[(FieldRole, &str)]) -> Option<MatchRank> {
        let folded_fields: Vec<(FieldRole, FoldedText)> = fields
            .iter()
            .filter_map(|&(role, text)| {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    return None;
                }
                let folded = FoldedText::fold(trimmed, MAX_FIELD_CHARS);
                (!folded.chars.is_empty()).then_some((role, folded))
            })
            .collect();
        if folded_fields.is_empty() {
            return None;
        }

        let mut worst_token_kind = MatchKind::Exact;
        let mut worst_role = FieldRole::Primary;
        let mut role_score: i32 = 0;
        let mut token_quality: i32 = 0;
        let mut single_best_bucket: u8 = 0;
        let mut exact_diacritics: u8 = 0;

        for token in &self.tokens {
            let (bucket, role, fm) =
                best_field_match(&folded_fields, &token.text, &token.chars, &token.raw_lower)?;
            if self.tokens.len() == 1 {
                single_best_bucket = bucket;
            }
            worst_token_kind = worst_token_kind.min(fm.kind);
            worst_role = worst_role.max(role);
            role_score = role_score.saturating_add(role_weight(role));
            token_quality = token_quality.saturating_add(fm.quality);
            exact_diacritics = exact_diacritics.saturating_add(u8::from(fm.exact_diacritics));
        }

        if self.tokens.len() == 1 {
            return Some(MatchRank {
                bucket: single_best_bucket,
                worst_token_kind,
                role_score,
                quality: token_quality,
                exact_diacritics,
            });
        }

        let full_best = best_field_match(
            &folded_fields,
            &self.full_text,
            &self.full_chars,
            &self.full_raw_lower,
        );

        let multi_bucket = match (worst_role, worst_token_kind) {
            (FieldRole::Primary, kind) if kind >= MatchKind::Substring => 7,
            (FieldRole::Primary, _) => 5,
            (FieldRole::Alias, kind) if kind >= MatchKind::Substring => 5,
            (FieldRole::Alias, _) => 3,
            (_, kind) if kind >= MatchKind::Substring => 2,
            _ => 1,
        };
        let (full_bucket, full_quality, full_diacritics) = match full_best {
            Some((bucket, _, fm)) => (bucket, fm.quality, u8::from(fm.exact_diacritics)),
            None => (0, 0, 0),
        };
        let avg_token_quality = token_quality / (self.tokens.len() as i32);

        Some(MatchRank {
            bucket: full_bucket.max(multi_bucket),
            worst_token_kind,
            role_score,
            quality: full_quality.saturating_add(avg_token_quality),
            exact_diacritics: exact_diacritics.saturating_add(full_diacritics),
        })
    }
}

fn best_field_match(
    folded_fields: &[(FieldRole, FoldedText)],
    needle_text: &str,
    needle_chars: &[char],
    raw_needle: &str,
) -> Option<(u8, FieldRole, FieldMatch)> {
    let mut best: Option<(u8, FieldRole, FieldMatch)> = None;
    for (role, field) in folded_fields {
        let allow_subsequence = matches!(role, FieldRole::Primary | FieldRole::Alias);
        let Some(fm) = match_slice(
            needle_text,
            needle_chars,
            raw_needle,
            field,
            allow_subsequence,
        ) else {
            continue;
        };
        let bucket = single_bucket(*role, fm.kind);
        if best.is_none_or(|prev| {
            (bucket, fm.quality, fm.exact_diacritics)
                > (prev.0, prev.2.quality, prev.2.exact_diacritics)
        }) {
            best = Some((bucket, *role, fm));
        }
    }
    best
}

/// Returns indices of matching `items` in ranked order.
/// Empty/whitespace queries preserve the original slice order; over-budget queries return empty.
pub(super) fn rank_indices<T>(
    query: &str,
    items: &[T],
    mut score_item: impl FnMut(&PreparedQuery, &T) -> Option<MatchRank>,
) -> Vec<usize> {
    match PreparedQuery::parse(query) {
        QueryParse::Empty => (0..items.len()).collect(),
        QueryParse::TooLong => Vec::new(),
        QueryParse::Ready(prepared) => {
            let mut ranked: Vec<(MatchRank, usize)> = items
                .iter()
                .enumerate()
                .filter_map(|(index, item)| score_item(&prepared, item).map(|rank| (rank, index)))
                .collect();
            ranked.sort_by_key(|&(rank, index)| (Reverse(rank), index));
            ranked.into_iter().map(|(_, index)| index).collect()
        }
    }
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

fn match_slice(
    needle_text: &str,
    needle: &[char],
    raw_needle: &str,
    hay: &FoldedText,
    allow_subsequence: bool,
) -> Option<FieldMatch> {
    if needle.is_empty() || hay.chars.is_empty() || needle.len() > hay.chars.len() {
        return None;
    }
    if hay.chars == needle {
        return Some(FieldMatch {
            kind: MatchKind::Exact,
            quality: 10_000,
            exact_diacritics: hay.raw_lower == raw_needle,
        });
    }
    if hay.chars.starts_with(needle) {
        let extra = (hay.chars.len() - needle.len()).min(500) as i32;
        return Some(FieldMatch {
            kind: MatchKind::Prefix,
            quality: 8_000 - extra,
            exact_diacritics: hay.raw_lower.starts_with(raw_needle),
        });
    }

    let mut word_prefix_pos: Option<usize> = None;
    let mut substring_pos: Option<usize> = None;
    let limit = hay.chars.len() - needle.len();
    for pos in 0..=limit {
        if hay.chars[pos..pos + needle.len()] == *needle {
            if substring_pos.is_none() {
                substring_pos = Some(pos);
            }
            if hay.word_start[pos] {
                word_prefix_pos = Some(pos);
                break;
            }
        }
    }
    if let Some(pos) = word_prefix_pos {
        let extra = (hay.chars.len() - needle.len()).min(500) as i32;
        return Some(FieldMatch {
            kind: MatchKind::WordPrefix,
            quality: 6_000 - (pos.min(500) as i32) * 4 - extra,
            exact_diacritics: hay.raw_lower.contains(raw_needle),
        });
    }
    if let Some(pos) = substring_pos {
        let extra = (hay.chars.len() - needle.len()).min(500) as i32;
        return Some(FieldMatch {
            kind: MatchKind::Substring,
            quality: 4_000 - (pos.min(500) as i32) * 4 - extra,
            exact_diacritics: hay.raw_lower.contains(raw_needle),
        });
    }
    if !allow_subsequence || needle.len() > MAX_SUBSEQUENCE_CHARS {
        return None;
    }
    let score = theme::score_subsequence(needle_text, &hay.text)?;
    Some(FieldMatch {
        kind: MatchKind::Subsequence,
        quality: score,
        exact_diacritics: hay.raw_lower.contains(raw_needle),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharKind {
    Separator,
    Lower,
    Upper,
    Digit,
}

impl FoldedText {
    fn fold(input: &str, max_chars: usize) -> Self {
        let mut text = String::with_capacity(input.len().min(max_chars));
        let mut chars = Vec::with_capacity(input.len().min(max_chars));
        let mut word_start = Vec::with_capacity(input.len().min(max_chars));
        let mut raw_lower = String::with_capacity(input.len().min(max_chars));
        let mut prev_kind = CharKind::Separator;
        let mut pending_space = false;
        let mut truncated = false;

        for raw_c in input.chars() {
            if is_combining_mark(raw_c) {
                if !chars.is_empty() && raw_lower.len() < max_chars * 4 {
                    raw_lower.push(raw_c);
                }
                continue;
            }
            let c = normalize_fullwidth(raw_c);
            if c.is_whitespace() {
                if !chars.is_empty() {
                    pending_space = true;
                }
                prev_kind = CharKind::Separator;
                continue;
            }
            if pending_space {
                if chars.len() >= max_chars {
                    truncated = true;
                    break;
                }
                text.push(' ');
                chars.push(' ');
                word_start.push(false);
                raw_lower.push(' ');
                pending_space = false;
            }
            if !c.is_alphanumeric() {
                if chars.len() >= max_chars {
                    truncated = true;
                    break;
                }
                text.push(c);
                chars.push(c);
                word_start.push(false);
                raw_lower.push(c);
                prev_kind = CharKind::Separator;
                continue;
            }

            let kind = if c.is_uppercase() {
                CharKind::Upper
            } else if c.is_numeric() {
                CharKind::Digit
            } else {
                CharKind::Lower
            };
            let starts_word = matches!(prev_kind, CharKind::Separator)
                || (prev_kind == CharKind::Lower && kind == CharKind::Upper)
                || (prev_kind == CharKind::Digit && kind != CharKind::Digit)
                || (matches!(prev_kind, CharKind::Lower | CharKind::Upper)
                    && kind == CharKind::Digit);

            for lc in c.to_lowercase() {
                raw_lower.push(lc);
            }
            if !push_folded_alnum(
                c,
                starts_word,
                max_chars,
                &mut text,
                &mut chars,
                &mut word_start,
            ) {
                truncated = true;
                break;
            }
            prev_kind = kind;
        }

        Self {
            text,
            chars,
            word_start,
            raw_lower,
            truncated,
        }
    }
}

fn normalize_fullwidth(c: char) -> char {
    match c as u32 {
        0xFF01..=0xFF5E => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        _ => c,
    }
}

fn is_combining_mark(c: char) -> bool {
    matches!(
        c as u32,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F
    )
}

fn push_folded_alnum(
    c: char,
    starts_word: bool,
    max_chars: usize,
    text: &mut String,
    chars: &mut Vec<char>,
    word_start: &mut Vec<bool>,
) -> bool {
    if let Some(expanded) = expand_ligature(c) {
        let mut first = starts_word;
        for ec in expanded.chars() {
            if chars.len() >= max_chars {
                return false;
            }
            text.push(ec);
            chars.push(ec);
            word_start.push(first);
            first = false;
        }
        return true;
    }
    if let Some(folded) = fold_single_char(c) {
        if chars.len() >= max_chars {
            return false;
        }
        text.push(folded);
        chars.push(folded);
        word_start.push(starts_word);
        return true;
    }
    let mut first = starts_word;
    for lc in c.to_lowercase() {
        if is_combining_mark(lc) {
            continue;
        }
        if chars.len() >= max_chars {
            return false;
        }
        let folded = fold_single_char(lc).unwrap_or(lc);
        text.push(folded);
        chars.push(folded);
        word_start.push(first);
        first = false;
    }
    true
}

fn expand_ligature(c: char) -> Option<&'static str> {
    Some(match c {
        'ß' | 'ẞ' => "ss",
        'æ' | 'Æ' => "ae",
        'œ' | 'Œ' => "oe",
        'þ' | 'Þ' => "th",
        'ĳ' | 'Ĳ' => "ij",
        'ﬀ' => "ff",
        'ﬁ' => "fi",
        'ﬂ' => "fl",
        'ﬃ' => "ffi",
        'ﬄ' => "ffl",
        _ => return None,
    })
}

fn fold_single_char(c: char) -> Option<char> {
    Some(match c {
        'À'..='Å' | 'à'..='å' | 'Ā'..='ą' | 'Ǎ' | 'ǎ' | 'Ạ'..='ặ' => 'a',
        'Ç' | 'ç' | 'Ć'..='č' => 'c',
        'Ð' | 'ð' | 'Ď'..='đ' => 'd',
        'È'..='Ë' | 'è'..='ë' | 'Ē'..='ě' | 'Ẹ'..='ệ' => 'e',
        'Ĝ'..='ģ' => 'g',
        'Ĥ'..='ħ' => 'h',
        'Ì'..='Ï' | 'ì'..='ï' | 'Ĩ'..='ı' | 'Ǐ' | 'ǐ' | 'Ỉ'..='ị' => 'i',
        'Ĵ' | 'ĵ' => 'j',
        'Ķ'..='ĸ' => 'k',
        'Ĺ'..='ł' => 'l',
        'Ñ' | 'ñ' | 'Ń'..='ň' => 'n',
        'Ò'..='Ö' | 'Ø' | 'ò'..='ö' | 'ø' | 'Ō'..='ő' | 'Ǒ' | 'ǒ' | 'Ơ' | 'ơ' | 'Ọ'..='ợ' => {
            'o'
        }
        'Ŕ'..='ř' => 'r',
        'Ś'..='š' | 'Ș' | 'ș' | 'ſ' => 's',
        'Ţ'..='ŧ' | 'Ț' | 'ț' => 't',
        'Ù'..='Ü' | 'ù'..='ü' | 'Ũ'..='ų' | 'Ǔ' | 'ǔ' | 'Ư' | 'ư' | 'Ụ'..='ự' => 'u',
        'Ŵ' | 'ŵ' => 'w',
        'Ý' | 'ý' | 'ÿ' | 'Ÿ' | 'Ŷ' | 'ŷ' | 'Ỳ'..='ỹ' => 'y',
        'Ź'..='ž' => 'z',
        'Ё' | 'ё' => 'е',
        'Ά' | 'ά' => 'α',
        'Έ' | 'έ' => 'ε',
        'Ή' | 'ή' => 'η',
        'Ί' | 'ί' | 'Ϊ' | 'ϊ' | 'ΐ' => 'ι',
        'Ό' | 'ό' => 'ο',
        'Ύ' | 'ύ' | 'Ϋ' | 'ϋ' | 'ΰ' => 'υ',
        'Ώ' | 'ώ' => 'ω',
        _ => return None,
    })
}
