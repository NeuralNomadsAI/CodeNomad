use super::super::*;
use super::workspace_runtime;
use crate::{backend::Backend, catalog::Project, workspace::Tab};

fn test_remote_profile(id: &str) -> codenomad_client::settings::servers::RemoteServerProfile {
    codenomad_client::settings::servers::RemoteServerProfile {
        id: id.into(),
        name: format!("Remote {id}"),
        base_url: "http://127.0.0.1:9999".into(),
        skip_tls_verify: false,
        tls_pin: None,
        ssh: None,
        extra: Default::default(),
    }
}

fn test_workspace(
    backend_id: Option<&str>,
    server_id: Option<&str>,
    folder: &str,
    temporary: bool,
) -> workspace::Workspace {
    workspace::Workspace {
        backend_id: backend_id.map(str::to_owned),
        server_id: server_id.map(str::to_owned),
        folder: folder.to_owned(),
        project_name: None,
        temporary,
        occurrence: 1,
        workspace_id: None,
        active_session_id: None,
        drafts: Default::default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    }
}

#[test]
fn saved_server_tabs_and_projects_do_not_leak_into_local_new_instance_launcher() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, _| {
        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: Default::default(),
            file_wrap: None,
            tabs: vec![
                workspace::Tab::Workspace(workspace::Workspace {
                    backend_id: None,
                    server_id: None,
                    folder: "/repos/alpha".into(),
                    project_name: None,
                    temporary: false,
                    occurrence: 1,
                    workspace_id: None,
                    active_session_id: None,
                    drafts: Default::default(),
                    attachment_drafts: Default::default(),
                    attachment_parts: Default::default(),
                    view: Default::default(),
                }),
                workspace::Tab::Workspace(workspace::Workspace {
                    backend_id: Some("srv-1".into()),
                    server_id: Some("id-srv-1".into()),
                    folder: "/srv/remote-only".into(),
                    project_name: None,
                    temporary: false,
                    occurrence: 1,
                    workspace_id: None,
                    active_session_id: None,
                    drafts: Default::default(),
                    attachment_drafts: Default::default(),
                    attachment_parts: Default::default(),
                    view: Default::default(),
                }),
                workspace::Tab::Workspace(workspace::Workspace {
                    backend_id: Some("srv-1".into()),
                    server_id: Some("id-srv-1".into()),
                    folder: "/repos/gamma".into(),
                    project_name: None,
                    temporary: false,
                    occurrence: 1,
                    workspace_id: None,
                    active_session_id: None,
                    drafts: Default::default(),
                    attachment_drafts: Default::default(),
                    attachment_parts: Default::default(),
                    view: Default::default(),
                }),
            ],
            active: Some(0),
        });
        ui.fixture_ready();
        s.workspace = Some(ui);
        if let Some(l) = s.screen.launcher_mut() {
            // Simulate browsing a saved server whose live projects happen to include "/repos/gamma"
            // while the local host has no live project for "/repos/gamma".
            l.projects = vec![];
            let profile = codenomad_client::settings::servers::RemoteServerProfile {
                id: "srv-1".into(),
                name: "Remote".into(),
                base_url: "http://127.0.0.1:9999".into(),
                skip_tls_verify: false,
                tls_pin: None,
                ssh: None,
                extra: Default::default(),
            };
            let remote_backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
            crate::launcher::saved_server::activate(
                l,
                Some(crate::launcher::saved_server::Selection::fixture_connected(
                    profile,
                    remote_backend,
                    "id-srv-1".into(),
                )),
            );
            l.projects = vec![Project {
                id: "remote-gamma".into(),
                path: "/repos/gamma".into(),
                temporary: false,
            }];
        }
    });

    let entries = all_entries(&rt.state);
    assert!(
        entries.iter().all(|e| e.path != "/srv/remote-only"),
        "saved-server tab must not appear as a local entry in New Instance launcher"
    );
    let gamma = entries
        .iter()
        .find(|e| e.path == "/repos/gamma")
        .expect("local recent /repos/gamma should still appear");
    assert_eq!(
        gamma.open_tab_index, None,
        "saved-server tab at same path must not claim Open badge for local recent"
    );
    assert!(
        !gamma.open_elsewhere,
        "saved-server live project must not mark local recent as Open elsewhere"
    );
}

#[test]
fn home_server_projects_drive_open_elsewhere_and_temporary_filtering_while_browsing_saved_server() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, _| {
        crate::settings::fixture_state(
            s,
            serde_json::json!({
                "locale": "en",
                "recentFolders": [
                    { "path": "/repos/gamma", "lastAccessed": 1_700_000_000_003u64 },
                    { "path": "/tmp/temp-session", "lastAccessed": 1_700_000_000_002u64 },
                    { "path": "/repos/delta", "lastAccessed": 1_700_000_000_001u64 },
                    { "path": "/repos/remote-temp-collision", "lastAccessed": 1_700_000_000_000u64 }
                ]
            }),
        );
        if let Some(l) = s.screen.launcher_mut() {
            l.server_id = Some("home-srv".into());
            l.projects = vec![
                Project {
                    id: "home-gamma".into(),
                    path: "/repos/gamma".into(),
                    temporary: false,
                },
                Project {
                    id: "home-tmp".into(),
                    path: "/tmp/temp-session".into(),
                    temporary: true,
                },
            ];
            let remote_backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
            crate::launcher::saved_server::activate(
                l,
                Some(crate::launcher::saved_server::Selection::fixture_connected(
                    test_remote_profile("srv-1"),
                    remote_backend,
                    "id-srv-1".into(),
                )),
            );
            // Remote live projects must neither mark local recents open_elsewhere nor hide them.
            l.projects = vec![
                Project {
                    id: "remote-delta".into(),
                    path: "/repos/delta".into(),
                    temporary: false,
                },
                Project {
                    id: "remote-tmp".into(),
                    path: "/repos/remote-temp-collision".into(),
                    temporary: true,
                },
            ];
        }
    });

    let entries = all_entries(&rt.state);
    let gamma = entries
        .iter()
        .find(|e| e.path == "/repos/gamma")
        .expect("local /repos/gamma should appear");
    assert!(
        gamma.open_elsewhere,
        "populated home_server.projects should mark /repos/gamma open elsewhere while browsing saved server"
    );
    assert!(
        entries.iter().all(|e| e.path != "/tmp/temp-session"),
        "home_server temporary project should still be filtered while browsing saved server"
    );
    let delta = entries
        .iter()
        .find(|e| e.path == "/repos/delta")
        .expect("local /repos/delta should appear");
    assert!(
        !delta.open_elsewhere,
        "remote project at /repos/delta must not mark local recent open elsewhere"
    );
    assert!(
        entries
            .iter()
            .any(|e| e.path == "/repos/remote-temp-collision"),
        "remote temporary project must not filter local recent at same path"
    );
}

#[test]
fn select_entry_from_remote_browsing_blank_tab_reuses_tab_and_keeps_open_badge() {
    let mut rt = workspace_runtime(false);
    let mut blank_index = 0;
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.server_id = Some("home-srv".into());
        }
        workspace::new_tab(s, tx);
        blank_index = s.workspace.as_ref().unwrap().active_index();
        if let Some(l) = s.screen.launcher_mut() {
            let remote_backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
            crate::launcher::saved_server::activate(
                l,
                Some(crate::launcher::saved_server::Selection::fixture_connected(
                    test_remote_profile("srv-1"),
                    remote_backend,
                    "id-srv-1".into(),
                )),
            );
        }
        // Switch away and back so ui.entries[blank_index].selected_server is populated.
        workspace::select_index(s, 0, tx);
        workspace::select_index(s, blank_index, tx);
        assert!(
            s.screen
                .launcher()
                .is_some_and(|l| l.saved_server.is_some() && l.project.is_none())
        );
        let tabs_before = s.workspace.as_ref().unwrap().tab_count();
        assert!(open(s, tx));
        select_entry(s, "local:/repos/gamma", tx);
        assert_eq!(
            s.workspace.as_ref().unwrap().tab_count(),
            tabs_before,
            "selecting a local recent from a remote-browsing blank tab should reuse that blank tab"
        );
        assert_eq!(s.workspace.as_ref().unwrap().active_index(), blank_index);
        assert!(
            s.screen
                .launcher()
                .is_some_and(|l| l.saved_server.is_none() && l.pending),
            "blank tab should return to the primary host and start opening on it"
        );
        let gamma = Project {
            id: "project-gamma".into(),
            path: "/repos/gamma".into(),
            temporary: false,
        };
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = false;
            l.project = Some(gamma.clone());
        }
        workspace::opened(s, &gamma);
    });

    let open_workspaces: Vec<(usize, &str)> = rt
        .state
        .workspace
        .as_ref()
        .unwrap()
        .open_recent_workspaces()
        .map(|(i, w)| (i, w.folder.as_str()))
        .collect();
    assert!(
        open_workspaces.contains(&(blank_index, "/repos/gamma")),
        "reused blank tab must not keep stale selected_server and drop out of open_recent_workspaces: {open_workspaces:?}"
    );
    let entries = all_entries(&rt.state);
    let gamma = entries
        .iter()
        .find(|e| e.path == "/repos/gamma")
        .expect("/repos/gamma entry");
    assert_eq!(gamma.open_tab_index, Some(blank_index));
}

#[test]
fn select_entry_from_non_blank_saved_server_workspace_without_project_preserves_tab() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.server_id = Some("home-srv".into());
        }
        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: Default::default(),
            file_wrap: None,
            tabs: vec![
                Tab::Workspace(test_workspace(
                    Some("external"),
                    Some("home-srv"),
                    "/repos/alpha",
                    false,
                )),
                Tab::Workspace(test_workspace(
                    Some("srv-1"),
                    Some("id-srv-1"),
                    "/srv/remote-work",
                    false,
                )),
            ],
            active: Some(1),
        });
        ui.fixture_ready();
        s.workspace = Some(ui);
        if let Some(l) = s.screen.launcher_mut() {
            l.project = None;
            let remote_backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
            crate::launcher::saved_server::activate(
                l,
                Some(crate::launcher::saved_server::Selection::fixture_connected(
                    test_remote_profile("srv-1"),
                    remote_backend,
                    "id-srv-1".into(),
                )),
            );
        }
        assert!(open(s, tx));
        select_entry(s, "local:/repos/gamma", tx);
    });

    let ui = rt.state.workspace.as_ref().unwrap();
    assert_eq!(
        ui.tab_count(),
        3,
        "selecting a local recent from a non-blank saved-server workspace tab must open a new primary-host tab"
    );
    assert_eq!(ui.active_index(), 2);
    assert!(
        rt.state
            .screen
            .launcher()
            .is_some_and(|l| l.saved_server.is_none() && l.pending),
        "new tab should be on the primary host opening /repos/gamma"
    );
    let Tab::Workspace(saved_remote) = ui.fixture_tab_saved(1).expect("saved-server tab") else {
        panic!("tab 1 should remain a saved-server workspace tab");
    };
    assert_eq!(saved_remote.folder, "/srv/remote-work");
    assert_eq!(saved_remote.backend_id.as_deref(), Some("srv-1"));

    // Switching back to tab 1 must restore its saved-server binding intact.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = false;
        }
        workspace::select_index(s, 1, tx);
    });
    assert_eq!(
        rt.state
            .screen
            .launcher()
            .and_then(|l| l.saved_server.as_ref())
            .map(|sel| sel.profile.id.as_str()),
        Some("srv-1")
    );
}

#[test]
fn local_temporary_recent_folder_matches_only_primary_host_scope() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.server_id = Some("home-srv".into());
            l.projects.clear();
        }
        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: Default::default(),
            file_wrap: None,
            tabs: vec![
                Tab::Workspace(test_workspace(
                    Some("external"),
                    Some("home-srv"),
                    "/tmp/own-open",
                    true,
                )),
                Tab::Workspace(test_workspace(
                    Some("external"),
                    Some("other-srv"),
                    "/tmp/foreign-server",
                    true,
                )),
                Tab::Workspace(test_workspace(None, None, "/tmp/local-host", true)),
                Tab::Workspace(test_workspace(
                    Some("web"),
                    Some("home-srv"),
                    "/tmp/web-host",
                    true,
                )),
                Tab::Workspace(test_workspace(
                    Some("srv-1"),
                    Some("id-srv-1"),
                    "/tmp/saved-server",
                    true,
                )),
            ],
            active: Some(0),
        });
        ui.fixture_push_closed(
            test_workspace(Some("external"), Some("home-srv"), "/tmp/own-closed", true),
            true,
        );
        ui.fixture_ready();
        s.workspace = Some(ui);
    });

    let assert_matches = |s: &State| {
        assert!(workspace::local_temporary_recent_folder(s, "/tmp/own-open"));
        assert!(workspace::local_temporary_recent_folder(
            s,
            "/tmp/own-closed"
        ));
        assert!(!workspace::local_temporary_recent_folder(
            s,
            "/tmp/foreign-server"
        ));
        assert!(!workspace::local_temporary_recent_folder(
            s,
            "/tmp/local-host"
        ));
        assert!(!workspace::local_temporary_recent_folder(
            s,
            "/tmp/web-host"
        ));
        assert!(!workspace::local_temporary_recent_folder(
            s,
            "/tmp/saved-server"
        ));
    };

    // Directly on primary host.
    assert_matches(&rt.state);

    // While browsing a saved server (primary host scope resolved from home_server).
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            let remote_backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
            crate::launcher::saved_server::activate(
                l,
                Some(crate::launcher::saved_server::Selection::fixture_connected(
                    test_remote_profile("srv-1"),
                    remote_backend,
                    "id-srv-1".into(),
                )),
            );
        }
    });
    assert_matches(&rt.state);
}
