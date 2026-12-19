use serde_json::json;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn stop_bypasses_blocked_catalogue_read_on_its_own_lane() {
    use crate::files::test_http::{Http, wait};
    use std::sync::Arc;
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = super::super::bounded::<()>(16);
        let wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut ui = super::super::Ui::new(super::super::start(http.backend.clone(), wake));
        ui.online = true;

        // Initial refresh(true) reads session + pending concurrently; once polled, catalog starts on its own lane.
        let (mut got_session, mut got_perm, mut got_form, mut got_global) =
            (false, false, false, false);
        while !got_session || !got_perm || !got_form || !got_global {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
            {
                got_session = true;
                req.reply(
                    200,
                    json!({"data":{"id":"session","location":{"directory":"/private"},"time":{"busy":2,"idle":1}}}),
                )
                .await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
            {
                got_perm = true;
                req.reply(200, json!({"data":[]})).await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
            {
                got_form = true;
                req.reply(200, json!({"data":[]})).await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/worktrees ")
            {
                req.reply(200, json!({"worktrees": [{"directory": "/private"}]}))
                    .await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/pending-requests?")
            {
                got_global = true;
                req.reply(200, json!({"supported": true, "directories": []}))
                    .await;
            } else {
                panic!("unexpected initial request: {}", req.header);
            }
        }
        while !ui.known
            || !ui.pending_known
            || ui.reading
            || ui.permissions_lane.reading
            || ui.session_forms_reading
            || ui.forms_lane.reading
        {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        let held_model = http.accept().await;
        assert!(
            held_model
                .header
                .starts_with("GET /workspaces/owned/instance/api/model?"),
            "{}",
            held_model.header
        );

        // Trigger stop while GET /api/model is still held open without a response.
        ui.stop();
        assert!(ui.stopping);
        let interrupt = http.accept().await;
        assert!(
            interrupt
                .header
                .starts_with("POST /workspaces/owned/instance/api/session/session/interrupt "),
            "{}",
            interrupt.header
        );
        assert_eq!(interrupt.body, json!({"resume": true}));
        interrupt
            .reply(200, json!({"data":{"interrupted": true}}))
            .await;

        // Result::Stop must clear `stopping` and refresh session/pending even while GET /api/model remains blocked.
        while ui.stopping {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(!ui.stopping);
        assert!(!ui.error);

        let (mut got_session, mut got_perm, mut got_form, mut got_global) =
            (false, false, false, false);
        while !got_session || !got_perm || !got_form || !got_global {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
            {
                got_session = true;
                req.reply(
                    200,
                    json!({"data":{"id":"session","location":{"directory":"/private"},"time":{"busy":2,"idle":3}}}),
                )
                .await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
            {
                got_perm = true;
                req.reply(200, json!({"data":[]})).await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
            {
                got_form = true;
                req.reply(200, json!({"data":[]})).await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/worktrees ")
            {
                req.reply(200, json!({"worktrees": [{"directory": "/private"}]}))
                    .await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/pending-requests?")
            {
                got_global = true;
                req.reply(200, json!({"supported": true, "directories": []}))
                    .await;
            } else {
                panic!("unexpected post-stop request: {}", req.header);
            }
        }
        while ui.running
            || ui.reading
            || ui.permissions_lane.reading
            || ui.session_forms_reading
            || ui.forms_lane.reading
        {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(!ui.running);
        assert!(ui.models.is_empty());

        // Now release GET /api/model and verify the catalogue populates and Ui becomes idle.
        held_model
            .reply(
                200,
                json!({"data":[{"id":"m","providerID":"p","name":"Model","enabled":true}]}),
            )
            .await;
        while !ui.idle() {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert_eq!(ui.models.len(), 1);
        assert!(!ui.error);
        assert!(!ui.running);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn permission_and_form_reply_bypass_blocked_catalogue_read() {
    use crate::files::test_http::{Http, wait};
    use std::sync::Arc;
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = super::super::bounded::<()>(16);
        let wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut ui = super::super::Ui::new(super::super::start(http.backend.clone(), wake));
        ui.online = true;

        let perm_body = json!({"data":[{"id":"perm_1","sessionID":"session","action":"bash","resources":["git status"]}]});
        let form_body = json!({"data":[{"id":"form_1","sessionID":"session","title":"Confirm","fields":[{"type":"string","key":"value"}]}]});

        let (mut got_session, mut got_perm, mut got_form, mut got_global) =
            (false, false, false, false);
        while !got_session || !got_perm || !got_form || !got_global {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
            {
                got_session = true;
                req.reply(
                    200,
                    json!({"data":{"id":"session","location":{"directory":"/private"},"time":{"busy":2,"idle":1}}}),
                )
                .await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
            {
                got_perm = true;
                req.reply(200, perm_body.clone()).await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
            {
                got_form = true;
                req.reply(200, form_body.clone()).await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/worktrees ")
            {
                req.reply(200, json!({"worktrees": [{"directory": "/private"}]}))
                    .await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/pending-requests?")
            {
                got_global = true;
                req.reply(200, json!({"supported": true, "directories": []}))
                    .await;
            } else {
                panic!("unexpected initial request: {}", req.header);
            }
        }
        while !ui.known
            || !ui.pending_known
            || ui.reading
            || ui.permissions_lane.reading
            || ui.session_forms_reading
            || ui.forms_lane.reading
        {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        let held_model = http.accept().await;
        assert!(
            held_model
                .header
                .starts_with("GET /workspaces/owned/instance/api/model?"),
            "{}",
            held_model.header
        );

        // Permissions and forms must be visible and unlocked while GET /api/model is still blocked.
        assert_eq!(ui.permissions.len(), 1);
        assert_eq!(ui.forms.len(), 1);
        assert!(!ui.permissions_locked());
        assert!(!ui.forms_locked());
        assert!(!ui.blocked());
        assert!(ui.models.is_empty());

        ui.reply_permission("perm_1".into(), "once");
        assert!(ui.permissions_lane.busy);
        assert!(
            ui.blocked(),
            "composer must stay blocked while a permission reply is in flight"
        );
        let check_perm = http.accept().await;
        assert!(
            check_perm
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        check_perm.reply(200, perm_body).await;
        let reply_perm = http.accept().await;
        assert!(reply_perm.header.starts_with(
            "POST /workspaces/owned/instance/api/session/session/permission/perm_1/reply "
        ));
        assert_eq!(reply_perm.body, json!({"decision":"once","message":""}));
        reply_perm.reply(200, json!({"ok":true})).await;
        let refresh_perm = http.accept().await;
        assert!(
            refresh_perm
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        refresh_perm.reply(200, json!({"data":[]})).await;
        while ui.permissions_lane.busy {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(ui.permissions.is_empty());
        assert_eq!(ui.forms.len(), 1);
        assert!(!ui.error);
        assert!(!ui.permissions_locked());
        assert!(!ui.forms_locked());
        assert!(!ui.blocked());

        ui.cancel_form("form_1".into());
        assert!(ui.forms_lane.busy);
        assert!(
            ui.blocked(),
            "composer must stay blocked while a form cancellation is in flight"
        );
        let check_form = http.accept().await;
        assert!(
            check_form
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
        );
        check_form.reply(200, form_body).await;
        let delete_form = http.accept().await;
        assert!(
            delete_form
                .header
                .starts_with("DELETE /workspaces/owned/instance/api/session/session/form/form_1 ")
        );
        delete_form.reply(200, json!({"ok":true})).await;
        // Confirmed form cancellation must unlock immediately on the POST/DELETE outcome before
        // the separate background reconciliation GET finishes.
        while ui.forms_lane.busy {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(ui.forms.is_empty());
        assert!(!ui.forms_locked());
        assert!(!ui.blocked());
        let (mut got_session_form, mut got_global_form) = (false, false);
        while !got_session_form || !got_global_form {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
            {
                got_session_form = true;
                req.reply(200, json!({"data":[]})).await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/worktrees ")
            {
                req.reply(200, json!({"worktrees": [{"directory": "/private"}]}))
                    .await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/pending-requests?")
            {
                got_global_form = true;
                req.reply(200, json!({"supported": true, "directories": []}))
                    .await;
            } else {
                panic!("unexpected reconciliation request: {}", req.header);
            }
        }
        while ui.forms_lane.reading || ui.session_forms_reading {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(ui.forms.is_empty());
        assert!(!ui.error);
        assert!(ui.models.is_empty());

        // Release GET /api/model after both replies already completed.
        held_model
            .reply(
                200,
                json!({"data":[{"id":"m","providerID":"p","name":"Model","enabled":true}]}),
            )
            .await;
        while !ui.idle() {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert_eq!(ui.models.len(), 1);
        assert!(!ui.error);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn rejected_form_reply_unlocks_draft_editing_before_followup_snapshot_finishes() {
    use crate::files::test_http::{Http, wait};
    use std::sync::Arc;
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = super::super::bounded::<()>(16);
        let wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut ui = super::super::Ui::new(super::super::start(http.backend.clone(), wake));
        ui.online = true;

        let form_body = json!({
            "data": [{
                "id": "form_1",
                "sessionID": "session",
                "title": "Code",
                "fields": [{
                    "type": "string",
                    "key": "code",
                    "required": true,
                    "pattern": "^[a-z]{257}$"
                }]
            }]
        });

        let (mut got_session, mut got_perm, mut got_form, mut got_global) =
            (false, false, false, false);
        while !got_session || !got_perm || !got_form || !got_global {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
            {
                got_session = true;
                req.reply(
                    200,
                    json!({"data":{"id":"session","location":{"directory":"/private"},"time":{"busy":2,"idle":1}}}),
                )
                .await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
            {
                got_perm = true;
                req.reply(200, json!({"data":[]})).await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
            {
                got_form = true;
                req.reply(200, form_body.clone()).await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/worktrees ")
            {
                req.reply(200, json!({"worktrees": [{"directory": "/private"}]}))
                    .await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/pending-requests?")
            {
                got_global = true;
                req.reply(200, json!({"supported": true, "directories": []}))
                    .await;
            } else {
                panic!("unexpected initial request: {}", req.header);
            }
        }
        while !ui.known || !ui.pending_known {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        let model_req = http.accept().await;
        model_req.reply(200, json!({"data":[]})).await;
        while !ui.idle() {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }

        ui.drafts
            .get_mut(&("form_1".into(), "code".into()))
            .unwrap()
            .edit
            .text = "bad".into();
        ui.answer_form("form_1");
        assert!(ui.forms_mutating());
        assert!(ui.forms_locked());

        let pre_check = http.accept().await;
        assert!(
            pre_check
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
        );
        pre_check.reply(200, form_body.clone()).await;

        let post_reply = http.accept().await;
        assert!(
            post_reply.header.starts_with(
                "POST /workspaces/owned/instance/api/session/session/form/form_1/reply "
            )
        );
        post_reply
            .reply(
                400,
                json!({"error":"Form field does not match pattern: code"}),
            )
            .await;

        // Hold the follow-up GET /form open while verifying the UI already unlocked draft editing.
        let held_refresh = http.accept().await;
        assert!(
            held_refresh
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
        );
        while ui.forms_mutating() {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(
            !ui.forms_mutating(),
            "rejected POST must immediately unlock draft editing before follow-up GET finishes"
        );
        assert!(
            ui.forms_locked(),
            "Answer/Cancel must remain locked until follow-up GET finishes"
        );
        assert!(ui.error);
        assert_eq!(
            ui.drafts
                .get(&("form_1".into(), "code".into()))
                .unwrap()
                .server_rejected_value,
            Some(json!("bad"))
        );

        let fixed = "a".repeat(257);
        ui.drafts
            .get_mut(&("form_1".into(), "code".into()))
            .unwrap()
            .edit
            .text = fixed.clone();

        held_refresh.reply(200, form_body).await;
        // Failed session-form reconciliation completes directly from the owner's GET /form
        // without blocking on a workspace-wide global sweep.
        while ui.forms_locked() {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(!ui.forms_mutating());
        assert_eq!(
            ui.drafts
                .get(&("form_1".into(), "code".into()))
                .unwrap()
                .edit
                .text,
            fixed
        );
    });
}
