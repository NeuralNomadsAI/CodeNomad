//! Lexical extraction and Markdown rewriting of bare file paths in prose and inline code.
//!
//! Pure helpers only: workspace existence verification and caching live in `rune-app`.

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::{borrow::Cow, ops::Range};

pub const BARE_PATH_MAX_CANDIDATES: usize = 64;

/// A 1-based line (and optional column or end line) extracted from `#L123`, `#L10-L20`,
/// `:123`, or `:10:5`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileLineTarget {
    pub start_line: usize,
    pub start_col: Option<usize>,
    pub end_line: Option<usize>,
}

/// One wrap range inside an inspected text slice: the literal href, its stripped file path,
/// and any parsed line/column anchor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BarePathPiece {
    pub start: usize,
    pub end: usize,
    pub href: String,
    pub path: String,
    pub anchor: Option<FileLineTarget>,
}

/// A bare-path prose token with an optional whole-token (`integral`) reading and its
/// ASCII-boundary fallback `pieces`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BarePathCandidate {
    pub start: usize,
    pub end: usize,
    /// End byte of the untrimmed raw token in the inspected slice (used to skip
    /// incomplete tokens touching the trailing edge while streaming).
    pub raw_end: usize,
    pub integral: Option<BarePathPiece>,
    pub pieces: Vec<BarePathPiece>,
}

/// A candidate reading discovered during a Markdown walk, ready for workspace lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectedBarePath {
    pub href: String,
    pub path: String,
    pub anchor: Option<FileLineTarget>,
    pub inline: bool,
}

fn is_unicode_mark(c: char) -> bool {
    matches!(
        c as u32,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x05BF
            | 0x05C1..=0x05C2
            | 0x05C4..=0x05C5
            | 0x05C7
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x06DF..=0x06E4
            | 0x06E7..=0x06E8
            | 0x06EA..=0x06ED
            | 0x0900..=0x0903
            | 0x093A..=0x094F
            | 0x0951..=0x0957
            | 0x0962..=0x0963
            | 0x0981..=0x0983
            | 0x09BC
            | 0x09BE..=0x09CD
            | 0x09D7
            | 0x09E2..=0x09E3
            | 0x0E31
            | 0x0E34..=0x0E3A
            | 0x0E47..=0x0E4E
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0x302A..=0x302F
            | 0x3099..=0x309A
            | 0xFE20..=0xFE2F
    )
}

fn is_script_char(c: char) -> bool {
    c.is_alphabetic() || c.is_numeric() || is_unicode_mark(c)
}

fn is_ascii_path_char(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'.' | b'_' | b'~' | b'+' | b'=' | b'@' | b'%' | b'-' | b'/' | b'\\'
        )
}

fn is_token_body_char(c: char) -> bool {
    if c.is_ascii() {
        is_ascii_path_char(c as u8)
    } else {
        is_script_char(c)
    }
}

fn is_inline_segment_char(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphanumeric() || matches!(c as u8, b'.' | b'_' | b'~' | b'+' | b'=' | b'-')
    } else {
        is_script_char(c)
    }
}

fn is_plain_stem_char(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphanumeric()
            || matches!(
                c as u8,
                b'.' | b'_' | b'~' | b'+' | b'=' | b'@' | b'%' | b'-'
            )
    } else {
        is_script_char(c)
    }
}

fn is_ascii_scheme_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')
}

fn is_separator(b: u8) -> bool {
    matches!(b, b'/' | b'\\')
}

fn is_trailing_punctuation(c: char) -> bool {
    matches!(
        c,
        '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '>' | '\'' | '"'
    )
}

fn is_url_stop(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '<' | '>'
                | '"'
                | '\''
                | ')'
                | ']'
                | '}'
                | '\u{3000}'..='\u{303F}'
                | '\u{FF00}'..='\u{FF0F}'
                | '\u{FF1A}'..='\u{FF20}'
                | '\u{FF3B}'..='\u{FF40}'
                | '\u{FF5B}'..='\u{FF65}'
        )
}

fn is_windows_drive_prefix(s: &str) -> bool {
    matches!(
        s.as_bytes(),
        [letter, b':', sep, ..] if letter.is_ascii_alphabetic() && is_separator(*sep)
    )
}

fn is_drive_with_double_separator(s: &str) -> bool {
    matches!(
        s.as_bytes(),
        [letter, b':', s1, s2, ..]
            if letter.is_ascii_alphabetic() && is_separator(*s1) && is_separator(*s2)
    )
}

fn is_url_rooted(s: &str) -> bool {
    matches!(s.as_bytes(), [s1, s2, ..] if is_separator(*s1) && is_separator(*s2))
}

fn is_numeric_ratio(s: &str) -> bool {
    let mut parts = 0usize;
    for part in s.split(['/', '\\']) {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        parts += 1;
    }
    parts >= 2
}

fn is_plain_file_name(s: &str) -> bool {
    if s.contains(['/', '\\']) {
        return false;
    }
    let Some((stem, ext)) = s.rsplit_once('.') else {
        return false;
    };
    if !(1..=8).contains(&ext.len()) || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    let mut stem_chars = 0usize;
    for ch in stem.chars() {
        if !is_plain_stem_char(ch) {
            return false;
        }
        stem_chars += 1;
    }
    stem_chars >= 2
}

fn is_inline_file_name(s: &str) -> bool {
    if s.contains(['/', '\\']) {
        return false;
    }
    let Some((stem, ext)) = s.rsplit_once('.') else {
        return false;
    };
    (1..=8).contains(&ext.len())
        && ext.bytes().all(|b| b.is_ascii_alphanumeric())
        && stem.chars().count() >= 2
}

fn is_inline_path(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let bytes = s.as_bytes();
    let mut rest = s;
    if is_windows_drive_prefix(rest) {
        if is_drive_with_double_separator(rest) {
            return false;
        }
        rest = &rest[3..];
    } else if bytes.first().copied().is_some_and(is_separator) {
        if is_url_rooted(rest) {
            return false;
        }
        rest = &rest[1..];
    }
    if let Some(last) = rest.as_bytes().last().copied()
        && is_separator(last)
    {
        rest = &rest[..rest.len() - 1];
    }
    if rest.is_empty() {
        return false;
    }
    for segment in rest.split(['/', '\\']) {
        if segment.is_empty() || !segment.chars().all(is_inline_segment_char) {
            return false;
        }
    }
    true
}

fn parse_positive_digits(s: &str) -> Option<(usize, usize)> {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let value = s[..digits].parse::<usize>().ok()?;
    (value >= 1).then_some((digits, value))
}

fn anchor_boundary_ok(after: &str, allow_colon: bool) -> bool {
    let Some(next) = after.chars().next() else {
        return true;
    };
    if next == '.' {
        // Reject `.md` / `.ts` right after an anchor (`docs/foo#L10.md`),
        // while allowing sentence-ending `.` (`src/app.ts#L10.`).
        return !after[1..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric());
    }
    if !allow_colon && next == ':' {
        return !after[1..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == ':');
    }
    !(next.is_ascii_alphanumeric() || matches!(next, '_' | '/' | '\\'))
}

fn parse_hash_line_anchor_prefix(s: &str) -> Option<(usize, FileLineTarget)> {
    let rest = s.strip_prefix("#L")?;
    let (n1, start_line) = parse_positive_digits(rest)?;
    let mut consumed = 2 + n1;
    let mut end_line = None;
    if let Some(after_dash) = s[consumed..].strip_prefix('-') {
        let (l_skip, tail) = match after_dash.strip_prefix('L') {
            Some(tail) => (1, tail),
            None => (0, after_dash),
        };
        if let Some((n2, end)) = parse_positive_digits(tail)
            && end >= start_line
        {
            consumed += 1 + l_skip + n2;
            end_line = Some(end);
        }
    }
    if !anchor_boundary_ok(&s[consumed..], true) {
        return None;
    }
    Some((
        consumed,
        FileLineTarget {
            start_line,
            start_col: None,
            end_line,
        },
    ))
}

fn parse_colon_line_anchor_prefix(s: &str) -> Option<(usize, FileLineTarget)> {
    let rest = s.strip_prefix(':')?;
    let (n1, start_line) = parse_positive_digits(rest)?;
    let mut consumed = 1 + n1;
    let mut start_col = None;
    if let Some(after_col) = s[consumed..].strip_prefix(':')
        && let Some((n2, col)) = parse_positive_digits(after_col)
    {
        consumed += 1 + n2;
        start_col = Some(col);
    }
    if !anchor_boundary_ok(&s[consumed..], false) {
        return None;
    }
    Some((
        consumed,
        FileLineTarget {
            start_line,
            start_col,
            end_line: None,
        },
    ))
}

fn looks_like_colon_anchor_base(base: &str) -> bool {
    if base.is_empty() || base.ends_with(['/', '\\', ':']) {
        return false;
    }
    // Reject single-letter drive prefixes (`C`) and bare scheme words (`http`, `javascript`).
    if base.contains(['/', '\\']) {
        return true;
    }
    base.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty()
            && (1..=8).contains(&ext.len())
            && ext.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

/// Splits a trailing `#L123`, `#L10-L20`, `:123`, or `:10:5` anchor from a file path or href.
pub fn split_line_anchor(href: &str) -> (&str, Option<FileLineTarget>) {
    if let Some((before, after)) = href.rsplit_once('#')
        && !before.is_empty()
        && let Some((len, target)) = parse_hash_line_anchor_prefix(&href[before.len()..])
        && len == 1 + after.len()
    {
        return (before, Some(target));
    }
    if let Some((before_last, last)) = href.rsplit_once(':')
        && !last.is_empty()
        && last.bytes().all(|b| b.is_ascii_digit())
        && let Ok(last_num) = last.parse::<usize>()
        && last_num >= 1
    {
        if let Some((before_first, mid)) = before_last.rsplit_once(':')
            && !mid.is_empty()
            && mid.bytes().all(|b| b.is_ascii_digit())
            && let Ok(first_num) = mid.parse::<usize>()
            && first_num >= 1
            && looks_like_colon_anchor_base(before_first)
        {
            return (
                before_first,
                Some(FileLineTarget {
                    start_line: first_num,
                    start_col: Some(last_num),
                    end_line: None,
                }),
            );
        }
        if looks_like_colon_anchor_base(before_last) {
            return (
                before_last,
                Some(FileLineTarget {
                    start_line: last_num,
                    start_col: None,
                    end_line: None,
                }),
            );
        }
    }
    (href, None)
}

fn has_uri_scheme(path: &str) -> bool {
    if is_windows_drive_prefix(path) {
        return false;
    }
    path.split_once(':').is_some_and(|(scheme, _)| {
        scheme
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
            && scheme.bytes().all(is_ascii_scheme_char)
    })
}

fn decode_percent_strict(path: &str) -> Cow<'_, str> {
    if !path.contains('%') {
        return Cow::Borrowed(path);
    }
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let (Some(&a), Some(&b)) = (bytes.get(i + 1), bytes.get(i + 2)) else {
                return Cow::Borrowed(path);
            };
            let (Some(hi), Some(lo)) = (hex_val(a), hex_val(b)) else {
                return Cow::Borrowed(path);
            };
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out)
        .map(Cow::Owned)
        .unwrap_or(Cow::Borrowed(path))
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn literal_path(href: &str) -> String {
    let normalized = href.replace('\\', "/");
    let mut s = normalized.as_str();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    while s.ends_with('/') && s.len() > 1 {
        let prev = s.as_bytes()[s.len() - 2];
        if prev == b'/' || prev == b':' {
            break;
        }
        s = &s[..s.len() - 1];
    }
    s.to_owned()
}

fn project_link_path_bare(href: &str) -> Option<String> {
    let trimmed = href.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let without_fragment = trimmed.split('#').next()?;
    if without_fragment.is_empty() || has_uri_scheme(without_fragment) {
        return None;
    }
    let raw = without_fragment.replace('\\', "/");
    if raw.starts_with("//") || raw.chars().any(char::is_control) {
        return None;
    }
    let decoded = decode_percent_strict(&raw);
    let path = decoded.replace('\\', "/");
    if path.starts_with("//") || path.chars().any(char::is_control) || has_uri_scheme(&path) {
        return None;
    }
    if path
        .strip_prefix('.')
        .is_some_and(|rest| rest.bytes().all(|b| b == b'/'))
    {
        return Some(".".into());
    }
    let mut cleaned = path.as_str();
    while let Some(rest) = cleaned.strip_prefix("./") {
        cleaned = rest;
    }
    while cleaned.ends_with('/') && cleaned.len() > 1 {
        let prev = cleaned.as_bytes()[cleaned.len() - 2];
        if prev == b'/' || prev == b':' {
            break;
        }
        cleaned = &cleaned[..cleaned.len() - 1];
    }
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

fn gated_base(base: &str) -> bool {
    if base.is_empty() || base.contains('@') {
        return false;
    }
    if is_drive_with_double_separator(base) || is_numeric_ratio(base) {
        return false;
    }
    let has_sep = base.contains(['/', '\\']);
    if !has_sep && !is_plain_file_name(base) {
        return false;
    }
    let Some(resolved) = project_link_path_bare(base) else {
        return false;
    };
    resolved == literal_path(base)
}

fn gated_piece(start: usize, href: &str) -> Option<BarePathPiece> {
    let (base, anchor) = split_line_anchor(href);
    if !gated_base(base) {
        return None;
    }
    Some(BarePathPiece {
        start,
        end: start + href.len(),
        href: href.to_owned(),
        path: base.to_owned(),
        anchor,
    })
}

fn trim_trailing_punct(s: &str) -> &str {
    s.trim_end_matches(is_trailing_punctuation)
}

fn url_span_len(s: &str, prev_byte: Option<u8>) -> Option<usize> {
    if is_url_rooted(s) {
        let end = s.find(is_url_stop).unwrap_or(s.len());
        return Some(end);
    }
    if prev_byte.is_some_and(is_ascii_scheme_char) {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes.first().is_none_or(|b| !b.is_ascii_alphabetic()) {
        return None;
    }
    let scheme_len = bytes
        .iter()
        .take_while(|&&b| is_ascii_scheme_char(b))
        .count();
    let after_scheme = &s[scheme_len..];
    let is_scheme_url = after_scheme.starts_with("://")
        || (after_scheme.starts_with(':')
            && matches!(
                s[..scheme_len].to_ascii_lowercase().as_str(),
                "mailto" | "javascript" | "data"
            ));
    if !is_scheme_url {
        return None;
    }
    let end = s.find(is_url_stop).unwrap_or(s.len());
    Some(end)
}

fn non_anchor_hash_span_len(s: &str) -> Option<usize> {
    if !s.starts_with('#') || parse_hash_line_anchor_prefix(s).is_some() {
        return None;
    }
    let mut end = 1;
    for (rel, ch) in s[1..].char_indices() {
        if !is_token_body_char(ch) {
            break;
        }
        end = 1 + rel + ch.len_utf8();
    }
    Some(end)
}

fn scan_prose_token(text: &str, start: usize) -> Option<usize> {
    let rest = &text[start..];
    let prev_byte = (start > 0).then(|| text.as_bytes()[start - 1]);
    let mut pos = start;
    if !prev_byte.is_some_and(is_ascii_scheme_char) && is_windows_drive_prefix(rest) {
        pos += 3;
    } else if let Some(ch) = rest.chars().next()
        && is_token_body_char(ch)
    {
        pos += ch.len_utf8();
    } else {
        return None;
    }
    while pos < text.len() {
        let tail = &text[pos..];
        let prev = text.as_bytes()[pos - 1];
        if !is_ascii_scheme_char(prev)
            && is_windows_drive_prefix(tail)
            && !is_drive_with_double_separator(tail)
        {
            pos += 3;
            continue;
        }
        if let Some((len, _)) = parse_hash_line_anchor_prefix(tail) {
            pos += len;
            // Absorb trailing non-ASCII prose glue (`看看src/app.ts#L10-L20吧`) so the
            // boundary-piece pass trims both edges cleanly without leaking an integral probe.
            for ch in text[pos..].chars() {
                if !ch.is_ascii() && is_script_char(ch) {
                    pos += ch.len_utf8();
                } else {
                    break;
                }
            }
            break;
        }
        if let Some((len, _)) = parse_colon_line_anchor_prefix(tail) {
            pos += len;
            for ch in text[pos..].chars() {
                if !ch.is_ascii() && is_script_char(ch) {
                    pos += ch.len_utf8();
                } else {
                    break;
                }
            }
            break;
        }
        let Some(ch) = tail.chars().next() else {
            break;
        };
        if is_token_body_char(ch) {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    Some(pos)
}

fn non_ascii_runs(s: &str) -> Vec<Range<usize>> {
    let mut runs = Vec::new();
    let mut run_start: Option<usize> = None;
    for (idx, ch) in s.char_indices() {
        if !ch.is_ascii() {
            if run_start.is_none() {
                run_start = Some(idx);
            }
        } else if let Some(start) = run_start.take() {
            runs.push(start..idx);
        }
    }
    if let Some(start) = run_start {
        runs.push(start..s.len());
    }
    runs
}

/// Non-overlapping leftmost-longest bare-path candidates in `text`, capped at
/// `BARE_PATH_MAX_CANDIDATES` readings (counting both integral probes and boundary pieces).
pub fn bare_path_candidates(text: &str) -> Vec<BarePathCandidate> {
    let mut candidates = Vec::new();
    let mut budget = BARE_PATH_MAX_CANDIDATES;
    let mut i = 0usize;
    while i < text.len() && budget > 0 {
        let rest = &text[i..];
        let prev = (i > 0).then(|| text.as_bytes()[i - 1]);
        if let Some(skip) = url_span_len(rest, prev) {
            i += skip.max(1);
            continue;
        }
        if let Some(skip) = non_anchor_hash_span_len(rest) {
            i += skip.max(1);
            continue;
        }
        let Some(raw_end) = scan_prose_token(text, i) else {
            i += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        };
        let start = i;
        i = raw_end;
        // Skip `#non-anchor` fragment suffixes glued to a token (`docs/issue#42.md`) so the
        // tail (`42.md`) never leaks as a separate root-level candidate.
        if i < text.len()
            && text.as_bytes()[i] == b'#'
            && let Some(skip) = non_anchor_hash_span_len(&text[i..])
        {
            i += skip;
            continue;
        }
        let trimmed = trim_trailing_punct(&text[start..raw_end]);
        if trimmed.is_empty() || is_url_rooted(trimmed) {
            continue;
        }
        let end = start + trimmed.len();
        let runs = non_ascii_runs(trimmed);
        if runs.is_empty() {
            if let Some(piece) = gated_piece(start, trimmed) {
                candidates.push(BarePathCandidate {
                    start,
                    end,
                    raw_end,
                    integral: None,
                    pieces: vec![piece],
                });
                budget -= 1;
            }
            continue;
        }
        let leading = runs.first().filter(|r| r.start == 0).cloned();
        let trailing = runs.last().filter(|r| r.end == trimmed.len()).cloned();
        let leading_is_segment = leading.as_ref().is_some_and(|r| {
            trimmed
                .as_bytes()
                .get(r.end)
                .copied()
                .is_some_and(is_separator)
        });
        let trailing_is_segment = trailing
            .as_ref()
            .is_some_and(|r| r.start > 0 && is_separator(trimmed.as_bytes()[r.start - 1]));
        let wraps_prose =
            leading.is_some() && trailing.is_some() && !leading_is_segment && !trailing_is_segment;
        let mut integral = if !wraps_prose {
            gated_piece(start, trimmed)
        } else {
            None
        };
        let mut pieces = Vec::new();
        let mut push_piece = |from: usize, to: usize| {
            let slice = trim_trailing_punct(&trimmed[from..to]);
            if !slice.is_empty()
                && let Some(piece) = gated_piece(start + from, slice)
            {
                pieces.push(piece);
            }
        };
        let mut cursor = leading.as_ref().map_or(0, |r| r.end);
        for run in &runs {
            if leading.as_ref() == Some(run) || trailing.as_ref() == Some(run) {
                continue;
            }
            if run.start > cursor {
                push_piece(cursor, run.start);
            }
            cursor = run.end;
        }
        let limit = trailing.as_ref().map_or(trimmed.len(), |r| r.start);
        if limit > cursor {
            push_piece(cursor, limit);
        }
        if integral.is_some() {
            if budget > 0 {
                budget -= 1;
            } else {
                integral = None;
            }
        }
        if pieces.len() > budget {
            pieces.truncate(budget);
        }
        budget -= pieces.len();
        if integral.is_some() || !pieces.is_empty() {
            candidates.push(BarePathCandidate {
                start,
                end,
                raw_end,
                integral,
                pieces,
            });
        }
    }
    candidates
}

/// An inline code span's single exact path candidate (optional `#L123`/`#L10-L20`/`:123`/`:10:5`
/// anchor preserved).
pub fn inline_code_candidate(text: &str) -> Option<BarePathPiece> {
    if text.is_empty() || text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let (base, anchor) = split_line_anchor(text);
    if !is_inline_path(base) || is_numeric_ratio(base) {
        return None;
    }
    if !base.contains(['/', '\\']) && !is_inline_file_name(base) {
        return None;
    }
    Some(BarePathPiece {
        start: 0,
        end: text.len(),
        href: text.to_owned(),
        path: base.to_owned(),
        anchor,
    })
}

fn markdown_options() -> Options {
    Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS
}

enum MarkdownSegment<'a> {
    TextRun(Range<usize>),
    InlineCode(Range<usize>, &'a str),
}

fn walk_markdown_segments(source: &str, mut on_segment: impl FnMut(MarkdownSegment<'_>)) {
    let mut code_block_depth = 0usize;
    let mut link_depth = 0usize;
    let mut image_depth = 0usize;
    let mut text_run: Option<Range<usize>> = None;

    let flush = |run: &mut Option<Range<usize>>, cb: &mut dyn FnMut(MarkdownSegment<'_>)| {
        if let Some(range) = run.take() {
            cb(MarkdownSegment::TextRun(range));
        }
    };

    for (event, range) in Parser::new_ext(source, markdown_options()).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => {
                flush(&mut text_run, &mut on_segment);
                code_block_depth += 1;
            }
            Event::End(TagEnd::CodeBlock) => {
                flush(&mut text_run, &mut on_segment);
                code_block_depth = code_block_depth.saturating_sub(1);
            }
            Event::Start(Tag::Link { .. }) => {
                flush(&mut text_run, &mut on_segment);
                link_depth += 1;
            }
            Event::End(TagEnd::Link) => {
                flush(&mut text_run, &mut on_segment);
                link_depth = link_depth.saturating_sub(1);
            }
            Event::Start(Tag::Image { .. }) => {
                flush(&mut text_run, &mut on_segment);
                image_depth += 1;
            }
            Event::End(TagEnd::Image) => {
                flush(&mut text_run, &mut on_segment);
                image_depth = image_depth.saturating_sub(1);
            }
            Event::Text(text) if code_block_depth == 0 && link_depth == 0 && image_depth == 0 => {
                let verbatim = source
                    .get(range.clone())
                    .is_some_and(|slice| slice == text.as_ref());
                if verbatim {
                    match &mut text_run {
                        Some(current) if current.end == range.start => current.end = range.end,
                        _ => {
                            flush(&mut text_run, &mut on_segment);
                            text_run = Some(range);
                        }
                    }
                } else {
                    flush(&mut text_run, &mut on_segment);
                }
            }
            Event::Code(code) if code_block_depth == 0 && link_depth == 0 && image_depth == 0 => {
                flush(&mut text_run, &mut on_segment);
                on_segment(MarkdownSegment::InlineCode(range, &code));
            }
            _ => {
                flush(&mut text_run, &mut on_segment);
            }
        }
    }
    flush(&mut text_run, &mut on_segment);
}

/// Collects every bare-path reading in `source` outside fenced/indented code blocks, existing
/// links, and images. While `streaming`, prose tokens touching the trailing edge of `source`
/// are skipped so incomplete tokens never trigger speculative directory listings.
pub fn collect_markdown_candidates(source: &str, streaming: bool) -> Vec<CollectedBarePath> {
    if !source.contains(['.', '/', '\\']) {
        return Vec::new();
    }
    let mut out = Vec::new();
    walk_markdown_segments(source, |segment| match segment {
        MarkdownSegment::TextRun(run) => {
            let slice = &source[run.clone()];
            if !slice.contains(['.', '/', '\\']) {
                return;
            }
            for candidate in bare_path_candidates(slice) {
                if streaming && run.start + candidate.raw_end == source.len() {
                    continue;
                }
                if let Some(integral) = candidate.integral {
                    out.push(CollectedBarePath {
                        href: integral.href,
                        path: integral.path,
                        anchor: integral.anchor,
                        inline: false,
                    });
                }
                for piece in candidate.pieces {
                    out.push(CollectedBarePath {
                        href: piece.href,
                        path: piece.path,
                        anchor: piece.anchor,
                        inline: false,
                    });
                }
            }
        }
        MarkdownSegment::InlineCode(_range, code) => {
            if let Some(piece) = inline_code_candidate(code) {
                out.push(CollectedBarePath {
                    href: piece.href,
                    path: piece.path,
                    anchor: piece.anchor,
                    inline: true,
                });
            }
        }
    });
    out
}

fn push_escaped_link_label(out: &mut String, label: &str) {
    for ch in label.chars() {
        if matches!(
            ch,
            '\\' | '[' | ']' | '*' | '_' | '~' | '`' | '|' | '<' | '>'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
}

fn push_escaped_link_dest(out: &mut String, dest: &str) {
    out.push('<');
    for ch in dest.chars() {
        match ch {
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '|' => out.push_str("%7C"),
            '\\' => out.push_str("\\\\"),
            ' ' => out.push_str("%20"),
            '\n' | '\r' | '\t' => {}
            _ => out.push(ch),
        }
    }
    out.push('>');
}

/// Rewrites verified bare paths in prose and inline code spans of `source` into Markdown links,
/// skipping fenced/indented code blocks, existing links, and images.
///
/// `resolve(href, is_inline)` returns `Some(dest_href)` when the path is confirmed to exist.
pub fn rewrite_markdown<'a>(
    source: &'a str,
    resolve: &dyn Fn(&str, bool) -> Option<String>,
) -> Cow<'a, str> {
    if !source.contains(['.', '/', '\\']) {
        return Cow::Borrowed(source);
    }
    let mut replacements: Vec<(Range<usize>, String)> = Vec::new();
    walk_markdown_segments(source, |segment| match segment {
        MarkdownSegment::TextRun(run) => {
            let slice = &source[run.clone()];
            if !slice.contains(['.', '/', '\\']) {
                return;
            }
            for candidate in bare_path_candidates(slice) {
                if let Some(integral) = candidate.integral
                    && let Some(dest) = resolve(&integral.href, false)
                {
                    let mut link = String::with_capacity(integral.href.len() + dest.len() + 8);
                    link.push('[');
                    push_escaped_link_label(&mut link, &integral.href);
                    link.push_str("](");
                    push_escaped_link_dest(&mut link, &dest);
                    link.push(')');
                    replacements.push((run.start + integral.start..run.start + integral.end, link));
                    continue;
                }
                for piece in candidate.pieces {
                    if let Some(dest) = resolve(&piece.href, false) {
                        let mut link = String::with_capacity(piece.href.len() + dest.len() + 8);
                        link.push('[');
                        push_escaped_link_label(&mut link, &piece.href);
                        link.push_str("](");
                        push_escaped_link_dest(&mut link, &dest);
                        link.push(')');
                        replacements.push((run.start + piece.start..run.start + piece.end, link));
                    }
                }
            }
        }
        MarkdownSegment::InlineCode(range, code) => {
            if let Some(piece) = inline_code_candidate(code)
                && let Some(dest) = resolve(&piece.href, true)
                && let Some(raw_code) = source.get(range.clone())
            {
                let mut link = String::with_capacity(raw_code.len() + dest.len() + 8);
                link.push('[');
                link.push_str(raw_code);
                link.push_str("](");
                push_escaped_link_dest(&mut link, &dest);
                link.push(')');
                replacements.push((range, link));
            }
        }
    });
    if replacements.is_empty() {
        return Cow::Borrowed(source);
    }
    let mut out = String::with_capacity(source.len() + replacements.len() * 16);
    let mut cursor = 0usize;
    for (range, replacement) in replacements {
        if range.start < cursor {
            continue;
        }
        let gap = &source[cursor..range.start];
        // A new `[` after an unescaped `!` would turn the link into an image.
        if let Some(prefix) = gap.strip_suffix('!')
            && prefix
                .bytes()
                .rev()
                .take_while(|&b| b == b'\\')
                .count()
                .is_multiple_of(2)
        {
            out.push_str(prefix);
            out.push_str("\\!");
        } else {
            out.push_str(gap);
        }
        out.push_str(&replacement);
        cursor = range.end;
    }
    out.push_str(&source[cursor..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_hrefs(text: &str) -> Vec<String> {
        bare_path_candidates(text)
            .into_iter()
            .flat_map(|c| c.integral.into_iter().chain(c.pieces))
            .map(|p| p.href)
            .collect()
    }

    #[test]
    fn extracts_prose_paths_non_ascii_and_anchors() {
        assert_eq!(all_hrefs("The fix lives in src/app.ts now"), ["src/app.ts"]);
        assert_eq!(all_hrefs("See README.md for details"), ["README.md"]);
        assert_eq!(all_hrefs("edit /abs/path.ts please"), ["/abs/path.ts"]);
        assert_eq!(all_hrefs("看看src/app.ts吧，就是那個檔案"), ["src/app.ts"]);

        let cjk = bare_path_candidates(
            "已写入 docs/superpowers/specs/2026-11-26-算法工作台MVP-design.md 定稿",
        );
        assert_eq!(cjk.len(), 1);
        assert_eq!(
            cjk[0].integral.as_ref().map(|p| p.href.as_str()),
            Some("docs/superpowers/specs/2026-11-26-算法工作台MVP-design.md")
        );
        assert_eq!(
            cjk[0]
                .pieces
                .iter()
                .map(|p| p.href.as_str())
                .collect::<Vec<_>>(),
            ["docs/superpowers/specs/2026-11-26-", "MVP-design.md"]
        );

        let wrapped = bare_path_candidates("看看src/app.ts吧，就是那個檔案");
        assert!(wrapped[0].integral.is_none());
        assert_eq!(
            wrapped[0]
                .pieces
                .iter()
                .map(|p| p.href.as_str())
                .collect::<Vec<_>>(),
            ["src/app.ts"]
        );

        let glued = bare_path_candidates("对比 src/app.ts和docs/x.md 一下");
        assert_eq!(
            glued[0].integral.as_ref().map(|p| p.href.as_str()),
            Some("src/app.ts和docs/x.md")
        );
        assert_eq!(
            glued[0]
                .pieces
                .iter()
                .map(|p| p.href.as_str())
                .collect::<Vec<_>>(),
            ["src/app.ts", "docs/x.md"]
        );

        assert_eq!(
            bare_path_candidates("已写入 算法工作台MVP-design.md 了")[0]
                .integral
                .as_ref()
                .map(|p| p.href.as_str()),
            Some("算法工作台MVP-design.md")
        );
        assert_eq!(
            bare_path_candidates(r"open C:\repo\中文\app.ts there")[0]
                .integral
                .as_ref()
                .map(|p| p.href.as_str()),
            Some(r"C:\repo\中文\app.ts")
        );
        assert_eq!(
            bare_path_candidates("see docs/результаты.md now")[0]
                .integral
                .as_ref()
                .map(|p| p.href.as_str()),
            Some("docs/результаты.md")
        );
        assert_eq!(
            bare_path_candidates("规格写在 docs/算法.md，两处待确认。")[0]
                .integral
                .as_ref()
                .map(|p| p.href.as_str()),
            Some("docs/算法.md")
        );
        assert_eq!(
            bare_path_candidates("脚本/启动")[0]
                .integral
                .as_ref()
                .map(|p| p.href.as_str()),
            Some("脚本/启动")
        );
        assert_eq!(
            bare_path_candidates("放进 项目/v2/启动 里")[0]
                .integral
                .as_ref()
                .map(|p| p.href.as_str()),
            Some("项目/v2/启动")
        );
        assert_eq!(
            bare_path_candidates("看看README.md.吧")[0]
                .pieces
                .iter()
                .map(|p| p.href.as_str())
                .collect::<Vec<_>>(),
            ["README.md"]
        );
        assert_eq!(
            bare_path_candidates(r"打开C:\repo\src\app.ts")[0]
                .pieces
                .iter()
                .map(|p| p.href.as_str())
                .collect::<Vec<_>>(),
            [r"C:\repo\src\app.ts"]
        );
        let win_wrapped = bare_path_candidates(r"看看C:\repo\src\app.ts吧");
        assert!(win_wrapped[0].integral.is_none());
        assert_eq!(
            win_wrapped[0]
                .pieces
                .iter()
                .map(|p| p.href.as_str())
                .collect::<Vec<_>>(),
            [r"C:\repo\src\app.ts"]
        );
        assert_eq!(
            all_hrefs("see File:/fixture-root/README.md now"),
            ["/fixture-root/README.md"]
        );
        assert_eq!(all_hrefs("see 100%.md now"), ["100%.md"]);
    }

    #[test]
    fn preserves_line_and_column_anchors_in_prose_and_inline_code() {
        let prose = bare_path_candidates(
            "Check src/app.ts#L123, src/app.ts#L10-L20, src/app.ts:123, and src/app.ts:10:5.",
        );
        let pieces: Vec<_> = prose.into_iter().flat_map(|c| c.pieces).collect();
        assert_eq!(
            pieces
                .iter()
                .map(|p| (p.href.as_str(), p.path.as_str(), p.anchor))
                .collect::<Vec<_>>(),
            vec![
                (
                    "src/app.ts#L123",
                    "src/app.ts",
                    Some(FileLineTarget {
                        start_line: 123,
                        start_col: None,
                        end_line: None,
                    }),
                ),
                (
                    "src/app.ts#L10-L20",
                    "src/app.ts",
                    Some(FileLineTarget {
                        start_line: 10,
                        start_col: None,
                        end_line: Some(20),
                    }),
                ),
                (
                    "src/app.ts:123",
                    "src/app.ts",
                    Some(FileLineTarget {
                        start_line: 123,
                        start_col: None,
                        end_line: None,
                    }),
                ),
                (
                    "src/app.ts:10:5",
                    "src/app.ts",
                    Some(FileLineTarget {
                        start_line: 10,
                        start_col: Some(5),
                        end_line: None,
                    }),
                ),
            ]
        );

        let cjk_anchor = bare_path_candidates("看看src/app.ts:10:5吧 和 docs/算法.md#L10-L20。");
        assert!(cjk_anchor[0].integral.is_none());
        assert_eq!(cjk_anchor[0].pieces[0].href, "src/app.ts:10:5");
        assert_eq!(cjk_anchor[0].pieces[0].path, "src/app.ts");
        assert_eq!(
            cjk_anchor[1].integral.as_ref().map(|p| p.href.as_str()),
            Some("docs/算法.md#L10-L20")
        );
        assert_eq!(
            cjk_anchor[1].integral.as_ref().map(|p| p.path.as_str()),
            Some("docs/算法.md")
        );

        let sentence_colon =
            bare_path_candidates("In src/app.ts:12: the bug, and src/app.ts:12:5: here.");
        let sentence_pieces: Vec<_> = sentence_colon.into_iter().flat_map(|c| c.pieces).collect();
        assert_eq!(
            sentence_pieces
                .iter()
                .map(|p| (p.href.as_str(), p.anchor))
                .collect::<Vec<_>>(),
            vec![
                (
                    "src/app.ts:12",
                    Some(FileLineTarget {
                        start_line: 12,
                        start_col: None,
                        end_line: None,
                    }),
                ),
                (
                    "src/app.ts:12:5",
                    Some(FileLineTarget {
                        start_line: 12,
                        start_col: Some(5),
                        end_line: None,
                    }),
                ),
            ]
        );
        for invalid_colon in ["src/app.ts:12:0", "src/app.ts:12:abc", "src/app.ts:12::foo"] {
            let found = bare_path_candidates(invalid_colon);
            let piece = &found[0].pieces[0];
            assert_eq!(piece.href, "src/app.ts", "{invalid_colon}");
            assert_eq!(piece.anchor, None, "{invalid_colon}");
        }

        for (raw, path, anchor) in [
            (
                "src/app.ts#L123",
                "src/app.ts",
                Some(FileLineTarget {
                    start_line: 123,
                    start_col: None,
                    end_line: None,
                }),
            ),
            (
                "docs/算法工作台MVP-design.md#L10-L20",
                "docs/算法工作台MVP-design.md",
                Some(FileLineTarget {
                    start_line: 10,
                    start_col: None,
                    end_line: Some(20),
                }),
            ),
            (
                "src/app.ts:123",
                "src/app.ts",
                Some(FileLineTarget {
                    start_line: 123,
                    start_col: None,
                    end_line: None,
                }),
            ),
            (
                r"C:\repo\src\app.ts:10:5",
                r"C:\repo\src\app.ts",
                Some(FileLineTarget {
                    start_line: 10,
                    start_col: Some(5),
                    end_line: None,
                }),
            ),
            (
                "README.md:42",
                "README.md",
                Some(FileLineTarget {
                    start_line: 42,
                    start_col: None,
                    end_line: None,
                }),
            ),
        ] {
            let piece = inline_code_candidate(raw).expect(raw);
            assert_eq!(piece.href, raw);
            assert_eq!(piece.path, path);
            assert_eq!(piece.anchor, anchor);
        }
    }

    #[test]
    fn rejects_urls_emails_numeric_ratios_fragments_percent_escapes_and_caps_readings() {
        for rejected in [
            "visit https://example.com/x",
            "see https://example.com/资料README.md now",
            "see //example.com/资料README.md now",
            "see http://127.0.0.1:8123/src/app.ts now",
            "see file:///work/README.md now",
            "mail me at a@b.c please",
            "mail 用户@例子.com now",
            "see mailto:a@b.c",
            "jump to #fragment",
            "jump to #README.md",
            "see docs/issue#42.md",
            "see docs/%E7%AE%97.md",
            "just hello",
            "visit s://example.com/x",
            "27/11/2026 passed 52/52 checks and 7/10 or 989/1000",
        ] {
            assert!(
                all_hrefs(rejected).is_empty(),
                "expected no candidates in {rejected:?}, got {:?}",
                all_hrefs(rejected)
            );
        }

        assert_eq!(
            all_hrefs("see docs/2026-11-26-plan.md and 2026/notes.md"),
            ["docs/2026-11-26-plan.md", "2026/notes.md"]
        );

        let glued = (0..BARE_PATH_MAX_CANDIDATES * 3)
            .map(|i| format!("d{i}/x.md"))
            .collect::<Vec<_>>()
            .join("和");
        let capped = bare_path_candidates(&glued);
        assert_eq!(capped.len(), 1);
        let readings = usize::from(capped[0].integral.is_some()) + capped[0].pieces.len();
        assert_eq!(readings, BARE_PATH_MAX_CANDIDATES);

        for invalid in [
            " src/app.ts ",
            "src/app.ts!",
            "src/app.ts?",
            "src/a\tpp.ts",
            "src/app.ts\n",
            "//host/app.ts",
            ".//src/app.ts",
            "https://example.test/guide#README.md",
            "npm run build",
            "useState",
            "docs/issue#42.md",
            "issue#42",
            "docs/%E7%AE%97.md",
            "./docs/issue#42.md",
            "27/11/2026",
            "989/1000",
            "foo:123",
            "12:34",
            "src/app.ts:0",
            "src/app.ts#L0",
        ] {
            assert!(
                inline_code_candidate(invalid).is_none(),
                "expected inline reject for {invalid:?}"
            );
        }
        assert_eq!(
            inline_code_candidate("src/app.ts.").map(|p| p.href),
            Some("src/app.ts.".into())
        );
        assert_eq!(
            inline_code_candidate("前端-v2/run-测试").map(|p| p.href),
            Some("前端-v2/run-测试".into())
        );
    }

    #[test]
    fn bang_before_verified_path_keeps_text_and_link() {
        let source = r"!README.md !`README.md` \!README.md \\!README.md";
        let rewritten = rewrite_markdown(source, &|href, _| {
            (href == "README.md").then(|| href.to_owned())
        });
        let mut visible = String::new();
        let mut links = Vec::new();
        for event in Parser::new_ext(&rewritten, markdown_options()) {
            match event {
                Event::Start(Tag::Image { .. }) => panic!("unexpected image: {rewritten}"),
                Event::Start(Tag::Link { dest_url, .. }) => links.push(dest_url.into_string()),
                Event::Text(text) | Event::Code(text) => visible.push_str(&text),
                _ => {}
            }
        }
        assert_eq!(visible, r"!README.md !README.md !README.md \!README.md");
        assert_eq!(links, ["README.md"; 4]);
    }

    #[test]
    fn rewrites_prose_and_inline_code_while_skipping_fences_links_and_images() {
        let md = concat!(
            "Check src/my_file.rs:10:5 and `docs/算法.md#L10-L20`.\n\n",
            "```rust\nsrc/my_file.rs\n```\n\n",
            "[keep](src/my_file.rs) ![src/my_file.rs](img.png) ![src/my_file.rs]()\n"
        );
        let out = rewrite_markdown(md, &|href, _| {
            let (base, _) = split_line_anchor(href);
            matches!(base, "src/my_file.rs" | "docs/算法.md").then(|| href.to_owned())
        });
        assert_eq!(
            out,
            concat!(
                "Check [src/my\\_file.rs:10:5](<src/my_file.rs:10:5>) and [`docs/算法.md#L10-L20`](<docs/算法.md#L10-L20>).\n\n",
                "```rust\nsrc/my_file.rs\n```\n\n",
                "[keep](src/my_file.rs) ![src/my_file.rs](img.png) ![src/my_file.rs]()\n"
            )
        );
        // Verify parsed plain text of the rewritten paragraph is identical to original visible text.
        let mut links = Vec::new();
        let mut rendered = String::new();
        for event in Parser::new_ext(&out, markdown_options()) {
            match event {
                Event::Start(Tag::Link { dest_url, .. }) => links.push(dest_url.into_string()),
                Event::Text(t) | Event::Code(t) => rendered.push_str(&t),
                _ => {}
            }
        }
        assert_eq!(
            links,
            [
                "src/my_file.rs:10:5",
                "docs/算法.md#L10-L20",
                "src/my_file.rs"
            ]
        );
        assert!(rendered.contains("Check src/my_file.rs:10:5 and docs/算法.md#L10-L20."));
    }

    #[test]
    fn streaming_collection_skips_incomplete_trailing_token_and_handles_multibyte_utf8() {
        assert!(collect_markdown_candidates("See src/app", true).is_empty());
        assert!(collect_markdown_candidates("See src/app.", true).is_empty());
        assert!(collect_markdown_candidates("See docs/算", true).is_empty());
        assert!(collect_markdown_candidates("See 🦀/test.rs", true).is_empty());
        assert_eq!(
            collect_markdown_candidates("See src/app.ts and next", true)
                .into_iter()
                .map(|c| c.href)
                .collect::<Vec<_>>(),
            ["src/app.ts"]
        );
        assert_eq!(
            collect_markdown_candidates("See src/app.ts", false)
                .into_iter()
                .map(|c| c.href)
                .collect::<Vec<_>>(),
            ["src/app.ts"]
        );
        // Arbitrary multi-byte UTF-8 around punctuation must never panic.
        for sample in [
            "🦀:10:5/é\u{0301}/नेपाली/עִבְרִית/العربية/算法.md#L1-L2",
            "🔥🔥🔥",
            "a/🦀/b.rs:1:2",
            "docs/e\u{0301}.md",
        ] {
            let _ = bare_path_candidates(sample);
            let _ = inline_code_candidate(sample);
            let _ = collect_markdown_candidates(sample, false);
            let _ = collect_markdown_candidates(sample, true);
        }
    }
}
