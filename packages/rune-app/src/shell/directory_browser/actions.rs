use super::{
    CreateInFlight, LIST_KEY, NEW_FOLDER_BUTTON, NEW_FOLDER_INPUT, PATH_FIELD, SelectCallback,
    can_open, is_open, loading::start_load,
};
use crate::{
    State, launcher, platform,
    shell::{Panels, blocked_by_higher_modal, shortcuts},
    strings::t,
};
use codenomad_client::bounded;
use rune::{Tx, edit::TextEdit};

fn blocked_for_open(s: &State) -> bool {
    blocked_by_higher_modal(s) || shortcuts::modal_open(s)
}

pub(crate) fn open(s: &mut State, initial_path: Option<String>, tx: &mut Tx) -> bool {
    open_with_callback(s, initial_path, None, None, tx)
}

pub(crate) fn open_with_return_focus(
    s: &mut State,
    initial_path: Option<String>,
    return_focus: Option<String>,
    tx: &mut Tx,
) -> bool {
    open_with_callback(s, initial_path, return_focus, None, tx)
}

pub(crate) fn open_with_callback(
    s: &mut State,
    initial_path: Option<String>,
    explicit_return: Option<String>,
    on_select: Option<SelectCallback>,
    tx: &mut Tx,
) -> bool {
    if is_open(s) || blocked_for_open(s) || !can_open(s) {
        return false;
    }
    let Some((backend, connection_generation, default_seed)) = s.screen.launcher().and_then(|l| {
        let backend = l.connection.clone()?;
        let seed = l
            .project
            .as_ref()
            .map(|p| p.path.clone())
            .or_else(|| (!l.folder.text.trim().is_empty()).then(|| l.folder.text.clone()));
        Some((backend, l.connection_generation(), seed))
    }) else {
        return false;
    };
    let return_focus = if explicit_return.is_some() {
        explicit_return
    } else {
        let prior = tx
            .focused()
            .filter(|key| !key.starts_with("command-palette-"))
            .map(str::to_owned);
        let floating_fallback = if s.shell.floating_sessions().is_some() {
            Some("sessions-panel-toggle".to_owned())
        } else if s.shell.has_floating() {
            Some("right-panel-toggle".to_owned())
        } else {
            None
        };
        match floating_fallback {
            Some(toggle_key) => Some(toggle_key),
            None => prior,
        }
    };
    let anchor = if on_select.is_none() && crate::shell::launcher_replaces_project(s) {
        s.screen.launcher().map(|l| match &l.saved_server {
            Some(server) => format!("launcher-saved-server-{}-row", server.profile.id),
            None => "browse-row".to_owned(),
        })
    } else {
        None
    };
    Panels::dismiss_outside(s, tx);
    let scope = s.input_scope.clone();
    let seed = initial_path
        .filter(|p| !p.trim().is_empty())
        .or(default_seed);
    let browser = &mut s.shell.directory_browser;
    browser.dismiss();
    browser.open = true;
    browser.scope = Some(scope);
    browser.backend = Some(backend);
    browser.connection_generation = connection_generation;
    browser.path_input = TextEdit::new(seed.as_deref().unwrap_or(""));
    browser.path_input.focused = true;
    browser.ignore_pointer_hover = true;
    browser.return_focus = return_focus;
    browser.anchor = anchor;
    browser.on_select = on_select;
    let fallback_on_error = seed.is_some();
    start_load(s, seed, fallback_on_error);
    tx.scroll_to_instant(LIST_KEY, 0.0, 0.0);
    tx.focus_when_shown(PATH_FIELD, true);
    tx.instant();
    true
}

pub(crate) fn close(s: &mut State, tx: &mut Tx) {
    if !is_open(s) {
        return;
    }
    let target = s.shell.directory_browser.return_focus.take();
    s.shell.directory_browser.dismiss();
    if let Some(target) = target {
        tx.return_focus(target, tx.focus_visible());
    }
    tx.instant();
}

pub(super) fn navigate(s: &mut State, path: Option<String>, tx: &mut Tx) {
    if !is_open(s) {
        return;
    }
    let browser = &mut s.shell.directory_browser;
    browser.selected = None;
    browser.ignore_pointer_hover = true;
    browser.error = None;
    browser.create_open = false;
    browser.create_name = TextEdit::new("");
    browser.create_error = None;
    browser.create_in_flight = None;
    start_load(s, path, false);
    tx.scroll_to_instant(LIST_KEY, 0.0, 0.0);
    tx.instant();
}

fn is_valid_folder_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.starts_with('~')
        && !name.contains(['/', '\\', '\0'])
}

pub(super) fn open_create_folder(s: &mut State, tx: &mut Tx) {
    if !is_open(s) || !s.shell.directory_browser.can_create_folder() {
        return;
    }
    let browser = &mut s.shell.directory_browser;
    browser.create_open = true;
    browser.create_name = TextEdit::new("");
    browser.create_error = None;
    tx.focus_when_shown(NEW_FOLDER_INPUT, true);
    tx.instant();
}

pub(super) fn cancel_create_folder(s: &mut State, tx: &mut Tx) {
    if !is_open(s)
        || !s.shell.directory_browser.create_open
        || s.shell.directory_browser.is_creating()
    {
        return;
    }
    let browser = &mut s.shell.directory_browser;
    browser.create_open = false;
    browser.create_name = TextEdit::new("");
    browser.create_error = None;
    tx.return_focus(NEW_FOLDER_BUTTON, tx.focus_visible());
    tx.instant();
}

pub(super) fn submit_create_folder(s: &mut State, tx: &mut Tx) {
    if !is_open(s)
        || !s.shell.directory_browser.create_open
        || !s.shell.directory_browser.can_create_folder()
    {
        return;
    }
    let name = s.shell.directory_browser.create_name.text.trim().to_owned();
    if !is_valid_folder_name(&name) {
        s.shell.directory_browser.create_error = Some(format!(
            "{} {}",
            t("directoryBrowser.createFolder.invalidNameMessage"),
            t("directoryBrowser.createFolder.invalidNameDetail"),
        ));
        tx.instant();
        return;
    }
    let Some(backend) = s.shell.directory_browser.backend.clone() else {
        return;
    };
    let parent = s
        .shell
        .directory_browser
        .current_server_path
        .clone()
        .or_else(|| {
            (!s.shell.directory_browser.current_path.is_empty())
                .then(|| s.shell.directory_browser.current_path.clone())
        });
    let connection_generation = s.shell.directory_browser.connection_generation;
    s.shell.directory_browser.create_request_id =
        s.shell.directory_browser.create_request_id.wrapping_add(1);
    let request_id = s.shell.directory_browser.create_request_id;
    let (out, rx) = bounded(1);
    let wake = s.wake.clone();
    s.shell.directory_browser.create_error = None;
    s.shell.directory_browser.create_in_flight = Some(CreateInFlight {
        request_id,
        connection_generation,
        rx,
    });
    platform::spawn(async move {
        let result = backend
            .create_folder(parent.as_deref(), &name)
            .await
            .map_err(|err| err.to_string());
        let _ = out.send(result).await;
        wake();
    });
    tx.instant();
}

pub(super) fn submit_path_input(s: &mut State, tx: &mut Tx) {
    if !is_open(s) {
        return;
    }
    let path = &s.shell.directory_browser.path_input.text;
    let target = (!path.trim().is_empty()).then(|| path.clone());
    navigate(s, target, tx);
}

pub(super) fn retry(s: &mut State, tx: &mut Tx) {
    if is_open(s)
        && let Some(error) = s.shell.directory_browser.error.take()
    {
        navigate(s, error.requested_path, tx);
    }
}

pub(super) fn confirm_current(s: &mut State, tx: &mut Tx) {
    if !is_open(s) {
        return;
    }
    let Some(path) = s.shell.directory_browser.effective_target_path() else {
        return;
    };
    confirm_path(s, path, tx);
}

fn confirm_path(s: &mut State, path: String, tx: &mut Tx) {
    if path.trim().is_empty() {
        return;
    }
    let callback = s.shell.directory_browser.on_select.take();
    let return_focus = s.shell.directory_browser.return_focus.take();
    s.shell.directory_browser.dismiss();
    if let Some(callback) = callback {
        callback(s, path, tx);
        if let Some(target) = return_focus {
            tx.return_focus(target, tx.focus_visible());
        }
    } else if !open_workspace_folder(s, &path, tx)
        && let Some(target) = return_focus
    {
        tx.return_focus(target, tx.focus_visible());
    }
    tx.instant();
}

pub(crate) fn open_workspace_folder(s: &mut State, path: &str, tx: &mut Tx) -> bool {
    if s.screen.launcher().is_some_and(|l| l.pending) {
        return false;
    }
    launcher::choose_project(s, path, tx);
    s.screen.launcher().is_some_and(|l| l.pending)
}

pub(crate) fn normalize_folder_key(path: &str) -> String {
    if path.trim().is_empty() {
        return String::new();
    }
    let bytes = path.as_bytes();
    let is_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if is_drive || path.starts_with("\\\\") {
        let stripped = path.trim_end_matches(['/', '\\']);
        if stripped.is_empty() {
            return "\\".to_owned();
        }
        if is_drive && stripped.len() == 2 {
            return format!("{stripped}\\").to_ascii_lowercase();
        }
        stripped.replace('/', "\\").to_ascii_lowercase()
    } else {
        let stripped = path.trim_end_matches('/');
        if stripped.is_empty() {
            return "/".to_owned();
        }
        stripped.to_owned()
    }
}
