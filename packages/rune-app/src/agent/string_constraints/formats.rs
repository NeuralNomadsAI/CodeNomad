use super::date_time::{
    is_valid_date_time, is_weekday_name, next_date_piece, parse_iso_year_prefix, parse_month_name,
    parse_tz_offset_ms, parse_year_2_or_4, split_first_date_token, take_1_or_2_digits,
};
use super::{MatchOutcome, is_es_whitespace, trim_es};
pub(super) fn is_valid_email(value: &str) -> bool {
    // Match OpenCode's ECMAScript email predicate `/^[^\s@]+@[^\s@]+\.[^\s@]+$/`.
    if value.is_empty() || value.chars().any(is_es_whitespace) {
        return false;
    }
    let mut parts = value.split('@');
    let Some(local) = parts.next() else {
        return false;
    };
    let Some(domain) = parts.next() else {
        return false;
    };
    if parts.next().is_some() || local.is_empty() || domain.len() < 3 {
        return false;
    }
    domain
        .char_indices()
        .any(|(idx, ch)| ch == '.' && idx > 0 && idx + 1 < domain.len())
}

pub(super) fn is_valid_uri(value: &str) -> bool {
    if value.is_empty() {
        return false;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        reqwest::Url::parse(value).is_ok()
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::Url::new(value).is_ok()
    }
}

pub(super) fn parse_ascii_digits(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u32>().ok()
}

pub(super) fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

pub(super) fn is_valid_date(value: &str) -> bool {
    if !value.is_ascii() {
        return false;
    }
    let b = value.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let Some(year) = parse_ascii_digits(&value[0..4]) else {
        return false;
    };
    let Some(month) = parse_ascii_digits(&value[5..7]) else {
        return false;
    };
    let Some(day) = parse_ascii_digits(&value[8..10]) else {
        return false;
    };
    (1..=12).contains(&month) && (1..=days_in_month(year, month)).contains(&day)
}

fn has_date_time_defer_cue(s: &str) -> bool {
    let prefix = s.find('(').map_or(s, |idx| &s[..idx]);
    let bytes = prefix.as_bytes();
    let has_signed_offset = bytes
        .windows(2)
        .any(|w| matches!(w[0], b'+' | b'-') && w[1].is_ascii_digit());
    let has_clock_colon = bytes
        .windows(3)
        .any(|w| w[0].is_ascii_digit() && w[1] == b':' && w[2].is_ascii_digit());
    prefix
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| {
            parse_month_name(tok).is_some()
                || tok.eq_ignore_ascii_case("GMT")
                || tok.eq_ignore_ascii_case("UTC")
                || tok.eq_ignore_ascii_case("UT")
                || tok.eq_ignore_ascii_case("AM")
                || tok.eq_ignore_ascii_case("PM")
                || matches!(
                    tok.to_ascii_uppercase().as_str(),
                    "EST" | "EDT" | "CST" | "CDT" | "MST" | "MDT" | "PST" | "PDT"
                )
        })
        || has_signed_offset
        || has_clock_colon
        || (s.contains('(') && s.ends_with(')'))
}

fn has_invalid_clock_time(s: &str) -> bool {
    let trimmed = s.strip_prefix(',').unwrap_or(s).trim_start();
    let Some((hour, after_hour)) = take_1_or_2_digits(trimmed) else {
        return false;
    };
    let Some(after_h_colon) = after_hour.strip_prefix(':') else {
        return false;
    };
    let Some((minute, mut tail)) = take_1_or_2_digits(after_h_colon) else {
        return true;
    };
    let mut second = 0u32;
    if let Some(after_colon) = tail.strip_prefix(':') {
        let Some((sec, after_sec)) = take_1_or_2_digits(after_colon) else {
            return true;
        };
        if sec > 59 {
            return true;
        }
        second = sec;
        tail = after_sec;
    }
    if minute > 59 || hour > 24 || (hour == 24 && (minute != 0 || second != 0)) {
        return true;
    }
    if tail.as_bytes().first().is_some_and(u8::is_ascii_whitespace) {
        let rem = tail.trim_start();
        let is_ampm = rem.as_bytes().get(..2).is_some_and(|p| {
            (p.eq_ignore_ascii_case(b"AM") || p.eq_ignore_ascii_case(b"PM"))
                && rem.as_bytes().get(2).is_none_or(u8::is_ascii_whitespace)
        });
        if is_ampm && hour > 12 {
            return true;
        }
    }
    false
}

fn looks_like_rejected_known_date_shape(s: &str) -> bool {
    if s.starts_with("-000000") {
        return true;
    }
    // Reject invalid ISO dates (invalid month/day/range/time), except valid ISO dates with a
    // space/comma tail carrying timezone/meridiem/parenthesized cues that JS `Date` can accept.
    if let Some((_year, ylen)) = parse_iso_year_prefix(s) {
        let tail = &s.as_bytes()[ylen..];
        if tail.is_empty() || tail[0] == b'-' {
            let deferrable_iso_tail = s[ylen..]
                .strip_prefix('-')
                .and_then(take_1_or_2_digits)
                .filter(|&(m, _)| (1..=12).contains(&m))
                .and_then(|(_m, rest)| {
                    if let Some(after_m_dash) = rest.strip_prefix('-') {
                        take_1_or_2_digits(after_m_dash)
                            .filter(|&(d, _)| (1..=31).contains(&d))
                            .map(|(_, after_d)| after_d)
                    } else {
                        Some(rest)
                    }
                })
                .is_some_and(|after_d| {
                    let sep_ok = after_d.starts_with(' ') || after_d.starts_with(',');
                    if !sep_ok {
                        return false;
                    }
                    let trimmed = after_d.strip_prefix(',').unwrap_or(after_d).trim_start();
                    parse_tz_offset_ms(trimmed, true).is_some()
                        || (!has_invalid_clock_time(trimmed) && has_date_time_defer_cue(trimmed))
                });
            return !deferrable_iso_tail;
        }
    }
    // Reject invalid numeric `A/B/C` or `A-B-C` dates (`99/99/2026`, `2/32/2026`, `13-01-2026`),
    // while deferring valid numeric dates with unrecognized non-ISO time/offset tails.
    let (date_part, after_date) = split_first_date_token(s);
    let first_sep = date_part.bytes().position(|b| matches!(b, b'/' | b'-'));
    if let Some(sep_idx) = first_sep
        && sep_idx > 0
        && date_part.as_bytes()[..sep_idx]
            .iter()
            .all(u8::is_ascii_digit)
    {
        let sep = date_part.as_bytes()[sep_idx];
        let rest = &date_part[sep_idx + 1..];
        if let Some(second_sep) = rest.bytes().position(|b| b == sep)
            && second_sep > 0
            && rest.as_bytes()[..second_sep].iter().all(u8::is_ascii_digit)
        {
            let p1 = &date_part[..sep_idx];
            let p2 = &rest[..second_sep];
            let p3 = &rest[second_sep + 1..];
            let valid_triple = if p1.len() == 4 && sep != b'-' {
                parse_ascii_digits(p1)
                    .zip(parse_ascii_digits(p2))
                    .zip(parse_ascii_digits(p3))
                    .filter(|&((_, m), _)| p2.len() <= 2 && p3.len() <= 2 && (1..=12).contains(&m))
                    .is_some_and(|((_, _), d)| (1..=31).contains(&d))
            } else if p1.len() <= 2 && p2.len() <= 2 {
                parse_ascii_digits(p1)
                    .zip(parse_ascii_digits(p2))
                    .zip(parse_year_2_or_4(p3))
                    .filter(|&((m, _), _)| (1..=12).contains(&m))
                    .is_some_and(|((_, d), _)| (1..=31).contains(&d))
            } else {
                false
            };
            let trimmed_tail = after_date
                .strip_prefix(',')
                .unwrap_or(after_date)
                .trim_start();
            let deferrable_tail = valid_triple
                && !trimmed_tail.is_empty()
                && !has_invalid_clock_time(trimmed_tail)
                && has_date_time_defer_cue(trimmed_tail);
            return !deferrable_tail;
        }
    }
    // Reject 3-token named-month dates with impossible days (`Jan 99, 2026`, `Feb 32, 2026`).
    if let Some((mut t1, mut rest)) = next_date_piece(s) {
        if is_weekday_name(t1) {
            if let Some((nt, nr)) = next_date_piece(rest) {
                t1 = nt;
                rest = nr;
            }
        }
        if let Some((t2, r2)) = next_date_piece(rest)
            && let Some((t3, _)) = next_date_piece(r2)
        {
            let day_year = if let Some(m) = parse_month_name(t1) {
                parse_ascii_digits(t2)
                    .zip(parse_year_2_or_4(t3))
                    .map(|(d, y)| (y, m, d))
            } else if let Some(m) = parse_month_name(t2) {
                if t1.len() == 4 {
                    parse_ascii_digits(t1)
                        .zip(parse_ascii_digits(t3))
                        .map(|(y, d)| (i64::from(y), m, d))
                } else {
                    parse_ascii_digits(t1)
                        .zip(parse_year_2_or_4(t3))
                        .map(|(d, y)| (y, m, d))
                }
            } else {
                None
            };
            if let Some((_y, _m, d)) = day_year
                && !(1..=31).contains(&d)
            {
                return true;
            }
        }
    }
    false
}

pub(super) fn classify_date_time(value: &str) -> MatchOutcome {
    let s = trim_es(value);
    let prefix = s.find('(').map_or(s, |idx| &s[..idx]);
    if s.is_empty() || !prefix.is_ascii() || !prefix.bytes().any(|b| b.is_ascii_digit()) {
        return MatchOutcome::NoMatch;
    }
    if is_valid_date_time(s) {
        return MatchOutcome::Matched;
    }
    if looks_like_rejected_known_date_shape(s) {
        return MatchOutcome::NoMatch;
    }
    // Defer unclassified JS Date-like formats (e.g. `Jan 1970`, `1970-01-01 GMT+0100`, or exotic
    // parenthesized timezone annotations) to OpenCode rather than falsely rejecting valid defaults.
    if has_date_time_defer_cue(s) {
        MatchOutcome::Deferred
    } else {
        MatchOutcome::NoMatch
    }
}
