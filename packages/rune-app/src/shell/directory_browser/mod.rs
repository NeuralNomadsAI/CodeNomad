#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod view;

use crate::{
    State,
    backend::Backend,
    launcher, platform,
    shell::{Panels, shortcuts},
    strings::t,
    workspace,
};
use codenomad_client::{
    Receiver, bounded,
    folders::{CreatedFolder, Folder, Folders},
};
use rune::{Key, KeyEvent, Mods, Tx, edit::TextEdit};
use std::rc::Rc;

pub(crate) use view::append_overlay;

pub(crate) type SelectCallback = Rc<dyn Fn(&mut State, String, &mut Tx)>;

pub(super) const DIALOG_KEY: &str = "directory-browser";
pub(super) const PATH_FIELD: &str = "directory-browser-path";
#[cfg(test)]
pub(super) const PATH_FOCUS: &str = "directory-browser-path/value/input";
pub(super) const LIST_KEY: &str = "directory-browser-list";
pub(super) const PARENT_BUTTON: &str = "directory-browser-parent";
pub(super) const HOME_BUTTON: &str = "directory-browser-home";
pub(super) const GO_BUTTON: &str = "directory-browser-go";
pub(super) const RETRY_BUTTON: &str = "directory-browser-retry";
pub(super) const NEW_FOLDER_BUTTON: &str = "directory-browser-new-folder";
pub(super) const NEW_FOLDER_PANEL: &str = "directory-browser-new-folder-panel";
pub(super) const NEW_FOLDER_INPUT: &str = "directory-browser-new-folder-input";
#[cfg(test)]
pub(super) const NEW_FOLDER_FOCUS: &str = "directory-browser-new-folder-input/value/input";
pub(super) const NEW_FOLDER_CONFIRM: &str = "directory-browser-new-folder-confirm";
pub(super) const NEW_FOLDER_CANCEL: &str = "directory-browser-new-folder-cancel";
pub(super) const CANCEL_BUTTON: &str = "directory-browser-cancel";
pub(super) const OPEN_BUTTON: &str = "directory-browser-open";
pub(super) const UP_ROW: &str = "directory-browser-row-up";

pub(super) fn folder_row_key(index: usize) -> String {
    format!("directory-browser-row-{index}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RowSelection {
    Parent,
    Folder(usize),
}

struct InFlight {
    request_id: u64,
    connection_generation: u64,
    requested_path: Option<String>,
    input_at_request: String,
    fallback_on_error: bool,
    rx: Receiver<Result<Folders, String>>,
}

struct CreateInFlight {
    request_id: u64,
    connection_generation: u64,
    rx: Receiver<Result<CreatedFolder, String>>,
}

#[derive(Default)]
pub(crate) struct Browser {
    open: bool,
    scope: Option<Rc<()>>,
    backend: Option<Backend>,
    connection_generation: u64,
    request_id: u64,
    in_flight: Option<InFlight>,
    current_path: String,
    current_server_path: Option<String>,
    drives_sentinel: Option<String>,
    parent_path: Option<String>,
    home_path: Option<String>,
    folders: Vec<Folder>,
    path_input: TextEdit,
    selected: Option<RowSelection>,
    ignore_pointer_hover: bool,
    last_pointer_pos: Option<(f32, f32)>,
    error: Option<String>,
    create_open: bool,
    create_name: TextEdit,
    create_error: Option<String>,
    create_request_id: u64,
    create_in_flight: Option<CreateInFlight>,
    return_focus: Option<String>,
    anchor: Option<String>,
    pending_restore_focus: Option<String>,
    on_select: Option<SelectCallback>,
    viewport: (f32, f32),
}

impl Browser {
    pub(crate) fn dismiss(&mut self) {
        self.open = false;
        self.scope = None;
        self.backend = None;
        self.in_flight = None;
        self.current_path.clear();
        self.current_server_path = None;
        self.drives_sentinel = None;
        self.parent_path = None;
        self.home_path = None;
        self.folders.clear();
        self.path_input = TextEdit::new("");
        self.selected = None;
        self.ignore_pointer_hover = false;
        self.last_pointer_pos = None;
        self.error = None;
        self.create_open = false;
        self.create_name = TextEdit::new("");
        self.create_error = None;
        self.create_in_flight = None;
        self.return_focus = None;
        self.anchor = None;
        self.pending_restore_focus = None;
        self.on_select = None;
    }

    pub(super) fn dismiss_from_dialog(&mut self) {
        let restore = self.return_focus.take();
        self.dismiss();
        self.pending_restore_focus = restore;
    }

    pub(super) fn is_loading(&self) -> bool {
        self.in_flight.is_some()
    }

    pub(super) fn is_creating(&self) -> bool {
        self.create_in_flight.is_some()
    }

    pub(super) fn can_create_folder(&self) -> bool {
        !self.is_loading() && !self.is_creating() && !self.current_path.is_empty()
    }

    pub(super) fn effective_target_path(&self) -> Option<String> {
        let typed = self.path_input.text.trim();
        if !typed.is_empty() {
            if self.drives_sentinel.as_deref() == Some(typed) {
                None
            } else {
                Some(typed.to_owned())
            }
        } else if !self.current_path.is_empty() {
            Some(self.current_path.clone())
        } else {
            None
        }
    }
}

pub(super) fn blocked_by_higher_modal(s: &State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if crate::chat::authentication::open(s) {
        return true;
    }
    shortcuts::authentication_required(s)
}

fn blocked_for_open(s: &State) -> bool {
    blocked_by_higher_modal(s) || shortcuts::modal_open(s)
}

pub(crate) fn is_open(s: &State) -> bool {
    s.shell.directory_browser.open
        && s.shell
            .directory_browser
            .scope
            .as_ref()
            .is_some_and(|scope| s.current_scope(scope))
}

pub(crate) fn is_composing(s: &State) -> bool {
    is_open(s)
        && (s.shell.directory_browser.path_input.is_composing()
            || (s.shell.directory_browser.create_open
                && s.shell.directory_browser.create_name.is_composing()))
}

pub(crate) fn can_open(s: &State) -> bool {
    !blocked_by_higher_modal(s)
        && workspace::input_ready(s)
        && s.screen
            .launcher()
            .is_some_and(|l| l.connection.is_some() && !l.authentication_required && !l.pending)
}

pub(crate) fn measure(s: &mut State, [_, _, width, height]: [f32; 4], tx: &mut Tx) -> bool {
    let viewport = &mut s.shell.directory_browser.viewport;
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
        let seed = l.project.as_ref().map(|p| p.path.clone()).or_else(|| {
            let typed = l.folder.text.trim();
            (!typed.is_empty()).then(|| typed.to_owned())
        });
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
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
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
    let trimmed = s.shell.directory_browser.path_input.text.trim().to_owned();
    if trimmed.is_empty() {
        navigate(s, None, tx);
    } else {
        navigate(s, Some(trimmed), tx);
    }
}

pub(super) fn retry(s: &mut State, tx: &mut Tx) {
    if !is_open(s) {
        return;
    }
    let target = s.shell.directory_browser.effective_target_path();
    navigate(s, target, tx);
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

pub(super) fn confirm_path(s: &mut State, path: String, tx: &mut Tx) {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return;
    }
    let path = trimmed.to_owned();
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
    let trimmed = path.trim();
    let stripped = trimmed.trim_end_matches(['/', '\\']);
    if stripped.is_empty() {
        return if trimmed.starts_with('/') {
            "/".to_owned()
        } else if trimmed.starts_with('\\') {
            "\\".to_owned()
        } else {
            trimmed.to_owned()
        };
    }
    let bytes = stripped.as_bytes();
    let is_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let is_unc = trimmed.starts_with("\\\\");
    if is_drive && bytes.len() == 2 {
        return format!("{stripped}\\").to_ascii_lowercase();
    }
    if is_drive || is_unc {
        stripped.replace('/', "\\").to_ascii_lowercase()
    } else {
        stripped.to_owned()
    }
}

fn start_load(s: &mut State, path: Option<String>, fallback_on_error: bool) {
    let input_at_request = s.shell.directory_browser.path_input.text.clone();
    start_load_with_snapshot(s, path, fallback_on_error, input_at_request);
}

fn start_load_with_snapshot(
    s: &mut State,
    path: Option<String>,
    fallback_on_error: bool,
    input_at_request: String,
) {
    let Some(backend) = s.shell.directory_browser.backend.clone() else {
        return;
    };
    let connection_generation = s.shell.directory_browser.connection_generation;
    s.shell.directory_browser.request_id = s.shell.directory_browser.request_id.wrapping_add(1);
    let request_id = s.shell.directory_browser.request_id;
    let (out, rx) = bounded(1);
    let wake = s.wake.clone();
    let requested = path.clone();
    s.shell.directory_browser.error = None;
    s.shell.directory_browser.in_flight = Some(InFlight {
        request_id,
        connection_generation,
        requested_path: path.clone(),
        input_at_request,
        fallback_on_error,
        rx,
    });
    platform::spawn(async move {
        let result = backend
            .folders(requested.as_deref())
            .await
            .map_err(|err| err.to_string());
        let _ = out.send(result).await;
        wake();
    });
}

fn sort_folders(folders: &mut [Folder]) {
    folders.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.path.cmp(&b.path))
    });
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Some(target) = s.shell.directory_browser.pending_restore_focus.take() {
        if !is_open(s) && tx.focused().is_none() {
            tx.return_focus(target, tx.focus_visible());
        }
        changed = true;
    }
    if !is_open(s) {
        if s.shell.directory_browser.open {
            s.shell.directory_browser.dismiss();
            return true;
        }
        return changed;
    }
    let current_conn_gen = s
        .screen
        .launcher()
        .filter(|l| l.connection.is_some() && !l.authentication_required)
        .map(|l| l.connection_generation());
    if blocked_by_higher_modal(s)
        || current_conn_gen != Some(s.shell.directory_browser.connection_generation)
    {
        s.shell.directory_browser.dismiss();
        tx.instant();
        return true;
    }
    if let Some(create) = s.shell.directory_browser.create_in_flight.as_ref()
        && let Ok(result) = create.rx.try_recv()
    {
        let finished = s
            .shell
            .directory_browser
            .create_in_flight
            .take()
            .expect("in-flight folder creation");
        if finished.request_id == s.shell.directory_browser.create_request_id
            && finished.connection_generation == s.shell.directory_browser.connection_generation
        {
            match result {
                Ok(created) => {
                    navigate(s, Some(created.path), tx);
                    tx.focus_when_shown(PATH_FIELD, true);
                }
                Err(err) => {
                    let message = err.trim();
                    s.shell.directory_browser.create_error = Some(
                        if message.is_empty() || message.contains(char::is_control) {
                            t("directoryBrowser.createFolder.errorFallback").to_owned()
                        } else {
                            message.to_owned()
                        },
                    );
                }
            }
            tx.instant();
            changed = true;
        }
    }
    let Some(in_flight) = s.shell.directory_browser.in_flight.as_ref() else {
        return changed;
    };
    let Ok(result) = in_flight.rx.try_recv() else {
        return changed;
    };
    let finished = s
        .shell
        .directory_browser
        .in_flight
        .take()
        .expect("in-flight directory listing");
    if finished.request_id != s.shell.directory_browser.request_id
        || finished.connection_generation != s.shell.directory_browser.connection_generation
    {
        return true;
    }
    match result {
        Ok(mut listing) => {
            sort_folders(&mut listing.folders);
            let next_path = listing.absolute.unwrap_or_default();
            let browser = &mut s.shell.directory_browser;
            browser.drives_sentinel = next_path.is_empty().then(|| listing.current.clone());
            browser.current_path = next_path.clone();
            browser.current_server_path = (!next_path.is_empty()).then_some(listing.current);
            browser.parent_path = listing.parent;
            browser.home_path = listing.home;
            browser.folders = listing.folders;
            if !browser.path_input.is_composing()
                && browser.path_input.text == finished.input_at_request
            {
                browser.path_input.replace_text(&next_path);
            }
            browser.selected = None;
            browser.ignore_pointer_hover = true;
            browser.error = None;
        }
        Err(_) if finished.fallback_on_error && finished.requested_path.is_some() => {
            start_load_with_snapshot(s, None, false, finished.input_at_request);
        }
        Err(_) => {
            s.shell.directory_browser.error =
                Some(t("directoryBrowser.load.errorFallback").to_owned());
        }
    }
    tx.instant();
    true
}

fn navigable_rows(browser: &Browser) -> Vec<RowSelection> {
    let mut rows =
        Vec::with_capacity(browser.folders.len() + usize::from(browser.parent_path.is_some()));
    if browser.parent_path.is_some() {
        rows.push(RowSelection::Parent);
    }
    for index in 0..browser.folders.len() {
        rows.push(RowSelection::Folder(index));
    }
    rows
}

fn row_key(selection: &RowSelection) -> String {
    match selection {
        RowSelection::Parent => UP_ROW.to_owned(),
        RowSelection::Folder(index) => folder_row_key(*index),
    }
}

fn move_selection(s: &mut State, delta: isize, tx: &mut Tx) {
    let rows = navigable_rows(&s.shell.directory_browser);
    if rows.is_empty() {
        s.shell.directory_browser.selected = None;
        return;
    }
    let next_index = match s
        .shell
        .directory_browser
        .selected
        .as_ref()
        .and_then(|sel| rows.iter().position(|item| item == sel))
    {
        Some(current) => (current as isize + delta).rem_euclid(rows.len() as isize) as usize,
        None if delta >= 0 => 0,
        None => rows.len() - 1,
    };
    let next = rows[next_index].clone();
    let key = row_key(&next);
    s.shell.directory_browser.selected = Some(next);
    s.shell.directory_browser.ignore_pointer_hover = true;
    tx.scroll_into_view_in(LIST_KEY, key);
}

fn select_edge(s: &mut State, last: bool, tx: &mut Tx) {
    let rows = navigable_rows(&s.shell.directory_browser);
    let next = if last { rows.last() } else { rows.first() }.cloned();
    if let Some(selection) = next {
        let key = row_key(&selection);
        s.shell.directory_browser.selected = Some(selection);
        s.shell.directory_browser.ignore_pointer_hover = true;
        tx.scroll_into_view_in(LIST_KEY, key);
    }
}

fn activate_selection(s: &mut State, tx: &mut Tx) -> bool {
    let Some(selection) = s.shell.directory_browser.selected.clone() else {
        return false;
    };
    match selection {
        RowSelection::Parent => {
            if let Some(parent) = s.shell.directory_browser.parent_path.clone() {
                navigate(s, Some(parent), tx);
                return true;
            }
            false
        }
        RowSelection::Folder(index) => {
            if let Some(folder) = s.shell.directory_browser.folders.get(index) {
                let path = folder.path.clone();
                navigate(s, Some(path), tx);
                return true;
            }
            false
        }
    }
}

pub(crate) fn handle_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !is_open(s) || is_composing(s) || blocked_by_higher_modal(s) {
        return false;
    }
    if s.shell.directory_browser.create_open {
        if event.key == Key::Escape && event.mods == Mods::default() {
            if !tx.key_repeat() {
                cancel_create_folder(s, tx);
            }
            return true;
        }
        return false;
    }
    if event.key == Key::Escape && event.mods == Mods::default() {
        if !tx.key_repeat() {
            close(s, tx);
        }
        return true;
    }
    if event.mods != Mods::default() {
        return false;
    }
    match event.key {
        Key::Down => {
            move_selection(s, 1, tx);
            true
        }
        Key::Up => {
            move_selection(s, -1, tx);
            true
        }
        Key::Home if !tx.focus_within(PATH_FIELD) => {
            select_edge(s, false, tx);
            true
        }
        Key::End if !tx.focus_within(PATH_FIELD) => {
            select_edge(s, true, tx);
            true
        }
        Key::Enter
            if !matches!(
                tx.focused(),
                Some(
                    "close"
                        | PARENT_BUTTON
                        | HOME_BUTTON
                        | GO_BUTTON
                        | RETRY_BUTTON
                        | NEW_FOLDER_BUTTON
                        | CANCEL_BUTTON
                        | OPEN_BUTTON
                )
            ) =>
        {
            if !tx.key_repeat() {
                let typed = s.shell.directory_browser.path_input.text.trim();
                let edited = typed != s.shell.directory_browser.current_path.as_str();
                if edited || s.shell.directory_browser.selected.is_none() {
                    submit_path_input(s, tx);
                } else {
                    activate_selection(s, tx);
                }
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
pub(super) fn set_path_input_for_test(s: &mut State, path: &str) {
    s.shell.directory_browser.path_input.replace_text(path);
}

#[cfg(test)]
pub(super) fn set_create_name_for_test(s: &mut State, name: &str) {
    s.shell.directory_browser.create_name.replace_text(name);
}

#[cfg(test)]
pub(super) fn current_path_for_test(s: &State) -> &str {
    &s.shell.directory_browser.current_path
}
