mod recent_diff;
mod recent_folders;
mod sidecar_recents;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use recent_folders::touch_active_recent_at;
pub(super) use recent_folders::{RecentWrite, poll_recent_save};
pub(crate) use recent_folders::{
    current_recent_rows, persist_tab_name, remember_kept_recent, remember_recent,
    remember_recent_with_name, remove_recent, rename_recent, touch_active_recent,
};
pub(super) use sidecar_recents::poll_sidecar_recent_save;
pub(crate) use sidecar_recents::{remember_sidecar_recent, remove_sidecar_recent};

use super::Launcher;
use crate::State;
use rune::Tx;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionRowFocus {
    Main,
    Copy,
    Reload,
    Overflow,
}

pub(crate) fn parse_session_row_focus(focused: &str) -> Option<(&str, SessionRowFocus)> {
    if let Some(id) = focused.strip_prefix("session-copy-") {
        return (!id.is_empty()).then_some((id, SessionRowFocus::Copy));
    }
    if let Some(id) = focused.strip_prefix("session-reload-") {
        return (!id.is_empty()).then_some((id, SessionRowFocus::Reload));
    }
    if let Some(rest) = focused.strip_prefix("session-actions-")
        && let Some(id) = rest.strip_suffix(":trigger")
    {
        return (!id.is_empty()).then_some((id, SessionRowFocus::Overflow));
    }
    if let Some(id) = focused.strip_prefix("session-") {
        if id.is_empty()
            || matches!(
                focused,
                "session-new"
                    | "session-search"
                    | "session-search-toggle"
                    | "session-search-bar"
                    | "session-select-all"
                    | "session-bulk-delete"
                    | "session-selection-clear"
                    | "session-selection-actions"
                    | "session-title"
                    | "session-create"
                    | "session-create-form"
                    | "session-list"
                    | "session-header"
                    | "session-stack"
            )
            || focused.starts_with("session-search-")
            || focused.starts_with("session-row-")
            || focused.starts_with("session-status-")
            || focused.starts_with("session-archived-")
            || focused.starts_with("session-select-")
            || focused.starts_with("session-archive-filter")
            || focused.starts_with("session-sort-filter")
            || focused.starts_with("session-worktree-filter")
            || focused.starts_with("session-filter-")
            || focused.starts_with("session-actions-")
        {
            return None;
        }
        return Some((id, SessionRowFocus::Main));
    }
    None
}

fn session_menu_state(
    s: &mut State,
) -> Option<&mut rune_theme_codenomad::action_menu::State<State>> {
    s.screen.launcher_mut().map(|l| &mut l.session_menu)
}

fn has_known_session(l: &Launcher, id: &str) -> bool {
    l.sessions.iter().any(|r| r.id == id)
        || l.linked.rows.iter().any(|r| r.id == id)
        || l.linked
            .pages
            .as_ref()
            .is_some_and(|pages| pages.rows.iter().any(|r| r.id == id))
        || l.search_results.rows.iter().any(|r| r.id == id)
        || l.connection
            .as_ref()
            .zip(l.project.as_ref())
            .is_some_and(|(backend, project)| backend.session_parent_id(project, id).is_some())
}

pub(crate) fn poll_session_menu(s: &mut State, tx: &mut Tx) -> bool {
    let focused_row = tx
        .focused()
        .and_then(|key| parse_session_row_focus(key).map(|(id, _)| id))
        .filter(|id| {
            s.screen
                .launcher()
                .is_some_and(|l| has_known_session(l, id))
        })
        .map(str::to_owned);
    let mut changed = false;
    if let Some(l) = s.screen.launcher_mut() {
        if l.focused_session_row != focused_row {
            l.focused_session_row = focused_row;
            changed = true;
        }
        if l.hovered_session_row
            .as_deref()
            .is_some_and(|id| !has_known_session(l, id))
        {
            l.hovered_session_row = None;
            changed = true;
        }
    }
    let open = s
        .screen
        .launcher()
        .and_then(|l| l.open_session_menu.clone());
    if let Some((id, opened_on_touch, opened_row_compact)) = open {
        let row_visible = s.screen.launcher().is_some_and(|l| {
            l.connection.is_some()
                && !l.authentication_required
                && l.project.is_some()
                && s.shell.sidebar_row_visible(s, &id)
        });
        let row_compact =
            opened_row_compact && s.shell.sidebar_row_has_compact_desktop_trigger(s, &id);
        let compact = opened_on_touch || row_compact || s.shell.floating_sessions().is_some();
        let keep = s.shell.visible(0) && compact && row_visible;
        if !keep {
            let menu_key = format!("session-actions-{id}");
            let focus_in_menu = tx.focused().is_some_and(|key| {
                key == format!("{menu_key}:trigger")
                    || key == format!("{menu_key}:menu")
                    || key.starts_with(&format!("{menu_key}:item:"))
            });
            rune_theme_codenomad::action_menu::clear(s, session_menu_state, &menu_key, tx);
            if let Some(l) = s.screen.launcher_mut() {
                l.open_session_menu = None;
            }
            if s.shell.visible(0) && row_visible && focus_in_menu {
                tx.focus(format!("session-{id}"), tx.focus_visible());
                if let Some(l) = s.screen.launcher_mut() {
                    l.focused_session_row = Some(id);
                }
            }
            changed = true;
        }
    }
    changed | rune_theme_codenomad::action_menu::poll(s, session_menu_state, tx)
}

pub(crate) fn recent_menu_state(
    s: &mut State,
) -> Option<&mut rune_theme_codenomad::action_menu::State<State>> {
    s.screen.launcher_mut().map(|l| &mut l.recent_menu)
}

pub(crate) fn recent_menu_open(s: &State) -> bool {
    s.screen
        .launcher()
        .is_some_and(|l| l.open_recent_menu.is_some())
}

pub(crate) fn dismiss_recent_menu(s: &mut State, tx: &mut Tx) {
    let open = s.screen.launcher().and_then(|l| l.open_recent_menu.clone());
    if let Some(key) = open {
        rune_theme_codenomad::action_menu::clear(s, recent_menu_state, &key, tx);
        if let Some(l) = s.screen.launcher_mut() {
            l.open_recent_menu = None;
        }
    }
}
