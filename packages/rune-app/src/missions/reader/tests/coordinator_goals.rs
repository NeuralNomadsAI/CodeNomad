use crate::{
    files::test_http::{Http, wait},
    missions::{detail::Snapshot, directory::Panel, task_rows::TaskRows},
    platform::reads::Reads,
};
use codenomad_client::{Wake, bounded, missions::MapHeader};
#[cfg(not(target_arch = "wasm32"))]
use rune::{Env, Runtime};
use serde_json::json;
use std::{collections::HashMap, rc::Rc, sync::Arc};

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn overview_always_renders_coordinator_goal_line() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.workspace = "ws_1".into();
        let attest = {
            let backend = backend.clone();
            tokio::spawn(async move { backend.attest_server().await })
        };
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "serverId": "fixture",
                    "apiContract": 1,
                    "capabilities": [codenomad_client::session_goal::CAPABILITY]
                }),
            )
            .await;
        attest.await.unwrap().unwrap();

        let (wake_tx, wake_rx) = bounded(16);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut panel = Panel::new(backend, Some("project".into()), Reads::default(), wake);

        let build_snapshot = |legacy_goal_false: bool| {
            let descriptor = json!({"characters":0,"digest":"0".repeat(43),"total":0,"array":true});
            let mut root = json!({
                "version": 1,
                "id": "msn_goal",
                "projectID": "project",
                "projectCanonical": "/fixture",
                "title": "Goal Mission",
                "excerpt": "Keep coordinating until complete",
                "template": "custom",
                "status": "active",
                "coordinatorSessionId": "ses_coord_goal",
                "revision": 1,
                "createdAt": 1,
                "updatedAt": 1,
                "historyTruncated": false,
                "bodies": {},
            });
            if legacy_goal_false {
                root["coordinatorGoal"] = json!(false);
            }
            let header: MapHeader = serde_json::from_value(json!({
                "root": root,
                "collections": {
                    "actors": descriptor,
                    "history": descriptor,
                    "reports": descriptor,
                },
                "tasks": {
                    "page": {
                        "order": "a".repeat(43),
                        "offset": 0,
                        "end": 0,
                        "total": 0,
                        "counts": {},
                        "reports": 0,
                    },
                    "pins": [],
                    "reportPins": [],
                    "version": "b".repeat(43),
                }
            }))
            .unwrap();
            Snapshot {
                header,
                tasks: Rc::new(TaskRows::new(vec![])),
                reports: HashMap::new(),
                end: 0,
                attention_end: 0,
            }
        };

        // 1. Even if a legacy header carries `coordinatorGoal: false`, overview still fetches
        // the coordinator session goal and renders SessionGoalLine.
        panel.detail.snapshot = Some(build_snapshot(true));
        panel.reader.open_overview("msn_goal".into());
        panel.reader.poll(
            &panel.backend,
            Some("project"),
            panel.detail.snapshot.as_ref(),
            &panel.reads,
            &panel.wake,
        );
        let mut rt = Runtime::new(
            panel,
            |p: &Panel, _| {
                crate::strings::with_locale("en", || {
                    super::super::view::view(p, |p: &mut Panel| Some(p), |_, _| {})
                })
            },
            (720.0, 600.0),
            Env::new(true, 1.0),
        );
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("GET /api/workspaces/ws_1/sessions/ses_coord_goal/goal "),
            "expected coordinator session goal fetch, got: {}",
            req.header
        );
        req.reply(
            200,
            json!({
                "status": "goal",
                "goal": {
                    "id": "goal_coord_1",
                    "objective": "Finish all mission tasks cleanly",
                    "status": "active",
                    "rounds": 2,
                    "maxRounds": 20,
                    "updatedAt": 1700000000000.0
                }
            }),
        )
        .await;
        wait(wake_rx.recv()).await.unwrap();
        let mut polled = false;
        rt.update(|p, _| {
            polled = p.reader.poll(
                &p.backend,
                Some("project"),
                p.detail.snapshot.as_ref(),
                &p.reads,
                &p.wake,
            );
        });
        assert!(polled);
        rt.frame(0.02);

        assert!(
            rt.find("mission-reader-goal-line").is_some(),
            "goal line must always render in overview"
        );
        let a11y = rt.accessibility_json().to_string();
        assert!(a11y.contains("Finish all mission tasks cleanly"));
        assert!(a11y.contains("Round 2 of 20"));

        // 2. Snapshot without coordinatorGoal keeps rendering the goal line and updates live on SessionGoalChanged.
        rt.update(|p, _| {
            p.detail.snapshot = Some(build_snapshot(false));
            p.on_goal_changed(
                "ws_1",
                "ses_coord_goal",
                &codenomad_client::session_goal::Snapshot::Goal(Some(
                    codenomad_client::session_goal::Goal {
                        id: "goal_coord_1".into(),
                        objective: "Finish all mission tasks cleanly".into(),
                        reason: Some("Paused by user".into()),
                        status: codenomad_client::session_goal::GoalStatus::Paused,
                        rounds: 3.0,
                        max_rounds: 20.0,
                        updated_at: 1700000001000.0,
                    },
                )),
            );
        });
        rt.frame(0.02);
        let a11y = rt.accessibility_json().to_string();
        assert!(a11y.contains("Paused"));
        assert!(a11y.contains("Round 3 of 20"));
    });
}

#[test]
fn coordinator_goal_commands_omit_unrelated_chat_session_directory_and_surface_errors_and_401() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.workspace = "ws_1".into();
        backend.session = "ses_other_chat".into();
        backend.session_directory = Some("/other-worktree".into());
        let attest = {
            let backend = backend.clone();
            tokio::spawn(async move { backend.attest_server().await })
        };
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "serverId": "fixture",
                    "apiContract": 1,
                    "capabilities": [codenomad_client::session_goal::CAPABILITY]
                }),
            )
            .await;
        attest.await.unwrap().unwrap();

        let (wake_tx, wake_rx) = bounded(16);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut panel = Panel::new(backend, Some("project".into()), Reads::default(), wake);
        let descriptor = json!({"characters":0,"digest":"0".repeat(43),"total":0,"array":true});
        let header: MapHeader = serde_json::from_value(json!({
            "root": {
                "version": 1,
                "id": "msn_goal",
                "projectID": "project",
                "projectCanonical": "/fixture",
                "title": "Goal Mission",
                "excerpt": "Keep coordinating",
                "template": "custom",
                "status": "active",
                "coordinatorSessionId": "ses_coord_goal",
                "revision": 1,
                "createdAt": 1,
                "updatedAt": 1,
                "historyTruncated": false,
                "bodies": {},
            },
            "collections": {
                "actors": descriptor,
                "history": descriptor,
                "reports": descriptor,
            },
            "tasks": {
                "page": {
                    "order": "a".repeat(43),
                    "offset": 0,
                    "end": 0,
                    "total": 0,
                    "counts": {},
                    "reports": 0,
                },
                "pins": [],
                "reportPins": [],
                "version": "b".repeat(43),
            }
        }))
        .unwrap();
        panel.detail.snapshot = Some(Snapshot {
            header,
            tasks: Rc::new(TaskRows::new(vec![])),
            reports: HashMap::new(),
            end: 0,
            attention_end: 0,
        });
        panel.reader.open_overview("msn_goal".into());
        panel.reader.poll(
            &panel.backend,
            Some("project"),
            panel.detail.snapshot.as_ref(),
            &panel.reads,
            &panel.wake,
        );
        let goal_reply = json!({
            "status": "goal",
            "goal": {
                "id": "goal_coord_1",
                "objective": "Ship parity",
                "status": "active",
                "rounds": 1,
                "maxRounds": 10,
                "updatedAt": 1700000000000.0
            }
        });
        http.accept().await.reply(200, goal_reply.clone()).await;
        wait(wake_rx.recv()).await.unwrap();
        assert!(panel.reader.poll(
            &panel.backend,
            Some("project"),
            panel.detail.snapshot.as_ref(),
            &panel.reads,
            &panel.wake,
        ));

        // 1. Pause command omits active chat's unrelated session_directory and surfaces 400 error.
        panel.reader.coordinator_goal.run(
            &panel.backend,
            &panel.wake,
            "goal_coord_1",
            codenomad_client::session_goal::Action::Pause,
        );
        let pause_req = http.accept().await;
        assert!(
            pause_req
                .header
                .starts_with("POST /workspaces/ws_1/instance/api/session/ses_coord_goal/command "),
            "expected coordinator command POST without ?directory=, got: {}",
            pause_req.header
        );
        assert!(
            !pause_req.header.contains("directory=")
                && !pause_req
                    .header
                    .to_ascii_lowercase()
                    .contains("x-codenomad-session-directory"),
            "coordinator /goal command must omit unrelated chat session_directory, got:\n{}",
            pause_req.header
        );
        pause_req
            .reply(400, json!({"error": {"message": "Goal refused"}}))
            .await;
        wait(wake_rx.recv()).await.unwrap();
        assert!(panel.reader.poll(
            &panel.backend,
            Some("project"),
            panel.detail.snapshot.as_ref(),
            &panel.reads,
            &panel.wake,
        ));
        let errors = panel.take_goal_errors();
        assert_eq!(errors.len(), 1, "failing /goal command must queue an error");
        assert_eq!(errors[0].1, "Goal refused");
        assert!(panel.take_reader_auth_expired().is_none());

        // Drain the follow-up GET /goal refresh after command settlement.
        http.accept().await.reply(200, goal_reply).await;
        wait(wake_rx.recv()).await.unwrap();
        assert!(panel.reader.poll(
            &panel.backend,
            Some("project"),
            panel.detail.snapshot.as_ref(),
            &panel.reads,
            &panel.wake,
        ));

        // 2. 401 Unauthorized on Clear surfaces through take_reader_auth_expired().
        panel.reader.coordinator_goal.run(
            &panel.backend,
            &panel.wake,
            "goal_coord_1",
            codenomad_client::session_goal::Action::Clear,
        );
        let clear_req = http.accept().await;
        assert!(
            !clear_req.header.contains("directory=")
                && !clear_req
                    .header
                    .to_ascii_lowercase()
                    .contains("x-codenomad-session-directory"),
            "Clear command must also omit unrelated chat session_directory"
        );
        clear_req.reply(401, json!({"error": "Unauthorized"})).await;
        wait(wake_rx.recv()).await.unwrap();
        assert!(panel.reader.poll(
            &panel.backend,
            Some("project"),
            panel.detail.snapshot.as_ref(),
            &panel.reads,
            &panel.wake,
        ));
        assert!(
            panel.take_reader_auth_expired().is_some(),
            "401 on coordinator /goal command must surface auth_expired"
        );
        assert!(panel.take_goal_errors().is_empty());
    });
}

#[test]
fn coordinator_goal_recovers_after_suspend_unavailable_and_cancels_read_on_rebind() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.workspace = "ws_1".into();
        let attest = {
            let backend = backend.clone();
            tokio::spawn(async move { backend.attest_server().await })
        };
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "serverId": "fixture",
                    "apiContract": 1,
                    "capabilities": [codenomad_client::session_goal::CAPABILITY]
                }),
            )
            .await;
        attest.await.unwrap().unwrap();

        let (wake_tx, wake_rx) = bounded(16);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut panel = Panel::new(
            backend.clone(),
            Some("project".into()),
            Reads::default(),
            wake,
        );
        let descriptor = json!({"characters":0,"digest":"0".repeat(43),"total":0,"array":true});
        let header: MapHeader = serde_json::from_value(json!({
            "root": {
                "version": 1,
                "id": "msn_goal",
                "projectID": "project",
                "projectCanonical": "/fixture",
                "title": "Goal Mission",
                "excerpt": "Keep coordinating",
                "template": "custom",
                "status": "active",
                "coordinatorSessionId": "ses_coord_goal",
                "revision": 1,
                "createdAt": 1,
                "updatedAt": 1,
                "historyTruncated": false,
                "bodies": {},
            },
            "collections": {
                "actors": descriptor,
                "history": descriptor,
                "reports": descriptor,
            },
            "tasks": {
                "page": {
                    "order": "a".repeat(43),
                    "offset": 0,
                    "end": 0,
                    "total": 0,
                    "counts": {},
                    "reports": 0,
                },
                "pins": [],
                "reportPins": [],
                "version": "b".repeat(43),
            }
        }))
        .unwrap();
        panel.detail.snapshot = Some(Snapshot {
            header,
            tasks: Rc::new(TaskRows::new(vec![])),
            reports: HashMap::new(),
            end: 0,
            attention_end: 0,
        });
        panel.reader.open_overview("msn_goal".into());
        panel.reader.poll(
            &panel.backend,
            Some("project"),
            panel.detail.snapshot.as_ref(),
            &panel.reads,
            &panel.wake,
        );
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "status": "goal",
                    "goal": {
                        "id": "goal_coord_1",
                        "objective": "Ship parity",
                        "status": "active",
                        "rounds": 1,
                        "maxRounds": 10,
                        "updatedAt": 1700000000000.0
                    }
                }),
            )
            .await;
        wait(wake_rx.recv()).await.unwrap();
        panel.reader.poll(
            &panel.backend,
            Some("project"),
            panel.detail.snapshot.as_ref(),
            &panel.reads,
            &panel.wake,
        );
        assert!(!panel.reader.coordinator_goal.disabled());

        // 1. Tab-switch suspend + transient 503 Unavailable must clear stale instead of wedging disabled.
        panel.reader.suspend();
        assert!(panel.reader.coordinator_goal.disabled());
        panel.reader.poll(
            &panel.backend,
            Some("project"),
            panel.detail.snapshot.as_ref(),
            &panel.reads,
            &panel.wake,
        );
        http.accept()
            .await
            .reply(503, json!({"error": "temporary"}))
            .await;
        wait(wake_rx.recv()).await.unwrap();
        panel.reader.poll(
            &panel.backend,
            Some("project"),
            panel.detail.snapshot.as_ref(),
            &panel.reads,
            &panel.wake,
        );
        assert!(
            !panel.reader.coordinator_goal.disabled(),
            "non-gap Unavailable after suspend must not leave goal controls permanently disabled"
        );

        // 2. Rebind cancels an in-flight read immediately so the replacement client fetches without waiting.
        panel.reader.invalidate();
        panel.reader.poll(
            &panel.backend,
            Some("project"),
            panel.detail.snapshot.as_ref(),
            &panel.reads,
            &panel.wake,
        );
        let stalled_req = http.accept().await;
        panel.rebind(backend);
        stalled_req.disconnected().await;
        panel.reader.poll(
            &panel.backend,
            Some("project"),
            panel.detail.snapshot.as_ref(),
            &panel.reads,
            &panel.wake,
        );
        let replacement_req = http.accept().await;
        assert!(
            replacement_req
                .header
                .starts_with("GET /api/workspaces/ws_1/sessions/ses_coord_goal/goal "),
            "rebind must immediately start replacement goal read, got: {}",
            replacement_req.header
        );
        replacement_req
            .reply(200, json!({"status": "goal", "goal": null}))
            .await;
    });
}
