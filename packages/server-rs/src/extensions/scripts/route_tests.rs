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
async fn an_enabled_package_lends_its_agents_to_the_lease_but_never_to_its_panel() {
    let profile = Profile::new();
    let app = profile.app();
    let server = TestServer::start(vetted(routes(), app.clone())).await;
    let url = format!("{}/api/panel-scripts", server.address);
    let client = Client::new();
    let agent = "---\ndescription: Designs\n---\nSystem";
    let bytes = zip(&[
        ("manifest.json", &manifest(r#"["session.context","opencode.agents"]"#)),
        ("init.js", "module.exports = {};"),
        ("opencode/agents/design.md", agent),
        ("opencode/NOTICE.md", "Notice"),
    ]);
    let exact = format!("{:x}", Sha256::digest(&bytes));
    let install =
        json!({"archiveBase64": STANDARD.encode(&bytes), "digest": exact, "installed": null, "acknowledged": true});
    reply(client.post(&url).json(&install), Status::OK).await;
    assert_eq!(agents_lease(&app), "", "a disabled package lends nothing");
    let enable = |enabled: bool| {
        client.patch(format!("{url}/neuralnomads.design")).json(&json!({"digest": exact, "enabled": enabled}))
    };
    reply(enable(true), Status::OK).await;
    let lease: Value = serde_json::from_str(&agents_lease(&app)).unwrap();
    assert_eq!(lease, json!({"version": 1, "opencode": {"agents/design.md": agent}}));
    let sources = reply(client.get(format!("{url}/neuralnomads.design/sources?digest={exact}")), Status::OK).await;
    assert_eq!(sources, json!({"files": {"init.js": "module.exports = {};"}}));
    reply(enable(false), Status::OK).await;
    assert_eq!(agents_lease(&app), "");
}

#[tokio::test]
async fn the_catalogue_installs_its_exact_package_and_leaves_html_extensions_alone() {
    let profile = Profile::new();
    let html_path = profile.0.join("panel-extensions.json");
    let notes = profile.0.join("panel-extensions/notes/data");
    let design: Value = serde_json::from_str(&manifest(r#"["session.context"]"#)).unwrap();
    let mut html_design = design.clone();
    html_design["apiVersion"] = json!(4);
    html_design["permissions"] = json!(["session.context", "session.images.read", "panel.notes"]);
    let html_doc = json!({"version":1,"records":[
        {"manifest": html_design, "digest": "a".repeat(64), "html":"HTML DESIGN", "global":true}
    ]})
    .to_string();
    fs::write(&html_path, &html_doc).unwrap();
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
    let offered = reply(client.get(format!("{url}/catalog")), Status::OK).await;
    assert_eq!(offered.as_array().unwrap().len(), 1);
    assert_eq!(reply(client.get(&url), Status::OK).await, json!([]));
    let install = |digest: &str, acknowledged| {
        client.post(format!("{url}/catalog/install")).json(&json!({
            "id": "neuralnomads.design", "digest": digest, "manifest": design, "installed": null,
            "acknowledged": acknowledged,
        }))
    };
    reply(install(&exact, false), Status::BAD_REQUEST).await;
    reply(install(&"c".repeat(64), true), Status::CONFLICT).await;
    reply(install(&exact, true), Status::OK).await;
    let installed = reply(client.get(&url), Status::OK).await;
    assert_eq!(installed[0]["enabled"], false);
    assert_eq!(installed[0]["manifest"]["permissions"], json!(["session.context"]));
    assert!(!client.get(format!("{url}/solid")).send().await.unwrap().status().is_success());
    assert_eq!(fs::read_to_string(html_path).unwrap(), html_doc);
    assert_eq!(fs::read_to_string(notes).unwrap(), "kept");
}

#[tokio::test]
async fn a_full_note_fits_through_the_call_endpoint_even_with_json_escapes() {
    let profile = Profile::new();
    let app = profile.app();
    let request = |method: &str, size: usize| {
        let body = json!({
            "instanceId": "test", "digest": "a".repeat(64), "method": method,
            "sessionID": "ses_test", "input": {"text": "\u{0}".repeat(size), "revision": 0}
        });
        Request::builder()
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap()
    };
    let status = |method, size| {
        call(
            State(app.clone()),
            Extension(Principal(CancellationToken::new())),
            Path("missing".into()),
            request(method, size),
        )
    };
    // Let the request reach the package lookup rather than rejecting a valid note at the door.
    assert_eq!(status("notes.set", 32 * 1024).await.status(), Status::NOT_FOUND);
    assert_eq!(status("notes.get", 32 * 1024).await.status(), Status::PAYLOAD_TOO_LARGE);
    assert_eq!(status("notes.set", 64 * 1024).await.status(), Status::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn disabling_a_package_keeps_its_notes_and_removing_it_deletes_them() {
    let profile = Profile::new();
    let app = profile.app();
    let server = TestServer::start(vetted(routes(), app.clone())).await;
    let url = format!("{}/api/panel-scripts", server.address);
    let client = Client::new();
    let bytes = zip(&[
        ("manifest.json", &manifest(r#"["session.context","panel.notes"]"#)),
        ("init.js", "module.exports = {};"),
    ]);
    let exact = format!("{:x}", Sha256::digest(&bytes));
    let install =
        json!({"archiveBase64": STANDARD.encode(&bytes), "digest": exact, "installed": null, "acknowledged": true});
    reply(client.post(&url).json(&install), Status::OK).await;
    let folder = crate::extensions::script_notes::folder(&app, "neuralnomads.design");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(format!("{}.json", "a".repeat(64))), "{}").unwrap();
    let change = |body: Value| client.request(Method::PATCH, format!("{url}/neuralnomads.design")).json(&body);
    reply(change(json!({"digest": exact, "enabled": true})), Status::OK).await;
    reply(change(json!({"digest": exact, "enabled": false})), Status::OK).await;
    assert!(folder.exists(), "disabling keeps the notes");
    reply(client.delete(format!("{url}/neuralnomads.design")).json(&json!({"digest": exact})), Status::OK).await;
    assert!(!folder.exists(), "removing deletes them");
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
