//! Recurrence shortcuts for Cron launch criteria: parse a 5-field cron expression
//! into a simple shortcut (daily, every N hours or minutes, weekly, monthly, or advanced) and
//! format shortcut parameters back into a standard 5-field cron expression.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CronShortcut {
    Daily,
    Hours,
    Minutes,
    Weekly,
    Monthly,
    /// One launch at a date and time: an t launch criterion rather than a cron expression.
    Once,
    Custom,
}

impl CronShortcut {
    pub(crate) const ALL: [Self; 7] = [
        Self::Daily,
        Self::Hours,
        Self::Minutes,
        Self::Weekly,
        Self::Monthly,
        Self::Once,
        Self::Custom,
    ];

    pub(crate) const fn label_key(self) -> &'static str {
        match self {
            Self::Daily => "missions.scheduling.shortcut.daily",
            Self::Hours => "missions.scheduling.shortcut.hours",
            Self::Minutes => "missions.scheduling.shortcut.minutes",
            Self::Weekly => "missions.scheduling.shortcut.weekly",
            Self::Monthly => "missions.scheduling.shortcut.monthly",
            Self::Once => "missions.scheduling.frequency.at",
            Self::Custom => "missions.scheduling.shortcut.cron",
        }
    }
}

pub(crate) const HOUR_INTERVALS: [u8; 7] = [1, 2, 3, 4, 6, 8, 12];
pub(crate) const MINUTE_INTERVALS: [u8; 4] = [5, 10, 15, 30];

/// Weekdays in Monday-first display order, paired with their cron day-of-week number and catalogue key.
pub(crate) const WEEKDAYS: [(u8, &str); 7] = [
    (1, "missions.scheduling.weekday.mon"),
    (2, "missions.scheduling.weekday.tue"),
    (3, "missions.scheduling.weekday.wed"),
    (4, "missions.scheduling.weekday.thu"),
    (5, "missions.scheduling.weekday.fri"),
    (6, "missions.scheduling.weekday.sat"),
    (0, "missions.scheduling.weekday.sun"),
];

pub(crate) const DEFAULT_WEEKDAYS: [bool; 7] = [true, true, true, true, true, false, false];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ParsedShortcut {
    Daily {
        hour: u8,
        minute: u8,
    },
    Hours {
        every: u8,
    },
    Minutes {
        every: u8,
    },
    Weekly {
        hour: u8,
        minute: u8,
        days: [bool; 7],
    },
    Monthly {
        hour: u8,
        minute: u8,
        day: u8,
    },
    Custom,
}

impl ParsedShortcut {
    pub(crate) const fn kind(self) -> CronShortcut {
        match self {
            Self::Daily { .. } => CronShortcut::Daily,
            Self::Hours { .. } => CronShortcut::Hours,
            Self::Minutes { .. } => CronShortcut::Minutes,
            Self::Weekly { .. } => CronShortcut::Weekly,
            Self::Monthly { .. } => CronShortcut::Monthly,
            Self::Custom => CronShortcut::Custom,
        }
    }
}

fn parse_u8_range(raw: &str, min: u8, max: u8) -> Option<u8> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u8>().ok().filter(|&v| v >= min && v <= max)
}

fn dow_to_index(dow: u8) -> Option<usize> {
    match dow {
        1..=6 => Some((dow - 1) as usize),
        0 | 7 => Some(6),
        _ => None,
    }
}

fn parse_weekdays(raw: &str) -> Option<[bool; 7]> {
    let mut days = [false; 7];
    let mut any = false;
    for part in raw.split(',') {
        if let Some((start_s, end_s)) = part.split_once('-') {
            let start = parse_u8_range(start_s, 0, 7)?;
            let end = parse_u8_range(end_s, 0, 7)?;
            if start > end {
                return None;
            }
            for d in start..=end {
                days[dow_to_index(d)?] = true;
                any = true;
            }
        } else {
            let d = parse_u8_range(part, 0, 7)?;
            days[dow_to_index(d)?] = true;
            any = true;
        }
    }
    any.then_some(days)
}

pub(crate) fn parse_cron(expr: &str) -> ParsedShortcut {
    let parts: Vec<&str> = expr.split_ascii_whitespace().collect();
    if parts.len() != 5 {
        return ParsedShortcut::Custom;
    }
    let [min_s, hour_s, dom_s, month_s, dow_s] = [parts[0], parts[1], parts[2], parts[3], parts[4]];
    if month_s != "*" {
        return ParsedShortcut::Custom;
    }
    if hour_s == "*"
        && dom_s == "*"
        && dow_s == "*"
        && let Some(step_s) = min_s.strip_prefix("*/")
        && let Some(step) = parse_u8_range(step_s, 1, 59)
        && MINUTE_INTERVALS.contains(&step)
    {
        return ParsedShortcut::Minutes { every: step };
    }
    if parse_u8_range(min_s, 0, 59) == Some(0) && dom_s == "*" && dow_s == "*" {
        if hour_s == "*" {
            return ParsedShortcut::Hours { every: 1 };
        }
        if let Some(step_s) = hour_s.strip_prefix("*/")
            && let Some(step) = parse_u8_range(step_s, 1, 12)
            && HOUR_INTERVALS.contains(&step)
        {
            return ParsedShortcut::Hours { every: step };
        }
    }
    let (Some(minute), Some(hour)) = (parse_u8_range(min_s, 0, 59), parse_u8_range(hour_s, 0, 23))
    else {
        return ParsedShortcut::Custom;
    };
    if dom_s == "*" && dow_s == "*" {
        return ParsedShortcut::Daily { hour, minute };
    }
    if dom_s == "*" && dow_s != "*" {
        if let Some(days) = parse_weekdays(dow_s) {
            return ParsedShortcut::Weekly { hour, minute, days };
        }
        return ParsedShortcut::Custom;
    }
    if dom_s != "*"
        && dow_s == "*"
        && let Some(day) = parse_u8_range(dom_s, 1, 31)
    {
        return ParsedShortcut::Monthly { hour, minute, day };
    }
    ParsedShortcut::Custom
}

pub(crate) fn format_daily(hour: u8, minute: u8) -> String {
    format!("{minute} {hour} * * *")
}

pub(crate) fn format_hours(every: u8) -> String {
    if every == 1 {
        "0 * * * *".to_owned()
    } else {
        format!("0 */{every} * * *")
    }
}

pub(crate) fn format_minutes(every: u8) -> String {
    format!("*/{every} * * * *")
}

pub(crate) fn format_weekly(hour: u8, minute: u8, days: &[bool; 7]) -> Option<String> {
    let list: Vec<String> = WEEKDAYS
        .iter()
        .enumerate()
        .filter_map(|(i, &(dow, _))| days[i].then(|| dow.to_string()))
        .collect();
    if list.is_empty() {
        return None;
    }
    Some(format!("{minute} {hour} * * {}", list.join(",")))
}

pub(crate) fn format_monthly(hour: u8, minute: u8, day: u8) -> String {
    format!("{minute} {hour} {day} * *")
}

pub(crate) fn parse_time(raw: &str) -> Option<(u8, u8)> {
    let (h_s, m_s) = raw.trim().split_once(':')?;
    if !(1..=2).contains(&h_s.len()) || m_s.len() != 2 {
        return None;
    }
    let hour = parse_u8_range(h_s, 0, 23)?;
    let minute = parse_u8_range(m_s, 0, 59)?;
    Some((hour, minute))
}

pub(crate) fn format_time(hour: u8, minute: u8) -> String {
    format!("{hour:02}:{minute:02}")
}

pub(crate) fn parse_month_day(raw: &str) -> Option<u8> {
    parse_u8_range(raw.trim(), 1, 31)
}

/// A date written YYYY-MM-DD, checked as a real calendar day.
pub(crate) fn parse_date(raw: &str) -> Option<String> {
    let date = raw.trim();
    codenomad_client::missions::local_date_time_valid(&format!("{date}T00:00"))
        .then(|| date.to_owned())
}

/// Today's UTC date as YYYY-MM-DD, the default of a new one-time launch.
pub(crate) fn today_utc() -> String {
    // The standard clock panics in the browser.
    use codenomad_client::runtime::{SystemTime, UNIX_EPOCH};
    let days = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 86_400) as i64;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_roundtrips_all_shortcuts() {
        assert_eq!(
            parse_cron("0 9 * * *"),
            ParsedShortcut::Daily { hour: 9, minute: 0 }
        );
        assert_eq!(format_daily(14, 30), "30 14 * * *");
        assert_eq!(
            parse_cron(&format_daily(14, 30)),
            ParsedShortcut::Daily {
                hour: 14,
                minute: 30
            }
        );

        assert_eq!(parse_cron("0 * * * *"), ParsedShortcut::Hours { every: 1 });
        assert_eq!(
            parse_cron("0 */1 * * *"),
            ParsedShortcut::Hours { every: 1 }
        );
        assert_eq!(
            parse_cron("0 */6 * * *"),
            ParsedShortcut::Hours { every: 6 }
        );
        assert_eq!(format_hours(1), "0 * * * *");
        assert_eq!(format_hours(4), "0 */4 * * *");
        assert_eq!(parse_cron("0 */5 * * *"), ParsedShortcut::Custom);

        assert_eq!(
            parse_cron("15 8 * * 1-5"),
            ParsedShortcut::Weekly {
                hour: 8,
                minute: 15,
                days: DEFAULT_WEEKDAYS,
            }
        );
        let weekly = format_weekly(8, 15, &[true, false, true, false, false, false, true]).unwrap();
        assert_eq!(weekly, "15 8 * * 1,3,0");
        assert_eq!(
            parse_cron(&weekly),
            ParsedShortcut::Weekly {
                hour: 8,
                minute: 15,
                days: [true, false, true, false, false, false, true],
            }
        );
        assert_eq!(
            parse_cron("0 10 * * 7"),
            ParsedShortcut::Weekly {
                hour: 10,
                minute: 0,
                days: [false, false, false, false, false, false, true],
            }
        );

        assert_eq!(
            parse_cron("30 7 15 * *"),
            ParsedShortcut::Monthly {
                hour: 7,
                minute: 30,
                day: 15,
            }
        );
        assert_eq!(format_monthly(7, 30, 15), "30 7 15 * *");

        assert_eq!(
            parse_cron("*/15 * * * *"),
            ParsedShortcut::Minutes { every: 15 }
        );
        assert_eq!(format_minutes(5), "*/5 * * * *");
        assert_eq!(
            parse_cron(&format_minutes(30)),
            ParsedShortcut::Minutes { every: 30 }
        );
        assert_eq!(parse_cron("*/7 * * * *"), ParsedShortcut::Custom);
        assert_eq!(parse_cron("*/15 9 * * *"), ParsedShortcut::Custom);
        assert_eq!(parse_cron("0 9 1 1 *"), ParsedShortcut::Custom);
        assert_eq!(parse_cron("0 9 1 * 1"), ParsedShortcut::Custom);
        assert_eq!(parse_cron("invalid"), ParsedShortcut::Custom);
    }

    #[test]
    fn parses_time_and_month_day_strictly() {
        assert_eq!(parse_time("9:05"), Some((9, 5)));
        assert_eq!(parse_time("09:00"), Some((9, 0)));
        assert_eq!(parse_time("23:59"), Some((23, 59)));
        assert_eq!(parse_time("9:5"), None);
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(parse_time("12:60"), None);

        assert_eq!(parse_month_day("1"), Some(1));
        assert_eq!(parse_month_day("31"), Some(31));
        assert_eq!(parse_month_day("0"), None);
        assert_eq!(parse_month_day("32"), None);

        assert_eq!(parse_date(" 2026-12-24 ").as_deref(), Some("2026-12-24"));
        assert_eq!(parse_date("2026-02-30"), None);
        assert_eq!(parse_date("24/12/2026"), None);
        assert!(parse_date(&today_utc()).is_some());
    }
}
