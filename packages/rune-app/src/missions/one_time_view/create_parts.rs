use crate::{
    missions::{directory::Panel, one_time::EditDraft, view::Scoped},
    strings::t,
};
use rune::{El, Tx};
use rune_theme_codenomad::{
    button::Button, feedback, layout, missions as mtheme, settings as chrome,
};

/// What the role model lists need from the application around the Missions panel.
pub(crate) struct ModelAccess<S> {
    pub preferences: std::rc::Rc<dyn crate::model_picker::ModelPreferences>,
    pub open_providers: fn(&mut S, &mut Tx),
}

pub(super) fn coordinator_picker<S: 'static>(
    choice: &crate::missions::calendars::CoordinatorChoice,
    edit: Option<&EditDraft>,
    locked: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let label = t("missions.scheduling.coordinatorMode");
    let locked = locked || edit.is_some();
    let mut group = mtheme::column().child(mtheme::editor_field_label(label));
    let choices = [
        (false, "missions.scheduling.coordinatorNew"),
        (true, "missions.scheduling.coordinatorExisting"),
    ];
    let radio_owner = owner.clone();
    let actions = rune_theme_codenomad::selection_controls::RadioGroup::new(
        "mission-calendar-coordinator-mode",
        label,
    )
    .horizontal()
    .disabled(locked)
    .items(choices.into_iter().map(|(existing, key)| {
        rune_theme_codenomad::selection_controls::Radio::new(
            key,
            t(key),
            existing == (choice.existing || edit.is_some()),
        )
        .key(key)
    }))
    .on_select_tx(move |state: &mut S, index, _, tx| {
        let Some((existing, _)) = choices.get(index).copied() else {
            return;
        };
        if let Some(panel) = radio_owner.get(state).0
            && let Some(choice) = panel.coordinator_choice()
        {
            let changed = choice.existing != existing;
            choice.use_existing(existing);
            if changed && existing && choice.rows.is_empty() {
                panel.load_calendar_coordinators();
            }
            tx.instant();
        }
    })
    .build();
    group = group.child(actions);
    if let Some(edit) = edit {
        return group.child(chrome::build_stacked_picker(
            chrome::full_picker(
                "mission-calendar-coordinator",
                t("missions.scheduling.coordinatorSelect"),
                &[],
            )
            .current(Some(&edit.coordinator))
            .disabled(true),
            layers,
        ));
    }
    if !choice.existing {
        return group;
    }
    let describe = |row: &codenomad_client::catalog::Session| format!("{} ({})", row.title, row.id);
    let labels: Vec<_> = choice.rows.iter().map(describe).collect();
    let options: Vec<_> = labels.iter().map(String::as_str).collect();
    let ids: Vec<_> = choice.rows.iter().map(|row| row.id.clone()).collect();
    let current = choice.selected.as_ref().map(describe);
    let is_open = choice.picker_open;
    let toggle_owner = owner.clone();
    let close_owner = owner.clone();
    let choose_owner = owner.clone();
    let picker = chrome::full_picker(
        "mission-calendar-coordinator",
        t("missions.scheduling.coordinatorSelect"),
        &options,
    )
    .current(current.as_deref())
    .open(is_open)
    .disabled(locked || choice.rows.is_empty())
    .on_toggle(move |state: &mut S| {
        if let Some(panel) = toggle_owner.get(state).0 {
            if !is_open && let Some(d) = panel.one_time.form_mut() {
                d.open_picker = None;
                if let Some(calendar) = d.calendar.as_deref_mut() {
                    calendar.schedule.open_picker = None;
                }
            }
            if let Some(choice) = panel.coordinator_choice() {
                choice.picker_open = !is_open;
            }
        }
    })
    .on_close(move |state: &mut S| {
        if let Some(choice) = close_owner.get(state).0.and_then(Panel::coordinator_choice) {
            choice.picker_open = false;
        }
    })
    .on_choose(move |state: &mut S, label, _| {
        if let Some(choice) = choose_owner
            .get(state)
            .0
            .and_then(Panel::coordinator_choice)
            && let Some(index) = labels.iter().position(|value| value == label)
        {
            choice.select(&ids[index]);
        }
    });
    group = group.child(chrome::build_stacked_picker(picker, layers));
    if choice.busy() {
        group = group.child(feedback::status_note(t("missions.control.form.loading")));
    } else if choice.failed || choice.has_more() || choice.rows.is_empty() {
        let label = if choice.failed {
            "missionsPanel.reader.retry"
        } else if choice.has_more() {
            "missions.scheduling.moreSources"
        } else {
            "missions.control.refresh"
        };
        group = group.child(
            layout::action_row().child(
                Button::secondary(t(label))
                    .disabled(locked)
                    .on_press_tx(move |state, tx| {
                        if let Some(panel) = owner.get(state).0 {
                            panel.load_calendar_coordinators();
                            tx.instant();
                        }
                    })
                    .build(),
            ),
        );
    }
    group
}
