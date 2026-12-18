use super::super::super::{MAX_TABS, hooks};
use super::super::{State, Tab, Tx, busy, capture, entry, history_budget};
use super::activation::{activate, stash};
use super::close::close_blocked;
use super::sidecar::poll_sidecar_activation;

pub fn select(s: &mut State, id: &str, tx: &mut Tx) {
    let allowed = s.workspace.as_ref().is_some_and(|ui| {
        ui.entries
            .iter()
            .position(|e| e.key == id)
            .is_some_and(|index| ui.active == index || !busy(s))
    });
    if allowed {
        s.notifications.supersede_navigation();
    }
    select_destination(s, id, tx);
}

pub fn select_relative(s: &mut State, next: bool, tx: &mut Tx) {
    let Some(key) = s.workspace.as_ref().and_then(|ui| {
        let len = ui.entries.len();
        if len <= 1 {
            return None;
        }
        let target = if next {
            (ui.active + 1) % len
        } else if ui.active == 0 {
            len - 1
        } else {
            ui.active - 1
        };
        ui.entries.get(target).map(|entry| entry.key.clone())
    }) else {
        return;
    };
    select(s, &key, tx);
    if s.workspace
        .as_ref()
        .is_some_and(|ui| ui.entries.get(ui.active).is_some_and(|e| e.key == key))
    {
        tx.scroll_into_view_in("project-tabs-scroll", format!("t-{key}"));
    }
}

pub fn select_index(s: &mut State, index: usize, tx: &mut Tx) {
    let Some(key) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.get(index))
        .map(|entry| entry.key.clone())
    else {
        return;
    };
    select(s, &key, tx);
    if s.workspace
        .as_ref()
        .is_some_and(|ui| ui.entries.get(ui.active).is_some_and(|e| e.key == key))
    {
        tx.scroll_into_view_in("project-tabs-scroll", format!("t-{key}"));
    }
}

pub(in crate::workspace::state) fn select_destination(s: &mut State, id: &str, tx: &mut Tx) {
    let Some(index) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.iter().position(|e| e.key == id))
    else {
        return;
    };
    if s.workspace.as_ref().is_some_and(|ui| ui.active == index) {
        hooks::dismiss_outside_panels(s, tx);
        if crate::preview::is_active_sidecar(s) {
            crate::preview::refresh_remote_sidecar(s, tx);
        } else if let Some((_, opened)) = s
            .workspace
            .as_mut()
            .and_then(|ui| ui.sidecar_activation.as_mut())
        {
            *opened = false;
            poll_sidecar_activation(s, tx);
        }
        return;
    }
    if busy(s) {
        return;
    }
    stash(s);
    let active_key = if let Some(ui) = &mut s.workspace {
        ui.active = index;
        ui.changed();
        ui.entries.get(ui.active).map(|e| e.key.clone())
    } else {
        None
    };
    activate(s, tx);
    poll_sidecar_activation(s, tx);
    if let Some(key) = active_key {
        tx.scroll_into_view_in(
            rune_theme_codenomad::tabs::scroll::SCROLL_KEY,
            format!("t-{key}"),
        );
    }
    history_budget::enforce(s);
    capture(s);
}

pub fn can_new(s: &State) -> bool {
    !busy(s)
        && s.workspace
            .as_ref()
            .is_some_and(|ui| ui.entries.len() < MAX_TABS)
}

pub fn new_tab(s: &mut State, tx: &mut Tx) {
    append_tab(s, Tab::Blank, tx);
}

pub(super) fn append_tab(s: &mut State, tab: Tab, tx: &mut Tx) {
    append_tab_on_server(s, tab, None, tx);
}

pub(in crate::workspace::state) fn append_tab_on_server(
    s: &mut State,
    tab: Tab,
    server: Option<super::super::super::saved_server::Selection>,
    tx: &mut Tx,
) {
    if !can_new(s) {
        return;
    }
    s.notifications.supersede_navigation();
    stash(s);
    let created_key = if let Some(ui) = &mut s.workspace {
        let key = format!("tab-{}", ui.next_key);
        let mut item = entry(key.clone(), tab);
        item.selected_server = server;
        ui.entries.push(item);
        ui.next_key += 1;
        ui.active = ui.entries.len() - 1;
        ui.changed();
        Some(key)
    } else {
        None
    };
    activate(s, tx);
    if let Some(key) = created_key {
        tx.scroll_into_view_in(
            rune_theme_codenomad::tabs::scroll::SCROLL_KEY,
            format!("t-{key}"),
        );
    }
    history_budget::enforce(s);
    capture(s);
}

pub(crate) fn server_browse_slot(s: &mut State, tx: &mut Tx) -> bool {
    let Some(ui) = &s.workspace else {
        return s
            .screen
            .launcher()
            .is_some_and(|l| l.project.is_none() && !l.pending);
    };
    if !ui.ready {
        return false;
    }
    if matches!(ui.entries[ui.active].saved, Tab::Blank) {
        return s.screen.launcher().is_some_and(|l| l.project.is_none());
    }
    if busy(s) {
        return false;
    }
    if let Some(key) = ui
        .entries
        .iter()
        .find(|item| matches!(item.saved, Tab::Blank))
        .map(|item| item.key.clone())
    {
        select(s, &key, tx);
    } else if can_new(s) {
        new_tab(s, tx);
    } else {
        return false;
    }
    true
}

/// Reorders a tab before or after another tab, preserving the active tab identity and persisting order.
pub(crate) fn move_tab(
    s: &mut State,
    tab_id: &str,
    target_tab_id: &str,
    after: bool,
    tx: &mut Tx,
) -> bool {
    if busy(s) || tab_id == target_tab_id {
        return false;
    }
    let Some(ui) = &mut s.workspace else {
        return false;
    };
    let Some(from_index) = ui.entries.iter().position(|e| e.key == tab_id) else {
        return false;
    };
    if !ui.entries.iter().any(|e| e.key == target_tab_id) {
        return false;
    }
    let active_key = ui
        .entries
        .get(ui.active)
        .map(|e| e.key.clone())
        .unwrap_or_default();
    let moved = ui.entries.remove(from_index);
    let Some(target_index) = ui.entries.iter().position(|e| e.key == target_tab_id) else {
        ui.entries.insert(from_index, moved);
        return false;
    };
    let insert_at = if after {
        target_index + 1
    } else {
        target_index
    };
    if insert_at == from_index {
        ui.entries.insert(from_index, moved);
        return false;
    }
    ui.entries.insert(insert_at, moved);
    if let Some(active_index) = ui.entries.iter().position(|e| e.key == active_key) {
        ui.active = active_index;
    }
    ui.changed();
    tx.scroll_into_view_in(
        rune_theme_codenomad::tabs::scroll::SCROLL_KEY,
        format!("t-{tab_id}"),
    );
    true
}

pub fn can_close_active(s: &State) -> bool {
    s.workspace
        .as_ref()
        .is_some_and(|ui| !busy(s) && !close_blocked(s, ui.active))
}

pub fn can_switch_tabs(s: &State) -> bool {
    s.workspace
        .as_ref()
        .is_some_and(|ui| ui.entries.len() > 1 && !busy(s))
}
