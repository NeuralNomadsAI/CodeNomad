//! Recurrence shortcut controls and cron/time-zone inputs for a Cron criterion card.
//!
//! Pinned `rune-kit` (`51bc5b5`) `DateField`, `DatePicker`, `TimeField`, and `NumberField` are
//! not dropped in here: `DateLabels::default()` (`rune-headless/src/date_time/labels.rs:73-147`)
//! ships English-only labels without a 10-locale catalogue mapping; `DateField`/`TimeField`
//! segments omit `Escape` cancel (`keys.rs:90-190`) and clipboard paste (`wiring.rs:374-416`);
//! and `DateField`/`TimeField`/`NumberField` clamp/revert invalid drafts on commit instead of
//! preserving typed values (`"2026-02-30"`, `"25:99"`, `"32"`) for save-time validation errors.
use super::{
    cron_shortcut::{
        CronShortcut, HOUR_INTERVALS, MINUTE_INTERVALS, WEEKDAYS, parse_date, parse_month_day,
        parse_time,
    },
    editor::{CriterionDraft, SchedulePicker},
};
use crate::{
    missions::view::Scoped,
    strings::{locale, t},
};
use rune::{El, edit::TextEdit};
use rune_theme_codenomad::{
    catalogue, form_controls, layout, missions as mtheme, selection_controls::Checkbox,
    settings as chrome,
};

pub(super) fn cron_fields<S: 'static>(
    mut card: El,
    draft: &CriterionDraft,
    index: usize,
    open_picker: Option<SchedulePicker>,
    busy: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let shortcut = draft.cron_shortcut();
    card = card.child(build_shortcut_picker(
        shortcut,
        index,
        open_picker,
        busy,
        owner.clone(),
        layers,
    ));

    match shortcut {
        CronShortcut::Daily => {
            card = card
                .child(mtheme::editor_field_label(t("missions.scheduling.at")))
                .child(time_field(draft, index, busy, owner.clone()));
        }
        CronShortcut::Hours => {
            card = card
                .child(mtheme::editor_field_label(t(
                    "missions.scheduling.everyHours",
                )))
                .child(build_interval_picker(
                    Interval::Hours,
                    draft.shortcut_hours,
                    index,
                    open_picker,
                    busy,
                    owner.clone(),
                    layers,
                ));
        }
        CronShortcut::Minutes => {
            card = card
                .child(mtheme::editor_field_label(t(
                    "missions.scheduling.everyMinutes",
                )))
                .child(build_interval_picker(
                    Interval::Minutes,
                    draft.shortcut_minutes,
                    index,
                    open_picker,
                    busy,
                    owner.clone(),
                    layers,
                ));
        }
        CronShortcut::Weekly => {
            card = card
                .child(weekdays_row(draft, index, busy, owner.clone()))
                .child(mtheme::editor_field_label(t("missions.scheduling.at")))
                .child(time_field(draft, index, busy, owner.clone()));
        }
        CronShortcut::Monthly => {
            card = card
                .child(mtheme::editor_field_label(t(
                    "missions.scheduling.monthDay",
                )))
                .child(month_day_field(draft, index, busy, owner.clone()))
                .child(mtheme::editor_field_label(t("missions.scheduling.at")))
                .child(time_field(draft, index, busy, owner.clone()));
        }
        CronShortcut::Once => {
            card = card
                .child(mtheme::editor_field_label(t("missions.scheduling.date")))
                .child(date_field(draft, index, busy, owner.clone()))
                .child(mtheme::editor_field_label(t("missions.scheduling.at")))
                .child(time_field(draft, index, busy, owner.clone()));
        }
        CronShortcut::Custom => {}
    }

    // A one-time launch has no cron expression: only its date, time and zone.
    if shortcut != CronShortcut::Once {
        let number = (index + 1).to_string();
        let cron_accessible = catalogue::format(
            locale(),
            "missions.scheduling.criterionCron",
            &[("number", &number)],
        );
        card = card
            .child(mtheme::editor_field_label(t("missions.scheduling.cron")))
            .child(tracked_cron_field(
                &draft.primary,
                &cron_accessible,
                t("missions.scheduling.cron"),
                format!("mission-calendar-criterion-primary-{index}"),
                None,
                false,
                owner.clone(),
                index,
                busy,
                |row| &mut row.primary,
                CriterionDraft::sync_shortcuts_from_cron,
            ));
    }
    card.child(mtheme::editor_field_label(t("missions.scheduling.zone")))
        .child(literal_field(
            &draft.secondary,
            t("missions.scheduling.zone"),
            format!("mission-calendar-criterion-secondary-{index}"),
            owner,
            index,
            busy,
            |row| &mut row.secondary,
        ))
}

fn build_shortcut_picker<S: 'static>(
    current: CronShortcut,
    index: usize,
    open_picker: Option<SchedulePicker>,
    busy: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let labels: Vec<&'static str> = CronShortcut::ALL.iter().map(|s| t(s.label_key())).collect();
    let picker_id = SchedulePicker::Shortcut(index);
    let is_open = open_picker == Some(picker_id) && !busy;
    let toggle_owner = owner.clone();
    let close_owner = owner.clone();
    let choose_owner = owner;
    let control = chrome::full_picker(
        &format!("mission-calendar-criterion-shortcut-{index}"),
        t("missions.scheduling.group.schedule"),
        &labels,
    )
    .current(Some(t(current.label_key())))
    .disabled(busy)
    .open(is_open)
    .on_toggle(move |state: &mut S| {
        if let Some(panel) = toggle_owner.get(state).0 {
            panel.set_calendar_schedule_picker((!is_open).then_some(picker_id));
        }
    })
    .on_close(move |state: &mut S| {
        if let Some(panel) = close_owner.get(state).0 {
            panel.set_calendar_schedule_picker(None);
        }
    })
    .on_choose_index(move |state: &mut S, option_index, _, tx| {
        if let Some(panel) = choose_owner.get(state).0
            && let Some(schedule) = panel.calendar_criteria_mut()
        {
            schedule.open_picker = None;
            if let Some(&chosen) = CronShortcut::ALL.get(option_index)
                && let Some(row) = schedule.criteria.get_mut(index)
            {
                row.select_cron_shortcut(chosen);
                if chosen == CronShortcut::Custom {
                    tx.focus(
                        format!("mission-calendar-criterion-primary-{index}"),
                        tx.focus_visible(),
                    );
                }
            }
        }
    });
    chrome::build_picker(control, layers)
}

/// The "every N hours" or "every N minutes" interval picker of a cron criterion.
#[derive(Clone, Copy)]
enum Interval {
    Hours,
    Minutes,
}

impl Interval {
    const fn values(self) -> &'static [u8] {
        match self {
            Self::Hours => &HOUR_INTERVALS,
            Self::Minutes => &MINUTE_INTERVALS,
        }
    }
}

fn build_interval_picker<S: 'static>(
    interval: Interval,
    current: u8,
    index: usize,
    open_picker: Option<SchedulePicker>,
    busy: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let number = (index + 1).to_string();
    let (accessible_key, key_name, picker_id) = match interval {
        Interval::Hours => (
            "missions.scheduling.criterionHours",
            "hours",
            SchedulePicker::Hours(index),
        ),
        Interval::Minutes => (
            "missions.scheduling.criterionMinutes",
            "minutes",
            SchedulePicker::Minutes(index),
        ),
    };
    let accessible = catalogue::format(locale(), accessible_key, &[("number", &number)]);
    let labels: Vec<String> = interval.values().iter().map(u8::to_string).collect();
    let options: Vec<&str> = labels.iter().map(String::as_str).collect();
    let current_text = current.to_string();
    let is_open = open_picker == Some(picker_id) && !busy;
    let toggle_owner = owner.clone();
    let close_owner = owner.clone();
    let choose_owner = owner;
    let control = chrome::full_picker(
        &format!("mission-calendar-criterion-{key_name}-{index}"),
        &accessible,
        &options,
    )
    .current(Some(current_text.as_str()))
    .disabled(busy)
    .open(is_open)
    .on_toggle(move |state: &mut S| {
        if let Some(panel) = toggle_owner.get(state).0 {
            panel.set_calendar_schedule_picker((!is_open).then_some(picker_id));
        }
    })
    .on_close(move |state: &mut S| {
        if let Some(panel) = close_owner.get(state).0 {
            panel.set_calendar_schedule_picker(None);
        }
    })
    .on_choose_index(move |state: &mut S, option_index, _, _| {
        if let Some(panel) = choose_owner.get(state).0
            && let Some(schedule) = panel.calendar_criteria_mut()
        {
            schedule.open_picker = None;
            if let Some(&every) = interval.values().get(option_index)
                && let Some(row) = schedule.criteria.get_mut(index)
            {
                match interval {
                    Interval::Hours => row.set_shortcut_hours(every),
                    Interval::Minutes => row.set_shortcut_minutes(every),
                }
            }
        }
    });
    chrome::build_picker(control, layers)
}

fn weekdays_row<S: 'static>(
    draft: &CriterionDraft,
    index: usize,
    busy: bool,
    owner: Scoped<S>,
) -> El {
    let number = (index + 1).to_string();
    let group_label = catalogue::format(
        locale(),
        "missions.scheduling.criterionDays",
        &[("number", &number)],
    );
    let mut row_el = layout::action_row().role("group").label(group_label);
    for (day_idx, &(_, key)) in WEEKDAYS.iter().enumerate() {
        let day_owner = owner.clone();
        row_el = row_el.child(
            Checkbox::compact(t(key), draft.shortcut_days[day_idx])
                .disabled(busy)
                .on_toggle(move |state: &mut S| {
                    if let Some(panel) = day_owner.get(state).0
                        && let Some(schedule) = panel.calendar_criteria_mut()
                        && let Some(row) = schedule.criteria.get_mut(index)
                    {
                        row.toggle_shortcut_weekday(day_idx);
                    }
                })
                .build()
                .key(format!("mission-calendar-criterion-day-{index}-{day_idx}")),
        );
    }
    row_el
}

fn time_field<S: 'static>(
    draft: &CriterionDraft,
    index: usize,
    busy: bool,
    owner: Scoped<S>,
) -> El {
    let number = (index + 1).to_string();
    let accessible = catalogue::format(
        locale(),
        "missions.scheduling.criterionTime",
        &[("number", &number)],
    );
    let invalid = parse_time(&draft.shortcut_time.text).is_none();
    tracked_cron_field(
        &draft.shortcut_time,
        &accessible,
        "09:00",
        format!("mission-calendar-criterion-time-{index}"),
        None,
        invalid,
        owner,
        index,
        busy,
        |row| &mut row.shortcut_time,
        CriterionDraft::apply_shortcut_time,
    )
}

fn date_field<S: 'static>(
    draft: &CriterionDraft,
    index: usize,
    busy: bool,
    owner: Scoped<S>,
) -> El {
    let number = (index + 1).to_string();
    let accessible = catalogue::format(
        locale(),
        "missions.scheduling.criterionDate",
        &[("number", &number)],
    );
    let invalid = parse_date(&draft.shortcut_date.text).is_none();
    tracked_cron_field(
        &draft.shortcut_date,
        &accessible,
        "2026-12-31",
        format!("mission-calendar-criterion-date-{index}"),
        None,
        invalid,
        owner,
        index,
        busy,
        |row| &mut row.shortcut_date,
        |_| {},
    )
}

fn month_day_field<S: 'static>(
    draft: &CriterionDraft,
    index: usize,
    busy: bool,
    owner: Scoped<S>,
) -> El {
    let number = (index + 1).to_string();
    let accessible = catalogue::format(
        locale(),
        "missions.scheduling.criterionMonthDay",
        &[("number", &number)],
    );
    let invalid = parse_month_day(&draft.shortcut_month_day.text).is_none();
    tracked_cron_field(
        &draft.shortcut_month_day,
        &accessible,
        "1",
        format!("mission-calendar-criterion-month-day-{index}"),
        Some(rune::InputMode::Numeric),
        invalid,
        owner,
        index,
        busy,
        |row| &mut row.shortcut_month_day,
        CriterionDraft::apply_shortcut_month_day,
    )
}

#[allow(clippy::too_many_arguments)]
fn tracked_cron_field<S: 'static>(
    edit: &TextEdit,
    label: &str,
    placeholder: &str,
    key: String,
    input_mode: Option<rune::InputMode>,
    invalid: bool,
    owner: Scoped<S>,
    index: usize,
    busy: bool,
    select: fn(&mut CriterionDraft) -> &mut TextEdit,
    on_change: fn(&mut CriterionDraft),
) -> El {
    let edit_owner = owner.clone();
    let mut input = layout::hinted_literal_field(edit, placeholder)
        .label(label)
        .autofill(rune::Autofill::Off)
        .invalid(invalid)
        .disabled(busy)
        .on_edit(move |state: &mut S| {
            let (panel, fallback) = edit_owner.get(state);
            panel
                .and_then(|panel| panel.calendar_criteria_mut())
                .and_then(|ed| ed.criteria.get_mut(index))
                .map_or(fallback, select)
        })
        .on_change(move |state: &mut S, _| {
            if let Some(panel) = owner.get(state).0
                && let Some(schedule) = panel.calendar_criteria_mut()
                && let Some(row) = schedule.criteria.get_mut(index)
            {
                on_change(row);
            }
        });
    if let Some(mode) = input_mode {
        input = input.input_mode(mode);
    }
    form_controls::build_text_input(input).key(key)
}

fn literal_field<S: 'static>(
    edit: &TextEdit,
    label: &'static str,
    key: String,
    owner: Scoped<S>,
    index: usize,
    busy: bool,
    select: fn(&mut CriterionDraft) -> &mut TextEdit,
) -> El {
    form_controls::build_text_input(
        layout::hinted_literal_field(edit, label)
            .label(label)
            .autofill(rune::Autofill::Off)
            .disabled(busy)
            .on_edit(move |state: &mut S| {
                let (panel, fallback) = owner.get(state);
                panel
                    .and_then(|panel| panel.calendar_criteria_mut())
                    .and_then(|ed| ed.criteria.get_mut(index))
                    .map_or(fallback, select)
            }),
    )
    .key(key)
}
