use super::*;

#[test]
fn startup_checks_archived_receipt_without_opening_a_project() {
    crate::platform::block_on(async {
        for project_tab_closed in [true, false] {
            let http = crate::files::test_http::Http::new().await;
            let mut state = draft_state();
            state
                .screen
                .launcher_mut()
                .unwrap()
                .connection
                .as_mut()
                .unwrap()
                .base = http.backend.base.clone();
            let mut archived = closed("ses_voice_deleted", "");
            archived.active_session_id = None;
            archived.drafts.clear();
            archived.view.archived_for_prompt_receipts = project_tab_closed;
            let id = "ses_voice_deleted";
            archived.view.pending_prompts.insert(
                id.into(),
                crate::workspace::SavedPrompt {
                    id: "msg_voice".into(),
                    draft_fingerprint: None,
                },
            );
            let mut ui = Ui::new();
            ui.hydrate(crate::workspace::Snapshot {
                revision: 1,
                saved_at: 1,
                panel_widths: [None; 2],
                file_wrap: None,
                tabs: vec![Tab::Blank, Tab::Workspace(archived)],
                active: Some(0),
            });
            ui.fixture_ready();
            state.workspace = Some(ui);

            crate::workspace::poll(&mut state, 0.0, &mut rune::Tx::default());
            let probe = crate::files::test_http::wait(async {
                loop {
                    let request = http.accept().await;
                    if request
                        .header
                        .starts_with("GET /api/session-absence/ses_voice_deleted ")
                    {
                        break request;
                    }
                    // The saved-project placeholder can request its own background binding.
                    request.reply(503, serde_json::json!({})).await;
                }
            })
            .await;
            probe
                .reply(
                    404,
                    serde_json::json!({"_tag":"SessionNotFoundError","sessionID":id}),
                )
                .await;
            crate::files::test_http::wait(async {
                loop {
                    crate::workspace::poll(&mut state, 0.0, &mut rune::Tx::default());
                    let ui = state.workspace.as_ref().unwrap();
                    let saved = if project_tab_closed {
                        &ui.closed[0]
                    } else {
                        let Tab::Workspace(saved) = &ui.entries[1].saved else {
                            panic!("expected unbound project");
                        };
                        assert!(ui.entries[1].binding.is_none());
                        saved
                    };
                    if saved.view.pending_prompts.is_empty() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await;
            assert!(
                state
                    .workspace
                    .as_ref()
                    .unwrap()
                    .startup_archived_probes
                    .is_empty()
            );
            if project_tab_closed {
                http.quiet().await;
            }
        }
    });
}

#[test]
fn exact_deletion_retires_archived_receipt_after_last_project_tab_closes() {
    let mut state = draft_state();
    let launcher = state.screen.launcher().unwrap();
    let connection_generation = launcher.connection_generation;
    let backend_base = launcher.connection.as_ref().unwrap().base.clone();
    let mut archived = closed("ses_voice_deleted", "");
    archived.active_session_id = None;
    archived.drafts.clear();
    archived.view.archived_for_prompt_receipts = true;
    let id = "ses_voice_deleted";
    for session in std::iter::once(id.to_owned()).chain(
        (1..crate::workspace::state::MAX_UNCONFIRMED_LOCKS).map(|i| format!("ses_voice_{i}")),
    ) {
        archived.view.pending_prompts.insert(
            session.clone(),
            crate::workspace::SavedPrompt {
                id: format!("msg_{session}"),
                draft_fingerprint: None,
            },
        );
    }
    let scope = crate::workspace::state::ProjectScope::from_workspace(&archived);
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Blank, Tab::Workspace(archived)],
        active: Some(0),
    });
    ui.restored_draft_in_flight
        .push((scope.clone(), id.into(), connection_generation));
    ui.restored_draft_checks
        .0
        .try_send(crate::workspace::state::drafts::RestoredProbeResult {
            scope,
            id: id.into(),
            connection_generation,
            backend_base,
            started_epoch: 0,
            absence: Some(Some(codenomad_client::catalog::SessionAbsence::NotFound)),
        })
        .unwrap();
    state.workspace = Some(ui);

    assert!(!crate::workspace::prompt_receipts_full(&state));
    assert!(crate::workspace::state::drafts::poll_restored_draft_checks(
        &mut state
    ));
    assert!(!crate::workspace::prompt_receipts_full(&state));
    let archived = &state.workspace.as_ref().unwrap().closed[0];
    assert!(!archived.view.pending_prompts.contains_key(id));
    assert!(archived.view.pending_prompts.contains_key("ses_voice_1"));
}

#[test]
fn startup_restored_draft_probes_end_to_end_http_and_cache_dedup() {
    let mut tx = rune::Tx::default();

    // Real HTTP end-to-end startup check through
    // launcher::open -> launcher::poll (Reply::Opened with paginated cursor) -> workspace::poll,
    // with 48 listed drafts on tabs 0 & 1 (must not starve tab 2's deleted key), 404/403/200
    // probes, and a second sibling Reply::Opened proving zero repeat HTTP requests.
    {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            sync::{Arc, Mutex, mpsc},
            time::{Duration, Instant},
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        let probed = Arc::new(Mutex::new(Vec::<String>::new()));
        let probed_srv = probed.clone();
        let list_calls = Arc::new(Mutex::new(0usize));
        let list_calls_srv = list_calls.clone();
        let listed_rows: Vec<serde_json::Value> = (0..48)
            .map(|i| {
                serde_json::json!({
                    "id": format!("ses_listed_{i:02}"),
                    "title": format!("listed {i}"),
                    "location": { "directory": "/fixture" }
                })
            })
            .collect();
        let paginated_body = serde_json::json!({
            "data": listed_rows,
            "cursor": { "next": "page-2" }
        })
        .to_string();
        let (stop, stopped) = mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let mut workers = Vec::new();
            while matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                let Ok((mut socket, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                };
                let probed_srv = probed_srv.clone();
                let list_calls_srv = list_calls_srv.clone();
                let paginated_body = paginated_body.clone();
                workers.push(std::thread::spawn(move || {
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    let mut bytes = Vec::new();
                    let mut byte = [0];
                    while !bytes.ends_with(b"\r\n\r\n") {
                        if socket.read_exact(&mut byte).is_err() {
                            break;
                        }
                        bytes.push(byte[0]);
                    }
                    let header = String::from_utf8_lossy(&bytes);
                    let line = header.lines().next().unwrap_or("").to_string();
                    let length = header
                        .lines()
                        .find_map(|l| {
                            l.split_once(':')
                                .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                                .map(|(_, v)| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    let mut req_body = Vec::new();
                    if length > 0 && length < 16384 {
                        req_body.resize(length, 0);
                        let _ = socket.read_exact(&mut req_body);
                    }
                    let (status, body) = if line.starts_with("POST /api/workspaces ") {
                        let req_id = serde_json::from_slice::<serde_json::Value>(&req_body)
                            .ok()
                            .and_then(|v| v["requestId"].as_str().map(str::to_owned))
                            .unwrap_or_default();
                        (
                            201,
                            serde_json::json!({
                                "id": "ws-probe",
                                "requestId": req_id,
                                "location": { "directory": "/fixture" }
                            })
                            .to_string(),
                        )
                    } else if line.contains("/creation/release ")
                        || line.contains("/creation/cancel ")
                    {
                        (204, String::new())
                    } else if line.starts_with("GET /workspaces/ws-probe/instance/api/session?") {
                        *list_calls_srv.lock().unwrap() += 1;
                        (200, paginated_body)
                    } else if line.contains("/instance/api/session/ses_probe_404 ") {
                        probed_srv.lock().unwrap().push("ses_probe_404".into());
                        (
                            404,
                            r#"{"_tag":"SessionNotFoundError","sessionID":"ses_probe_404"}"#.into(),
                        )
                    } else if line.contains("/session-absence/ses_voice_deleted ") || line.contains("/instance/api/session/ses_voice_deleted ") {
                        probed_srv.lock().unwrap().push("ses_voice_deleted".into());
                        (404, r#"{"_tag":"SessionNotFoundError","sessionID":"ses_voice_deleted"}"#.into())
                    } else if line.contains("/session-absence/ses_voice_unverified ") || line.contains("/instance/api/session/ses_voice_unverified ") {
                        probed_srv.lock().unwrap().push("ses_voice_unverified".into());
                        (404, r#"{"_tag":"SessionNotFoundError","sessionID":"different_session"}"#.into())
                    } else if line.contains("/instance/api/session/ses_probe_403 ") {
                        probed_srv.lock().unwrap().push("ses_probe_403".into());
                        (403, r#"{"reason":"session_located_elsewhere"}"#.into())
                    } else if line.contains("/instance/api/session/ses_probe_200 ") {
                        probed_srv.lock().unwrap().push("ses_probe_200".into());
                        (
                            200,
                            r#"{"data":{"id":"ses_probe_200","title":"live","location":{"directory":"/fixture"}}}"#
                                .into(),
                        )
                    } else if line.contains("/instance/api/session/ses_probe_inflight ") {
                        probed_srv
                            .lock()
                            .unwrap()
                            .push("ses_probe_inflight".into());
                        (
                            404,
                            r#"{"_tag":"SessionNotFoundError","sessionID":"ses_probe_inflight"}"#
                                .into(),
                        )
                    } else {
                        (200, r#"{"data":[]}"#.into())
                    };
                    let _ = socket.write_all(
                        format!(
                            "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    );
                }));
            }
            for worker in workers {
                let _ = worker.join();
            }
        });
        let mut r17_http = draft_state();
        r17_http
            .screen
            .launcher_mut()
            .unwrap()
            .connection
            .as_mut()
            .unwrap()
            .base = address.clone();
        let mut t0 = closed("ses_listed_00", "");
        t0.drafts.clear();
        t0.active_session_id = None;
        let mut t1 = closed("ses_listed_24", "");
        t1.drafts.clear();
        t1.occurrence = 1;
        t1.active_session_id = None;
        for i in 0..24 {
            t0.drafts
                .insert(format!("ses_listed_{i:02}"), format!("l0 {i}"));
            t1.drafts
                .insert(format!("ses_listed_{:02}", i + 24), format!("l1 {i}"));
        }
        let mut t2 = closed("ses_probe_404", "recover me 404");
        t2.occurrence = 2;
        t2.active_session_id = None;
        t2.drafts.insert("ses_probe_403".into(), "keep 403".into());
        t2.drafts.insert("ses_probe_200".into(), "keep 200".into());
        t2.drafts
            .insert("ses_probe_inflight".into(), "controlled inflight".into());
        let scope_http = crate::workspace::state::ProjectScope::from_workspace(&t0);
        let mut archived = closed("ses_voice_deleted", "");
        archived.occurrence = 3;
        archived.drafts.clear();
        archived.active_session_id = None;
        archived.view.archived_for_prompt_receipts = true;
        for id in ["ses_voice_deleted", "ses_voice_unverified"] {
            archived.view.pending_prompts.insert(
                id.into(),
                crate::workspace::SavedPrompt {
                    id: format!("msg_{id}"),
                    draft_fingerprint: None,
                },
            );
        }
        let mut ui = Ui::new();
        ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![
                Tab::Workspace(t0),
                Tab::Workspace(t1),
                Tab::Workspace(t2),
                Tab::Workspace(archived),
            ],
            active: Some(0),
        });
        ui.ready = true;
        // represent an already in-flight probe deterministically (no 1 s HTTP
        // timeout dependency) so both sibling Reply::Opened cycles prove non-cancellation and
        // non-duplication cleanly even on slow CI.
        let conn_gen_http = r17_http.screen.launcher().unwrap().connection_generation;
        ui.restored_draft_in_flight.push((
            scope_http.clone(),
            "ses_probe_inflight".into(),
            conn_gen_http,
        ));
        r17_http.workspace = Some(ui);
        crate::platform::block_on(async {
            // 1. Real launcher::choose_project -> Reply::Opened with paginated cursor ("page-2")
            // and 48 listed sessions: must immediately probe ses_probe_200/403/404 without
            // duplicating or cancelling ses_probe_inflight.
            crate::launcher::choose_project(&mut r17_http, "/fixture", &mut tx);
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut opened_once = false;
            while Instant::now() < deadline {
                let _ = crate::launcher::poll(&mut r17_http, &mut tx);
                let _ = crate::workspace::poll(&mut r17_http, 1.0, &mut tx);
                if r17_http
                    .screen
                    .launcher()
                    .is_some_and(|l| !l.pending && l.next.as_deref() == Some("page-2"))
                {
                    opened_once = true;
                }
                let others_done = opened_once
                    && probed.lock().unwrap().len() >= 5
                    && r17_http
                        .workspace
                        .as_ref()
                        .unwrap()
                        .restored_draft_in_flight
                        .iter()
                        .all(|(_, id, _)| id == "ses_probe_inflight");
                if others_done {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(opened_once, "Reply::Opened must receive paginated cursor");
            assert!(
                r17_http
                    .workspace
                    .as_ref()
                    .unwrap()
                    .restored_draft_in_flight
                    .iter()
                    .any(|(_, id, _)| id == "ses_probe_inflight"),
                "in-flight probe must remain active after first Reply::Opened"
            );
            // 2. Second sibling Reply::Opened while ses_probe_inflight is still in-flight: must
            // neither cancel nor duplicate it, nor replay already-checked keys.
            crate::launcher::choose_project(&mut r17_http, "/fixture", &mut tx);
            let second_deadline = Instant::now() + Duration::from_secs(5);
            let mut opened_twice = false;
            while Instant::now() < second_deadline {
                let _ = crate::launcher::poll(&mut r17_http, &mut tx);
                let _ = crate::workspace::poll(&mut r17_http, 2.0, &mut tx);
                if *list_calls.lock().unwrap() >= 2
                    && r17_http
                        .screen
                        .launcher()
                        .is_some_and(|l| !l.pending && l.next.as_deref() == Some("page-2"))
                {
                    opened_twice = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(
                opened_twice,
                "second sibling open must complete Reply::Opened while probe is in-flight"
            );
            assert_eq!(
                r17_http
                    .workspace
                    .as_ref()
                    .unwrap()
                    .restored_draft_in_flight
                    .iter()
                    .filter(|(sc, id, cg)| {
                        sc.same_scope(&scope_http)
                            && id == "ses_probe_inflight"
                            && *cg == conn_gen_http
                    })
                    .count(),
                1,
                "sibling Reply::Opened must neither cancel nor duplicate the in-flight probe"
            );
            // Deliver the controlled completion for ses_probe_inflight deterministically.
            let _ = r17_http
                .workspace
                .as_ref()
                .unwrap()
                .restored_draft_checks
                .0
                .try_send(crate::workspace::state::drafts::RestoredProbeResult {
                    scope: scope_http,
                    id: "ses_probe_inflight".into(),
                    connection_generation: conn_gen_http,
                    backend_base: address.clone(),
                    started_epoch: r17_http
                        .workspace
                        .as_ref()
                        .unwrap()
                        .restored_draft_presence_epoch
                        .load(std::sync::atomic::Ordering::SeqCst),
                    absence: Some(Some(codenomad_client::catalog::SessionAbsence::NotFound)),
                });
            let _ = crate::workspace::poll(&mut r17_http, 3.0, &mut tx);
            assert!(
                r17_http
                    .workspace
                    .as_ref()
                    .unwrap()
                    .restored_draft_in_flight
                    .is_empty()
            );
        });
        let _ = stop.send(());
        let _ = server.join();
        let mut seen_probes = probed.lock().unwrap().clone();
        seen_probes.sort();
        assert_eq!(
            seen_probes,
            vec![
                "ses_probe_200",
                "ses_probe_403",
                "ses_probe_404",
                "ses_voice_deleted",
                "ses_voice_unverified"
            ],
            "paginated Reply::Opened must probe each unlisted restored key once without starvation, cancellation, or duplicating in-flight probes"
        );
        let Tab::Workspace(after_t2) = &r17_http.workspace.as_ref().unwrap().entries[2].saved
        else {
            panic!("expected tab 2");
        };
        assert!(
            after_t2
                .drafts
                .iter()
                .any(|(k, v)| crate::workspace::is_local_draft_id(k) && v == "recover me 404"),
            "404 probe must recover the draft into a local key"
        );
        assert!(
            after_t2
                .drafts
                .iter()
                .any(|(k, v)| crate::workspace::is_local_draft_id(k) && v == "controlled inflight"),
            "controlled in-flight 404 probe must recover cleanly after surviving sibling open"
        );
        assert_eq!(
            after_t2.drafts.get("ses_probe_403").map(String::as_str),
            Some("keep 403"),
            "403 session_located_elsewhere must NOT trigger recovery"
        );
        assert_eq!(
            after_t2.drafts.get("ses_probe_200").map(String::as_str),
            Some("keep 200"),
            "200 OK session must remain intact"
        );
        let pending: Vec<_> = r17_http
            .workspace
            .as_ref()
            .unwrap()
            .closed
            .iter()
            .flat_map(|saved| saved.view.pending_prompts.keys().map(String::as_str))
            .collect();
        assert_eq!(pending, vec!["ses_voice_unverified"]);
    }
}

#[test]
fn restored_draft_probe_fencing_batching_and_reauth_resume() {
    let mut tx = rune::Tx::default();

    // Late 404 probe results from a stale connection_generation OR
    // contradicted by a fresher listing/bind presence proof must be ignored cleanly.
    {
        let mut s = draft_state();
        let mut tab = closed("ses_stale_conn", "keep stale conn");
        tab.active_session_id = None;
        tab.drafts
            .insert("ses_fresh_listed".into(), "keep fresh listed".into());
        tab.drafts
            .insert("ses_fresh_bound".into(), "keep fresh bound".into());
        let scope = crate::workspace::state::ProjectScope::from_workspace(&tab);
        let mut ui = Ui::new();
        ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(tab)],
            active: Some(0),
        });
        ui.ready = true;
        let base = s
            .screen
            .launcher()
            .unwrap()
            .connection
            .as_ref()
            .unwrap()
            .base
            .clone();
        // (a) Probe started at conn_gen=0, then connection_generation advances to 1.
        s.screen.launcher_mut().unwrap().connection_generation = 1;
        ui.restored_draft_in_flight
            .push((scope.clone(), "ses_stale_conn".into(), 0));
        let _ = ui.restored_draft_checks.0.try_send(
            crate::workspace::state::drafts::RestoredProbeResult {
                scope: scope.clone(),
                id: "ses_stale_conn".into(),
                connection_generation: 0,
                backend_base: base.clone(),
                started_epoch: 0,
                absence: Some(Some(codenomad_client::catalog::SessionAbsence::NotFound)),
            },
        );
        // (b) Probe started at epoch=0 on conn_gen=1; fresher listing marks ses_fresh_listed present.
        ui.restored_draft_in_flight
            .push((scope.clone(), "ses_fresh_listed".into(), 1));
        ui.restored_draft_in_flight
            .push((scope.clone(), "ses_fresh_bound".into(), 1));
        s.workspace = Some(ui);
        let mut listed = std::collections::HashSet::new();
        listed.insert("ses_fresh_listed".into());
        crate::workspace::note_restored_draft_sessions_present(&mut s, &listed);
        // (c) Bind ses_fresh_bound, then leave it before the late 404 arrives.
        let bound_text = bound(&mut s, &backend("ses_fresh_bound"));
        s.draft = TextEdit::new(bound_text);
        s.show_chat();
        unselect_session(&mut s, "ses_fresh_bound");
        s.show_launcher();
        let ui_ref = s.workspace.as_mut().unwrap();
        let _ = ui_ref.restored_draft_checks.0.try_send(
            crate::workspace::state::drafts::RestoredProbeResult {
                scope: scope.clone(),
                id: "ses_fresh_listed".into(),
                connection_generation: 1,
                backend_base: base.clone(),
                started_epoch: 0,
                absence: Some(Some(codenomad_client::catalog::SessionAbsence::NotFound)),
            },
        );
        let _ = ui_ref.restored_draft_checks.0.try_send(
            crate::workspace::state::drafts::RestoredProbeResult {
                scope,
                id: "ses_fresh_bound".into(),
                connection_generation: 1,
                backend_base: base,
                started_epoch: 0,
                absence: Some(Some(codenomad_client::catalog::SessionAbsence::NotFound)),
            },
        );
        assert!(
            !crate::workspace::state::drafts::poll_restored_draft_checks(&mut s),
            "stale-connection and contradicted late 404 probes must NOT trigger recovery"
        );
        let Tab::Workspace(after) = &s.workspace.as_ref().unwrap().entries[0].saved else {
            panic!("expected workspace");
        };
        assert_eq!(
            after.drafts.get("ses_stale_conn").map(String::as_str),
            Some("keep stale conn")
        );
        assert_eq!(
            after.drafts.get("ses_fresh_listed").map(String::as_str),
            Some("keep fresh listed")
        );
        assert_eq!(
            after.drafts.get("ses_fresh_bound").map(String::as_str),
            Some("keep fresh bound")
        );
        assert!(
            s.workspace.as_ref().unwrap().entries[0]
                .pending_deleted
                .is_empty()
        );
    }

    // Background poll_deleted_sessions must NOT treat sole closing_deferred tab A
    // as an explicit close request; incoming delete events must stay deferred off tab A.
    {
        let mut s = draft_state();
        let mut a = closed("ses_bg_del", "wait for sibling");
        a.active_session_id = None;
        let scope = crate::workspace::state::ProjectScope::from_workspace(&a);
        let mut ui = Ui::new();
        ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(a)],
            active: Some(0),
        });
        ui.ready = true;
        ui.entries[0].closing_deferred = true;
        let _ = ui.deleted_sessions.0.try_send((scope, "ses_bg_del".into()));
        s.workspace = Some(ui);
        assert!(
            !crate::workspace::state::drafts::drain_window_deleted_sessions(&mut s),
            "background delete event must defer instead of depositing onto sole closing_deferred tab"
        );
        let Tab::Workspace(after_a) = &s.workspace.as_ref().unwrap().entries[0].saved else {
            panic!("expected tab A");
        };
        assert!(
            !after_a
                .drafts
                .keys()
                .any(|k| crate::workspace::is_local_draft_id(k)),
            "sole closing_deferred tab A must not receive local recovered drafts from background poll"
        );
        assert!(
            s.workspace.as_ref().unwrap().entries[0]
                .pending_deleted
                .contains("ses_bg_del")
        );
    }

    // // - 49 distinct unlisted restored keys across 3 tabs: batch 1 launches 48, and as slots free
    //   up key #49 is automatically launched without reopening a sibling.
    // - Transient 500 error (ses_49_00) and resolved 200 keys are NOT replayed on a second trigger
    //   in the same connection_generation.
    // - Skipping checks while authentication_required == true and resuming via
    //   resume_restored_draft_checks after reauthentication probes the skipped key AND retries the
    //   earlier transient 500 on the new connection_generation.
    {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            sync::{Arc, Mutex, mpsc},
            time::{Duration, Instant},
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        let probed = Arc::new(Mutex::new(Vec::<String>::new()));
        let probed_srv = probed.clone();
        let fail_first_00 = Arc::new(Mutex::new(true));
        let fail_first_00_srv = fail_first_00.clone();
        let (stop, stopped) = mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            while matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                let Ok((mut socket, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut byte = [0];
                while !bytes.ends_with(b"\r\n\r\n") {
                    if socket.read_exact(&mut byte).is_err() {
                        break;
                    }
                    bytes.push(byte[0]);
                }
                let header = String::from_utf8_lossy(&bytes);
                let line = header.lines().next().unwrap_or("").to_string();
                let path = line.split_whitespace().nth(1).unwrap_or("");
                let (status, body) = if path == "/api/meta" {
                    (
                        200,
                        r#"{"apiContract":1,"serverId":"trial-server","capabilities":[]}"#.into(),
                    )
                } else if path == "/api/workspaces" {
                    (
                        200,
                        r#"[{"id":"ws-batch","location":{"directory":"/fixture"}}]"#.into(),
                    )
                } else if path.starts_with("/workspaces/ws-batch/instance/api/session/active") {
                    (
                        200,
                        r#"{"data":{},"paginated":true,"nextCursor":null}"#.into(),
                    )
                } else if let Some(id) =
                    path.strip_prefix("/workspaces/ws-batch/instance/api/session/")
                {
                    probed_srv.lock().unwrap().push(id.to_owned());
                    if id == "ses_49_48" || id == "ses_reauth_404" {
                        (
                            404,
                            format!(r#"{{"_tag":"SessionNotFoundError","sessionID":"{id}"}}"#),
                        )
                    } else if id == "ses_49_00" {
                        let mut first = fail_first_00_srv.lock().unwrap();
                        if *first {
                            *first = false;
                            (500, r#"{"error":"transient"}"#.into())
                        } else {
                            (
                                200,
                                r#"{"data":{"id":"ses_49_00","title":"ok","location":{"directory":"/fixture"}}}"#
                                    .into(),
                            )
                        }
                    } else {
                        (
                            200,
                            format!(
                                r#"{{"data":{{"id":"{id}","title":"ok","location":{{"directory":"/fixture"}}}}}}"#
                            ),
                        )
                    }
                } else {
                    (200, r#"{"data":[]}"#.into())
                };
                let _ = socket.write_all(
                    format!(
                        "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        let mut s = draft_state();
        s.screen
            .launcher_mut()
            .unwrap()
            .connection
            .as_mut()
            .unwrap()
            .base = address.clone();
        let proj = Project {
            id: "ws-batch".into(),
            path: "/fixture".into(),
            temporary: false,
        };
        let mut t0 = closed("ses_49_00", "");
        t0.drafts.clear();
        t0.active_session_id = None;
        let mut t1 = closed("ses_49_24", "");
        t1.drafts.clear();
        t1.occurrence = 1;
        t1.active_session_id = None;
        for i in 0..24 {
            t0.drafts
                .insert(format!("ses_49_{i:02}"), format!("d0 {i}"));
            t1.drafts
                .insert(format!("ses_49_{:02}", i + 24), format!("d1 {i}"));
        }
        let mut t2 = closed("ses_49_48", "recover 49th key");
        t2.occurrence = 2;
        t2.active_session_id = None;
        let mut ui = Ui::new();
        ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(t0), Tab::Workspace(t1), Tab::Workspace(t2)],
            active: Some(0),
        });
        ui.ready = true;
        ui.entries[0].project = Some(proj.clone());
        s.workspace = Some(ui);
        let conn = s.screen.launcher().unwrap().connection.clone().unwrap();
        let empty = std::collections::HashSet::new();
        crate::platform::block_on(async {
            // 1. Trigger once for 49 unlisted keys: must pump key #49 automatically as slots free.
            crate::workspace::check_restored_draft_sessions(&mut s, &conn, &proj, &empty);
            assert_eq!(
                s.workspace.as_ref().unwrap().restored_draft_in_flight.len(),
                48,
                "initial batch must respect the 48 in-flight cap"
            );
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                let _ = crate::workspace::poll(&mut s, 1.0, &mut tx);
                if s.workspace
                    .as_ref()
                    .unwrap()
                    .restored_draft_in_flight
                    .is_empty()
                    && probed.lock().unwrap().len() >= 49
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(
                probed.lock().unwrap().len(),
                49,
                "49th unlisted key must be probed automatically as earlier slots complete"
            );
            // 2. Second trigger on the SAME connection_generation: must NOT replay 200s OR the
            // transient 500 error (ses_49_00).
            crate::workspace::check_restored_draft_sessions(&mut s, &conn, &proj, &empty);
            assert!(
                s.workspace
                    .as_ref()
                    .unwrap()
                    .restored_draft_in_flight
                    .is_empty(),
                "neither resolved keys nor same-generation transient errors may replay on sibling open"
            );
            // 3. Auth-expired open skips probes, then reauthentication resumes skipped keys AND
            // retries the prior transient failure on the new connection_generation.
            let mut t_auth = closed("ses_reauth_404", "recover after reauth");
            t_auth.occurrence = 3;
            t_auth.active_session_id = None;
            let mut auth_entry = entry("tab-3".into(), Tab::Workspace(t_auth.clone()));
            auth_entry.project = Some(proj.clone());
            auth_entry.restored_drafts.insert(
                "ses_reauth_404".into(),
                crate::workspace::state::drafts::DraftCopy::from_workspace(
                    &t_auth,
                    "ses_reauth_404",
                )
                .unwrap(),
            );
            s.workspace.as_mut().unwrap().entries.push(auth_entry);
            s.screen.launcher_mut().unwrap().authentication_required = true;
            crate::workspace::check_restored_draft_sessions(&mut s, &conn, &proj, &empty);
            assert!(
                s.workspace
                    .as_ref()
                    .unwrap()
                    .restored_draft_in_flight
                    .is_empty(),
                "no probe may start while authentication_required is armed"
            );
            // Reauthenticate through the real launcher::connect -> launcher::poll ->
            // apply_connected path, with stale pre-reauth listed_sessions containing
            // ses_reauth_404 so we also prove pre-reauth listings are NOT trusted on the new
            // connection generation.
            {
                let l = s.screen.launcher_mut().unwrap();
                l.project = Some(proj.clone());
                l.listed_sessions.insert("ses_reauth_404".into());
                l.password = TextEdit::new("");
            }
            crate::launcher::connect(&mut s, &mut tx);
            let reauth_deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < reauth_deadline {
                let _ = crate::launcher::poll(&mut s, &mut tx);
                let _ = crate::workspace::poll(&mut s, 2.0, &mut tx);
                let reauthenticated = s
                    .screen
                    .launcher()
                    .is_some_and(|l| !l.authentication_required && !l.pending);
                if reauthenticated
                    && s.workspace
                        .as_ref()
                        .unwrap()
                        .restored_draft_in_flight
                        .is_empty()
                    && probed
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|id| id == "ses_reauth_404")
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(
                s.screen
                    .launcher()
                    .is_some_and(|l| !l.authentication_required && l.connection_generation > 0),
                "reauthentication must complete via real launcher::connect -> apply_connected"
            );
        });
        let _ = stop.send(());
        let _ = server.join();
        let all_probed = probed.lock().unwrap().clone();
        assert_eq!(
            all_probed
                .iter()
                .filter(|id| id.as_str() == "ses_49_48")
                .count(),
            1,
            "49th key must be probed exactly once"
        );
        assert_eq!(
            all_probed
                .iter()
                .filter(|id| id.as_str() == "ses_49_00")
                .count(),
            2,
            "transient 500 must stay silent on same generation and retry once after reauth"
        );
        assert_eq!(
            all_probed
                .iter()
                .filter(|id| id.as_str() == "ses_reauth_404")
                .count(),
            1,
            "skipped restored draft check must run after reauthentication without trusting pre-reauth listed_sessions"
        );
        let Tab::Workspace(after_t2) = &s.workspace.as_ref().unwrap().entries[2].saved else {
            panic!("tab 2");
        };
        assert!(
            after_t2
                .drafts
                .iter()
                .any(|(k, v)| crate::workspace::is_local_draft_id(k) && v == "recover 49th key"),
            "49th key 404 must recover into local draft"
        );
        let Tab::Workspace(after_t3) = &s.workspace.as_ref().unwrap().entries[3].saved else {
            panic!("tab 3");
        };
        assert!(
            after_t3
                .drafts
                .iter()
                .any(|(k, v)| crate::workspace::is_local_draft_id(k) && v == "recover after reauth"),
            "reauth resumed 404 probe must recover into local draft"
        );
    }
}
