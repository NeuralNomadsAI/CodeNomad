//! Inline UI views for one-time Mission creation and editing (`mission.configure`).
//! Deletion confirms in a floating dialog (`delete_confirmation`).
mod create_parts;
mod edit_delete;
use self::{
    create_parts::{coordinator_picker, profiles_section},
    edit_delete::edit_view,
};
use super::{
    briefs::Editor as BriefEditor,
    briefs_view,
    directory::Panel,
    one_time::{CreateDraft, CreatePicker, Mode},
    view::{Scoped, display_row_title, template_label},
};
use crate::strings::{locale, t};
use codenomad_client::missions::{TaskMode, Template};
use rune::{El, Tx, text};
use rune_theme_codenomad::{
    TextRole, button, catalogue, field_kit,
    git_panel::{
        self as theme,
        ButtonLook::{Flat, Submit},
    },
    layout::{self, Layout},
    missions::{self as mtheme, ActionTone, CalloutTone},
    settings as chrome,
};

const ALL_TEMPLATES: [Template; 5] = [
    Template::Custom,
    Template::Debug,
    Template::Wayfinder,
    Template::Delivery,
    Template::Compare,
];

pub(super) fn view<S: 'static>(
    ui: &Panel,
    owner: Scoped<S>,
    on_reader_open: fn(&mut S, &mut Tx),
    model_prefs: (Option<&serde_json::Value>, Option<&serde_json::Value>),
    layers: &mut Vec<El>,
) -> Option<El> {
    let ctrl = &ui.one_time;
    match ctrl.mode.as_ref()? {
        Mode::Create(draft) => Some(create_view(
            ui,
            draft,
            owner,
            on_reader_open,
            model_prefs,
            layers,
        )),
        Mode::Edit(draft) => Some(edit_view(ui, draft, owner, on_reader_open)),
        Mode::Delete(_) => None,
    }
}

/// Floating confirmation for deleting a one-time Mission, reopened with the reason when the
/// send fails.
pub(crate) fn delete_confirmation<S: 'static>(
    ui: &Panel,
    decide: fn(&mut S, bool, &mut Tx),
    toggle_dont_ask: fn(&mut S),
) -> Option<El> {
    let draft = ui.one_time.delete_dialog()?;
    let dark = layout::dark();
    let message = catalogue::format(
        locale(),
        "missions.control.deleteConfirm",
        &[("title", &draft.title)],
    );
    let mut extra = Vec::new();
    if let Some(err_key) = ui.one_time.error {
        extra.push(theme::note(t(err_key), "alert").key("mission-delete-error"));
    }
    extra.push(
        rune_theme_codenomad::selection_controls::Checkbox::new(
            t("missions.control.dontAskAgain"),
            draft.dont_ask_again,
        )
        .primary_label()
        .on_toggle(toggle_dont_ask)
        .build()
        .key("mission-delete-dont-ask"),
    );
    Some(
        rune_theme_codenomad::document_reader::editor::confirmation_with_danger(
            dark,
            &message,
            extra,
            t("missions.control.cancel"),
            t("missions.control.delete"),
            decide,
        )
        .key("mission-delete-dialog"),
    )
}

fn create_view<S: 'static>(
    ui: &Panel,
    draft: &CreateDraft,
    owner: Scoped<S>,
    on_reader_open: fn(&mut S, &mut Tx),
    model_prefs: (Option<&serde_json::Value>, Option<&serde_json::Value>),
    layers: &mut Vec<El>,
) -> El {
    let ctrl = &ui.one_time;
    let programmed = draft.calendar.as_deref();
    let busy = ctrl.busy || programmed.is_some() && ui.calendars.busy_mutation();
    let calendar_held = programmed.is_some_and(|calendar| calendar.last_request.is_some());
    let editable =
        !busy && !calendar_held && draft.uncertain_request.is_none() && ui.briefs.mode.is_none();
    let locked = !editable;
    let dark = layout::dark();

    let close_owner = owner.clone();
    use rune_theme_codenomad::window_control::{CloseKind, close_button_with_disabled};
    let close_btn = close_button_with_disabled(
        CloseKind::Window,
        t("missions.control.cancel"),
        busy,
        move |state: &mut S, tx| {
            if let Some(panel) = close_owner.get(state).0 {
                panel.one_time.close();
                panel.briefs.close();
                tx.instant();
            }
        },
    )
    .key("mission-one-time-close");

    let obj_owner = owner.clone();
    let obj_submit = owner.clone();
    let objective_field =
        layout::hinted_textarea(&draft.objective, t("missions.create.objectivePlaceholder"))
            .label(t("missions.create.objective"))
            .disabled(locked)
            .on_edit(move |state: &mut S| {
                let (panel, fallback) = obj_owner.get(state);
                panel
                    .and_then(|p| match &mut p.one_time.mode {
                        Some(Mode::Create(d)) => Some(&mut d.objective),
                        _ => None,
                    })
                    .unwrap_or(fallback)
            })
            .on_submit(move |state: &mut S, _| {
                if let Some(panel) = obj_submit.get(state).0
                    && let Some(Mode::Create(d)) = &mut panel.one_time.mode
                {
                    d.objective.insert("\n");
                }
            })
            .build(&field_kit(dark))
            .key("mission-one-time-objective");

    let title_owner = owner.clone();
    let title_field = layout::field(&draft.title)
        .label(t("missions.create.title"))
        .disabled(locked)
        .on_edit(move |state: &mut S| {
            let (panel, fallback) = title_owner.get(state);
            panel
                .and_then(|p| match &mut p.one_time.mode {
                    Some(Mode::Create(d)) => Some(&mut d.title),
                    _ => None,
                })
                .unwrap_or(fallback)
        })
        .build(&field_kit(dark))
        .key("mission-one-time-title");

    let notes_owner = owner.clone();
    let notes_submit = owner.clone();
    let notes_field = layout::hinted_textarea(&draft.notes, t("missions.control.notes"))
        .label(t("missions.control.notes"))
        .disabled(locked)
        .on_edit(move |state: &mut S| {
            let (panel, fallback) = notes_owner.get(state);
            panel
                .and_then(|p| match &mut p.one_time.mode {
                    Some(Mode::Create(d)) => Some(&mut d.notes),
                    _ => None,
                })
                .unwrap_or(fallback)
        })
        .on_submit(move |state: &mut S, _| {
            if let Some(panel) = notes_submit.get(state).0
                && let Some(Mode::Create(d)) = &mut panel.one_time.mode
            {
                d.notes.insert("\n");
            }
        })
        .build(&field_kit(dark))
        .key("mission-one-time-notes");

    let template_labels: Vec<&'static str> =
        ALL_TEMPLATES.into_iter().map(template_label).collect();
    let tpl_open = draft.open_picker == Some(CreatePicker::Template) && !locked;
    let tpl_toggle_owner = owner.clone();
    let tpl_close_owner = owner.clone();
    let tpl_choose_owner = owner.clone();
    let template_row = chrome::build_picker(
        chrome::full_picker(
            "mission-one-time-template",
            t("missions.control.template"),
            &template_labels,
        )
        .current(Some(template_label(draft.template)))
        .disabled(locked)
        .open(tpl_open)
        .on_toggle(move |state: &mut S| {
            if let Some(panel) = tpl_toggle_owner.get(state).0
                && let Some(Mode::Create(d)) = &mut panel.one_time.mode
            {
                d.set_open_picker((!tpl_open).then_some(CreatePicker::Template));
            }
        })
        .on_close(move |state: &mut S| {
            if let Some(panel) = tpl_close_owner.get(state).0
                && let Some(Mode::Create(d)) = &mut panel.one_time.mode
            {
                d.set_open_picker(None);
            }
        })
        .on_choose(move |state: &mut S, value, _| {
            if let Some(panel) = tpl_choose_owner.get(state).0 {
                let prefs = panel.one_time.prefs.clone();
                let chosen = ALL_TEMPLATES
                    .into_iter()
                    .find(|&tpl| template_label(tpl) == value);
                if let Some(Mode::Create(d)) = &mut panel.one_time.mode {
                    d.open_picker = None;
                    if let Some(tpl) = chosen {
                        d.set_template(tpl, &prefs);
                    }
                }
                if chosen == Some(Template::Compare) {
                    panel.ensure_one_time_catalog();
                }
            }
        }),
        layers,
    );

    let playbook_owner = owner.clone();
    let pb_tpl = draft.template;
    let playbook_btn = mtheme::action_button(
        &mtheme::BOOK_OPEN,
        t("missions.control.template"),
        ActionTone::Neutral,
        false,
        false,
        move |state: &mut S, tx| {
            if let Some(panel) = playbook_owner.get(state).0 {
                panel.open_playbook(pb_tpl, TaskMode::Native, "mission-editor-playbook");
                on_reader_open(state, tx);
                tx.focus("mission-reader-close", tx.focus_visible());
                tx.instant();
            }
        },
    )
    .key("mission-editor-playbook");

    let profiles_toggle_owner = owner.clone();
    let profiles_toggle = mtheme::reader_disclosure_trigger(
        t("missions.create.agents"),
        draft.profiles_open,
        move |state: &mut S, tx| {
            if let Some(panel) = profiles_toggle_owner.get(state).0 {
                let opening = match &mut panel.one_time.mode {
                    Some(Mode::Create(d)) => {
                        d.profiles_open = !d.profiles_open;
                        if !d.profiles_open {
                            d.open_picker = None;
                        }
                        d.profiles_open
                    }
                    _ => false,
                };
                if opening {
                    panel.ensure_one_time_catalog();
                }
                tx.instant();
            }
        },
    )
    .key("mission-one-time-profiles-toggle");

    let start_owner = owner.clone();
    let start_label = t("missions.scheduling.startOnCreation");
    let start_checkbox = rune_theme_codenomad::selection_controls::Checkbox::cell(
        start_label,
        draft.start_on_creation,
    )
    .disabled(locked)
    .on_toggle(move |state: &mut S| {
        if let Some(panel) = start_owner.get(state).0
            && let Some(Mode::Create(d)) = &mut panel.one_time.mode
        {
            d.start_on_creation = !d.start_on_creation;
        }
    })
    .build()
    .key("mission-one-time-start");

    let mut body = mtheme::editor_body().child(briefs_view::choose_button(
        BriefEditor::Create,
        locked,
        owner.clone(),
    ));
    if let Some(parent_id) = draft.parent_id.as_deref() {
        let parent_title = ui
            .summaries
            .iter()
            .find(|row| row.id == parent_id)
            .map(|row| display_row_title(row).into_owned())
            .unwrap_or_else(|| parent_id.to_owned());
        let clear_owner = owner.clone();
        let clear_btn = theme::button(
            t("missions.create.parentNone"),
            Flat,
            locked,
            move |state: &mut S, tx| {
                if let Some(panel) = clear_owner.get(state).0
                    && let Some(Mode::Create(d)) = &mut panel.one_time.mode
                {
                    d.parent_id = None;
                    d.validation_error = None;
                    tx.instant();
                }
            },
        )
        .key("mission-one-time-parent-clear");
        body = body
            .child(mtheme::editor_field_label(t("missions.create.parent")))
            .child(
                mtheme::action_bar()
                    .key("mission-one-time-parent")
                    .child(mtheme::truncated_small(&parent_title))
                    .child(clear_btn),
            );
    }
    body = body
        .child(mtheme::editor_field_label(t("missions.create.objective")))
        .child(objective_field)
        .child(mtheme::editor_field_label(t("missions.create.title")))
        .child(title_field)
        .child(mtheme::editor_field_label(t("missions.control.notes")))
        .child(notes_field)
        .child(mtheme::editor_field_label(t("missions.control.template")))
        .child(template_row)
        .child(
            text(t(template_description_key(draft.template)))
                .text_role(TextRole::Small)
                .wrap_anywhere(),
        )
        .child(mtheme::action_bar().child(playbook_btn))
        .child(profiles_toggle);

    if draft.profiles_open {
        body = body.child(profiles_section(
            ui,
            draft,
            locked,
            owner.clone(),
            model_prefs,
            layers,
        ));
    }

    body = body.child(chrome::setting_row_with_info(
        start_label,
        None,
        start_checkbox,
    ));
    if let Some(calendar) = programmed {
        let unschedule_owner = owner.clone();
        body = body
            .child(mtheme::editor_field_label(t("missions.scheduling.when")))
            .child(
                mtheme::action_bar().child(
                    theme::button(
                        t("missions.scheduling.once"),
                        Flat,
                        locked,
                        move |state, tx| {
                            if let Some(panel) = unschedule_owner.get(state).0 {
                                panel.unschedule_new_mission();
                                tx.instant();
                            }
                        },
                    )
                    .key("mission-create-unschedule"),
                ),
            )
            .child(super::calendars::schedule_view(
                &calendar.schedule,
                locked,
                owner.clone(),
                layers,
            ))
            .child(coordinator_picker(
                &calendar.coordinator,
                locked,
                owner.clone(),
                layers,
            ));
    } else if !ui.calendars.unavailable {
        let schedule_owner = owner.clone();
        body = body
            .child(mtheme::editor_field_label(t("missions.scheduling.when")))
            .child(
                mtheme::action_bar().child(
                    theme::button(
                        t("missions.scheduling.group.schedule"),
                        Flat,
                        locked || ui.calendars.busy_mutation(),
                        move |state, tx| {
                            if let Some(panel) = schedule_owner.get(state).0 {
                                panel.schedule_new_mission();
                                tx.instant();
                            }
                        },
                    )
                    .key("mission-create-schedule"),
                ),
            );
    }

    if let Some(err_key) = draft.validation_error.or_else(|| draft.compare_error()) {
        body = body.child(
            mtheme::callout(t(err_key), CalloutTone::Danger, "alert")
                .key("mission-one-time-validation-error"),
        );
    }
    let calendar_feedback = programmed.and(ui.calendars.feedback);
    if let Some(err_key) = calendar_feedback.or(ctrl.error) {
        body = body.child(
            mtheme::callout(t(err_key), CalloutTone::Danger, "alert").key("mission-one-time-error"),
        );
    }
    if let Some(note_key) = ctrl.status_note {
        body = body.child(
            mtheme::callout(t(note_key), CalloutTone::Info, "status")
                .key("mission-one-time-status"),
        );
    }

    let cancel_owner = owner.clone();
    let cancel_btn = theme::button(
        t("missions.control.cancel"),
        Flat,
        busy,
        move |state: &mut S, tx| {
            if let Some(panel) = cancel_owner.get(state).0 {
                panel.one_time.close();
                panel.briefs.close();
                tx.instant();
            }
        },
    )
    .key("mission-one-time-cancel");
    let mut footer_actions = vec![cancel_btn];
    if draft.uncertain_request.is_some() {
        let rec_owner = owner.clone();
        footer_actions.push(
            theme::button(
                t("missionsPanel.action.checkStatus"),
                Submit,
                busy,
                move |state: &mut S, tx| {
                    if let Some(panel) = rec_owner.get(state).0 {
                        panel.reconcile_one_time_creation();
                        tx.instant();
                    }
                },
            )
            .key("mission-one-time-reconcile"),
        );
    } else {
        footer_actions.push(briefs_view::save_button(
            BriefEditor::Create,
            locked || draft.objective.text.trim().is_empty(),
            owner.clone(),
        ));
        let submit_disabled = busy
            || ui.briefs.mode.is_some()
            || !calendar_held
                && (draft.objective.text.trim().is_empty() || draft.compare_error().is_some());
        let submit_owner = owner.clone();
        footer_actions.push(
            theme::button(
                t(if calendar_held {
                    "missionsPanel.reader.retry"
                } else {
                    "missions.create.submit"
                }),
                Submit,
                submit_disabled,
                move |state: &mut S, tx| {
                    if let Some(panel) = submit_owner.get(state).0 {
                        panel.submit_one_time();
                        tx.instant();
                    }
                },
            )
            .key("mission-one-time-submit"),
        );
    }
    let footer = button::modal_footer(footer_actions);
    let escape_owner = owner;

    mtheme::editor_card(t("missions.control.create"), close_btn)
        .key("mission-one-time-editor")
        .role("region")
        .label(t("missions.control.create"))
        .on_key(move |state: &mut S, key, tx| {
            if key.key != rune::Key::Escape || key.mods != rune::Mods::default() {
                return false;
            }
            if tx.key_repeat() {
                return true;
            }
            let Some(panel) = escape_owner.get(state).0 else {
                return false;
            };
            if panel.briefs.mode.is_some() || panel.one_time.is_composing() {
                return false;
            }
            let programmed_busy = panel
                .one_time
                .create_draft_mut()
                .is_some_and(|draft| draft.calendar.is_some())
                && panel.calendars.busy_mutation();
            if panel.one_time.busy || programmed_busy {
                return false;
            }
            if let Some(draft) = panel.one_time.create_draft_mut() {
                if draft.open_picker.take().is_some() {
                    tx.instant();
                    return true;
                }
                if let Some(calendar) = draft.calendar.as_mut() {
                    if calendar.schedule.open_picker.take().is_some() {
                        tx.instant();
                        return true;
                    }
                    if calendar.coordinator.picker_open {
                        calendar.coordinator.picker_open = false;
                        tx.instant();
                        return true;
                    }
                }
            }
            panel.one_time.close();
            panel.briefs.close();
            tx.focus("missions-create", tx.focus_visible());
            tx.instant();
            true
        })
        .child(body.child(footer))
}

fn template_description_key(template: Template) -> &'static str {
    match template {
        Template::Custom => "missions.control.template.custom.description",
        Template::Debug => "missions.control.template.debug.description",
        Template::Wayfinder => "missions.control.template.wayfinder.description",
        Template::Delivery => "missions.control.template.delivery.description",
        Template::Compare => "missions.control.template.compare.description",
    }
}
