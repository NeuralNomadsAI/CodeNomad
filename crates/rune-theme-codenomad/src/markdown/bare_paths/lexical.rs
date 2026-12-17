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

pub(super) fn is_script_char(c: char) -> bool {
    c.is_alphabetic() || c.is_numeric() || is_unicode_mark(c)
}

fn is_ascii_path_char(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'.' | b'_' | b'~' | b'+' | b'=' | b'@' | b'%' | b'-' | b'/' | b'\\'
        )
}

pub(super) fn is_token_body_char(c: char) -> bool {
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

pub(super) fn is_ascii_scheme_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')
}

pub(super) fn is_separator(b: u8) -> bool {
    matches!(b, b'/' | b'\\')
}

fn is_trailing_punctuation(c: char) -> bool {
    matches!(
        c,
        '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '>' | '\'' | '"'
    )
}

pub(super) fn trim_trailing_punct(s: &str) -> &str {
    s.trim_end_matches(is_trailing_punctuation)
}

pub(super) fn is_url_stop(c: char) -> bool {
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

pub(super) fn is_windows_drive_prefix(s: &str) -> bool {
    matches!(
        s.as_bytes(),
        [letter, b':', sep, ..] if letter.is_ascii_alphabetic() && is_separator(*sep)
    )
}

pub(super) fn is_drive_with_double_separator(s: &str) -> bool {
    matches!(
        s.as_bytes(),
        [letter, b':', s1, s2, ..]
            if letter.is_ascii_alphabetic() && is_separator(*s1) && is_separator(*s2)
    )
}

pub(super) fn is_url_rooted(s: &str) -> bool {
    matches!(s.as_bytes(), [s1, s2, ..] if is_separator(*s1) && is_separator(*s2))
}

pub(super) fn is_numeric_ratio(s: &str) -> bool {
    let mut parts = 0usize;
    for part in s.split(['/', '\\']) {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        parts += 1;
    }
    parts >= 2
}

pub(super) fn is_plain_file_name(s: &str) -> bool {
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

pub(super) fn is_inline_file_name(s: &str) -> bool {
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

pub(super) fn is_inline_path(s: &str) -> bool {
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
