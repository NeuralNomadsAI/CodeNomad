use super::recent_diff::{MAX_RECENT_FOLDERS, merge_recent_folders_diff, upsert_recent_row};
use serde_json::json;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn active_saved_tab_renames_only_existing_rows_without_a_display_snapshot() {
    use crate::{files::test_http::Http, launcher, platform, workspace};
    use codenomad_client::settings::servers::{RemoteServerProfile, admit_profile};

    platform::block_on(async {
        let http = Http::new().await;
        let profile: RemoteServerProfile = serde_json::from_value(json!({
            "id":"studio", "baseUrl":"https://studio.example"
        }))
        .unwrap();
        let host = http.backend.clone();
        let admission = tokio::spawn(async move {
            let headers = format!(
                "HTTP/1.1 200 OK\r\nX-CodeNomad-Backend-Authority: {}\r\nConnection: close\r\n\r\n",
                "b".repeat(43)
            );
            http.accept()
                .await
                .send(&headers, br#"{"apiContract":1,"serverId":"remote"}"#)
                .await;
            http
        });
        let backend = admit_profile(&host, &profile).await.unwrap();
        let http = admission.await.unwrap();
        let mut s = crate::init();
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        let mut l = launcher::Launcher::fixture();
        l.saved_server = Some(launcher::saved_server::Selection::fixture_connected(
            profile,
            backend.clone(),
            "remote".into(),
        ));
        l.connection = Some(backend);
        l.server_id = Some("remote".into());
        let project = crate::catalog::Project {
            id: "p".into(),
            path: "/repo".into(),
            temporary: false,
        };
        l.project = Some(project.clone());
        s.screen = crate::Screen::Launcher(Box::new(l));
        workspace::opened(&mut s, &project);
        let tab = s.workspace.as_ref().unwrap().active_key().to_owned();
        assert!(super::current_recent_rows(&s).is_none());
        super::persist_tab_name(&mut s, &tab, Some("Edited"));
        let read = http.accept().await;
        assert!(
            read.header
                .starts_with("GET /api/backends/studio/api/storage/state/ui?authoritative=1 ")
        );
        read.reply(
            200,
            json!({"recentFolders":[{"path":"/repo","extra":7},{"path":"/other"}]}),
        )
        .await;
        let patch = http.accept().await;
        assert!(
            patch
                .header
                .starts_with("PATCH /api/backends/studio/api/storage/state/ui ")
        );
        assert_eq!(
            patch.body,
            json!({"recentFolders":[{"path":"/repo","extra":7,"projectName":"Edited"},{"path":"/other"}]})
        );
        let saved = patch.body.clone();
        super::persist_tab_name(&mut s, &tab, Some("Later"));
        patch.reply(200, saved).await;
        crate::files::test_http::wait(async {
            while !super::poll_recent_save(&mut s) {
                tokio::task::yield_now().await;
            }
        })
        .await;
        http.accept()
            .await
            .reply(200, json!({"recentFolders":[{"path":"/other"}]}))
            .await;
        crate::files::test_http::wait(async {
            while !s.screen.launcher().unwrap().recent_writes.is_empty() {
                super::poll_recent_save(&mut s);
                tokio::task::yield_now().await;
            }
        })
        .await;
        http.quiet().await;
        assert_eq!(
            super::current_recent_rows(&s).unwrap(),
            vec![json!({"path":"/other"})]
        );
    });
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
#[test]
fn remember_kept_recent_updates_optimistic_snapshot_while_primary_write_is_in_flight() {
    use crate::{backend::Backend, files::test_http::Http, launcher, platform};
    use codenomad_client::settings::servers::RemoteServerProfile;

    platform::block_on(async {
        let http = Http::new().await;
        let profile: RemoteServerProfile = serde_json::from_value(json!({
            "id": "srv-remote",
            "name": "Remote",
            "baseUrl": "http://127.0.0.1:9/"
        }))
        .unwrap();
        let remote = Backend::unauthenticated(&profile.base_url).unwrap();
        let mut s = crate::init();
        let mut l = launcher::Launcher::fixture();
        l.connection = Some(http.backend.clone());
        l.server_id = Some("home".into());
        launcher::saved_server::activate(
            &mut l,
            Some(launcher::saved_server::Selection::fixture_connected(
                profile,
                remote,
                "remote".into(),
            )),
        );
        s.screen = crate::Screen::Launcher(Box::new(l));
        crate::settings::fixture_state(
            &mut s,
            json!({
                "recentFolders": [],
                "remoteServers": [{
                    "id": "srv-remote",
                    "name": "Remote",
                    "baseUrl": "http://127.0.0.1:9/"
                }]
            }),
        );

        super::remember_kept_recent(
            &mut s,
            &http.backend,
            "/tmp/cn-primary-bg",
            100,
            Some("BG Kept"),
        );
        assert_eq!(s.screen.launcher().unwrap().recent_writes.len(), 1);
        assert_eq!(
            crate::settings::recent_folders(&s),
            vec![(
                "/tmp/cn-primary-bg".into(),
                Some(100),
                Some("BG Kept".into())
            )]
        );

        let read = http.accept().await;
        assert!(
            read.header
                .starts_with("GET /api/storage/state/ui?authoritative=1 ")
        );
        read.reply(200, json!({"recentFolders": []})).await;

        let patch = http.accept().await;
        assert!(patch.header.starts_with("PATCH /api/storage/state/ui "));
        assert_eq!(
            patch.body,
            json!({"recentFolders": [{"path": "/tmp/cn-primary-bg", "lastAccessed": 100, "projectName": "BG Kept"}]})
        );

        // A second Keep while the first PATCH is still in flight coalesces into q.rows and
        // updates the local settings snapshot optimistically before the server replies.
        super::remember_kept_recent(
            &mut s,
            &http.backend,
            "/tmp/cn-primary-bg-2",
            200,
            Some("BG Kept 2"),
        );
        assert_eq!(s.screen.launcher().unwrap().recent_writes.len(), 1);
        assert_eq!(
            crate::settings::recent_folders(&s),
            vec![
                (
                    "/tmp/cn-primary-bg-2".into(),
                    Some(200),
                    Some("BG Kept 2".into())
                ),
                (
                    "/tmp/cn-primary-bg".into(),
                    Some(100),
                    Some("BG Kept".into())
                ),
            ]
        );

        let saved_first = patch.body.clone();
        patch.reply(200, saved_first.clone()).await;
        crate::files::test_http::wait(async {
            while !super::poll_recent_save(&mut s) {
                tokio::task::yield_now().await;
            }
        })
        .await;

        let read_second = http.accept().await;
        assert!(
            read_second
                .header
                .starts_with("GET /api/storage/state/ui?authoritative=1 ")
        );
        read_second.reply(200, saved_first).await;

        let patch_second = http.accept().await;
        assert!(
            patch_second
                .header
                .starts_with("PATCH /api/storage/state/ui ")
        );
        assert_eq!(
            patch_second.body,
            json!({"recentFolders": [
                {"path": "/tmp/cn-primary-bg-2", "lastAccessed": 200, "projectName": "BG Kept 2"},
                {"path": "/tmp/cn-primary-bg", "lastAccessed": 100, "projectName": "BG Kept"}
            ]})
        );
        let saved_second = patch_second.body.clone();
        patch_second.reply(200, saved_second).await;
        crate::files::test_http::wait(async {
            while !s.screen.launcher().unwrap().recent_writes.is_empty() {
                super::poll_recent_save(&mut s);
                tokio::task::yield_now().await;
            }
        })
        .await;
        http.quiet().await;
        assert!(s.screen.launcher().unwrap().saved_server.is_some());
        assert_eq!(
            crate::settings::recent_folders(&s),
            vec![
                (
                    "/tmp/cn-primary-bg-2".into(),
                    Some(200),
                    Some("BG Kept 2".into())
                ),
                (
                    "/tmp/cn-primary-bg".into(),
                    Some(100),
                    Some("BG Kept".into())
                ),
            ]
        );
    });
}

#[test]
fn unchanged_windows_duplicates_cannot_undo_a_concurrent_recent_edit() {
    let base = vec![
        json!({"path":r"D:\Repos\Alpha\", "lastAccessed":300,"projectName":"Alpha"}),
        json!({"path":"d:/repos/alpha","lastAccessed":200,"projectName":"Old"}),
    ];
    let next = upsert_recent_row(base.clone(), "/other", 400, None);
    for current in [
        vec![],
        vec![json!({"path":"d:/repos/alpha","projectName":"New","lastAccessed":350})],
    ] {
        let expected = upsert_recent_row(current.clone(), "/other", 400, None);
        assert_eq!(merge_recent_folders_diff(&base, &next, current), expected);
    }
    let mut renamed = base.clone();
    for row in &mut renamed {
        row["projectName"] = "New".into();
    }
    assert!(merge_recent_folders_diff(&base, &renamed, vec![]).is_empty());
}

#[test]
fn reopening_a_saved_folder_keeps_a_concurrent_rename_and_the_newer_timestamp() {
    let initial = vec![json!({"path": "/srv/a", "lastAccessed": 1})];
    let next = upsert_recent_row(initial.clone(), "/srv/a", 5, None);
    assert_eq!(merge_recent_folders_diff(&initial, &next, Vec::new()), next);
    for timestamp in [3, 7] {
        let current =
            vec![json!({"path": "/srv/a", "projectName": "Alpha", "lastAccessed": timestamp})];
        let merged = merge_recent_folders_diff(&initial, &next, current);
        assert_eq!(merged[0]["projectName"], "Alpha");
        assert_eq!(merged[0]["lastAccessed"], timestamp.max(5));
    }
}

#[test]
fn saved_folder_eviction_uses_the_latest_server_access_times() {
    let initial: Vec<_> = (0..MAX_RECENT_FOLDERS)
        .map(|i| json!({"path": format!("/srv/{i}"), "lastAccessed": i}))
        .collect();
    let next = upsert_recent_row(initial.clone(), "/srv/new", 500, None);
    let mut current = initial.clone();
    current[0]["lastAccessed"] = 600.into();
    let merged = merge_recent_folders_diff(&initial, &next, current);
    assert_eq!(merged.len(), MAX_RECENT_FOLDERS);
    assert_eq!(merged[0]["path"], "/srv/0");
    assert_eq!(merged[1]["path"], "/srv/new");
    assert!(!merged.iter().any(|row| row["path"] == "/srv/1"));
}

#[test]
fn merge_recent_folders_diff_preserves_concurrent_remote_edits_and_applies_local_changes() {
    let expected = vec![
        json!({"path": "/srv/alpha", "lastAccessed": 100}),
        json!({"path": "/srv/beta", "lastAccessed": 90}),
    ];
    // Local user renamed alpha and removed beta.
    let next =
        vec![json!({"path": "/srv/alpha", "lastAccessed": 100, "projectName": "Alpha Prime"})];
    // Concurrently, another client opened gamma on the same saved server.
    let current = vec![
        json!({"path": "/srv/gamma", "lastAccessed": 200}),
        json!({"path": "/srv/alpha", "lastAccessed": 100}),
        json!({"path": "/srv/beta", "lastAccessed": 90}),
    ];
    let merged = merge_recent_folders_diff(&expected, &next, current);
    assert_eq!(
        merged,
        vec![
            json!({"path": "/srv/gamma", "lastAccessed": 200}),
            json!({"path": "/srv/alpha", "lastAccessed": 100, "projectName": "Alpha Prime"}),
        ]
    );
}

#[test]
fn merge_recent_folders_diff_handles_non_canonical_paths_without_duplication() {
    let expected = vec![
        json!({"path": r"\\?\C:\repo", "lastAccessed": 100}),
        json!({"path": "~/edited", "lastAccessed": 90}),
        json!({"path": "~/removed", "lastAccessed": 80}),
    ];
    let next = vec![
        json!({"path": r"\\?\C:\repo", "lastAccessed": 100}),
        json!({"path": "~/edited", "lastAccessed": 90, "projectName": "Home"}),
    ];
    let current = vec![
        json!({"path": "/srv/concurrent", "lastAccessed": 200}),
        json!({"path": r"\\?\C:\repo", "lastAccessed": 100}),
        json!({"path": "~/edited", "lastAccessed": 90}),
        json!({"path": "~/removed", "lastAccessed": 80}),
    ];
    let merged = merge_recent_folders_diff(&expected, &next, current);
    assert_eq!(
        merged,
        vec![
            json!({"path": "/srv/concurrent", "lastAccessed": 200}),
            json!({"path": r"\\?\C:\repo", "lastAccessed": 100}),
            json!({"path": "~/edited", "lastAccessed": 90, "projectName": "Home"}),
        ]
    );
}

#[test]
fn merge_recent_folders_diff_updates_and_clears_project_name_across_windows_spellings() {
    // Rename applies to every equivalent Windows spelling in current.
    let expected_set = vec![json!({"path": r"C:\Work\Repo", "lastAccessed": 100})];
    let next_set =
        vec![json!({"path": r"C:\Work\Repo", "lastAccessed": 100, "projectName": "Custom"})];
    let current_set = vec![
        json!({"path": r"C:\Work\Repo", "lastAccessed": 100}),
        json!({"path": "c:/work/repo/", "lastAccessed": 95}),
    ];
    let merged_set = merge_recent_folders_diff(&expected_set, &next_set, current_set);
    assert_eq!(
        merged_set,
        vec![
            json!({"path": r"C:\Work\Repo", "lastAccessed": 100, "projectName": "Custom"}),
            json!({"path": "c:/work/repo/", "lastAccessed": 95, "projectName": "Custom"}),
        ]
    );

    // Clearing projectName (Some -> None) clears every equivalent spelling in current.
    let next_clear = vec![json!({"path": r"C:\Work\Repo", "lastAccessed": 100})];
    let merged_clear = merge_recent_folders_diff(&next_set, &next_clear, merged_set);
    assert_eq!(
        merged_clear,
        vec![
            json!({"path": r"C:\Work\Repo", "lastAccessed": 100}),
            json!({"path": "c:/work/repo/", "lastAccessed": 95}),
        ]
    );
}

#[test]
fn merge_recent_folders_diff_preserves_multi_addition_order_and_enforces_cap() {
    let expected = vec![json!({"path": "/srv/existing-0", "lastAccessed": 100})];
    let next = vec![
        json!({"path": "/srv/new-first", "lastAccessed": 500}),
        json!({"path": "/srv/new-second", "lastAccessed": 499}),
        json!({"path": "/srv/new-third", "lastAccessed": 498}),
        json!({"path": "/srv/existing-0", "lastAccessed": 100}),
    ];
    let current: Vec<serde_json::Value> = (0..MAX_RECENT_FOLDERS)
        .map(|i| json!({"path": format!("/srv/existing-{i}"), "lastAccessed": 100 + i as u64}))
        .collect();
    let merged = merge_recent_folders_diff(&expected, &next, current);
    assert_eq!(merged.len(), MAX_RECENT_FOLDERS);
    assert_eq!(merged[0]["path"], "/srv/new-first");
    assert_eq!(merged[1]["path"], "/srv/new-second");
    assert_eq!(merged[2]["path"], "/srv/new-third");
    assert_eq!(
        merged[3]["path"],
        format!("/srv/existing-{}", MAX_RECENT_FOLDERS - 1)
    );
    assert_eq!(merged[MAX_RECENT_FOLDERS - 1]["path"], "/srv/existing-3");
}

#[test]
fn merge_recent_folders_diff_merges_concurrent_same_path_additions() {
    let expected = vec![];
    let next = vec![
        json!({"path": "/srv/shared", "lastAccessed": 300, "projectName": "Local Name"}),
        json!({"path": "/srv/remote-newer", "lastAccessed": 150}),
    ];
    let current = vec![
        json!({"path": "/srv/shared", "lastAccessed": 200}),
        json!({"path": "/srv/remote-newer", "lastAccessed": 250, "projectName": "Remote Name"}),
    ];
    let merged = merge_recent_folders_diff(&expected, &next, current);
    assert_eq!(
        merged,
        vec![
            json!({"path": "/srv/shared", "lastAccessed": 300, "projectName": "Local Name"}),
            json!({"path": "/srv/remote-newer", "lastAccessed": 250, "projectName": "Remote Name"}),
        ]
    );
}

#[test]
fn touch_active_recent_updates_on_session_activity_coalesces_top_and_preserves_custom_name() {
    let mut s = crate::init();
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let project_a = crate::catalog::Project {
        id: "ws-a".into(),
        path: "/repo/a".into(),
        temporary: false,
    };
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend.clone());
        l.server_id = Some("srv-local".into());
        l.project = Some(project_a.clone());
    }

    // Unloaded state does not enqueue writes.
    super::touch_active_recent_at(&mut s, 2_005);
    assert!(s.screen.launcher().unwrap().recent_writes.is_empty());

    crate::settings::fixture_state(
        &mut s,
        json!({
            "recentFolders": [
                {"path": "/repo/b", "lastAccessed": 2_000, "projectName": "Beta"},
                {"path": "/repo/a", "lastAccessed": 1_000, "projectName": "Alpha"}
            ]
        }),
    );

    // Temporary project and authentication_required are ignored.
    s.screen.launcher_mut().unwrap().project = Some(crate::catalog::Project {
        id: "ws-tmp".into(),
        path: "/repo/tmp".into(),
        temporary: true,
    });
    super::touch_active_recent_at(&mut s, 2_005);
    assert!(s.screen.launcher().unwrap().recent_writes.is_empty());

    s.screen.launcher_mut().unwrap().project = Some(project_a.clone());
    s.screen.launcher_mut().unwrap().authentication_required = true;
    super::touch_active_recent_at(&mut s, 2_005);
    assert!(s.screen.launcher().unwrap().recent_writes.is_empty());
    s.screen.launcher_mut().unwrap().authentication_required = false;

    // Non-top project promotes immediately and preserves custom name.
    super::touch_active_recent_at(&mut s, 2_005);
    assert_eq!(s.screen.launcher().unwrap().recent_writes.len(), 1);
    let rows = super::current_recent_rows(&s).unwrap();
    assert_eq!(rows[0]["path"], "/repo/a");
    assert_eq!(rows[0]["lastAccessed"], 2_005);
    assert_eq!(rows[0]["projectName"], "Alpha");

    // Repeated touch on the top project within 60s is coalesced.
    super::touch_active_recent_at(&mut s, 2_010);
    let rows = super::current_recent_rows(&s).unwrap();
    assert_eq!(rows[0]["lastAccessed"], 2_005);

    // Once 60s elapse, the top project refreshes again.
    super::touch_active_recent_at(&mut s, 62_005);
    let rows = super::current_recent_rows(&s).unwrap();
    assert_eq!(rows[0]["lastAccessed"], 62_005);
    assert_eq!(rows[0]["projectName"], "Alpha");

    // Saved-server deviceTabs path promotes, coalesces within 60s, refreshes after 60s, and keeps name.
    let mut remote_s = crate::init();
    let home_backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let remote_backend =
        crate::backend::Backend::unauthenticated("https://studio.example:9898/").unwrap();
    let profile: codenomad_client::settings::servers::RemoteServerProfile =
        serde_json::from_value(json!({
            "id": "studio", "name": "Studio", "baseUrl": "https://studio.example:9898"
        }))
        .unwrap();
    let key_a = super::super::device_tabs::key("studio", "srv-remote", "/repo/a", false);
    let key_b = super::super::device_tabs::key("studio", "srv-remote", "/repo/b", false);
    if let Some(l) = remote_s.screen.launcher_mut() {
        l.connection = Some(remote_backend.clone());
        l.server_id = Some("srv-remote".into());
        l.saved_server = Some(super::super::saved_server::Selection::fixture_connected(
            profile,
            home_backend,
            "srv-remote".into(),
        ));
        l.project = Some(project_a);
    }
    crate::settings::fixture_state(
        &mut remote_s,
        json!({
            "remoteServers": [
                {"id": "studio", "name": "Studio", "baseUrl": "https://studio.example:9898", "skipTlsVerify": false}
            ],
            "deviceTabs": {
                "computer": {
                    "rows": {
                        (key_a.clone()): {
                            "key": key_a, "profile": "studio", "server": "srv-remote",
                            "path": "/repo/a", "name": "Alpha", "sidecar": false, "time": 1_000
                        },
                        (key_b.clone()): {
                            "key": key_b, "profile": "studio", "server": "srv-remote",
                            "path": "/repo/b", "name": "Beta", "sidecar": false, "time": 2_000
                        }
                    }
                }
            }
        }),
    );
    super::touch_active_recent_at(&mut remote_s, 2_005);
    let mut entries = Vec::new();
    super::super::device_tabs::append(
        &remote_s,
        remote_s.screen.launcher().unwrap(),
        &mut entries,
        None,
    );
    let a = entries.iter().find(|e| e.path == "/repo/a").unwrap();
    assert_eq!(a.last_accessed, Some(2_005));
    assert_eq!(a.display_name, "Alpha");

    super::touch_active_recent_at(&mut remote_s, 2_010);
    let mut entries = Vec::new();
    super::super::device_tabs::append(
        &remote_s,
        remote_s.screen.launcher().unwrap(),
        &mut entries,
        None,
    );
    assert_eq!(
        entries
            .iter()
            .find(|e| e.path == "/repo/a")
            .unwrap()
            .last_accessed,
        Some(2_005)
    );

    super::touch_active_recent_at(&mut remote_s, 62_005);
    let mut entries = Vec::new();
    super::super::device_tabs::append(
        &remote_s,
        remote_s.screen.launcher().unwrap(),
        &mut entries,
        None,
    );
    let a = entries.iter().find(|e| e.path == "/repo/a").unwrap();
    assert_eq!(a.last_accessed, Some(62_005));
    assert_eq!(a.display_name, "Alpha");
}
