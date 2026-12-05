use super::{
    tests::{manifest, zip},
    *,
};
use crate::{auth, files::watch::Watches, settings};
use axum::{Json, Router, routing::get};
use reqwest::Client;
use std::{fs, path::PathBuf};
use tokio::{net::TcpListener, task::JoinHandle};
use tokio_util::sync::CancellationToken;

struct TestServer {
    address: String,
    task: JoinHandle<()>,
}

impl TestServer {
    async fn start(router: Router) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { address, task }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Profile(PathBuf);

impl Profile {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("cn-script-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(dir.join("panel-extensions/notes")).unwrap();
        Self(dir)
    }

    fn app(&self) -> Shared {
        let auth = auth::Auth::new(auth::Settings {
            username: "test".into(),
            password: None,
            file: None,
            cookie: "script_test".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let settings = settings::Settings::new(settings::document::Location::resolve(
            self.0.join("config.yaml").to_str().unwrap(),
        ));
        let (tx, _) = tokio::sync::mpsc::channel(1);
        Arc::new(App::new(
            auth,
            0,
            self.0.clone(),
            self.0.clone(),
            false,
            settings,
            Value::Null,
            opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
            PathBuf::new(),
            None,
            Watches::new(tx),
        ))
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn zip_package(module: &str) -> Vec<u8> {
    zip(&[("manifest.json", &manifest(r#"["session.context"]"#)), ("init.js", module)])
}

async fn reply(request: reqwest::RequestBuilder, expected: Status) -> Value {
    let response = request.send().await.unwrap();
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    assert_eq!(status, expected, "{body}");
    body
}

fn vetted(router: axum::Router<Shared>, app: Shared) -> Router {
    router.layer(Extension(Principal(CancellationToken::new()))).with_state(app)
}

#[tokio::test]
async fn zip_inspection_is_read_only_and_install_needs_consent_and_the_observed_digest() {
    let profile = Profile::new();
    let server = TestServer::start(vetted(routes(), profile.app())).await;
    let url = format!("{}/api/panel-scripts", server.address);
    let inspect = format!("{url}/inspect");
    let client = Client::new();
    let first = zip_package("return 1");
    let preview =
        reply(client.post(&inspect).json(&json!({"archiveBase64":STANDARD.encode(&first)})), Status::OK).await;
    assert_eq!(preview["manifest"]["id"], "neuralnomads.design");
    assert_eq!(preview["digest"], format!("{:x}", Sha256::digest(&first)));
    assert_eq!(reply(client.get(&url), Status::OK).await, json!([]));

    let install = |bytes: &[u8], reviewed: &Value, installed: Value, acknowledged| {
        client.post(&url).json(&json!({
            "archiveBase64": STANDARD.encode(bytes),
            "digest": reviewed["digest"],
            "installed": installed,
            "acknowledged": acknowledged,
        }))
    };
    reply(install(&first, &preview, Value::Null, false), Status::BAD_REQUEST).await;
    let second = zip_package("return 2");
    reply(install(&second, &preview, Value::Null, true), Status::CONFLICT).await;
    assert_eq!(reply(client.get(&url), Status::OK).await, json!([]));
    reply(install(&first, &preview, Value::Null, true), Status::OK).await;
    assert_eq!(reply(client.get(&url), Status::OK).await[0]["enabled"], false);
    reply(
        client.patch(format!("{url}/neuralnomads.design")).json(&json!({
            "digest": preview["digest"], "enabled": true,
        })),
        Status::OK,
    )
    .await;
    // A competing installation of the very same ZIP cannot settle a review of a first install.
    reply(install(&first, &preview, Value::Null, true), Status::CONFLICT).await;
    let rows = reply(client.get(&url), Status::OK).await;
    assert_eq!(rows[0]["enabled"], true);
    let replacement =
        reply(client.post(&inspect).json(&json!({"archiveBase64":STANDARD.encode(&second)})), Status::OK).await;
    reply(install(&second, &replacement, Value::Null, true), Status::CONFLICT).await;
    assert_eq!(reply(client.get(&url), Status::OK).await, rows);
    reply(install(&second, &replacement, preview["digest"].clone(), true), Status::OK).await;
    let replaced = reply(client.get(&url), Status::OK).await;
    assert_eq!(replaced[0]["digest"], replacement["digest"]);
    assert_eq!(replaced[0]["enabled"], false);
}

#[tokio::test]
async fn invalid_zip_paths_and_manifests_and_both_size_budgets_are_refused() {
    let profile = Profile::new();
    let server = TestServer::start(vetted(routes(), profile.app())).await;
    let client = Client::new();
    let inspect = |bytes: Vec<u8>| {
        client
            .post(format!("{}/api/panel-scripts/inspect", server.address))
            .json(&json!({"archiveBase64": STANDARD.encode(bytes)}))
    };
    let valid = manifest(r#"["session.context"]"#);
    for path in ["../bad.js", r"a\bad.js", "/bad.js", "C:/bad.js"] {
        let body = reply(
            inspect(zip(&[("manifest.json", &valid), ("init.js", "module.exports = 1;"), (path, "")])),
            Status::BAD_REQUEST,
        )
        .await;
        assert_eq!(body["error"], "panel-extension-invalid");
    }
    reply(inspect(b"not a zip".to_vec()), Status::BAD_REQUEST).await;
    let broken =
        reply(inspect(zip(&[("manifest.json", "{"), ("init.js", "module.exports = 1;")])), Status::BAD_REQUEST).await;
    assert_eq!(broken["error"], "panel-extension-manifest");
    reply(inspect(vec![0; ZIP_LIMIT + 1]), Status::PAYLOAD_TOO_LARGE).await;
    let compressed = zip(&[
        ("manifest.json", &valid),
        ("init.js", &"a".repeat(ZIP_LIMIT / 2)),
        ("more.js", &"b".repeat(ZIP_LIMIT / 2)),
    ]);
    assert!(compressed.len() < ZIP_LIMIT);
    reply(inspect(compressed), Status::PAYLOAD_TOO_LARGE).await;
}

#[tokio::test]
async fn solid_counterpart_install_preserves_both_solid_stores_and_never_adopts_legacy_grants() {
    let profile = Profile::new();
    let solid_path = profile.0.join("panel-extensions/installed.json");
    let rust_path = profile.0.join("panel-extensions.json");
    let notes = profile.0.join("panel-extensions/notes/data");
    let design: Value = serde_json::from_str(&manifest(r#"["session.context"]"#)).unwrap();
    let mut legacy_design = design.clone();
    legacy_design["apiVersion"] = json!(4);
    legacy_design["permissions"] = json!(["session.context", "session.images.read", "panel.notes"]);
    let mut legacy_other = design.clone();
    legacy_other["id"] = json!("neuralnomads.other");
    let legacy_digest = "a".repeat(64);
    let doc = json!({"version":1,"records":[
        {"manifest": legacy_design, "digest": legacy_digest, "html":"SECRET DESIGN HTML", "global":true,
         "preferences":{"layout":"wide"}, "notes":"2a6185f3-c3f8-43db-a7bd-301e0cbdf293"},
    ]})
    .to_string();
    let rust_doc = json!({"version":1,"records":[
        {"manifest": legacy_other, "digest":"b".repeat(64), "html":"SECRET OTHER HTML", "global":true}
    ]})
    .to_string();
    fs::write(&solid_path, &doc).unwrap();
    fs::write(&rust_path, &rust_doc).unwrap();
    fs::write(&notes, "kept").unwrap();

    let bytes = zip_package("return 1");
    let exact = format!("{:x}", Sha256::digest(&bytes));
    let index =
        json!({"extensions":[{"manifest": design, "digest":exact, "release":{"tag":"v1","asset":"design.zip"}}]});
    let catalogue = TestServer::start(
        Router::new()
            .route(
                "/catalog.json",
                get({
                    let index = index.clone();
                    move || async { Json(index) }
                }),
            )
            .route("/releases/v1/design.zip", get(move || async { bytes })),
    )
    .await;
    let source = CatalogueSource {
        index: format!("{}/catalog.json", catalogue.address).into(),
        releases: format!("{}/releases", catalogue.address).into(),
    };
    let server = TestServer::start(vetted(routes_from(source), profile.app())).await;
    let url = format!("{}/api/panel-scripts", server.address);
    let client = Client::new();
    let solid = || client.get(format!("{url}/solid"));
    let listed = reply(solid(), Status::OK).await;
    assert_eq!(listed.as_array().unwrap().len(), 2);
    assert_eq!(listed[0]["id"], "neuralnomads.design");
    assert_eq!(listed[1]["id"], "neuralnomads.other");
    assert!(!listed.to_string().contains("SECRET"));
    assert!(listed[0]["permissions"].is_null() && listed[0]["preferences"].is_null());
    let offered = reply(client.get(format!("{url}/catalog")), Status::OK).await;
    assert_eq!(offered.as_array().unwrap().len(), 1);
    assert_eq!(offered[0]["manifest"]["id"], listed[0]["id"]);
    assert_eq!(reply(client.get(&url), Status::OK).await, json!([]));
    let adopt = |id: &Value, solid_digest: &str, acknowledged| {
        client.post(format!("{url}/catalog/install")).json(&json!({
            "id": id, "digest": exact, "manifest": design, "installed": null,
            "acknowledged": acknowledged, "solidDigest": solid_digest,
        }))
    };
    reply(adopt(&listed[0]["id"], &legacy_digest, false), Status::BAD_REQUEST).await;
    reply(adopt(&listed[0]["id"], &"c".repeat(64), true), Status::CONFLICT).await;
    reply(adopt(&listed[1]["id"], &"b".repeat(64), true), Status::NOT_FOUND).await;
    reply(adopt(&listed[0]["id"], &legacy_digest, true), Status::OK).await;
    let installed = reply(client.get(&url), Status::OK).await;
    assert_eq!(installed[0]["enabled"], false);
    assert_eq!(installed[0]["manifest"]["permissions"], json!(["session.context"]));
    assert_eq!(reply(solid(), Status::OK).await, json!([listed[1]]));
    assert_eq!(fs::read_to_string(solid_path).unwrap(), doc);
    assert_eq!(fs::read_to_string(rust_path).unwrap(), rust_doc);
    assert_eq!(fs::read_to_string(notes).unwrap(), "kept");
}

#[tokio::test]
async fn legacy_luau_store_entries_are_ignored_without_blocking_install() {
    let profile = Profile::new();
    let legacy_digest = "a".repeat(64);
    let legacy_manifest: Value = serde_json::from_str(&manifest(r#"["session.context"]"#)).unwrap();
    fs::write(
        profile.0.join("panel-scripts.json"),
        json!({
            "version": 1,
            "records": [{
                "manifest": legacy_manifest,
                "files": { "init.luau": "return {}" },
                "digest": legacy_digest,
                "enabled": true,
            }]
        })
        .to_string(),
    )
    .unwrap();
    let server = TestServer::start(vetted(routes(), profile.app())).await;
    let url = format!("{}/api/panel-scripts", server.address);
    let client = Client::new();
    assert_eq!(reply(client.get(&url), Status::OK).await, json!([]));

    let bytes = zip_package("module.exports = {};");
    let preview = reply(
        client.post(format!("{url}/inspect")).json(&json!({"archiveBase64": STANDARD.encode(&bytes)})),
        Status::OK,
    )
    .await;
    reply(
        client.post(&url).json(&json!({
            "archiveBase64": STANDARD.encode(&bytes),
            "digest": preview["digest"],
            "installed": null,
            "acknowledged": true,
        })),
        Status::OK,
    )
    .await;
    let rows = reply(client.get(&url), Status::OK).await;
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["digest"], preview["digest"]);
}

/// A package this version cannot run (installed by a newer one, say) hides itself and is kept as
/// it is: it never takes the others down with it.
#[tokio::test]
async fn a_package_this_version_cannot_read_neither_blocks_the_others_nor_is_lost() {
    let profile = Profile::new();
    let mut newer: Value = serde_json::from_str(&manifest(r#"["session.context","future.permission"]"#)).unwrap();
    newer["id"] = json!("neuralnomads.newer");
    let unreadable = json!({"manifest": newer, "files": {"init.js": "module.exports = {};"}, "digest": "a".repeat(64),
        "enabled": true, "preferences": {"kept": true}});
    let path = profile.0.join("panel-scripts.json");
    fs::write(&path, json!({"version": 1, "records": [unreadable]}).to_string()).unwrap();
    let server = TestServer::start(vetted(routes(), profile.app())).await;
    let url = format!("{}/api/panel-scripts", server.address);
    let client = Client::new();
    assert_eq!(reply(client.get(&url), Status::OK).await, json!([]));

    let bytes = zip(&[
        ("manifest.json", &manifest(r#"["session.context","panel.preferences"]"#)),
        ("init.js", "module.exports = {};"),
    ]);
    let exact = format!("{:x}", Sha256::digest(&bytes));
    let install =
        json!({"archiveBase64": STANDARD.encode(&bytes), "digest": exact, "installed": null, "acknowledged": true});
    reply(client.post(&url).json(&install), Status::OK).await;
    reply(
        client.patch(format!("{url}/neuralnomads.design")).json(&json!({"digest": exact, "enabled": true})),
        Status::OK,
    )
    .await;
    let set = json!({"instanceId": "any", "digest": exact, "method": "preferences.set", "input": {"columns": 3}});
    assert_eq!(reply(client.post(format!("{url}/neuralnomads.design/call")).json(&set), Status::OK).await, "saved");
    let rows = reply(client.get(&url), Status::OK).await;
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["digest"], exact);
    let stored: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert!(stored["records"].as_array().unwrap().contains(&unreadable), "{stored}");
}
