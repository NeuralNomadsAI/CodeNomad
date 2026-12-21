mod actions;
mod input;
mod loading;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod view;

use crate::{State, backend::Backend, shell::blocked_by_higher_modal, workspace};
use codenomad_client::{
    Receiver,
    folders::{CreatedFolder, Folder, Folders},
};
use rune::{Tx, edit::TextEdit};
use std::rc::Rc;

pub(in crate::shell) use crate::launcher::recent::normalize_folder_key;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(in crate::shell::directory_browser) use actions::open_with_callback;
pub(crate) use actions::{open, open_with_return_focus, open_workspace_folder};
pub(crate) use input::handle_key;
pub(crate) use loading::poll;
pub(crate) use view::append_overlay;

type SelectCallback = Rc<dyn Fn(&mut State, String, &mut Tx)>;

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
pub(super) const NEW_FOLDER_ERROR: &str = "directory-browser-new-folder-error";
pub(super) const NEW_FOLDER_ACTIONS: &str = "directory-browser-new-folder-actions";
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

struct LoadError {
    requested_path: Option<String>,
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
    error: Option<LoadError>,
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
    pub(crate) fn is_open(&self, scope: &Rc<()>) -> bool {
        self.open
            && self
                .scope
                .as_ref()
                .is_some_and(|owner| Rc::ptr_eq(owner, scope))
    }

    pub(crate) const fn open_fn(&self) -> fn(&mut State, Option<String>, &mut Tx) -> bool {
        actions::open
    }

    pub(crate) const fn open_with_callback_fn(
        &self,
    ) -> fn(
        &mut State,
        Option<String>,
        Option<String>,
        Option<Rc<dyn Fn(&mut State, String, &mut Tx)>>,
        &mut Tx,
    ) -> bool {
        actions::open_with_callback
    }

    pub(crate) const fn close_fn(&self) -> fn(&mut State, &mut Tx) {
        actions::close
    }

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
        let typed = self.path_input.text.as_str();
        if !typed.trim().is_empty() {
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

pub(crate) fn is_open(s: &State) -> bool {
    s.shell.directory_browser.is_open(&s.input_scope)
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
