pub(super) mod actions;
pub(crate) mod behavior;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod behavior_tests;
mod commands;
mod export;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod file_tests;
mod files;
mod import;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod p0_tests;
mod search;
#[cfg(test)]
mod search_tests;
#[cfg(test)]
mod target_tests;
mod targets;
#[cfg(test)]
mod tests;
mod view;

use super::blocked_by_higher_modal;
use crate::{State, settings, workspace};
use rune::{Key, KeyEvent, Mods, Tx, edit::TextEdit};
use rune_theme_codenomad::{floating_window::FloatingWindow, shell::command_palette as theme};
use targets::{EntryId, Selection, default_selection, resolve_selection, visible_entries};

pub(crate) use actions::{run_compact, run_redo, run_remove_technical_parts, run_undo};
pub(crate) use view::{overlay, trigger};

/// Whether Undo, Redo and cleanup are offered.
#[cfg(test)]
pub(crate) fn history_writes(s: &State) -> [bool; 3] {
    [
        actions::can_undo(s),
        actions::can_redo(s),
        actions::can_prune(s),
    ]
}

const FIELD: &str = "command-palette-query";
const FOCUS: &str = "command-palette-query/value/input";
const CLOSE_KEY: &str = "command-palette-close";

pub(super) fn item_key(id: &str) -> String {
    format!("command-palette-item-{id}")
}

#[derive(Default)]
pub(crate) struct Palette {
    open: bool,
    scope: Option<std::rc::Rc<()>>,
    query: TextEdit,
    query_generation: u64,
    selected: Selection,
    files: files::FileSearch,
    ignore_pointer_hover: bool,
    last_pointer_pos: Option<(f32, f32)>,
    return_focus: Option<String>,
    viewport: (f32, f32),
    floating: FloatingWindow,
    actions: actions::Host,
    export: Option<Box<export::Dialog>>,
    import: Option<Box<import::Dialog>>,
}

impl Palette {
    pub(crate) fn dismiss(&mut self) {
        self.open = false;
        self.scope = None;
        self.query = TextEdit::new("");
        self.query_generation = self.query_generation.wrapping_add(1);
        self.selected = Selection::Pending;
        self.files.reset();
        self.ignore_pointer_hover = false;
        self.last_pointer_pos = None;
        self.return_focus = None;
        self.floating.reset();
        self.actions.dismiss_confirm();
        self.export = None;
        self.import = None;
    }

    #[cfg(test)]
    pub(crate) fn query_text(&self) -> &str {
        &self.query.text
    }

    #[cfg(test)]
    pub(in crate::shell) fn query_for_test(&mut self, text: &str) {
        self.query = TextEdit::new(text);
        self.query_generation = self.query_generation.wrapping_add(1);
        self.selected = Selection::Pending;
        self.files.reset();
    }

    #[cfg(test)]
    pub(super) fn selected_command_id(&self) -> Option<&'static str> {
        match &self.selected {
            Selection::Pinned(EntryId::Command(id)) => Some(id),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn selected_session_target(&self) -> Option<&workspace::SessionTarget> {
        match &self.selected {
            Selection::Pinned(EntryId::Session(target)) => Some(target),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn selected_file_path(&self) -> Option<&str> {
        match &self.selected {
            Selection::Pinned(EntryId::File(file)) => Some(file.path()),
            _ => None,
        }
    }
}

pub(super) fn palette_open(s: &State) -> bool {
    s.command_palette.open
        && s.command_palette
            .scope
            .as_ref()
            .is_some_and(|scope| s.current_scope(scope))
}

pub(super) fn prune_confirm_open(s: &State) -> bool {
    s.command_palette
        .actions
        .prune_confirm
        .as_ref()
        .is_some_and(|c| s.current_scope(&c.scope))
}

pub(crate) fn is_open(s: &State) -> bool {
    palette_open(s)
        || prune_confirm_open(s)
        || s.command_palette.export.is_some()
        || s.command_palette.import.is_some()
}

pub(crate) fn is_composing(s: &State) -> bool {
    palette_open(s) && s.command_palette.query.is_composing()
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    files::poll(s, tx) | actions::poll(s, tx) | export::poll(s, tx) | import::poll(s, tx)
}

pub(crate) fn measure(s: &mut State, bounds: [f32; 4], tx: &mut Tx) -> bool {
    let [_, _, width, height] = bounds;
    let host_changed = s.command_palette.floating.set_host_bounds(bounds);
    let viewport = &mut s.command_palette.viewport;
    if *viewport != (width, height) || host_changed {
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
    blocked_by_higher_modal(s) || super::shortcuts::modal_open(s)
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    if is_open(s) || blocked_for_open(s) {
        return;
    }
    let prior = tx.focused().map(str::to_owned);
    let floating_fallback = if s.shell.floating_sessions().is_some() {
        Some("sessions-panel-toggle".to_owned())
    } else if s.shell.has_floating() {
        Some("right-panel-toggle".to_owned())
    } else {
        None
    };
    let return_focus = match (prior.as_deref(), floating_fallback) {
        (Some(theme::TRIGGER), _) => prior,
        (_, Some(toggle_key)) => Some(toggle_key),
        _ => prior,
    };
    super::Panels::dismiss_outside(s, tx);
    let scope = s.input_scope.clone();
    let palette = &mut s.command_palette;
    palette.open = true;
    palette.scope = Some(scope);
    palette.query = TextEdit::new("");
    palette.query.focused = true;
    palette.query_generation = palette.query_generation.wrapping_add(1);
    palette.files.reset();
    palette.ignore_pointer_hover = true;
    palette.last_pointer_pos = None;
    palette.return_focus = return_focus;
    pin_default_selection(s);
    tx.scroll_to_instant(theme::LIST, 0.0, 0.0);
    tx.focus_when_shown(FOCUS, true);
    tx.instant();
}

pub(super) fn pin_default_selection(s: &mut State) {
    let items = visible_entries(s);
    let generation = s.command_palette.query_generation;
    s.command_palette.selected = match default_selection(&items) {
        Some(index) => Selection::Pinned(items[index].id.clone()),
        None => Selection::InitialEmpty(generation),
    };
}

pub(super) fn on_query_edited(s: &mut State, render_locale: &'static str, tx: &mut Tx) {
    s.command_palette.query_generation = s.command_palette.query_generation.wrapping_add(1);
    crate::strings::with_locale(render_locale, || {
        files::on_query_changed(s);
        pin_default_selection(s);
    });
    s.command_palette.ignore_pointer_hover = true;
    tx.scroll_to_instant(theme::LIST, 0.0, 0.0);
}

pub(crate) fn close(s: &mut State, tx: &mut Tx) {
    if !palette_open(s) {
        return;
    }
    let target = take_closed_state(s);
    restore_focus(target, tx);
    tx.instant();
}

pub(crate) fn toggle(s: &mut State, tx: &mut Tx) {
    if palette_open(s) {
        close(s, tx);
    } else {
        open(s, tx);
    }
}

fn take_closed_state(s: &mut State) -> Option<String> {
    let target = s.command_palette.return_focus.take();
    s.command_palette.dismiss();
    target
}

pub(super) fn return_focus_target(s: &State) -> &str {
    s.command_palette
        .return_focus
        .as_deref()
        .unwrap_or(theme::TRIGGER)
}

fn restore_focus(target: Option<String>, tx: &mut Tx) {
    let focus_target = target.as_deref().unwrap_or(theme::TRIGGER);
    tx.return_focus(focus_target, tx.focus_visible() || tx.by_keys());
}

#[cfg(test)]
pub(in crate::shell) fn item_disabled(s: &State, id: &str) -> Option<bool> {
    visible_entries(s)
        .into_iter()
        .find(|item| item.command_id() == Some(id))
        .map(|item| item.disabled)
}

fn move_selection(s: &mut State, delta: isize, tx: &mut Tx) {
    let items = visible_entries(s);
    if items.is_empty() {
        let generation = s.command_palette.query_generation;
        if s.command_palette.selected != Selection::InitialEmpty(generation) {
            s.command_palette.selected = Selection::Empty;
        }
        return;
    }
    let next = match resolve_selection(&items, &s.command_palette.selected) {
        Some(current) => {
            let len = items.len();
            if delta >= 0 {
                (current + (delta as usize)) % len
            } else {
                let step = delta.unsigned_abs() % len;
                (current + len - step) % len
            }
        }
        None => {
            if delta >= 0 {
                0
            } else {
                items.len() - 1
            }
        }
    };
    let row_key = items[next].row_key();
    s.command_palette.selected = Selection::Pinned(items[next].id.clone());
    s.command_palette.ignore_pointer_hover = true;
    if next == 0 {
        tx.scroll_to_instant(theme::LIST, 0.0, 0.0);
    }
    tx.scroll_into_view_in(theme::LIST, row_key);
}

fn select_edge(s: &mut State, end: bool, tx: &mut Tx) {
    let items = visible_entries(s);
    let target = if end { items.last() } else { items.first() };
    let generation = s.command_palette.query_generation;
    s.command_palette.selected = match target {
        Some(item) => Selection::Pinned(item.id.clone()),
        None if s.command_palette.selected == Selection::InitialEmpty(generation) => {
            Selection::InitialEmpty(generation)
        }
        None => Selection::Empty,
    };
    s.command_palette.ignore_pointer_hover = true;
    if let Some(item) = target {
        if !end {
            tx.scroll_to_instant(theme::LIST, 0.0, 0.0);
        }
        tx.scroll_into_view_in(theme::LIST, item.row_key());
    }
}

fn dispatch_entry(s: &mut State, id: EntryId, target: Option<String>, tx: &mut Tx) {
    match id {
        EntryId::Command(command_id) => dispatch_item(s, command_id, target, tx),
        EntryId::Session(session_target) => {
            restore_focus(target, tx);
            if workspace::open_session_target(s, &session_target, tx) {
                crate::timeline::search::cancel_destination(s);
            }
            tx.instant();
        }
        EntryId::File(file) => {
            restore_focus(target, tx);
            if !blocked_by_higher_modal(s)
                && crate::files::open_workspace_path(s, file.target(), file.path(), tx)
            {
                crate::timeline::search::cancel_destination(s);
            }
            tx.instant();
        }
    }
}

fn dispatch_item(s: &mut State, id: &'static str, target: Option<String>, tx: &mut Tx) {
    if id == "cleanup-blank-sessions" {
        let return_target = Some(target.clone().unwrap_or_else(|| theme::TRIGGER.to_owned()));
        if !super::blank_cleanup::open_confirm(s, return_target, tx) {
            restore_focus(target, tx);
        }
    } else if id == "create-worktree" {
        let return_target = Some(target.clone().unwrap_or_else(|| theme::TRIGGER.to_owned()));
        if !super::worktree_dialogs::open_create(s, return_target, tx) {
            restore_focus(target, tx);
        }
    } else if id == "delete-worktree" {
        let return_target = Some(target.clone().unwrap_or_else(|| theme::TRIGGER.to_owned()));
        if !super::worktree_dialogs::deletable_current(s)
            .is_some_and(|slug| super::worktree_dialogs::open_delete(s, slug, return_target, tx))
        {
            restore_focus(target, tx);
        }
    } else if id == "export-session" {
        export::open(s, target, tx);
    } else if id == "import-session" {
        import::open(s, target, tx);
    } else if id == "remove-session-tools-and-reasoning" {
        let return_target = Some(target.clone().unwrap_or_else(|| theme::TRIGGER.to_owned()));
        actions::run_remove_technical_parts(s, return_target, tx);
        if !s.command_palette.actions.busy_for(s) && !prune_confirm_open(s) {
            restore_focus(target, tx);
        }
    } else if matches!(
        id,
        "open-agent-selector" | "open-model-selector" | "open-variant-selector"
    ) {
        if !super::shortcuts::open_selector(s, id, tx) {
            restore_focus(target, tx);
        }
    } else if id == "browse-folder" && !crate::launcher::local_picker(s) {
        let return_target = Some(target.clone().unwrap_or_else(|| theme::TRIGGER.to_owned()));
        if !(crate::workspace::input_ready(s)
            && s.screen.launcher().is_some_and(|l| !l.pending)
            && super::directory_browser::open_with_return_focus(s, None, return_target, tx))
        {
            restore_focus(target, tx);
        }
    } else if id == "close-instance" {
        let return_target = target.clone();
        restore_focus(target, tx);
        super::temporary::set_pending_return_focus(s, return_target);
        commands::execute(s, id, tx);
        super::temporary::clear_pending_return_focus(s);
    } else {
        restore_focus(target, tx);
        commands::execute(s, id, tx);
    }
    tx.instant();
}

fn execute_by_entry(s: &mut State, id: &EntryId, tx: &mut Tx) -> bool {
    let items = visible_entries(s);
    let Some(item) = items.into_iter().find(|item| &item.id == id) else {
        return false;
    };
    if item.disabled {
        return false;
    }
    let target = take_closed_state(s);
    dispatch_entry(s, item.id, target, tx);
    true
}

fn execute_selected(s: &mut State, tx: &mut Tx) -> bool {
    let items = visible_entries(s);
    let Some(index) = resolve_selection(&items, &s.command_palette.selected) else {
        return false;
    };
    let item = &items[index];
    if item.disabled {
        return false;
    }
    let id = item.id.clone();
    let target = take_closed_state(s);
    dispatch_entry(s, id, target, tx);
    true
}

fn is_plain_text_key(event: &KeyEvent) -> bool {
    matches!(event.key, Key::Text(_))
        && !event.mods.ctrl
        && !event.mods.cmd
        && !event.mods.alt
        && !event.mods.logo
}

pub(crate) fn handle_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !is_open(s) || is_composing(s) || blocked_by_higher_modal(s) {
        return false;
    }
    if s.command_palette.export.is_some() {
        return export::handle_key(s, event, tx);
    }
    if s.command_palette.import.is_some() {
        return import::handle_key(s, event, tx);
    }
    if prune_confirm_open(s) {
        if event.key == Key::Escape && event.mods == Mods::default() {
            if !tx.key_repeat() {
                actions::cancel_prune(s, tx);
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
    if event.mods == Mods::default() {
        match event.key {
            Key::Down => {
                move_selection(s, 1, tx);
                return true;
            }
            Key::Up => {
                move_selection(s, -1, tx);
                return true;
            }
            Key::Home => {
                select_edge(s, false, tx);
                return true;
            }
            Key::End => {
                select_edge(s, true, tx);
                return true;
            }
            Key::Enter if tx.focused() != Some(CLOSE_KEY) => {
                if !tx.key_repeat() {
                    execute_selected(s, tx);
                }
                return true;
            }
            _ => {}
        }
    }
    if !is_plain_text_key(event)
        && settings::match_shortcut(s, event, tx, |matches| {
            matches("open-command-palette").then_some(())
        })
        .is_some()
    {
        if !tx.key_repeat() {
            close(s, tx);
        }
        return true;
    }
    false
}
