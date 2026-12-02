use crate::{
    missions::{
        briefs::Editor as BriefEditor,
        briefs_view,
        directory::Panel,
        one_time::{DeleteDraft, EditDraft, Mode},
        view::{Scoped, template_label},
    },
    strings::t,
};
use rune::{El, Tx, text};
use rune_theme_codenomad::{
    TextRole, field_kit,
    git_panel::{
        self as theme,
        ButtonLook::{Flat, Submit},
    },
    layout::{self, Layout},
    missions::{self as mtheme, ActionTone, CalloutTone},
    settings as chrome,
};

pub(super) fn edit_view<S: 'static>(
    ui: &Panel,
    draft: &EditDraft,
    owner: Scoped<S>,
    on_reader_open: fn(&mut S, &mut Tx),
) -> El {
    let ctrl = &ui.one_time;
    let busy = ctrl.busy;
    let locked = busy
        || !draft.bodies_ready
        || draft.loading_bodies
        || draft.load_failed
        || ui.briefs.mode.is_some();
    let dark = layout::dark();

    let close_owner = owner.clone();
    let close_btn = mtheme::toolbar_icon_button(
        &mtheme::X_MARK,
        t("missions.control.cancel"),
        ActionTone::Neutral,
        busy,
        false,
        None,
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
    let objective_field =
        mtheme::hinted_textarea(&draft.objective, t("missions.create.objectivePlaceholder"))
            .label(t("missions.create.objective"))
            .disabled(locked)
            .on_edit(move |state: &mut S| {
                let (panel, fallback) = obj_owner.get(state);
                panel
                    .and_then(|p| match &mut p.one_time.mode {
                        Some(Mode::Edit(d)) => Some(&mut d.objective),
                        _ => None,
                    })
                    .unwrap_or(fallback)
            })
            .build(&field_kit(dark))
            .key("mission-one-time-objective");

    let notes_owner = owner.clone();
    let notes_field = layout::textarea(&draft.notes)
        .label(t("missions.control.notes"))
        .disabled(locked)
        .on_edit(move |state: &mut S| {
            let (panel, fallback) = notes_owner.get(state);
            panel
                .and_then(|p| match &mut p.one_time.mode {
                    Some(Mode::Edit(d)) => Some(&mut d.notes),
                    _ => None,
                })
                .unwrap_or(fallback)
        })
        .build(&field_kit(dark))
        .key("mission-one-time-notes");

    let pb_owner = owner.clone();
    let pb_tpl = draft.template;
    let pb_mode = draft.task_mode;
    let pb_chip = mtheme::playbook_chip(
        template_label(draft.template),
        t("missions.control.template"),
        move |state: &mut S, tx| {
            if let Some(panel) = pb_owner.get(state).0 {
                panel.open_playbook(pb_tpl, pb_mode, "mission-editor-playbook");
                on_reader_open(state, tx);
                tx.focus("mission-reader-close", tx.focus_visible());
                tx.instant();
            }
        },
    )
    .key("mission-editor-playbook");

    let mut body = mtheme::editor_body()
        .child(briefs_view::choose_button(
            BriefEditor::Edit(draft.mission_id.clone()),
            locked || draft.conflict,
            owner.clone(),
        ))
        .child(text(&draft.title).text_role(TextRole::Body).wrap_anywhere())
        .child(mtheme::action_bar().child(pb_chip));

    if draft.loading_bodies {
        body = body.child(theme::note(t("missions.control.reader.loading"), "status"));
    } else if draft.load_failed {
        let msg_key = if draft.load_changed {
            "missions.control.reader.changed"
        } else {
            "missions.control.reader.unavailable"
        };
        body = body.child(mtheme::callout(t(msg_key), CalloutTone::Warning, "alert"));
    }

    body = body
        .child(mtheme::editor_field_label(t("missions.create.objective")))
        .child(objective_field)
        .child(mtheme::editor_field_label(t("missions.control.notes")))
        .child(notes_field);

    if let Some(err_key) = draft.validation_error {
        body = body.child(mtheme::callout(t(err_key), CalloutTone::Danger, "alert"));
    }
    if let Some(err_key) = ctrl.error {
        body = body.child(
            mtheme::callout(t(err_key), CalloutTone::Danger, "alert").key("mission-one-time-error"),
        );
    }
    if let Some(note_key) = ctrl.status_note {
        body = body.child(mtheme::callout(t(note_key), CalloutTone::Info, "status"));
    }

    let mut footer = layout::action_row().child(briefs_view::save_button(
        BriefEditor::Edit(draft.mission_id.clone()),
        locked || draft.conflict || draft.objective.text.trim().is_empty(),
        owner.clone(),
    ));
    if (draft.load_failed || draft.conflict) && !draft.loading_bodies {
        let retry_owner = owner.clone();
        footer = footer.child(
            theme::button(
                t("missionsPanel.reader.retry"),
                Flat,
                busy,
                move |state: &mut S, tx| {
                    if let Some(panel) = retry_owner.get(state).0 {
                        panel.reload_edit_mission();
                        tx.instant();
                    }
                },
            )
            .key("mission-one-time-edit-retry"),
        );
    }
    let submit_owner = owner.clone();
    let cancel_owner = owner;
    footer = footer
        .child(
            theme::button(
                t("missions.control.save"),
                Submit,
                locked || draft.conflict || draft.objective.text.trim().is_empty(),
                move |state: &mut S, tx| {
                    if let Some(panel) = submit_owner.get(state).0 {
                        panel.submit_one_time();
                        tx.instant();
                    }
                },
            )
            .key("mission-one-time-submit"),
        )
        .child(
            theme::button(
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
            .key("mission-one-time-cancel"),
        );

    mtheme::editor_card(t("missions.control.edit"), close_btn)
        .key("mission-one-time-editor")
        .role("region")
        .label(t("missions.control.edit"))
        .child(body.child(footer))
}

pub(super) fn delete_view<S: 'static>(ui: &Panel, draft: &DeleteDraft, owner: Scoped<S>) -> El {
    let ctrl = &ui.one_time;
    let busy = ctrl.busy;
    let waiting_prefs = ctrl.prefs_loading && !draft.attempted;
    let checkbox_locked = busy || draft.attempted || waiting_prefs;
    let delete_label = t("missions.preferences.deleteSessions");

    let check_owner = owner.clone();
    let checkbox = chrome::checkbox_cell(
        delete_label.into(),
        draft.delete_managed_sessions,
        checkbox_locked,
        move |state: &mut S| {
            if let Some(panel) = check_owner.get(state).0
                && let Some(Mode::Delete(d)) = &mut panel.one_time.mode
                && !d.attempted
                && !panel.one_time.prefs_loading
            {
                d.delete_managed_sessions = !d.delete_managed_sessions;
            }
        },
    )
    .key("mission-delete-sessions-checkbox");

    let modal_owner = owner.clone();
    let escape_owner = owner.clone();
    let mut card = mtheme::delete_confirm_card(t("missions.control.delete"), &draft.title)
        .key("mission-delete-dialog")
        .role("alertdialog")
        .label(t("missions.control.delete"))
        .focus_return("mission-toolbar-delete")
        .modal_tx(true, move |state: &mut S, tx| {
            if let Some(panel) = modal_owner.get(state).0
                && !panel.one_time.busy
            {
                panel.one_time.close();
                tx.return_focus("mission-toolbar-delete", tx.focus_visible());
                tx.instant();
            }
        })
        .on_key(move |state: &mut S, key, tx| {
            if !tx.key_repeat()
                && key.mods == rune::Mods::default()
                && key.key == rune::Key::Escape
                && let Some(panel) = escape_owner.get(state).0
                && !panel.one_time.busy
            {
                panel.one_time.close();
                tx.return_focus("mission-toolbar-delete", tx.focus_visible());
                tx.instant();
                true
            } else {
                false
            }
        })
        .child(chrome::setting_row_with_info(delete_label, None, checkbox))
        .child(
            text(t("missions.cleanup.preserved"))
                .text_role(TextRole::Small)
                .wrap_anywhere(),
        );

    if waiting_prefs {
        card = card.child(theme::note(t("missions.control.form.loading"), "status"));
    }
    if let Some(err_key) = ctrl.error {
        card = card.child(
            mtheme::callout(t(err_key), CalloutTone::Danger, "alert").key("mission-delete-error"),
        );
    }
    if let Some(note_key) = ctrl.status_note {
        card = card.child(mtheme::callout(t(note_key), CalloutTone::Info, "status"));
    }

    let confirm_owner = owner.clone();
    let cancel_owner = owner;
    card.child(
        layout::action_row()
            .child(
                mtheme::action_button(
                    &mtheme::TRASH,
                    t("missions.control.delete"),
                    ActionTone::Danger,
                    busy || waiting_prefs,
                    false,
                    move |state: &mut S, tx| {
                        if let Some(panel) = confirm_owner.get(state).0 {
                            panel.submit_one_time();
                            tx.instant();
                        }
                    },
                )
                .key("mission-delete-confirm"),
            )
            .child(
                theme::button(
                    t("missions.control.cancel"),
                    Flat,
                    busy,
                    move |state: &mut S, tx| {
                        if let Some(panel) = cancel_owner.get(state).0 {
                            panel.one_time.close();
                            tx.return_focus("mission-toolbar-delete", tx.focus_visible());
                            tx.instant();
                        }
                    },
                )
                .key("mission-delete-cancel")
                .autofocus(),
            ),
    )
}
