use super::*;

#[test]
fn serial_restored_probe_batch_assigns_per_request_started_epoch() {
    let mut tx = rune::Tx::default();

    // Per-request started_epoch
    // in a serial probe batch — spawn a thread per accepted TCP connection and log `k0_releasing`
    // inside the server's `k0` handler right after receiving `release_k0` and before writing the
    // HTTP response, proving genuine sequential client dispatch and strict causal order
    // (k0_enter -> listed_k1 -> k0_releasing -> k1_enter).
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
        let (k0_entered_tx, k0_entered_rx) = tokio::sync::oneshot::channel::<()>();
        let k0_entered_tx = Arc::new(Mutex::new(Some(k0_entered_tx)));
        let (release_k0_tx, release_k0_rx) = mpsc::channel::<()>();
        let release_k0_rx = Arc::new(Mutex::new(release_k0_rx));
        let events = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let events_srv = events.clone();
        let (stop, stopped) = mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let mut handlers = Vec::new();
            while matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                let Ok((mut socket, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                };
                let events_conn = events_srv.clone();
                let k0_entered_conn = k0_entered_tx.clone();
                let release_k0_conn = release_k0_rx.clone();
                handlers.push(std::thread::spawn(move || {
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(30)))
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
                    let (status, body): (u16, String) = if line
                        .contains("/instance/api/session/ses_ser_0 ")
                    {
                        events_conn.lock().unwrap().push("k0_enter");
                        if let Some(tx) = k0_entered_conn.lock().unwrap().take() {
                            let _ = tx.send(());
                        }
                        assert!(
                            release_k0_conn
                                .lock()
                                .unwrap()
                                .recv_timeout(Duration::from_secs(30))
                                .is_ok(),
                            "ses_ser_0 must be released explicitly after presence is recorded"
                        );
                        events_conn.lock().unwrap().push("k0_releasing");
                        (
                            200,
                            r#"{"data":{"id":"ses_ser_0","title":"ok","location":{"directory":"/fixture"}}}"#
                                .into(),
                        )
                    } else if line.contains("/instance/api/session/ses_ser_1 ") {
                        events_conn.lock().unwrap().push("k1_enter");
                        (
                            404,
                            r#"{"_tag":"SessionNotFoundError","sessionID":"ses_ser_1"}"#.into(),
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
                    let _ = socket.flush();
                }));
            }
            for h in handlers {
                let _ = h.join();
            }
        });
        let mut s = draft_state();
        s.screen
            .launcher_mut()
            .unwrap()
            .connection
            .as_mut()
            .unwrap()
            .base = address;
        let proj = Project {
            id: "ws-serial".into(),
            path: "/fixture".into(),
            temporary: false,
        };
        let mut tab = closed("ses_ser_0", "keep ser 0");
        tab.active_session_id = None;
        tab.drafts
            .insert("ses_ser_1".into(), "recover ser 1".into());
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
        s.workspace = Some(ui);
        let conn = s.screen.launcher().unwrap().connection.clone().unwrap();
        let empty = std::collections::HashSet::new();
        crate::platform::block_on(async {
            crate::workspace::check_restored_draft_sessions(&mut s, &conn, &proj, &empty);
            assert!(
                tokio::time::timeout(Duration::from_secs(30), k0_entered_rx)
                    .await
                    .is_ok(),
                "ses_ser_0 must enter the HTTP handler before recording presence"
            );
            let mut present = std::collections::HashSet::new();
            present.insert("ses_ser_1".into());
            crate::workspace::note_restored_draft_sessions_present(&mut s, &present);
            events.lock().unwrap().push("listed_k1");
            let _ = release_k0_tx.send(());
            let finish = Instant::now() + Duration::from_secs(30);
            while Instant::now() < finish {
                let _ = crate::workspace::poll(&mut s, 1.0, &mut tx);
                if s.workspace
                    .as_ref()
                    .unwrap()
                    .restored_draft_in_flight
                    .is_empty()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        let _ = stop.send(());
        let _ = server.join();
        assert_eq!(
            *events.lock().unwrap(),
            vec!["k0_enter", "listed_k1", "k0_releasing", "k1_enter"],
            "causal order must be strictly k0_enter -> listed_k1 -> k0_releasing -> k1_enter"
        );
        let ui_after = s.workspace.as_ref().unwrap();
        let Tab::Workspace(after) = &ui_after.entries[0].saved else {
            panic!("expected workspace");
        };
        let scope_ser = crate::workspace::state::ProjectScope::from_workspace(after);
        assert!(
            ui_after.restored_draft_checked.iter().any(|(sc, id, out)| {
                sc.same_scope(&scope_ser)
                    && id == "ses_ser_0"
                    && *out == crate::workspace::state::drafts::RestoredProbeOutcome::Resolved
            }),
            "ses_ser_0 must settle as Resolved (HTTP 200 decoded), not a transient timeout"
        );
        assert_eq!(
            after.drafts.get("ses_ser_0").map(String::as_str),
            Some("keep ser 0")
        );
        assert!(
            after
                .drafts
                .iter()
                .any(|(k, v)| crate::workspace::is_local_draft_id(k) && v == "recover ser 1"),
            "valid 404 started AFTER an earlier listing must capture per-request epoch and recover"
        );
    }
}

#[test]
fn paginated_inventory_and_linked_pages_preserve_per_read_epochs() {
    let mut tx = rune::Tx::default();

    // (paginated inventory + linked pages keep per-read epochs): // Inventory page 1 returns `ses_inv_p1` (with cursor `cur_inv_2`); page 2 blocks until probes
    // for `ses_inv_p1`, `ses_inv_p2`, and `ses_linked_p1` have started and entered the HTTP server;
    // then page 2 returns `ses_inv_p2` and the linked page returns `ses_linked_p1`. In a single
    // `workspace::poll`, `ses_inv_p1` (earlier page 1 epoch) recovers while `ses_inv_p2` and
    // `ses_linked_p1` (later page 2 / linked epochs) are fenced.
    {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            sync::{Arc, Mutex, mpsc},
            time::Duration,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        let (p1_entered_tx, p1_entered_rx) = tokio::sync::oneshot::channel::<()>();
        let p1_entered_tx = Arc::new(Mutex::new(Some(p1_entered_tx)));
        let (release_p1_tx, release_p1_rx) = mpsc::channel::<()>();
        let release_p1_rx = Arc::new(Mutex::new(release_p1_rx));
        let (stop, stopped) = mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let mut handlers = Vec::new();
            while matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                let Ok((mut socket, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                };
                let p1_entered = p1_entered_tx.clone();
                let release_p1 = release_p1_rx.clone();
                handlers.push(std::thread::spawn(move || {
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(30)))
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
                    let (status, body): (u16, String) = if line.contains("/instance/api/location") {
                        (
                            200,
                            r#"{"data":{"directory":"/fixture","project":{"id":"proj_native"}}}"#
                                .into(),
                        )
                    } else if line.contains("/worktrees") {
                        (
                            200,
                            r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[{"slug":"root","directory":"/fixture"}]}"#
                                .into(),
                        )
                    } else if line.contains("/instance/api/session/ses_inv_p1 ")
                        || line.contains("/instance/api/session/ses_inv_p2 ")
                        || line.contains("/instance/api/session/ses_linked_p1 ")
                    {
                        let id = if line.contains("ses_inv_p1") {
                            "ses_inv_p1"
                        } else if line.contains("ses_inv_p2") {
                            "ses_inv_p2"
                        } else {
                            "ses_linked_p1"
                        };
                        (
                            404,
                            format!(r#"{{"_tag":"SessionNotFoundError","sessionID":"{id}"}}"#),
                        )
                    } else if line.contains("project=proj_native") {
                        if let Some(tx) = p1_entered.lock().unwrap().take() {
                            let _ = tx.send(());
                        }
                        assert!(
                            release_p1
                                .lock()
                                .unwrap()
                                .recv_timeout(Duration::from_secs(30))
                                .is_ok()
                        );
                        (
                            200,
                            r#"{"data":[{"id":"ses_inv_p1","title":"inv1","location":{"directory":"/fixture"}}],"cursor":{"next":"cur_inv_2"}}"#
                                .into(),
                        )
                    } else if line.contains("cursor=cur_inv_2") {
                        (
                            200,
                            r#"{"data":[{"id":"ses_inv_p2","title":"inv2","location":{"directory":"/fixture"}}]}"#
                                .into(),
                        )
                    } else if line.contains("fixture-linked") {
                        (
                            200,
                            r#"{"data":[{"id":"ses_linked_p1","title":"linked1","location":{"directory":"/fixture-linked"}}]}"#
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
                    let _ = socket.flush();
                }));
            }
            for h in handlers {
                let _ = h.join();
            }
        });
        let mut s = draft_state();
        s.screen
            .launcher_mut()
            .unwrap()
            .connection
            .as_mut()
            .unwrap()
            .base = address;
        let proj = Project {
            id: "ws-inv-pages".into(),
            path: "/fixture".into(),
            temporary: false,
        };
        let mut tab = closed("ses_inv_p1", "recover inv p1");
        tab.active_session_id = None;
        tab.drafts.insert("ses_inv_p2".into(), "keep inv p2".into());
        tab.drafts
            .insert("ses_linked_p1".into(), "keep linked p1".into());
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
        ui.entries[0].project = Some(proj.clone());
        {
            let l = s.screen.launcher_mut().unwrap();
            l.project = Some(proj.clone());
            l.creation_uncertain_linked = Some("/fixture-linked".into());
        }
        s.workspace = Some(ui);
        let conn = s.screen.launcher().unwrap().connection.clone().unwrap();
        let empty = std::collections::HashSet::new();
        crate::platform::block_on(async {
            // 1. Start catalogue refresh; inventory page 1 stamps epoch 1 after its permit and
            //    blocks inside the HTTP server.
            crate::workspace::schedule_catalogue_refresh(&mut s);
            let _ = crate::workspace::poll(&mut s, 1.0, &mut tx);
            assert!(
                tokio::time::timeout(Duration::from_secs(30), p1_entered_rx)
                    .await
                    .is_ok(),
                "inventory page 1 must stamp its read_epoch and enter the server"
            );
            // 2. Start probes for all 3 restored keys WHILE page 1 is blocked (so probes stamp
            //    epochs strictly AFTER page 1 and BEFORE page 2 & linked page), and await all 3
            //    NotFound results on the client channel.
            crate::workspace::check_restored_draft_sessions(&mut s, &conn, &proj, &empty);
            let mut probe_results = Vec::with_capacity(3);
            for _ in 0..3 {
                let res = tokio::time::timeout(
                    Duration::from_secs(30),
                    s.workspace.as_ref().unwrap().restored_draft_checks.1.recv(),
                )
                .await
                .expect("all 3 probes must enqueue results")
                .unwrap();
                assert_eq!(
                    res.absence,
                    Some(Some(codenomad_client::catalog::SessionAbsence::NotFound))
                );
                probe_results.push(res);
            }
            // 3. Release page 1 so page 2 and the linked page acquire their permits and stamp
            //    HIGHER epochs after the probes, then explicitly await the decoded catalogue item.
            let _ = release_p1_tx.send(());
            let (cat_g, conn_g, cat_rx) = s.workspace.as_mut().unwrap().entries[0]
                .catalogue
                .request
                .take()
                .expect("catalogue request must still be pending");
            let cat_item = tokio::time::timeout(Duration::from_secs(30), cat_rx.recv())
                .await
                .expect("paginated inventory + linked task must enqueue decoded result")
                .unwrap();
            {
                let (_, _, _, proofs, _) = cat_item
                    .as_ref()
                    .expect("paginated inventory + linked result must be Some");
                let ep = |target: &str| {
                    proofs
                        .iter()
                        .find_map(|(id, e)| (id == target).then_some(*e))
                        .expect("expected proof epoch")
                };
                assert!(
                    ep("ses_inv_p1") < ep("ses_inv_p2") && ep("ses_inv_p2") < ep("ses_linked_p1"),
                    "each paginated inventory and linked read must retain its own increasing epoch"
                );
            }
            let (cat_re_tx, cat_re_rx) = codenomad_client::bounded(1);
            assert!(cat_re_tx.try_send(cat_item).is_ok());
            s.workspace.as_mut().unwrap().entries[0].catalogue.request =
                Some((cat_g, conn_g, cat_re_rx));
            for res in probe_results {
                assert!(
                    s.workspace
                        .as_ref()
                        .unwrap()
                        .restored_draft_checks
                        .0
                        .try_send(res)
                        .is_ok()
                );
            }
            // 4. Drain both catalogue proofs and all 3 404 probes in ONE single workspace::poll.
            let _ = crate::workspace::poll(&mut s, 2.0, &mut tx);
            let ui_done = s.workspace.as_ref().unwrap();
            assert_eq!(
                ui_done.entries[0].owned_directories,
                Some((
                    proj.id.clone(),
                    crate::workspace::state::catalogue::families::owned_directory_keys(
                        "/fixture",
                        &[]
                    )
                ))
            );
            assert!(
                ui_done.restored_draft_in_flight.is_empty()
                    && ui_done.entries[0].catalogue.request.is_none(),
                "single workspace::poll tick must drain catalogue proofs and all 3 probes"
            );
        });
        let _ = stop.send(());
        let _ = server.join();
        let Tab::Workspace(after) = &s.workspace.as_ref().unwrap().entries[0].saved else {
            panic!("expected workspace");
        };
        assert!(
            !after.drafts.contains_key("ses_inv_p1")
                && after
                    .drafts
                    .iter()
                    .any(|(k, v)| crate::workspace::is_local_draft_id(k) && v == "recover inv p1"),
            "inventory page 1 proof predating probe must NOT fence valid 404 for ses_inv_p1"
        );
        assert_eq!(
            after.drafts.get("ses_inv_p2").map(String::as_str),
            Some("keep inv p2"),
            "inventory page 2 proof acquired after probe must fence late 404 for ses_inv_p2"
        );
        assert_eq!(
            after.drafts.get("ses_linked_p1").map(String::as_str),
            Some("keep linked p1"),
            "linked target page proof acquired after probe must fence late 404 for ses_linked_p1"
        );
    }
}
