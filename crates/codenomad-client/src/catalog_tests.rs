use crate::backend::Backend;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[test]
fn device_approval_sends_the_typed_code_and_keeps_refusal_separate() {
    let path = "/api/remote-control/device-requests";
    let id = "08679712-4ca6-48fb-b6cc-ac699c640f11";
    let server = Server::start(vec![
        reply(
            &format!("GET {path}"),
            None,
            200,
            json!({
                "pending":{"id":id,"device":"Android · CodeNomad","createdAt":"2026-12-07T01:00:00Z"},
                "devices":[{"id":"device-1","name":"Android · Chrome","lastSeenAt":"2026-12-07T01:00:00Z","approvedBy":"Linux · Firefox"}]
            }),
        ),
        reply(
            &format!("POST {path}/decision"),
            Some(json!({"action":"approve","id":id,"code":"ZZ22AF"})),
            422,
            json!({"code":"approval_bad_code"}),
        ),
        reply(
            &format!("POST {path}/decision"),
            Some(json!({"action":"refuse","id":id})),
            204,
            Value::Null,
        ),
    ]);
    run(async {
        let b = Backend::unauthenticated(&server.address).unwrap();
        let snap = crate::device_approval::snapshot(&b).await.unwrap();
        assert_eq!(snap.pending.unwrap().id, id);
        assert_eq!(
            snap.devices[0].approved_by.as_deref(),
            Some("Linux · Firefox")
        );
        assert_eq!(
            crate::device_approval::decide(&b, id, Some("ZZ22AF")).await,
            Err(crate::device_approval::Error::Incorrect)
        );
        assert_eq!(crate::device_approval::decide(&b, id, None).await, Ok(()));
    });
}

struct Reply {
    request: String,
    body: Option<Value>,
    status: u16,
    response: Vec<u8>,
}
fn reply(request: &str, body: Option<Value>, status: u16, response: Value) -> Reply {
    Reply {
        request: request.into(),
        body,
        status,
        response: serde_json::to_vec(&response).unwrap(),
    }
}
struct Server {
    address: String,
    stop: mpsc::Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Server {
    fn start(replies: Vec<Reply>) -> Self {
        Self::start_delayed(replies, Duration::ZERO)
    }

    fn start_delayed(replies: Vec<Reply>, delay: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (stop, stopped) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut withheld = vec![];
            for reply in replies {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut socket = loop {
                    if stopped.try_recv().is_ok() {
                        return;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "missing catalogue request {}",
                        reply.request
                    );
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2))
                        }
                        Err(error) => panic!("fixture accept: {error}"),
                    }
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut bytes = vec![];
                while !bytes.ends_with(b"\r\n\r\n") {
                    assert!(bytes.len() < 16384);
                    let mut byte = [0];
                    socket.read_exact(&mut byte).unwrap();
                    bytes.push(byte[0]);
                }
                let headers = String::from_utf8(bytes).unwrap();
                assert_eq!(
                    headers.lines().next().unwrap(),
                    format!("{} HTTP/1.1", reply.request)
                );
                let length = headers
                    .lines()
                    .find_map(|line| {
                        line.split_once(':')
                            .filter(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                            .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                assert!(length <= 16384);
                let mut body = vec![0; length];
                socket.read_exact(&mut body).unwrap();
                assert_eq!(
                    (!body.is_empty()).then(|| serde_json::from_slice::<Value>(&body).unwrap()),
                    reply.body
                );
                if reply.status == 0 {
                    withheld.push(socket);
                    continue;
                }
                if !delay.is_zero() {
                    thread::sleep(delay);
                }
                let response = if reply.status == 204 {
                    &[][..]
                } else {
                    &reply.response
                };
                let header = format!(
                    "HTTP/1.1 {} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    reply.status,
                    response.len()
                );
                if socket.write_all(header.as_bytes()).is_ok() {
                    let _ = socket.write_all(response);
                }
            }
        });
        Self {
            address,
            stop,
            worker: Some(worker),
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
    }
}
fn run(test: impl std::future::Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(test)
}
fn project(id: &str, claim: &str) -> Value {
    json!({"id":id,"location":{"directory":"/trial"},"requestId":claim})
}

fn trial_workspace() -> crate::catalog::Project {
    crate::catalog::Project {
        id: "ws".into(),
        path: "/trial".into(),
        temporary: false,
    }
}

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

#[test]
fn panel_scripts_zip_sends_exact_bytes_and_reviewed_replacement() {
    use crate::panel_scripts::{ZIP_BYTES, ZipError};
    run(async {
        let manifest = json!({
            "id":"example.panel", "name":"Panel", "version":"1.0.0", "author":"Example",
            "license":"MIT", "repository":"https://github.com/example/panel", "apiVersion":1,
            "permissions":["session.context"]
        });
        let server = Server::start(vec![
            reply(
                "POST /api/panel-scripts/inspect",
                Some(json!({"archiveBase64":"emlw"})),
                200,
                json!({"manifest":manifest,"digest":"reviewed"}),
            ),
            reply(
                "POST /api/panel-scripts?enableByDefault=true",
                Some(json!({
                    "archiveBase64":"emlw","digest":"reviewed","installed":"observed","acknowledged":true,
                })),
                409,
                json!({"error":"panel-extension-conflict"}),
            ),
            reply(
                "POST /api/panel-scripts/inspect",
                Some(json!({"archiveBase64":"YmFk"})),
                400,
                json!({"error":"panel-extension-manifest"}),
            ),
        ]);
        let backend = Backend::unauthenticated(&server.address).unwrap();
        assert_eq!(
            backend.inspect_panel_script_zip(&[]).await,
            Err(ZipError::Invalid)
        );
        assert_eq!(
            backend
                .inspect_panel_script_zip(&vec![0; ZIP_BYTES + 1])
                .await,
            Err(ZipError::TooLarge)
        );
        let review = backend.inspect_panel_script_zip(b"zip").await.unwrap();
        assert_eq!(review.permissions, ["session.context"]);
        assert_eq!(
            backend
                .install_panel_script_zip(b"zip", &review, Some("observed"))
                .await,
            Err(ZipError::Conflict)
        );
        assert_eq!(
            backend.inspect_panel_script_zip(b"bad").await,
            Err(ZipError::Manifest)
        );
    });
}

#[test]
fn panel_scripts_catalogue_install_sends_the_reviewed_manifest() {
    run(async {
        let manifest = json!({
            "id":"example.panel", "name":"Panel", "version":"1.0.0", "author":"Example",
            "license":"MIT", "repository":"https://github.com/example/panel", "apiVersion":1,
            "permissions":["session.context"]
        });
        let server = Server::start(vec![
            reply(
                "GET /api/panel-scripts/catalog",
                None,
                200,
                json!([{"manifest":manifest,"digest":"reviewed"}]),
            ),
            reply(
                "POST /api/panel-scripts/catalog/install?enableByDefault=true",
                Some(json!({
                    "id":"example.panel", "digest":"reviewed", "manifest":manifest,
                    "installed":null, "acknowledged":true,
                })),
                200,
                json!({"installed":true, "activationHandled":true}),
            ),
        ]);
        let backend = Backend::unauthenticated(&server.address).unwrap();
        let available = backend.panel_script_catalog().await.unwrap();
        let result = backend
            .install_panel_script(&available[0], None)
            .await
            .unwrap();
        assert_eq!(result, crate::panel_scripts::Installation::Complete);
    });
}

#[test]
fn stats_reads_the_service_contract_on_the_captured_backend() {
    use crate::settings::stats::{self, DAY};
    run(async {
        let to = 1_800_000_000_000;
        let mut snapshot = json!({
            "scope": "service", "owner":"channel", "connection":"live", "identity":"root",
            "stats": {
                "range": {"from":to - 7*DAY, "to":to},
                "sessions":2, "subagents":1, "prompts":3, "steps":4, "cost":0.0025,
                "tokens":{"input":12345,"output":9,"reasoning":1,"cache":{"read":5,"write":2}},
                "activeDays":1, "streak":1, "activity":[], "models":[]
            }
        });
        let url = "/api/workspaces/project/service-usage";
        let fresh = format!(
            "GET {url}?timezone=Europe%2FParis&from={}&to={to}&restorePeriod=true",
            to - 30 * DAY
        );
        let server = Server::start(vec![
            reply(
                "GET /api/meta",
                None,
                200,
                json!({"apiContract":1,"serverId":"fixture","capabilities":["service-usage"]}),
            ),
            reply(
                &format!("GET {url}/owner"),
                None,
                200,
                json!({"owner":"channel","connection":"live"}),
            ),
            reply(
                &format!("GET {url}/cache?timezone=Europe%2FParis&days=7"),
                None,
                200,
                json!({"days":7,"owner":"channel","connection":"live","identity":"root","snapshot":snapshot}),
            ),
            reply(&fresh, None, 200, snapshot.clone()),
            {
                snapshot["stats"]["range"]["to"] = json!(to + 1);
                reply(&fresh, None, 200, snapshot)
            },
            reply(
                "GET /api/meta",
                None,
                200,
                json!({"apiContract":1,"serverId":"fixture","capabilities":[]}),
            ),
        ]);
        let backend = Backend::unauthenticated(&server.address).unwrap();
        backend.attest_server().await.unwrap();
        assert!(backend.client.supports_service_usage());
        assert_eq!(
            stats::owner(&backend, "project")
                .await
                .unwrap()
                .connection
                .as_deref(),
            Some("live")
        );
        let cached = stats::cached(&backend, "project", "Europe/Paris", Some(7))
            .await
            .unwrap();
        assert_eq!(cached.snapshot.unwrap().stats.tokens.input, 12345);
        let read = || stats::fresh(&backend, "project", "Europe/Paris", 30, to, true);
        assert_eq!(read().await.unwrap().days(), 7);
        assert!(read().await.is_err());
        backend.attest_server().await.unwrap();
        assert!(!backend.client.supports_service_usage());
    });
}

#[test]
fn stats_fresh_preserves_257_models_while_the_cache_enforces_its_limit() {
    use crate::settings::stats::{self, DAY};
    run(async {
        let to = 1_800_000_000_000;
        let tokens = json!({"input":1,"output":1,"reasoning":0,"cache":{"read":0,"write":0}});
        let models = (0..257)
            .map(|i| {
                json!({
                    "model":{"providerID":"fixture","id":format!("m-{i}")},
                    "steps":1,"tokens":tokens,"cost":0
                })
            })
            .collect::<Vec<_>>();
        let snapshot = json!({
            "scope":"service","owner":"owner","connection":"live","identity":"root",
            "stats":{"range":{"from":to-7*DAY,"to":to},"sessions":1,"subagents":0,
                "prompts":257,"steps":257,"cost":0,"tokens":tokens,"activeDays":1,"streak":1,
                "activity":[],"models":models}
        });
        let url = "/api/workspaces/project/service-usage";
        let server = Server::start(vec![
            reply(
                &format!("GET {url}/cache?timezone=UTC&days=7"),
                None,
                200,
                json!({"days":7,"owner":"owner","connection":"live","identity":"root","snapshot":snapshot}),
            ),
            reply(
                &format!("GET {url}?timezone=UTC&from={}&to={to}", to - 7 * DAY),
                None,
                200,
                snapshot,
            ),
        ]);
        let backend = Backend::unauthenticated(&server.address).unwrap();
        assert!(
            stats::cached(&backend, "project", "UTC", Some(7))
                .await
                .is_err()
        );
        let fresh = stats::fresh(&backend, "project", "UTC", 7, to, false)
            .await
            .unwrap();
        assert_eq!(fresh.stats.models.len(), 257);
        assert_eq!(fresh.stats.models.last().unwrap().model.id, "m-256");
    });
}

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
fn server_search_follows_scoped_worktree_cursors_and_binds_the_exact_match() {
    run(async {
        let inventory = json!({"worktrees":[
            {"directory":"/trial"},
            {"directory":"/alias", "serviceDirectory":"/linked"},
            {"directory":"/missing","nestedFolderMissing":true}
        ]});
        let session = json!({
            "id": "later", "title": "Off page", "parentID": "not-a-match",
            "location": { "directory": "/linked" }, "listWorktreeSlug": "linked",
            "time": { "archived": 42, "updated": 42 }
        });
        let server = Server::start(vec![
            reply(
                "GET /api/workspaces/workspace/worktrees",
                None,
                200,
                inventory.clone(),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?directory=%2Ftrial&limit=200&order=desc&search=Off+page",
                None,
                200,
                json!({"data":[],"cursor":{}}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?directory=%2Flinked&limit=200&order=desc&search=Off+page",
                None,
                200,
                json!({"data":[],"cursor":{"next":"private-scope"}}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?cursor=private-scope&limit=200&directory=%2Flinked",
                None,
                200,
                json!({"data":[session.clone()],"cursor":{}}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/later",
                None,
                200,
                json!({"data":session}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?directory=%2Flinked&limit=200&order=desc&search=Scoped",
                None,
                200,
                json!({"data":[],"cursor":{}}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?directory=%2Flinked&limit=200&order=desc&archived=true",
                None,
                200,
                json!({"data":[],"cursor":{"next":"archive-page"}}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?cursor=archive-page&limit=200&directory=%2Flinked",
                None,
                200,
                json!({"data":[session],"cursor":{}}),
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        let archive_read = backend.client.begin_session_archive_read();
        let results = backend
            .filter_sessions(&project, Some("Off page"), None, None, None)
            .await
            .unwrap()
            .rows;
        assert_eq!(results.len(), 1);
        let found = &results[0];
        assert_eq!(found.session.id, "later");
        assert_eq!(found.parent.as_deref(), Some("not-a-match"));
        assert!(!backend.is_session_archived(&project, "later"));
        backend.publish_session_search(&project.id, &results, &archive_read);
        assert!(backend.is_session_archived(&project, "later"));
        backend
            .client
            .set_session_archived_flag(&project.id, "later", false);
        backend.publish_session_search(&project.id, &results, &archive_read);
        assert!(!backend.is_session_archived(&project, "later"));
        let (bound, info, slug) = backend
            .bind_session_placed(&project, &found.session.id, false)
            .await
            .unwrap();
        assert_eq!(bound.session, info.id);
        assert_eq!(slug, "linked");
        assert_eq!(bound.session_directory.as_deref(), Some("/linked"));
        assert!(
            backend
                .filter_sessions(&project, Some("Scoped"), Some("/linked"), None, None)
                .await
                .unwrap()
                .rows
                .is_empty()
        );
        let unfiltered = backend
            .filter_sessions(&project, None, Some("/linked"), Some(true), None)
            .await
            .unwrap()
            .rows;
        assert_eq!(unfiltered[0].session.id, "later");
        assert!(unfiltered[0].archived);
        assert_eq!(unfiltered[0].parent.as_deref(), Some("not-a-match"));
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
fn archive_search_continuation_returns_earlier_pages_and_advances_the_same_scope() {
    run(async {
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        let mut replies = Vec::new();
        for index in 0..11 {
            let request = if index == 0 {
                "GET /workspaces/workspace/instance/api/session?directory=%2Ftrial&limit=200&order=desc&archived=true".to_owned()
            } else {
                format!(
                    "GET /workspaces/workspace/instance/api/session?cursor=cursor-{index}&limit=200"
                )
            };
            replies.push(reply(
                &request,
                None,
                200,
                json!({
                    "data": [{"id":format!("archive-{index}"),"location":{"directory":"/trial"},"time":{"archived":42}}],
                    "cursor": {"next": (index < 10).then(|| format!("cursor-{}", index + 1))}
                }),
            ));
        }
        let server = Server::start(replies);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let first = backend
            .filter_sessions(&project, None, Some("/trial"), Some(true), None)
            .await
            .unwrap();
        assert_eq!(first.rows.len(), 10);
        assert!(first.next.is_some());
        let last = backend
            .filter_sessions(&project, None, Some("/trial"), Some(true), first.next)
            .await
            .unwrap();
        assert_eq!(last.rows.len(), 1);
        assert_eq!(last.rows[0].session.id, "archive-10");
        assert!(last.next.is_none());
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
fn malformed_catalogue_data_is_not_a_terminal_session_page() {
    run(async {
        let route = "GET /workspaces/workspace/instance/api/session?directory=%2Ftrial&parentID=null&limit=200&order=desc";
        let server = Server::start(vec![
            reply(route, None, 200, json!({"data":[], "cursor":[]})),
            reply(
                route,
                None,
                200,
                json!({"data":[{"id":"ses_a","location":{"directory":"/trial"},"parentID":false}]}),
            ),
            reply(route, None, 200, json!({"data":[], "cursor":{}})),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        assert!(backend.sessions(&project, None).await.is_err());
        assert!(backend.sessions(&project, None).await.is_err());
        assert!(
            backend
                .sessions(&project, None)
                .await
                .unwrap()
                .next
                .is_none()
        );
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

#[test]
fn sessions_requests_root_only_desc_and_cursor_limit_continuations() {
    run(async {
        let server = Server::start(vec![
            reply(
                "GET /workspaces/workspace/instance/api/session?directory=%2Ftrial&parentID=null&limit=200&order=desc",
                None,
                200,
                json!({
                    "data": [
                        {
                            "id": "ses_arch_mission",
                            "title": "Mission · Sync serveur Rust · dev",
                            "parentID": null,
                            "location": {"directory": "/trial"},
                            "time": {"created": 10, "updated": 300, "archived": 350}
                        },
                        {
                            "id": "ses_active_mission",
                            "title": "Mission · Sync serveur Rust · dev",
                            "parentID": null,
                            "location": {"directory": "/trial"},
                            "time": {"created": 10, "updated": 290}
                        }
                    ],
                    "cursor": {"next": "page-2-cursor"}
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?cursor=page-2-cursor&limit=200",
                None,
                200,
                json!({
                    "data": [
                        {
                            "id": "ses_backlog",
                            "title": "backlog",
                            "parentID": null,
                            "location": {"directory": "/trial"},
                            "time": {"created": 1, "updated": 100}
                        }
                    ],
                    "cursor": {}
                }),
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        let page1 = backend.sessions(&project, None).await.unwrap();
        assert_eq!(page1.rows.len(), 2);
        assert_eq!(page1.next.as_deref(), Some("page-2-cursor"));
        assert!(backend.is_session_archived(&project, "ses_arch_mission"));
        assert!(!backend.is_session_archived(&project, "ses_active_mission"));

        let page2 = backend
            .sessions(&project, page1.next.as_deref())
            .await
            .unwrap();
        assert_eq!(page2.rows.len(), 1);
        assert_eq!(page2.rows[0].id, "ses_backlog");
        assert!(page2.next.is_none());
        assert!(!backend.is_session_archived(&project, "ses_backlog"));
    });
}

#[test]
fn all_member_directory_pages_record_children_across_rootless_and_continuation_pages() {
    run(async {
        let server = Server::start(vec![
            reply(
                "GET /workspaces/workspace/instance/api/session?directory=%2Ftrial&limit=200&order=desc",
                None,
                200,
                json!({
                    "data": [
                        {
                            "id": "ses_child_new",
                            "title": "Recent child",
                            "parentID": "ses_root",
                            "location": {"directory": "/trial"},
                            "time": {"created": 20, "updated": 400}
                        },
                        {
                            "id": "ses_cn_schedule_ignore",
                            "title": "Scheduled",
                            "parentID": "ses_root",
                            "location": {"directory": "/trial"},
                            "time": {"created": 21, "updated": 399}
                        }
                    ],
                    "cursor": {"next": "page-2"}
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?cursor=page-2&limit=200",
                None,
                200,
                json!({
                    "data": [
                        {
                            "id": "ses_root",
                            "title": "Main task",
                            "parentID": null,
                            "location": {"directory": "/trial"},
                            "time": {"created": 10, "updated": 300}
                        },
                        {
                            "id": "ses_child_old",
                            "title": "Older child",
                            "parentID": "ses_root",
                            "location": {"directory": "/trial"},
                            "time": {"created": 11, "updated": 200}
                        }
                    ],
                    "cursor": {}
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?directory=%2Ftrial&limit=200&order=desc",
                None,
                200,
                json!({
                    "data": [
                        {
                            "id": "ses_foreign_child",
                            "title": "Foreign",
                            "parentID": "ses_root",
                            "location": {"directory": "/elsewhere"},
                            "time": {"created": 30, "updated": 500}
                        }
                    ],
                    "cursor": {}
                }),
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        // Rootless page 1 keeps cursor open and records its child immediately.
        let page1 = backend
            .session_page_with_mode(&project, "/trial", None, false)
            .await
            .unwrap();
        assert!(page1.rows.is_empty());
        assert_eq!(page1.next.as_deref(), Some("page-2"));
        let children1 = backend.session_children(&project, "ses_root");
        assert_eq!(
            children1.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            vec!["ses_child_new"]
        );

        // Continuation page 2 delivers the root and accumulates older children without dropping page 1.
        let page2 = backend
            .session_page_with_mode(&project, "/trial", page1.next.as_deref(), false)
            .await
            .unwrap();
        assert_eq!(
            page2.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["ses_root"]
        );
        assert!(page2.next.is_none());
        let children2 = backend.session_children(&project, "ses_root");
        assert_eq!(
            children2.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            vec!["ses_child_new", "ses_child_old"]
        );

        // Foreign directory members are rejected without polluting session_children.
        assert!(
            backend
                .session_page_with_mode(&project, "/trial", None, false)
                .await
                .is_err()
        );
        let children_after_err = backend.session_children(&project, "ses_root");
        assert_eq!(
            children_after_err
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            vec!["ses_child_new", "ses_child_old"]
        );
    });
}

#[test]
fn filter_sessions_handles_over_128_worktrees_and_verifies_403_before_skipping() {
    run(async {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let scanned_dirs = Arc::new(AtomicUsize::new(0));
        let scanned_srv = scanned_dirs.clone();
        let cached_wt_calls = Arc::new(AtomicUsize::new(0));
        let cached_wt_srv = cached_wt_calls.clone();
        let fresh_wt_calls = Arc::new(AtomicUsize::new(0));
        let fresh_wt_srv = fresh_wt_calls.clone();
        let fresh_mode = Arc::new(AtomicUsize::new(0)); // 0=removed+git, 1=still_listed+git, 2=missing_git
        let fresh_mode_srv = fresh_mode.clone();
        let worker = thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut socket) = incoming else {
                    break;
                };
                let _ = socket.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 8192];
                let n = socket.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let head = String::from_utf8_lossy(&buf[..n]);
                let first = head.lines().next().unwrap_or("");
                let (status, body) =
                    if first.starts_with("GET /api/workspaces/workspace/worktrees?fresh=true ") {
                        fresh_wt_srv.fetch_add(1, Ordering::SeqCst);
                        match fresh_mode_srv.load(Ordering::SeqCst) {
                            2 => (
                                "200 OK",
                                json!({
                                    "gitAvailable": false,
                                    "worktrees": [{"directory": "/repo", "directoryOnly": true}]
                                })
                                .to_string(),
                            ),
                            mode => {
                                let mut trees = vec![json!({"directory": "/repo"})];
                                for i in 1..220 {
                                    if i == 50 && mode == 0 {
                                        continue;
                                    }
                                    trees.push(json!({"directory": format!("/repo/.wt/{i}")}));
                                }
                                (
                                    "200 OK",
                                    json!({"isGitRepo": true, "worktrees": trees}).to_string(),
                                )
                            }
                        }
                    } else if first.starts_with("GET /api/workspaces/workspace/worktrees ") {
                        // Cached display read ALWAYS still includes `/repo/.wt/50` to prove 403
                        // confirmation must issue `?fresh=true` instead of reusing the display cache.
                        cached_wt_srv.fetch_add(1, Ordering::SeqCst);
                        let mut trees = vec![json!({"directory": "/repo"})];
                        for i in 1..220 {
                            trees.push(json!({"directory": format!("/repo/.wt/{i}")}));
                        }
                        (
                            "200 OK",
                            json!({"isGitRepo": true, "worktrees": trees}).to_string(),
                        )
                    } else if first.starts_with("GET /workspaces/workspace/instance/api/session?") {
                        scanned_srv.fetch_add(1, Ordering::SeqCst);
                        if first.contains("directory=%2Frepo%2F.wt%2F50&") {
                            (
                                "403 Forbidden",
                                json!({"error": "Location unavailable"}).to_string(),
                            )
                        } else if first.contains("directory=%2Frepo%2F.wt%2F180&") {
                            (
                                "200 OK",
                                json!({
                                    "data": [{
                                        "id": "ses_m12",
                                        "title": "M#12",
                                        "location": {"directory": "/repo/.wt/180"},
                                        "time": {"updated": 100}
                                    }],
                                    "cursor": {}
                                })
                                .to_string(),
                            )
                        } else {
                            ("200 OK", json!({"data": [], "cursor": {}}).to_string())
                        }
                    } else {
                        ("404 Not Found", json!({"error": "unexpected"}).to_string())
                    };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes());
            }
        });

        let backend = Backend::connect(&format!("http://{addr}"), "")
            .await
            .unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/repo".into(),
            temporary: false,
        };
        // 1. Genuinely removed linked worktree (absent on authoritative `isGitRepo: true` `?fresh=true`) is skipped.
        let page = backend
            .filter_sessions(&project, Some("M#12"), None, None, None)
            .await
            .expect("220 worktrees must not be rejected");
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0].session.id, "ses_m12");
        assert!(page.next.is_none());
        assert_eq!(scanned_dirs.load(Ordering::SeqCst), 220);
        assert_eq!(cached_wt_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            fresh_wt_calls.load(Ordering::SeqCst),
            1,
            "403 confirmation must issue an authoritative ?fresh=true worktree read"
        );

        // 2. If a 403 worktree is STILL present in `?fresh=true` inventory, fail instead of silently skipping.
        fresh_mode.store(1, Ordering::SeqCst);
        let err = backend
            .filter_sessions(&project, Some("M#12"), None, None, None)
            .await
            .err()
            .expect(
                "403 on still-owned worktree must fail search rather than silently dropping it",
            );
        assert!(err.is::<crate::catalog::LocationUnavailable>());
        assert_eq!(fresh_wt_calls.load(Ordering::SeqCst), 2);

        // 3. If `?fresh=true` returns an inconclusive non-Git/missing-Git response, preserve the 403.
        fresh_mode.store(2, Ordering::SeqCst);
        let err = backend
            .filter_sessions(&project, Some("M#12"), None, None, None)
            .await
            .err()
            .expect("inconclusive gitAvailable=false inventory must not swallow a 403");
        assert!(err.is::<crate::catalog::LocationUnavailable>());
        assert_eq!(fresh_wt_calls.load(Ordering::SeqCst), 3);

        stop.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(addr);
        let _ = worker.join();
    });
}

#[test]
fn active_sessions_reads_running_ids_and_excludes_schedule_carriers() {
    run(async {
        let server = Server::start(vec![
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_android": {},
                        "ses_cn_schedule_carrier": {}
                    },
                    "nextCursor": "opaque-tok-1"
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1&after=opaque-tok-1",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_m12": { "type": "running" }
                    }
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_early": {}
                    },
                    "incomplete": true,
                    "nextCursor": "opaque-tok-2"
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1&after=opaque-tok-2",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_late": {}
                    }
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_page1": {}
                    },
                    "nextCursor": "opaque-tok-3"
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1&after=opaque-tok-3",
                None,
                503,
                json!({ "error": "temporary" }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1&after=opaque-tok-3",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_page2": {}
                    }
                }),
            ),
            // Unacknowledged response (e.g. TS proxy that ignores `?paginated=1`) stays positive-only.
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1",
                None,
                200,
                json!({
                    "data": {
                        "ses_legacy_proxy": {}
                    }
                }),
            ),
            // Malformed `nextCursor` (empty string) must never look terminal/complete.
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_empty_cursor": {}
                    },
                    "nextCursor": ""
                }),
            ),
            // Malformed `nextCursor` (wrong type) must never look terminal/complete.
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_bad_cursor_type": {}
                    },
                    "nextCursor": 123
                }),
            ),
            // Malformed `incomplete` field must never look complete.
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_bad_incomplete": {}
                    },
                    "incomplete": "yes"
                }),
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        let active = backend.active_sessions(&project).await.unwrap();
        assert!(active.complete);
        assert!(active.next_cursor.is_none());
        assert!(!active.had_unresolved);
        assert!(active.ids.contains("ses_m12"));
        assert!(active.ids.contains("ses_android"));
        assert!(!active.ids.contains("ses_cn_schedule_carrier"));
        assert_eq!(active.ids.len(), 2);

        let partial = backend.active_sessions(&project).await.unwrap();
        assert!(
            !partial.complete,
            "unresolved ownership on an early page must not be erased by a clean final page"
        );
        assert!(partial.had_unresolved);
        assert!(partial.next_cursor.is_none());
        assert!(partial.ids.contains("ses_early"));
        assert!(partial.ids.contains("ses_late"));
        assert_eq!(partial.ids.len(), 2);

        // When a later page fails transiently, preserve its cursor so the caller resumes
        // instead of restarting from page 1.
        let interrupted = backend.active_sessions(&project).await.unwrap();
        assert!(!interrupted.complete);
        assert!(!interrupted.had_unresolved);
        assert_eq!(interrupted.next_cursor.as_deref(), Some("opaque-tok-3"));
        assert!(interrupted.ids.contains("ses_page1"));

        let resumed = backend
            .active_sessions_from(&project, interrupted.next_cursor.as_deref())
            .await
            .unwrap();
        assert!(resumed.complete);
        assert!(resumed.next_cursor.is_none());
        assert!(resumed.ids.contains("ses_page2"));

        let unacked = backend.active_sessions(&project).await.unwrap();
        assert!(
            !unacked.complete,
            "unacknowledged proxy response must stay positive-only"
        );
        assert!(unacked.had_unresolved);
        assert!(unacked.next_cursor.is_none());
        assert!(unacked.ids.contains("ses_legacy_proxy"));

        let empty_cursor = backend.active_sessions(&project).await.unwrap();
        assert!(
            !empty_cursor.complete,
            "empty nextCursor must not look terminal"
        );
        assert!(empty_cursor.had_unresolved);
        assert!(empty_cursor.next_cursor.is_none());
        assert!(empty_cursor.ids.contains("ses_empty_cursor"));

        let bad_cursor = backend.active_sessions(&project).await.unwrap();
        assert!(
            !bad_cursor.complete,
            "non-string nextCursor must not look terminal"
        );
        assert!(bad_cursor.had_unresolved);
        assert!(bad_cursor.next_cursor.is_none());
        assert!(bad_cursor.ids.contains("ses_bad_cursor_type"));

        let bad_incomplete = backend.active_sessions(&project).await.unwrap();
        assert!(
            !bad_incomplete.complete,
            "non-boolean incomplete must not look complete"
        );
        assert!(bad_incomplete.had_unresolved);
        assert!(bad_incomplete.next_cursor.is_none());
        assert!(bad_incomplete.ids.contains("ses_bad_incomplete"));
    });
}
