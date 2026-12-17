use super::FileLineTarget;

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

pub(super) fn parse_hash_line_anchor_prefix(s: &str) -> Option<(usize, FileLineTarget)> {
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

pub(super) fn parse_colon_line_anchor_prefix(s: &str) -> Option<(usize, FileLineTarget)> {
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
