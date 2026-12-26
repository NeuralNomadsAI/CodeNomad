use super::*;
use crate::{
    catalog::Session,
    platform,
    workspace::{self, Tab},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

async fn serve_cleanup_server(
    listener: TcpListener,
    non_empty_id: &'static str,
    deleted: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) {
    loop {
        let Ok((mut socket, _)) = listener.accept().await else {
            break;
        };
        let deleted = deleted.clone();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 4096];
            let Ok(n) = socket.read(&mut buf).await else {
                return;
            };
            let req = String::from_utf8_lossy(&buf[..n]);
            let first = req.lines().next().unwrap_or("");
            let (status, body): (u16, Value) = if first.starts_with("GET /api/meta ") {
                if deleted.lock().unwrap().is_empty() {
                    (200, json!({"apiContract":1,"serverId":"origin"}))
                } else {
                    (403, json!({}))
                }
            } else if let Some(rest) =
                first.strip_prefix("POST /api/workspaces/ws1/session-cleanup/")
            {
                let sid = rest.split_whitespace().next().unwrap_or("");
                deleted.lock().unwrap().push(sid.to_owned());
                (200, json!({"deleted": true}))
            } else if first.contains(&format!("/api/session/{non_empty_id}/message?")) {
                (200, json!({"data": [{"id": "msg_1"}], "cursor": {}}))
            } else if first.contains("/message?") {
                (200, json!({"data": [], "cursor": {}}))
            } else if first.contains("/inbox") {
                (200, json!({"data": []}))
            } else if first.contains("parentID=") {
                (200, json!({"data": [], "cursor": {}}))
            } else if first.contains("/api/session/active") {
                (200, json!({"data": {}}))
            } else if let Some(rest) =
                first.strip_prefix("GET /workspaces/ws1/instance/api/session/")
            {
                let sid = rest.split_whitespace().next().unwrap_or("");
                (
                    200,
                    json!({"data": {"id": sid, "projectID": "proj1", "location": {"directory": "/repo"}, "time": {"updated": 1}}}),
                )
            } else {
                (404, json!({}))
            };
            let payload = body.to_string();
            let resp = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        });
    }
}

#[test]
fn automatic_cleanup_sweeps_only_blank_unprotected_sessions_and_coalesces() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let deleted = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let server = tokio::spawn(serve_cleanup_server(listener, "ses_used", deleted.clone()));

        let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        backend.attest_server().await.unwrap();
        let renewed = Backend::unauthenticated(&backend.base).unwrap();
        renewed.attest_server().await.unwrap();
        let project = Project {
            id: "ws1".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let mut state = crate::init();
        crate::gallery::shell::fixture(&mut state);
        state.workspace = Some(workspace::Ui::new());
        workspace::connected(&mut state);
        crate::settings::fixture_config_doc(
            &mut state,
            json!({"settings": {"autoCleanupBlankSessions": true}}),
        );
        {
            let l = state.screen.launcher_mut().unwrap();
            l.connection = Some(backend.clone());
            l.project = Some(project.clone());
            l.sessions = vec![
                Session {
                    id: "ses_new".into(),
                    title: "New".into(),
                },
                Session {
                    id: "ses_blank".into(),
                    title: "Blank".into(),
                },
                Session {
                    id: "ses_draft".into(),
                    title: "Draft".into(),
                },
                Session {
                    id: "ses_used".into(),
                    title: "Used".into(),
                },
            ];
        }
        workspace::opened(&mut state, &project);
        let ui = state.workspace.as_mut().unwrap();
        for (id, connection) in [
            ("peer", backend.clone()),
            ("renewed", renewed),
            ("unknown", Backend::unauthenticated(&backend.base).unwrap()),
            (
                "other",
                Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
            ),
        ] {
            let Tab::Workspace(mut saved) = ui.entries[ui.active].saved.clone() else {
                panic!("expected an open project");
            };
            saved.workspace_id = Some(id.into());
            let mut tab = super::super::entry(id.into(), Tab::Workspace(saved));
            tab.binding = Some(connection);
            tab.project = Some(Project {
                id: id.into(),
                ..project.clone()
            });
            tab.sessions.push(Session {
                id: "ses_blank".into(),
                title: "Copy".into(),
            });
            tab.listed_sessions.insert("ses_blank".into());
            tab.visits.record("ses_blank", None, true);
            tab.idle_markers
                .observe_working("ses_blank", Some(None), 0.0, true);
            tab.idle_markers.observe_idle("ses_blank", Some(None), 1.0);
            ui.entries.push(tab);
        }
        let renewed = crate::preview::PreviewKey::new("renewed", "ses_blank");
        state.preview.sessions.insert(
            renewed.clone(),
            crate::preview::SessionPreview::new("https://example.test/".into(), false),
        );
        if let Some(ui) = &mut state.workspace
            && let Tab::Workspace(saved) = &mut ui.entries[ui.active].saved
        {
            saved.active_session_id = Some("ses_new".into());
            saved.drafts.insert("ses_draft".into(), "typed text".into());
        }

        let mut rt = rune::Runtime::new(
            state,
            crate::view,
            (1000.0, 800.0),
            rune::Env::new(false, 1.0),
        );
        rt.update(|s, _tx| {
            schedule(s, "ses_new");
            // Overlapping call on the same generation coalesces instead of resetting.
            schedule(s, "ses_new");
            assert!(
                s.workspace.as_ref().unwrap().entries[0]
                    .blank_cleanup
                    .active()
            );
        });
        let deadline = Instant::now() + Duration::from_secs(30);
        while rt.state.workspace.as_ref().unwrap().entries[0]
            .blank_cleanup
            .active()
        {
            assert!(Instant::now() < deadline, "blank cleanup sweep timed out");
            // Revoke attestation after the write succeeds and before the UI consumes it.
            if let Some(dispatch) = rt.state.workspace.as_ref().unwrap().entries[0]
                .blank_cleanup
                .sweep
                .as_ref()
                .unwrap()
                .in_flight
                .as_ref()
                .filter(|step| step.step == Step::Dispatch)
            {
                if dispatch.reply.is_empty() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    continue;
                }
                assert!(backend.attest_server().await.is_err());
                assert!(backend.client.attestation_revoked());
                assert!(!backend.client.server_identity_mismatch());
            }
            rt.update(|s, tx| {
                let Some(mut ui) = s.workspace.take() else {
                    return;
                };
                let _ = poll(s, &mut ui, tx);
                s.workspace = Some(ui);
            });
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(deleted.lock().unwrap().as_slice(), ["ses_blank"]);
        assert!(backend.client.attestation_revoked());
        let ids: Vec<_> = rt
            .state
            .screen
            .launcher()
            .unwrap()
            .sessions
            .iter()
            .map(|row| row.id.as_str())
            .collect();
        assert_eq!(ids, ["ses_new", "ses_draft", "ses_used"]);
        assert!(!rt.state.preview.sessions.contains_key(&renewed));
        let tabs = &rt.state.workspace.as_ref().unwrap().entries;
        for tab in &tabs[1..] {
            let retained = matches!(tab.key.as_str(), "other" | "unknown");
            assert_eq!(
                tab.sessions.iter().any(|row| row.id == "ses_blank"),
                retained,
                "tab {}",
                tab.key
            );
            assert_eq!(tab.listed_sessions.contains("ses_blank"), retained);
            assert_eq!(tab.visits.current() == Some("ses_blank"), retained);
            assert_eq!(tab.idle_markers.tracks("ses_blank"), retained);
        }
        server.abort();
    });
}

#[test]
fn auto_cleanup_aborts_preflight_on_selection_and_blocks_reopen_during_dispatch() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (preflight_seen_tx, preflight_seen_rx) = tokio::sync::oneshot::channel::<()>();
        let (dispatch_seen_tx, dispatch_seen_rx) = tokio::sync::oneshot::channel::<()>();
        let (dispatch_release_tx, dispatch_release_rx) = tokio::sync::oneshot::channel::<()>();
        let preflight_seen_tx = std::sync::Arc::new(std::sync::Mutex::new(Some(preflight_seen_tx)));
        let dispatch_seen_tx = std::sync::Arc::new(std::sync::Mutex::new(Some(dispatch_seen_tx)));
        let dispatch_release_rx =
            std::sync::Arc::new(tokio::sync::Mutex::new(Some(dispatch_release_rx)));
        let posted = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));

        let server = {
            let posted = posted.clone();
            tokio::spawn(async move {
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        break;
                    };
                    let preflight_seen_tx = preflight_seen_tx.clone();
                    let dispatch_seen_tx = dispatch_seen_tx.clone();
                    let dispatch_release_rx = dispatch_release_rx.clone();
                    let posted = posted.clone();
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 4096];
                        let Ok(n) = socket.read(&mut buf).await else {
                            return;
                        };
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let first = req.lines().next().unwrap_or("");
                        if first.contains("/api/session/ses_preflight/message?") {
                            if let Some(tx) = preflight_seen_tx.lock().unwrap().take() {
                                let _ = tx.send(());
                            }
                            // Hold connection open until client cancels preflight.
                            let mut drain = [0u8; 64];
                            let _ = socket.read(&mut drain).await;
                            return;
                        }
                        if let Some(rest) =
                            first.strip_prefix("POST /api/workspaces/ws1/session-cleanup/")
                        {
                            let sid = rest.split_whitespace().next().unwrap_or("");
                            posted.lock().unwrap().push(sid.to_owned());
                            if sid == "ses_dispatch" {
                                if let Some(tx) = dispatch_seen_tx.lock().unwrap().take() {
                                    let _ = tx.send(());
                                }
                                if let Some(rx) = dispatch_release_rx.lock().await.take() {
                                    let _ = rx.await;
                                }
                            }
                            let payload = r#"{"deleted":true}"#;
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                                payload.len()
                            );
                            let _ = socket.write_all(resp.as_bytes()).await;
                            return;
                        }
                        let body: Value = if first.contains("/message?") {
                            json!({"data": [], "cursor": {}})
                        } else if first.contains("/inbox") {
                            json!({"data": []})
                        } else if first.contains("parentID=") {
                            json!({"data": [], "cursor": {}})
                        } else if first.contains("/api/session/active") {
                            json!({"data": {}})
                        } else if let Some(rest) =
                            first.strip_prefix("GET /workspaces/ws1/instance/api/session/")
                        {
                            let sid = rest.split_whitespace().next().unwrap_or("");
                            json!({"data": {"id": sid, "projectID": "proj1", "location": {"directory": "/repo"}, "time": {"updated": 1}}})
                        } else {
                            json!({})
                        };
                        let payload = body.to_string();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                            payload.len()
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                    });
                }
            })
        };

        let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        let project = Project {
            id: "ws1".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let mut state = crate::init();
        crate::gallery::shell::fixture(&mut state);
        state.workspace = Some(workspace::Ui::new());
        workspace::connected(&mut state);
        crate::settings::fixture_config_doc(
            &mut state,
            json!({"settings": {"autoCleanupBlankSessions": true}}),
        );
        {
            let l = state.screen.launcher_mut().unwrap();
            l.connection = Some(backend);
            l.project = Some(project.clone());
            l.sessions = vec![
                Session {
                    id: "ses_new".into(),
                    title: "New".into(),
                },
                Session {
                    id: "ses_preflight".into(),
                    title: "Preflight".into(),
                },
                Session {
                    id: "ses_dispatch".into(),
                    title: "Dispatch".into(),
                },
            ];
        }
        workspace::opened(&mut state, &project);
        let mut rt = rune::Runtime::new(
            state,
            crate::view,
            (1000.0, 800.0),
            rune::Env::new(false, 1.0),
        );
        rt.update(|s, tx| {
            schedule(s, "ses_new");
            let mut ui = s.workspace.take().unwrap();
            let _ = poll(s, &mut ui, tx);
            s.workspace = Some(ui);
        });
        tokio::time::timeout(Duration::from_secs(30), preflight_seen_rx)
            .await
            .expect("preflight did not start")
            .unwrap();

        // Synchronously abort preflight as navigation does when selecting a session.
        rt.update(|s, _tx| {
            crate::shell::blank_cleanup::abort_for_session(s, "ses_preflight");
        });

        // Drive sweep until ses_dispatch enters in-flight POST deletion.
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut dispatch_seen_rx = Some(dispatch_seen_rx);
        while dispatch_seen_rx.is_some() {
            assert!(Instant::now() < deadline, "dispatch did not start");
            rt.update(|s, tx| {
                let mut ui = s.workspace.take().unwrap();
                let _ = poll(s, &mut ui, tx);
                s.workspace = Some(ui);
            });
            if let Some(rx) = dispatch_seen_rx.as_mut()
                && rx.try_recv().is_ok()
            {
                dispatch_seen_rx = None;
            } else {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }

        // Reopen guard must block selecting ses_dispatch while POST is in flight, and
        // abort_for_session / poll must NOT drop the in-flight POST outcome.
        assert!(crate::shell::blank_cleanup::is_deleting_session(
            &rt.state,
            "ws1",
            "ses_dispatch"
        ));
        rt.update(|s, tx| {
            crate::shell::blank_cleanup::abort_for_session(s, "ses_dispatch");
            let mut ui = s.workspace.take().unwrap();
            let _ = poll(s, &mut ui, tx);
            s.workspace = Some(ui);
        });
        assert!(crate::shell::blank_cleanup::is_deleting_session(
            &rt.state,
            "ws1",
            "ses_dispatch"
        ));

        let _ = dispatch_release_tx.send(());
        let finish_deadline = Instant::now() + Duration::from_secs(30);
        while rt.state.workspace.as_ref().unwrap().entries[0]
            .blank_cleanup
            .active()
        {
            assert!(Instant::now() < finish_deadline, "dispatch did not finish");
            rt.update(|s, tx| {
                let mut ui = s.workspace.take().unwrap();
                let _ = poll(s, &mut ui, tx);
                s.workspace = Some(ui);
            });
            tokio::time::sleep(Duration::from_millis(5)).await;
        }

        assert_eq!(posted.lock().unwrap().as_slice(), ["ses_dispatch"]);
        let ids: Vec<_> = rt
            .state
            .screen
            .launcher()
            .unwrap()
            .sessions
            .iter()
            .map(|row| row.id.as_str())
            .collect();
        assert_eq!(ids, ["ses_new", "ses_preflight"]);
        server.abort();
    });
}

#[test]
fn auto_cleanup_stops_on_unauthorized_and_unavailable_outages() {
    for status in [401u16, 503u16] {
        platform::block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
            let server = {
                let seen = seen.clone();
                tokio::spawn(async move {
                    loop {
                        let Ok((mut socket, _)) = listener.accept().await else {
                            break;
                        };
                        let seen = seen.clone();
                        tokio::spawn(async move {
                            let mut buf = vec![0u8; 4096];
                            let Ok(n) = socket.read(&mut buf).await else {
                                return;
                            };
                            let req = String::from_utf8_lossy(&buf[..n]);
                            let first = req.lines().next().unwrap_or("").to_owned();
                            seen.lock().unwrap().push(first);
                            let payload = r#"{"error":"failed"}"#;
                            let resp = format!(
                                "HTTP/1.1 {status} ERR\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                                payload.len()
                            );
                            let _ = socket.write_all(resp.as_bytes()).await;
                        });
                    }
                })
            };

            let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
            let project = Project {
                id: "ws1".into(),
                path: "/repo".into(),
                temporary: false,
            };
            let mut state = crate::init();
            crate::gallery::shell::fixture(&mut state);
            state.workspace = Some(workspace::Ui::new());
            workspace::connected(&mut state);
            crate::settings::fixture_config_doc(
                &mut state,
                json!({"settings": {"autoCleanupBlankSessions": true}}),
            );
            {
                let l = state.screen.launcher_mut().unwrap();
                l.connection = Some(backend);
                l.project = Some(project.clone());
                l.sessions = vec![
                    Session {
                        id: "ses_new".into(),
                        title: "New".into(),
                    },
                    Session {
                        id: "ses_first".into(),
                        title: "First".into(),
                    },
                    Session {
                        id: "ses_second".into(),
                        title: "Second".into(),
                    },
                ];
            }
            workspace::opened(&mut state, &project);
            let mut rt = rune::Runtime::new(
                state,
                crate::view,
                (1000.0, 800.0),
                rune::Env::new(false, 1.0),
            );
            rt.update(|s, _tx| schedule(s, "ses_new"));

            let deadline = Instant::now() + Duration::from_secs(30);
            while rt.state.workspace.as_ref().unwrap().entries[0]
                .blank_cleanup
                .active()
            {
                assert!(Instant::now() < deadline, "sweep timed out for {status}");
                rt.update(|s, tx| {
                    let mut ui = s.workspace.take().unwrap();
                    let _ = poll(s, &mut ui, tx);
                    s.workspace = Some(ui);
                });
                tokio::time::sleep(Duration::from_millis(5)).await;
            }

            let requests = seen.lock().unwrap().clone();
            assert_eq!(requests.len(), 1, "must stop immediately on HTTP {status}");
            assert!(requests[0].contains("ses_first"));
            assert_eq!(
                rt.state.screen.launcher().unwrap().authentication_required,
                status == 401
            );
            server.abort();
        });
    }
}
