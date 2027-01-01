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
                if rt.state.reader.workflow.ask.sent_notice {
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
