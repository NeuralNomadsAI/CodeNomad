use super::super::*;
use super::{MockCleanupServer, cleanup_runtime, drive_cleanup};
use crate::{catalog::Session, strings};
use serde_json::json;
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn route_unavailable_degrades_gracefully_and_stops_sweep() {
    let server = MockCleanupServer::start(|first| {
        if first.starts_with("POST /api/workspaces/ws-clean/session-cleanup/") {
            return (404, json!({"error": "Not Found"}));
        }
        if first.contains("/message?") {
            return (200, json!({"data": [], "cursor": {}}));
        }
        if first.starts_with("GET /workspaces/ws-clean/instance/api/session/ses_blank_1 HTTP/") {
            return (
                200,
                json!({"data": {"id": "ses_blank_1", "projectID": "proj-1", "location": {"directory": "/repo"}, "time": {"updated": 1}}}),
            );
        }
        if first.contains("/inbox") {
            return (200, json!({"data": []}));
        }
        if first.contains("parentID=") {
            return (200, json!({"data": [], "cursor": {}}));
        }
        if first.contains("/api/session/active") {
            return (200, json!({"data": {}}));
        }
        (404, json!({}))
    });

    let mut rt = cleanup_runtime(
        server.backend.clone(),
        vec![
            Session {
                id: "ses_blank_1".into(),
                title: "Blank 1".into(),
            },
            Session {
                id: "ses_blank_2".into(),
                title: "Blank 2".into(),
            },
        ],
        None,
    );

    rt.update(|s, tx| {
        assert!(open_confirm(s, None, tx));
        confirm(s, tx);
    });
    drive_cleanup(&mut rt);

    // Stopped immediately on 404 without preflighting ses_blank_2 and surfaced an error notice.
    let seen = server.requests();
    assert!(!seen.iter().any(|r| r.contains("ses_blank_2")));
    assert_eq!(rt.state.screen.launcher().unwrap().sessions.len(), 2);
    assert!(
        !rt.elements()
            .iter()
            .any(|el| el.text.as_deref().is_some_and(|t| t.contains("Cleaned up")))
    );
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.text.as_deref() == Some("Unavailable")),
        "expected unavailable notice when cleanup route returns 404/501"
    );
}

#[test]
fn preflight_404_on_deleted_session_skips_candidate_and_continues_sweep() {
    let server = MockCleanupServer::start(|first| {
        if first.contains("ses_gone") {
            return (
                404,
                json!({"_tag": "SessionNotFoundError", "sessionID": "ses_gone"}),
            );
        }
        if first.starts_with("POST /api/workspaces/ws-clean/session-cleanup/ses_blank_2") {
            return (200, json!({"deleted": true}));
        }
        if first.contains("/message?") {
            return (200, json!({"data": [], "cursor": {}}));
        }
        if first.starts_with("GET /workspaces/ws-clean/instance/api/session/ses_blank_2 HTTP/") {
            return (
                200,
                json!({"data": {"id": "ses_blank_2", "projectID": "proj-1", "location": {"directory": "/repo"}, "time": {"updated": 1}}}),
            );
        }
        if first.contains("/inbox") {
            return (200, json!({"data": []}));
        }
        if first.contains("parentID=") {
            return (200, json!({"data": [], "cursor": {}}));
        }
        if first.contains("/api/session/active") {
            return (200, json!({"data": {}}));
        }
        (404, json!({}))
    });

    let mut rt = cleanup_runtime(
        server.backend.clone(),
        vec![
            Session {
                id: "ses_gone".into(),
                title: "Gone".into(),
            },
            Session {
                id: "ses_blank_2".into(),
                title: "Blank 2".into(),
            },
        ],
        None,
    );

    rt.update(|s, tx| {
        assert!(open_confirm(s, None, tx));
        confirm(s, tx);
        // Simulate catalogue pagination ("More sessions") bumping catalogue_generation mid-sweep.
        if let Some(l) = s.screen.launcher_mut() {
            l.catalogue_generation = l.catalogue_generation.wrapping_add(1);
        }
    });
    drive_cleanup(&mut rt);

    let seen = server.requests();
    assert!(
        seen.iter()
            .any(|r| r.starts_with("POST /api/workspaces/ws-clean/session-cleanup/ses_blank_2")),
        "a SessionNotFoundError 404 or catalogue pagination must not abort the sweep"
    );
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.text.as_deref() == Some("Cleaned up 1 blank session")),
        "expected cleanup toast after skipping missing session"
    );
}

#[test]
fn unauthorized_response_triggers_auth_recovery_and_cancels_sweep() {
    let server = MockCleanupServer::start(|_| (401, json!({"error": "Authentication required"})));
    let mut rt = cleanup_runtime(
        server.backend.clone(),
        vec![
            Session {
                id: "ses_blank_1".into(),
                title: "Blank 1".into(),
            },
            Session {
                id: "ses_blank_2".into(),
                title: "Blank 2".into(),
            },
        ],
        None,
    );

    rt.update(|s, tx| {
        assert!(open_confirm(s, None, tx));
        confirm(s, tx);
    });
    drive_cleanup(&mut rt);

    assert!(rt.state.screen.launcher().unwrap().authentication_required);
    assert!(!rt.state.blank_cleanup.is_sweeping());
    assert!(!server.requests().iter().any(|r| r.contains("ses_blank_2")));
}

#[test]
fn projects_cleanup_outage_keeps_dispatched_delete() {
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut rt = cleanup_runtime(
        backend.clone(),
        ["ses_a", "ses_b"]
            .into_iter()
            .map(|id| Session {
                id: id.into(),
                title: id.into(),
            })
            .collect(),
        None,
    );
    let (done, rx) = bounded(1);
    let (failed, rx_failed) = bounded(1);
    let (cancel, _cancelled) = bounded(1);
    assert!(
        failed
            .try_send(StepOutcome::Verified {
                session_id: "ses_b".into(),
                result: Err(BlankCleanupError::Unavailable("503".into())),
            })
            .is_ok()
    );
    rt.update(|s, tx| {
        let l = s.screen.launcher().unwrap();
        s.blank_cleanup.sweep = Some(Box::new(Sweep {
            generation: s.blank_cleanup.generation,
            backend,
            project: l.project.clone().unwrap(),
            connection_generation: l.connection_generation(),
            candidates: Default::default(),
            pending_deletes: Default::default(),
            probed: true,
            deleted_count: 0,
            in_flight: vec![
                InFlight {
                    session_id: "ses_a".into(),
                    deleting: true,
                    aborted: false,
                    cancel: Some(cancel),
                    rx,
                },
                InFlight {
                    session_id: "ses_b".into(),
                    deleting: false,
                    aborted: false,
                    cancel: None,
                    rx: rx_failed,
                },
            ],
        }));
        assert!(is_deleting_session(s, "ws-clean", "ses_a"));
        poll(s, tx);
        assert!(is_deleting_session(s, "ws-clean", "ses_a"));
        assert!(
            done.try_send(StepOutcome::Deleted {
                session_id: "ses_a".into(),
                result: Ok(true),
            })
            .is_ok()
        );
        poll(s, tx);
        assert!(!s.blank_cleanup.is_sweeping());
        let sessions = &s.screen.launcher().unwrap().sessions;
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "ses_b");
    });
}

#[test]
fn server_503_outage_stops_sweep_immediately_without_touching_remaining_candidates() {
    let server = MockCleanupServer::start(|_| (503, json!({"error": "Unavailable"})));
    let mut rt = cleanup_runtime(
        server.backend.clone(),
        vec![
            Session {
                id: "ses_blank_1".into(),
                title: "Blank 1".into(),
            },
            Session {
                id: "ses_blank_2".into(),
                title: "Blank 2".into(),
            },
        ],
        None,
    );

    rt.update(|s, tx| {
        assert!(open_confirm(s, None, tx));
        confirm(s, tx);
    });
    drive_cleanup(&mut rt);

    assert!(!rt.state.blank_cleanup.is_sweeping());
    assert!(can_start(&rt.state));
    let seen = server.requests();
    assert_eq!(seen.len(), 1);
    assert!(!seen.iter().any(|r| r.contains("ses_blank_2")));
}

#[test]
fn poll_preserves_received_401_even_if_session_becomes_protected() {
    let server = MockCleanupServer::start(|_| (401, json!({"error": "Unauthorized"})));
    let backend = server.backend.clone();
    let mut rt = cleanup_runtime(
        backend.clone(),
        vec![
            Session {
                id: "ses_auth_race".into(),
                title: "Auth Race".into(),
            },
            Session {
                id: "ses_never_called".into(),
                title: "Never".into(),
            },
        ],
        None,
    );

    rt.update(|s, tx| {
        assert!(open_confirm(s, None, tx));
        confirm(s, tx);
    });

    // Wait until the 401 response has been delivered into InFlight::rx before calling poll.
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        let ready = rt
            .state
            .blank_cleanup
            .sweep
            .as_ref()
            .and_then(|sweep| sweep.in_flight.first())
            .is_some_and(|active| !active.rx.is_empty());
        if ready {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }

    // Protect ses_auth_race AFTER 401 arrived: abort_for_session + poll must still surface 401
    // and never advance to ses_never_called.
    let bound = Backend {
        workspace: "ws-clean".into(),
        session: "ses_auth_race".into(),
        ..backend
    };
    workspace::bound(&mut rt.state, &bound);
    rt.update(|s, tx| {
        let _ = strings::with_locale("en", || poll(s, tx));
    });
    assert!(!rt.state.blank_cleanup.is_sweeping());
    assert!(rt.state.screen.launcher().unwrap().authentication_required);
    assert!(
        !server
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|req| req.contains("ses_never_called")),
        "sweep must stop on 401 instead of advancing to ses_never_called"
    );
}
