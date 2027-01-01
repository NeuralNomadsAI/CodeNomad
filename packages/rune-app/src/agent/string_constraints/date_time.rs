use super::formats::parse_ascii_digits;
use super::local_date_time::days_from_civil;
use super::trim_es;
pub(super) struct ParsedDateTime {
    pub(super) year: i64,
    pub(super) month: u32,
    pub(super) day: u32,
    pub(super) hour: u32,
    pub(super) minute: u32,
    pub(super) second: u32,
    pub(super) millis: u32,
    pub(super) tz_offset_ms: Option<i64>,
    pub(super) has_time: bool,
}

pub(super) fn parse_tz_offset_ms(raw: &str, allow_short_offset: bool) -> Option<Option<i64>> {
    let tz_raw = raw.trim();
    if tz_raw.is_empty() {
        return Some(None);
    }
    let (tz, has_paren) = if let Some(paren_idx) = tz_raw.find('(') {
        if !tz_raw.ends_with(')') {
            return None;
        }
        let inner = &tz_raw[paren_idx + 1..tz_raw.len() - 1];
        if inner.is_empty()
            || inner
                .chars()
                .any(|c| c == '(' || c == ')' || c.is_control())
        {
            return None;
        }
        (tz_raw[..paren_idx].trim_end(), true)
    } else {
        (tz_raw, false)
    };
    if tz.is_empty() {
        return has_paren.then_some(None);
    }
    if !tz.is_ascii() {
        return None;
    }
    if tz.eq_ignore_ascii_case("Z")
        || tz.eq_ignore_ascii_case("GMT")
        || tz.eq_ignore_ascii_case("UTC")
        || tz.eq_ignore_ascii_case("UT")
    {
        return Some(Some(0));
    }
    match tz.to_ascii_uppercase().as_str() {
        "EDT" => return Some(Some(-4 * 3_600_000)),
        "EST" | "CDT" => return Some(Some(-5 * 3_600_000)),
        "CST" | "MDT" => return Some(Some(-6 * 3_600_000)),
        "MST" | "PDT" => return Some(Some(-7 * 3_600_000)),
        "PST" => return Some(Some(-8 * 3_600_000)),
        _ => {}
    }
    let tz_offset_part = if tz.len() > 3
        && (tz[..3].eq_ignore_ascii_case("GMT") || tz[..3].eq_ignore_ascii_case("UTC"))
    {
        &tz[3..]
    } else {
        tz
    };
    let rb = tz_offset_part.as_bytes();
    let (sign, tz_h_str, tz_m_str) =
        if rb.len() == 6 && matches!(rb[0], b'+' | b'-') && rb[3] == b':' {
            (
                if rb[0] == b'-' { -1i64 } else { 1i64 },
                &tz_offset_part[1..3],
                &tz_offset_part[4..6],
            )
        } else if rb.len() == 5 && matches!(rb[0], b'+' | b'-') {
            (
                if rb[0] == b'-' { -1i64 } else { 1i64 },
                &tz_offset_part[1..3],
                &tz_offset_part[3..5],
            )
        } else if (rb.len() == 2 || rb.len() == 3)
            && matches!(rb[0], b'+' | b'-')
            && (allow_short_offset || tz_offset_part.len() < tz.len())
        {
            (
                if rb[0] == b'-' { -1i64 } else { 1i64 },
                &tz_offset_part[1..],
                "00",
            )
        } else {
            return None;
        };
    let tz_h = parse_ascii_digits(tz_h_str)?;
    let tz_m = parse_ascii_digits(tz_m_str)?;
    if tz_h > 23 || tz_m > 59 {
        return None;
    }
    Some(Some(
        sign * (i64::from(tz_h) * 3600 + i64::from(tz_m) * 60) * 1000,
    ))
}

pub(super) fn parse_time_and_tz(
    rest: &str,
    allow_legacy: bool,
) -> Option<(u32, u32, u32, u32, Option<i64>)> {
    let (mut hour, after_hour) = take_1_or_2_digits(rest)?;
    let after_h_colon = after_hour.strip_prefix(':')?;
    let (minute, mut tail) = take_1_or_2_digits(after_h_colon)?;
    let mut second = 0u32;
    let mut millis = 0u32;
    if let Some(after_colon) = tail.strip_prefix(':') {
        let (sec, after_sec) = take_1_or_2_digits(after_colon)?;
        if sec > 59 {
            return None;
        }
        second = sec;
        tail = after_sec;
        if let Some(after_dot) = tail.strip_prefix('.') {
            let frac_len = after_dot.bytes().take_while(u8::is_ascii_digit).count();
            if frac_len == 0 {
                return None;
            }
            let frac = &after_dot[..frac_len];
            let mut m = 0u32;
            for i in 0..3 {
                let d = frac.as_bytes().get(i).copied().unwrap_or(b'0') - b'0';
                m = m * 10 + u32::from(d);
            }
            millis = m;
            tail = &after_dot[frac_len..];
        }
    }
    let mut has_ampm = false;
    if allow_legacy && tail.as_bytes().first().is_some_and(u8::is_ascii_whitespace) {
        let trimmed = tail.trim_start();
        let after_meridiem = if trimmed
            .as_bytes()
            .get(..2)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"AM"))
        {
            let rem = &trimmed[2..];
            if rem.is_empty() || rem.as_bytes()[0].is_ascii_whitespace() {
                has_ampm = true;
                if hour > 12 {
                    return None;
                }
                if hour == 12 {
                    hour = 0;
                }
                Some(rem)
            } else {
                None
            }
        } else if trimmed
            .as_bytes()
            .get(..2)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"PM"))
        {
            let rem = &trimmed[2..];
            if rem.is_empty() || rem.as_bytes()[0].is_ascii_whitespace() {
                has_ampm = true;
                if hour > 12 {
                    return None;
                }
                if hour != 12 {
                    hour += 12;
                }
                Some(rem)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(rem) = after_meridiem {
            tail = rem;
        }
    }
    if minute > 59 {
        return None;
    }
    if !has_ampm && (hour > 24 || (hour == 24 && (minute != 0 || second != 0 || millis != 0))) {
        return None;
    }
    let tz_offset_ms = parse_tz_offset_ms(tail, allow_legacy)?;
    Some((hour, minute, second, millis, tz_offset_ms))
}

pub(super) fn parse_month_name(tok: &str) -> Option<u32> {
    if !(3..=9).contains(&tok.len()) {
        return None;
    }
    let mut buf = [0u8; 9];
    for (dst, src) in buf.iter_mut().zip(tok.bytes()) {
        *dst = src.to_ascii_lowercase();
    }
    match &buf[..tok.len()] {
        b"jan" | b"january" => Some(1),
        b"feb" | b"february" => Some(2),
        b"mar" | b"march" => Some(3),
        b"apr" | b"april" => Some(4),
        b"may" => Some(5),
        b"jun" | b"june" => Some(6),
        b"jul" | b"july" => Some(7),
        b"aug" | b"august" => Some(8),
        b"sep" | b"sept" | b"september" => Some(9),
        b"oct" | b"october" => Some(10),
        b"nov" | b"november" => Some(11),
        b"dec" | b"december" => Some(12),
        _ => None,
    }
}

pub(super) fn is_weekday_name(tok: &str) -> bool {
    if !(3..=9).contains(&tok.len()) {
        return false;
    }
    let mut buf = [0u8; 9];
    for (dst, src) in buf.iter_mut().zip(tok.bytes()) {
        *dst = src.to_ascii_lowercase();
    }
    matches!(
        &buf[..tok.len()],
        b"mon"
            | b"monday"
            | b"tue"
            | b"tues"
            | b"tuesday"
            | b"wed"
            | b"wednesday"
            | b"thu"
            | b"thur"
            | b"thurs"
            | b"thursday"
            | b"fri"
            | b"friday"
            | b"sat"
            | b"saturday"
            | b"sun"
            | b"sunday"
    )
}

pub(super) fn parse_year_2_or_4(tok: &str) -> Option<i64> {
    let v = parse_ascii_digits(tok)?;
    match tok.len() {
        4 => Some(i64::from(v)),
        2 => Some(if v < 50 {
            2000 + i64::from(v)
        } else {
            1900 + i64::from(v)
        }),
        _ => None,
    }
}

pub(super) fn split_first_date_token(s: &str) -> (&str, &str) {
    let idx = s
        .bytes()
        .position(|b| matches!(b, b' ' | b'\t' | b'T' | b't' | b','))
        .unwrap_or(s.len());
    (&s[..idx], &s[idx..])
}

pub(super) fn parse_numeric_date_time(s: &str) -> Option<ParsedDateTime> {
    let (date_part, after_date) = split_first_date_token(s);
    let sep = if date_part.contains('/') {
        '/'
    } else if date_part.contains('-') {
        '-'
    } else if date_part.contains('.') {
        '.'
    } else {
        return None;
    };
    let mut parts = date_part.split(sep);
    let (Some(p1), Some(p2), Some(p3), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let (year, month, day) = if p1.len() == 4 && sep != '-' {
        let year = i64::from(parse_ascii_digits(p1)?);
        if p2.len() > 2 || p3.len() > 2 {
            return None;
        }
        (year, parse_ascii_digits(p2)?, parse_ascii_digits(p3)?)
    } else if p1.len() <= 2 && p2.len() <= 2 {
        let year = parse_year_2_or_4(p3)?;
        (year, parse_ascii_digits(p1)?, parse_ascii_digits(p2)?)
    } else {
        return None;
    };
    // JavaScript `new Date(...)` accepts days 1..=31 for any valid month (rolling overflow
    // days into the next month) and rejects day 0 or day >= 32.
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let tail = after_date
        .strip_prefix(',')
        .unwrap_or(after_date)
        .trim_start();
    let tail = tail
        .strip_prefix('T')
        .or_else(|| tail.strip_prefix('t'))
        .unwrap_or(tail);
    let (hour, minute, second, millis, tz_offset_ms, has_time) = if tail.is_empty() {
        (0, 0, 0, 0, None, false)
    } else {
        let (h, m, sec, ms, tz) = parse_time_and_tz(tail, true)?;
        (h, m, sec, ms, tz, true)
    };
    let sod_ms = (i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second)) * 1000
        + i64::from(millis);
    if !within_js_date_range(year, month, day, sod_ms, tz_offset_ms.unwrap_or(0)) {
        return None;
    }
    Some(ParsedDateTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
        millis,
        tz_offset_ms,
        has_time,
    })
}

pub(super) fn next_date_piece(s: &str) -> Option<(&str, &str)> {
    let trimmed = s.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
    if trimmed.is_empty() {
        return None;
    }
    let end = trimmed
        .bytes()
        .position(|b| b.is_ascii_whitespace() || b == b',' || b == b'-')
        .unwrap_or(trimmed.len());
    if end == 0 {
        return None;
    }
    let tok = &trimmed[..end];
    let rest = &trimmed[end..];
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    Some((tok, rest))
}

fn parse_named_month_date_time(s: &str) -> Option<ParsedDateTime> {
    let mut rest = s;
    let (mut t1, r1) = next_date_piece(rest)?;
    if is_weekday_name(t1) {
        rest = r1;
        let (nt, nr) = next_date_piece(rest)?;
        t1 = nt;
        rest = nr;
    } else {
        rest = r1;
    }
    let (t2, r2) = next_date_piece(rest)?;
    let (t3, r3) = next_date_piece(r2)?;
    let (year, month, day) = if let Some(m) = parse_month_name(t1) {
        // `Nov 26, 2026` or `Thu Nov 26 2026 ...`
        if t2.len() > 2 {
            return None;
        }
        (parse_year_2_or_4(t3)?, m, parse_ascii_digits(t2)?)
    } else if let Some(m) = parse_month_name(t2) {
        if t1.len() == 4 && t3.len() <= 2 {
            // `2026 Nov 26`
            (
                i64::from(parse_ascii_digits(t1)?),
                m,
                parse_ascii_digits(t3)?,
            )
        } else if t1.len() <= 2 {
            // `26 Nov 2026` / `Thu, 26 Nov 2026 14:30:00 GMT`
            (parse_year_2_or_4(t3)?, m, parse_ascii_digits(t1)?)
        } else {
            return None;
        }
    } else {
        return None;
    };
    if !(1..=31).contains(&day) {
        return None;
    }
    let tail = r3.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
    let (hour, minute, second, millis, tz_offset_ms, has_time) = if tail.is_empty() {
        (0, 0, 0, 0, None, false)
    } else {
        let (h, m, sec, ms, tz) = parse_time_and_tz(tail, true)?;
        (h, m, sec, ms, tz, true)
    };
    let sod_ms = (i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second)) * 1000
        + i64::from(millis);
    if !within_js_date_range(year, month, day, sod_ms, tz_offset_ms.unwrap_or(0)) {
        return None;
    }
    Some(ParsedDateTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
        millis,
        tz_offset_ms,
        has_time,
    })
}

pub(super) fn parse_iso_year_prefix(s: &str) -> Option<(i64, usize)> {
    let b = s.as_bytes();
    if b.len() >= 7 && matches!(b[0], b'+' | b'-') && b[1..7].iter().all(u8::is_ascii_digit) {
        let digits = &s[1..7];
        let mag = digits.parse::<i64>().ok()?;
        if b[0] == b'-' && mag == 0 {
            // ECMAScript Date treats `-000000` as invalid (`NaN`).
            return None;
        }
        let year = if b[0] == b'-' { -mag } else { mag };
        return Some((year, 7));
    }
    if b.len() >= 4
        && b[0..4].iter().all(u8::is_ascii_digit)
        && let Some(year) = parse_ascii_digits(&s[0..4])
    {
        return Some((i64::from(year), 4));
    }
    None
}

pub(super) fn take_1_or_2_digits(s: &str) -> Option<(u32, &str)> {
    let len = s.bytes().take(2).take_while(u8::is_ascii_digit).count();
    if len == 0 {
        return None;
    }
    Some((parse_ascii_digits(&s[..len])?, &s[len..]))
}

fn within_js_date_range(year: i64, month: u32, day: u32, sod_ms: i64, tz_offset_ms: i64) -> bool {
    const MAX_JS_DATE_MS: i128 = 8_640_000_000_000_000;
    let days = days_from_civil(year, i64::from(month), i64::from(day));
    let ms = i128::from(days) * 86_400_000 + i128::from(sod_ms) - i128::from(tz_offset_ms);
    ms.abs() <= MAX_JS_DATE_MS
}

pub(super) fn is_valid_date_time(value: &str) -> bool {
    let s = trim_es(value);
    if s.is_empty() {
        return false;
    }
    // Require ASCII on the date/time portion before any trailing `(...)` timezone comment so
    // localized timezone names (e.g. `GMT+0100 (GMT+01:00)` or non-ASCII CLDR names) pass safely.
    let prefix = s.find('(').map_or(s, |idx| &s[..idx]);
    if !prefix.is_ascii() {
        return false;
    }
    // Use one deterministic parser across desktop and wasm32 so both targets agree on every
    // ISO-8601 (including reduced-precision YYYY / YYYY-MM with time), numeric slash/hyphen, and
    // RFC 2822 / month-name date-time string.
    if let Some((year, ylen)) = parse_iso_year_prefix(s) {
        let rest_after_year = &s[ylen..];
        if rest_after_year.is_empty() {
            return within_js_date_range(year, 1, 1, 0, 0);
        }
        let first = rest_after_year.as_bytes()[0];
        if first == b'-' {
            let after_y_dash = &rest_after_year[1..];
            let Some((month, after_month)) = take_1_or_2_digits(after_y_dash) else {
                return false;
            };
            if !(1..=12).contains(&month) {
                return false;
            }
            if after_month.is_empty() {
                return within_js_date_range(year, month, 1, 0, 0);
            }
            let (day, after_date) = if let Some(after_m_dash) = after_month.strip_prefix('-') {
                let Some((day, after_d)) = take_1_or_2_digits(after_m_dash) else {
                    return false;
                };
                if !(1..=31).contains(&day) {
                    return false;
                }
                (day, after_d)
            } else {
                (1, after_month)
            };
            if after_date.is_empty() {
                return within_js_date_range(year, month, day, 0, 0);
            }
            return parse_iso_time_tail(year, month, day, after_date);
        }
        if matches!(first, b'T' | b't') {
            return parse_iso_time_tail(year, 1, 1, rest_after_year);
        }
        if matches!(first, b' ' | b',') && parse_iso_time_tail(year, 1, 1, rest_after_year) {
            return true;
        }
    }
    parse_numeric_date_time(s).is_some() || parse_named_month_date_time(s).is_some()
}

fn parse_iso_time_tail(year: i64, month: u32, day: u32, after_date: &str) -> bool {
    let b = after_date.as_bytes();
    if b.is_empty() {
        return within_js_date_range(year, month, day, 0, 0);
    }
    let (time_rest, allow_ampm) = if matches!(b[0], b'T' | b't') {
        (&after_date[1..], false)
    } else if matches!(b[0], b' ' | b',') {
        let trimmed = after_date
            .strip_prefix(',')
            .unwrap_or(after_date)
            .trim_start();
        if trimmed.is_empty() {
            return false;
        }
        (trimmed, true)
    } else {
        return false;
    };
    let Some((hour, minute, second, millis, tz_offset_ms)) =
        parse_time_and_tz(time_rest, allow_ampm)
    else {
        return false;
    };
    let sod_ms = (i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second)) * 1000
        + i64::from(millis);
    within_js_date_range(year, month, day, sod_ms, tz_offset_ms.unwrap_or(0))
}
