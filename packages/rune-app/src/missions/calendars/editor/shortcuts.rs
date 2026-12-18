//! Cron shortcut state and bidirectional synchronization for `CriterionDraft`.
use super::{
    super::cron_shortcut::{
        CronShortcut, DEFAULT_WEEKDAYS, HOUR_INTERVALS, MINUTE_INTERVALS, ParsedShortcut,
        format_daily, format_hours, format_minutes, format_monthly, format_time, format_weekly,
        parse_cron, parse_date, parse_month_day, parse_time, today_utc,
    },
    CriterionDraft,
};
use rune::edit::TextEdit;

impl CriterionDraft {
    pub(crate) fn cron_shortcut(&self) -> CronShortcut {
        self.shortcut
    }

    fn apply_parsed_shortcut(&mut self, parsed: ParsedShortcut) {
        match parsed {
            ParsedShortcut::Daily { hour, minute } => {
                self.shortcut_time = TextEdit::new(&format_time(hour, minute));
            }
            ParsedShortcut::Hours { every } => {
                self.shortcut_hours = every;
            }
            ParsedShortcut::Minutes { every } => {
                self.shortcut_minutes = every;
            }
            ParsedShortcut::Weekly { hour, minute, days } => {
                self.shortcut_time = TextEdit::new(&format_time(hour, minute));
                self.shortcut_days = days;
            }
            ParsedShortcut::Monthly { hour, minute, day } => {
                self.shortcut_time = TextEdit::new(&format_time(hour, minute));
                self.shortcut_month_day = TextEdit::new(&day.to_string());
            }
            ParsedShortcut::Custom => {}
        }
    }

    pub(super) fn init_shortcut_from_cron(&mut self) {
        let parsed = parse_cron(&self.primary.text);
        self.shortcut = parsed.kind();
        self.apply_parsed_shortcut(parsed);
    }

    pub(crate) fn sync_shortcuts_from_cron(&mut self) {
        let parsed = parse_cron(&self.primary.text);
        if self.shortcut != CronShortcut::Custom && self.shortcut != CronShortcut::Once {
            self.shortcut = parsed.kind();
        }
        self.apply_parsed_shortcut(parsed);
    }

    pub(crate) fn select_cron_shortcut(&mut self, shortcut: CronShortcut) {
        self.shortcut = shortcut;
        let (hour, minute) = parse_time(&self.shortcut_time.text).unwrap_or((9, 0));
        match shortcut {
            CronShortcut::Daily => {
                self.shortcut_time = TextEdit::new(&format_time(hour, minute));
                self.primary = TextEdit::new(&format_daily(hour, minute));
            }
            CronShortcut::Hours => {
                let every = if HOUR_INTERVALS.contains(&self.shortcut_hours) {
                    self.shortcut_hours
                } else {
                    4
                };
                self.shortcut_hours = every;
                self.primary = TextEdit::new(&format_hours(every));
            }
            CronShortcut::Minutes => {
                let every = if MINUTE_INTERVALS.contains(&self.shortcut_minutes) {
                    self.shortcut_minutes
                } else {
                    15
                };
                self.shortcut_minutes = every;
                self.primary = TextEdit::new(&format_minutes(every));
            }
            CronShortcut::Weekly => {
                if !self.shortcut_days.iter().any(|&d| d) {
                    self.shortcut_days = DEFAULT_WEEKDAYS;
                }
                self.shortcut_time = TextEdit::new(&format_time(hour, minute));
                if let Some(expr) = format_weekly(hour, minute, &self.shortcut_days) {
                    self.primary = TextEdit::new(&expr);
                }
            }
            CronShortcut::Monthly => {
                let day = parse_month_day(&self.shortcut_month_day.text).unwrap_or(1);
                self.shortcut_month_day = TextEdit::new(&day.to_string());
                self.shortcut_time = TextEdit::new(&format_time(hour, minute));
                self.primary = TextEdit::new(&format_monthly(hour, minute, day));
            }
            CronShortcut::Once => {
                self.shortcut_time = TextEdit::new(&format_time(hour, minute));
                if parse_date(&self.shortcut_date.text).is_none() {
                    self.shortcut_date = TextEdit::new(&today_utc());
                }
            }
            CronShortcut::Custom => {}
        }
    }

    pub(crate) fn apply_shortcut_time(&mut self) {
        let Some((hour, minute)) = parse_time(&self.shortcut_time.text) else {
            return;
        };
        match self.cron_shortcut() {
            CronShortcut::Daily => {
                self.primary = TextEdit::new(&format_daily(hour, minute));
            }
            CronShortcut::Weekly => {
                if let Some(expr) = format_weekly(hour, minute, &self.shortcut_days) {
                    self.primary = TextEdit::new(&expr);
                }
            }
            CronShortcut::Monthly => {
                if let Some(day) = parse_month_day(&self.shortcut_month_day.text) {
                    self.primary = TextEdit::new(&format_monthly(hour, minute, day));
                }
            }
            CronShortcut::Hours
            | CronShortcut::Minutes
            | CronShortcut::Once
            | CronShortcut::Custom => {}
        }
    }

    pub(crate) fn set_shortcut_hours(&mut self, every: u8) {
        if HOUR_INTERVALS.contains(&every) {
            self.shortcut_hours = every;
            self.primary = TextEdit::new(&format_hours(every));
        }
    }

    pub(crate) fn set_shortcut_minutes(&mut self, every: u8) {
        if MINUTE_INTERVALS.contains(&every) {
            self.shortcut_minutes = every;
            self.primary = TextEdit::new(&format_minutes(every));
        }
    }

    pub(crate) fn toggle_shortcut_weekday(&mut self, day_index: usize) {
        if let Some(slot) = self.shortcut_days.get_mut(day_index) {
            *slot = !*slot;
            let (hour, minute) = parse_time(&self.shortcut_time.text).unwrap_or((9, 0));
            if let Some(expr) = format_weekly(hour, minute, &self.shortcut_days) {
                self.primary = TextEdit::new(&expr);
            }
        }
    }

    pub(crate) fn apply_shortcut_month_day(&mut self) {
        let Some(day) = parse_month_day(&self.shortcut_month_day.text) else {
            return;
        };
        let (hour, minute) = parse_time(&self.shortcut_time.text).unwrap_or((9, 0));
        self.primary = TextEdit::new(&format_monthly(hour, minute, day));
    }
}
