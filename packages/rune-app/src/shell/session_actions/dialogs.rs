use super::{
    RENAME_CLOSE_KEY, RENAME_INPUT_KEY,
    actions::{cancel_delete, cancel_rename, commit_rename, confirm_delete},
};
use crate::{
    State, screen,
    shell::blocked_by_higher_modal,
    strings::{locale, t, with_locale},
};
use rune::{El, Key, KeyEvent, Mods, Tx};
use rune_theme_codenomad::{catalogue, form_controls, layout, shell::dialogs as theme};

/// A local server being reattached does not come in front of these dialogs.
fn covered(s: &State) -> bool {
    let reattaching = (s.screen.launcher())
        .is_some_and(|l| l.authentication_required && l.renewing_managed_session());
    // Of what blocks, only the renewal itself is let through.
    #[cfg(not(target_arch = "wasm32"))]
    let reattaching = reattaching && !crate::chat::authentication::open(s);
    !reattaching && blocked_by_higher_modal(s)
}

pub(crate) fn handle_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if covered(s) {
        return false;
    }
    if let Some(dialog) = s.session_actions.rename.as_ref()
        && s.current_scope(&dialog.scope)
    {
        if dialog.input.is_composing() {
            return false;
        }
        if event.key == Key::Escape && event.mods == Mods::default() {
            if !tx.key_repeat() {
                cancel_rename(s, tx);
            }
            return true;
        }
        if event.key == Key::Enter
            && event.mods == Mods::default()
            && !matches!(tx.focused(), Some(RENAME_CLOSE_KEY | theme::RENAME_CANCEL))
        {
            if !tx.key_repeat() {
                commit_rename(s, tx);
            }
            return true;
        }
        return false;
    }
    if let Some(dialog) = s.session_actions.delete_confirm.as_ref()
        && s.current_scope(&dialog.scope)
    {
        // Solid opens delete confirmation with `dismissible: false`, so Escape stays inert
        // (matching outside clicks) and requires explicit Cancel or Confirm.
        if event.key == Key::Escape && event.mods == Mods::default() {
            return true;
        }
        return false;
    }
    false
}

pub(crate) fn overlay(s: &State) -> Option<El> {
    if covered(s) {
        return None;
    }
    if let Some(dialog) = s.session_actions.rename.as_ref()
        && s.current_scope(&dialog.scope)
    {
        let scope = dialog.scope.clone();
        let render_locale = locale();
        let description = catalogue::format(
            render_locale,
            "sessionRenameDialog.description.withLabel",
            &[("label", dialog.label.as_str())],
        );
        let input = form_controls::build_text_input(
            layout::hinted_field(&dialog.input, t("sessionRenameDialog.input.placeholder"))
                .label(t("sessionRenameDialog.input.label"))
                .autofill(rune::Autofill::Off)
                .on_edit({
                    let scope = scope.clone();
                    move |s: &mut State| {
                        if s.current_scope(&scope)
                            && s.session_actions
                                .rename
                                .as_ref()
                                .is_some_and(|d| !d.submitting)
                        {
                            &mut s.session_actions.rename.as_mut().unwrap().input
                        } else {
                            &mut s.rejected_edit
                        }
                    }
                })
                .on_key({
                    let scope = scope.clone();
                    move |s: &mut State, event, tx| {
                        s.current_scope(&scope)
                            && with_locale(render_locale, || handle_key(s, event, tx))
                    }
                }),
        )
        .key(RENAME_INPUT_KEY);
        use rune_theme_codenomad::window_control::{CloseKind, close_button};
        let close_control = close_button(
            CloseKind::Window,
            t("toastHistory.close"),
            screen::action_tx(&scope, |s, tx| {
                with_locale(render_locale, || cancel_rename(s, tx));
            }),
        )
        .key(RENAME_CLOSE_KEY);
        let confirm_disabled = dialog.submitting || dialog.input.text.trim().is_empty();
        let confirm_label = if dialog.submitting {
            t("sessionRenameDialog.actions.renaming")
        } else {
            t("sessionRenameDialog.actions.rename")
        };
        return Some(theme::rename_dialog(
            t("sessionRenameDialog.title"),
            &description,
            t("sessionRenameDialog.input.label"),
            input,
            close_control,
            t("sessionRenameDialog.actions.cancel"),
            confirm_label,
            confirm_disabled,
            dialog.submitting,
            dialog.failed.then(|| t("sessionList.rename.error")),
            s.session_actions.viewport,
            {
                let scope = scope.clone();
                move |s: &mut State, event, tx| {
                    s.current_scope(&scope)
                        && with_locale(render_locale, || handle_key(s, event, tx))
                }
            },
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || cancel_rename(s, tx));
            }),
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || commit_rename(s, tx));
            }),
        ));
    }
    if let Some(dialog) = s.session_actions.delete_confirm.as_ref()
        && s.current_scope(&dialog.scope)
    {
        let scope = dialog.scope.clone();
        let render_locale = locale();
        let (title, message, cancel_label, confirm_label) = if dialog.is_bulk {
            let count = dialog.session_ids.len();
            let count_text = count.to_string();
            let msg = catalogue::format(
                render_locale,
                if count == 1 {
                    "sessionList.bulkDelete.confirmMessage.one"
                } else {
                    "sessionList.bulkDelete.confirmMessage.other"
                },
                &[("count", &count_text)],
            );
            (
                t("sessionList.bulkDelete.title"),
                msg,
                t("sessionList.bulkDelete.cancelLabel"),
                t("sessionList.bulkDelete.confirmLabel"),
            )
        } else {
            let msg = catalogue::format(
                render_locale,
                "sessionList.delete.confirmMessage",
                &[("label", dialog.label.as_str())],
            );
            (
                t("sessionList.delete.title"),
                msg,
                t("sessionList.delete.cancelLabel"),
                t("sessionList.delete.confirmLabel"),
            )
        };
        let detail = dialog
            .favorite_warning
            .then(|| t("sessionList.favorite.deleteWarning"));
        return Some(theme::delete_dialog(
            title,
            &message,
            detail,
            dialog.failed.then(|| t("sessionList.delete.error")),
            cancel_label,
            confirm_label,
            s.session_actions.viewport,
            {
                let scope = scope.clone();
                move |s: &mut State, event, tx| {
                    s.current_scope(&scope)
                        && with_locale(render_locale, || handle_key(s, event, tx))
                }
            },
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || cancel_delete(s, tx));
            }),
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || confirm_delete(s, tx));
            }),
        ));
    }
    None
}
