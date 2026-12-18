use super::{Server, reply, run, trial_workspace};
use crate::backend::Backend;
use serde_json::{Value, json};
use std::time::Duration;

#[test]
#[ignore = "waits 31 s to exercise cleanup beyond the default 30 s HTTP timeout"]
fn catalog_regression_blank_cleanup_waits_for_late_delete_receipt() {
    run(async {
        let server = Server::start_delayed(
            vec![reply(
                "POST /api/workspaces/ws/session-cleanup/ses_one",
                None,
                200,
                json!({"deleted":true}),
            )],
            Duration::from_secs(31),
        );
        let backend = Backend::unauthenticated(&server.address).unwrap();
        let (_cancel, cancelled) = crate::bounded(1);
        let receipt = backend
            .delete_blank_session_cancellable(&trial_workspace(), "ses_one", &cancelled)
            .await;
        assert_eq!(receipt, Some(Ok(true)));
    });
}

#[test]
fn catalog_regression_active_redirect_is_a_read_error() {
    run(async {
        let route = "GET /workspaces/ws/instance/api/session/active?paginated=1";
        let server = Server::start(vec![
            reply(route, None, 302, json!({"paginated":true,"data":{}})),
            reply(route, None, 401, Value::Null),
            reply(&format!("{route}&after=expired"), None, 400, Value::Null),
        ]);
        let backend = Backend::unauthenticated(&server.address).unwrap();
        let project = trial_workspace();
        assert!(backend.active_sessions(&project).await.is_err());
        let unauthorized = backend.active_sessions(&project).await.unwrap_err();
        assert!(crate::session_actions::is_unauthorized(
            unauthorized.as_ref()
        ));
        let rejected = backend
            .active_sessions_from(&project, Some("expired"))
            .await
            .unwrap_err();
        assert!(rejected.is::<crate::catalog::ActiveCursorRejected>());
    });
}

#[test]
fn catalog_regression_redirected_inventory_cannot_confirm_workspace_absence() {
    run(async {
        let server = Server::start(vec![reply("GET /api/workspaces", None, 307, json!([]))]);
        let backend = Backend::unauthenticated(&server.address).unwrap();
        assert!(backend.workspace_missing("ws").await.is_err());
    });
}

#[test]
fn catalog_regression_redirects_do_not_confirm_session_mutations() {
    run(async {
        let route = "/workspaces/ws/instance/api/session/ses_one";
        let server = Server::start(vec![
            reply(
                &format!("PATCH {route}"),
                Some(json!({"title":"New"})),
                302,
                Value::Null,
            ),
            reply(
                &format!("PATCH {route}"),
                Some(json!({"archived":true})),
                307,
                Value::Null,
            ),
            reply(
                &format!("POST {route}/compact"),
                Some(json!({})),
                303,
                Value::Null,
            ),
            reply(&format!("DELETE {route}"), None, 307, Value::Null),
        ]);
        let mut backend = Backend::unauthenticated(&server.address).unwrap();
        let project = trial_workspace();
        backend.workspace.clone_from(&project.id);
        backend.session = "ses_one".into();
        let rejected = [
            backend
                .rename_session(&project, "ses_one", "New")
                .await
                .is_err(),
            backend
                .set_session_archived(&project, "ses_one", true)
                .await
                .is_err(),
            backend.compact_session().await.is_err(),
            backend.delete_session(&project, "ses_one").await.is_err(),
        ];
        assert_eq!(rejected, [true; 4], "rename, archive, compact, delete");
    });
}

#[test]
fn catalog_regression_other_session_cannot_confirm_parent_lookup_absence() {
    run(async {
        let server = Server::start(vec![reply(
            "GET /workspaces/ws/instance/api/session/ses_one",
            None,
            200,
            json!({"data":{"id":"ses_other","location":{"directory":"/trial"}}}),
        )]);
        let backend = Backend::unauthenticated(&server.address).unwrap();
        assert!(
            backend
                .session_parent_info(&trial_workspace(), "ses_one")
                .await
                .is_err()
        );
    });
}
