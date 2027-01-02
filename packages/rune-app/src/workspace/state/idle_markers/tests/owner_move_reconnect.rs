use super::super::super::catalogue::families::{exact_key, owned_directory_keys};
use super::super::super::strip::{build_tab_scope, same_tab_host};
use super::super::super::{Cache, Entry, Tab, Ui, Workspace, entry, opened};
use super::super::{
    ActiveHydration, ActiveHydrationReply, OwnedDirectoriesFetch, ParentLookup,
    ParentLookupOutcome, ParentLookupReply, PendingHydration, Tracker, hints::apply_hints, poll,
    share_pending,
};
use crate::{
    agent::{Handle as AgentHandle, Ui as AgentUi},
    agent_api::{FormsSnapshot, Permission},
    backend::Backend,
    catalog::Project,
    files::test_http::{Http, wait},
};
use codenomad_client::{
    bounded,
    stream::{CatalogueWatch, SessionActivityHint, SessionActivityKind, pending_observation},
};
use serde_json::json;
use std::collections::HashSet;

async fn attested_http(server: &str) -> Http {
    let http = Http::new().await;
    let client = http.backend.clone();
    let task = tokio::spawn(async move { client.attest_server().await });
    http.accept()
        .await
        .reply(200, json!({"apiContract": 1, "serverId": server}))
        .await;
    assert_eq!(wait(task).await.unwrap().unwrap(), server);
    http
}

async fn attested_at_same_url(server: &str, http: &Http) -> Backend {
    let other = Backend::unauthenticated(&http.backend.base).unwrap();
    let probe = other.clone();
    let task = tokio::spawn(async move { probe.attest_server().await });
    http.accept()
        .await
        .reply(200, json!({"apiContract": 1, "serverId": server}))
        .await;
    assert_eq!(wait(task).await.unwrap().unwrap(), server);
    other
}

fn tab_for(id: &str, path: &str, backend: &Backend, local: bool) -> Entry {
    let saved = Workspace {
        backend_id: (!local).then(|| "studio".into()),
        server_id: (!local)
            .then(|| backend.client.server_identity().map(str::to_owned))
            .flatten(),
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
    tab.owned_directories = Some((id.into(), owned_directory_keys(path, &[])));
    tab.binding = Some(backend.clone());
    tab.idle_markers.active_hydration_workspace = Some(id.into());
    tab.idle_markers.pending_hydration_workspace = Some(id.into());
    tab
}

fn empty_scan(directory: &str) -> FormsSnapshot {
    let mut snapshot = FormsSnapshot::complete(vec![]);
    snapshot.scanned_global_directories = vec![directory.into()];
    snapshot.attempted_global_directories = vec![directory.into()];
    snapshot.external_permissions_known = true;
    snapshot.external_permissions_complete = true;
    snapshot
}

fn hint(
    workspace: &str,
    session: &str,
    directory: Option<&str>,
    kind: SessionActivityKind,
) -> SessionActivityHint {
    SessionActivityHint {
        workspace: workspace.into(),
        session: session.into(),
        directory: directory.map(str::to_owned),
        observed: pending_observation(),
        updated: None,
        kind,
    }
}

#[test]
fn closing_child_tab_flushes_settlements_and_live_requests_before_removal() {
    crate::platform::block_on(async {
        let http = attested_http("srv-a").await;
        let mut s = crate::init();
        let mut ui = Ui::new();
        ui.clock = 2.0;

        // Child tab `/repo/sub` has a live permission + a settled form in its stashed agent cache;
        // parent tab `/repo` has no worktree inventory yet and already holds the settled form.
        let mut child = tab_for("sub", "/repo/sub", &http.backend, false);
        let mut parent = tab_for("parent", "/repo", &http.backend, false);
        parent.owned_directories = None;
        parent.idle_markers.observe_form_created(
            "ses_child",
            "frm_done".into(),
            Some(None),
            1.0,
            false,
        );
        parent
            .idle_markers
            .record_request_dir(true, "frm_done", "/repo/sub");

        let mut agent = AgentUi::new(AgentHandle::test_for_session("ses_child"));
        agent.apply_permissions(Some(vec![Permission {
            id: "perm_live".into(),
            session_id: "ses_child".into(),
            action: "edit".into(),
            resources: vec!["src/lib.rs".into()],
            message: String::new(),
            tool: None,
            diff: None,
            save: vec!["*".into()],
            can_save: true,
            supported: true,
            detail: None,
            review_v2: false,
        }]));
        agent.resolve_request(true, "frm_done");
        s.agent = Some(agent);
        child.cache = Some(Cache::park_for_test(&mut s));
        child.idle_markers.observe_permission_asked(
            "ses_child",
            "perm_live".into(),
            Some(None),
            1.0,
            false,
        );
        child
            .idle_markers
            .set_directory("ses_child", "/repo/sub".into());
        child.idle_markers.pending_changed = false;

        ui.entries = vec![child, parent];
        super::super::authority::flush_before_close_in(&mut ui, 0, true, false);
        ui.entries.remove(0);

        // Settled form was retired on parent; live permission was inherited/preserved on parent.
        let parent_markers = &ui.entries[0].idle_markers;
        assert!(
            parent_markers.has_pending_input_for("ses_child"),
            "live permission must survive child tab close on parent"
        );
        assert!(
            !parent_markers
                .sessions
                .get("ses_child")
                .is_some_and(|m| m.pending_forms.contains_key("frm_done")),
            "confirmed settlement from closing child must retire parent's form"
        );
    });
}

#[test]
fn move_cancels_pending_hydration_clears_inherited_parent_and_fences_pre_move_lookup() {
    crate::platform::block_on(async {
        let http = attested_http("srv-a").await;
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let (watch, _task) = CatalogueWatch::new(http.backend.clone(), s.wake.clone());
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(http.backend.clone());
            l.catalogue_watch = Some(watch);
            l.authentication_required = true;
        }

        let mut sub = tab_for("sub", "/repo/sub", &http.backend, false);
        let parent = tab_for("parent", "/repo", &http.backend, false);
        let mut dest = tab_for("dest", "/other", &http.backend, false);

        // 1. Subproject observes a permission and relays it (inherited) to parent.
        let ask_obs = pending_observation();
        sub.idle_markers
            .observe_permission_asked("ses_m", "perm_m".into(), Some(None), 1.0, false);
        sub.idle_markers
            .record_request_dir(false, "perm_m", "/repo/sub");
        sub.idle_markers
            .stamp_pending_hint(false, "ses_m", "perm_m", ask_obs);
        sub.idle_markers.set_directory("ses_m", "/repo/sub".into());

        // Pre-move pending hydration is in flight on dest (empty scan of /other before move).
        let (stale_tx, stale_rx) = bounded(1);
        let (stale_cancel, _hold) = bounded(1);
        stale_tx.try_send(empty_scan("/other")).unwrap();
        dest.idle_markers.pending_hydration = Some(PendingHydration {
            workspace_id: "dest".into(),
            backend: Some(http.backend.clone()),
            watch_id: 0,
            generation: 0,
            started_at: pending_observation(),
            reply: stale_rx,
            _cancel: stale_cancel,
        });
        dest.idle_markers.pending_hydration_needed = false;

        let mut ui = Ui::new();
        ui.entries = vec![sub, parent, dest];
        share_pending(&mut ui.entries, true, 1.5, false);
        assert!(ui.entries[1].idle_markers.has_pending_input_for("ses_m"));

        // 2. ses_m moves from /repo/sub to /other; bridge notifies sub and dest (NOT parent,
        //    which only inherited ses_m client-side).
        let move_sub = hint(
            "sub",
            "ses_m",
            Some("/repo/sub"),
            SessionActivityKind::Moved,
        );
        let move_dest = hint("dest", "ses_m", Some("/other"), SessionActivityKind::Moved);
        let ask_dest = hint(
            "dest",
            "ses_m",
            Some("/other"),
            SessionActivityKind::PermissionAsked("perm_m".into()),
        );
        apply_hints(
            &mut ui,
            &mut s,
            0,
            0,
            [move_sub, move_dest, ask_dest].into(),
            2.0,
            false,
        );

        assert!(
            !ui.entries[0].idle_markers.has_pending_input_for("ses_m"),
            "source tab must drop moved session"
        );
        assert!(
            !ui.entries[1].idle_markers.has_pending_input_for("ses_m"),
            "parent tab must drop pre-move inherited interruption without leaving a ghost badge"
        );
        assert!(
            ui.entries[2].idle_markers.has_pending_input_for("ses_m"),
            "destination tab must keep its direct post-move interruption"
        );
        assert!(
            ui.entries[2].idle_markers.pending_hydration.is_none()
                && ui.entries[2].idle_markers.pending_hydration_needed,
            "observe_moved must cancel pre-move pending hydration and re-arm post-move refresh"
        );
        assert!(
            !ui.entries[0]
                .idle_markers
                .request_dirs
                .contains_key(&(false, "perm_m".into())),
            "removing moved session must drop its stale pre-move request_dirs entry"
        );

        // 3. A pre-move ParentLookup returning LocatedElsewhere must stamp lookup.started_at,
        //    never masking a newer post-move ActiveHydration on dest.
        let pre_move_lookup_start = pending_observation();
        let post_move_active_start = pending_observation();
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = false;
            l.catalogue_watch = None;
        }
        let (lookup_tx, lookup_rx) = bounded(1);
        let (lookup_cancel, _hold_l) = bounded(1);
        lookup_tx
            .try_send(ParentLookupReply {
                outcome: ParentLookupOutcome::LocatedElsewhere,
                child: None,
                directory: None,
            })
            .unwrap();
        ui.entries[2].idle_markers.parent_lookup = Some(ParentLookup {
            started_at: pre_move_lookup_start,
            workspace_id: "dest".into(),
            backend: http.backend.clone(),
            session_id: "ses_moved_working".into(),
            reply: lookup_rx,
            _cancel: lookup_cancel,
        });
        ui.entries[2]
            .idle_markers
            .observe_working("ses_moved_working", None, 2.1, false);
        // Backdate marker activity to before pre_move_lookup_start so lookup is not skipped by `newer`.
        if let Some(m) = ui.entries[2]
            .idle_markers
            .sessions
            .get_mut("ses_moved_working")
        {
            m.activity_observed = pre_move_lookup_start - 1;
        }
        ui.entries[2]
            .idle_markers
            .recent_activity
            .insert("ses_moved_working".into(), pre_move_lookup_start - 1);

        let (active_tx, active_rx) = bounded(1);
        let (active_cancel, _hold_a) = bounded(1);
        active_tx
            .try_send(ActiveHydrationReply::Snapshot(
                codenomad_client::catalog::ActiveSessions {
                    ids: HashSet::from(["ses_moved_working".into()]),
                    complete: true,
                    next_cursor: None,
                    had_unresolved: false,
                },
            ))
            .unwrap();
        poll(&mut s, &mut ui, 2.2, &mut rune::Tx::default());
        ui.entries[2].idle_markers.active_hydration = Some(ActiveHydration {
            workspace_id: "dest".into(),
            backend: Some(http.backend.clone()),
            watch_id: ui.entries[2].idle_markers.watch_id,
            generation: ui.entries[2].idle_markers.watch_generation,
            started_at: post_move_active_start,
            reply: active_rx,
            _cancel: active_cancel,
        });
        poll(&mut s, &mut ui, 2.3, &mut rune::Tx::default());
        assert!(
            ui.entries[2].idle_markers.is_working("ses_moved_working"),
            "pre-move LocatedElsewhere lookup must not fence newer post-move ActiveHydration"
        );
    });
}

#[test]
fn reconnect_to_different_server_on_same_url_and_path_isolates_hints_fetches_scope_and_icon() {
    crate::platform::block_on(async {
        let http = attested_http("srv-a").await;
        // Same base URL and same folder paths, but attested as a DIFFERENT server "srv-b".
        let backend_a = http.backend.clone();
        let backend_b = attested_at_same_url("srv-b", &http).await;
        assert_eq!(backend_a.base, backend_b.base);

        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let (watch_a, _task) = CatalogueWatch::new(backend_a.clone(), s.wake.clone());
        let watch_a_id = watch_a.id();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend_a.clone());
            l.catalogue_watch = Some(watch_a);
        }

        // Local-style tabs (`backend_id: None`, `server_id: None`) on the SAME URL/path
        // but bound to distinct attested servers "srv-a" and "srv-b".
        let mut tab_a_parent = tab_for("ws_same", "/repo", &backend_a, true);
        let mut tab_b_child = tab_for("ws_same", "/repo/sub", &backend_b, true);
        tab_a_parent.idle_markers.observe_permission_asked(
            "ses_shared",
            "perm_a".into(),
            Some(None),
            1.0,
            false,
        );
        tab_a_parent
            .idle_markers
            .set_directory("ses_shared", "/repo/sub".into());
        tab_b_child.idle_markers.observe_permission_asked(
            "ses_shared",
            "perm_b".into(),
            Some(None),
            1.0,
            false,
        );
        tab_b_child
            .idle_markers
            .set_directory("ses_shared", "/repo/sub".into());

        // 1. same_tab_host & build_tab_scope must NOT let srv-b's /repo/sub tab mask srv-a's /repo badge.
        assert!(
            !same_tab_host(&tab_a_parent, &tab_b_child),
            "distinct attested servers on the same URL must never match same_tab_host"
        );
        let entries = [tab_a_parent, tab_b_child];
        let empty = HashSet::new();
        let scope_a = build_tab_scope(&entries, 0, 0, &s, &empty);
        assert!(
            entries[0].idle_markers.any_needs_input_in_scope(&scope_a),
            "srv-b's nested tab must never mask srv-a's interruption"
        );

        // 2. apply_hints from srv-a's catalogue_watch with identical workspace ID must NOT touch srv-b.
        let mut ui = Ui::new();
        ui.entries = entries.into();
        let b_watch_id_before = ui.entries[1].idle_markers.watch_id;
        let b_watch_gen_before = ui.entries[1].idle_markers.watch_generation;
        apply_hints(
            &mut ui,
            &mut s,
            watch_a_id,
            7,
            [
                hint(
                    "ws_same",
                    "ses_shared",
                    Some("/repo/sub"),
                    SessionActivityKind::Deleted,
                ),
                hint(
                    "ws_same",
                    "ses_only_a",
                    Some("/repo"),
                    SessionActivityKind::Working,
                ),
            ]
            .into(),
            2.0,
            false,
        );
        assert!(
            !ui.entries[0]
                .idle_markers
                .has_pending_input_for("ses_shared")
        );
        assert!(ui.entries[0].idle_markers.is_working("ses_only_a"));
        assert!(
            ui.entries[1]
                .idle_markers
                .has_pending_input_for("ses_shared"),
            "srv-a's Deleted hint must never clear srv-b's interruption"
        );
        assert!(
            !ui.entries[1].idle_markers.is_working("ses_only_a"),
            "srv-a's Working hint must never leak into srv-b"
        );
        assert_eq!(
            ui.entries[1].idle_markers.watch_id, b_watch_id_before,
            "srv-a's watch_id must not overwrite srv-b's watch_id"
        );
        assert_eq!(
            ui.entries[1].idle_markers.watch_generation, b_watch_gen_before,
            "srv-a's watch_generation must not overwrite srv-b's watch_generation"
        );

        // 3. Late PendingHydration / ActiveHydration / OwnedDirectoriesFetch captured on srv-a
        //    must be rejected once the tab is bound to srv-b (same ws_id, same path, same generation).
        if let Some(l) = s.screen.launcher_mut() {
            l.catalogue_watch = None;
            l.connection = Some(backend_b.clone());
        }
        let (pend_tx, pend_rx) = bounded(1);
        let (pend_cancel, _p) = bounded(1);
        pend_tx.try_send(empty_scan("/repo/sub")).unwrap();
        ui.entries[1].idle_markers.pending_hydration = Some(PendingHydration {
            workspace_id: "ws_same".into(),
            backend: Some(backend_a.clone()),
            watch_id: ui.entries[1].idle_markers.watch_id,
            generation: ui.entries[1].idle_markers.watch_generation,
            started_at: pending_observation(),
            reply: pend_rx,
            _cancel: pend_cancel,
        });
        let (act_tx, act_rx) = bounded(1);
        let (act_cancel, _a) = bounded(1);
        act_tx
            .try_send(ActiveHydrationReply::Snapshot(
                codenomad_client::catalog::ActiveSessions {
                    ids: HashSet::from(["ses_ghost_a".into()]),
                    complete: true,
                    next_cursor: None,
                    had_unresolved: false,
                },
            ))
            .unwrap();
        ui.entries[1].idle_markers.active_hydration = Some(ActiveHydration {
            workspace_id: "ws_same".into(),
            backend: Some(backend_a.clone()),
            watch_id: ui.entries[1].idle_markers.watch_id,
            generation: ui.entries[1].idle_markers.watch_generation,
            started_at: pending_observation(),
            reply: act_rx,
            _cancel: act_cancel,
        });
        let (dirs_tx, dirs_rx) = bounded(1);
        let (dirs_cancel, _d) = bounded(1);
        dirs_tx
            .try_send(Some(owned_directory_keys("/stale-a", &[])))
            .unwrap();
        ui.entries[1].idle_markers.owned_dirs_fetch = Some(OwnedDirectoriesFetch {
            workspace_id: "ws_same".into(),
            backend: Some(backend_a.clone()),
            generation: ui.entries[1].idle_markers.owned_dirs_generation,
            reply: dirs_rx,
            _cancel: dirs_cancel,
        });

        poll(&mut s, &mut ui, 3.0, &mut rune::Tx::default());
        assert!(
            ui.entries[1]
                .idle_markers
                .has_pending_input_for("ses_shared"),
            "late empty PendingHydration from srv-a must never mask srv-b's interruption"
        );
        assert!(
            !ui.entries[1].idle_markers.is_working("ses_ghost_a"),
            "late ActiveHydration from srv-a must never pollute srv-b"
        );
        assert!(
            !ui.entries[1]
                .owned_directories
                .as_ref()
                .is_some_and(|(_, dirs)| dirs.contains(&exact_key("/stale-a").unwrap())),
            "late OwnedDirectoriesFetch from srv-a must never overwrite srv-b"
        );

        // 4. Re-opening the same folder on srv-b via `workspace::opened` (same external
        //    backend slot with unattested saved server_id) clears srv-a's coverage and
        //    settlements so srv-a's history cannot suppress srv-b's interruptions.
        let mut tab_reconn = tab_for("ws_same", "/repo", &backend_a, false);
        if let Tab::Workspace(saved) = &mut tab_reconn.saved {
            saved.backend_id = Some("external".into());
            saved.server_id = None;
        }
        tab_reconn.idle_markers.retire_request(false, "perm_reused");
        tab_reconn.idle_markers.apply_pending_snapshot(
            &empty_scan("/repo"),
            pending_observation(),
            3.5,
            false,
        );
        ui.entries = vec![tab_reconn];
        ui.active = 0;
        s.workspace = Some(ui);
        opened(
            &mut s,
            &Project {
                id: "ws_same".into(),
                path: "/repo".into(),
                temporary: false,
            },
        );
        let mut ui = s.workspace.take().unwrap();
        assert!(
            matches!(&ui.entries[0].saved, Tab::Workspace(w) if w.backend_id.as_deref() == Some("external") && w.server_id.is_none()),
            "re-open must stay in the same workspace slot and clear idle_markers via same_server_attachment"
        );
        ui.entries[0].idle_markers.observe_permission_asked(
            "ses_new_b",
            "perm_reused".into(),
            Some(None),
            4.0,
            false,
        );
        assert!(
            ui.entries[0]
                .idle_markers
                .has_pending_input_for("ses_new_b"),
            "srv-a's retired request must not suppress a permission after reconnecting to srv-b"
        );

        // 5. Icon status isolates identical session IDs across distinct servers.
        let mut t_a = Tracker::default();
        let mut t_b = Tracker::default();
        t_a.observe_working("ses_same", Some(None), 1.0, false);
        t_a.observe_idle("ses_same", Some(None), 2.0);
        t_a.mark_viewed("ses_same", false, true);
        t_b.observe_working("ses_same", Some(None), 1.0, false);
        t_b.observe_idle("ses_same", Some(None), 2.0);
        let status = Tracker::icon_status_by_scope(
            [
                (Some("srv-a"), "tab-a", &t_a),
                (Some("srv-b"), "tab-b", &t_b),
            ]
            .into_iter(),
        );
        assert_eq!(
            status.finished, 1,
            "viewing ses_same on srv-a must not suppress finished count on srv-b"
        );
    });
}

#[test]
fn replacing_catalogue_watch_with_same_generation_rehydrates_finished_sessions() {
    use crate::workspace::{self, SessionRowStatus, Snapshot};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    };
    use std::time::{Duration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let phase2 = Arc::new(AtomicBool::new(false));
    let active_calls = Arc::new(AtomicUsize::new(0));
    let (sse_connected_tx, sse_connected_rx) = mpsc::channel::<()>();
    let (sse_close_tx, sse_close_rx) = mpsc::channel::<()>();

    let stop_srv = stop.clone();
    let phase2_srv = phase2.clone();
    let active_calls_srv = active_calls.clone();
    let server = std::thread::spawn(move || {
        let mut sse_close_rx = Some(sse_close_rx);
        for stream in listener.incoming().flatten() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let mut stream = stream;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                continue;
            }
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("");
            if path.starts_with("/api/events") {
                let close_rx = sse_close_rx.take();
                let connected_tx = sse_connected_tx.clone();
                std::thread::spawn(move || {
                    let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
                    if stream.write_all(header.as_bytes()).is_err() {
                        return;
                    }
                    let frame = "data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"ws1\",\"status\":\"connected\",\"generation\":1}\n\n";
                    let _ = stream.write_all(frame.as_bytes());
                    let _ = stream.flush();
                    let _ = connected_tx.send(());
                    if let Some(rx) = close_rx {
                        let _ = rx.recv();
                    }
                });
                continue;
            }
            let (status, body) = if path.starts_with("/workspaces/ws1/instance/api/session/active")
            {
                active_calls_srv.fetch_add(1, Ordering::SeqCst);
                if phase2_srv.load(Ordering::SeqCst) {
                    ("200 OK", r#"{"data":{},"paginated":true}"#.to_string())
                } else {
                    (
                        "200 OK",
                        r#"{"data":{"ses_parent":{},"ses_child":{}},"paginated":true}"#.to_string(),
                    )
                }
            } else if path.starts_with("/workspaces/ws1/instance/api/session/ses_child") {
                (
                    "200 OK",
                    r#"{"data":{"id":"ses_child","parentID":"ses_parent","title":"Child","location":{"directory":"/repo"}}}"#
                        .to_string(),
                )
            } else if path.starts_with("/workspaces/ws1/instance/api/session/ses_parent") {
                (
                    "200 OK",
                    r#"{"data":{"id":"ses_parent","title":"Parent","location":{"directory":"/repo"}}}"#
                        .to_string(),
                )
            } else {
                ("404 Not Found", r#"{"error":"unexpected"}"#.to_string())
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let backend = Backend::unauthenticated(&format!("http://{addr}")).unwrap();
    let project = Project {
        id: "ws1".into(),
        path: "/repo".into(),
        temporary: false,
    };
    // Keep the shared SSE hub stream open in Phase::Open across CatalogueWatch replacement
    // (mirroring a cached tab conversation stream staying open during a remote-server switch).
    let (keep_open, keep_open_task) = CatalogueWatch::new(backend.clone(), state.wake.clone());
    crate::platform::spawn(keep_open_task);
    let (watch_1, watch_1_task) = CatalogueWatch::new(backend.clone(), state.wake.clone());
    let watch_1_id = watch_1.id();
    crate::platform::spawn(watch_1_task);
    if let Some(l) = state.screen.launcher_mut() {
        l.connection = Some(backend.clone());
        l.project = Some(project.clone());
        l.catalogue_watch = Some(watch_1);
        l.listed_sessions.insert("ses_parent".into());
    }
    let mut ui = Ui::new();
    ui.fixture_hydrate(Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(Workspace {
            backend_id: None,
            server_id: None,
            folder: "/repo".into(),
            project_name: None,
            temporary: false,
            occurrence: 0,
            workspace_id: Some("ws1".into()),
            active_session_id: Some("ses_other".into()),
            drafts: Default::default(),
            attachment_drafts: Default::default(),
            attachment_parts: Default::default(),
            view: Default::default(),
        })],
        active: Some(0),
    });
    ui.fixture_ready();
    ui.entries[0].project = Some(project);
    ui.entries[0].binding = Some(backend.clone());
    state.workspace = Some(ui);

    let mut rt = rune::Runtime::new(
        state,
        |s, cx| crate::shell::tab_strip::strip(s, cx.touch_controls(), false),
        (800.0, 80.0),
        rune::Env::new(false, 1.0),
    );
    rt.poll = Some(workspace::poll);

    sse_connected_rx
        .recv_timeout(Duration::from_secs(30))
        .expect("shared /api/events stream must open");
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut clock = 1.0;
    while Instant::now() < deadline {
        rt.frame(clock);
        clock += 0.01;
        let settled = rt.state.workspace.as_ref().is_some_and(|ws| {
            ws.entries[0].idle_markers.watch_id == watch_1_id
                && ws.entries[0].idle_markers.watch_generation == 1
                && !ws.entries[0].idle_markers.active_hydration_needed
                && ws.entries[0].idle_markers.active_hydration.is_none()
        });
        if settled
            && workspace::session_badge_state(&rt.state, "ses_parent")
                == Some(SessionRowStatus::Working)
            && workspace::session_badge_state(&rt.state, "ses_child")
                == Some(SessionRowStatus::Working)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        workspace::session_badge_state(&rt.state, "ses_parent"),
        Some(SessionRowStatus::Working)
    );
    assert_eq!(
        workspace::session_badge_state(&rt.state, "ses_child"),
        Some(SessionRowStatus::Working)
    );
    let calls_before_replace = active_calls.load(Ordering::SeqCst);

    // Drop watch_1 while sessions finish off-watch, then install a replacement watch_2
    // whose generation immediately jumps to 1 on the already-open SharedStream.
    if let Some(l) = rt.state.screen.launcher_mut() {
        l.catalogue_watch = None;
    }
    phase2.store(true, Ordering::SeqCst);
    let (watch_2, watch_2_task) = CatalogueWatch::new(backend, rt.state.wake.clone());
    let watch_2_id = watch_2.id();
    assert_ne!(watch_1_id, watch_2_id);
    crate::platform::spawn(watch_2_task);
    let open_deadline = Instant::now() + Duration::from_secs(30);
    while watch_2.generation() == 0 && Instant::now() < open_deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        watch_2.generation(),
        1,
        "replacement watch on an already-open shared stream must collide on generation == 1"
    );
    if let Some(l) = rt.state.screen.launcher_mut() {
        l.catalogue_watch = Some(watch_2);
    }

    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        rt.frame(clock);
        clock += 0.01;
        if active_calls.load(Ordering::SeqCst) > calls_before_replace
            && workspace::session_badge_state(&rt.state, "ses_parent").is_none()
            && workspace::session_badge_state(&rt.state, "ses_child").is_none()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        active_calls.load(Ordering::SeqCst) > calls_before_replace,
        "replacing CatalogueWatch must trigger a fresh /api/session/active read even when generation == 1"
    );
    assert_eq!(
        workspace::session_badge_state(&rt.state, "ses_parent"),
        None,
        "finished parent session must not remain Working after CatalogueWatch replacement"
    );
    assert_eq!(
        workspace::session_badge_state(&rt.state, "ses_child"),
        None,
        "finished child session must not remain Working after CatalogueWatch replacement"
    );
    let ws = rt.state.workspace.as_ref().unwrap();
    assert_eq!(ws.entries[0].idle_markers.watch_id, watch_2_id);

    drop(keep_open);
    if let Some(l) = rt.state.screen.launcher_mut() {
        l.catalogue_watch = None;
    }
    let _ = sse_close_tx.send(());
    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = server.join();
}
