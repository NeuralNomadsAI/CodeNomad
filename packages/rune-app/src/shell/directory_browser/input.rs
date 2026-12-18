use super::{
    Browser, CANCEL_BUTTON, GO_BUTTON, HOME_BUTTON, LIST_KEY, NEW_FOLDER_BUTTON, OPEN_BUTTON,
    PARENT_BUTTON, PATH_FIELD, RETRY_BUTTON, RowSelection, UP_ROW,
    actions::{cancel_create_folder, close, navigate, submit_path_input},
    folder_row_key, is_composing, is_open,
};
use crate::{State, shell::blocked_by_higher_modal};
use rune::{Key, KeyEvent, Mods, Tx};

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
                let typed = s.shell.directory_browser.path_input.text.as_str();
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
