#[cfg(not(target_arch = "wasm32"))]
use super::PreferencesWatch;
use super::mission_notices::{MAX_MISSION_NOTICES, push_mission_notice};
#[cfg(not(target_arch = "wasm32"))]
use crate::backend::Backend;
#[cfg(not(target_arch = "wasm32"))]
use std::{sync::Arc, time::Duration};

#[test]
fn mission_activity_burst_collapses_without_signalling_reconnect() {
    use crate::transport::WorkspaceEvent::{MissionActivityChanged, MissionChanged};

    let mut batch = Vec::new();
    assert_eq!(
        push_mission_notice(
            &mut batch,
            MissionChanged {
                workspace_id: "ws_1".into(),
                mission_id: "m-2".into(),
                revision: 3,
            }
        ),
        (true, false)
    );
    assert_eq!(
        push_mission_notice(
            &mut batch,
            MissionChanged {
                workspace_id: "ws_1".into(),
                mission_id: "m-2".into(),
                revision: 5,
            }
        ),
        (true, false)
    );
    assert_eq!(
        push_mission_notice(
            &mut batch,
            MissionChanged {
                workspace_id: "ws_1".into(),
                mission_id: "m-2".into(),
                revision: 4,
            }
        ),
        (false, false)
    );
    assert_eq!(
        batch,
        vec![MissionChanged {
            workspace_id: "ws_1".into(),
            mission_id: "m-2".into(),
            revision: 5,
        }]
    );

    for i in 0..160 {
        let (_, overflow) = push_mission_notice(
            &mut batch,
            MissionActivityChanged {
                workspace_id: "ws_1".into(),
                session_id: Some(format!("ses_{i}")),
                settled_request: None,
            },
        );
        assert!(
            !overflow,
            "MissionActivityChanged burst must never escalate to reconnect (i={i})"
        );
    }
    assert_eq!(
        batch,
        vec![
            MissionChanged {
                workspace_id: "ws_1".into(),
                mission_id: "m-2".into(),
                revision: 5,
            },
            MissionActivityChanged {
                workspace_id: "ws_1".into(),
                session_id: None,
                settled_request: None,
            },
        ]
    );
    assert_eq!(
        push_mission_notice(
            &mut batch,
            MissionActivityChanged {
                workspace_id: "ws_1".into(),
                session_id: Some("ses_later".into()),
                settled_request: None,
            }
        ),
        (false, false)
    );
}

#[test]
fn mission_notice_batch_preserves_settled_requests_and_never_exceeds_cap() {
    use crate::missions::RequestIdentity;
    use crate::transport::WorkspaceEvent::{MissionActivityChanged, MissionChanged};

    let settled = |i: usize| MissionActivityChanged {
        workspace_id: "ws_1".into(),
        session_id: Some(format!("ses_w_{i}")),
        settled_request: Some(RequestIdentity {
            session_id: format!("ses_w_{i}"),
            id: format!("req_{i}"),
            form: true,
        }),
    };

    // 1. Mixed batch with unsettled activity + settled requests: collapsing keeps settled
    //    requests intact and never overflows while slots remain.
    let mut mixed = Vec::new();
    mixed.push(settled(0));
    for i in 0..(MAX_MISSION_NOTICES - 1) {
        assert_eq!(
            push_mission_notice(
                &mut mixed,
                MissionActivityChanged {
                    workspace_id: "ws_1".into(),
                    session_id: Some(format!("ses_u_{i}")),
                    settled_request: None,
                }
            ),
            (true, false)
        );
    }
    assert_eq!(mixed.len(), MAX_MISSION_NOTICES);
    assert_eq!(push_mission_notice(&mut mixed, settled(1)), (true, false));
    assert!(mixed.len() <= MAX_MISSION_NOTICES);
    assert!(mixed.contains(&settled(0)));
    assert!(mixed.contains(&settled(1)));
    assert!(mixed.contains(&MissionActivityChanged {
        workspace_id: "ws_1".into(),
        session_id: None,
        settled_request: None,
    }));

    // 2. Saturated with 128 distinct settled_requests: incoming activity or settled_request
    //    cannot silently drop settled_requests — it escalates to overflow and stays <= cap.
    let mut full_settled = Vec::new();
    for i in 0..MAX_MISSION_NOTICES {
        assert_eq!(
            push_mission_notice(&mut full_settled, settled(i)),
            (true, false)
        );
    }
    assert_eq!(full_settled.len(), MAX_MISSION_NOTICES);
    assert_eq!(
        push_mission_notice(&mut full_settled, settled(MAX_MISSION_NOTICES)),
        (true, true)
    );
    assert_eq!(full_settled, vec![settled(MAX_MISSION_NOTICES)]);

    // 3. Saturated with 128 distinct MissionChanged notices: incoming unsettled activity must
    //    not exceed MAX_MISSION_NOTICES; it escalates to overflow with the collapsed notice.
    let mut full_changes = Vec::new();
    for i in 0..MAX_MISSION_NOTICES {
        assert_eq!(
            push_mission_notice(
                &mut full_changes,
                MissionChanged {
                    workspace_id: "ws_1".into(),
                    mission_id: format!("m-{i}"),
                    revision: 1,
                }
            ),
            (true, false)
        );
    }
    assert_eq!(full_changes.len(), MAX_MISSION_NOTICES);
    assert_eq!(
        push_mission_notice(
            &mut full_changes,
            MissionActivityChanged {
                workspace_id: "ws_1".into(),
                session_id: Some("ses_extra".into()),
                settled_request: None,
            }
        ),
        (true, true)
    );
    assert!(full_changes.len() <= MAX_MISSION_NOTICES);
    assert_eq!(
        full_changes,
        vec![MissionActivityChanged {
            workspace_id: "ws_1".into(),
            session_id: None,
            settled_request: None,
        }]
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn preferences_watch_mission_activity_burst_does_not_raise_reconnected() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = format!("http://{}/", listener.local_addr().unwrap());
            let (send_burst_tx, send_burst_rx) = crate::bounded::<()>(1);
            let (release_tx, release_rx) = crate::bounded::<()>(1);
            let (woke_tx, woke_rx) = crate::bounded::<()>(256);

            let server = tokio::spawn(async move {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let _ = sock
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                        .await;
                    let _ = sock.flush().await;
                    if send_burst_rx.recv().await.is_ok() {
                        let mut burst = String::new();
                        for i in 0..140 {
                            burst.push_str(&format!(
                                "data: {{\"type\":\"instance.event\",\"instanceId\":\"ws_1\",\"event\":{{\"type\":\"session.execution.started\",\"data\":{{\"sessionID\":\"ses_{i}\"}}}}}}\n\n"
                            ));
                        }
                        let _ = sock.write_all(burst.as_bytes()).await;
                        let _ = sock.flush().await;
                    }
                    let _ = release_rx.recv().await;
                }
            });

            let backend = Backend::unauthenticated(&addr).unwrap();
            let wake_out = woke_tx.clone();
            let (watch, task) = PreferencesWatch::task(
                backend,
                Some("ws_1"),
                Arc::new(move || {
                    let _ = wake_out.try_send(());
                }),
            );
            let runner = tokio::spawn(task);

            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            while tokio::time::Instant::now() < deadline && !watch.is_connected() {
                let _ = tokio::time::timeout(Duration::from_millis(50), woke_rx.recv()).await;
            }
            assert!(watch.is_connected());
            let (initial_reconnect, _) = watch.take_missions();
            assert!(!initial_reconnect);

            while woke_rx.try_recv().is_ok() {}
            let _ = send_burst_tx.try_send(());
            let mut wakes = 0usize;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            while wakes < 129 && tokio::time::Instant::now() < deadline {
                if tokio::time::timeout(Duration::from_millis(200), woke_rx.recv())
                    .await
                    .is_ok_and(|res| res.is_ok())
                {
                    wakes += 1;
                }
            }
            assert_eq!(
                wakes, 129,
                "expected 129 wakes (128 distinct activity notices + 1 collapse)"
            );
            let (reconnected, events) = watch.take_missions();
            assert!(
                !reconnected,
                "MissionActivityChanged burst must not raise reconnected"
            );
            assert_eq!(
                events,
                vec![crate::transport::WorkspaceEvent::MissionActivityChanged {
                    workspace_id: "ws_1".into(),
                    session_id: None,
                    settled_request: None,
                }]
            );

            let _ = release_tx.try_send(());
            let closed = watch.stop();
            let _ = tokio::time::timeout(Duration::from_secs(2), closed.recv()).await;
            runner.abort();
            server.abort();
        });
}
