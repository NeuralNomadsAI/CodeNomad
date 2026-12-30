use std::{borrow::Cow, ops::Range};

use super::{
    BARE_PATH_MAX_CANDIDATES, BarePathCandidate, BarePathPiece,
    anchor::{parse_colon_line_anchor_prefix, parse_hash_line_anchor_prefix, split_line_anchor},
    lexical::{
        is_ascii_scheme_char, is_drive_with_double_separator, is_inline_file_name, is_inline_path,
        is_numeric_ratio, is_plain_file_name, is_script_char, is_separator, is_token_body_char,
        is_url_rooted, is_url_stop, is_windows_drive_prefix, trim_trailing_punct,
    },
};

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

fn slash_normalized(s: &str) -> Cow<'_, str> {
    if s.contains('\\') {
        Cow::Owned(s.replace('\\', "/"))
    } else {
        Cow::Borrowed(s)
    }
}

fn literal_path(href: &str) -> String {
    let normalized = slash_normalized(href);
    let mut s = normalized.as_ref();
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
    if s.len() == normalized.len() {
        return normalized.into_owned();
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
    let raw = slash_normalized(without_fragment);
    if raw.starts_with("//") || raw.chars().any(char::is_control) {
        return None;
    }
    let decoded = decode_percent_strict(&raw);
    let path = if decoded.contains('\\') {
        Cow::Owned(decoded.replace('\\', "/"))
    } else {
        decoded
    };
    if path.starts_with("//") || path.chars().any(char::is_control) || has_uri_scheme(&path) {
        return None;
    }
    if path
        .strip_prefix('.')
        .is_some_and(|rest| rest.bytes().all(|b| b == b'/'))
    {
        return Some(".".into());
    }
    let mut cleaned = path.as_ref();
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
    if cleaned.is_empty() {
        return None;
    }
    if cleaned.len() == path.len() {
        return Some(path.into_owned());
    }
    Some(cleaned.to_owned())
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
    let scheme = &s[..scheme_len];
    let is_scheme_url = after_scheme.starts_with("://")
        || (after_scheme.starts_with(':')
            && (scheme.eq_ignore_ascii_case("mailto")
                || scheme.eq_ignore_ascii_case("javascript")
                || scheme.eq_ignore_ascii_case("data")));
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
