use super::date_time::{
    parse_iso_year_prefix, parse_numeric_date_time, parse_time_and_tz, take_1_or_2_digits,
};
use super::trim_es;
#[derive(Clone, Copy)]
struct ParsedLocalDateTime {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    millis: u32,
}

fn parse_local_date_time_without_zone(value: &str) -> Option<ParsedLocalDateTime> {
    if !value.is_ascii() {
        return None;
    }
    if let Some((year, ylen)) = parse_iso_year_prefix(value)
        && let Some(rest_after_year) = value[ylen..].strip_prefix('-')
        && let Some((month, after_month)) = take_1_or_2_digits(rest_after_year)
        && (1..=12).contains(&month)
        && let Some(after_m_dash) = after_month.strip_prefix('-')
        && let Some((day, after_date)) = take_1_or_2_digits(after_m_dash)
        && (1..=31).contains(&day)
    {
        let b = after_date.as_bytes();
        if !b.is_empty() && matches!(b[0], b'T' | b't' | b' ') {
            if let Some((hour, minute, second, millis, None)) =
                parse_time_and_tz(&after_date[1..], false)
            {
                let (norm_y, norm_m, norm_d) =
                    civil_from_days(days_from_civil(year, i64::from(month), i64::from(day)));
                return Some(ParsedLocalDateTime {
                    year: norm_y,
                    month: i64::from(norm_m),
                    day: i64::from(norm_d),
                    hour: i64::from(hour),
                    minute: i64::from(minute),
                    second: i64::from(second),
                    millis,
                });
            }
        }
        return None;
    }
    if let Some(parsed) = parse_numeric_date_time(value)
        && parsed.has_time
        && parsed.tz_offset_ms.is_none()
    {
        let (norm_y, norm_m, norm_d) = civil_from_days(days_from_civil(
            parsed.year,
            i64::from(parsed.month),
            i64::from(parsed.day),
        ));
        return Some(ParsedLocalDateTime {
            year: norm_y,
            month: i64::from(norm_m),
            day: i64::from(norm_d),
            hour: i64::from(parsed.hour),
            minute: i64::from(parsed.minute),
            second: i64::from(parsed.second),
            millis: parsed.millis,
        });
    }
    None
}

pub(super) fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub(super) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + i64::from(m <= 2);
    (y, m as u32, d as u32)
}

pub(super) fn civil_to_unix_secs(
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
) -> i64 {
    days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second
}

#[cfg(not(target_arch = "wasm32"))]
fn local_offset_secs<F>(utc_secs: i64, local_clock: &F) -> Option<i64>
where
    F: Fn(i64) -> Option<(i32, i32, i32, i32, i32, i32)>,
{
    let (ly, lm, ld, lh, lmin, lsec) = local_clock(utc_secs)?;
    let local_secs = civil_to_unix_secs(
        i64::from(ly),
        i64::from(lm),
        i64::from(ld),
        i64::from(lh),
        i64::from(lmin),
        i64::from(lsec),
    );
    Some(local_secs - utc_secs)
}

#[cfg(not(target_arch = "wasm32"))]
fn equivalent_gregorian_year(year: i64) -> i64 {
    let is_leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let jan1_dow = (days_from_civil(year, 1, 1) + 4).rem_euclid(7);
    for candidate in 2000..=2027 {
        let cand_leap = (candidate % 4 == 0 && candidate % 100 != 0) || candidate % 400 == 0;
        let cand_dow = (days_from_civil(candidate, 1, 1) + 4).rem_euclid(7);
        if cand_leap == is_leap && cand_dow == jan1_dow {
            return candidate;
        }
    }
    2000
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_local_civil_to_utc_secs<F>(parsed: ParsedLocalDateTime, local_clock: F) -> Option<i64>
where
    F: Fn(i64) -> Option<(i32, i32, i32, i32, i32, i32)>,
{
    resolve_local_civil_to_utc_secs_inner(parsed, &local_clock, true)
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_local_civil_to_utc_secs_inner<F>(
    parsed: ParsedLocalDateTime,
    local_clock: &F,
    allow_fallback: bool,
) -> Option<i64>
where
    F: Fn(i64) -> Option<(i32, i32, i32, i32, i32, i32)>,
{
    let target_secs = civil_to_unix_secs(
        parsed.year,
        parsed.month,
        parsed.day,
        parsed.hour,
        parsed.minute,
        parsed.second,
    );
    let target_days = target_secs.div_euclid(86_400);
    let target_sod = target_secs.rem_euclid(86_400);
    let (ty, tm, td) = civil_from_days(target_days);
    let target_civil = (
        ty as i32,
        tm as i32,
        td as i32,
        (target_sod / 3600) as i32,
        ((target_sod % 3600) / 60) as i32,
        (target_sod % 60) as i32,
    );
    // Sample 36 hours on either side so every timezone (UTC-12..UTC+14) brackets any DST transition.
    if let (Some(off_before), Some(off_mid), Some(off_after)) = (
        local_offset_secs(target_secs - 129_600, local_clock),
        local_offset_secs(target_secs, local_clock),
        local_offset_secs(target_secs + 129_600, local_clock),
    ) {
        let mut candidates = [
            target_secs - off_before,
            target_secs - off_mid,
            target_secs - off_after,
        ];
        candidates.sort_unstable();
        for cand in candidates {
            if local_clock(cand)? == target_civil {
                return Some(cand);
            }
        }
        // Spring-forward DST gap: shift forward using the pre-transition offset, matching ECMAScript Date.
        return Some(target_secs - off_before);
    }
    if !allow_fallback {
        return None;
    }
    // For extreme years outside the host OS `local_clock` range (e.g. negative years or > 30827),
    // resolve the local timezone offset once using ECMAScript's equivalent Gregorian year (2000..=2027).
    let eq_year = equivalent_gregorian_year(parsed.year);
    let eq_parsed = ParsedLocalDateTime {
        year: eq_year,
        ..parsed
    };
    let eq_target_secs = civil_to_unix_secs(
        eq_parsed.year,
        eq_parsed.month,
        eq_parsed.day,
        eq_parsed.hour,
        eq_parsed.minute,
        eq_parsed.second,
    );
    let eq_utc = resolve_local_civil_to_utc_secs_inner(eq_parsed, local_clock, false)?;
    let offset = eq_target_secs - eq_utc;
    Some(target_secs - offset)
}

#[cfg(not(target_arch = "wasm32"))]
fn format_utc_iso(utc_secs: i64, millis: u32) -> Option<String> {
    const MAX_JS_DATE_MS: i128 = 8_640_000_000_000_000;
    let total_ms = i128::from(utc_secs) * 1000 + i128::from(millis);
    if total_ms.abs() > MAX_JS_DATE_MS {
        return None;
    }
    let days = utc_secs.div_euclid(86_400);
    let sod = utc_secs.rem_euclid(86_400);
    let (uy, um, ud) = civil_from_days(days);
    let uh = sod / 3600;
    let umin = (sod % 3600) / 60;
    let usec = sod % 60;
    if (0..=9999).contains(&uy) {
        Some(format!(
            "{uy:04}-{um:02}-{ud:02}T{uh:02}:{umin:02}:{usec:02}.{millis:03}Z"
        ))
    } else if uy > 9999 {
        Some(format!(
            "+{uy:06}-{um:02}-{ud:02}T{uh:02}:{umin:02}:{usec:02}.{millis:03}Z"
        ))
    } else {
        let abs_y = uy.unsigned_abs();
        Some(format!(
            "-{abs_y:06}-{um:02}-{ud:02}T{uh:02}:{umin:02}:{usec:02}.{millis:03}Z"
        ))
    }
}

pub fn is_local_date_time_without_zone(value: &str) -> bool {
    parse_local_date_time_without_zone(trim_es(value)).is_some()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn normalize_local_date_time_with_clock<F>(value: &str, local_clock: F) -> Option<String>
where
    F: Fn(i64) -> Option<(i32, i32, i32, i32, i32, i32)>,
{
    let parsed = parse_local_date_time_without_zone(trim_es(value))?;
    let utc_secs = resolve_local_civil_to_utc_secs(parsed, local_clock)?;
    format_utc_iso(utc_secs, parsed.millis)
}

#[cfg(any(target_arch = "wasm32", test))]
fn format_iso_year(year: i64) -> String {
    if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else if year > 9999 {
        format!("+{year:06}")
    } else {
        format!("-{:06}", year.unsigned_abs())
    }
}

/// Format a parsed timezone-less local date-time into canonical ECMAScript padded ISO-8601 local
/// syntax (`YYYY-MM-DDTHH:mm:ss.sss` or `±YYYYYY-MM-DDTHH:mm:ss.sss`) so desktop and wasm32 share
/// one exact grammar before converting local time to UTC.
#[cfg(any(target_arch = "wasm32", test))]
fn format_canonical_local_iso(parsed: ParsedLocalDateTime) -> Option<String> {
    let local_secs = civil_to_unix_secs(
        parsed.year,
        parsed.month,
        parsed.day,
        parsed.hour,
        parsed.minute,
        parsed.second,
    );
    let days = local_secs.div_euclid(86_400);
    let sod = local_secs.rem_euclid(86_400);
    let (ly, lm, ld) = civil_from_days(days);
    let lh = sod / 3600;
    let lmin = (sod % 3600) / 60;
    let lsec = sod % 60;
    let y = format_iso_year(ly);
    Some(format!(
        "{y}-{lm:02}-{ld:02}T{lh:02}:{lmin:02}:{lsec:02}.{:03}",
        parsed.millis
    ))
}

#[cfg(test)]
pub(crate) fn canonical_local_date_time_iso(value: &str) -> Option<String> {
    format_canonical_local_iso(parse_local_date_time_without_zone(trim_es(value))?)
}

/// Convert an edited timezone-less local date-time (e.g. `2026-11-26T14:30` or `2026-2-3T4:30`) to
/// UTC RFC 3339 (`...Z`), matching CodeNomad UI's `normalizeFormStringValue`. Returns `None` when
/// `value` is not a local timezone-less date-time (explicit offsets, date-only values, or invalid
/// strings).
pub fn normalize_edited_local_date_time(value: &str) -> Option<String> {
    let trimmed = trim_es(value);
    let parsed = parse_local_date_time_without_zone(trimmed)?;
    #[cfg(target_arch = "wasm32")]
    {
        let canonical = format_canonical_local_iso(parsed)?;
        let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_str(&canonical));
        if !d.get_time().is_finite() {
            return None;
        }
        d.to_iso_string().as_string()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let utc_secs =
            resolve_local_civil_to_utc_secs(parsed, codenomad_host_process::local_clock_seconds)?;
        format_utc_iso(utc_secs, parsed.millis)
    }
}
