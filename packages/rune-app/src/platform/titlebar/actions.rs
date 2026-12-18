use crate::{State, platform::close_reason, workspace};
use rune::Tx;
use rune_theme_codenomad::shell;

fn close_window_with_cause(s: &mut State, tx: &mut Tx, cause: close_reason::CloseCause) {
    close_reason::arm(cause);
    if matches!(
        (s.titlebar_menu.hooks.close_request)(s, tx),
        shell::CloseResponse::Close
    ) {
        tx.close_window();
    }
}

pub(super) fn close_from_menu(s: &mut State, tx: &mut Tx) {
    close_window_with_cause(s, tx, close_reason::CloseCause::MenuClose);
}

pub(super) fn close_from_accelerator(s: &mut State, tx: &mut Tx) {
    close_window_with_cause(s, tx, close_reason::CloseCause::AcceleratorClose);
}

pub(super) fn send_edit_key(
    s: &mut State,
    anchor: String,
    path: String,
    key: rune::KeyEvent,
    tx: &mut Tx,
) {
    let scope = s.input_scope.clone();
    tx.focus(anchor, false);
    tx.read_elements(move |_: &mut State, _, tx| {
        // The menu's focus return and the editor's focus must settle before routing the key.
        tx.read_elements(move |s: &mut State, elements, tx| {
            if s.current_scope(&scope) && elements.iter().any(|el| el.path == path && el.focused) {
                tx.send_key(key);
            }
        });
    });
}

pub(super) fn can_reload_view(s: &State) -> bool {
    workspace::active_session(s).is_some()
        || s.screen.launcher().is_some_and(|l| l.connection.is_some())
        || s.commands.is_some()
        || s.phase == crate::Phase::Failed
}

pub(super) fn reload_view(s: &mut State, force: bool, tx: &mut Tx) {
    if !can_reload_view(s) {
        return;
    }
    if force && s.screen.launcher().is_some_and(|l| l.connection.is_some()) {
        s.revision = s.revision.wrapping_add(1);
        (s.titlebar_menu.hooks.menu.refresh_settings)(s);
        if let Some(a) = s.agent.as_mut() {
            a.refresh_controls();
        }
    }
    if let Some(id) = workspace::active_session(s).map(str::to_owned) {
        crate::launcher::reload_session(s, id, tx);
        crate::launcher::refresh_projects(s);
    } else if s.commands.is_some() || s.phase == crate::Phase::Failed {
        crate::retry_connection(s, tx);
    } else {
        crate::launcher::list(s, false);
        crate::launcher::refresh_projects(s);
        tx.instant();
    }
}

pub(super) fn new_window(_: &mut State, _: &mut Tx) {
    if cfg!(test) || shell::is_headless() {
        return;
    }
    if let Err(error) = crate::platform::launch::spawn_window("--new-window", true, None) {
        eprintln!("[startup] could not open a window: {error}");
    }
}

pub(super) fn minimize(_: &mut State, tx: &mut Tx) {
    tx.minimize();
}
