use super::catalogue::families::{exact_key, path_strictly_within};
use super::idle_markers::{NestedLiveTab, TabScope};
use super::{State, Tab, busy, close, close_blocked, new_tab, select};
use crate::strings;
use rune::El;
use rune_theme_codenomad::tabs::{Status, TabKind};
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
            (Some(ba), Some(bb)) => super::idle_markers::same_host_binding(ba, bb),
            _ => false,
        };
    }
    match (&left.binding, &right.binding) {
        (Some(ba), Some(bb)) => super::idle_markers::same_host_binding(ba, bb),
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
                .is_none_or(|(b, c)| super::idle_markers::same_host_binding(b, c))
        } else {
            w.backend_id.is_some()
                && w.server_id.is_none()
                && target
                    .binding
                    .as_ref()
                    .zip(l.connection.as_ref())
                    .is_some_and(|(b, c)| super::idle_markers::same_host_binding(b, c))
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
    let owned_directories = entry.current_owned_directories();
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
            let other_owned = other.current_owned_directories();
            let other_root_nested = other_root.as_ref().is_some_and(&dir_strictly_nested);
            let has_nested_owned =
                other_owned.is_some_and(|dirs| dirs.iter().any(&dir_strictly_nested));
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
            if let Some(root) = &other_root {
                push_nested(root.clone());
            }
            if let Some(dirs) = other_owned {
                for od in dirs {
                    push_nested(od.clone());
                }
            }
            let other_launcher_host = matches_launcher_host(other, s);
            let other_stopped = entry_stopped(other, j == active_index, s);
            let other_connected = if j == active_index {
                s.screen.launcher().is_some_and(|l| l.connection.is_some())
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
                    project_root: other_root,
                    owned_directories: other_owned,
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
            let status = if entry.idle_markers.any_needs_input_in_scope(&scope) {
                Some(Status::Permission)
            } else {
                let (cached, agent) = if index == ui.active && !s.screen.is_launcher() {
                    (
                        super::super::cache::status(&s.phase, s.agent.as_ref()),
                        s.agent.as_ref(),
                    )
                } else if let Some(cache) = &entry.cache {
                    // The tracker reconciles parked activity against live events and reads.
                    (
                        cache
                            .status()
                            .filter(|status| !matches!(status, Status::Working)),
                        cache.agent(),
                    )
                } else {
                    (None, None)
                };
                cached
                    .filter(|status| {
                        !matches!(status, Status::Permission)
                            || agent
                                .is_some_and(|agent| entry.idle_markers.needs_cached_input(agent))
                    })
                    .or_else(|| fallback_status(entry, ui.clock, keep_unseen, &scope))
            };
            rune_theme_codenomad::tabs::ProjectTab {
                id: &entry.key,
                title: title.as_str(),
                help: *help,
                kind: *kind,
                status,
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

    fn tab(id: &str, path: &str) -> super::super::Entry {
        use super::super::{Tab, entry};
        use crate::{backend::Backend, catalog::Project, workspace::Workspace};
        let saved = Workspace {
            backend_id: None,
            server_id: None,
            folder: path.into(),
            project_name: None,
            temporary: false,
            occurrence: 0,
            workspace_id: Some(id.into()),
            active_session_id: None,
            drafts: Default::default(),
            attachment_drafts: Default::default(),
            attachment_parts: Default::default(),
            view: Default::default(),
        };
        let mut tab = entry(id.into(), Tab::Workspace(saved));
        tab.project = Some(Project {
            id: id.into(),
            path: path.into(),
            temporary: false,
        });
        tab.binding = Some(Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
        tab
    }

    #[test]
    fn nested_service_path_takes_over_only_while_it_shows_the_request() {
        let s = crate::init();
        let service = "/mnt/d/repo/sub";
        let mut entries = [tab("sub", service), tab("parent", r"D:\repo")];
        let paths = [service, r"D:\repo\sub"]
            .into_iter()
            .filter_map(super::exact_key)
            .collect();
        entries[0].owned_directories = Some(("sub".into(), paths));
        let shows = |index, entries: &[super::super::Entry]| {
            let empty = std::collections::HashSet::new();
            let scope = super::build_tab_scope(entries, index, 1, &s, &empty);
            entries[index].idle_markers.any_needs_input_in_scope(&scope)
        };
        for i in [1, 0] {
            let tracker = &mut entries[i].idle_markers;
            tracker.observe_permission_asked("session", "request".into(), Some(None), 1.0, true);
            tracker.set_directory("session", service.into());
            assert!(shows(i, &entries));
        }
        assert!(!shows(1, &entries));
        entries[0].binding = None;
        assert!(shows(1, &entries));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn hydrated_request_survives_child_close_but_not_its_confirmed_answer() {
        use super::super::{Ui, idle_markers};
        use crate::{
            agent,
            agent_api::{Form, FormOwner, FormsSnapshot},
            files::test_http::Http,
        };
        use codenomad_client::stream::pending_observation;
        crate::platform::block_on(async {
            let http = Http::new().await;
            let client = http.backend.clone();
            let task = tokio::spawn(async move { client.attest_server().await });
            http.accept()
                .await
                .reply(200, serde_json::json!({"apiContract":1,"serverId":"a"}))
                .await;
            assert_eq!(task.await.unwrap().unwrap(), "a");
            let mut s = crate::init();
            crate::gallery::shell::fixture(&mut s);
            s.screen.launcher_mut().unwrap().authentication_required = true;
            let mut ui = Ui::new();
            ui.entries = vec![
                tab("sub", "/parent/sub"),
                tab("parent", "/parent"),
                tab("other", "/parent"),
            ];
            for entry in &mut ui.entries[..2] {
                entry.binding = Some(http.backend.clone());
            }
            let mut scan = FormsSnapshot::complete(vec![Form {
                id: "q".into(),
                owner: FormOwner::OtherSession("child".into()),
                title: "Q".into(),
                fields: vec![],
                tool: None,
                infer_websearch: false,
            }]);
            scan.external_item_directories
                .push(("q".into(), "/parent/sub".into()));
            let old = pending_observation();
            ui.entries[0]
                .idle_markers
                .apply_pending_snapshot(&scan, old, 1.0, false);
            idle_markers::poll(&mut s, &mut ui, 2.0, &mut rune::Tx::default());
            ui.entries.remove(0);
            assert!(ui.entries[0].idle_markers.has_pending_input_for("child"));
            assert!(!ui.entries[1].idle_markers.has_pending_input_for("child"));
            ui.entries[1]
                .idle_markers
                .apply_pending_snapshot(&scan, old, 2.0, false);
            // Reopening allocates a fresh tracker. A scan can settle only the queues it read.
            let mut reopened = tab("new", "/parent/sub");
            reopened.binding = Some(http.backend.clone());
            let mut empty = FormsSnapshot::complete(vec![]);
            empty.scanned_global_directories.push("/parent/sub".into());
            reopened
                .idle_markers
                .apply_pending_snapshot(&empty, pending_observation(), 2.1, false);
            ui.entries.insert(0, reopened);
            idle_markers::poll(&mut s, &mut ui, 2.2, &mut rune::Tx::default());
            let parent = &mut ui.entries[1].idle_markers;
            assert!(!parent.has_pending_input_for("child"));
            parent.apply_pending_snapshot(&scan, old, 2.3, false);
            assert!(!parent.has_pending_input_for("child"));
            parent.apply_pending_snapshot(&scan, pending_observation(), 2.4, false);
            assert!(parent.has_pending_input_for("child"));
            let mut agent = agent::Ui::new(agent::Handle::test_for_session("child"));
            agent.resolve_request(true, "q");
            s.agent = Some(agent);
            idle_markers::poll(&mut s, &mut ui, 3.0, &mut rune::Tx::default());
            ui.entries.remove(0);
            let parent = &mut ui.entries[0].idle_markers;
            assert!(!parent.has_pending_input_for("child"));
            parent.apply_pending_snapshot(&scan, old, 4.0, false);
            assert!(!parent.has_pending_input_for("child"));
            assert!(ui.entries[1].idle_markers.has_pending_input_for("child"));

            // A linked Location may be discovered before either tab's inventory arrives.
            for (path, dir) in [
                ("/parent/sub", "/wt/sub"),
                ("/wt/sub", "/wt/sub"),
                ("/wt/sub", "/parent/sub"),
            ] {
                ui.entries[0].owned_directories = None;
                let mut child = tab("linked", path);
                child.binding = Some(http.backend.clone());
                scan.forms[0].id = "linked-q".into();
                scan.external_item_directories = vec![("linked-q".into(), dir.into())];
                child
                    .idle_markers
                    .apply_pending_snapshot(&scan, pending_observation(), 5.0, false);
                ui.entries.push(child);
                idle_markers::share_pending(&mut ui.entries, true, 5.0, false);
                ui.entries.pop();
                assert!(!ui.entries[0].idle_markers.has_pending_input_for("child"));
                ui.entries[0].owned_directories =
                    Some(("parent".into(), [super::exact_key("/wt").unwrap()].into()));
                idle_markers::share_pending(&mut ui.entries, true, 6.0, false);
                assert!(ui.entries[0].idle_markers.has_pending_input_for("child"));
                let mut covered = FormsSnapshot::complete(vec![]);
                covered.scanned_global_directories.push(dir.into());
                ui.entries[0].idle_markers.apply_pending_snapshot(
                    &covered,
                    pending_observation(),
                    7.0,
                    false,
                );
                assert!(!ui.entries[0].idle_markers.has_pending_input_for("child"));
            }
            // A saved parent may be adopted only after the child has closed.
            let mut parent = tab("restoring", "/parent");
            let project = parent.project.take();
            parent.binding = None;
            let mut child = tab("sub", "/parent/sub");
            child.binding = Some(http.backend.clone());
            scan.forms[0].id = "restore-q".into();
            scan.external_item_directories = vec![("restore-q".into(), "/parent/sub".into())];
            child
                .idle_markers
                .apply_pending_snapshot(&scan, pending_observation(), 8., false);
            ui.entries = vec![parent, child];
            idle_markers::share_pending(&mut ui.entries, true, 8., false);
            ui.entries.pop();
            assert!(!ui.entries[0].idle_markers.has_pending_input_for("child"));
            ui.entries[0].project = project;
            ui.entries[0].binding = Some(http.backend.clone());
            idle_markers::share_pending(&mut ui.entries, true, 9., false);
            assert!(ui.entries[0].idle_markers.has_pending_input_for("child"));
        });
    }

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

    #[test]
    fn crossed_worktrees_defer_only_to_the_closest_live_owner() {
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let mut entries = [tab("parent", "/repo"), tab("sub", "/repo/sub")];
        let l = s.screen.launcher_mut().unwrap();
        l.connection = entries[0].binding.clone();
        l.project = entries[0].project.clone();
        l.listed_sessions.clear();
        for (entry, wt) in entries.iter_mut().zip(["/repo/sub/wt", "/repo/sub/wt/sub"]) {
            let project = entry.project.as_ref().unwrap();
            let dirs = [project.path.as_str(), wt]
                .into_iter()
                .filter_map(super::exact_key)
                .collect();
            entry.owned_directories = Some((project.id.clone(), dirs));
        }
        let empty = std::collections::HashSet::new();
        for (dir, owner) in [
            ("/repo/sub/lib", 1),
            ("/repo/sub/wt/lib", 0),
            ("/repo/sub/wt/sub/lib", 1),
            ("/repo/sub/wt", 0),
            ("/repo/sub/wt/sub", 1),
        ] {
            for entry in &mut entries {
                entry.idle_markers.observe_permission_asked(
                    "session",
                    "request".into(),
                    Some(None),
                    1.0,
                    true,
                );
                entry.idle_markers.set_directory("session", dir.into());
            }
            for (i, entry) in entries.iter().enumerate() {
                let scope = super::build_tab_scope(&entries, i, 0, &s, &empty);
                assert_eq!(
                    entry.idle_markers.any_needs_input_in_scope(&scope),
                    i == owner,
                    "{dir}: tab {i}"
                );
            }
        }
    }
}
