//! When a Mission launches by itself. Dates only: what a due rule does is in `store/calendar.rs`.
use crate::store::{Error, Result};
use jiff::civil::{Date, DateTime};
use jiff::fmt::temporal::DateTimeParser;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MINUTE: i64 = 60_000;
/// February 29 can be eight years away.
const DAYS: usize = 8 * 366 + 1;

/// One rule of a calendar, in the shape of the application.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub kind: RuleKind,
    #[serde(default = "enabled")]
    pub enabled: bool,
    pub trigger: When,
    /// What this launch has to do, for `RuleKind::Prompt`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// Launch only when one of these changed since the last look.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Value>,
}

fn enabled() -> bool {
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleKind {
    Mission,
    Prompt,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum When {
    Cron {
        cron: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tz: Option<String>,
    },
    Every {
        every: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tz: Option<String>,
    },
    At {
        at: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tz: Option<String>,
    },
}

impl When {
    /// Only a disabled rule can be saved without its dates.
    pub fn blank(&self) -> bool {
        let (Self::Cron { cron: text, .. }
        | Self::Every { every: text, .. }
        | Self::At { at: text, .. }) = self;
        text.trim().is_empty()
    }

    /// The first launch of a rule saved at `now`.
    pub fn first(&self, now: i64) -> Result<i64> {
        match self {
            Self::Cron { cron, tz } => Cron::parse(cron)?
                .next(&zone(tz)?, now)
                .ok_or_else(|| Error::Invalid(format!("\"{cron}\" never happens"))),
            Self::Every { every, .. } => Ok(now + interval(every)?),
            Self::At { at, .. } => match self.date(now)? {
                Some(due) if due <= now => Err(Error::Invalid(format!("{at} is already past"))),
                due => Ok(due.unwrap_or(now)),
            },
        }
    }

    /// The date of a single launch saved at `now`, past or not.
    pub fn date(&self, now: i64) -> Result<Option<i64>> {
        let Self::At { at, tz } = self else {
            return Ok(None);
        };
        Ok(Some(match at.trim().strip_prefix("in ") {
            Some(delay) => now + duration(delay)?,
            None => instant(at.trim(), &zone(tz)?)?,
        }))
    }

    /// The launch after the one due at `due`. Those missed since are skipped: a stopped server launches once.
    pub fn following(&self, due: i64, now: i64) -> Result<Option<i64>> {
        Ok(match self {
            Self::Cron { cron, tz } => Cron::parse(cron)?.next(&zone(tz)?, now.max(due)),
            Self::Every { every, .. } => {
                let every = interval(every)?;
                Some(due + ((now - due).max(0) / every + 1) * every)
            }
            Self::At { .. } => None,
        })
    }
}

fn zone(name: &Option<String>) -> Result<TimeZone> {
    let name = name.as_deref().map(str::trim).unwrap_or("UTC");
    DateTimeParser::new()
        .parse_time_zone(name)
        .map_err(|_| Error::Invalid(format!("Unknown time zone {name}")))
}

/// An instant with its offset, or a wall-clock time in `zone`. A time that clocks skip moves forward; a time that
/// happens twice is its second occurrence.
fn instant(at: &str, zone: &TimeZone) -> Result<i64> {
    if let Ok(instant) = at.parse::<Timestamp>() {
        return Ok(instant.as_millisecond());
    }
    let invalid = |_| Error::Invalid(format!("Invalid date {at}"));
    let local: DateTime = at.parse().map_err(invalid)?;
    let instant = zone.to_ambiguous_timestamp(local).later();
    Ok(instant.map_err(invalid)?.as_millisecond())
}

fn interval(text: &str) -> Result<i64> {
    match duration(text)? {
        0 => Err(Error::Invalid(format!("Invalid duration \"{text}\""))),
        every => Ok(every),
    }
}

/// Milliseconds in "90 seconds", "5 minutes" or "2 hours".
fn duration(text: &str) -> Result<i64> {
    let invalid = || Error::Invalid(format!("Invalid duration \"{text}\""));
    let (count, unit) = text.trim().split_once(' ').ok_or_else(invalid)?;
    let count: f64 = count.parse().map_err(|_| invalid())?;
    let unit = match unit.trim() {
        "milli" | "millis" => 1,
        "second" | "seconds" => 1_000,
        "minute" | "minutes" => MINUTE,
        "hour" | "hours" => 60 * MINUTE,
        "day" | "days" => 24 * 60 * MINUTE,
        "week" | "weeks" => 7 * 24 * 60 * MINUTE,
        _ => return Err(invalid()),
    };
    let length = count * unit as f64;
    // Ten years: beyond, dates leave the range they can be computed in.
    if !(0.0..=315_576_000_000.0).contains(&length) {
        return Err(invalid());
    }
    Ok(length as i64)
}

/// Five fields, or six with a fixed second. An empty list means any value.
struct Cron {
    second: i8,
    minutes: Vec<i8>,
    hours: Vec<i8>,
    days: Vec<i8>,
    months: Vec<i8>,
    weekdays: Vec<i8>,
    /// Both the day of the month and the weekday must match, instead of either.
    both: bool,
}

const MONTHS: &str = "jan feb mar apr may jun jul aug sep oct nov dec";
const WEEKDAYS: &str = "sun mon tue wed thu fri sat";

impl Cron {
    fn parse(text: &str) -> Result<Self> {
        let invalid = || Error::Invalid(format!("Invalid schedule \"{text}\""));
        let mut fields: Vec<&str> = text.split_whitespace().collect();
        let second = match fields.len() {
            5 => 0,
            6 => fields.remove(0).parse().map_err(|_| invalid())?,
            _ => return Err(invalid()),
        };
        if !(0..60).contains(&second) {
            return Err(invalid());
        }
        let field = |index: usize, min, max, names| {
            values(fields[index], min, max, names).ok_or_else(invalid)
        };
        let mut weekdays = field(4, 0, 7, WEEKDAYS)?;
        for day in &mut weekdays {
            *day %= 7;
        }
        let any = |index: usize| fields[index].starts_with('*');
        Ok(Self {
            second,
            minutes: field(0, 0, 59, "")?,
            hours: field(1, 0, 23, "")?,
            days: field(2, 1, 31, "")?,
            months: field(3, 1, 12, MONTHS)?,
            both: any(2) || any(4),
            weekdays,
        })
    }

    /// The first time after `now`. When clocks go back, a time that happens twice counts once.
    fn next(&self, zone: &TimeZone, now: i64) -> Option<i64> {
        let start = Timestamp::from_millisecond(now).ok()?;
        let today = zone.to_datetime(start).date();
        let days = today.series(1.day()).take(DAYS);
        days.filter(|day| self.matches(*day))
            .find_map(|day| self.times(day, zone).filter(|time| *time > now).min())
    }

    fn matches(&self, day: Date) -> bool {
        let has = |list: &[i8], value| list.is_empty() || list.contains(&value);
        let of_month = has(&self.days, day.day());
        let of_week = has(&self.weekdays, day.weekday().to_sunday_zero_offset());
        has(&self.months, day.month())
            && if self.both || self.days.is_empty() || self.weekdays.is_empty() {
                of_month && of_week
            } else {
                of_month || of_week
            }
    }

    fn times<'a>(&'a self, day: Date, zone: &'a TimeZone) -> impl Iterator<Item = i64> + 'a {
        let all = |list: &[i8], count| match list {
            [] => (0..count).collect(),
            list => list.to_vec(),
        };
        let minutes: Vec<i8> = all(&self.minutes, 60);
        let hours: Vec<i8> = all(&self.hours, 24);
        hours.into_iter().flat_map(move |hour| {
            minutes.clone().into_iter().filter_map(move |minute| {
                let local = day.at(hour, minute, self.second, 0);
                Some(zone.to_timestamp(local).ok()?.as_millisecond())
            })
        })
    }
}

/// The values of one field; none for "any".
fn values(field: &str, min: i8, max: i8, names: &str) -> Option<Vec<i8>> {
    let value = |text: &str| -> Option<i8> {
        let text = text.to_ascii_lowercase();
        let named = names.split(' ').position(|name| name == text);
        let value = match named.filter(|_| !names.is_empty()) {
            Some(index) => index as i8 + min,
            None => text.parse().ok()?,
        };
        (min..=max).contains(&value).then_some(value)
    };
    let mut found = Vec::new();
    for part in field.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => (range, Some(step.parse::<usize>().ok()?)),
            None => (part, None),
        };
        if step.is_some_and(|step| step < 1 || step > max as usize) {
            return None;
        }
        if range == "*" && step.unwrap_or(1) == 1 {
            return Some(vec![]);
        }
        let (first, last) = match range.split_once('-') {
            _ if range == "*" => (min, max),
            Some((first, last)) => (value(first)?, value(last)?),
            None => (
                value(range)?,
                if step.is_some() { max } else { value(range)? },
            ),
        };
        if first > last {
            return None;
        }
        found.extend((first..=last).step_by(step.unwrap_or(1)));
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(instant: &str) -> i64 {
        instant.parse::<Timestamp>().unwrap().as_millisecond()
    }

    fn cron(cron: &str, tz: &str) -> When {
        When::Cron {
            cron: cron.into(),
            tz: Some(tz.into()),
        }
    }

    fn at(at: &str, tz: &str) -> When {
        When::At {
            at: at.into(),
            tz: Some(tz.into()),
        }
    }

    #[test]
    fn cron_follows_the_clock_of_its_zone() {
        let friday = "2026-12-25T07:30:00Z";
        for (rule, tz, from, next) in [
            (
                "0 9 * * 1-5",
                "Europe/Paris",
                friday,
                "2026-12-25T08:00:00Z",
            ),
            (
                "0 9 * * 1-5",
                "Europe/Paris",
                "2026-12-25T08:00:00Z",
                "2026-12-28T08:00:00Z",
            ),
            ("*/15 * * * *", "UTC", friday, "2026-12-25T07:45:00Z"),
            ("0 9 1 * mon", "UTC", friday, "2026-12-28T09:00:00Z"),
            ("0 9 */2 * mon", "UTC", friday, "2027-01-11T09:00:00Z"),
            ("0 0 29 feb *", "UTC", friday, "2028-02-29T00:00:00Z"),
            ("30 0 9 * * 7", "+01:00", friday, "2026-12-27T08:00:30Z"),
            // Clocks skip 02:30 on March 29, and show it twice on October 25.
            (
                "30 2 * * *",
                "Europe/Paris",
                "2026-03-28T12:00:00Z",
                "2026-03-29T01:30:00Z",
            ),
            (
                "30 2 * * *",
                "Europe/Paris",
                "2026-10-24T12:00:00Z",
                "2026-10-25T00:30:00Z",
            ),
            (
                "30 2 * * *",
                "Europe/Paris",
                "2026-10-25T00:30:00Z",
                "2026-10-26T01:30:00Z",
            ),
        ] {
            assert_eq!(
                cron(rule, tz).first(ms(from)).unwrap(),
                ms(next),
                "{rule} from {from}"
            );
        }
    }

    #[test]
    fn a_rule_that_cannot_run_is_refused() {
        let now = ms("2026-12-25T07:30:00Z");
        let every = |every: &str| When::Every {
            every: every.into(),
            tz: None,
        };
        for rule in [
            cron("0 9 * *", "UTC"),
            cron("60 * * * *", "UTC"),
            cron("*/0 * * * *", "UTC"),
            cron("0 9 5-1 * *", "UTC"),
            cron("0 0 30 2 *", "UTC"),
            cron("0 9 * * *", "Mars/Base"),
            every("0 seconds"),
            every("often"),
            at("2026-12-25T07:30", "UTC"),
            at("tomorrow", "UTC"),
        ] {
            assert!(
                matches!(rule.first(now), Err(Error::Invalid(_))),
                "{rule:?}"
            );
        }
    }

    #[test]
    fn missed_launches_count_once() {
        let every = When::Every {
            every: "1 hour".into(),
            tz: None,
        };
        let due = every.first(0).unwrap();
        assert_eq!(due, 60 * MINUTE);
        assert_eq!(every.following(due, due + 5).unwrap(), Some(120 * MINUTE));
        assert_eq!(
            every.following(due, 330 * MINUTE).unwrap(),
            Some(360 * MINUTE)
        );
        assert_eq!(
            at("in 10 minutes", "UTC").first(5).unwrap(),
            10 * MINUTE + 5
        );
        assert_eq!(at("in 10 minutes", "UTC").following(5, 6).unwrap(), None);
        let new_york = at("2026-12-25T09:00", "America/New_York");
        assert_eq!(new_york.first(0).unwrap(), ms("2026-12-25T14:00:00Z"));
    }
}
