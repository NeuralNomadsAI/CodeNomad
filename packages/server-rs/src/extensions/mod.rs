//! Panel extensions (inspected, stored and served sandboxed) and panel scripts.
pub(crate) mod opencode_files;
mod script_dev_folder;
mod script_notes;
pub(crate) mod script_plugin_data;
pub mod scripts;
pub(crate) mod scripts_integration;
pub(crate) mod work_items;

pub use script_plugin_data::PluginDataStore;

use crate::{App, Shared, auth::Principal, storage, unavailable};

pub fn routes() -> axum::Router<Shared> {
    use axum::routing::{any, get, post};
    axum::Router::new()
        .route("/api/panel-extensions", get(root).post(root))
        .route("/api/panel-extensions/inspect", post(inspect))
        .route("/api/panel-extensions/{id}", any(change))
        .route("/api/panel-extensions/{id}/panel", get(panel))
        .merge(scripts::routes())
}
use axum::{
    Extension, Json,
    body::to_bytes,
    extract::{Path, Query, Request, State},
    http::{Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read};

const ZIP_LIMIT: usize = 2 * 1024 * 1024;
const STORE_LIMIT: usize = 16 * 1024 * 1024;
const STORE_LOCK: &str = "panel-extensions.lock";
const REQUEST_LIMIT: usize = ZIP_LIMIT.div_ceil(3) * 4 + 4096;

fn valid_id_segment(segment: &str) -> bool {
    let bytes = segment.as_bytes();
    (2..=40).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..].iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

fn valid_id(value: &str) -> bool {
    value.split_once('.').is_some_and(|(left, right)| valid_id_segment(left) && valid_id_segment(right))
}

fn valid_version(value: &str) -> bool {
    let (core, pre) = match value.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (value, None),
    };
    let is_part = |part: &str| (1..=5).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit());
    let mut parts = core.split('.');
    let valid_core = matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(major), Some(minor), Some(patch), None) if is_part(major) && is_part(minor) && is_part(patch)
    );
    valid_core
        && pre.is_none_or(|p| {
            (1..=40).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        })
}

fn valid_repo_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix('/') else { return false };
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let is_part = |part: &str| {
        !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    };
    rest.split_once('/').is_some_and(|(owner, repo)| is_part(owner) && is_part(repo))
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Manifest {
    id: String,
    name: String,
    version: String,
    author: String,
    license: String,
    repository: String,
    api_version: u8,
    permissions: Vec<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    manifest: Manifest,
    html: String,
    digest: String,
    global: bool,
}
type Failure = (Status, &'static str);
const INVALID: Failure = (Status::BAD_REQUEST, "invalid");
const LIMIT: Failure = (Status::PAYLOAD_TOO_LARGE, "limit");
const MISSING: Failure = (Status::NOT_FOUND, "missing");
const DISABLED: Failure = (Status::FORBIDDEN, "disabled");
const CONFLICT: Failure = (Status::CONFLICT, "conflict");
const UNAVAILABLE: Failure = (Status::SERVICE_UNAVAILABLE, "unavailable");
fn digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|x| x.is_ascii_digit() || matches!(x, b'a'..=b'f'))
}
/// `ManifestSchema` cases whose grants this host honors: API 1, and API 4 with
/// `opencode.designAgent` alone (no host method: the backend's leases request
/// Design). Other API 4 permissions, and APIs 2 and 3, have no ported surface:
/// rejected rather than offered for install or activation.
fn ported_permissions(api: u8, permissions: &[String]) -> bool {
    let has = |p: &str| permissions.iter().any(|x| x == p);
    match api {
        1 => permissions == ["session.context"],
        4 => permissions.len() == 2 && has("session.context") && has("opencode.designAgent"),
        _ => false,
    }
}
fn valid_manifest(m: &Manifest) -> bool {
    ported_permissions(m.api_version, &m.permissions) && valid_fields(m)
}
/// A manifest's identity and metadata, whatever its API and permissions.
fn valid_fields(m: &Manifest) -> bool {
    let sized = |s: &str, n| !s.is_empty() && (s.len() <= n || s.encode_utf16().count() <= n);
    valid_id(&m.id)
        && valid_version(&m.version)
        && sized(&m.name, 80)
        && sized(&m.author, 120)
        && sized(&m.license, 80)
        && sized(&m.repository, 512)
        && reqwest::Url::parse(&m.repository).is_ok_and(|url| {
            url.scheme() == "https"
                && url.host_str() == Some("github.com")
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && valid_repo_path(url.path())
        })
}
fn archive(value: String) -> Result<Record, Failure> {
    if value.len() > ZIP_LIMIT.div_ceil(3) * 4 {
        return Err(LIMIT);
    }
    let bytes = STANDARD.decode(value).map_err(|_| INVALID)?;
    if bytes.is_empty() {
        return Err(INVALID);
    }
    if bytes.len() > ZIP_LIMIT {
        return Err(LIMIT);
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(&bytes)).map_err(|_| INVALID)?;
    if zip.len() != 2 || !two_central_entries(&bytes, zip.central_directory_start()) {
        return Err(INVALID);
    }
    let mut manifest = None;
    let mut html = None;
    for index in 0..zip.len() {
        let entry = zip.by_index(index).map_err(|_| INVALID)?;
        let (target, limit) = match entry.name_raw() {
            b"manifest.json" => (&mut manifest, 4096),
            b"panel.html" => (&mut html, ZIP_LIMIT),
            _ => return Err(INVALID),
        };
        if target.is_some()
            || entry.encrypted()
            || !entry.is_file()
            || entry.unix_mode().is_some_and(|mode| mode & 0o170000 == 0o120000)
            || entry.size() > limit as u64
        {
            return Err(INVALID);
        }
        let mut contents = Vec::new();
        let declared = entry.size();
        entry.take(limit as u64 + 1).read_to_end(&mut contents).map_err(|_| INVALID)?;
        if contents.len() as u64 != declared || contents.len() > limit {
            return Err(INVALID);
        }
        *target = Some(String::from_utf8(contents).map_err(|_| INVALID)?);
    }
    let mut manifest: Manifest = serde_json::from_str(&manifest.ok_or(INVALID)?).map_err(|_| INVALID)?;
    manifest.name = manifest.name.trim().into();
    manifest.author = manifest.author.trim().into();
    manifest.license = manifest.license.trim().into();
    let html = html.ok_or(INVALID)?;
    if !valid_manifest(&manifest) || html.trim().is_empty() {
        return Err(INVALID);
    }
    Ok(Record { manifest, html, digest: format!("{:x}", Sha256::digest(bytes)), global: false })
}
// ZipArchive indexes by name and coalesces duplicates. Count the actual
// central-directory entries first; still let ZipArchive validate and decode.
fn two_central_entries(bytes: &[u8], start: u64) -> bool {
    let Ok(mut offset) = usize::try_from(start) else { return false };
    if offset > bytes.len() {
        return false;
    }
    for _ in 0..2 {
        let Some(head) = bytes.get(offset..offset + 46) else { return false };
        if !head.starts_with(b"PK\x01\x02") {
            return false;
        }
        offset +=
            46 + [28, 30, 32].iter().map(|i| u16::from_le_bytes([head[*i], head[*i + 1]]) as usize).sum::<usize>();
    }
    let Some(end) = bytes.get(offset..offset + 22) else { return false };
    end.starts_with(b"PK\x05\x06")
        && end[4..12] == [0, 0, 0, 0, 2, 0, 2, 0]
        && offset + 22 + u16::from_le_bytes([end[20], end[21]]) as usize == bytes.len()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    version: u8,
    records: Vec<Record>,
}
fn read(app: &App) -> Result<Vec<Record>, Failure> {
    let data =
        storage::read_bounded(&app.data.join("panel-extensions.json"), json!({"version":1,"records":[]}), STORE_LIMIT)
            .map_err(|_| UNAVAILABLE)?;
    let parsed: Catalog = serde_json::from_value(data).map_err(|_| UNAVAILABLE)?;
    let mut ids = std::collections::HashSet::new();
    if parsed.version != 1
        || parsed.records.len() > 32
        || !parsed.records.iter().all(|row| {
            valid_manifest(&row.manifest)
                && digest(&row.digest)
                && row.html.len() <= ZIP_LIMIT
                && !row.html.trim().is_empty()
                && ids.insert(row.manifest.id.as_str())
        })
    {
        return Err(UNAVAILABLE);
    }
    Ok(parsed.records)
}
fn lock_store(app: &App) -> Result<std::fs::File, Failure> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(app.data.join(STORE_LOCK))
        .map_err(|_| UNAVAILABLE)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(_) => return Err(UNAVAILABLE),
        }
    }
}
fn save(app: &App, records: &[Record]) -> Result<(), Failure> {
    let value = json!({"version":1,"records":records});
    if records.len() > 32 || value.to_string().len() > STORE_LIMIT {
        return Err(LIMIT);
    }
    storage::write(&app.data.join("panel-extensions.json"), &value).map_err(|_| UNAVAILABLE)?;
    app.emit(json!({"type":"storage.stateChanged","owner":"panelExtensions","value":{}}));
    // The store's change callback refreshes this backend's Design request.
    Ok(())
}
fn response(result: Result<serde_json::Value, Failure>) -> Response {
    let (status, data) = match result {
        Ok(value) => (Status::OK, value),
        Err((status, code)) => (status, json!({"error":format!("panel-extension-{code}")})),
    };
    (status, [(header::CACHE_CONTROL, "no-store")], Json(data)).into_response()
}
async fn payload<T: serde::de::DeserializeOwned>(req: Request, max: usize) -> Result<T, Failure> {
    let bytes = payload_bytes(req, max).await?;
    serde_json::from_slice(&bytes).map_err(|_| INVALID)
}

async fn payload_bytes(req: Request, max: usize) -> Result<axum::body::Bytes, Failure> {
    if !req.headers().get(header::CONTENT_TYPE).is_some_and(|value| value.as_bytes().starts_with(b"application/json")) {
        return Err(INVALID);
    }
    to_bytes(req.into_body(), max).await.map_err(|_| LIMIT)
}
async fn parse_archive(app: &App, input: String) -> Result<Record, Failure> {
    let permit = app.extension_jobs.clone().try_acquire_owned().map_err(|_| UNAVAILABLE)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        archive(input)
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Inspect {
    archive_base64: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Install {
    archive_base64: String,
    digest: String,
    previous_digest: Option<String>,
    acknowledged: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Activate {
    digest: String,
    enabled: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remove {
    digest: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Panel {
    instance_id: String,
    digest: String,
}

pub async fn root(State(app): State<Shared>, Extension(principal): Extension<Principal>, req: Request) -> Response {
    let result = async {
        if req.uri().query().is_some() {
            return Err(INVALID);
        }
        if req.method() == Method::GET {
            return Ok(json!(
                read(&app)?
                    .into_iter()
                    .map(|row| json!({"manifest":row.manifest,"digest":row.digest,"enabled":row.global}))
                    .collect::<Vec<_>>()
            ));
        }
        let p: Install = payload(req, REQUEST_LIMIT).await?;
        if !p.acknowledged || !digest(&p.digest) || p.previous_digest.as_deref().is_some_and(|d| !digest(d)) {
            return Err(INVALID);
        }
        let record = parse_archive(&app, p.archive_base64).await?;
        if principal.0.is_cancelled() {
            return Err(DISABLED);
        }
        if record.digest != p.digest {
            return Err(CONFLICT);
        }
        let app = app.clone();
        let previous_digest = p.previous_digest;
        tokio::task::spawn_blocking(move || {
            let _locked = lock_store(&app)?;
            let mut data = read(&app)?;
            let position = data.iter().position(|row| row.manifest.id == record.manifest.id);
            if position.map(|i| data[i].digest.as_str()) != previous_digest.as_deref() {
                return Err(CONFLICT);
            }
            if let Some(position) = position {
                if data[position].digest == record.digest {
                    return Ok(json!({"installed":true}));
                }
                data.remove(position);
            }
            data.push(record);
            save(&app, &data)?;
            Ok(json!({"installed":true}))
        })
        .await
        .map_err(|_| UNAVAILABLE)?
    }
    .await;
    response(result)
}
pub async fn inspect(State(app): State<Shared>, req: Request) -> Response {
    response(
        async {
            let p: Inspect = payload(req, REQUEST_LIMIT).await?;
            let archive = parse_archive(&app, p.archive_base64).await?;
            Ok(json!({"manifest":archive.manifest,"digest":archive.digest}))
        }
        .await,
    )
}
pub async fn change(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    if !matches!(*req.method(), Method::PATCH | Method::DELETE) {
        return unavailable();
    }
    response(
        async {
            if !valid_id(&id) || req.uri().query().is_some() {
                return Err(INVALID);
            }
            let (selected, enabled) = if req.method() == Method::PATCH {
                let p: Activate = payload(req, 8192).await?;
                (p.digest, Some(p.enabled))
            } else {
                let p: Remove = payload(req, 8192).await?;
                (p.digest, None)
            };
            if principal.0.is_cancelled() {
                return Err(DISABLED);
            }
            if !digest(&selected) {
                return Err(INVALID);
            }
            let app = app.clone();
            tokio::task::spawn_blocking(move || {
                let _locked = lock_store(&app)?;
                let mut data = read(&app)?;
                let pos = data.iter().position(|r| r.manifest.id == id).ok_or(MISSING)?;
                if data[pos].digest != selected {
                    return Err(CONFLICT);
                }
                let result = if let Some(enabled) = enabled {
                    data[pos].global = enabled;
                    json!({"updated":true})
                } else {
                    data.remove(pos);
                    json!({"removed":true})
                };
                save(&app, &data)?;
                Ok(result)
            })
            .await
            .map_err(|_| UNAVAILABLE)?
        }
        .await,
    )
}
pub async fn panel(
    State(app): State<Shared>,
    Path(id): Path<String>,
    query: Result<Query<Panel>, axum::extract::rejection::QueryRejection>,
) -> Response {
    response((|| {
        let Query(p) = query.map_err(|_| INVALID)?;
        if !valid_id(&id)
            || !digest(&p.digest)
            || p.instance_id.is_empty()
            || p.instance_id.encode_utf16().count() > 256
        {
            return Err(INVALID);
        }
        app.workspace(&p.instance_id).map_err(|_| MISSING)?;
        let record = read(&app)?.into_iter().find(|r| r.manifest.id == id).ok_or(MISSING)?;
        if record.digest != p.digest {
            return Err(CONFLICT);
        }
        if !record.global {
            return Err(DISABLED);
        }
        Ok(json!({"html":record.html}))
    })())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{auth, files::watch::Watches, opencode, settings};
    use std::{fs, io::Write, sync::Arc, time::Duration};
    use tokio_util::sync::CancellationToken;

    fn zip_html(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in entries {
            writer
                .start_file(
                    *name,
                    zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
                )
                .unwrap();
            writer.write_all(text.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn html_manifest(id: &str, version: &str) -> String {
        format!(
            r#"{{"id":"{id}","name":"Sample","version":"{version}","author":"Example","license":"MIT","repository":"https://github.com/NeuralNomadsAI/CodeNomad","apiVersion":1,"permissions":["session.context"]}}"#
        )
    }

    fn test_app(dir: &std::path::Path) -> Shared {
        let auth = auth::Auth::new(auth::Settings {
            username: "test".into(),
            password: None,
            file: None,
            cookie: "html_test".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let settings =
            settings::Settings::new(settings::document::Location::resolve(dir.join("config.yaml").to_str().unwrap()));
        let (tx, _) = tokio::sync::mpsc::channel(1);
        Arc::new(App::new(
            auth,
            0,
            dir.to_path_buf(),
            dir.to_path_buf(),
            false,
            settings,
            serde_json::Value::Null,
            opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
            std::path::PathBuf::new(),
            None,
            Watches::new(tx),
        ))
    }

    async fn start_router(app: Shared) -> (String, tokio::task::JoinHandle<()>) {
        let router = routes().layer(Extension(Principal(CancellationToken::new()))).with_state(app);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (addr, task)
    }

    async fn send(
        client: &reqwest::Client,
        base: &str,
        method: Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> (Status, serde_json::Value) {
        let mut req = client.request(method, format!("{base}{path}"));
        if let Some(v) = body {
            req = req.json(&v);
        }
        let resp = req.send().await.unwrap();
        let status = resp.status();
        let parsed = resp.json().await.unwrap_or(serde_json::Value::Null);
        (status, parsed)
    }

    #[test]
    fn only_permissions_with_a_ported_surface_are_admitted() {
        let p = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(ported_permissions(1, &p(&["session.context"])));
        assert!(ported_permissions(4, &p(&["session.context", "opencode.designAgent"])));
        assert!(ported_permissions(4, &p(&["opencode.designAgent", "session.context"])), "order is free");
        assert!(!ported_permissions(4, &p(&["session.context"])), "API 4 needs one more permission");
        assert!(!ported_permissions(4, &p(&["opencode.designAgent", "opencode.designAgent"])));
        assert!(!ported_permissions(4, &p(&["session.context", "opencode.designAgent", "composer.prefill"])));
        assert!(!ported_permissions(4, &p(&["session.context", "session.images.read"])));
        assert!(!ported_permissions(1, &p(&["session.context", "opencode.designAgent"])));
        assert!(!ported_permissions(2, &p(&["session.context", "session.assets.read"])));
    }

    #[tokio::test]
    async fn empty_archive_returns_invalid_rather_than_payload_too_large() {
        let dir = std::env::temp_dir().join(format!("cn-html-empty-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let (base, task) = start_router(test_app(&dir)).await;
        let client = reqwest::Client::new();

        let (status, body) =
            send(&client, &base, Method::POST, "/api/panel-extensions/inspect", Some(json!({"archiveBase64": ""})))
                .await;
        assert_eq!(status, Status::BAD_REQUEST, "empty archive must be 400 invalid, got {status}: {body}");
        assert_eq!(body["error"], "panel-extension-invalid");

        let oversized = STANDARD.encode(vec![0u8; ZIP_LIMIT + 1]);
        let (status, body) = send(
            &client,
            &base,
            Method::POST,
            "/api/panel-extensions/inspect",
            Some(json!({"archiveBase64": oversized})),
        )
        .await;
        assert_eq!(status, Status::PAYLOAD_TOO_LARGE);
        assert_eq!(body["error"], "panel-extension-limit");

        task.abort();
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn html_store_mutations_serialize_on_lock_and_enforce_error_states() {
        let dir = std::env::temp_dir().join(format!("cn-html-lock-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let (base, task) = start_router(test_app(&dir)).await;
        let client = reqwest::Client::new();

        let z1 = zip_html(&[("manifest.json", &html_manifest("audit.one", "1.0.0")), ("panel.html", "<p>1</p>")]);
        let d1 = format!("{:x}", Sha256::digest(&z1));

        // Hold panel-extensions.lock exclusively: a concurrent POST must fail with 503 unavailable
        // instead of performing an unlocked read-modify-write.
        let lock_file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("panel-extensions.lock"))
            .unwrap();
        lock_file.lock().unwrap();
        let (status, body) = send(
            &client,
            &base,
            Method::POST,
            "/api/panel-extensions",
            Some(json!({"archiveBase64": STANDARD.encode(&z1), "digest": d1, "acknowledged": true})),
        )
        .await;
        assert_eq!(status, Status::SERVICE_UNAVAILABLE, "write must honor store lock, got {status}: {body}");
        drop(lock_file);

        // Once unlocked, install -> enable -> replace -> remove succeeds cleanly.
        let (status, _) = send(
            &client,
            &base,
            Method::POST,
            "/api/panel-extensions",
            Some(json!({"archiveBase64": STANDARD.encode(&z1), "digest": d1, "acknowledged": true})),
        )
        .await;
        assert_eq!(status, Status::OK);
        let (status, _) = send(
            &client,
            &base,
            Method::PATCH,
            "/api/panel-extensions/audit.one",
            Some(json!({"digest": d1, "enabled": true})),
        )
        .await;
        assert_eq!(status, Status::OK);
        let (status, body) =
            send(&client, &base, Method::GET, "/api/panel-extensions/audit.one/panel?instanceId=ws1", None).await;
        assert_eq!(status, Status::BAD_REQUEST);
        assert_eq!(body["error"], "panel-extension-invalid");
        let (status, _) = send(
            &client,
            &base,
            Method::GET,
            &format!("/api/panel-extensions/audit.one/panel?instanceId=missing&digest={d1}"),
            None,
        )
        .await;
        assert_eq!(status, Status::NOT_FOUND);
        fs::write(
            dir.join("panel-extensions.json"),
            json!({"version": 1, "records": [{"manifest": {"id": "audit.old", "name": "Old", "version": "1.0.0", "author": "A", "license": "MIT", "repository": "https://github.com/NeuralNomadsAI/CodeNomad", "apiVersion": 2, "permissions": ["session.context", "session.assets.read"]}, "html": "<p>old</p>", "digest": "a".repeat(64), "global": false}]}).to_string(),
        )
        .unwrap();
        let (status, _) = send(&client, &base, Method::GET, "/api/panel-extensions", None).await;
        assert_eq!(status, Status::SERVICE_UNAVAILABLE);
        let (status, _) = send(
            &client,
            &base,
            Method::POST,
            "/api/panel-extensions/inspect",
            Some(json!({"archiveBase64": STANDARD.encode(&z1)})),
        )
        .await;
        assert_eq!(status, Status::OK);

        task.abort();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn manifest_id_version_and_repo_path_match_reference_boundaries() {
        let s40 = "a".repeat(40);
        let s41 = "a".repeat(41);
        let id_max = format!("{s40}.{s40}");
        let id_over = format!("{s41}.cd");
        for valid in ["ab.cd", "a1-b.c2-d", id_max.as_str()] {
            assert!(valid_id(valid), "id {valid:?} should match");
        }
        for invalid in ["", "a.bb", "aa.b", "a.b.c", "aa.bb.cc", "Ab.cd", "1a.cd", id_over.as_str(), "ab.cd\n"] {
            assert!(!valid_id(invalid), "id {invalid:?} should not match");
        }
        let ver_max = format!("1.2.3-{s40}");
        let ver_over = format!("1.2.3-{s41}");
        for valid in ["1.2.3", "12345.0.99999", "1.2.3-a", "1.2.3--", "1.2.3--a", ver_max.as_str()] {
            assert!(valid_version(valid), "version {valid:?} should match");
        }
        for invalid in ["", "1.2", "1.2.3.4", "123456.1.1", "1.2.3-", ver_over.as_str(), "1.2.3-a_b", "1.2.3\n"] {
            assert!(!valid_version(invalid), "version {invalid:?} should not match");
        }
        for valid in ["/a/b", "/a/b/", "/org_1/repo.2-3"] {
            assert!(valid_repo_path(valid), "path {valid:?} should match");
        }
        for invalid in ["", "a/b", "/a", "/a/", "/a/b//", "/a/b/c", "/a/b\n", "//b"] {
            assert!(!valid_repo_path(invalid), "path {invalid:?} should not match");
        }
    }
}
