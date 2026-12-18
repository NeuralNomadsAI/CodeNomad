use super::{CloseDialog, actions};
use crate::{
    State, launcher, screen,
    shell::{Panels, blocked_by_higher_modal},
    strings::{locale, t, with_locale},
    workspace,
};
use rune::{El, Key, KeyEvent, Mods, Tx};
use rune_theme_codenomad::shell::temporary_close as theme;

pub(super) fn close_dialog_open(s: &State) -> bool {
    s.temporary
        .dialog
        .as_ref()
        .is_some_and(|dialog| s.current_scope(&dialog.scope))
}

pub(crate) fn is_open(s: &State) -> bool {
    close_dialog_open(s) || launcher::clone::is_open(s) || launcher::disconnected::is_open(s)
}

pub(crate) fn dismiss_for_tab(s: &mut State, tab_key: &str) {
    if s.temporary
        .dialog
        .as_ref()
        .is_some_and(|dialog| dialog.tab_key == tab_key)
    {
        s.temporary.dialog = None;
    }
}

pub(crate) fn measure(s: &mut State, [_, _, width, height]: [f32; 4], tx: &mut Tx) -> bool {
    let viewport = &mut s.temporary.viewport;
    if *viewport != (width, height) {
        *viewport = (width, height);
        if is_open(s) {
            tx.instant();
        }
        true
    } else {
        false
    }
}

pub(super) fn open_dialog(
    s: &mut State,
    tab_key: &str,
    captured_focus: Option<String>,
    tx: &mut Tx,
) -> bool {
    if is_open(s) || blocked_by_higher_modal(s) {
        return false;
    }
    let return_focus = captured_focus.or_else(|| actions::capture_return_focus(s, tab_key, tx));
    Panels::dismiss_outside(s, tx);
    let scope = s.input_scope.clone();
    s.temporary.dialog = Some(Box::new(CloseDialog {
        scope,
        tab_key: tab_key.to_owned(),
        return_focus,
    }));
    tx.focus_when_shown(theme::CANCEL, true);
    tx.instant();
    true
}

fn close_dialog_with_focus(s: &mut State, tx: &mut Tx) {
    let target = s.temporary.dialog.take().and_then(|dialog| {
        dialog
            .return_focus
            .or_else(|| Some(format!("t-{}", dialog.tab_key)))
    });
    if let Some(target) = target {
        tx.return_focus(target, tx.focus_visible());
    }
    tx.instant();
}

pub(crate) fn cancel(s: &mut State, tx: &mut Tx) {
    if !close_dialog_open(s) || s.temporary.in_flight() {
        return;
    }
    close_dialog_with_focus(s, tx);
}

pub(super) fn choose_keep(s: &mut State, tx: &mut Tx) {
    if !close_dialog_open(s) || s.temporary.in_flight() {
        return;
    }
    let Some(tab_key) = s.temporary.dialog.as_ref().map(|d| d.tab_key.clone()) else {
        return;
    };
    s.temporary.dialog = None;
    let Some(info) = workspace::temporary_tab_info(s, &tab_key) else {
        let _ = workspace::close_after_keep(s, &tab_key, tx);
        return;
    };
    let _ = actions::start_keep(s, info, true, tx);
}

pub(super) fn choose_discard(s: &mut State, tx: &mut Tx) {
    if !close_dialog_open(s) || s.temporary.in_flight() {
        return;
    }
    let Some(dialog) = s.temporary.dialog.take() else {
        return;
    };
    actions::start_discard(s, &dialog.tab_key, false, dialog.return_focus, tx);
}

pub(crate) fn handle_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if launcher::disconnected::handle_key(s, event, tx) {
        return true;
    }
    if launcher::clone::handle_key(s, event, tx) {
        return true;
    }
    if !close_dialog_open(s) || blocked_by_higher_modal(s) {
        return false;
    }
    if event.key == Key::Escape && event.mods == Mods::default() {
        if !tx.key_repeat() {
            cancel(s, tx);
        }
        return true;
    }
    if event.key == Key::Enter && event.mods == Mods::default() {
        if !tx.key_repeat() {
            match tx.focused() {
                Some(theme::KEEP) => choose_keep(s, tx),
                Some(theme::DISCARD) => choose_discard(s, tx),
                _ => cancel(s, tx),
            }
        }
        return true;
    }
    false
}

pub(crate) fn overlay(s: &State) -> Vec<El> {
    let mut layers = Vec::new();
    if close_dialog_open(s)
        && !blocked_by_higher_modal(s)
        && let Some(dialog) = s.temporary.dialog.as_ref()
    {
        let scope = dialog.scope.clone();
        let render_locale = locale();
        use rune_theme_codenomad::window_control::{CloseKind, close_button};
        let close_control = close_button(
            CloseKind::Window,
            t("toastHistory.close"),
            screen::action_tx(&scope, cancel),
        )
        .key(theme::CLOSE);
        let key_scope = scope.clone();
        layers.push(theme::dialog(
            t("temporaryInstance.close.title"),
            t("temporaryInstance.close.message"),
            close_control,
            t("temporaryInstance.close.cancel"),
            t("temporaryInstance.close.keep"),
            t("temporaryInstance.close.discard"),
            s.temporary.in_flight(),
            s.temporary.viewport,
            move |s: &mut State, event, tx| {
                s.current_scope(&key_scope)
                    && with_locale(render_locale, || handle_key(s, event, tx))
            },
            screen::action_tx(&scope, cancel),
            screen::action_tx(&scope, choose_keep),
            screen::action_tx(&scope, choose_discard),
        ));
    }
    if let Some(clone) = launcher::clone::overlay(s, s.temporary.viewport) {
        layers.push(clone);
    }
    if let Some(disconnected) = launcher::disconnected::overlay(s, s.temporary.viewport) {
        layers.push(disconnected);
    }
    layers
}
