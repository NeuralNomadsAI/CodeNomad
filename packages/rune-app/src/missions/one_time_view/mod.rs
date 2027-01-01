//! Inline UI views for one-time Mission creation and editing (`mission.configure`).
//! Deletion confirms in a floating dialog (`delete_confirmation`).
mod create_parts;
mod parent;
mod profiles;
pub(crate) use self::create_parts::ModelAccess;
use self::create_parts::coordinator_picker;
use super::{
    briefs::Editor as BriefEditor,
    briefs_view,
    directory::Panel,
    one_time::{CreateDraft, CreatePicker, Mode},
    view::{Scoped, template_label},
};
use crate::strings::{locale, t};
use codenomad_client::missions::Template;
use rune::{El, Tx};
use rune_theme_codenomad::{
    button::{self, Button},
    catalogue, feedback, form_controls, layout,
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
    models: &ModelAccess<S>,
    layers: &mut Vec<El>,
) -> Option<El> {
    let draft = match ui.one_time.mode.as_ref()? {
        Mode::Create(draft) => draft.as_ref(),
        Mode::Edit(edit) => &edit.form,
        Mode::Delete(_) => return None,
    };
    Some(form_view(ui, draft, owner, on_reader_open, models, layers))
}

/// Floating confirmation for deleting a one-time Mission, reopened with the reason when the
/// send fails.
pub(crate) fn delete_confirmation<S: 'static>(
    ui: &Panel,
    decide: fn(&mut S, bool, &mut Tx),
    toggle_dont_ask: fn(&mut S),
) -> Option<El> {
    let draft = ui.one_time.delete_dialog()?;
    let message = catalogue::format(
        locale(),
        "missions.control.deleteConfirm",
        &[("title", &draft.title)],
    );
    let mut extra = Vec::new();
    if let Some(err_key) = ui.one_time.error {
        extra.push(feedback::error_note(t(err_key)).key("mission-delete-error"));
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
        layout::confirmation_with_danger(
            &message,
            extra,
            t("missions.control.cancel"),
            t("missions.control.delete"),
            decide,
        )
        .key("mission-delete-dialog"),
    )
}

fn form_view<S: 'static>(
    ui: &Panel,
    draft: &CreateDraft,
    owner: Scoped<S>,
    on_reader_open: fn(&mut S, &mut Tx),
    models: &ModelAccess<S>,
    layers: &mut Vec<El>,
) -> El {
    let ctrl = &ui.one_time;
    let edit = match &ctrl.mode {
        Some(Mode::Edit(edit)) => Some(edit.as_ref()),
        _ => None,
    };
    let label = t(if edit.is_some() {
        "missions.control.edit"
    } else {
        "missions.control.create"
    });
    let brief = edit.map_or(BriefEditor::Create, |edit| {
        BriefEditor::Edit(edit.mission_id.clone())
    });
    let programmed = draft.calendar.as_deref();
    let busy = ctrl.busy || programmed.is_some() && ui.calendars.busy_mutation();
    let calendar_held = programmed.is_some_and(|calendar| calendar.last_request.is_some());
    let editable =
        !busy && !calendar_held && draft.uncertain_request.is_none() && ui.briefs.mode.is_none();
    let locked = !editable || edit.is_some_and(|e| e.locked());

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
    let objective_field = form_controls::build_textarea(
        layout::hinted_textarea(&draft.objective, t("missions.create.objectivePlaceholder"))
            .label(t("missions.create.objective"))
            .disabled(locked)
            .on_edit(move |state: &mut S| {
                let (panel, fallback) = obj_owner.get(state);
                panel
                    .and_then(|p| p.one_time.form_mut().map(|d| &mut d.objective))
                    .unwrap_or(fallback)
            })
            .on_submit(move |state: &mut S, _| {
                if let Some(panel) = obj_submit.get(state).0
                    && let Some(d) = panel.one_time.form_mut()
                {
                    d.objective.insert("\n");
                }
            }),
    )
    .key("mission-one-time-objective");

    let title_owner = owner.clone();
    let title_field = form_controls::build_text_input(
        layout::field(&draft.title)
            .label(t("missions.create.title"))
            .disabled(locked)
            .on_edit(move |state: &mut S| {
                let (panel, fallback) = title_owner.get(state);
                panel
                    .and_then(|p| p.one_time.form_mut().map(|d| &mut d.title))
                    .unwrap_or(fallback)
            }),
    )
    .key("mission-one-time-title");

    let notes_owner = owner.clone();
    let notes_submit = owner.clone();
    let notes_field = form_controls::build_textarea(
        layout::hinted_textarea(&draft.notes, t("missions.control.notes"))
            .label(t("missions.control.notes"))
            .disabled(locked)
            .on_edit(move |state: &mut S| {
                let (panel, fallback) = notes_owner.get(state);
                panel
                    .and_then(|p| p.one_time.form_mut().map(|d| &mut d.notes))
                    .unwrap_or(fallback)
            })
            .on_submit(move |state: &mut S, _| {
                if let Some(panel) = notes_submit.get(state).0
                    && let Some(d) = panel.one_time.form_mut()
                {
                    d.notes.insert("\n");
                }
            }),
    )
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
                && let Some(d) = panel.one_time.form_mut()
            {
                d.set_open_picker((!tpl_open).then_some(CreatePicker::Template));
            }
        })
        .on_close(move |state: &mut S| {
            if let Some(panel) = tpl_close_owner.get(state).0
                && let Some(d) = panel.one_time.form_mut()
            {
                d.set_open_picker(None);
            }
        })
        .on_choose_index(move |state: &mut S, index, _, _| {
            if let Some(panel) = tpl_choose_owner.get(state).0
                && let Some(&chosen) = ALL_TEMPLATES.get(index)
            {
                let prefs = panel.one_time.prefs.clone();
                let Some(draft) = panel.one_time.form_mut() else {
                    return;
                };
                draft.open_picker = None;
                draft.set_template(chosen, &prefs);
                if chosen == Template::Compare {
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
                panel.open_playbook(pb_tpl, "mission-editor-playbook");
                on_reader_open(state, tx);
                tx.focus("mission-reader-close", tx.focus_visible());
                tx.instant();
            }
        },
    )
    .key("mission-editor-playbook");

    let profiles_header = profiles::header_label(ctrl, draft, edit);
    let profiles_toggle_owner = owner.clone();
    let profiles_toggle = mtheme::reader_disclosure_trigger(
        &profiles_header,
        draft.profiles_open,
        move |state: &mut S, tx| {
            if let Some(panel) = profiles_toggle_owner.get(state).0 {
                let opening = match panel.one_time.form_mut() {
                    Some(d) => {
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
    let start_checkbox = rune_theme_codenomad::selection_controls::Checkbox::setting_row(
        start_label,
        draft.start_on_creation,
    )
    .disabled(locked || edit.is_some_and(|e| !e.can_enable()))
    .on_toggle(move |state: &mut S| {
        if let Some(panel) = start_owner.get(state).0
            && let Some(d) = panel.one_time.form_mut()
        {
            d.start_on_creation = !d.start_on_creation;
        }
    })
    .build()
    .key("mission-one-time-start");

    let unattended_owner = owner.clone();
    let unattended_checkbox = rune_theme_codenomad::selection_controls::Checkbox::setting_row(
        t("missions.scheduling.unattended"),
        draft.unattended,
    )
    .disabled(locked)
    .on_toggle(move |state: &mut S| {
        if let Some(panel) = unattended_owner.get(state).0
            && let Some(d) = panel.one_time.form_mut()
        {
            d.unattended = !d.unattended;
        }
    })
    .build()
    .key("mission-one-time-unattended");

    let mut body = mtheme::editor_body().child(briefs_view::choose_button(
        brief.clone(),
        locked,
        owner.clone(),
    ));
    if let Some(edit) = edit {
        if edit.loading_bodies {
            body = body.child(feedback::status_note(t("missions.control.reader.loading")));
        } else if edit.load_failed {
            body = body.child(mtheme::callout(
                t("missions.control.reader.unavailable"),
                CalloutTone::Warning,
                "alert",
            ));
        }
    }
    if !ui.summaries.is_empty() || draft.parent_id.is_some() {
        body = body
            .child(mtheme::editor_field_label(t("missions.create.parent")))
            .child(parent::picker(
                ui,
                draft,
                edit,
                locked,
                owner.clone(),
                layers,
            ));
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
        .child(mtheme::editor_field_label(t(template_description_key(
            draft.template,
        ))))
        .child(mtheme::action_bar().child(playbook_btn))
        .child(profiles_toggle);

    if draft.profiles_open {
        body = body.child(profiles::profiles_section(
            ui,
            draft,
            edit,
            locked,
            owner.clone(),
            models,
            layers,
        ));
    }

    body = body.child(start_checkbox).child(unattended_checkbox);
    if let Some(calendar) = programmed {
        let unschedule_owner = owner.clone();
        body = body
            .child(mtheme::editor_field_label(t("missions.scheduling.when")))
            .child(
                mtheme::action_bar().child(
                    Button::secondary(t("missions.scheduling.once"))
                        .disabled(locked)
                        .on_press_tx(move |state, tx| {
                            if let Some(panel) = unschedule_owner.get(state).0 {
                                panel.unschedule_new_mission();
                                tx.instant();
                            }
                        })
                        .key("mission-create-unschedule")
                        .build(),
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
                edit,
                locked,
                owner.clone(),
                layers,
            ));
    } else if !ui.calendars.unavailable || edit.is_some() {
        let schedule_owner = owner.clone();
        body = body
            .child(mtheme::editor_field_label(t("missions.scheduling.when")))
            .child(
                mtheme::action_bar().child(
                    Button::secondary(t("missions.scheduling.group.schedule"))
                        .disabled(
                            locked
                                || ui.calendars.busy_mutation()
                                || ui.calendars.unavailable
                                || edit.is_some_and(|e| e.initial.is_none()),
                        )
                        .on_press_tx(move |state, tx| {
                            if let Some(panel) = schedule_owner.get(state).0 {
                                panel.schedule_new_mission();
                                tx.instant();
                            }
                        })
                        .key("mission-create-schedule")
                        .build(),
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
    let cancel_btn = Button::secondary(t("missions.control.cancel"))
        .disabled(busy)
        .on_press_tx(move |state: &mut S, tx| {
            if let Some(panel) = cancel_owner.get(state).0 {
                panel.one_time.close();
                panel.briefs.close();
                tx.instant();
            }
        })
        .key("mission-one-time-cancel")
        .build();
    let mut footer_actions = vec![cancel_btn];
    if draft.uncertain_request.is_some() {
        let rec_owner = owner.clone();
        footer_actions.push(
            Button::primary(t("missionsPanel.action.checkStatus"))
                .disabled(busy)
                .on_press_tx(move |state: &mut S, tx| {
                    if let Some(panel) = rec_owner.get(state).0 {
                        panel.reconcile_one_time_creation();
                        tx.instant();
                    }
                })
                .key("mission-one-time-reconcile")
                .build(),
        );
    } else {
        footer_actions.push(briefs_view::save_button(
            brief,
            locked || draft.objective.text.trim().is_empty(),
            owner.clone(),
        ));
        if edit.is_some_and(|e| (e.load_failed || e.conflict) && !e.loading_bodies) {
            let retry = owner.clone();
            footer_actions.push(
                Button::secondary(t("missionsPanel.reader.retry"))
                    .disabled(busy)
                    .on_press_tx(move |state: &mut S, tx| {
                        if let Some(panel) = retry.get(state).0 {
                            panel.reload_edit_mission();
                            tx.instant();
                        }
                    })
                    .key("mission-one-time-edit-retry")
                    .build(),
            );
        }
        let submit_disabled = busy
            || edit.is_some_and(|e| e.locked() || draft.title.text.trim().is_empty())
            || ui.briefs.mode.is_some()
            || !calendar_held
                && (draft.objective.text.trim().is_empty() || draft.compare_error().is_some());
        let submit_owner = owner.clone();
        footer_actions.push(
            Button::primary(t(if calendar_held {
                "missionsPanel.reader.retry"
            } else if edit.is_some() {
                "missions.control.save"
            } else {
                "missions.create.submit"
            }))
            .disabled(submit_disabled)
            .on_press_tx(move |state: &mut S, tx| {
                if let Some(panel) = submit_owner.get(state).0 {
                    panel.submit_one_time();
                    tx.instant();
                }
            })
            .key("mission-one-time-submit")
            .build(),
        );
    }
    let footer = button::modal_footer(footer_actions);
    let escape_owner = owner;

    mtheme::editor_card(label, close_btn)
        .key("mission-one-time-editor")
        .role("region")
        .label(label)
        .on_key_preview(move |state: &mut S, key, tx| {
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
                .form_mut()
                .is_some_and(|draft| draft.calendar.is_some())
                && panel.calendars.busy_mutation();
            if panel.one_time.busy || programmed_busy {
                return false;
            }
            if let Some(draft) = panel.one_time.form_mut() {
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
