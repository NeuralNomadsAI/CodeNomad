//! Relative timestamp formatter for Mission rows, mirroring Solid's `missionRelativeTime`.
use super::calendars::summary as cal_summary;

const MINUTE_SECS: u64 = 60;
const HOUR_SECS: u64 = 3_600;
const DAY_SECS: u64 = 86_400;
const WEEK_SECS: u64 = 7 * DAY_SECS;
/// Maximum valid ECMA-262 Date epoch timestamp (+100,000,000 days).
pub(super) const MAX_EPOCH_MS: u64 = 8_640_000_000_000_000;

#[derive(Clone, Copy)]
enum Unit {
    Second,
    Minute,
    Hour,
    Day,
}

impl Unit {
    #[cfg(target_arch = "wasm32")]
    fn intl_name(self) -> &'static str {
        match self {
            Self::Second => "second",
            Self::Minute => "minute",
            Self::Hour => "hour",
            Self::Day => "day",
        }
    }
}

/// Format a mission timestamp matching `packages/ui/src/lib/mission-display.ts`:
/// relative auto-phrased time for `|at - now| < 7 days`, medium date-only otherwise.
pub(super) fn mission_relative_time(at_ms: u64, now_ms: u64, locale: &str, zone: &str) -> String {
    if at_ms > MAX_EPOCH_MS {
        return String::new();
    }
    let delta_ms = i128::from(at_ms) - i128::from(now_ms);
    let seconds = if delta_ms >= 0 {
        (delta_ms + 500) / 1000
    } else {
        (delta_ms - 499) / 1000
    };
    let absolute = seconds.unsigned_abs();
    if absolute >= u128::from(WEEK_SECS) {
        let date_locale = crate::strings::format_locale_override().unwrap_or(locale);
        return cal_summary::format_date_medium_ms(at_ms, date_locale, zone);
    }
    let (value, unit) = if absolute < u128::from(MINUTE_SECS) {
        (0_i64, Unit::Second)
    } else if absolute >= u128::from(DAY_SECS) {
        ((seconds / i128::from(DAY_SECS)) as i64, Unit::Day)
    } else if absolute >= u128::from(HOUR_SECS) {
        ((seconds / i128::from(HOUR_SECS)) as i64, Unit::Hour)
    } else {
        ((seconds / i128::from(MINUTE_SECS)) as i64, Unit::Minute)
    };
    #[cfg(target_arch = "wasm32")]
    if let Some(formatted) = intl_relative_time(locale, value, unit) {
        return formatted;
    }
    format_relative_cldr(locale, value, unit)
}

#[cfg(target_arch = "wasm32")]
fn intl_relative_time(locale: &str, value: i64, unit: Unit) -> Option<String> {
    use wasm_bindgen::{JsCast, JsValue};
    let intl = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("Intl")).ok()?;
    let ctor: js_sys::Function =
        js_sys::Reflect::get(&intl, &JsValue::from_str("RelativeTimeFormat"))
            .ok()?
            .dyn_into()
            .ok()?;
    let opts = js_sys::Object::new();
    let _ = js_sys::Reflect::set(
        &opts,
        &JsValue::from_str("numeric"),
        &JsValue::from_str("auto"),
    );
    let locales = js_sys::Array::of1(&JsValue::from_str(locale));
    let args = js_sys::Array::of2(&locales, &opts);
    let fmt = js_sys::Reflect::construct(&ctor, &args).ok()?;
    let format_fn: js_sys::Function = js_sys::Reflect::get(&fmt, &JsValue::from_str("format"))
        .ok()?
        .dyn_into()
        .ok()?;
    format_fn
        .call2(
            &fmt,
            &JsValue::from_f64(value as f64),
            &JsValue::from_str(unit.intl_name()),
        )
        .ok()
        .and_then(|res| res.as_string())
}

fn format_relative_cldr(locale: &str, value: i64, unit: Unit) -> String {
    let base = locale.trim().split(['-', '_']).next().unwrap_or_default();
    let loc = if base.eq_ignore_ascii_case("iw") {
        "he"
    } else {
        rune_theme_codenomad::catalogue::canonical_locale(locale)
    };
    if matches!(unit, Unit::Second) || value == 0 {
        return format_now(loc).to_owned();
    }
    let past = value < 0;
    let n = value.unsigned_abs();
    match unit {
        Unit::Second => format_now(loc).to_owned(),
        Unit::Day => format_days(loc, n, past),
        Unit::Hour => format_hours(loc, n, past),
        Unit::Minute => format_minutes(loc, n, past),
    }
}

fn format_now(loc: &str) -> &'static str {
    match loc {
        "de" => "jetzt",
        "es" => "ahora",
        "fr" => "maintenant",
        "he" => "עכשיו",
        "ja" => "今",
        "ne" => "अहिले",
        "pt-BR" => "agora",
        "ru" => "сейчас",
        "tr" => "şimdi",
        "zh-Hans" => "现在",
        _ => "now",
    }
}

fn format_days(loc: &str, n: u64, past: bool) -> String {
    if n == 1 {
        return match loc {
            "de" => {
                if past {
                    "gestern"
                } else {
                    "morgen"
                }
            }
            "es" => {
                if past {
                    "ayer"
                } else {
                    "mañana"
                }
            }
            "fr" => {
                if past {
                    "hier"
                } else {
                    "demain"
                }
            }
            "he" => {
                if past {
                    "אתמול"
                } else {
                    "מחר"
                }
            }
            "ja" => {
                if past {
                    "昨日"
                } else {
                    "明日"
                }
            }
            "ne" => {
                if past {
                    "हिजो"
                } else {
                    "भोलि"
                }
            }
            "pt-BR" => {
                if past {
                    "ontem"
                } else {
                    "amanhã"
                }
            }
            "ru" => {
                if past {
                    "вчера"
                } else {
                    "завтра"
                }
            }
            "tr" => {
                if past {
                    "dün"
                } else {
                    "yarın"
                }
            }
            "zh-Hans" => {
                if past {
                    "昨天"
                } else {
                    "明天"
                }
            }
            _ => {
                if past {
                    "yesterday"
                } else {
                    "tomorrow"
                }
            }
        }
        .to_owned();
    }
    if n == 2 {
        let two_days = match loc {
            "de" => Some(if past { "vorgestern" } else { "übermorgen" }),
            "es" => Some(if past { "anteayer" } else { "pasado mañana" }),
            "fr" => Some(if past { "avant-hier" } else { "après-demain" }),
            "he" => Some(if past { "שלשום" } else { "מחרתיים" }),
            "ja" => Some(if past { "一昨日" } else { "明後日" }),
            "pt-BR" => Some(if past {
                "anteontem"
            } else {
                "depois de amanhã"
            }),
            "ne" => Some(if past {
                "अस्ति"
            } else {
                "पर्सि"
            }),
            "ru" => Some(if past {
                "позавчера"
            } else {
                "послезавтра"
            }),
            "tr" => Some(if past { "evvelsi gün" } else { "öbür gün" }),
            "zh-Hans" => Some(if past { "前天" } else { "后天" }),
            _ => None,
        };
        if let Some(phrase) = two_days {
            return phrase.to_owned();
        }
    }
    match loc {
        "pt-BR" => portuguese(n, "dia", past),
        "de" => {
            if past {
                format!("vor {n} Tagen")
            } else {
                format!("in {n} Tagen")
            }
        }
        "es" => {
            if past {
                format!("hace {n} días")
            } else {
                format!("dentro de {n} días")
            }
        }
        "fr" => {
            if past {
                format!("il y a {n} jours")
            } else {
                format!("dans {n} jours")
            }
        }
        "he" => {
            if past {
                format!("לפני {n} ימים")
            } else {
                format!("בעוד {n} ימים")
            }
        }
        "ja" => {
            if past {
                format!("{n} 日前")
            } else {
                format!("{n} 日後")
            }
        }
        "ne" => {
            let d = devanagari(n);
            if past {
                format!("{d} दिन पहिले")
            } else {
                format!("{d} दिनमा")
            }
        }
        "ru" => {
            let noun = ru_plural(n, "день", "дня", "дней");
            if past {
                format!("{n} {noun} назад")
            } else {
                format!("через {n} {noun}")
            }
        }
        "tr" => {
            if past {
                format!("{n} gün önce")
            } else {
                format!("{n} gün sonra")
            }
        }
        "zh-Hans" => {
            if past {
                format!("{n}天前")
            } else {
                format!("{n}天后")
            }
        }
        _ => {
            if past {
                format!("{n} days ago")
            } else {
                format!("in {n} days")
            }
        }
    }
}

fn portuguese(n: u64, unit: &str, past: bool) -> String {
    let prefix = if past { "há" } else { "em" };
    let plural = if n == 1 { "" } else { "s" };
    format!("{prefix} {n} {unit}{plural}")
}

fn format_hours(loc: &str, n: u64, past: bool) -> String {
    match loc {
        "pt-BR" => portuguese(n, "hora", past),
        "de" => {
            let noun = if n == 1 { "Stunde" } else { "Stunden" };
            if past {
                format!("vor {n} {noun}")
            } else {
                format!("in {n} {noun}")
            }
        }
        "es" => {
            let noun = if n == 1 { "hora" } else { "horas" };
            if past {
                format!("hace {n} {noun}")
            } else {
                format!("dentro de {n} {noun}")
            }
        }
        "fr" => {
            let noun = if n == 1 { "heure" } else { "heures" };
            if past {
                format!("il y a {n} {noun}")
            } else {
                format!("dans {n} {noun}")
            }
        }
        "he" => match (past, n) {
            (true, 1) => "לפני שעה".into(),
            (false, 1) => "בעוד שעה".into(),
            (true, 2) => "לפני שעתיים".into(),
            (false, 2) => "בעוד שעתיים".into(),
            (true, _) => format!("לפני {n} שעות"),
            (false, _) => format!("בעוד {n} שעות"),
        },
        "ja" => {
            if past {
                format!("{n} 時間前")
            } else {
                format!("{n} 時間後")
            }
        }
        "ne" => {
            let d = devanagari(n);
            if past {
                format!("{d} घण्टा पहिले")
            } else {
                format!("{d} घण्टामा")
            }
        }
        "ru" => {
            let noun = ru_plural(n, "час", "часа", "часов");
            if past {
                format!("{n} {noun} назад")
            } else {
                format!("через {n} {noun}")
            }
        }
        "tr" => {
            if past {
                format!("{n} saat önce")
            } else {
                format!("{n} saat sonra")
            }
        }
        "zh-Hans" => {
            if past {
                format!("{n}小时前")
            } else {
                format!("{n}小时后")
            }
        }
        _ => {
            let noun = if n == 1 { "hour" } else { "hours" };
            if past {
                format!("{n} {noun} ago")
            } else {
                format!("in {n} {noun}")
            }
        }
    }
}

fn format_minutes(loc: &str, n: u64, past: bool) -> String {
    match loc {
        "pt-BR" => portuguese(n, "minuto", past),
        "de" => {
            let noun = if n == 1 { "Minute" } else { "Minuten" };
            if past {
                format!("vor {n} {noun}")
            } else {
                format!("in {n} {noun}")
            }
        }
        "es" => {
            let noun = if n == 1 { "minuto" } else { "minutos" };
            if past {
                format!("hace {n} {noun}")
            } else {
                format!("dentro de {n} {noun}")
            }
        }
        "fr" => {
            let noun = if n == 1 { "minute" } else { "minutes" };
            if past {
                format!("il y a {n} {noun}")
            } else {
                format!("dans {n} {noun}")
            }
        }
        "he" => match (past, n) {
            (true, 1) => "לפני דקה".into(),
            (false, 1) => "בעוד דקה".into(),
            (true, 2) => "לפני שתי דקות".into(),
            (false, 2) => "בעוד שתי דקות".into(),
            (true, _) => format!("לפני {n} דקות"),
            (false, _) => format!("בעוד {n} דקות"),
        },
        "ja" => {
            if past {
                format!("{n} 分前")
            } else {
                format!("{n} 分後")
            }
        }
        "ne" => {
            let d = devanagari(n);
            if past {
                format!("{d} मिनेट पहिले")
            } else {
                format!("{d} मिनेटमा")
            }
        }
        "ru" => {
            let noun = ru_plural(n, "минуту", "минуты", "минут");
            if past {
                format!("{n} {noun} назад")
            } else {
                format!("через {n} {noun}")
            }
        }
        "tr" => {
            if past {
                format!("{n} dakika önce")
            } else {
                format!("{n} dakika sonra")
            }
        }
        "zh-Hans" => {
            if past {
                format!("{n}分钟前")
            } else {
                format!("{n}分钟后")
            }
        }
        _ => {
            let noun = if n == 1 { "minute" } else { "minutes" };
            if past {
                format!("{n} {noun} ago")
            } else {
                format!("in {n} {noun}")
            }
        }
    }
}

fn ru_plural<'a>(n: u64, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    let mod100 = n % 100;
    let mod10 = n % 10;
    if (11..=14).contains(&mod100) {
        many
    } else if mod10 == 1 {
        one
    } else if (2..=4).contains(&mod10) {
        few
    } else {
        many
    }
}

fn devanagari(n: u64) -> String {
    n.to_string()
        .chars()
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

    const SEC: u64 = 1_000;
    const MIN: u64 = 60 * SEC;
    const HOUR: u64 = 60 * MIN;
    const DAY: u64 = 24 * HOUR;
    // 2026-12-08T12:00:00Z -> 7 days earlier is 2026-12-01T12:00:00Z.
    const NOW: u64 = 1_796_731_200_000;

    #[test]
    fn formats_relative_ranges_in_english_and_french() {
        // < 60 s -> localized 0 seconds ("now" / "maintenant")
        assert_eq!(
            mission_relative_time(NOW - 10 * SEC, NOW, "en", "UTC"),
            "now"
        );
        assert_eq!(
            mission_relative_time(NOW - 59_400, NOW, "fr", "UTC"),
            "maintenant"
        );
        // Rounding boundary at 59.6 s -> 1 minute ago
        assert_eq!(
            mission_relative_time(NOW - 59_600, NOW, "en", "UTC"),
            "1 minute ago"
        );

        // Minutes (singular & plural)
        assert_eq!(
            mission_relative_time(NOW - MIN, NOW, "fr", "UTC"),
            "il y a 1 minute"
        );
        assert_eq!(
            mission_relative_time(NOW - 15 * MIN, NOW, "en", "UTC"),
            "15 minutes ago"
        );
        assert_eq!(
            mission_relative_time(NOW - 15 * MIN, NOW, "fr", "UTC"),
            "il y a 15 minutes"
        );

        // Hours (singular & plural)
        assert_eq!(
            mission_relative_time(NOW - HOUR, NOW, "en", "UTC"),
            "1 hour ago"
        );
        assert_eq!(
            mission_relative_time(NOW - 2 * HOUR, NOW, "en", "UTC"),
            "2 hours ago"
        );
        assert_eq!(
            mission_relative_time(NOW - 5 * HOUR, NOW, "fr", "UTC"),
            "il y a 5 heures"
        );

        // Yesterday (1 day ago)
        assert_eq!(
            mission_relative_time(NOW - DAY, NOW, "en", "UTC"),
            "yesterday"
        );
        assert_eq!(mission_relative_time(NOW - DAY, NOW, "fr", "UTC"), "hier");

        // 2 days ago ("2 days ago" in en, "avant-hier" in fr)
        assert_eq!(
            mission_relative_time(NOW - 2 * DAY, NOW, "en", "UTC"),
            "2 days ago"
        );
        assert_eq!(
            mission_relative_time(NOW - 2 * DAY, NOW, "fr", "UTC"),
            "avant-hier"
        );

        // 3–6 days ago
        assert_eq!(
            mission_relative_time(NOW - 3 * DAY, NOW, "en", "UTC"),
            "3 days ago"
        );
        assert_eq!(
            mission_relative_time(NOW - 6 * DAY, NOW, "fr", "UTC"),
            "il y a 6 jours"
        );
        assert_eq!(
            mission_relative_time(NOW - (7 * DAY - SEC), NOW, "en", "UTC"),
            "6 days ago"
        );

        // >= 7 days -> medium date only (no time)
        assert_eq!(
            mission_relative_time(NOW - 7 * DAY, NOW, "en", "UTC"),
            "Dec 1, 2026"
        );
        assert_eq!(
            mission_relative_time(NOW - 7 * DAY, NOW, "fr", "UTC"),
            "1 déc. 2026"
        );
        // Future timestamps beyond 7 days also use medium date only
        assert_eq!(
            mission_relative_time(NOW + 7 * DAY, NOW, "en", "UTC"),
            "Dec 15, 2026"
        );
        assert_eq!(
            mission_relative_time(NOW + 7 * DAY, NOW, "fr", "UTC"),
            "15 déc. 2026"
        );

        // Exact ECMA-262 Math.round half-to-+infinity tie cases
        assert_eq!(mission_relative_time(NOW - 59_500, NOW, "en", "UTC"), "now");
        assert_eq!(
            mission_relative_time(NOW + 59_500, NOW, "en", "UTC"),
            "in 1 minute"
        );
        assert_eq!(
            mission_relative_time(NOW - (7 * DAY - 500), NOW, "en", "UTC"),
            "6 days ago"
        );
        assert_eq!(
            mission_relative_time(NOW + (7 * DAY - 500), NOW, "en", "UTC"),
            "Dec 15, 2026"
        );

        // Out-of-range timestamps beyond ECMA-262 Date range return empty consistently
        assert_eq!(mission_relative_time(u64::MAX, NOW, "en", "UTC"), "");
        assert_eq!(
            mission_relative_time(MAX_EPOCH_MS + 1, NOW, "en", "UTC"),
            ""
        );
    }

    #[test]
    fn matches_cldr_auto_phrases_and_plurals_across_all_locales() {
        for (locale, s0, d1, d2, d3, h2, m21) in [
            (
                "en",
                "now",
                "yesterday",
                "2 days ago",
                "3 days ago",
                "2 hours ago",
                "21 minutes ago",
            ),
            (
                "de",
                "jetzt",
                "gestern",
                "vorgestern",
                "vor 3 Tagen",
                "vor 2 Stunden",
                "vor 21 Minuten",
            ),
            (
                "es",
                "ahora",
                "ayer",
                "anteayer",
                "hace 3 días",
                "hace 2 horas",
                "hace 21 minutos",
            ),
            (
                "fr",
                "maintenant",
                "hier",
                "avant-hier",
                "il y a 3 jours",
                "il y a 2 heures",
                "il y a 21 minutes",
            ),
            (
                "he",
                "עכשיו",
                "אתמול",
                "שלשום",
                "לפני 3 ימים",
                "לפני שעתיים",
                "לפני 21 דקות",
            ),
            (
                "ja",
                "今",
                "昨日",
                "一昨日",
                "3 日前",
                "2 時間前",
                "21 分前",
            ),
            (
                "ne",
                "अहिले",
                "हिजो",
                "अस्ति",
                "३ दिन पहिले",
                "२ घण्टा पहिले",
                "२१ मिनेट पहिले",
            ),
            (
                "pt-BR",
                "agora",
                "ontem",
                "anteontem",
                "há 3 dias",
                "há 2 horas",
                "há 21 minutos",
            ),
            (
                "ru",
                "сейчас",
                "вчера",
                "позавчера",
                "3 дня назад",
                "2 часа назад",
                "21 минуту назад",
            ),
            (
                "tr",
                "şimdi",
                "dün",
                "evvelsi gün",
                "3 gün önce",
                "2 saat önce",
                "21 dakika önce",
            ),
            (
                "zh-Hans",
                "现在",
                "昨天",
                "前天",
                "3天前",
                "2小时前",
                "21分钟前",
            ),
        ] {
            assert_eq!(
                mission_relative_time(NOW, NOW, locale, "UTC"),
                s0,
                "{locale} s0"
            );
            assert_eq!(
                mission_relative_time(NOW - DAY, NOW, locale, "UTC"),
                d1,
                "{locale} d1"
            );
            assert_eq!(
                mission_relative_time(NOW - 2 * DAY, NOW, locale, "UTC"),
                d2,
                "{locale} d2"
            );
            assert_eq!(
                mission_relative_time(NOW - 3 * DAY, NOW, locale, "UTC"),
                d3,
                "{locale} d3"
            );
            assert_eq!(
                mission_relative_time(NOW - 2 * HOUR, NOW, locale, "UTC"),
                h2,
                "{locale} h2"
            );
            assert_eq!(
                mission_relative_time(NOW - 21 * MIN, NOW, locale, "UTC"),
                m21,
                "{locale} m21"
            );
        }
        assert_eq!(
            mission_relative_time(NOW + MIN, NOW, "pt-BR", "UTC"),
            "em 1 minuto"
        );
        // Future within 7 days and Russian 5-day / Hebrew dual edge cases
        assert_eq!(
            mission_relative_time(NOW + 2 * DAY, NOW, "fr", "UTC"),
            "après-demain"
        );
        assert_eq!(
            mission_relative_time(NOW - 5 * DAY, NOW, "ru", "UTC"),
            "5 дней назад"
        );
        assert_eq!(
            mission_relative_time(NOW - 2 * MIN, NOW, "he", "UTC"),
            "לפני שתי דקות"
        );
    }
}
