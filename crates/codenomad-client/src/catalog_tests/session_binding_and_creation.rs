use super::{Server, reply, run};
use crate::backend::Backend;
use serde_json::{Value, json};

#[test]
fn binding_returns_the_validated_native_session_without_a_list_or_second_read() {
    run(async {
        let server = Server::start(vec![
            reply(
                "GET /workspaces/workspace/instance/api/session/off-page",
                None,
                200,
                json!({"data":{"id":"off-page","title":"Session page 2","location":{"directory":"/trial"}}}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/legacy",
                None,
                200,
                json!({"data":{"id":"legacy","title":"Legacy","location":{"directory":"/trial"}}}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/foreign",
                None,
                200,
                json!({"data":{"id":"foreign","title":"Other folder","location":{"directory":"/other"}}}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/expected",
                None,
                200,
                json!({"data":{"id":"different","title":"Other session","location":{"directory":"/trial"}}}),
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        let (bound, session) = backend
            .bind_session(&project, "off-page", false)
            .await
            .unwrap();
        assert_eq!(bound.session, "off-page");
        assert_eq!(session.id, "off-page");
        assert_eq!(session.title, "Session page 2");
        assert_eq!(
            backend
                .bind(&project, "legacy", true)
                .await
                .unwrap()
                .session,
            "legacy"
        );
        assert!(
            backend
                .bind_session(&project, "foreign", false)
                .await
                .is_err()
        );
        assert!(
            backend
                .bind_session(&project, "expected", false)
                .await
                .is_err()
        );
    });
}

#[test]
fn bulk_delete_rechecks_archive_state_and_sends_the_confirmed_directory() {
    run(async {
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        let reply_for = |id: &str, time: Value| {
            reply(
                &format!("GET /workspaces/workspace/instance/api/session/{id}"),
                None,
                200,
                json!({"data":{"id":id,"title":"Review","location":{"directory":"/linked"},"time":time}}),
            )
        };
        let server = Server::start(vec![
            reply_for("restored", json!({})),
            reply_for("archived", json!({"archived":42})),
            reply(
                "DELETE /workspaces/workspace/instance/api/session/archived?directory=%2Flinked",
                None,
                204,
                Value::Null,
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        assert!(
            backend
                .delete_matching_session(&project, "restored", "/linked", "Review", true)
                .await
                .is_err()
        );
        backend
            .delete_matching_session(&project, "archived", "/linked", "Review", true)
            .await
            .unwrap();
    });
}

#[test]
fn only_confirmed_absence_or_departure_retires_a_session_visit() {
    run(async {
        let server = Server::start(vec![
            reply(
                "GET /workspaces/workspace/instance/api/session/missing",
                None,
                404,
                json!({"_tag":"SessionNotFoundError","sessionID":"missing"}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/other",
                None,
                404,
                json!({"_tag":"SessionNotFoundError","sessionID":"missing"}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/unready",
                None,
                503,
                json!({"_tag":"SessionNotFoundError","sessionID":"unready"}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/moved",
                None,
                403,
                json!({"reason":"session_located_elsewhere"}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/forbidden",
                None,
                403,
                json!({"error":"Session does not belong to workspace"}),
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        for (id, missing, deleted) in [
            ("missing", true, true),
            ("other", false, false),
            ("unready", false, false),
            ("moved", true, false),
            ("forbidden", false, false),
        ] {
            let err = backend.bind_session(&project, id, false).await.unwrap_err();
            assert_eq!(err.is::<crate::catalog::SessionMissing>(), missing);
            assert_eq!(
                err.downcast_ref::<crate::catalog::SessionMissing>()
                    .is_some_and(|reason| reason.is_deleted()),
                deleted
            );
        }
    });
}

#[test]
fn catalogue_omissions_require_targeted_absence() {
    run(async {
        let server = Server::start(vec![
            reply(
                "GET /workspaces/workspace/instance/api/session/unresponsive",
                None,
                0,
                json!({}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/reordered",
                None,
                200,
                json!({"data":{"id":"reordered","location":{"directory":"/trial"}}}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/unavailable",
                None,
                503,
                json!({}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/deleted",
                None,
                404,
                json!({"_tag":"SessionNotFoundError","sessionID":"deleted"}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/moved",
                None,
                403,
                json!({"reason":"session_located_elsewhere"}),
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        let ids = [
            "unresponsive",
            "reordered",
            "unavailable",
            "deleted",
            "moved",
        ]
        .map(str::to_owned);
        let (out, results) = async_channel::bounded(ids.len());
        backend
            .confirm_missing_sessions(&project, ids.into(), out, || {})
            .await;
        let first = results.try_recv().unwrap();
        assert_eq!(first.0, "deleted");
        assert_eq!(first.2, crate::catalog::SessionAbsence::NotFound);
        let second = results.try_recv().unwrap();
        assert_eq!(second.0, "moved");
        assert_eq!(second.2, crate::catalog::SessionAbsence::LocatedElsewhere);
        assert!(results.try_recv().is_err());
    });
}

#[test]
fn a_linked_session_requires_the_owned_proxy_placement() {
    run(async {
        let route = "GET /workspaces/workspace/instance/api/session/linked";
        let server = Server::start(vec![
            reply(
                route,
                None,
                200,
                json!({"data":{"id":"linked","location":{"directory":"/linked"}}}),
            ),
            reply(
                route,
                None,
                200,
                json!({"data":{"id":"linked","location":{"directory":"/linked"},"listWorktreeSlug":"linked-worktree"}}),
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        assert!(
            backend
                .bind_session(&project, "linked", false)
                .await
                .is_err()
        );
        let (bound, row) = backend
            .bind_session(&project, "linked", false)
            .await
            .unwrap();
        assert_eq!(bound.workspace, "workspace");
        assert_eq!(row.id, "linked");
    });
}

#[test]
fn a_subfolder_session_opens_on_the_root_placement() {
    run(async {
        let server = Server::start(vec![reply(
            "GET /workspaces/workspace/instance/api/session/sub",
            None,
            200,
            json!({"data":{"id":"sub","location":{"directory":"/trial/sub"},"listWorktreeSlug":"root"}}),
        )]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        let (bound, _) = backend.bind_session(&project, "sub", false).await.unwrap();
        assert_eq!(bound.session_directory.as_deref(), Some("/trial/sub"));
    });
}

#[test]
fn linked_session_page_marks_403_as_location_unavailable() {
    run(async {
        let route = "GET /workspaces/workspace/instance/api/session?directory=%2Flinked&parentID=null&limit=200&order=desc";
        let server = Server::start(vec![
            reply(route, None, 503, json!({})),
            reply(
                route,
                None,
                403,
                json!({"error":"Location does not belong to workspace"}),
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        let transient = backend
            .linked_session_page(&project, "/linked", None)
            .await
            .err()
            .unwrap();
        assert!(!transient.is::<crate::catalog::LocationUnavailable>());
        let forbidden = backend
            .linked_session_page(&project, "/linked", None)
            .await
            .err()
            .unwrap();
        assert!(forbidden.is::<crate::catalog::LocationUnavailable>());
    });
}

#[test]
fn create_untitled_session_distinguishes_explicit_4xx_rejection_from_ambiguous_errors() {
    run(async {
        let route = "POST /workspaces/workspace/instance/api/session?directory=%2Flinked";
        let body = Some(json!({"location":{"directory":"/linked"}}));
        let server = Server::start(vec![
            reply(route, body.clone(), 403, json!({"error":"forbidden"})),
            reply(route, body.clone(), 401, json!({"error":"unauthorized"})),
            reply(route, body.clone(), 408, json!({})),
            reply(route, body.clone(), 409, json!({"error":"conflict"})),
            reply(route, body, 503, json!({})),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        let rejected = backend
            .create_untitled_session(&project, "/linked")
            .await
            .err()
            .unwrap();
        assert!(rejected.is::<crate::catalog::CreateRejected>());
        let unauthorized = backend
            .create_untitled_session(&project, "/linked")
            .await
            .err()
            .unwrap();
        assert!(!unauthorized.is::<crate::catalog::CreateRejected>());
        let timeout = backend
            .create_untitled_session(&project, "/linked")
            .await
            .err()
            .unwrap();
        assert!(!timeout.is::<crate::catalog::CreateRejected>());
        let conflict = backend
            .create_untitled_session(&project, "/linked")
            .await
            .err()
            .unwrap();
        assert!(!conflict.is::<crate::catalog::CreateRejected>());
        let unavailable = backend
            .create_untitled_session(&project, "/linked")
            .await
            .err()
            .unwrap();
        assert!(!unavailable.is::<crate::catalog::CreateRejected>());
    });
}

#[test]
fn default_model_resolves_from_api_and_seeds_new_session_creation() {
    run(async {
        let server = Server::start(vec![
            // 1. Primary agent configured model takes precedence over /api/model/default.
            reply(
                "GET /workspaces/workspace/instance/api/agent",
                None,
                200,
                json!({
                    "data": [
                        { "id": "sub", "mode": "subagent", "model": { "providerID": "ignored", "id": "sub-m" } },
                        { "id": "build", "mode": "primary", "model": { "providerID": "anthropic", "id": "claude-sonnet" } }
                    ]
                }),
            ),
            // 2. When primary agent has no explicit model, fall back to /api/model/default.
            reply(
                "GET /workspaces/workspace/instance/api/agent",
                None,
                200,
                json!({
                    "data": [
                        { "id": "build", "mode": "primary" }
                    ]
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/model/default",
                None,
                200,
                json!({
                    "data": {
                        "id": "gpt-6.2-sol",
                        "providerID": "openai",
                        "name": "GPT-6.2 Sol"
                    }
                }),
            ),
            // 3. Seeded model succeeds on creation.
            reply(
                "POST /workspaces/workspace/instance/api/session",
                Some(json!({
                    "location": { "directory": "/trial" },
                    "model": { "providerID": "openai", "id": "gpt-6.2-sol" }
                })),
                200,
                json!({
                    "data": {
                        "id": "ses-default",
                        "title": "",
                        "location": { "directory": "/trial" }
                    }
                }),
            ),
            // 4. Stale/disconnected default model returning 400 retries once without model.
            reply(
                "POST /workspaces/workspace/instance/api/session",
                Some(json!({
                    "title": "Fallback",
                    "location": { "directory": "/trial" },
                    "model": { "providerID": "openai", "id": "gpt-6.2-sol" }
                })),
                400,
                json!({ "error": "provider disconnected" }),
            ),
            reply(
                "POST /workspaces/workspace/instance/api/session",
                Some(json!({
                    "title": "Fallback",
                    "location": { "directory": "/trial" }
                })),
                200,
                json!({
                    "data": {
                        "id": "ses-fallback",
                        "title": "Fallback",
                        "location": { "directory": "/trial" }
                    }
                }),
            ),
            // 5. 404 on both endpoints degrades cleanly to None.
            reply(
                "GET /workspaces/workspace/instance/api/agent?directory=%2Flinked",
                None,
                404,
                json!({}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/model/default?directory=%2Flinked",
                None,
                404,
                json!({}),
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        let agent_model = backend
            .default_model(&project, Some("/trial"))
            .await
            .expect("primary agent model must take precedence");
        assert_eq!(
            agent_model,
            json!({"providerID": "anthropic", "id": "claude-sonnet"})
        );
        let model = backend
            .default_model(&project, Some("/trial"))
            .await
            .expect("default model must fall back to /api/model/default");
        assert_eq!(model, json!({"providerID": "openai", "id": "gpt-6.2-sol"}));
        let created = backend
            .create_untitled_session_with_model(&project, "/trial", Some(&model))
            .await
            .unwrap();
        assert_eq!(created.id, "ses-default");
        let fallback = backend
            .create_session_with_model(&project, "Fallback", Some(&model))
            .await
            .expect("HTTP 400 with seeded model must retry without model");
        assert_eq!(fallback.id, "ses-fallback");
        assert!(
            backend
                .default_model(&project, Some("/linked"))
                .await
                .is_none(),
            "404 from /api/agent and /api/model/default must degrade cleanly to None"
        );
    });
}

#[test]
fn create_untitled_session_with_selection_sends_agent_and_variant_and_is_strict() {
    run(async {
        let chosen = json!({
            "providerID": "openai",
            "id": "gpt-6.2-sol",
            "variant": "high"
        });
        let server = Server::start(vec![
            reply(
                "POST /workspaces/workspace/instance/api/session",
                Some(json!({
                    "location": { "directory": "/trial" },
                    "agent": "plan",
                    "model": chosen
                })),
                200,
                json!({
                    "data": {
                        "id": "ses-selected",
                        "title": "",
                        "location": { "directory": "/trial" }
                    }
                }),
            ),
            // Strict selection must reject HTTP 400 rather than retrying without the user's model.
            reply(
                "POST /workspaces/workspace/instance/api/session",
                Some(json!({
                    "location": { "directory": "/trial" },
                    "agent": "plan",
                    "model": chosen
                })),
                400,
                json!({ "error": "model unavailable" }),
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        let created = backend
            .create_untitled_session_with_selection(
                &project,
                "/trial",
                Some("plan"),
                Some(&chosen),
                true,
            )
            .await
            .unwrap();
        assert_eq!(created.id, "ses-selected");
        let rejected = backend
            .create_untitled_session_with_selection(
                &project,
                "/trial",
                Some("plan"),
                Some(&chosen),
                true,
            )
            .await
            .err()
            .unwrap();
        assert!(rejected.is::<crate::catalog::CreateRejected>());
    });
}
