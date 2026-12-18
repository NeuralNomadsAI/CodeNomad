use serde_json::json;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn pending_requests_publish_and_accept_replies_while_session_read_stalls() {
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
        let mut held_session = None;
        let (mut got_perm, mut got_form, mut got_global) = (false, false, false);
        while held_session.is_none() || !got_perm || !got_form || !got_global {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
            {
                held_session = Some(req);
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
        while !ui.pending_known {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        let held_session = held_session.unwrap();

        // Even while GET /session/session is still blocked, pending permissions are visible and answerable.
        assert!(!ui.known);
        assert_eq!(ui.permissions.len(), 1);
        assert!(!ui.permissions_locked());

        ui.reply_permission("perm_1".into(), "once");
        assert!(ui.permissions_lane.busy);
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
        assert!(!ui.known);
        assert!(!ui.error);

        // Release GET /session/session, poll so catalog starts, then serve GET /api/model and confirm settlement.
        held_session
            .reply(
                200,
                json!({"data":{"id":"session","location":{"directory":"/private"},"time":{"busy":0,"idle":1}}}),
            )
            .await;
        while !ui.known {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        let model_req = http.accept().await;
        assert!(
            model_req
                .header
                .starts_with("GET /workspaces/owned/instance/api/model?")
        );
        model_req
            .reply(
                200,
                json!({"data":[{"id":"m","providerID":"p","name":"Model","enabled":true}]}),
            )
            .await;
        while !ui.idle() {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(ui.known);
        assert_eq!(ui.models.len(), 1);
        assert!(!ui.error);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn permission_publishes_and_accepts_reply_while_forms_read_stalls_or_fails() {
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

        let perm_one = json!({"data":[{"id":"perm_1","sessionID":"session","action":"bash","resources":["git status"]}]});
        let perm_two = json!({"data":[{"id":"perm_2","sessionID":"session","action":"bash","resources":["git diff"]}]});
        let mut held_form = None;
        let mut held_global_worktrees = None;
        let (mut got_session, mut got_perm) = (false, false);
        while !got_session || !got_perm || held_form.is_none() || held_global_worktrees.is_none() {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
            {
                got_session = true;
                req.reply(
                    200,
                    json!({"data":{"id":"session","location":{"directory":"/private"},"time":{"busy":0,"idle":1}}}),
                )
                .await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
            {
                got_perm = true;
                req.reply(200, perm_one.clone()).await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
            {
                held_form = Some(req);
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/worktrees ")
            {
                held_global_worktrees = Some(req);
            } else {
                panic!("unexpected initial request: {}", req.header);
            }
        }
        while !ui.known || !ui.permissions_lane.known {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        let held_form = held_form.unwrap();
        let held_global_worktrees = held_global_worktrees.unwrap();
        let model_req = http.accept().await;
        assert!(
            model_req
                .header
                .starts_with("GET /workspaces/owned/instance/api/model?")
        );
        model_req.reply(200, json!({"data":[]})).await;

        // Part 1: WHILE GET /form is still stalled, perm_1 is visible and immediately answerable.
        assert_eq!(ui.permissions.len(), 1);
        assert!(!ui.permissions_locked());
        assert!(ui.forms_locked());
        ui.reply_permission("perm_1".into(), "once");
        assert!(ui.permissions_lane.busy);
        let check_perm = http.accept().await;
        assert!(
            check_perm
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        check_perm.reply(200, perm_one).await;
        let reply_perm = http.accept().await;
        assert!(reply_perm.header.starts_with(
            "POST /workspaces/owned/instance/api/session/session/permission/perm_1/reply "
        ));
        reply_perm.reply(200, json!({"ok":true})).await;
        let refresh_perm = http.accept().await;
        assert!(
            refresh_perm
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        refresh_perm.reply(200, perm_two.clone()).await;
        while ui.permissions_lane.busy {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert_eq!(ui.permissions.len(), 1);
        assert_eq!(ui.permissions[0].id, "perm_2");

        // Part 2: GET /form FAILS with 500 -> forms remain locked and error=true,
        // yet perm_2 remains unlocked and answerable without waiting on forms!
        held_form.reply(500, json!({"error":"forms down"})).await;
        held_global_worktrees
            .reply(200, json!({"worktrees":[{"directory":"/private"}]}))
            .await;
        let pending_req = http.accept().await;
        assert!(
            pending_req
                .header
                .starts_with("GET /api/workspaces/owned/pending-requests?"),
            "{}",
            pending_req.header
        );
        pending_req
            .reply(200, json!({"supported":true,"directories":[]}))
            .await;
        while ui.session_forms_reading || ui.forms_lane.reading || ui.catalog_reading {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(!ui.forms_lane.known);
        assert!(ui.forms_locked());
        assert!(ui.error);
        assert!(!ui.permissions_locked());

        ui.reply_permission("perm_2".into(), "once");
        assert!(ui.permissions_lane.busy);
        let check_perm = http.accept().await;
        assert!(
            check_perm
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        check_perm.reply(200, perm_two).await;
        let reply_perm = http.accept().await;
        assert!(reply_perm.header.starts_with(
            "POST /workspaces/owned/instance/api/session/session/permission/perm_2/reply "
        ));
        reply_perm.reply(200, json!({"ok":true})).await;
        let refresh_perm = http.accept().await;
        assert!(
            refresh_perm
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        refresh_perm.reply(200, json!({"data":[]})).await;
        while !ui.idle() {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(ui.permissions.is_empty());
        assert!(
            ui.error,
            "forms failure remains visible while permissions succeeded"
        );
    });
}
