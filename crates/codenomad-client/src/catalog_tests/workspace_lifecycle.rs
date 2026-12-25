use super::{Reply, Server, project, reply, run};
use crate::{backend::Backend, catalog::RefusedOpenCode};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
};

#[test]
fn creation_is_an_independent_claimed_occurrence_and_cleanup_targets_its_owner() {
    run(async {
        let one = "11223344-5566-7788-99aa-bbccddeeff00";
        let two = "11223344-5566-7788-99aa-bbccddeeff01";
        let server = Server::start(vec![
            reply(
                "POST /api/workspaces",
                Some(json!({"path":"/trial","requestId":"first"})),
                201,
                project(one, "first"),
            ),
            reply(
                "POST /api/workspaces",
                Some(json!({"path":"/trial","requestId":"second"})),
                201,
                project(two, "second"),
            ),
            reply(
                "POST /api/workspaces/creation/cancel",
                Some(json!({"requestId":"first"})),
                204,
                Value::Null,
            ),
            reply(
                &format!("POST /api/workspaces/{two}/creation/release"),
                Some(json!({"requestId":"second"})),
                204,
                Value::Null,
            ),
            reply(
                &format!("DELETE /api/workspaces/{two}"),
                None,
                204,
                Value::Null,
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let first = backend.create_project("/trial", " first ").await.unwrap();
        let second = backend.create_project("/trial", "second").await.unwrap();
        assert_ne!(first.id, second.id);
        assert_eq!(first.path, second.path);
        backend.cancel_project_creation(" first ").await.unwrap();
        backend
            .release_project_creation(&second.id, "second")
            .await
            .unwrap();
        backend.release_project(&second.id).await.unwrap();
    });
}

#[test]
fn meta_requires_bounded_opaque_identity_and_the_consumed_api_contract() {
    run(async {
        let id = "🦀".repeat(256);
        let cases = [
            (
                json!({"serverId":id,"apiContract":1,"serverVersion":"future-unrestricted"}),
                true,
            ),
            (
                json!({"serverId":"opaque-installation","apiContract":1}),
                true,
            ),
            (
                json!({"serverId":"opaque-installation","apiContract":2}),
                false,
            ),
            (json!({"serverId":123,"apiContract":1}), false),
            (json!({"serverId":" \t ","apiContract":1}), false),
            (json!({"serverId":"id\nsecret","apiContract":1}), false),
            (json!({"serverId":"🦀".repeat(257),"apiContract":1}), false),
            (json!({"serverId":"id"}), false),
        ];
        let server = Server::start(
            cases
                .iter()
                .map(|(value, _)| reply("GET /api/meta", None, 200, value.clone()))
                .collect(),
        );
        let backend = Backend::connect(&server.address, "").await.unwrap();
        for (value, accepted) in cases {
            let result = backend.server_id().await;
            assert_eq!(result.is_ok(), accepted);
            if accepted {
                assert_eq!(result.unwrap(), value["serverId"].as_str().unwrap());
            }
        }
        let server = Server::start(vec![Reply {
            request: "GET /api/meta".into(),
            body: None,
            status: 200,
            response: vec![b' '; 2 * 1024 * 1024 + 1],
        }]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        assert!(backend.server_id().await.is_err());
    });
}

#[test]
fn mismatched_creation_receipts_and_unsuccessful_cleanup_are_errors() {
    run(async {
        let server = Server::start(vec![
            reply(
                "POST /api/workspaces",
                Some(json!({"path":"/trial","requestId":"mine"})),
                201,
                project("workspace", "other"),
            ),
            reply(
                "POST /api/workspaces/creation/cancel",
                Some(json!({"requestId":"mine"})),
                200,
                json!({"ok":true}),
            ),
            reply(
                "POST /api/workspaces/workspace/creation/release",
                Some(json!({"requestId":"mine"})),
                404,
                Value::Null,
            ),
            reply("DELETE /api/workspaces/workspace", None, 503, Value::Null),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        assert!(backend.create_project("/trial", "mine").await.is_err());
        assert!(backend.cancel_project_creation("mine").await.is_err());
        assert!(
            backend
                .release_project_creation("workspace", "mine")
                .await
                .is_err()
        );
        assert!(backend.release_project("workspace").await.is_err());
    });
}

#[test]
fn invalid_mutation_inputs_are_rejected_before_dispatch() {
    run(async {
        let backend = Backend::connect("http://127.0.0.1:9", "").await.unwrap();
        for request in [String::new(), " \t ".into(), "🦀".repeat(65)] {
            assert_eq!(
                backend
                    .create_project("/trial", &request)
                    .await
                    .unwrap_err()
                    .to_string(),
                "invalid workspace creation request"
            );
            assert_eq!(
                backend
                    .cancel_project_creation(&request)
                    .await
                    .unwrap_err()
                    .to_string(),
                "invalid workspace creation request"
            );
            assert_eq!(
                backend
                    .release_project_creation("workspace", &request)
                    .await
                    .unwrap_err()
                    .to_string(),
                "invalid workspace creation request"
            );
        }
        assert_eq!(
            backend
                .create_project("relative", "mine")
                .await
                .unwrap_err()
                .to_string(),
            "workspace creation refused before publication"
        );
        for id in ["", "../other", "workspace?discard=true"] {
            assert_eq!(
                backend.release_project(id).await.unwrap_err().to_string(),
                "invalid workspace id"
            );
            assert_eq!(
                backend
                    .release_project_creation(id, "mine")
                    .await
                    .unwrap_err()
                    .to_string(),
                "invalid workspace id"
            );
        }
    });
}

#[test]
fn only_known_prepublication_rejections_are_definitive() {
    run(async {
        for (status, text, definitive) in [
            (400, "Workspace directory is not authorized", true),
            (400, "Workspace creation request mine was cancelled", false),
            (400, "Workspace directory is being removed", true),
            (
                400,
                "Too many workspace creations are already in progress",
                true,
            ),
            (
                400,
                "Workspace creation request mine is already in use",
                false,
            ),
            (400, "Workspace creation request other was cancelled", false),
            (400, "HTTP 400 invalid folder", false),
            (
                400,
                "{\"error\":\"Workspace directory is not authorized\"}",
                false,
            ),
            (500, "Workspace directory is not authorized", false),
        ] {
            let server = Server::start(vec![Reply {
                request: "POST /api/workspaces".into(),
                body: Some(json!({"path":"/trial","requestId":"mine"})),
                status,
                response: text.as_bytes().to_vec(),
            }]);
            let backend = Backend::connect(&server.address, "").await.unwrap();
            let error = backend.create_project("/trial", "mine").await.unwrap_err();
            assert_eq!(
                error.is::<crate::catalog::CreationRefused>(),
                definitive,
                "{status}: {text}"
            );
        }
        let server = Server::start(vec![Reply {
            request: "POST /api/workspaces".into(),
            body: Some(json!({"path":"/trial","requestId":"mine"})),
            status: 400,
            response: vec![b'x'; 513],
        }]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        assert!(
            !backend
                .create_project("/trial", "mine")
                .await
                .unwrap_err()
                .is::<crate::catalog::CreationRefused>()
        );
    });
}

#[test]
fn an_outdated_opencode_refusal_names_the_minimum_only_when_the_release_is_why() {
    run(async {
        for (reason, minimum) in [
            (None, Some("2.6.7")),
            (Some("native_contract"), Some("2.6.7")),
            (Some("canonical_api"), None),
            (Some("missing"), None),
        ] {
            let mut body = json!({"error":"opencode_update_required","actualVersion":"2.6.6","minimumVersion":"2.6.7"});
            if let Some(reason) = reason {
                body["reason"] = json!(reason);
            }
            let server = Server::start(vec![reply(
                "POST /api/workspaces",
                Some(json!({"path":"/trial","requestId":"mine"})),
                426,
                body,
            )]);
            let backend = Backend::connect(&server.address, "").await.unwrap();
            let error = backend.create_project("/trial", "mine").await.unwrap_err();
            let refused = error
                .downcast_ref::<crate::catalog::CreationRefused>()
                .expect("nothing was published");
            assert_eq!(
                refused.opencode,
                Some(match reason {
                    Some("missing") => RefusedOpenCode::Missing,
                    _ => RefusedOpenCode::Outdated {
                        installed: "2.6.6".into(),
                        minimum: minimum.map(str::to_owned),
                    },
                }),
                "{reason:?}"
            );
        }
    });
}
#[test]
fn workspace_absence_requires_a_successful_inventory_and_uses_occurrence_identity() {
    run(async {
        let server = Server::start(vec![
            reply(
                "GET /api/workspaces",
                None,
                401,
                json!({"pairingRequired":true}),
            ),
            reply(
                "GET /api/workspaces",
                None,
                200,
                json!([project("old", "fixture")]),
            ),
            reply(
                "GET /api/workspaces",
                None,
                200,
                json!([project("another", "fixture")]),
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        assert!(backend.workspace_missing("old").await.is_err());
        assert!(!backend.workspace_missing("old").await.unwrap());
        assert!(backend.workspace_missing("old").await.unwrap());
    });
}

#[test]
fn attest_server_reprobes_on_voluntary_stream_handoff_but_not_on_transport_drop() {
    run(async {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (arrived_tx, arrived_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let body =
            br#"{"apiContract":1,"serverId":"fixture","capabilities":["settings-atomic-patches"]}"#;
        let worker = thread::spawn(move || {
            for step in 0..3 {
                let (mut socket, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf);
                if step == 0 || step == 2 {
                    arrived_tx.send(step).unwrap();
                    release_rx.recv().unwrap();
                }
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                socket.write_all(head.as_bytes()).unwrap();
                socket.write_all(body).unwrap();
            }
        });

        let backend = Backend::unauthenticated(&address).unwrap();
        let guard_handoff = backend.client.track_stream("outgoing");
        assert!(guard_handoff.try_mark_open(&backend.client, true));
        let client = backend.client.clone();
        let detach = thread::spawn(move || {
            assert_eq!(arrived_rx.recv().unwrap(), 0);
            guard_handoff.close_and_revoke(&client, true, false);
            release_tx.send(()).unwrap();
            let guard_drop = client.track_stream("dropped");
            assert!(guard_drop.try_mark_open(&client, true));
            assert_eq!(arrived_rx.recv().unwrap(), 2);
            guard_drop.close_and_revoke(&client, true, true);
            release_tx.send(()).unwrap();
        });

        assert_eq!(backend.attest_server().await.unwrap(), "fixture");
        assert!(backend.client.supports_atomic_settings_patches());
        assert!(!backend.client.needs_capability_recheck());
        assert_eq!(
            backend.attest_server().await.unwrap_err().to_string(),
            "Transport changed during server attestation"
        );
        detach.join().unwrap();
        worker.join().unwrap();
    });
}
