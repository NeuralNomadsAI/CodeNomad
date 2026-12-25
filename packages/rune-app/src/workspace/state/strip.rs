use super::catalogue::families::{exact_key, path_strictly_within};
use super::idle_markers::{NestedLiveTab, TabScope};
use super::{State, Tab, close_blocked};
use crate::strings;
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

pub(super) fn matches_launcher(target: &super::Entry, screen: &crate::Screen) -> bool {
    let Tab::Workspace(w) = &target.saved else {
        return false;
    };
    screen.launcher().is_some_and(|l| {
        if l.matches_saved_backend(w) {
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
    matches_launcher(target, &s.screen)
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

fn self_root_keys<'a>(
    project_root: Option<&'a (bool, String)>,
    owned_directories: Option<&'a HashSet<(bool, String)>>,
) -> Vec<&'a (bool, String)> {
    let mut self_roots = Vec::new();
    if let Some(root) = project_root {
        self_roots.push(root);
    }
    if let Some(owned) = owned_directories {
        for dir in owned {
            if project_root != Some(dir) {
                self_roots.push(dir);
            }
        }
    }
    self_roots
}

fn collect_nested_entry_dirs<'a>(
    entry: &super::Entry,
    other: &'a super::Entry,
    project_root: Option<&(bool, String)>,
    self_roots: &[&(bool, String)],
    nested_open_tabs: &mut Vec<(bool, String)>,
) -> Option<(Option<(bool, String)>, Option<&'a HashSet<(bool, String)>>)> {
    if !same_tab_host(entry, other) {
        return None;
    }
    let other_root = other.project_root().and_then(exact_key);
    let same_project_id = entry
        .project
        .as_ref()
        .zip(other.project.as_ref())
        .is_some_and(|(a, b)| a.id == b.id);
    if same_project_id || (other_root.is_some() && other_root.as_ref() == project_root) {
        return None;
    }
    let dir_strictly_nested = |dir: &(bool, String)| {
        self_roots.iter().any(|sr| path_strictly_within(dir, sr))
            && !self_roots.iter().any(|sr| **sr == *dir)
    };
    let other_owned = other.current_owned_directories();
    let other_root_nested = other_root.as_ref().is_some_and(&dir_strictly_nested);
    let has_nested_owned = other_owned.is_some_and(|dirs| dirs.iter().any(&dir_strictly_nested));
    if !other_root_nested && !has_nested_owned {
        return None;
    }
    let mut push_nested = |dir: (bool, String)| {
        if !dir_strictly_nested(&dir) || nested_open_tabs.iter().any(|existing| *existing == dir) {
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
    Some((other_root, other_owned))
}

pub(super) fn nested_open_tab_directories(
    entries: &[super::Entry],
    index: usize,
    project_root: Option<&(bool, String)>,
    owned_directories: Option<&HashSet<(bool, String)>>,
) -> Vec<(bool, String)> {
    let entry = &entries[index];
    let self_roots = self_root_keys(project_root, owned_directories);
    let mut nested_open_tabs = Vec::new();
    if self_roots.is_empty() {
        return nested_open_tabs;
    }
    for (j, other) in entries.iter().enumerate() {
        if j != index {
            let _ = collect_nested_entry_dirs(
                entry,
                other,
                project_root,
                &self_roots,
                &mut nested_open_tabs,
            );
        }
    }
    nested_open_tabs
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
    let self_roots = self_root_keys(project_root.as_ref(), owned_directories);
    let mut nested_open_tabs: Vec<(bool, String)> = Vec::new();
    let mut nested_live_tabs: Vec<NestedLiveTab<'a>> = Vec::new();
    if !self_roots.is_empty() {
        for (j, other) in entries.iter().enumerate() {
            if j == index {
                continue;
            }
            let Some((other_root, other_owned)) = collect_nested_entry_dirs(
                entry,
                other,
                project_root.as_ref(),
                &self_roots,
                &mut nested_open_tabs,
            ) else {
                continue;
            };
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

pub(crate) struct ProjectedTab {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) help: Option<String>,
    pub(crate) kind: TabKind,
    pub(crate) status: Option<Status>,
    pub(crate) closable: bool,
    pub(crate) is_workspace: bool,
}

pub(crate) struct TabStripProjection {
    pub(crate) tabs: Vec<ProjectedTab>,
    pub(crate) active_id: Option<String>,
}

pub(crate) fn tab_is_temporary_workspace(s: &State, id: &str) -> Option<bool> {
    let entry = s.workspace.as_ref()?.entries.iter().find(|e| e.key == id)?;
    let Tab::Workspace(saved) = &entry.saved else {
        return None;
    };
    Some(saved.temporary || entry.project.as_ref().is_some_and(|p| p.temporary))
}

pub(crate) fn tab_strip_projection(s: &State) -> Option<TabStripProjection> {
    let ui = s.workspace.as_ref()?;
    let temporary_base_name = s.workspace_hooks.temporary_base_name;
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
                (name, Some(id.clone()), TabKind::SideCar)
            }
            Tab::Workspace(w) => {
                let kind = if w.temporary || e.project.as_ref().is_some_and(|p| p.temporary) {
                    TabKind::Temporary
                } else if w.backend_id.is_some() {
                    TabKind::Server
                } else {
                    TabKind::Folder
                };
                (
                    project_title(e, w, temporary_base_name),
                    Some(w.folder.clone()),
                    kind,
                )
            }
        })
        .collect();
    let keep_unseen = crate::settings::keep_unseen_subagent_idle_status(s);
    let empty_listed = HashSet::new();
    let tabs = ui
        .entries
        .iter()
        .zip(titles)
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
                } else if let Some(cache) = &entry.cache
                    // A New tab has no conversation: the phase it was left in says nothing.
                    && !matches!(entry.saved, Tab::Blank)
                {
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
            ProjectedTab {
                id: entry.key.clone(),
                title,
                help,
                kind,
                status,
                closable: !close_blocked(s, index),
                is_workspace: matches!(entry.saved, Tab::Workspace(_)),
            }
        })
        .collect();
    Some(TabStripProjection {
        tabs,
        active_id: ui.entries.get(ui.active).map(|e| e.key.clone()),
    })
}

pub(super) fn project_title(
    entry: &super::Entry,
    saved: &super::Workspace,
    temporary_base_name: fn() -> String,
) -> String {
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
                temporary_base_name()
            } else {
                path_basename(&saved.folder).to_owned()
            }
        })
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
                kind: None,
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
