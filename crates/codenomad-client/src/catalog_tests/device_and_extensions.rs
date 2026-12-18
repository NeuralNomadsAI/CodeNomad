use super::{Server, reply, run};
use crate::backend::Backend;
use serde_json::{Value, json};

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
