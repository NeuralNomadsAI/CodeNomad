use super::*;
use crate::init;
use codenomad_client::{
    agent_api::{Form, FormOwner, FormsSnapshot, Permission},
    http::Http,
};
use serde_json::json;
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

fn saved_workspace(folder: &str, session_id: Option<&str>) -> Workspace {
    Workspace {
        backend_id: Some("external".into()),
        server_id: Some("srv-restore".into()),
        folder: folder.into(),
        project_name: None,
        temporary: false,
        occurrence: 0,
        workspace_id: None,
        active_session_id: session_id.map(str::to_owned),
        drafts: Default::default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    }
}

fn tab_description(rt: &rune::Runtime<State>, tab_key: &str) -> Option<String> {
    let key = format!("t-{tab_key}");
    rt.elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key.as_str()))
        .and_then(|el| el.description)
}

#[test]
fn background_restored_saved_tab_renames_on_its_own_server_without_activation() {
    use crate::{
        files::test_http::{Http, wait},
        launcher::{Launcher, saved_server},
    };
    use codenomad_client::settings::servers::{RemoteServerProfile, admit_profile};

    platform::block_on(async {
        let http = Http::new().await;
        let host = http.backend.clone();
        let profile: RemoteServerProfile = serde_json::from_value(json!({
            "id":"studio", "name":"Studio", "baseUrl":"https://studio.example"
        }))
        .unwrap();
        let admit = tokio::spawn(async move {
            let request = http.accept().await;
            assert!(
                request
                    .header
                    .starts_with("GET /api/backends/studio/api/meta ")
            );
            let headers = format!(
                "HTTP/1.1 200 OK\r\nX-CodeNomad-Backend-Authority: {}\r\nConnection: close\r\n\r\n",
                "a".repeat(43)
            );
            request
                .send(&headers, br#"{"apiContract":1,"serverId":"srv-restore"}"#)
                .await;
            http
        });
        let remote = admit_profile(&host, &profile).await.unwrap();
        let http = admit.await.unwrap();
        let mut ui = Ui::new();
        let saved = |path: &str, profile: &str, server: &str| {
            Tab::Workspace(Workspace {
                backend_id: Some(profile.into()),
                server_id: Some(server.into()),
                ..saved_workspace(path, None)
            })
        };
        ui.fixture_hydrate(Snapshot {
            tabs: vec![
                saved("/first", "studio", "srv-restore"),
                saved("/second", "studio", "srv-restore"),
                Tab::Blank,
                saved("/wrong-profile", "other", "srv-restore"),
                saved("/wrong-server", "studio", "other"),
            ],
            active: Some(0),
            revision: 1,
            saved_at: 1,
            panel_widths: [None, None],
            file_wrap: None,
        });
        ui.fixture_ready();
        let mut l = Launcher::fixture();
        l.openings = ui.openings.clone();
        l.connection = Some(host.clone());
        l.server_id = Some("home".into());
        saved_server::activate(
            &mut l,
            Some(saved_server::Selection::fixture_connected(
                profile,
                remote.clone(),
                "srv-restore".into(),
            )),
        );
        let mut s = init();
        s.screen = crate::Screen::Launcher(Box::new(l));
        let mut tx = Tx::default();
        background_restore::poll(&mut s, &mut ui, &mut tx);
        assert!(ui.entries[1].background_restore.is_some());
        assert!(
            ui.entries[3..]
                .iter()
                .all(|e| e.background_restore.is_none())
        );
        // Switching home cancels the catalogue watch. Hold its requests separately
        // so their cancellation cannot race a fixture reply.
        let mut watches = Vec::new();
        let mut next = async || loop {
            let request = http.accept().await;
            let line = request.header.lines().next().unwrap();
            if line.contains("/api/events") || line.contains("/api/meta ") {
                watches.push(request);
            } else if line.contains("/creation/release ") {
                request.reply(204, json!({})).await;
            } else {
                break request;
            }
        };
        let open = next().await;
        assert!(
            open.header
                .starts_with("POST /api/backends/studio/api/workspaces ")
        );
        assert_eq!(open.body["path"], "/second");
        let receipt = json!({"id":"ws-second","path":"/second","requestId":open.body["requestId"],"location":{"directory":"/second"}});
        open.reply(201, receipt).await;
        wait(async {
            while !background_restore::poll(&mut s, &mut ui, &mut tx) {
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(ui.entries[1].background_only);
        assert_eq!(ui.entries[1].last_selected, 0);
        s.workspace = Some(ui);
        select(&mut s, "tab-2", &mut tx);
        let current = s.screen.launcher().unwrap().connection.as_ref().unwrap();
        assert!(current.client.same_connection(&host.client));
        let entry = &s.workspace.as_ref().unwrap().entries[1];
        assert!(
            entry
                .binding
                .as_ref()
                .unwrap()
                .client
                .same_connection(&remote.client)
        );
        assert!(!remote.client.attestation_revoked());
        assert_eq!(remote.client.server_identity(), Some("srv-restore"));
        assert!(rename_tab(&mut s, "tab-1", "Studio Two"));
        crate::launcher::persist_tab_name(&mut s, "tab-1", Some("Studio Two"));
        assert_eq!(tab_rename_seed(&s, "tab-1").as_deref(), Some("Studio Two"));
        assert_eq!(s.workspace.as_ref().unwrap().entries[1].last_selected, 0);
        let read = tokio::time::timeout(Duration::from_secs(3), next())
            .await
            .expect("missing remote rename");
        assert!(
            read.header
                .starts_with("GET /api/backends/studio/api/storage/state/ui?authoritative=1 ")
        );
        read.send("HTTP/1.1 200 OK\r\nX-CodeNomad-Recent-Folders-Revision: before\r\nConnection: close\r\n\r\n",
            br#"{"recentFolders":[{"path":"/second","lastAccessed":10},{"path":"/first"}]}"#).await;
        let patch = next().await;
        assert!(
            patch
                .header
                .starts_with("PATCH /api/backends/studio/api/storage/state/ui ")
        );
        assert!(
            patch
                .header
                .contains("x-codenomad-recent-folders-revision: before")
        );
        assert_eq!(
            patch.body,
            json!({"recentFolders":[{"path":"/second","lastAccessed":10,"projectName":"Studio Two"},{"path":"/first"}]})
        );
        let saved = patch.body.clone();
        patch.reply(200, saved).await;
    });
}

#[test]
fn restored_inactive_tabs_have_no_unavailable_dot_hydrate_activity_and_pending_and_reuse_project() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = format!("http://{}/", listener.local_addr().unwrap());

    let create_counts: Arc<Mutex<HashMap<String, usize>>> = Arc::new(Mutex::new(HashMap::new()));
    let released: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));

    let creates_srv = create_counts.clone();
    let released_srv = released.clone();
    let stop_srv = stop.clone();

    let server = std::thread::spawn(move || {
        let mut next_id = 0usize;
        while !stop_srv.load(Ordering::Relaxed) {
            let Ok((mut socket, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut raw = Vec::new();
            let mut byte = [0u8; 1];
            let mut ok = true;
            while !raw.ends_with(b"\r\n\r\n") {
                if raw.len() > 16384 || socket.read_exact(&mut byte).is_err() {
                    ok = false;
                    break;
                }
                raw.push(byte[0]);
            }
            if !ok {
                continue;
            }
            let header = String::from_utf8_lossy(&raw).to_string();
            let line = header.lines().next().unwrap_or("").to_string();
            let content_length = header
                .lines()
                .find_map(|l| {
                    l.split_once(':')
                        .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            let mut body_bytes = vec![0u8; content_length];
            if content_length > 0 && socket.read_exact(&mut body_bytes).is_err() {
                continue;
            }
            let mut parts = line.split_whitespace();
            let method = parts.next().unwrap_or("");
            let path = parts.next().unwrap_or("");

            if method == "GET" && path.starts_with("/api/events") {
                let stop_sse = stop_srv.clone();
                std::thread::spawn(move || {
                    let _ = socket.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\n: ok\n\n",
                    );
                    let _ = socket.flush();
                    while !stop_sse.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                });
                continue;
            }

            let (status, resp_body) = if method == "POST" && path == "/api/workspaces" {
                let input: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
                let folder = input["path"].as_str().unwrap().to_owned();
                *creates_srv
                    .lock()
                    .unwrap()
                    .entry(folder.clone())
                    .or_insert(0) += 1;
                let ws_id = match folder.as_str() {
                    "/proj-a" => "ws-a".to_owned(),
                    "/proj-b" => "ws-b".to_owned(),
                    "/proj-c" => "ws-c".to_owned(),
                    _ => {
                        next_id += 1;
                        format!("ws-extra-{next_id}")
                    }
                };
                (
                    "201 Created",
                    json!({
                        "id": ws_id,
                        "requestId": input["requestId"],
                        "path": folder,
                        "location": { "directory": folder }
                    })
                    .to_string(),
                )
            } else if method == "DELETE" && path.starts_with("/api/workspaces/") {
                let ws_id = path.trim_start_matches("/api/workspaces/").to_owned();
                released_srv.lock().unwrap().push(ws_id);
                ("204 No Content", String::new())
            } else if method == "GET"
                && path.starts_with("/workspaces/ws-b/instance/api/session/active")
            {
                (
                    "200 OK",
                    json!({
                        "data": { "ses_b_run": { "type": "busy" } },
                        "paginated": true
                    })
                    .to_string(),
                )
            } else if method == "GET" && path.contains("/instance/api/session/active") {
                (
                    "200 OK",
                    json!({
                        "data": {},
                        "paginated": true
                    })
                    .to_string(),
                )
            } else if method == "GET" && path == "/api/workspaces/ws-c/worktrees" {
                (
                    "200 OK",
                    json!({
                        "worktrees": [{ "directory": "/proj-c", "slug": "root" }]
                    })
                    .to_string(),
                )
            } else if method == "GET" && path.starts_with("/api/workspaces/ws-c/pending-requests") {
                (
                    "200 OK",
                    json!({
                        "supported": true,
                        "directories": [{
                            "directory": "/proj-c",
                            "status": "ok",
                            "locations": [{
                                "location": { "directory": "/proj-c" },
                                "permissions": [{
                                    "id": "perm_c_1",
                                    "sessionID": "ses_c_perm",
                                    "action": "bash",
                                    "resources": ["cargo test"]
                                }],
                                "forms": [{
                                    "id": "form_c_1",
                                    "sessionID": "ses_c_q",
                                    "title": "Confirm",
                                    "fields": [{
                                        "type": "select",
                                        "name": "choice",
                                        "label": "Continue?",
                                        "options": [{ "value": "yes", "label": "Yes" }]
                                    }]
                                }]
                            }]
                        }]
                    })
                    .to_string(),
                )
            } else if method == "GET" && path.ends_with("/worktrees") {
                let dir = if path.contains("/ws-a/") {
                    "/proj-a"
                } else {
                    "/proj-b"
                };
                (
                    "200 OK",
                    json!({ "worktrees": [{ "directory": dir, "slug": "root" }] }).to_string(),
                )
            } else if method == "GET" && path.contains("/pending-requests") {
                let dir = if path.contains("/ws-a/") {
                    "/proj-a"
                } else {
                    "/proj-b"
                };
                (
                    "200 OK",
                    json!({
                        "supported": true,
                        "directories": [{
                            "directory": dir,
                            "status": "ok",
                            "locations": [{
                                "location": { "directory": dir },
                                "permissions": [],
                                "forms": []
                            }]
                        }]
                    })
                    .to_string(),
                )
            } else if method == "GET"
                && let Some(rest) = path.strip_prefix("/workspaces/")
                && let Some((ws_id, tail)) = rest.split_once("/instance/api/session/")
                && !tail.starts_with("active")
            {
                let sid = tail.split('?').next().unwrap_or(tail);
                let dir = match ws_id {
                    "ws-a" => "/proj-a",
                    "ws-b" => "/proj-b",
                    _ => "/proj-c",
                };
                (
                    "200 OK",
                    json!({
                        "data": {
                            "id": sid,
                            "parentID": null,
                            "location": { "directory": dir }
                        }
                    })
                    .to_string(),
                )
            } else if method == "GET" && path.contains("/instance/api/session") {
                ("200 OK", json!({ "data": [] }).to_string())
            } else if method == "GET" && path.contains("/instance/api/agent") {
                ("200 OK", "[]".to_owned())
            } else {
                ("404 Not Found", "{}".to_owned())
            };

            let _ = socket.write_all(
                format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                )
                .as_bytes(),
            );
        }
    });

    let mut s = init();
    let mut ui = Ui::new();
    ui.fixture_hydrate(Snapshot {
        tabs: vec![
            Tab::Workspace(saved_workspace("/proj-a", None)),
            Tab::Workspace(saved_workspace("/proj-b", None)),
            Tab::Workspace(saved_workspace("/proj-c", None)),
        ],
        active: Some(0),
        revision: 1,
        saved_at: 1,
        panel_widths: [None, None],
        file_wrap: None,
    });
    ui.ready = true;

    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.openings = ui.openings.clone();
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    s.workspace = Some(ui);

    let mut rt = rune::Runtime::new(s, crate::view, (1200.0, 800.0), rune::Env::new(false, 1.0));
    rt.poll = Some(crate::poll);

    // 1. Before connecting/restoring, inactive restored tabs must never show the red Unavailable dot.
    rt.frame(0.01);
    let unavailable = crate::strings::t("instanceShell.worktree.unavailable");
    for key in ["tab-0", "tab-1", "tab-2"] {
        let desc = tab_description(&rt, key);
        assert!(
            !desc.as_deref().is_some_and(|d| d.contains(unavailable)),
            "restored tab {key} must not show Unavailable status before open, got {desc:?}"
        );
    }

    // 2. Connect the launcher and trigger startup resume.
    let conn = Backend {
        client: Http::new().unwrap(),
        base: address,
        workspace: String::new(),
        session: String::new(),
        client_id: "fixture-client".into(),
        session_directory: None,
        fresh_mode: false,
    };
    rt.update(|s, tx| {
        crate::launcher::apply_connected_for_test(s, conn, "srv-restore".into(), tx);
    });

    // Poll until active tab and both inactive tabs have opened and hydrated active + pending state.
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        rt.frame(0.02);
        let ui = rt.state.workspace.as_ref().unwrap();
        let all_opened = ui.entries.iter().all(|e| e.project.is_some());
        let b_working = ui.entries[1].idle_markers.any_working();
        let c_pending = ui.entries[2].idle_markers.any_needs_input();
        if all_opened && b_working && c_pending && !rt.state.screen.launcher().unwrap().pending {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for background restore + hydration: projects={:?}, b_working={b_working}, c_pending={c_pending}",
            ui.entries
                .iter()
                .map(|e| e.project.as_ref().map(|p| p.id.clone()))
                .collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    // Verify rendered tab strip shows Working on tab-1 (/proj-b) and Permission on tab-2 (/proj-c)
    // without ever clicking those inactive tabs.
    rt.frame(0.02);
    let working_label = crate::strings::t("instanceTab.status.working");
    let permission_label = crate::strings::t("instanceTab.status.permission");
    assert!(
        tab_description(&rt, "tab-1")
            .as_deref()
            .is_some_and(|d| d.contains(working_label)),
        "inactive tab-1 must surface Working status, got {:?}",
        tab_description(&rt, "tab-1")
    );
    assert!(
        tab_description(&rt, "tab-2")
            .as_deref()
            .is_some_and(|d| d.contains(permission_label)),
        "inactive tab-2 must surface Permission status for pending questions/permissions, got {:?}",
        tab_description(&rt, "tab-2")
    );
    {
        let ui = rt.state.workspace.as_ref().unwrap();
        assert!(!ui.entries[0].background_only);
        assert!(ui.entries[1].background_only);
        assert!(ui.entries[2].background_only);
        assert_eq!(
            ui.entries[2].idle_markers.row_status("ses_c_q", 1.0, false),
            Some(SessionRowStatus::NeedsInput)
        );
        assert_eq!(
            ui.entries[2]
                .idle_markers
                .row_status("ses_c_perm", 1.0, false),
            Some(SessionRowStatus::NeedsPermission)
        );
    }

    // 3. Clicking the background-restored tab-2 reuses `ws-c` without creating a second workspace.
    rt.update(|s, tx| select(s, "tab-2", tx));
    let deadline = Instant::now() + Duration::from_secs(4);
    while rt.state.screen.launcher().unwrap().pending {
        assert!(Instant::now() < deadline);
        rt.frame(0.02);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        rt.state
            .screen
            .launcher()
            .unwrap()
            .project
            .as_ref()
            .map(|p| p.id.as_str()),
        Some("ws-c")
    );
    assert!(!rt.state.workspace.as_ref().unwrap().entries[2].background_only);
    assert_eq!(
        create_counts.lock().unwrap().get("/proj-c").copied(),
        Some(1),
        "activating a background-restored tab must reuse its project instead of calling POST /api/workspaces again"
    );

    // 4. Closing inactive background-restored tab-1 releases `ws-b` on the server.
    rt.update(|s, tx| close(s, "tab-1", tx));
    let deadline = Instant::now() + Duration::from_secs(4);
    while !released.lock().unwrap().iter().any(|id| id == "ws-b") {
        assert!(Instant::now() < deadline);
        rt.frame(0.02);
        std::thread::sleep(Duration::from_millis(5));
    }

    stop.store(true, Ordering::Relaxed);
    server.join().unwrap();
}

#[test]
fn apply_pending_snapshot_fences_newer_sse_and_settled_requests_while_pruning_stale_ones() {
    let mut tracker = Tracker::default();
    tracker.observe_permission_asked("ses_old", "perm_stale".into(), None, 1.0, false);
    tracker.observe_form_created("ses_old", "form_stale".into(), None, 1.0, false);

    let started_at = codenomad_client::stream::pending_observation();

    // Newer SSE events arriving while the pending snapshot was in flight:
    let newer_obs = codenomad_client::stream::pending_observation();
    tracker.observe_form_created("ses_new", "form_newer".into(), None, 2.0, false);
    tracker.stamp_pending_hint(true, "ses_new", "form_newer", newer_obs);
    tracker.observe_permission_replied("ses_settled", "perm_settled");

    let snapshot = FormsSnapshot {
        forms: vec![Form {
            id: "form_live".into(),
            title: "Question".into(),
            fields: Vec::new(),
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: FormOwner::OtherSession("ses_live".into()),
        }],
        global_complete: true,
        scanned_global_directories: vec!["/proj".into()],
        scanned_unscoped_global: false,
        scanned_other_sessions: Vec::new(),
        attempted_global_directories: Vec::new(),
        external_item_directories: vec![("form_live".into(), "/proj".into())],
        external_permissions: vec![Permission {
            id: "perm_settled".into(),
            session_id: "ses_settled".into(),
            action: "bash".into(),
            resources: Vec::new(),
            message: String::new(),
            supported: true,
            save: vec!["*".into()],
            can_save: true,
            tool: None,
            diff: None,
            detail: None,
            review_v2: false,
        }],
        external_permissions_known: true,
        external_permissions_complete: true,
    };

    assert!(tracker.apply_pending_snapshot(&snapshot, started_at, 3.0, false));
    // Live form from snapshot is added.
    assert_eq!(
        tracker.row_status("ses_live", 3.0, false),
        Some(SessionRowStatus::NeedsInput)
    );
    // Newer SSE form started after `started_at` survives pruning.
    assert_eq!(
        tracker.row_status("ses_new", 3.0, false),
        Some(SessionRowStatus::NeedsInput)
    );
    // Already-settled permission is not resurrected by the stale snapshot.
    assert_eq!(tracker.row_status("ses_settled", 3.0, false), None);
    // Stale pre-snapshot pending items absent from the complete snapshot are pruned.
    assert_eq!(tracker.row_status("ses_old", 3.0, false), None);
}

#[test]
fn shell_restore_deleted_session_rejects_late_pending_form() {
    let mut tracker = Tracker::default();
    let started = codenomad_client::stream::pending_observation();
    tracker.remove("ses_deleted");
    let snapshot = FormsSnapshot::complete(vec![Form {
        id: "form_old".into(),
        title: "Question".into(),
        fields: Vec::new(),
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::OtherSession("ses_deleted".into()),
    }]);
    tracker.apply_pending_snapshot(&snapshot, started, 2.0, false);
    assert_eq!(tracker.row_status("ses_deleted", 2.0, false), None);
    assert!(!tracker.any_needs_input());
}

#[test]
fn shell_restore_partial_scan_retires_only_covered_forms() {
    let mut tracker = Tracker::default();
    for (sid, fid, dir) in [
        ("ses_ok", "form_ok", "/ok"),
        ("ses_bad", "form_bad", "/broken"),
    ] {
        tracker.observe_form_created(sid, fid.into(), None, 1.0, false);
        tracker.record_request_dir(true, fid, dir);
    }
    let started = codenomad_client::stream::pending_observation();
    tracker.observe_form_created("ses_new", "form_new".into(), None, 1.5, false);
    tracker.record_request_dir(true, "form_new", "/ok");
    tracker.stamp_pending_hint(
        true,
        "ses_new",
        "form_new",
        codenomad_client::stream::pending_observation(),
    );
    let mut snapshot = FormsSnapshot::complete(Vec::new());
    snapshot.global_complete = false;
    snapshot.scanned_global_directories = vec!["/ok".into()];
    snapshot.attempted_global_directories = vec!["/ok".into(), "/broken".into()];
    snapshot.external_permissions_known = true;
    tracker.apply_pending_snapshot(&snapshot, started, 2.0, false);
    for sid in ["ses_bad", "ses_new"] {
        assert_eq!(
            tracker.row_status(sid, 2.0, false),
            Some(SessionRowStatus::NeedsInput)
        );
    }
    assert_eq!(tracker.row_status("ses_ok", 2.0, false), None);
}
