//! Recurrence shortcut controls and cron/time-zone inputs for a Cron criterion card.
use super::{
    cron_shortcut::{CronShortcut, HOUR_INTERVALS, WEEKDAYS},
    editor::{CriterionDraft, SchedulePicker},
};
use crate::{
    missions::view::Scoped,
    strings::{locale, t},
};
use rune::{El, edit::TextEdit};
use rune_theme_codenomad::{
    catalogue, field_kit, layout, missions as mtheme, selection_controls::Checkbox,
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
                .child(build_hours_picker(
                    draft.shortcut_hours,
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
        CronShortcut::Custom => {}
    }

    let number = (index + 1).to_string();
    let cron_accessible = catalogue::format(
        locale(),
        "missions.scheduling.criterionCron",
        &[("number", &number)],
    );
    card.child(mtheme::editor_field_label(t("missions.scheduling.cron")))
        .child(tracked_cron_field(
            &draft.primary,
            &cron_accessible,
            t("missions.scheduling.cron"),
            format!("mission-calendar-criterion-primary-{index}"),
            owner.clone(),
            index,
            busy,
            |row| &mut row.primary,
            CriterionDraft::sync_shortcuts_from_cron,
        ))
        .child(mtheme::editor_field_label(t("missions.scheduling.zone")))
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
    let labels: Vec<&'static str> = CronShortcut::ALL
        .iter()
        .map(|s| t(s.label_key()))
        .collect();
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
    .on_choose(move |state: &mut S, value, tx| {
        if let Some(panel) = choose_owner.get(state).0
            && let Some(schedule) = panel.calendar_criteria_mut()
        {
            schedule.open_picker = None;
            if let Some(chosen) = CronShortcut::ALL
                .iter()
                .copied()
                .find(|s| t(s.label_key()) == value)
                && let Some(row) = schedule.criteria.get_mut(index)
            {
                if row.cron_shortcut() != chosen {
                    row.select_cron_shortcut(chosen);
                    schedule.mark_dirty();
                }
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

fn build_hours_picker<S: 'static>(
    current: u8,
    index: usize,
    open_picker: Option<SchedulePicker>,
    busy: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let number = (index + 1).to_string();
    let accessible = catalogue::format(
        locale(),
        "missions.scheduling.criterionHours",
        &[("number", &number)],
    );
    let labels: Vec<String> = HOUR_INTERVALS.iter().map(u8::to_string).collect();
    let options: Vec<&str> = labels.iter().map(String::as_str).collect();
    let current_text = current.to_string();
    let picker_id = SchedulePicker::Hours(index);
    let is_open = open_picker == Some(picker_id) && !busy;
    let toggle_owner = owner.clone();
    let close_owner = owner.clone();
    let choose_owner = owner;
    let control = chrome::full_picker(
        &format!("mission-calendar-criterion-hours-{index}"),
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
    .on_choose(move |state: &mut S, value, _| {
        if let Some(panel) = choose_owner.get(state).0
            && let Some(schedule) = panel.calendar_criteria_mut()
        {
            schedule.open_picker = None;
            if let Ok(every) = value.parse::<u8>()
                && let Some(row) = schedule.criteria.get_mut(index)
                && row.shortcut_hours != every
            {
                row.set_shortcut_hours(every);
                schedule.mark_dirty();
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
                        schedule.mark_dirty();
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
    tracked_cron_field(
        &draft.shortcut_time,
        &accessible,
        "09:00",
        format!("mission-calendar-criterion-time-{index}"),
        owner,
        index,
        busy,
        |row| &mut row.shortcut_time,
        CriterionDraft::apply_shortcut_time,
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
    tracked_cron_field(
        &draft.shortcut_month_day,
        &accessible,
        "1",
        format!("mission-calendar-criterion-month-day-{index}"),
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
    owner: Scoped<S>,
    index: usize,
    busy: bool,
    select: fn(&mut CriterionDraft) -> &mut TextEdit,
    on_change: fn(&mut CriterionDraft),
) -> El {
    let edit_owner = owner.clone();
    layout::hinted_literal_field(edit, placeholder)
        .label(label)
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
                schedule.mark_dirty();
            }
        })
        .build(&field_kit(layout::dark()))
        .key(key)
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
    let change_owner = owner.clone();
    layout::hinted_literal_field(edit, label)
        .label(label)
        .disabled(busy)
        .on_edit(move |state: &mut S| {
            let (panel, fallback) = owner.get(state);
            panel
                .and_then(|panel| panel.calendar_criteria_mut())
                .and_then(|ed| ed.criteria.get_mut(index))
                .map_or(fallback, select)
        })
        .on_change(move |state: &mut S, _| {
            if let Some(panel) = change_owner.get(state).0
                && let Some(schedule) = panel.calendar_criteria_mut()
            {
                schedule.mark_dirty();
            }
        })
        .build(&field_kit(layout::dark()))
        .key(key)
}
