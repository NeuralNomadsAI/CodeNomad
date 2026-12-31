#[cfg(test)]
mod tests;

use crate::{
    State, screen,
    shell::{blocked_by_higher_modal, shortcuts},
    strings::{locale, t, with_locale},
    workspace,
};
use rune::{El, Key, KeyEvent, Mods, Tx, edit::TextEdit};
use rune_theme_codenomad::{form_controls, layout, shell::tab_rename as theme};
use std::rc::Rc;

const INPUT_KEY: &str = "tab-rename-input";
const FOCUS: &str = "tab-rename-input/value/input";
const INPUT_AUTOFILL: rune::Autofill = rune::Autofill::Off;
const CLOSE_KEY: &str = "tab-rename-close";
const CANCEL_KEY: &str = "tab-rename-cancel";

enum DeviceRename {
    Tab(String),
    Recent(String),
}

#[derive(Default)]
pub(crate) struct Rename {
    open: bool,
    scope: Option<Rc<()>>,
    tab_key: Option<String>,
    target_folder: Option<String>,
    device: Option<DeviceRename>,
    input: TextEdit,
    return_focus: Option<String>,
    viewport: (f32, f32),
}

impl Rename {
    pub(crate) const fn open_for_device_fn(
        &self,
    ) -> fn(&mut State, &str, Option<String>, &str, String, &mut Tx) {
        open_for_device
    }

    pub(crate) const fn open_for_folder_fn(
        &self,
    ) -> fn(&mut State, &str, &str, Option<String>, &mut Tx) -> bool {
        open_for_folder
    }

    pub(crate) fn dismiss(&mut self) {
        self.open = false;
        self.scope = None;
        self.tab_key = None;
        self.target_folder = None;
        self.device = None;
        self.input = TextEdit::new("");
        self.return_focus = None;
    }
}

pub(crate) fn is_open(s: &State) -> bool {
    s.tab_rename.open
        && s.tab_rename
            .scope
            .as_ref()
            .is_some_and(|scope| s.current_scope(scope))
}

pub(crate) fn is_composing(s: &State) -> bool {
    is_open(s) && s.tab_rename.input.is_composing()
}

pub(crate) fn measure(s: &mut State, [_, _, width, height]: [f32; 4], tx: &mut Tx) -> bool {
    let viewport = &mut s.tab_rename.viewport;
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

fn blocked_for_open(s: &State) -> bool {
    blocked_by_higher_modal(s) || shortcuts::modal_open(s)
}

pub(crate) fn can_rename_active(s: &State) -> bool {
    workspace::active_workspace(s).is_some()
}

#[cfg(test)]
pub(crate) fn open_active(s: &mut State, tx: &mut Tx) -> bool {
    open_active_with_return_focus(s, None, tx)
}

pub(crate) fn open_active_with_return_focus(
    s: &mut State,
    return_focus: Option<String>,
    tx: &mut Tx,
) -> bool {
    let Some((tab_key, _)) = workspace::active_workspace(s) else {
        return false;
    };
    let tab_key = tab_key.to_owned();
    open_for_tab_with_return_focus(s, &tab_key, return_focus, tx)
}

pub(crate) fn open_for_tab(s: &mut State, tab_key: &str, tx: &mut Tx) -> bool {
    open_for_tab_with_return_focus(s, tab_key, None, tx)
}

pub(crate) fn open_for_tab_with_return_focus(
    s: &mut State,
    tab_key: &str,
    explicit_return: Option<String>,
    tx: &mut Tx,
) -> bool {
    if is_open(s) || blocked_for_open(s) {
        return false;
    }
    let Some(initial) = workspace::tab_rename_seed(s, tab_key) else {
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
        match (prior.as_deref(), floating_fallback) {
            (Some(theme::TRIGGER), _) => prior,
            (_, Some(toggle_key)) => Some(toggle_key),
            _ => Some(super::tab_strip::tab_return_focus(s, prior, tab_key)),
        }
    };
    super::Panels::dismiss_outside(s, tx);
    let mut input = TextEdit::new(&initial);
    input.set_selection(0, initial.len());
    input.focused = true;
    let scope = s.input_scope.clone();
    let rename = &mut s.tab_rename;
    rename.open = true;
    rename.scope = Some(scope);
    rename.tab_key = Some(tab_key.to_owned());
    rename.device = s.workspace.as_ref().and_then(|ui| {
        ui.device_history_key(
            tab_key,
            crate::launcher::device_tabs::paired(s.screen.launcher()?),
        )
        .map(DeviceRename::Tab)
    });
    rename.target_folder = None;
    rename.input = input;
    rename.return_focus = return_focus;
    tx.focus_when_shown(FOCUS, true);
    tx.instant();
    true
}

fn open_for_device(
    s: &mut State,
    key: &str,
    tab: Option<String>,
    initial: &str,
    focus: String,
    tx: &mut Tx,
) {
    if open_for_folder(s, key, initial, Some(focus), tx) {
        s.tab_rename.tab_key = tab;
        s.tab_rename.target_folder = None;
        s.tab_rename.device = Some(DeviceRename::Recent(key.to_owned()));
    }
}

pub(crate) fn open_for_folder(
    s: &mut State,
    folder: &str,
    initial_name: &str,
    return_focus: Option<String>,
    tx: &mut Tx,
) -> bool {
    if is_open(s) || blocked_for_open(s) || folder.trim().is_empty() {
        return false;
    }
    super::Panels::dismiss_outside(s, tx);
    let mut input = TextEdit::new(initial_name);
    input.set_selection(0, initial_name.len());
    input.focused = true;
    let tab_key = workspace::open_tab_for_folder(s, folder);
    let scope = s.input_scope.clone();
    let rename = &mut s.tab_rename;
    rename.open = true;
    rename.scope = Some(scope);
    rename.tab_key = tab_key;
    rename.device = None;
    rename.target_folder = rename.tab_key.is_none().then(|| folder.to_owned());
    rename.input = input;
    rename.return_focus = return_focus;
    tx.focus_when_shown(FOCUS, true);
    tx.instant();
    true
}

fn close_with_focus(s: &mut State, tx: &mut Tx) {
    let return_focus = s.tab_rename.return_focus.take();
    let target = match s.tab_rename.tab_key.as_deref() {
        Some(key) => Some(super::tab_strip::tab_return_focus(s, return_focus, key)),
        None => return_focus,
    };
    s.tab_rename.dismiss();
    if let Some(target) = target {
        tx.return_focus(target, tx.focus_visible());
    }
    tx.instant();
}

pub(crate) fn cancel(s: &mut State, tx: &mut Tx) {
    if !is_open(s) {
        return;
    }
    close_with_focus(s, tx);
}

pub(crate) fn commit(s: &mut State, tx: &mut Tx) {
    if !is_open(s) {
        return;
    }
    let name = workspace::Workspace::sanitize_project_name(&s.tab_rename.input.text);
    let from_device_menu = matches!(s.tab_rename.device, Some(DeviceRename::Recent(_)));
    if let Some(DeviceRename::Recent(key) | DeviceRename::Tab(key)) = s.tab_rename.device.take() {
        crate::launcher::device_tabs::rename(s, &key, name.as_deref().unwrap_or_default());
    }
    if let Some(tab_key) = s.tab_rename.tab_key.clone() {
        workspace::rename_tab(s, &tab_key, name.as_deref().unwrap_or_default());
        if !from_device_menu {
            crate::launcher::persist_tab_name(s, &tab_key, name.as_deref());
        }
    } else if let Some(folder) = s.tab_rename.target_folder.clone() {
        let Some(name) = name else {
            return;
        };
        crate::launcher::rename_recent(s, &folder, &name);
    }
    close_with_focus(s, tx);
}

pub(crate) fn handle_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !is_open(s) || is_composing(s) || blocked_by_higher_modal(s) {
        return false;
    }
    if event.key == Key::Escape && event.mods == Mods::default() {
        if !tx.key_repeat() {
            cancel(s, tx);
        }
        return true;
    }
    if event.key == Key::Enter
        && event.mods == Mods::default()
        && !matches!(tx.focused(), Some(CLOSE_KEY | CANCEL_KEY))
    {
        if !tx.key_repeat() {
            commit(s, tx);
        }
        return true;
    }
    false
}

pub(crate) fn overlay(s: &State) -> Option<El> {
    if !is_open(s) || blocked_by_higher_modal(s) {
        return None;
    }
    let rename = &s.tab_rename;
    let scope = rename
        .scope
        .clone()
        .unwrap_or_else(|| s.input_scope.clone());
    let render_locale = locale();
    let input = form_controls::build_text_input(
        layout::hinted_field(&rename.input, t("projectRenameDialog.input.placeholder"))
            .label(t("projectRenameDialog.input.label"))
            .autofill(INPUT_AUTOFILL)
            .on_edit({
                let scope = scope.clone();
                move |s: &mut State| {
                    if s.current_scope(&scope) {
                        &mut s.tab_rename.input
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
    .key(INPUT_KEY);
    use rune_theme_codenomad::window_control::{CloseKind, close_button};
    let close_control = close_button(
        CloseKind::Window,
        t("toastHistory.close"),
        screen::action_tx(&scope, cancel),
    )
    .key(CLOSE_KEY);
    let key_scope = scope.clone();
    Some(theme::dialog(
        t("projectRenameDialog.title"),
        t("projectRenameDialog.input.label"),
        input,
        close_control,
        t("projectRenameDialog.actions.cancel"),
        t("projectRenameDialog.actions.rename"),
        rename.viewport,
        move |s: &mut State, event, tx| {
            s.current_scope(&key_scope) && with_locale(render_locale, || handle_key(s, event, tx))
        },
        screen::action_tx(&scope, cancel),
        screen::action_tx(&scope, commit),
    ))
}
