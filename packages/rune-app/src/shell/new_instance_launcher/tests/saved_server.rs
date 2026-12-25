use super::super::*;
use super::workspace_runtime;
use crate::{backend::Backend, workspace::Tab};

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
fn a_saved_server_tab_lists_that_servers_recents_and_opens_on_it() {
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
                Tab::Workspace(test_workspace(None, None, "/repos/alpha", false)),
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
            let selection = crate::launcher::saved_server::Selection::fixture_connected(
                test_remote_profile("srv-1"),
                remote_backend,
                "id-srv-1".into(),
            );
            *selection.recent_folders.lock().unwrap() =
                Some(crate::workspace::saved_server::RemoteRecentsSnapshot {
                    folders: vec![serde_json::json!({ "path": "/srv/remote-recent" })],
                    sidecars: Default::default(),
                    devices: Default::default(),
                });
            crate::launcher::saved_server::activate(l, Some(selection));
        }

        let paths: Vec<String> = all_entries(s).into_iter().map(|e| e.path).collect();
        assert_eq!(paths, ["/srv/remote-work", "/srv/remote-recent"]);
        assert!(open(s, tx));
        select_entry(s, "local:/srv/remote-recent", tx);
    });

    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 3);
    assert!(rt.state.screen.launcher().is_some_and(|l| {
        l.pending
            && l.saved_server
                .as_ref()
                .is_some_and(|selected| selected.profile.id == "srv-1")
    }));
}

#[test]
fn temporary_recent_folder_matches_only_the_server_on_screen() {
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

    // Directly on primary host.
    let matches = |s: &State, folder| workspace::temporary_recent_folder(s, folder);
    assert!(matches(&rt.state, "/tmp/own-open"));
    assert!(matches(&rt.state, "/tmp/own-closed"));
    for other in [
        "/tmp/foreign-server",
        "/tmp/local-host",
        "/tmp/web-host",
        "/tmp/saved-server",
    ] {
        assert!(!matches(&rt.state, other));
    }

    // While a saved server is on screen, its temporary folders are the ones that count.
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
    assert!(matches(&rt.state, "/tmp/saved-server"));
    assert!(!matches(&rt.state, "/tmp/own-open"));
}
