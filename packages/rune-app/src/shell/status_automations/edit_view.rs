//! The dialog that edits a prompt automation.

use super::edit::{EditForm, NAME_KEY};
use crate::{State, screen, shell::blocked_by_higher_modal, strings::t};
use codenomad_client::automations::ScheduleKind;
use rune::{El, Key, KeyEvent, Mods, Tx, edit::TextEdit};
use rune_theme_codenomad::{
    button::Button,
    feedback, form_controls, layout, settings,
    shell::dialogs as theme,
    window_control::{CloseKind, close_button_with_disabled},
};
use std::rc::Rc;

const KINDS: [ScheduleKind; 3] = [ScheduleKind::At, ScheduleKind::Every, ScheduleKind::Cron];

/// The open form, unless the screen it was opened on is gone or it is saving.
fn writable<'a>(s: &'a mut State, scope: &Rc<()>) -> Option<&'a mut EditForm> {
    if !s.current_scope(scope) {
        return None;
    }
    let form = s.status_services.automations.edit.as_deref_mut()?;
    (!form.saving()).then_some(form)
}

fn keys(s: &mut State, scope: &Rc<()>, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !s.current_scope(scope) {
        return false;
    }
    let panel = &mut s.status_services.automations;
    if event.key != Key::Escape
        || event.mods != Mods::default()
        || panel.edit.as_ref().is_none_or(|form| form.is_composing())
    {
        return false;
    }
    if !tx.key_repeat() {
        panel.close_edit(tx);
    }
    true
}

pub(in crate::shell) fn overlay(s: &State) -> Option<El> {
    if blocked_by_higher_modal(s) {
        return None;
    }
    let form = s.status_services.automations.edit.as_deref()?;
    let saving = form.saving();
    let scope = s.input_scope.clone();
    let input = |edit: &TextEdit, label: &str, pick: fn(&mut EditForm) -> &mut TextEdit| {
        let scope = scope.clone();
        form_controls::build_text_input(layout::field(edit).label(label).disabled(saving).on_edit(
            move |s: &mut State| {
                if writable(s, &scope).is_some() {
                    pick(writable(s, &scope).unwrap())
                } else {
                    &mut s.rejected_edit
                }
            },
        ))
    };

    let name_label = t("instanceShell.automations.edit.name");
    let name = input(&form.name, name_label, |form| &mut form.name).key(NAME_KEY);

    let kind_labels = [
        t("instanceShell.automations.edit.at"),
        t("instanceShell.automations.edit.every"),
        t("instanceShell.automations.edit.cron"),
    ];
    let kind_scope = scope.clone();
    let kind = settings::segments(
        t("instanceShell.automations.detail.trigger"),
        &kind_labels,
        KINDS.iter().position(|kind| *kind == form.kind),
        saving,
        move |s: &mut State, index| {
            if let Some(form) = writable(s, &kind_scope)
                && let Some(kind) = KINDS.get(index)
            {
                form.kind = *kind;
            }
        },
    );
    let kind_index = KINDS
        .iter()
        .position(|kind| *kind == form.kind)
        .unwrap_or(0);
    let schedule = input(&form.schedule, kind_labels[kind_index], |form| {
        &mut form.schedule
    })
    .key("automation-edit-schedule");

    let prompt_label = t("instanceShell.automations.detail.action.prompt");
    let prompt_scope = scope.clone();
    let prompt = form_controls::build_textarea(
        layout::textarea(&form.prompt)
            .label(prompt_label)
            .auto_grow(3, 10)
            .return_inserts_newline(true)
            .disabled(saving)
            .on_edit(move |s: &mut State| {
                if writable(s, &prompt_scope).is_some() {
                    &mut writable(s, &prompt_scope).unwrap().prompt
                } else {
                    &mut s.rejected_edit
                }
            }),
    )
    .key("automation-edit-prompt");

    let expires_label = t("instanceShell.automations.detail.expires");
    let expires = input(&form.expires, expires_label, |form| &mut form.expires)
        .key("automation-edit-expires");

    let mut fields = vec![
        form_controls::labeled_field(name_label, name),
        form_controls::labeled_field(t("instanceShell.automations.detail.trigger"), kind),
        form_controls::labeled_field(kind_labels[kind_index], schedule),
        form_controls::labeled_field(prompt_label, prompt),
        form_controls::labeled_field(expires_label, expires),
    ];
    if let Some(error) = &form.error {
        fields.push(feedback::inline_error(error).key("automation-edit-error"));
    }

    let close = close_button_with_disabled(
        CloseKind::Window,
        t("toastHistory.close"),
        saving,
        screen::action_tx(&scope, |s, tx| {
            s.status_services.automations.close_edit(tx);
        }),
    )
    .key("automation-edit-close");
    let cancel = Button::secondary(t("alertDialog.actions.cancel"))
        .disabled(saving)
        .key("automation-edit-cancel")
        .on_press_tx(screen::action_tx(&scope, |s, tx| {
            s.status_services.automations.close_edit(tx);
        }))
        .build();
    let save = Button::primary(t("missions.control.save"))
        .disabled(!form.can_save() || !s.status_services.automations.online)
        .key("automation-edit-save")
        .on_press_tx(screen::action_tx(&scope, |s, tx| {
            let wake = s.wake.clone();
            s.status_services.automations.save_edit(&wake, tx);
        }))
        .build();

    Some(theme::form_dialog(
        "automation-edit-dialog",
        t("instanceShell.automations.actions.edit"),
        close,
        fields,
        [cancel, save],
        s.session_actions.viewport,
        move |s: &mut State, event: &KeyEvent, tx: &mut Tx| keys(s, &scope, event, tx),
    ))
}
