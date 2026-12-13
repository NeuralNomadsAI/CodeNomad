use super::catalogue::families::{exact_key, path_strictly_within};
use super::idle_markers::{NestedLiveTab, TabScope};
use super::{State, Tab, busy, close, close_blocked, new_tab, select};
use crate::strings;
use rune::El;
use rune_theme_codenomad::tabs::TabKind;
use std::collections::HashSet;

pub(super) fn same_tab_host(left: &super::Entry, right: &super::Entry) -> bool {
    let (Tab::Workspace(a), Tab::Workspace(b)) = (&left.saved, &right.saved) else {
        return false;
    };
    if !super::same_backend(a, b) {
        return false;
    }
    if a.backend_id.is_some() && a.server_id.is_none() {
        return match (&left.binding, &right.binding) {
            (Some(ba), Some(bb)) => ba.base == bb.base,
            _ => false,
        };
    }
    match (&left.binding, &right.binding) {
        (Some(ba), Some(bb)) => ba.base == bb.base,
        _ => true,
    }
}

pub(super) fn matches_launcher(
    target: &super::Entry,
    launcher: Option<&crate::launcher::Launcher>,
) -> bool {
    let Tab::Workspace(w) = &target.saved else {
        return false;
    };
    launcher.is_some_and(|l| {
        if crate::launcher::matches_saved_backend(l, w) {
            target
                .binding
                .as_ref()
                .zip(l.connection.as_ref())
                .is_none_or(|(b, c)| b.base == c.base)
        } else {
            w.backend_id.is_some()
                && w.server_id.is_none()
                && target
                    .binding
                    .as_ref()
                    .zip(l.connection.as_ref())
                    .is_some_and(|(b, c)| b.base == c.base)
        }
    })
}

pub(super) fn matches_launcher_host(target: &super::Entry, s: &State) -> bool {
    matches_launcher(target, s.screen.launcher())
}

pub(super) fn entry_stopped(entry: &super::Entry, is_active: bool, s: &State) -> bool {
    entry.project.as_ref().is_some_and(|project| {
        if is_active {
            s.files
                .as_ref()
                .is_some_and(|files| files.stopped && files.workspace_id() == project.id)
                || s.agent
                    .as_ref()
                    .is_some_and(crate::agent::Ui::is_scope_missing)
                || s.phase.workspace_dead()
                || (!s.screen.is_launcher() && s.phase.unavailable_or_stopped())
        } else {
            entry
                .cache
                .as_ref()
                .is_some_and(|cache| cache.is_unavailable_or_stopped(&project.id))
        }
    })
}

pub(super) fn build_tab_scope<'a>(
    entries: &'a [super::Entry],
    index: usize,
    active_index: usize,
    s: &'a State,
    empty_listed: &'a HashSet<String>,
) -> TabScope<'a> {
    let entry = &entries[index];
    let project_root = entry.project_root().and_then(exact_key);
    let owned_directories = entry.project.as_ref().and_then(|project| {
        entry
            .owned_directories
            .as_ref()
            .filter(|(id, _)| id == &project.id)
            .map(|(_, dirs)| dirs)
    });
    let auth_required = s
        .screen
        .launcher()
        .is_some_and(|l| l.authentication_required);
    #[cfg(target_arch = "wasm32")]
    let pairing_blocked = crate::platform::pairing::required(s);
    #[cfg(not(target_arch = "wasm32"))]
    let pairing_blocked = false;
    let mut self_roots: Vec<&(bool, String)> = Vec::new();
    if let Some(root) = &project_root {
        self_roots.push(root);
    }
    if let Some(owned) = owned_directories {
        for dir in owned {
            if project_root.as_ref() != Some(dir) {
                self_roots.push(dir);
            }
        }
    }
    let mut nested_open_tabs: Vec<(bool, String)> = Vec::new();
    let mut nested_live_tabs: Vec<NestedLiveTab<'a>> = Vec::new();
    if !self_roots.is_empty() {
        let dir_strictly_nested = |dir: &(bool, String)| {
            self_roots.iter().any(|sr| path_strictly_within(dir, sr))
                && !self_roots.iter().any(|sr| **sr == *dir)
        };
        for (j, other) in entries.iter().enumerate() {
            if j == index || !same_tab_host(entry, other) {
                continue;
            }
            let other_root = other.project_root().and_then(exact_key);
            let same_project_id = entry
                .project
                .as_ref()
                .zip(other.project.as_ref())
                .is_some_and(|(a, b)| a.id == b.id);
            if same_project_id || (other_root.is_some() && other_root == project_root) {
                continue;
            }
            let other_owned = other.project.as_ref().and_then(|project| {
                other
                    .owned_directories
                    .as_ref()
                    .filter(|(id, _)| id == &project.id)
                    .map(|(_, dirs)| dirs)
            });
            let other_root_nested = other_root.as_ref().is_some_and(&dir_strictly_nested);
            let has_nested_owned = other_owned
                .is_some_and(|dirs| dirs.iter().any(&dir_strictly_nested));
            if !other_root_nested && !has_nested_owned {
                continue;
            }
            let mut push_nested = |dir: (bool, String)| {
                if !dir_strictly_nested(&dir)
                    || nested_open_tabs.iter().any(|existing| *existing == dir)
                {
                    return;
                }
                nested_open_tabs.push(dir);
            };
            if let Some(or) = other_root {
                push_nested(or);
            }
            if let Some(dirs) = other_owned {
                for od in dirs {
                    push_nested(od.clone());
                }
            }
            if !other_root_nested {
                continue;
            }
            let other_launcher_host = matches_launcher_host(other, s);
            let other_stopped = entry_stopped(other, j == active_index, s);
            let other_connected = if j == active_index {
                s.screen
                    .launcher()
                    .is_some_and(|l| l.connection.is_some())
            } else {
                other.binding.is_some()
            };
            let other_live = other.project.is_some()
                && other_connected
                && !(other_launcher_host && (auth_required || pairing_blocked))
                && !other_stopped;
            if other_live {
                let (other_active, active_has_own_input) = match &other.saved {
                    Tab::Workspace(w) if j == active_index && !s.screen.is_launcher() => (
                        w.active_session_id.as_deref(),
                        s.agent
                            .as_ref()
                            .is_some_and(|a| a.has_own_permissions() || a.has_own_forms()),
                    ),
                    Tab::Workspace(w)
                        if j != active_index
                            && other
                                .cache
                                .as_ref()
                                .is_some_and(|cache| !cache.is_launcher_visible()) =>
                    {
                        (
                            w.active_session_id.as_deref(),
                            other
                                .cache
                                .as_ref()
                                .and_then(crate::workspace::cache::Cache::agent)
                                .is_some_and(|a| a.has_own_permissions() || a.has_own_forms()),
                        )
                    }
                    _ => (None, false),
                };
                nested_live_tabs.push(NestedLiveTab {
                    tracker: &other.idle_markers,
                    active_session: other_active,
                    active_has_own_input,
                });
            }
        }
    }
    let active_session = match &entry.saved {
        Tab::Workspace(w) if index != active_index || !s.screen.is_launcher() => {
            w.active_session_id.as_deref()
        }
        _ => None,
    };
    let (listed_sessions, linked_rows, backend) = if index == active_index {
        let launcher = s.screen.launcher();
        (
            launcher.map_or(empty_listed, |l| &l.listed_sessions),
            launcher.map_or(&[][..], |l| l.linked.rows.as_slice()),
            entry
                .binding
                .as_ref()
                .or_else(|| launcher.and_then(|l| l.connection.as_ref())),
        )
    } else {
        let on_launcher_host = matches_launcher_host(entry, s);
        (
            &entry.listed_sessions,
            entry.linked.rows.as_slice(),
            entry.binding.as_ref().or_else(|| {
                on_launcher_host
                    .then(|| s.screen.launcher().and_then(|l| l.connection.as_ref()))
                    .flatten()
            }),
        )
    };
    TabScope {
        project_root,
        owned_directories,
        nested_open_tabs,
        nested_live_tabs,
        listed_sessions,
        linked_rows,
        active_session,
        backend,
        project_id: entry.project.as_ref().map(|p| p.id.as_str()),
    }
}

fn fallback_status(
    entry: &super::Entry,
    clock: f64,
    keep_unseen: bool,
    scope: &TabScope<'_>,
) -> Option<rune_theme_codenomad::tabs::Status> {
    if entry.idle_markers.any_needs_input_in_scope(scope) {
        Some(rune_theme_codenomad::tabs::Status::Permission)
    } else if entry.idle_markers.any_working_in_scope(scope) {
        Some(rune_theme_codenomad::tabs::Status::Working)
    } else {
        entry
            .idle_markers
            .tab_idle_visible_in_scope(clock, keep_unseen, scope)
            .then_some(rune_theme_codenomad::tabs::Status::Idle)
    }
}

/// Match Solid `getPathBasename` (`packages/ui/src/lib/instance-label.ts`).
fn path_basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return path;
    }
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|segment| !segment.is_empty())
        .unwrap_or(path)
}

pub fn strip(s: &State, touch: bool, skip_tab: bool) -> El {
    let Some(ui) = &s.workspace else {
        return rune::el();
    };
    let sidecars = ui
        .entries
        .iter()
        .any(|e| matches!(e.saved, Tab::SideCar(_)))
        .then(|| crate::settings::sidecars_snapshot(s));
    let titles: Vec<_> = ui
        .entries
        .iter()
        .map(|e| match &e.saved {
            Tab::Blank => (strings::t("newTab.title").to_owned(), None, TabKind::Blank),
            Tab::SideCar(id) => {
                let name = e
                    .remote_sidecar
                    .as_ref()
                    .map(|(sidecar, _)| sidecar)
                    .or_else(|| sidecars.as_ref()?.iter().find(|sidecar| sidecar.id == *id))
                    .map_or_else(
                        || strings::t("settings.nav.sidecars").to_owned(),
                        |sidecar| sidecar.name.clone(),
                    );
                (name, Some(id.as_str()), TabKind::SideCar)
            }
            Tab::Workspace(w) => {
                let kind = if w.temporary || e.project.as_ref().is_some_and(|p| p.temporary) {
                    TabKind::Temporary
                } else if w.backend_id.is_some() {
                    TabKind::Server
                } else {
                    TabKind::Folder
                };
                (project_title(e, w), Some(w.folder.as_str()), kind)
            }
        })
        .collect();
    let keep_unseen = crate::settings::keep_unseen_subagent_idle_status(s);
    let empty_listed = HashSet::new();
    let tabs: Vec<_> = ui
        .entries
        .iter()
        .zip(&titles)
        .enumerate()
        .map(|(index, (entry, (title, help, kind)))| {
            let scope = build_tab_scope(&ui.entries, index, ui.active, s, &empty_listed);
            rune_theme_codenomad::tabs::ProjectTab {
                id: &entry.key,
                title: title.as_str(),
                help: *help,
                kind: *kind,
                status: if index == ui.active && !s.screen.is_launcher() {
                    if entry.idle_markers.any_needs_input_in_scope(&scope) {
                        Some(rune_theme_codenomad::tabs::Status::Permission)
                    } else {
                        super::super::cache::status(&s.phase, s.agent.as_ref())
                            .or_else(|| fallback_status(entry, ui.clock, keep_unseen, &scope))
                    }
                } else if let Some(cache) = &entry.cache {
                    if entry.idle_markers.any_needs_input_in_scope(&scope) {
                        Some(rune_theme_codenomad::tabs::Status::Permission)
                    } else {
                        cache
                            .status()
                            .or_else(|| fallback_status(entry, ui.clock, keep_unseen, &scope))
                    }
                } else {
                    fallback_status(entry, ui.clock, keep_unseen, &scope)
                },
                // `close` ignores presses while busy; hiding the button for that instant
                // would flicker the whole strip on every session switch.
                closable: !close_blocked(s, index),
            }
        })
        .collect();
    let actions = crate::settings::entries(s, touch, skip_tab)
        .into_iter()
        .chain(std::iter::once(crate::shell::notifications::history_entry(
            s, touch, skip_tab,
        )))
        .chain(crate::shell::remote_control_entry(s, touch, skip_tab));
    let search_visible = crate::timeline::search::available(s);
    let close_shadowed: &[&str] = if !crate::shell::launcher_replaces_project(s)
        && s.screen.launcher().is_some_and(|l| l.project.is_some())
    {
        if search_visible {
            &["session-search", "session-new", "new-instance"]
        } else {
            &["session-new", "new-instance"]
        }
    } else {
        &["new-instance"]
    };
    let new_help = crate::settings::with_shortcut_label_excluding(
        s,
        strings::t("instanceTabs.new.launcherTitle"),
        "new-instance",
        &close_shadowed[..close_shadowed.len() - 1],
    );
    let active_close_help = crate::settings::with_shortcut_label_excluding(
        s,
        strings::t("instanceTab.actions.close.ariaLabel"),
        "close-instance",
        close_shadowed,
    );
    let menu_look = rune_theme_codenomad::layout::popup_menu_look();
    let project_ids: Vec<_> = ui
        .entries
        .iter()
        .filter(|entry| matches!(entry.saved, Tab::Workspace(_)))
        .map(|entry| entry.key.as_str())
        .collect();
    let interaction = rune_theme_codenomad::tabs::StripInteraction {
        state: &s.shell.tab_strip,
        state_mut: |s: &mut State| &mut s.shell.tab_strip,
        can_reorder: !touch && !busy(s) && ui.entries.len() > 1,
        can_select: |s: &State| !busy(s),
        on_move: std::rc::Rc::new(|s: &mut State, tab_id, target_id, after, tx| {
            super::tabs::move_tab(s, tab_id, target_id, after, tx);
        }),
        on_tab_context: Some((
            &project_ids,
            std::rc::Rc::new(move |s, id, point, tx| {
                strings::with_locale(crate::settings::app_locale(s), || {
                    tab_context(s, id, point, menu_look.clone(), tx);
                });
            }),
        )),
        on_new_context: Some(crate::shell::new_instance_launcher::open_from_strip),
    };
    rune_theme_codenomad::tabs::strip_interactive(
        touch,
        strings::locale(),
        &tabs,
        ui.entries.get(ui.active).map(|e| e.key.as_str()),
        &new_help,
        &active_close_help,
        skip_tab,
        interaction,
        move |s, id, tx| {
            let pointer_switch = !touch
                && !tx.by_keys()
                && s.workspace.as_ref().is_some_and(|ui| ui.active_key() != id);
            select(s, id, tx);
            if pointer_switch && super::active_workspace(s).is_some_and(|(key, _)| key == id) {
                focus_project(s, tx);
            }
        },
        close,
        new_tab,
        actions,
    )
}

fn focus_project(s: &State, tx: &mut rune::Tx) {
    if crate::shell::shortcut_blocked_for_menu(s) || s.shell.has_floating() {
        return;
    }
    if super::active_session(s).is_some() {
        if crate::timeline::conversation_shown(s) || s.screen.is_launcher() {
            // Cold restores can mount the conversation on a later frame.
            // Rune cancels this request on the next key or pointer press.
            tx.focus_when_shown("history", false);
        }
    } else if s.shell.visible(0) {
        tx.focus_when_shown("session-list", false);
    } else if s.no_session_composer_active() {
        tx.focus("composer", false);
    }
}

pub(super) fn project_title(entry: &super::Entry, saved: &super::Workspace) -> String {
    saved
        .project_name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| {
            let project_id = entry
                .project
                .as_ref()
                .map(|p| p.id.as_str())
                .or(saved.workspace_id.as_deref())?;
            entry.binding.as_ref()?.client.workspace_name(project_id)
        })
        .unwrap_or_else(|| {
            if saved.temporary || entry.project.as_ref().is_some_and(|p| p.temporary) {
                crate::shell::temporary::base_name()
            } else {
                path_basename(&saved.folder).to_owned()
            }
        })
}

fn tab_context(
    s: &mut State,
    id: &str,
    point: (f32, f32),
    look: rune_theme_codenomad::layout::PopupMenuLook,
    tx: &mut rune::Tx,
) {
    let Some(entry) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.iter().find(|e| e.key == id))
    else {
        return;
    };
    let Tab::Workspace(saved) = &entry.saved else {
        return;
    };
    if crate::shell::shortcut_blocked_for_menu(s) {
        return;
    }
    let temporary = saved.temporary || entry.project.as_ref().is_some_and(|p| p.temporary);
    let rename = strings::t("instanceTab.actions.rename");
    let keep = temporary.then(|| {
        (
            strings::t("instanceTab.actions.keepTemporary"),
            crate::shell::temporary::can_keep_tab(s, id),
        )
    });
    let scope = s.input_scope.clone();
    let id = id.to_owned();
    let return_focus = format!("t-{id}");
    rune_theme_codenomad::tabs::project_tab_menu(
        tx,
        point,
        look,
        rename,
        keep,
        move |s: &mut State, picked, tx| {
            if !s.current_scope(&scope) || crate::shell::shortcut_blocked_for_menu(s) {
                return;
            }
            crate::strings::with_locale(crate::settings::app_locale(s), || match picked {
                Some("rename") => {
                    crate::shell::tab_rename::open_for_tab_with_return_focus(
                        s,
                        &id,
                        Some(return_focus.clone()),
                        tx,
                    );
                }
                Some("keep") => {
                    crate::shell::temporary::keep_tab(s, &id, tx);
                }
                _ => {}
            });
        },
    );
}

#[cfg(test)]
mod tests {
    use super::path_basename;

    #[test]
    fn path_basename_matches_solid_instance_label_across_platforms() {
        assert_eq!(
            path_basename(r"D:\cn-cargo\android-native\serve-profile\synthetic"),
            "synthetic"
        );
        assert_eq!(
            path_basename(r"D:\cn-cargo\android-native\serve-profile\synthetic\"),
            "synthetic"
        );
        assert_eq!(path_basename("/home/user/workspace/"), "workspace");
        assert_eq!(path_basename(r"\\server\share\repo"), "repo");
        assert_eq!(path_basename("/"), "/");
    }
}
