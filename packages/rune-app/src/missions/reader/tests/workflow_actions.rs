use super::{
    header_with,
    node_view::{click_node, node_key, runtime},
};
use crate::{
    files::test_http::{Http, wait},
    missions::directory::Panel,
    platform::reads::Reads,
};
use codenomad_client::{Wake, bounded};
use rune::edit::TextEdit;
use serde_json::json;
use std::sync::Arc;

#[test]
fn workflow_drawer_edits_upcoming_step_and_locks_running_or_completed_tasks() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.workspace = "project".into();
        let (wake_tx, wake_rx) = bounded(64);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut panel = Panel::new(backend, Some("project".into()), Reads::default(), wake);

        let header: codenomad_client::missions::MapHeader = serde_json::from_value(json!({
            "root": {
                "id": "msn_1",
                "projectID": "project",
                "projectCanonical": "/fixture",
                "title": "Debug workflow",
                "excerpt": "Fix failure",
                "template": "debug",
                "status": "active",
                "coordinatorSessionId": "ses_fixture",
                "revision": 5,
                "bodies": {}
            }
        }))
        .unwrap();
        let ready = serde_json::from_value(json!({
            "id": "tsk_ready",
            "key": "ready",
            "title": "Diagnose bug",
            "role": "diagnostician",
            "status": "ready",
            "blockedBy": [],
            "order": 0,
            "createdAt": 1,
            "updatedAt": 1,
            "dependents": 1,
            "reportCount": 0,
            "outstandingExecution": false,
            "bodies": { "brief": { "characters": 13 } }
        }))
        .unwrap();
        let running = serde_json::from_value(json!({
            "id": "tsk_running",
            "key": "running",
            "title": "Apply fix",
            "role": "implementer",
            "status": "dispatching",
            "attemptID": "att_1",
            "blockedBy": ["ready"],
            "order": 1,
            "createdAt": 1,
            "updatedAt": 2,
            "dependents": 1,
            "reportCount": 0,
            "outstandingExecution": true,
            "bodies": { "brief": { "characters": 10 } }
        }))
        .unwrap();
        let done = serde_json::from_value(json!({
            "id": "tsk_done",
            "key": "done",
            "title": "Validate fix",
            "role": "validator",
            "status": "completed",
            "attemptID": "att_2",
            "blockedBy": ["running"],
            "order": 2,
            "createdAt": 1,
            "updatedAt": 3,
            "dependents": 0,
            "reportCount": 0,
            "outstandingExecution": false
        }))
        .unwrap();
        let snap = crate::missions::detail::Snapshot::new(codenomad_client::missions::MissionMap {
            header,
            tasks: vec![ready, running, done],
            reports: vec![],
            through: 1.0,
        });

        panel.detail.observe("msn_1", 5);
        panel.detail.snapshot = Some(snap);
        panel.selected = Some("msn_1".into());
        panel.reader.open_overview("msn_1".into());
        let mut rt = runtime(panel);
        rt.frame(0.0);

        click_node(&mut rt, "mission-reader-mode-1");
        rt.update(|p, tx| {
            crate::strings::with_locale("en", || {
                p.sync_workflow_now();
                p.reader.workflow.graph_mut().fit_graph(tx);
            });
        });
        crate::strings::with_locale("en", || {
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
        });

        click_node(&mut rt, &node_key("step:ready"));
        assert!(rt.find("workflow-drawer-edit-step").is_some());
        click_node(&mut rt, "workflow-drawer-edit-step");
        assert!(rt.find("workflow-step-editor").is_some());
        rt.update(|p, _| {
            crate::strings::with_locale("en", || {
                p.poll();
            });
        });
        let brief_req = wait(http.accept()).await;
        assert!(
            brief_req.header.contains("/missions/v3/msn_1/text?")
                && brief_req.header.contains("field=brief")
                && brief_req.header.contains("step=ready"),
            "unexpected brief request: {}",
            brief_req.header
        );
        brief_req
            .reply(200, json!({ "revision": 5, "content": "Initial brief" }))
            .await;
        wait(async {
            loop {
                rt.update(|p, _| {
                    crate::strings::with_locale("en", || {
                        p.poll();
                    });
                });
                rt.frame(0.0);
                if rt
                    .state
                    .reader
                    .workflow
                    .step_edit
                    .draft
                    .as_ref()
                    .is_some_and(|d| d.brief_loaded)
                {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;
        assert_eq!(
            rt.state
                .reader
                .workflow
                .step_edit
                .draft
                .as_ref()
                .unwrap()
                .brief
                .text,
            "Initial brief"
        );

        rt.update(|p, _| {
            let d = p.reader.workflow.step_edit.draft.as_mut().unwrap();
            d.title = TextEdit::new("Diagnose root cause");
            d.brief = TextEdit::new("Updated brief");
            d.role = "implementer".into();
        });
        rt.frame(0.0);

        click_node(&mut rt, "workflow-step-edit-save");
        let conflict_req = wait(async {
            loop {
                let req = http.accept().await;
                if req.header.starts_with("PATCH ") {
                    break req;
                }
                req.reply(404, json!({})).await;
            }
        })
        .await;
        assert!(
            conflict_req
                .header
                .starts_with("PATCH /api/workspaces/project/missions/v3/msn_1/steps/ready "),
            "unexpected patch header: {}",
            conflict_req.header
        );
        assert_eq!(
            conflict_req.body,
            json!({
                "expectedRevision": 5,
                "title": "Diagnose root cause",
                "brief": "Updated brief",
                "role": "implementer"
            })
        );
        conflict_req
            .reply(
                409,
                json!({ "error": "Step already started", "code": "step-not-editable" }),
            )
            .await;
        wait(async {
            loop {
                rt.update(|p, _| {
                    crate::strings::with_locale("en", || {
                        p.poll();
                    });
                });
                rt.frame(0.0);
                if rt
                    .state
                    .reader
                    .workflow
                    .step_edit
                    .draft
                    .as_ref()
                    .is_some_and(|d| !d.saving && d.error.is_some())
                {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;
        assert!(rt.find("workflow-step-edit-error").is_some());
        assert_eq!(
            rt.state
                .reader
                .workflow
                .step_edit
                .draft
                .as_ref()
                .unwrap()
                .brief
                .text,
            "Updated brief"
        );

        click_node(&mut rt, "workflow-step-edit-save");
        let save_req = wait(async {
            loop {
                let req = http.accept().await;
                if req.header.starts_with("PATCH ") {
                    break req;
                }
                req.reply(404, json!({})).await;
            }
        })
        .await;
        save_req.reply(200, json!({ "revision": 6 })).await;
        wait(async {
            loop {
                rt.update(|p, _| {
                    crate::strings::with_locale("en", || {
                        p.poll();
                    });
                });
                rt.frame(0.0);
                if rt.state.reader.workflow.step_edit.draft.is_none() {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;

        click_node(&mut rt, &node_key("step:running"));
        assert!(rt.find("workflow-drawer-edit-step").is_none());
        click_node(&mut rt, &node_key("step:done"));
        assert!(rt.find("workflow-drawer-edit-step").is_none());
    });
}

#[test]
fn workflow_drawer_sends_coordinator_instruction_without_leaking_chat_directory() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.workspace = "project".into();
        backend.session = "ses_unrelated".into();
        backend.session_directory = Some("/other/worktree".into());
        let (wake_tx, wake_rx) = bounded(64);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut panel = Panel::new(backend, Some("project".into()), Reads::default(), wake);

        let done = serde_json::from_value(json!({
            "id": "tsk_done",
            "key": "done",
            "title": "Done task",
            "role": "specialist",
            "status": "completed",
            "blockedBy": [],
            "order": 0,
            "createdAt": 1,
            "updatedAt": 1,
            "dependents": 0,
            "reportCount": 0,
            "outstandingExecution": false
        }))
        .unwrap();
        panel.detail.observe("msn_1", 5);
        panel.detail.snapshot = Some(header_with("msn_1", 5, json!({}), vec![done]));
        panel.selected = Some("msn_1".into());
        panel.reader.open_overview("msn_1".into());
        let mut rt = runtime(panel);
        rt.frame(0.0);

        click_node(&mut rt, "mission-reader-mode-1");
        rt.update(|p, tx| {
            crate::strings::with_locale("en", || {
                p.sync_workflow_now();
                p.reader.workflow.graph_mut().fit_graph(tx);
            });
        });
        crate::strings::with_locale("en", || {
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
        });

        click_node(&mut rt, &node_key("root"));
        rt.update(|p, _| {
            p.reader.workflow.ask.input = TextEdit::new("Please add a smoke check");
        });
        rt.frame(0.0);

        click_node(&mut rt, "workflow-ask-send");
        let err_req = wait(http.accept()).await;
        assert!(
            err_req
                .header
                .starts_with("POST /workspaces/project/instance/api/session/ses_fixture/prompt "),
            "unexpected prompt header: {}",
            err_req.header
        );
        assert!(
            !err_req.header.contains("directory=")
                && !err_req
                    .header
                    .to_ascii_lowercase()
                    .contains("x-codenomad-session-directory"),
            "coordinator prompt leaked unrelated session_directory:\n{}",
            err_req.header
        );
        assert_eq!(err_req.body["delivery"], "queue");
        assert_eq!(err_req.body["text"], "Please add a smoke check");
        err_req.reply(500, json!({})).await;
        wait(async {
            loop {
                rt.update(|p, _| {
                    crate::strings::with_locale("en", || {
                        p.poll();
                    });
                });
                rt.frame(0.0);
                if !rt.state.reader.workflow.ask.sending {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;
        assert!(rt.state.reader.workflow.ask.error.is_some());
        assert_eq!(
            rt.state.reader.workflow.ask.input.text,
            "Please add a smoke check"
        );

        click_node(&mut rt, "workflow-ask-send");
        let auth_req = wait(http.accept()).await;
        auth_req.reply(401, json!({})).await;
        wait(async {
            loop {
                rt.update(|p, _| {
                    crate::strings::with_locale("en", || {
                        p.poll();
                    });
                });
                rt.frame(0.0);
                if !rt.state.reader.workflow.ask.sending {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;
        assert!(rt.state.take_reader_auth_expired().is_some());

        click_node(&mut rt, &node_key("step:done"));
        click_node(&mut rt, "workflow-ask-send");
        let ok_req = wait(http.accept()).await;
        assert_eq!(
            ok_req.body["text"],
            "[Task Done task (done)]\n\nPlease add a smoke check"
        );
        ok_req.reply(200, json!({ "id": "msg_ok" })).await;
        wait(async {
            loop {
                rt.update(|p, _| {
                    crate::strings::with_locale("en", || {
                        p.poll();
                    });
                });
                rt.frame(0.0);
                if rt.state.reader.workflow.ask.notice.is_some() {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;
        assert!(rt.state.reader.workflow.ask.input.text.is_empty());
    });
}

#[test]
fn workflow_header_copies_mermaid_matching_active_loop_mode() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.workspace = "project".into();
        let (wake_tx, _) = bounded(16);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut panel = Panel::new(backend, Some("project".into()), Reads::default(), wake);

        let r1 = serde_json::from_value(json!({
            "id": "tsk_r1",
            "key": "r1",
            "title": "Review round 1",
            "role": "reviewer",
            "status": "completed",
            "stage": "review",
            "round": 1,
            "blockedBy": [],
            "order": 0,
            "createdAt": 1,
            "updatedAt": 1,
            "dependents": 1,
            "reportCount": 0,
            "outstandingExecution": false
        }))
        .unwrap();
        let r2 = serde_json::from_value(json!({
            "id": "tsk_r2",
            "key": "r2",
            "title": "Review round 2",
            "role": "reviewer",
            "status": "ready",
            "stage": "review",
            "round": 2,
            "blockedBy": ["r1"],
            "order": 1,
            "createdAt": 1,
            "updatedAt": 2,
            "dependents": 0,
            "reportCount": 0,
            "outstandingExecution": false
        }))
        .unwrap();
        panel.detail.observe("msn_1", 5);
        panel.detail.snapshot = Some(header_with("msn_1", 5, json!({}), vec![r1, r2]));
        panel.selected = Some("msn_1".into());
        panel.reader.open_overview("msn_1".into());

        let mut rt = runtime(panel);
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        rt.frame(0.0);

        click_node(&mut rt, "mission-reader-mode-1");
        rt.update(|p, tx| {
            crate::strings::with_locale("en", || {
                p.sync_workflow_now();
                p.reader.workflow.graph_mut().fit_graph(tx);
            });
        });
        crate::strings::with_locale("en", || {
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
        });

        click_node(&mut rt, "workflow-export-mermaid");
        assert!(rt.find("workflow-export-notice").is_some());
        let collapsed = clipboard.text().map(|s| s.to_string()).unwrap_or_default();
        assert!(
            collapsed.starts_with("flowchart TD\n"),
            "unexpected collapsed Mermaid:\n{collapsed}"
        );
        assert!(collapsed.contains("#1 Review round 1"));

        click_node(&mut rt, "mission-workflow-loop-mode-1");
        rt.update(|p, tx| {
            crate::strings::with_locale("en", || {
                p.sync_workflow_now();
                p.reader.workflow.graph_mut().fit_graph(tx);
            });
        });
        crate::strings::with_locale("en", || {
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
        });
        click_node(&mut rt, "workflow-export-mermaid");
        let expanded = clipboard.text().map(|s| s.to_string()).unwrap_or_default();
        assert!(expanded.starts_with("flowchart TD\n"));
        assert_ne!(collapsed, expanded);
        assert!(expanded.contains("Review round 2"));
    });
}

#[test]
fn waiting_input_status_differs_from_paused_and_drawer_dispatches_answer_resume_rerun_and_start() {
    crate::platform::block_on(async {
        use codenomad_client::missions::{
            MissionQuestion, RequestIdentity, RunState, Status, Summary,
        };
        use rune_theme_codenomad::missions::StatusTone;

        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.workspace = "project".into();
        let (wake_tx, wake_rx) = bounded(64);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut panel = Panel::new(backend, Some("project".into()), Reads::default(), wake);
        let paused_row = Summary {
            id: "msn_p".into(),
            parent_id: None,
            title: Some("Paused".into()),
            objective: "Pause".into(),
            status: Status::Active,
            run_state: Some(RunState::Paused),
            coordinator_session_id: "ses_p".into(),
            updated_at: 1.0,
            revision: 3,
            finish_sequence: None,
            task_count: Some(1),
            waiting_input: false,
        };
        let mut waiting_row = paused_row.clone();
        waiting_row.id = "msn_w".into();
        waiting_row.waiting_input = true;
        panel.summaries = vec![paused_row, waiting_row];
        crate::strings::with_locale("en", || {
            let (paused_label, paused_tone) = crate::missions::view::mission_status_and_tone(
                &panel,
                "msn_p",
                Status::Active,
                Some(RunState::Paused),
            );
            let (wait_label, wait_tone) = crate::missions::view::mission_status_and_tone(
                &panel,
                "msn_w",
                Status::Active,
                Some(RunState::Paused),
            );
            assert_eq!(paused_tone, StatusTone::Paused);
            assert_eq!(wait_tone, StatusTone::Blocked);
            assert_ne!(paused_label, wait_label);
        });

        let header: codenomad_client::missions::MapHeader = serde_json::from_value(json!({
            "root": {
                "id": "msn_1",
                "projectID": "project",
                "projectCanonical": "/fixture",
                "title": "Nightly check",
                "excerpt": "Run unattended",
                "template": "custom",
                "status": "active",
                "runState": "paused",
                "openPass": true,
                "unattended": true,
                "waitingInput": true,
                "coordinatorSessionId": "ses_fixture",
                "revision": 5,
                "bodies": {}
            }
        }))
        .unwrap();
        let make_done = || -> codenomad_client::missions::Task {
            serde_json::from_value(json!({
                "id": "tsk_done",
                "key": "done",
                "title": "Check build",
                "role": "specialist",
                "status": "completed",
                "blockedBy": [],
                "order": 0,
                "createdAt": 1,
                "updatedAt": 2,
                "dependents": 0,
                "reportCount": 0,
                "outstandingExecution": false
            }))
            .unwrap()
        };
        let done = make_done();
        let question = RequestIdentity {
            session_id: "ses_fixture".into(),
            id: "per_1".into(),
            form: false,
        };
        panel.detail.observe("msn_1", 5);
        panel.detail.snapshot = Some(crate::missions::detail::Snapshot::new(
            codenomad_client::missions::MissionMap {
                header,
                tasks: vec![done],
                reports: vec![],
                through: 2.0,
            },
        ));
        panel.selected = Some("msn_1".into());
        panel.reader.open_overview("msn_1".into());
        let answered = Arc::new(std::sync::Mutex::new(Vec::<RequestIdentity>::new()));
        let answered_cb = answered.clone();
        let mut rt = rune::Runtime::new(
            super::TestState::new(panel),
            move |s, _| {
                let answered_inner = answered_cb.clone();
                crate::strings::with_locale("en", || {
                    crate::missions::reader_view_with_open(
                        &s.panel,
                        super::TestState::owner,
                        |s: &mut super::TestState, _| s.panel.reader.workflow_graph_mut(),
                        [1100.0, 720.0],
                        None,
                        Some(std::rc::Rc::new(move |_, req, _| {
                            answered_inner.lock().unwrap().push(req);
                        })),
                        |s: &mut super::TestState, _| {
                            s.panel.close_reader();
                        },
                    )
                })
            },
            (1100.0, 720.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        click_node(&mut rt, "mission-reader-mode-1");
        rt.update(|p, tx| {
            crate::strings::with_locale("en", || {
                p.sync_workflow_now();
                p.reader.workflow.graph_mut().fit_graph(tx);
            });
        });
        crate::strings::with_locale("en", || {
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
        });

        // No pending question yet: Answer button stays absent on Root.
        click_node(&mut rt, &node_key("root"));
        assert!(rt.find("workflow-drawer-answer-mission").is_none());
        assert!(rt.find("workflow-ask-control").is_some());
        assert!(rt.find("workflow-ask-send").is_some());

        // Pending question present: Answer button appears and forwards RequestIdentity.
        rt.update(|p, _| {
            p.fixture_native_questions(
                "msn_1",
                5,
                vec![MissionQuestion {
                    request: question.clone(),
                    coordinator_child: "ses_fixture".into(),
                }],
            );
        });
        rt.frame(0.0);
        assert!(rt.find("workflow-drawer-answer-mission").is_some());
        click_node(&mut rt, "workflow-drawer-answer-mission");
        assert_eq!(*answered.lock().unwrap(), vec![question]);

        // Unblock & resume dispatches POST .../control with action=resume and message.
        rt.update(|p, _| {
            p.reader.workflow.ask.input = TextEdit::new("Approved option B");
        });
        rt.frame(0.0);
        click_node(&mut rt, "workflow-ask-control");
        let resume_req = wait(http.accept()).await;
        assert!(
            resume_req
                .header
                .starts_with("POST /api/workspaces/project/missions/v3/msn_1/control "),
            "unexpected control header: {}",
            resume_req.header
        );
        assert_eq!(resume_req.body["action"], "resume");
        assert_eq!(resume_req.body["expectedRevision"], 5);
        assert_eq!(resume_req.body["message"], "Approved option B");
        resume_req
            .reply(200, json!({ "mission": { "id": "msn_1", "revision": 6 } }))
            .await;
        wait(async {
            loop {
                rt.update(|p, _| {
                    crate::strings::with_locale("en", || {
                        p.poll();
                    });
                });
                rt.frame(0.0);
                if p_ask_notice(&rt) == Some("missions.workflow.ask.resumed") {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;

        // Completed task allows one-click rerun with an empty textarea.
        click_node(&mut rt, &node_key("step:done"));
        assert!(rt.state.reader.workflow.ask.input.text.is_empty());
        click_node(&mut rt, "workflow-ask-control");
        let rerun_req = wait(http.accept()).await;
        assert_eq!(rerun_req.body["action"], "resume");
        assert_eq!(rerun_req.body["message"], "Rerun step Check build (done).");
        rerun_req
            .reply(200, json!({ "mission": { "id": "msn_1", "revision": 7 } }))
            .await;
        wait(async {
            loop {
                rt.update(|p, _| {
                    crate::strings::with_locale("en", || {
                        p.poll();
                    });
                });
                rt.frame(0.0);
                if !rt.state.reader.workflow.ask.sending {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;

        // Mission without an open pass renders Start control without a separate Send button.
        let closed_header: codenomad_client::missions::MapHeader = serde_json::from_value(json!({
            "root": {
                "id": "msn_1",
                "projectID": "project",
                "projectCanonical": "/fixture",
                "title": "Nightly check",
                "excerpt": "Run unattended",
                "template": "custom",
                "status": "completed",
                "openPass": false,
                "coordinatorSessionId": "ses_fixture",
                "revision": 7,
                "bodies": {}
            }
        }))
        .unwrap();
        rt.update(|p, _| {
            p.detail.snapshot = Some(crate::missions::detail::Snapshot::new(
                codenomad_client::missions::MissionMap {
                    header: closed_header,
                    tasks: vec![make_done()],
                    reports: vec![],
                    through: 3.0,
                },
            ));
            p.sync_workflow_now();
        });
        rt.frame(0.0);
        assert!(rt.find("workflow-ask-control").is_some());
        assert!(rt.find("workflow-ask-send").is_none());
    });
}

fn p_ask_notice(rt: &rune::Runtime<super::TestState>) -> Option<&'static str> {
    rt.state.reader.workflow.ask.notice
}
