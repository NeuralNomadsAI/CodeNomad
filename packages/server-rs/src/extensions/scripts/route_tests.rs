use super::super::ZIP_LIMIT;
use super::{
    call::call,
    catalog::CatalogueSource,
    package::archive,
    routes, routes_from,
    store::{STORE, STORE_CACHE, STORE_LOCK, agents_lease, store},
    tests::{manifest, zip},
};
use crate::{
    App, Shared, Workspace,
    auth::{self, Principal},
    files::watch::Watches,
    opencode, settings,
};
use axum::{
    Extension, Json, Router,
    extract::{Path, Request, State},
    http::{Method, StatusCode as Status},
    response::IntoResponse,
    routing::get,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::Client;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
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
        let dir = crate::shared::test_dir("script-test");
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
        client.post(&url).query(&[("enableByDefault", true)]).json(&json!({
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
    assert_eq!(reply(install(&first, &preview, Value::Null, true), Status::OK).await["activationHandled"], true);
    assert_eq!(reply(client.get(&url), Status::OK).await[0]["enabled"], true);
    let toggle = |package: &Value, enabled: bool| {
        client.patch(format!("{url}/neuralnomads.design")).json(&json!({
            "digest": package["digest"], "enabled": enabled,
        }))
    };
    reply(toggle(&preview, false), Status::OK).await;
    // A competing installation of the very same ZIP cannot settle a review of a first install.
    reply(install(&first, &preview, Value::Null, true), Status::CONFLICT).await;
    let rows = reply(client.get(&url), Status::OK).await;
    assert_eq!(rows[0]["enabled"], false);
    let replacement =
        reply(client.post(&inspect).json(&json!({"archiveBase64":STANDARD.encode(&second)})), Status::OK).await;
    reply(install(&second, &replacement, Value::Null, true), Status::CONFLICT).await;
    assert_eq!(reply(client.get(&url), Status::OK).await, rows);
    reply(install(&second, &replacement, preview["digest"].clone(), true), Status::OK).await;
    let replaced = reply(client.get(&url), Status::OK).await;
    assert_eq!(replaced[0]["digest"], replacement["digest"]);
    assert_eq!(replaced[0]["enabled"], false);
    reply(toggle(&replacement, true), Status::OK).await;
    reply(install(&first, &preview, replacement["digest"].clone(), true), Status::OK).await;
    assert_eq!(reply(client.get(&url), Status::OK).await[0]["enabled"], true);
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
        client.post(format!("{url}/catalog/install?enableByDefault=true")).json(&json!({
            "id": "neuralnomads.design", "digest": digest, "manifest": design, "installed": null,
            "acknowledged": acknowledged,
        }))
    };
    reply(install(&exact, false), Status::BAD_REQUEST).await;
    reply(install(&"c".repeat(64), true), Status::CONFLICT).await;
    reply(install(&exact, true), Status::OK).await;
    let installed = reply(client.get(&url), Status::OK).await;
    assert_eq!(installed[0]["enabled"], true);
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

impl Profile {
    fn app_with_opencode(&self, addr: std::net::SocketAddr) -> (Shared, String) {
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
        let app = Arc::new(App::new(
            auth,
            0,
            self.0.clone(),
            self.0.clone(),
            false,
            settings,
            Value::Null,
            opencode::Native::test_connection(addr),
            PathBuf::new(),
            None,
            Watches::new(tx),
        ));
        let ws_id = uuid::Uuid::new_v4();
        let now = crate::now();
        app.inner.lock().unwrap().workspaces.push(Workspace {
            id: ws_id,
            request_id: None,
            path: self.0.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{ws_id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: now.clone(),
            updated_at: now,
            location: json!({ "directory": self.0.to_string_lossy() }),
            temporary: None,
        });
        (app, ws_id.to_string())
    }
}

#[tokio::test]
async fn notes_open_on_unnoted_session_skips_opencode_lookup() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let opencode_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let opencode_addr = opencode_listener.local_addr().unwrap();
    let opencode_router = Router::new().route(
        "/api/session/{id}",
        get(move |Path(_id): Path<String>| {
            let hits = hits_clone.clone();
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                Status::NOT_FOUND
            }
        }),
    );
    let _opencode_task = tokio::spawn(async move { axum::serve(opencode_listener, opencode_router).await.unwrap() });

    let profile = Profile::new();
    let (app, ws_id) = profile.app_with_opencode(opencode_addr);
    let server = TestServer::start(vetted(routes(), app.clone())).await;
    let url = format!("{}/api/panel-scripts", server.address);
    let client = Client::new();

    let bytes = zip(&[
        ("manifest.json", &manifest(r#"["session.context","panel.notes"]"#)),
        ("init.js", "module.exports = {};"),
    ]);
    let exact = format!("{:x}", Sha256::digest(&bytes));
    reply(
        client.post(&url).json(&json!({
            "archiveBase64": STANDARD.encode(&bytes),
            "digest": exact,
            "installed": null,
            "acknowledged": true,
        })),
        Status::OK,
    )
    .await;
    reply(
        client.patch(format!("{url}/neuralnomads.design")).json(&json!({"digest": exact, "enabled": true})),
        Status::OK,
    )
    .await;

    let res = reply(
        client.post(format!("{url}/neuralnomads.design/call")).json(&json!({
            "instanceId": ws_id,
            "digest": exact,
            "method": "notes.open",
            "input": "ses_unnoted",
        })),
        Status::OK,
    )
    .await;
    assert_eq!(res, json!({"opened": false}));
    assert_eq!(hits.load(Ordering::SeqCst), 0, "unnoted session should not trigger an OpenCode lookup");
}

#[tokio::test]
async fn notes_list_checks_orphans_concurrently_in_order() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let in_flight_clone = in_flight.clone();
    let max_clone = max_in_flight.clone();

    let profile = Profile::new();
    let dir_str = profile.0.to_string_lossy().into_owned();
    let opencode_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let opencode_addr = opencode_listener.local_addr().unwrap();
    let opencode_router = Router::new().route(
        "/api/session/{id}",
        get(move |Path(id): Path<String>| {
            let in_flight = in_flight_clone.clone();
            let max_in_flight = max_clone.clone();
            let dir_str = dir_str.clone();
            async move {
                let current = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                max_in_flight.fetch_max(current, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(40)).await;
                in_flight.fetch_sub(1, Ordering::SeqCst);
                let odd =
                    id.strip_prefix("ses_note_").and_then(|s| s.parse::<usize>().ok()).is_some_and(|n| n % 2 == 1);
                if odd {
                    (
                        Status::NOT_FOUND,
                        Json(json!({"_tag": "SessionNotFoundError", "sessionID": id, "message": "Session not found"})),
                    )
                        .into_response()
                } else {
                    Json(json!({"id": id, "title": "T", "location": {"directory": dir_str}})).into_response()
                }
            }
        }),
    );
    let _opencode_task = tokio::spawn(async move { axum::serve(opencode_listener, opencode_router).await.unwrap() });

    let (app, ws_id) = profile.app_with_opencode(opencode_addr);
    let server = TestServer::start(vetted(routes(), app.clone())).await;
    let url = format!("{}/api/panel-scripts", server.address);
    let client = Client::new();

    let bytes = zip(&[
        ("manifest.json", &manifest(r#"["session.context","panel.notes"]"#)),
        ("init.js", "module.exports = {};"),
    ]);
    let exact = format!("{:x}", Sha256::digest(&bytes));
    reply(
        client.post(&url).json(&json!({
            "archiveBase64": STANDARD.encode(&bytes),
            "digest": exact,
            "installed": null,
            "acknowledged": true,
        })),
        Status::OK,
    )
    .await;
    reply(
        client.patch(format!("{url}/neuralnomads.design")).json(&json!({"digest": exact, "enabled": true})),
        Status::OK,
    )
    .await;

    let project = crate::memory::identity::resolve(&profile.0.to_string_lossy()).await.unwrap();
    let folder = crate::extensions::script_notes::folder(&app, "neuralnomads.design");
    fs::create_dir_all(&folder).unwrap();
    let notes_entries: Vec<Value> = (0..8usize)
        .map(|i| {
            json!({
                "sessionID": format!("ses_note_{i}"),
                "title": format!("Title {i}"),
                "text": format!("Body {i}"),
                "revision": i + 1,
                "updated": 1000 + i,
            })
        })
        .collect();
    fs::write(
        folder.join(format!("{project}.json")),
        json!({"version": 1, "revision": 8, "notes": notes_entries}).to_string(),
    )
    .unwrap();

    let res = reply(
        client.post(format!("{url}/neuralnomads.design/call")).json(&json!({
            "instanceId": ws_id,
            "digest": exact,
            "method": "notes.list",
        })),
        Status::OK,
    )
    .await;
    let listed = res["notes"].as_array().unwrap();
    assert_eq!(listed.len(), 8);
    for (idx, item) in listed.iter().enumerate() {
        let expected_n = 7 - idx;
        assert_eq!(item["sessionID"], format!("ses_note_{expected_n}"));
        assert_eq!(item["orphan"], expected_n % 2 == 1);
    }
    assert!(
        max_in_flight.load(Ordering::SeqCst) >= 2,
        "notes.list should probe orphan status concurrently, saw max_in_flight={}",
        max_in_flight.load(Ordering::SeqCst)
    );
}

#[tokio::test]
async fn integration_install_preserves_the_installed_panel_when_agent_files_are_missing() {
    let profile = Profile::new();
    let mut previous = archive(zip_package("module.exports = {};")).unwrap();
    previous.enabled = true;
    let old_digest = previous.digest.clone();
    let manifest: Value = serde_json::from_str(&manifest(r#"["session.context","opencode.agents"]"#)).unwrap();
    let bundle = json!({"manifest":manifest,"files":{"init.js":"module.exports = {};"}});
    // The client reviewed this exact bundle before the server validated the agent files.
    let digest = "60033f4bf8da8dcc1c0fc7d6e149d1f0f34311eca96034dcf985cd484154b7ef";
    let native = TestServer::start(Router::new().route(
        "/api/rpc/neuralnomads.design/panelBundle",
        axum::routing::post(move || {
            let body = Json(json!({"output":bundle}));
            async move { body }
        }),
    ))
    .await;
    let (app, ws_id) = profile.app_with_opencode(native.address.strip_prefix("http://").unwrap().parse().unwrap());
    store(&app, previous, None).unwrap();
    let server = TestServer::start(vetted(routes(), app)).await;
    let url = format!("{}/api/panel-scripts", server.address);
    let client = Client::builder().no_proxy().build().unwrap();
    let before = reply(client.get(&url), Status::OK).await;
    assert_eq!(before[0]["digest"], old_digest);
    let result = client
        .post(format!("{url}/integrations/install"))
        .json(&json!({
            "instanceId":ws_id, "integrationId":"neuralnomads.design", "id":"neuralnomads.design",
            "manifest":manifest, "digest":digest, "installed":old_digest, "acknowledged":true
        }))
        .send()
        .await
        .unwrap();
    let after = reply(client.get(&url), Status::OK).await;
    assert_eq!(after, before, "invalid replacement returned {}", result.status());
    assert!(result.status().is_client_error());
}

#[tokio::test]
async fn integration_install_times_out_when_bundle_body_stalls() {
    use axum::routing::post;
    let (headers_tx, headers_rx) = tokio::sync::oneshot::channel::<()>();
    let headers_tx = Arc::new(std::sync::Mutex::new(Some(headers_tx)));

    let opencode_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let opencode_addr = opencode_listener.local_addr().unwrap();
    let opencode_router = Router::new().route(
        "/api/rpc/neuralnomads.stall/panelBundle",
        post(move || {
            let headers_tx = headers_tx.clone();
            async move {
                let stream = async_stream::stream! {
                    yield Ok::<_, std::io::Error>(bytes::Bytes::from_static(b"{"));
                    if let Some(tx) = headers_tx.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                    std::future::pending::<()>().await;
                };
                axum::response::Response::builder()
                    .status(Status::OK)
                    .header("content-type", "application/json")
                    .body(axum::body::Body::from_stream(stream))
                    .unwrap()
            }
        }),
    );
    let _opencode_task = tokio::spawn(async move { axum::serve(opencode_listener, opencode_router).await.unwrap() });

    let profile = Profile::new();
    let (app, ws_id) = profile.app_with_opencode(opencode_addr);
    let manifest_val: Value = serde_json::from_str(&manifest(r#"["session.context"]"#)).unwrap();
    let body = json!({
        "instanceId": ws_id,
        "integrationId": "neuralnomads.stall",
        "id": "neuralnomads.design",
        "digest": "a".repeat(64),
        "manifest": manifest_val,
        "installed": null,
        "acknowledged": true,
    });
    let req = Request::builder()
        .method(Method::POST)
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();

    let started = std::time::Instant::now();
    let install_task = tokio::spawn(crate::extensions::scripts_integration::integration_install_with_timeout(
        app,
        Principal(CancellationToken::new()),
        req,
        Duration::from_millis(150),
    ));
    headers_rx.await.unwrap();
    let resp = tokio::time::timeout(Duration::from_secs(2), install_task)
        .await
        .expect("integration_install must time out when response body stalls")
        .unwrap();
    assert_eq!(resp.status(), Status::SERVICE_UNAVAILABLE);
    assert!(started.elapsed() >= Duration::from_millis(120), "timed out after headers, not before");
}

#[tokio::test]
async fn store_lock_waits_briefly_for_concurrent_writer_and_cache_sees_in_place_disk_edits() {
    let profile = Profile::new();
    let app = profile.app();
    let server = TestServer::start(vetted(routes(), app.clone())).await;
    let url = format!("{}/api/panel-scripts", server.address);
    let client = Client::new();

    let bytes = zip(&[
        ("manifest.json", &manifest(r#"["session.context","panel.preferences"]"#)),
        ("init.js", "module.exports = {};"),
    ]);
    let exact = format!("{:x}", Sha256::digest(&bytes));
    reply(
        client.post(&url).json(&json!({
            "archiveBase64": STANDARD.encode(&bytes),
            "digest": exact,
            "installed": null,
            "acknowledged": true,
        })),
        Status::OK,
    )
    .await;

    // Hold panel-scripts.lock for 120ms on a background thread while PATCH enables the panel.
    // Because locked mutations run on `spawn_blocking`, a concurrent GET must complete immediately
    // while PATCH is waiting on the lock, rather than stalling the single-threaded Tokio reactor.
    let lock_path = profile.0.join(STORE_LOCK);
    let lock_file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&lock_path).unwrap();
    lock_file.lock().unwrap();
    let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let released_clone = released.clone();
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        released_clone.store(true, std::sync::atomic::Ordering::SeqCst);
        drop(lock_file);
    });
    let patch_task = tokio::spawn({
        let client = client.clone();
        let patch_url = format!("{url}/neuralnomads.design");
        let exact = exact.clone();
        async move {
            reply(client.patch(patch_url).json(&json!({"digest": exact, "enabled": true})), Status::OK).await;
        }
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    let listed = reply(client.get(&url), Status::OK).await;
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert!(
        !released.load(std::sync::atomic::Ordering::SeqCst),
        "GET must complete on the async thread before the contended PATCH lock is released"
    );
    patch_task.await.unwrap();
    releaser.join().unwrap();

    // Populate the read cache via preferences.get.
    let get_prefs = json!({"instanceId": "any", "digest": exact, "method": "preferences.get"});
    assert_eq!(
        reply(client.post(format!("{url}/neuralnomads.design/call")).json(&get_prefs), Status::OK).await,
        json!({})
    );

    // Mutate panel-scripts.json directly in-place on disk, then verify the next call sees it immediately.
    let store_path = profile.0.join(STORE);
    let content = fs::read_to_string(&store_path).unwrap();
    let disabled = content.replacen("\"enabled\":true", "\"enabled\":false", 1);
    assert_ne!(content, disabled);
    fs::write(&store_path, disabled).unwrap();

    reply(client.post(format!("{url}/neuralnomads.design/call")).json(&get_prefs), Status::FORBIDDEN).await;

    // Deleting panel-scripts.json must evict the stale entry from STORE_CACHE.
    fs::remove_file(&store_path).unwrap();
    assert_eq!(reply(client.get(&url), Status::OK).await, json!([]));
    assert!(
        !STORE_CACHE.lock().unwrap().iter().any(|entry| entry.path == store_path),
        "deleting panel-scripts.json must invalidate its STORE_CACHE entry"
    );
}
