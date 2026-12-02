use super::*;

#[test]
fn real_http_catalogue_poll_and_restored_probes_fence_same_tick_drainage() {
    let mut tx = rune::Tx::default();

    // Real HTTP
    // catalogue::poll + real restored-draft probes verifying post-permit epoch assignment and
    // exact same-tick drainage in both directions.
    {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            sync::{Arc, Mutex, mpsc},
            time::Duration,
        };

        // (a) Background permits are saturated when catalogue refresh spawns BEFORE probe starts;
        //     probe starts while permits are held (stamping started_epoch = 1); then permits are
        //     released so backend.sessions acquires a permit and stamps read_epoch = 2 > 1. Both
        //     results are awaited on their client channels and drained in ONE workspace::poll.
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let address = format!("http://{}/", listener.local_addr().unwrap());
            let (probe_entered_tx, probe_entered_rx) = tokio::sync::oneshot::channel::<()>();
            let probe_entered_tx = Arc::new(Mutex::new(Some(probe_entered_tx)));
            let (release_probe_tx, release_probe_rx) = mpsc::channel::<()>();
            let release_probe_rx = Arc::new(Mutex::new(release_probe_rx));
            let (sessions_done_tx, sessions_done_rx) = tokio::sync::oneshot::channel::<()>();
            let sessions_done_tx = Arc::new(Mutex::new(Some(sessions_done_tx)));
            let (stop, stopped) = mpsc::channel::<()>();
            let server = std::thread::spawn(move || {
                let mut handlers = Vec::new();
                while matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                    let Ok((mut socket, _)) = listener.accept() else {
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    };
                    let probe_entered = probe_entered_tx.clone();
                    let release_probe = release_probe_rx.clone();
                    let sessions_done = sessions_done_tx.clone();
                    handlers.push(std::thread::spawn(move || {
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
                        let mut signal_sessions_done = false;
                        let (status, body): (u16, String) = if line.contains("/instance/api/location")
                        {
                            (
                                200,
                                r#"{"data":{"directory":"/fixture","project":{"id":"global"}}}"#
                                    .into(),
                            )
                        } else if line.contains("/instance/api/session/ses_passive_live ") {
                            if let Some(tx) = probe_entered.lock().unwrap().take() {
                                let _ = tx.send(());
                            }
                            assert!(
                                release_probe
                                    .lock()
                                    .unwrap()
                                    .recv_timeout(Duration::from_secs(5))
                                    .is_ok()
                            );
                            (
                                404,
                                r#"{"_tag":"SessionNotFoundError","sessionID":"ses_passive_live"}"#
                                    .into(),
                            )
                        } else if line.contains("/instance/api/session?")
                            || line.contains("/instance/api/session ")
                        {
                            signal_sessions_done = true;
                            (
                                200,
                                r#"{"data":[{"id":"ses_passive_live","title":"live","location":{"directory":"/fixture"}}]}"#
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
                        if signal_sessions_done
                            && let Some(tx) = sessions_done.lock().unwrap().take()
                        {
                            let _ = tx.send(());
                        }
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
                id: "ws-passive-a".into(),
                path: "/fixture".into(),
                temporary: false,
            };
            let mut tab = closed("ses_passive_live", "keep passive");
            tab.active_session_id = None;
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
            s.screen.launcher_mut().unwrap().project = Some(proj.clone());
            s.workspace = Some(ui);
            let conn = s.screen.launcher().unwrap().connection.clone().unwrap();
            let empty = std::collections::HashSet::new();
            crate::platform::block_on(async {
                // 1. Saturate BOTH background permits BEFORE spawning the catalogue refresh so
                //    the refresh task blocks on `reads.background()` with zero permits available.
                let (_keep_permits, alive) = codenomad_client::bounded(1);
                let permit_1 = s.reads.background(&alive).await.unwrap();
                let permit_2 = s.reads.background(&alive).await.unwrap();
                crate::workspace::schedule_catalogue_refresh(&mut s);
                let _ = crate::workspace::poll(&mut s, 1.0, &mut tx);
                for _ in 0..8 {
                    tokio::task::yield_now().await;
                }
                assert_eq!(
                    s.workspace
                        .as_ref()
                        .unwrap()
                        .restored_draft_presence_epoch
                        .load(std::sync::atomic::Ordering::SeqCst),
                    0,
                    "catalogue refresh must NOT stamp read_epoch while waiting for background permits"
                );
                // 2. Start probe while catalogue is parked on reads.background().
                crate::workspace::check_restored_draft_sessions(&mut s, &conn, &proj, &empty);
                assert!(
                    tokio::time::timeout(Duration::from_secs(5), probe_entered_rx)
                        .await
                        .is_ok(),
                    "probe must stamp started_epoch and enter handler while permits are saturated"
                );
                // 3. Release background permits so catalogue acquires its permit and stamps
                //    read_epoch > started_epoch right before backend.sessions.
                drop(permit_1);
                drop(permit_2);
                assert!(
                    tokio::time::timeout(Duration::from_secs(5), sessions_done_rx)
                        .await
                        .is_ok(),
                    "passive sessions GET must complete after probe started"
                );
                let (cat_g, conn_g, cat_rx) = s.workspace.as_mut().unwrap().entries[0]
                    .catalogue
                    .request
                    .take()
                    .expect("catalogue request must still be pending");
                let cat_item = tokio::time::timeout(Duration::from_secs(5), cat_rx.recv())
                    .await
                    .expect("catalogue client task must enqueue decoded page")
                    .unwrap();
                let cat_epoch = cat_item
                    .as_ref()
                    .expect("catalogue result must be Some")
                    .3
                    .iter()
                    .find_map(|(id, ep)| (id == "ses_passive_live").then_some(*ep))
                    .expect("ses_passive_live proof epoch");
                let (cat_re_tx, cat_re_rx) = codenomad_client::bounded(1);
                assert!(cat_re_tx.try_send(cat_item).is_ok());
                s.workspace.as_mut().unwrap().entries[0].catalogue.request =
                    Some((cat_g, conn_g, cat_re_rx));
                // 4. Release the blocked probe, await its exact NotFound result on the client
                //    channel, verify read_epoch > started_epoch, re-enqueue, and run ONE poll.
                let _ = release_probe_tx.send(());
                let probe_res = tokio::time::timeout(
                    Duration::from_secs(5),
                    s.workspace.as_ref().unwrap().restored_draft_checks.1.recv(),
                )
                .await
                .expect("probe task must enqueue result")
                .unwrap();
                assert_eq!(
                    probe_res.absence,
                    Some(Some(codenomad_client::catalog::SessionAbsence::NotFound)),
                    "probe must have produced NotFound before same-tick polling"
                );
                assert!(
                    cat_epoch > probe_res.started_epoch,
                    "post-permit sessions read_epoch must exceed pre-permit probe started_epoch"
                );
                assert!(
                    s.workspace
                        .as_ref()
                        .unwrap()
                        .restored_draft_checks
                        .0
                        .try_send(probe_res)
                        .is_ok()
                );
                let _ = crate::workspace::poll(&mut s, 2.0, &mut tx);
                let ui_done = s.workspace.as_ref().unwrap();
                assert!(
                    ui_done.restored_draft_in_flight.is_empty()
                        && ui_done.entries[0].catalogue.request.is_none(),
                    "single workspace::poll tick must drain both queued results together"
                );
            });
            let _ = stop.send(());
            let _ = server.join();
            assert!(
                s.screen
                    .launcher()
                    .unwrap()
                    .listed_sessions
                    .contains("ses_passive_live"),
                "passive sessions page must have been decoded and applied by catalogue::poll"
            );
            let Tab::Workspace(after) = &s.workspace.as_ref().unwrap().entries[0].saved else {
                panic!("expected workspace");
            };
            assert_eq!(
                after.drafts.get("ses_passive_live").map(String::as_str),
                Some("keep passive"),
                "post-permit sessions GET started after probe must fence the late 404 even though catalogue refresh spawned first"
            );
        }

        // (b) Catalogue sessions GET completes BEFORE probe starts -> must NOT fence valid 404.
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let address = format!("http://{}/", listener.local_addr().unwrap());
            let (sessions_done_tx, sessions_done_rx) = tokio::sync::oneshot::channel::<()>();
            let sessions_done_tx = Arc::new(Mutex::new(Some(sessions_done_tx)));
            let (probe_done_tx, probe_done_rx) = tokio::sync::oneshot::channel::<()>();
            let probe_done_tx = Arc::new(Mutex::new(Some(probe_done_tx)));
            let (stop, stopped) = mpsc::channel::<()>();
            let server = std::thread::spawn(move || {
                let mut handlers = Vec::new();
                while matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                    let Ok((mut socket, _)) = listener.accept() else {
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    };
                    let sessions_done = sessions_done_tx.clone();
                    let probe_done = probe_done_tx.clone();
                    handlers.push(std::thread::spawn(move || {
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
                        let mut is_sessions = false;
                        let mut is_probe = false;
                        let (status, body): (u16, String) = if line.contains("/instance/api/location")
                        {
                            (
                                200,
                                r#"{"data":{"directory":"/fixture","project":{"id":"global"}}}"#
                                    .into(),
                            )
                        } else if line.contains("/instance/api/session/ses_passive_deleted ") {
                            is_probe = true;
                            (
                                404,
                                r#"{"_tag":"SessionNotFoundError","sessionID":"ses_passive_deleted"}"#
                                    .into(),
                            )
                        } else if line.contains("/instance/api/session?")
                            || line.contains("/instance/api/session ")
                        {
                            is_sessions = true;
                            (
                                200,
                                r#"{"data":[{"id":"ses_passive_deleted","title":"pre-delete","location":{"directory":"/fixture"}}]}"#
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
                        if is_sessions
                            && let Some(tx) = sessions_done.lock().unwrap().take()
                        {
                            let _ = tx.send(());
                        }
                        if is_probe
                            && let Some(tx) = probe_done.lock().unwrap().take()
                        {
                            let _ = tx.send(());
                        }
                    }));
                }
                for h in handlers {
                    let _ = h.join();
                }
            });
            let mut s_old = draft_state();
            s_old
                .screen
                .launcher_mut()
                .unwrap()
                .connection
                .as_mut()
                .unwrap()
                .base = address;
            let proj_old = Project {
                id: "ws-passive-b".into(),
                path: "/fixture".into(),
                temporary: false,
            };
            let mut tab_old = closed("ses_passive_deleted", "recover passive");
            tab_old.active_session_id = None;
            let mut ui_old = Ui::new();
            ui_old.hydrate(crate::workspace::Snapshot {
                revision: 1,
                saved_at: 1,
                panel_widths: [None; 2],
                file_wrap: None,
                tabs: vec![Tab::Workspace(tab_old)],
                active: Some(0),
            });
            ui_old.ready = true;
            ui_old.entries[0].project = Some(proj_old.clone());
            s_old.screen.launcher_mut().unwrap().project = Some(proj_old.clone());
            s_old.workspace = Some(ui_old);
            let conn_old = s_old.screen.launcher().unwrap().connection.clone().unwrap();
            let empty = std::collections::HashSet::new();
            crate::platform::block_on(async {
                // 1. Spawn catalogue refresh and explicitly await its client channel item BEFORE
                //    starting the probe, then re-enqueue it un-polled.
                crate::workspace::schedule_catalogue_refresh(&mut s_old);
                let _ = crate::workspace::poll(&mut s_old, 1.0, &mut tx);
                assert!(
                    tokio::time::timeout(Duration::from_secs(5), sessions_done_rx)
                        .await
                        .is_ok(),
                    "pre-probe passive sessions GET must finish before probe starts"
                );
                let (cat_g, conn_g, cat_rx) = s_old.workspace.as_mut().unwrap().entries[0]
                    .catalogue
                    .request
                    .take()
                    .expect("catalogue request must be pending");
                let cat_item = tokio::time::timeout(Duration::from_secs(5), cat_rx.recv())
                    .await
                    .expect("pre-probe catalogue task must enqueue decoded page")
                    .unwrap();
                let (cat_re_tx, cat_re_rx) = codenomad_client::bounded(1);
                assert!(cat_re_tx.try_send(cat_item).is_ok());
                s_old.workspace.as_mut().unwrap().entries[0]
                    .catalogue
                    .request = Some((cat_g, conn_g, cat_re_rx));
                // 2. Start probe AFTER the passive sessions GET finished and explicitly await its
                //    NotFound result on the client channel before running ONE workspace::poll.
                crate::workspace::check_restored_draft_sessions(
                    &mut s_old, &conn_old, &proj_old, &empty,
                );
                assert!(
                    tokio::time::timeout(Duration::from_secs(5), probe_done_rx)
                        .await
                        .is_ok(),
                    "valid 404 probe must complete"
                );
                let probe_res = tokio::time::timeout(
                    Duration::from_secs(5),
                    s_old
                        .workspace
                        .as_ref()
                        .unwrap()
                        .restored_draft_checks
                        .1
                        .recv(),
                )
                .await
                .expect("probe task must enqueue result")
                .unwrap();
                assert_eq!(
                    probe_res.absence,
                    Some(Some(codenomad_client::catalog::SessionAbsence::NotFound)),
                    "probe must have produced NotFound before same-tick polling"
                );
                assert!(
                    s_old
                        .workspace
                        .as_ref()
                        .unwrap()
                        .restored_draft_checks
                        .0
                        .try_send(probe_res)
                        .is_ok()
                );
                let _ = crate::workspace::poll(&mut s_old, 2.0, &mut tx);
                let ui_done = s_old.workspace.as_ref().unwrap();
                assert!(
                    ui_done.restored_draft_in_flight.is_empty()
                        && ui_done.entries[0].catalogue.request.is_none(),
                    "single workspace::poll tick must drain both queued results together"
                );
            });
            let _ = stop.send(());
            let _ = server.join();
            assert!(
                s_old
                    .screen
                    .launcher()
                    .unwrap()
                    .listed_sessions
                    .contains("ses_passive_deleted"),
                "pre-probe passive sessions page must have been decoded and applied by catalogue::poll"
            );
            let Tab::Workspace(after_old) = &s_old.workspace.as_ref().unwrap().entries[0].saved
            else {
                panic!("expected workspace");
            };
            assert!(
                !after_old.drafts.contains_key("ses_passive_deleted")
                    && after_old
                        .drafts
                        .iter()
                        .any(|(k, v)| crate::workspace::is_local_draft_id(k)
                            && v == "recover passive"),
                "pre-probe passive sessions GET must NOT fence a valid newer 404 in the same tick"
            );
        }
    }
}
