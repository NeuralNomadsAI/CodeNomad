pub(super) fn offset_name(seconds: i64) -> Option<String> {
    let minutes = seconds / 60;
    let magnitude = minutes.unsigned_abs();
    if magnitude >= 24 * 60 {
        return None;
    }
    if magnitude == 0 {
        return Some("UTC".into());
    }
    let sign = if minutes < 0 { '-' } else { '+' };
    Some(format!("{sign}{:02}:{:02}", magnitude / 60, magnitude % 60))
}

pub(super) fn offset_seconds(name: &str) -> Option<i64> {
    if !name.is_ascii() {
        return None;
    }
    if name.eq_ignore_ascii_case("UTC") || name.eq_ignore_ascii_case("GMT") {
        return Some(0);
    }
    let stripped = if name.len() > 3
        && (name[..3].eq_ignore_ascii_case("GMT") || name[..3].eq_ignore_ascii_case("UTC"))
    {
        &name[3..]
    } else {
        name
    };
    let bytes = stripped.as_bytes();
    let sign = match *bytes.first()? {
        b'+' => 1_i64,
        b'-' => -1_i64,
        _ => return None,
    };
    let (hour, minute) = match bytes.len() {
        3 => (stripped[1..3].parse::<u8>().ok()?, 0),
        5 => (
            stripped[1..3].parse::<u8>().ok()?,
            stripped[3..5].parse::<u8>().ok()?,
        ),
        6 if bytes[3] == b':' => (
            stripped[1..3].parse::<u8>().ok()?,
            stripped[4..6].parse::<u8>().ok()?,
        ),
        _ => return None,
    };
    (hour < 24 && minute < 60).then(|| sign * (i64::from(hour) * 3600 + i64::from(minute) * 60))
}

#[cfg_attr(not(unix), allow(dead_code))]
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg_attr(not(unix), allow(dead_code))]
fn civil_year_from_days(z: i64) -> i64 {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = mp + if mp < 10 { 3 } else { -9 };
    y + i64::from(m <= 2)
}

#[cfg_attr(not(unix), allow(dead_code))]
fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

#[cfg_attr(not(unix), allow(dead_code))]
fn days_in_month(y: i64, m: u32) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

#[cfg_attr(not(unix), allow(dead_code))]
fn consume_tz_name(s: &str) -> Option<&str> {
    if let Some(rest) = s.strip_prefix('<') {
        let end = rest.find('>')?;
        (end >= 3).then_some(&rest[end + 1..])
    } else {
        let len = s.bytes().take_while(u8::is_ascii_alphabetic).count();
        (len >= 3).then_some(&s[len..])
    }
}

/// Parse a POSIX signed `hh[:mm[:ss]]` duration (RFC 8536 extended hours allowed when `extended`).
#[cfg_attr(not(unix), allow(dead_code))]
fn consume_hms(s: &str, extended: bool) -> Option<(i64, &str)> {
    let (sign, rest) = if let Some(r) = s.strip_prefix('-') {
        (-1_i64, r)
    } else if let Some(r) = s.strip_prefix('+') {
        (1_i64, r)
    } else {
        (1_i64, s)
    };
    fn take_num(input: &str) -> Option<(i64, &str)> {
        let len = input.bytes().take_while(u8::is_ascii_digit).count();
        if len == 0 || len > 3 {
            return None;
        }
        Some((input[..len].parse::<i64>().ok()?, &input[len..]))
    }
    let (hours, mut rest) = take_num(rest)?;
    if (!extended && hours > 24) || (extended && hours > 167) {
        return None;
    }
    let mut minutes = 0_i64;
    let mut seconds = 0_i64;
    if let Some(after) = rest.strip_prefix(':') {
        let (m, next) = take_num(after)?;
        if m >= 60 {
            return None;
        }
        minutes = m;
        rest = next;
        if let Some(after_s) = rest.strip_prefix(':') {
            let (sec, next_s) = take_num(after_s)?;
            if sec >= 60 {
                return None;
            }
            seconds = sec;
            rest = next_s;
        }
    }
    Some((sign * (hours * 3600 + minutes * 60 + seconds), rest))
}

#[cfg_attr(not(unix), allow(dead_code))]
enum PosixDateRule {
    MonthWeekDay { month: u32, week: u32, weekday: u32 },
    JulianNoLeap(u32),
    JulianZero(u32),
}

#[cfg_attr(not(unix), allow(dead_code))]
fn parse_posix_rule(spec: &str) -> Option<(PosixDateRule, i64)> {
    let (date_part, time_secs) = match spec.split_once('/') {
        Some((date, time)) => {
            let (secs, tail) = consume_hms(time, true)?;
            if !tail.is_empty() {
                return None;
            }
            (date, secs)
        }
        None => (spec, 2 * 3600),
    };
    let rule = if let Some(rest) = date_part.strip_prefix('M') {
        let mut parts = rest.split('.');
        let month = parts.next()?.parse::<u32>().ok()?;
        let week = parts.next()?.parse::<u32>().ok()?;
        let weekday = parts.next()?.parse::<u32>().ok()?;
        if parts.next().is_some()
            || !(1..=12).contains(&month)
            || !(1..=5).contains(&week)
            || weekday > 6
        {
            return None;
        }
        PosixDateRule::MonthWeekDay {
            month,
            week,
            weekday,
        }
    } else if let Some(rest) = date_part.strip_prefix('J') {
        let day = rest.parse::<u32>().ok()?;
        if !(1..=365).contains(&day) {
            return None;
        }
        PosixDateRule::JulianNoLeap(day)
    } else {
        let day = date_part.parse::<u32>().ok()?;
        if day > 365 {
            return None;
        }
        PosixDateRule::JulianZero(day)
    };
    Some((rule, time_secs))
}

#[cfg_attr(not(unix), allow(dead_code))]
fn rule_epoch_utc(year: i64, rule: &PosixDateRule, time_secs: i64, prior_utoff: i64) -> i64 {
    let day_num = match *rule {
        PosixDateRule::MonthWeekDay {
            month,
            week,
            weekday,
        } => {
            let first = days_from_civil(year, i64::from(month), 1);
            let first_wday = (first + 4).rem_euclid(7);
            let delta = (i64::from(weekday) - first_wday).rem_euclid(7);
            let mut dom = 1 + delta + (i64::from(week) - 1) * 7;
            if week == 5 && dom > days_in_month(year, month) {
                dom -= 7;
            }
            days_from_civil(year, i64::from(month), dom)
        }
        PosixDateRule::JulianNoLeap(n) => {
            let doy = if n >= 60 && is_leap_year(year) {
                i64::from(n)
            } else {
                i64::from(n - 1)
            };
            days_from_civil(year, 1, 1) + doy
        }
        PosixDateRule::JulianZero(n) => days_from_civil(year, 1, 1) + i64::from(n),
    };
    day_num * 86_400 + time_secs - prior_utoff
}

/// Evaluate an RFC 8536 / IEEE 1003.1 POSIX TZ string (fixed or DST rule) at Unix `seconds`.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn posix_tz_offset_seconds(tz: &str, seconds: i64) -> Option<i64> {
    let rest = consume_tz_name(tz)?;
    let (std_west, rest) = consume_hms(rest, false)?;
    let std_utoff = -std_west;
    if rest.is_empty() {
        return Some(std_utoff);
    }
    let rest = consume_tz_name(rest)?;
    let (dst_utoff, rest) = if let Some(after_comma) = rest.strip_prefix(',') {
        (std_utoff + 3600, after_comma)
    } else {
        let (dst_west, tail) = consume_hms(rest, false)?;
        (-dst_west, tail.strip_prefix(',')?)
    };
    let (start_spec, end_spec) = rest.split_once(',')?;
    let (start_rule, start_time) = parse_posix_rule(start_spec)?;
    let (end_rule, end_time) = parse_posix_rule(end_spec)?;
    let approx_year = civil_year_from_days((seconds + std_utoff).div_euclid(86_400));
    let mut transitions = Vec::with_capacity(6);
    for year in (approx_year - 1)..=(approx_year + 1) {
        transitions.push((
            rule_epoch_utc(year, &start_rule, start_time, std_utoff),
            dst_utoff,
        ));
        transitions.push((
            rule_epoch_utc(year, &end_rule, end_time, dst_utoff),
            std_utoff,
        ));
    }
    transitions.sort_by_key(|&(ts, _)| ts);
    let idx = transitions.partition_point(|&(ts, _)| ts <= seconds);
    Some(if idx == 0 {
        std_utoff
    } else {
        transitions[idx - 1].1
    })
}

#[cfg_attr(not(unix), allow(dead_code))]
struct TzifCounts {
    timecnt: usize,
    typecnt: usize,
}

#[cfg_attr(not(unix), allow(dead_code))]
fn tzif_block_end(data: &[u8], is_v2: bool) -> Option<(TzifCounts, usize)> {
    if data.len() < 44 || &data[..4] != b"TZif" {
        return None;
    }
    let read_u32 = |off: usize| -> Option<usize> {
        let bytes: [u8; 4] = data.get(off..off + 4)?.try_into().ok()?;
        usize::try_from(u32::from_be_bytes(bytes)).ok()
    };
    let isutcnt = read_u32(20)?;
    let isstdcnt = read_u32(24)?;
    let leapcnt = read_u32(28)?;
    let timecnt = read_u32(32)?;
    let typecnt = read_u32(36)?;
    let charcnt = read_u32(40)?;
    let time_size = if is_v2 { 8usize } else { 4usize };
    let leap_size = if is_v2 { 12usize } else { 8usize };
    let body = timecnt
        .checked_mul(time_size + 1)?
        .checked_add(typecnt.checked_mul(6)?)?
        .checked_add(charcnt)?
        .checked_add(leapcnt.checked_mul(leap_size)?)?
        .checked_add(isstdcnt)?
        .checked_add(isutcnt)?;
    let end = 44usize.checked_add(body)?;
    (end <= data.len()).then_some((TzifCounts { timecnt, typecnt }, end))
}

/// Resolve the UTC offset in seconds at `seconds` (Unix epoch) from an RFC 8536 TZif file.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn tzif_offset_seconds(data: &[u8], seconds: i64) -> Option<i64> {
    if data.len() < 44 || &data[..4] != b"TZif" {
        return None;
    }
    let version = data[4];
    let (body, is_v2) = if matches!(version, b'2' | b'3' | b'4') {
        let (_, v1_end) = tzif_block_end(data, false)?;
        let v2 = data.get(v1_end..)?;
        if v2.get(..4) != Some(b"TZif") {
            return None;
        }
        (v2, true)
    } else if version == 0 {
        (data, false)
    } else {
        return None;
    };
    let (counts, end) = tzif_block_end(body, is_v2)?;
    if counts.typecnt == 0 {
        return None;
    }
    let time_size = if is_v2 { 8usize } else { 4usize };
    let times_start = 44usize;
    let types_start = times_start.checked_add(counts.timecnt.checked_mul(time_size)?)?;
    let ttinfo_start = types_start.checked_add(counts.timecnt)?;
    let read_utoff = |type_idx: usize| -> Option<i64> {
        if type_idx >= counts.typecnt {
            return None;
        }
        let off = ttinfo_start.checked_add(type_idx.checked_mul(6)?)?;
        let bytes: [u8; 4] = body.get(off..off + 4)?.try_into().ok()?;
        Some(i64::from(i32::from_be_bytes(bytes)))
    };
    let footer_offset = || -> Option<i64> {
        if !is_v2 {
            return None;
        }
        let tz = body
            .get(end..)?
            .strip_prefix(b"\n")?
            .split(|&b| b == b'\n')
            .next()
            .and_then(|line| std::str::from_utf8(line).ok())
            .filter(|line| !line.is_empty())?;
        posix_tz_offset_seconds(tz, seconds)
    };
    if counts.timecnt == 0 {
        return footer_offset().or_else(|| read_utoff(0));
    }
    let read_time = |idx: usize| -> Option<i64> {
        let off = times_start.checked_add(idx.checked_mul(time_size)?)?;
        if is_v2 {
            let bytes: [u8; 8] = body.get(off..off + 8)?.try_into().ok()?;
            Some(i64::from_be_bytes(bytes))
        } else {
            let bytes: [u8; 4] = body.get(off..off + 4)?.try_into().ok()?;
            Some(i64::from(i32::from_be_bytes(bytes)))
        }
    };
    let mut lo = 0usize;
    let mut hi = counts.timecnt;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if read_time(mid)? <= seconds {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo == counts.timecnt
        && let Some(utoff) = footer_offset()
    {
        return Some(utoff);
    }
    let type_idx = if lo == 0 {
        0usize
    } else {
        usize::from(*body.get(types_start + lo - 1)?)
    };
    read_utoff(type_idx)
}

pub(super) fn fixed_zone(spec: &str) -> Option<String> {
    if matches!(spec, "" | "UTC" | "GMT" | "Etc/UTC" | "Etc/GMT") {
        return Some("UTC".into());
    }
    // POSIX TZ signs say how much to add to local time to get UTC.
    let east = if let Some(name) = spec.strip_prefix('<') {
        name.split_once('>')?.1
    } else {
        let from = spec.bytes().take_while(u8::is_ascii_alphabetic).count();
        if from < 3 {
            return None;
        }
        &spec[from..]
    };
    let (sign, east) = if let Some(value) = east.strip_prefix('-') {
        (1, value)
    } else {
        (-1, east.strip_prefix('+').unwrap_or(east))
    };
    let mut parts = east.split(':');
    let num = |s: &str| {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<i64>().ok())
            .flatten()
    };
    let hours = num(parts.next()?)?.checked_mul(3600)?;
    let minutes = parts
        .next()
        .map_or(Some(0), |s| num(s).filter(|&v| v < 60))?;
    if parts.next().is_some() {
        return None;
    }
    offset_name(sign * hours.checked_add(minutes * 60)?)
}

fn posix_locale(locale: &str) -> &str {
    let mut parts = locale.trim().split(['-', '_']);
    let lang = parts.next().unwrap_or_default().to_ascii_lowercase();
    let second = parts.next();
    let us_en = |r: &str| r.eq_ignore_ascii_case("US") || r.eq_ignore_ascii_case("PH");
    match lang.as_str() {
        "en" if second.is_none_or(us_en) => "en",
        "de" => "de",
        "es" => "es",
        "fr" => "fr",
        "he" | "iw" => "he",
        "ja" => "ja",
        "ne" => "ne",
        "pt" => "pt-BR",
        "ru" => "ru",
        "tr" => "tr",
        "zh" => "zh-Hans",
        _ => "",
    }
}

pub(super) fn civil([y, m, d, h, min, s]: [i32; 6], locale: &str) -> String {
    let locale = posix_locale(locale);
    let date = match locale {
        "en" => format!("{m}/{d}/{y}"),
        "de" | "he" => format!("{d}.{m}.{y}"),
        "ru" | "tr" => format!("{d:02}.{m:02}.{y}"),
        "fr" | "pt-BR" => format!("{d:02}/{m:02}/{y}"),
        "ja" | "zh-Hans" => format!("{y}/{m}/{d}"),
        "ne" => format!("{y}-{m:02}-{d:02}"),
        _ => format!("{d}/{m}/{y}"),
    };
    if locale == "en" {
        return format!(
            "{date}, {}:{min:02}:{s:02} {}",
            (h + 11) % 12 + 1,
            if h < 12 { "AM" } else { "PM" }
        );
    }
    let hour = if matches!(locale, "es" | "he" | "ja") {
        h.to_string()
    } else {
        format!("{h:02}")
    };
    let separator = if matches!(locale, "de" | "es" | "he" | "ne" | "pt-BR" | "ru") {
        ", "
    } else {
        " "
    };
    let text = format!("{date}{separator}{hour}:{min:02}:{s:02}");
    if locale != "ne" {
        return text;
    }
    to_devanagari(&text)
}

#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn civil_date_medium([y, m, d]: [i32; 3], locale: &str) -> String {
    let locale = posix_locale(locale);
    let date = civil_date_medium_ascii([y, m, d], locale);
    if locale != "ne" {
        return date;
    }
    to_devanagari(&date)
}

#[cfg_attr(not(unix), allow(dead_code))]
fn civil_date_medium_ascii([y, m, d]: [i32; 3], locale: &str) -> String {
    let month_idx = usize::try_from(m - 1).ok().filter(|&i| i < 12);
    match (locale, month_idx) {
        ("en", Some(i)) => format!(
            "{} {d}, {y}",
            [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"
            ][i]
        ),
        ("de", _) => format!("{d:02}.{m:02}.{y}"),
        ("es", Some(i)) => format!(
            "{d} {} {y}",
            [
                "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic"
            ][i]
        ),
        ("fr", Some(i)) => format!(
            "{d} {} {y}",
            [
                "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.",
                "nov.", "déc."
            ][i]
        ),
        ("he", Some(i)) => format!(
            "{d} {} {y}",
            [
                "בינו׳",
                "בפבר׳",
                "במרץ",
                "באפר׳",
                "במאי",
                "ביוני",
                "ביולי",
                "באוג׳",
                "בספט׳",
                "באוק׳",
                "בנוב׳",
                "בדצמ׳"
            ][i]
        ),
        ("ja", _) => format!("{y}/{m:02}/{d:02}"),
        ("ne", Some(i)) => format!(
            "{y} {} {d}",
            [
                "जनवरी",
                "फेब्रुअरी",
                "मार्च",
                "अप्रिल",
                "मे",
                "जुन",
                "जुलाई",
                "अगस्ट",
                "सेप्टेम्बर",
                "अक्टोबर",
                "नोभेम्बर",
                "डिसेम्बर"
            ][i]
        ),
        ("pt-BR", Some(i)) => format!(
            "{d} de {}. de {y}",
            [
                "jan", "fev", "mar", "abr", "mai", "jun", "jul", "ago", "set", "out", "nov", "dez"
            ][i]
        ),
        ("ru", Some(i)) => format!(
            "{d} {} {y} г.",
            [
                "янв.",
                "февр.",
                "мар.",
                "апр.",
                "мая",
                "июн.",
                "июл.",
                "авг.",
                "сент.",
                "окт.",
                "нояб.",
                "дек."
            ][i]
        ),
        ("tr", Some(i)) => format!(
            "{d} {} {y}",
            [
                "Oca", "Şub", "Mar", "Nis", "May", "Haz", "Tem", "Ağu", "Eyl", "Eki", "Kas", "Ara"
            ][i]
        ),
        ("zh-Hans", _) => format!("{y}年{m}月{d}日"),
        _ => format!("{d}/{m}/{y}"),
    }
}

#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn civil_medium([y, m, d, h, min]: [i32; 5], locale: &str) -> String {
    let locale = posix_locale(locale);
    let date = civil_date_medium_ascii([y, m, d], locale);
    if locale == "en" {
        return format!(
            "{date}, {}:{min:02} {}",
            (h + 11) % 12 + 1,
            if h < 12 { "AM" } else { "PM" }
        );
    }
    let hour = if matches!(locale, "es" | "he" | "ja") {
        h.to_string()
    } else {
        format!("{h:02}")
    };
    let separator = if matches!(locale, "de" | "es" | "fr" | "he" | "ne" | "pt-BR" | "ru") {
        ", "
    } else {
        " "
    };
    let text = format!("{date}{separator}{hour}:{min:02}");
    if locale != "ne" {
        return text;
    }
    to_devanagari(&text)
}

fn to_devanagari(text: &str) -> String {
    text.chars()
        .map(|c| {
            c.to_digit(10)
                .and_then(|d| char::from_u32('०' as u32 + d))
                .unwrap_or(c)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_fixed_zones_use_iso_offsets_or_utc() {
        for (value, result, seconds) in [
            ("UTC0", "UTC", 0),
            ("GMT+0", "UTC", 0),
            ("EST5", "-05:00", -18_000),
            ("<+0545>-5:45", "+05:45", 20_700),
        ] {
            assert_eq!(fixed_zone(value).as_deref(), Some(result));
            assert_eq!(offset_seconds(result), Some(seconds));
        }
        assert_eq!(fixed_zone("EST5EDT,M3.2.0/2,M11.1.0/2"), None);
        assert_eq!(fixed_zone("Europe/Paris"), None);
    }

    #[test]
    fn civil_stamp_matches_intl_for_each_app_locale() {
        for (locale, expected) in [
            ("en", "3/4/2026, 8:07:06 AM"),
            ("de", "4.3.2026, 08:07:06"),
            ("es", "4/3/2026, 8:07:06"),
            ("fr", "04/03/2026 08:07:06"),
            ("pt-BR", "04/03/2026, 08:07:06"),
            ("he", "4.3.2026, 8:07:06"),
            ("ja", "2026/3/4 8:07:06"),
            ("ne", "२०२६-०३-०४, ०८:०७:०६"),
            ("ru", "04.03.2026, 08:07:06"),
            ("tr", "04.03.2026 08:07:06"),
            ("zh-Hans", "2026/3/4 08:07:06"),
        ] {
            assert_eq!(civil([2026, 3, 4, 8, 7, 6], locale), expected, "{locale}");
        }
    }

    #[test]
    fn civil_medium_stamp_matches_intl_for_each_app_locale() {
        for (locale, expected) in [
            ("en", "Mar 4, 2026, 8:07 AM"),
            ("de", "04.03.2026, 08:07"),
            ("es", "4 mar 2026, 8:07"),
            ("fr", "4 mars 2026, 08:07"),
            ("pt-BR", "4 de mar. de 2026, 08:07"),
            ("he", "4 במרץ 2026, 8:07"),
            ("ja", "2026/03/04 8:07"),
            ("ne", "२०२६ मार्च ४, ०८:०७"),
            ("ru", "4 мар. 2026 г., 08:07"),
            ("tr", "4 Mar 2026 08:07"),
            ("zh-Hans", "2026年3月4日 08:07"),
        ] {
            assert_eq!(
                civil_medium([2026, 3, 4, 8, 7], locale),
                expected,
                "{locale}"
            );
        }
        assert_eq!(
            civil_medium([2026, 11, 30, 2, 28], "fr"),
            "30 nov. 2026, 02:28"
        );
    }

    #[test]
    fn civil_date_medium_matches_intl_for_each_app_locale() {
        for (locale, expected) in [
            ("en", "Dec 1, 2026"),
            ("de", "01.12.2026"),
            ("es", "1 dic 2026"),
            ("fr", "1 déc. 2026"),
            ("pt-BR", "1 de dez. de 2026"),
            ("he", "1 בדצמ׳ 2026"),
            ("ja", "2026/12/01"),
            ("ne", "२०२६ डिसेम्बर १"),
            ("ru", "1 дек. 2026 г."),
            ("tr", "1 Ara 2026"),
            ("zh-Hans", "2026年12月1日"),
        ] {
            assert_eq!(
                civil_date_medium([2026, 12, 1], locale),
                expected,
                "{locale}"
            );
        }
    }

    #[test]
    fn tzif_offset_resolves_historical_winter_and_summer_transitions() {
        // Minimal TZif v2 file for an EST (-05:00) / EDT (-04:00) zone with two 2026 transitions:
        // 2026-03-08T07:00:00Z -> EDT (-14400s), 2026-11-01T06:00:00Z -> EST (-18000s).
        let mut buf = Vec::new();
        buf.extend_from_slice(b"TZif2");
        buf.extend_from_slice(&[0u8; 15]);
        for count in [0u32, 0, 0, 0, 1, 4] {
            buf.extend_from_slice(&count.to_be_bytes());
        }
        buf.extend_from_slice(&(-18_000i32).to_be_bytes());
        buf.extend_from_slice(&[0, 0]);
        buf.extend_from_slice(b"EST\0");

        buf.extend_from_slice(b"TZif2");
        buf.extend_from_slice(&[0u8; 15]);
        for count in [0u32, 0, 0, 2, 2, 8] {
            buf.extend_from_slice(&count.to_be_bytes());
        }
        let spring_forward: i64 = 1_772_953_200; // 2026-03-08T07:00:00Z
        let fall_back: i64 = 1_793_512_800; // 2026-11-01T06:00:00Z
        buf.extend_from_slice(&spring_forward.to_be_bytes());
        buf.extend_from_slice(&fall_back.to_be_bytes());
        buf.extend_from_slice(&[1u8, 0u8]);
        buf.extend_from_slice(&(-18_000i32).to_be_bytes());
        buf.extend_from_slice(&[0, 0]);
        buf.extend_from_slice(&(-14_400i32).to_be_bytes());
        buf.extend_from_slice(&[1, 4]);
        buf.extend_from_slice(b"EST\0EDT\0");
        buf.extend_from_slice(b"\nEST5EDT,M3.2.0,M11.1.0\n");

        // 2026-01-15T04:30:00Z (winter) -> -05:00 (-18000s)
        assert_eq!(tzif_offset_seconds(&buf, 1_768_451_400), Some(-18_000));
        // 2026-07-15T04:30:00Z (summer) -> -04:00 (-14400s)
        assert_eq!(tzif_offset_seconds(&buf, 1_784_089_800), Some(-14_400));
        // 2026-12-01T00:30:00Z (winter) -> -05:00 (-18000s)
        assert_eq!(tzif_offset_seconds(&buf, 1_796_085_000), Some(-18_000));
        // 2027-07-15T04:30:00Z (after last stored transition: POSIX DST footer applies!) -> EDT (-14400s)
        assert_eq!(tzif_offset_seconds(&buf, 1_815_625_800), Some(-14_400));
        // 2027-01-15T04:30:00Z (after last stored transition, winter) -> EST (-18000s)
        assert_eq!(tzif_offset_seconds(&buf, 1_799_987_400), Some(-18_000));

        // Zero-transition TZif v2 file with a Southern Hemisphere DST footer (AEST/AEDT).
        let mut south = Vec::new();
        for _ in 0..2 {
            south.extend_from_slice(b"TZif2");
            south.extend_from_slice(&[0u8; 15]);
            for count in [0u32, 0, 0, 0, 1, 5] {
                south.extend_from_slice(&count.to_be_bytes());
            }
            south.extend_from_slice(&(36_000i32).to_be_bytes());
            south.extend_from_slice(&[0, 0]);
            south.extend_from_slice(b"AEST\0");
        }
        south.extend_from_slice(b"\nAEST-10AEDT,M10.1.0,M4.1.0/3\n");
        // 2027-01-15T04:30:00Z (summer in Sydney) -> AEDT (+11:00 = +39600s)
        assert_eq!(tzif_offset_seconds(&south, 1_799_987_400), Some(39_600));
        // 2027-07-15T04:30:00Z (winter in Sydney) -> AEST (+10:00 = +36000s)
        assert_eq!(tzif_offset_seconds(&south, 1_815_625_800), Some(36_000));

        assert_eq!(tzif_offset_seconds(b"not a tzif file", 1_796_085_000), None);
        assert_eq!(offset_seconds("GMT+05:45"), Some(20_700));
        assert_eq!(offset_seconds("UTC-05:00"), Some(-18_000));
        assert_eq!(offset_seconds("utc"), Some(0));
        assert_eq!(offset_seconds("+0545"), Some(20_700));
        assert_eq!(offset_seconds("+05"), Some(18_000));
        assert_eq!(offset_seconds("-0530"), Some(-19_800));
        assert_eq!(offset_seconds("abét"), None);
        assert_eq!(offset_seconds("+aé1"), None);
    }

    #[test]
    fn civil_formatters_handle_bcp47_tags() {
        let p = [2026, 3, 4, 17, 7, 6];
        for (loc, exp) in [
            ("fr-FR", "04/03/2026 17:07:06"),
            ("de-DE", "4.3.2026, 17:07:06"),
            ("en-US", "3/4/2026, 5:07:06 PM"),
            ("en-GB", "4/3/2026 17:07:06"),
            ("ja-JP", "2026/3/4 17:07:06"),
        ] {
            assert_eq!(civil(p, loc), exp);
        }
        assert_eq!(
            civil_medium([2026, 3, 4, 17, 7], "fr-FR"),
            "4 mars 2026, 17:07"
        );
        assert_eq!(civil_date_medium([2026, 3, 4], "en-GB"), "4/3/2026");
    }
}
