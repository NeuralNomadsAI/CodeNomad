use super::*;
use crate::{stream::start, transport::WorkspaceEvent};
use serde_json::json;

#[test]
fn hub_upstream_health_evicts_stopped_workspaces_and_recovers_after_overflow() {
    let hub = Arc::new(Hub::default());
    // Creating and stopping more than MAX_TRACKED_LOCATIONS workspaces must never
    // leak upstream_unhealthy or trigger a permanent global lockout.
    for i in 0..(MAX_TRACKED_LOCATIONS + 25) {
        let id = format!("stopped-{i}");
        assert!(matches!(
            classify_frame(
                "message",
                &json!({
                    "type": "workspace.stopped",
                    "workspaceId": id,
                })
                .to_string(),
            ),
            FrameClass::WorkspaceStopped(_)
        ));
        assert!(matches!(
            classify_frame(
                "message",
                &json!({
                    "type": "instance.eventStatus",
                    "instanceId": id,
                    "status": "disconnected",
                    "reason": "workspace stopped",
                })
                .to_string(),
            ),
            FrameClass::ReplayStopped { error: false, .. }
        ));
        hub.note_workspace_upstream_status(&id, false);
        assert!(!hub.workspace_upstream_healthy(&id));
        hub.note_workspace_stopped(&id);
    }
    assert!(
        hub.workspace_upstream_healthy("healthy-ws"),
        "stopped workspaces must be evicted from upstream_unhealthy instead of tripping overflow"
    );

    // Even if more than MAX_TRACKED_LOCATIONS live workspaces simultaneously error and trip
    // overflow_unhealthy, a workspace that receives `connected` must recover immediately while
    // unknown workspaces remain fail-closed.
    for i in 0..(MAX_TRACKED_LOCATIONS + 10) {
        hub.note_workspace_upstream_status(&format!("errored-{i}"), false);
    }
    assert!(!hub.workspace_upstream_healthy("unverified-ws"));
    hub.note_workspace_upstream_status("recovered-ws", true);
    assert!(
        hub.workspace_upstream_healthy("recovered-ws"),
        "connected workspace must remain usable even after upstream_unhealthy overflow"
    );
    hub.note_workspace_upstream_status("recovered-ws", false);
    assert!(!hub.workspace_upstream_healthy("recovered-ws"));
}

#[test]
fn workspace_stop_wakes_deferred_inbox_outside_stream_lock() {
    use crate::inbox::FenceState;

    let check = |trigger: fn(&SharedStream, &Hub)| async move {
        let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
        backend.workspace = "ws".into();
        backend.session = "ses".into();
        let hub = backend.client.sse_hub();
        let (shared, _) = open_test_stream(&backend);
        let stream = Arc::downgrade(&shared);
        let registry = Arc::downgrade(hub);
        let (wake, observed) = bounded(2);
        let state = Arc::new(State::observing_preferences(
            bounded(1).0,
            Arc::new(move || {
                if let (Some(stream), Some(hub)) = (stream.upgrade(), registry.upgrade()) {
                    let unlocked =
                        hub.streams.try_lock().is_ok() && stream.inner.try_lock().is_ok();
                    let _ = wake.try_send(unlocked);
                }
            }),
        ));
        let (out, inbox) = bounded(1);
        start(backend.clone(), 1, out, state.clone());
        assert!(matches!(inbox.recv().await.unwrap(), Input::Opened(1)));
        let fence = state.inbox.fence(state.inbox.capture(), 0);
        let chunk = shared.begin_chunk();
        assert_eq!(fence.check(), FenceState::Deferred);
        assert!(observed.is_empty());
        trigger(&shared, hub);
        assert_eq!(fence.check(), FenceState::Invalid);
        assert_eq!(
            observed.try_recv(),
            Ok(true),
            "inbox wake under stream lock"
        );
        chunk.finish();
        assert!(observed.is_empty());
        shared.finish(hub, false);
    };
    block_bounded("workspace_stop_wakes_deferred_inbox", async {
        check(|shared, hub| {
            shared.broadcast_frame(
                hub,
                "message".into(),
                r#"{"type":"workspace.stopped","workspaceId":"ws","reason":"deleted"}"#.into(),
            );
        })
        .await;
        check(|shared, hub| {
            for _ in 0..=MAX_SUBSCRIBER_FRAMES {
                shared.broadcast_frame(
                    hub,
                    "message".into(),
                    r#"{"type":"memory.changed"}"#.into(),
                );
            }
        })
        .await;
        check(SharedStream::begin_close).await;
        check(|shared, hub| shared.finish(hub, false)).await;
    });
}

#[test]
fn workspace_stopped_survives_subscriber_overflow() {
    block_bounded("workspace_stopped_survives_subscriber_overflow", async {
        let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
        backend.workspace = "ws".into();
        backend.session = "ses".into();
        let hub = backend.client.sse_hub();
        let (shared, fast) = open_test_stream(&backend);
        let (events, _display) = bounded(4);
        let state = Arc::new(State::observing_preferences(events, Arc::new(|| {})));
        let (out, inbox) = bounded(1);
        start(backend.clone(), 1, out, state.clone());
        assert!(matches!(inbox.recv().await.unwrap(), Input::Opened(1)));

        // No yield on this single-thread runtime: only the fast subscriber drains.
        let send = |frame: &str| {
            shared.broadcast_frame(hub, "message".into(), frame.into());
            assert!(matches!(fast.pop(), Some(HubItem::Frame(_))));
        };
        for _ in 1..MAX_SUBSCRIBER_FRAMES {
            send(r#"{"type":"memory.changed"}"#);
        }
        send(
            r#"{"type":"instance.eventStatus","instanceId":"ws","status":"disconnected","reason":"workspace stopped","generation":1}"#,
        );
        assert!(!state.is_stream_closed());
        send(
            r#"{"type":"workspace.stopped","workspaceId":"ws","reason":"deleted","temporaryRetained":true}"#,
        );
        assert!(state.is_stream_closed());
        let revoked_at_ingress = state.placement_closed();
        let mut stopped = false;
        loop {
            match inbox.recv().await.unwrap() {
                Input::Workspace(
                    1,
                    WorkspaceEvent::Stopped {
                        workspace_id,
                        deleted: true,
                        temporary_retained: true,
                    },
                ) if workspace_id == "ws" => stopped = true,
                Input::Closed(1) => break,
                _ => {}
            }
        }
        shared.finish(hub, false);
        assert!(stopped, "workspace.stopped must precede Closed on overflow");
        assert!(revoked_at_ingress, "stop must fence sends before dispatch");
    });
}

#[test]
fn stop_status_overflow_revokes_only_the_stopped_occurrence() {
    block_bounded("stop_status_overflow", async {
        for (workspace, reason, should_revoke) in [
            ("ws", None, false),
            ("ws", Some("workspace error"), false),
            ("other", Some("workspace stopped"), false),
            ("ws", Some("workspace stopped"), true),
        ] {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
            backend.workspace = "ws".into();
            backend.session = "ses".into();
            let hub = backend.client.sse_hub();
            let (shared, fast) = open_test_stream(&backend);
            let state = Arc::new(State::observing_preferences(bounded(1).0, Arc::new(|| {})));
            let (out, inbox) = bounded(1);
            start(backend.clone(), 1, out, state.clone());
            assert!(matches!(inbox.recv().await.unwrap(), Input::Opened(1)));
            let send = |frame: &str| {
                shared.broadcast_frame(hub, "message".into(), frame.into());
                assert!(matches!(fast.pop(), Some(HubItem::Frame(_))));
            };
            for _ in 0..MAX_SUBSCRIBER_FRAMES {
                send(r#"{"type":"memory.changed"}"#);
            }
            assert!(!state.is_stream_closed());
            let mut status = json!({
                "type":"instance.eventStatus", "instanceId":workspace,
                "status":"disconnected", "generation":1
            });
            if let Some(reason) = reason {
                status["reason"] = json!(reason);
            }
            send(&status.to_string());
            let revoked = state.placement_closed();
            assert_eq!(state.workspace_stopped(), should_revoke, "{status}");
            if workspace == "ws" {
                assert!(state.is_stream_closed());
            }
            if should_revoke {
                send(r#"{"type":"workspace.stopped","workspaceId":"ws","reason":"deleted"}"#);
                while let Ok(input) = inbox.recv().await {
                    assert!(!matches!(
                        input,
                        Input::Workspace(_, WorkspaceEvent::Stopped { .. })
                    ));
                }
            }
            shared.finish(hub, false);
            assert_eq!(revoked, should_revoke, "{status}");
        }
    });
}

#[test]
fn stop_status_without_final_frame_closes_transport() {
    use crate::recovery::{ReadingLane, demand};
    use crate::transport::{Event, run_backend_reading};

    block_bounded("stop_status_without_final_frame", async {
        let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
        backend.workspace = "ws".into();
        backend.session = "ses".into();
        let hub = backend.client.sse_hub();
        let (shared, fast) = open_test_stream(&backend);
        let (out, events) = bounded(8);
        let (commands, input) = bounded(1);
        let (demand, observer) = demand::open();
        demand.publish(None);
        let task = tokio::spawn(run_backend_reading(
            backend.clone(),
            out,
            input,
            Arc::new(|| {}),
            ReadingLane {
                demand: observer,
                events: bounded(1).0,
                connection: Default::default(),
                on_session_deleted: None,
                revoked: Default::default(),
            },
        ));
        while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}
        for _ in 0..MAX_SUBSCRIBER_FRAMES {
            shared.broadcast_frame(hub, "message".into(), r#"{"type":"memory.changed"}"#.into());
            assert!(matches!(fast.pop(), Some(HubItem::Frame(_))));
        }
        shared.broadcast_frame(
            hub,
            "message".into(),
            r#"{"type":"instance.eventStatus","instanceId":"ws","status":"disconnected","reason":"workspace stopped","generation":1}"#.into(),
        );
        assert!(matches!(events.recv().await.unwrap(), Event::Failed(_)));
        task.await.unwrap().unwrap();
        assert!(commands.is_closed());
        shared.finish(hub, false);
    });
}

#[test]
fn queued_workspace_stopped_survives_overflow() {
    block_bounded("queued_workspace_stopped_survives_overflow", async {
        let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
        backend.workspace = "ws".into();
        backend.session = "ses".into();
        let hub = backend.client.sse_hub();
        let (shared, fast) = open_test_stream(&backend);
        let subscribe = |workspace: &str| {
            let mut target = backend.clone();
            target.workspace = workspace.into();
            let state = Arc::new(State::observing_preferences(bounded(1).0, Arc::new(|| {})));
            let (out, inbox) = bounded(1);
            start(target, 1, out, state.clone());
            (state, inbox)
        };
        let (owner, inbox) = subscribe("ws");
        let (other, sibling) = subscribe("other");
        assert!(matches!(inbox.recv().await.unwrap(), Input::Opened(1)));
        assert!(matches!(sibling.recv().await.unwrap(), Input::Opened(1)));

        let send = |frame: &str| {
            shared.broadcast_frame(hub, "message".into(), frame.into());
            assert!(matches!(fast.pop(), Some(HubItem::Frame(_))));
        };
        // The sibling queue is full; the owner has one slot left for its stop.
        send(
            r#"{"type":"instance.event","instanceId":"other","event":{"type":"session.renamed"}}"#,
        );
        for _ in 1..MAX_SUBSCRIBER_FRAMES {
            send(r#"{"type":"memory.changed"}"#);
        }
        send(r#"{"type":"workspace.stopped","workspaceId":"ws","reason":"deleted"}"#);
        assert!(owner.placement_closed());
        assert!(!other.placement_closed());
        assert!(!owner.is_stream_closed());
        send(
            r#"{"type":"instance.event","instanceId":"ws","event":{"type":"session.deleted","data":{"sessionID":"ses"}}}"#,
        );
        assert!(owner.is_stream_closed());
        assert!(!other.is_stream_closed());
        assert!(matches!(
            inbox.recv().await.unwrap(),
            Input::Workspace(1, WorkspaceEvent::Stopped { workspace_id, deleted: true, .. })
                if workspace_id == "ws"
        ));
        assert!(matches!(inbox.recv().await.unwrap(), Input::Closed(1)));
        shared.finish(hub, false);
    });
}
