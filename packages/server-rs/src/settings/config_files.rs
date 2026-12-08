//! `server/routes/config-files.ts`: the raw editor of OpenCode's global `opencode.json(c)`; only the
//! listed files are reachable.
use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode as Status, header::ETAG},
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path as HostPath, PathBuf},
    sync::Arc,
    time::Duration,
};

use crate::opencode;
use crate::subagent_depth::{
    document::{self, DocError},
    fs, jsonc,
};
use crate::{Error, Shared, error, shared::fastify};

struct File {
    id: &'static str,
    label: &'static str,
    name: &'static str,
    language: &'static str,
}

const FILES: [File; 2] = [
    File { id: "opencode-global-config", label: "OpenCode Global Config", name: "opencode.json", language: "json" },
    File {
        id: "opencode-global-config-jsonc",
        label: "OpenCode Global Config (JSONC)",
        name: "opencode.jsonc",
        language: "jsonc",
    },
];

async fn config_directory(app: &Shared) -> Result<(PathBuf, Option<Arc<opencode::Endpoint>>), Error> {
    let unavailable = || error(Status::SERVICE_UNAVAILABLE, "OpenCode configuration directory is unavailable");
    let active = || app.native.endpoint().filter(|endpoint| app.native.current(endpoint));
    let started_with = active();
    let directory = if let Some(endpoint) = &started_with {
        opencode::global_config_directory(app, endpoint).await.map_err(|_| unavailable())?
    } else {
        let binary = app.native.binary().ok_or_else(unavailable)?;
        let cli = app.native.lifecycle_for(&binary).ok_or_else(unavailable)?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        let path = cli.startup_config_directory(deadline).await.map_err(|_| unavailable())?;
        if app.native.binary().as_deref() != Some(&binary) || active().is_some() {
            return Err(unavailable());
        }
        path
    };
    if started_with.as_ref().is_some_and(|endpoint| !app.native.current(endpoint))
        || !crate::files::paths::local_absolute(&directory)
        || directory.contains(char::is_control)
    {
        return Err(unavailable());
    }
    Ok((PathBuf::from(directory), started_with))
}

fn absolute(directory: &std::path::Path, file: &File) -> Result<PathBuf, Error> {
    let path = directory.join(file.name);
    crate::bench::checked_fixture_path(&path)
        .map(|path| path.into_owned())
        .map_err(|error_file| error(Status::BAD_REQUEST, &error_file.to_string()))
}
fn find(id: &str) -> Result<&'static File, Error> {
    FILES.iter().find(|f| f.id == id).ok_or_else(|| error(Status::NOT_FOUND, "Config file not found"))
}

pub fn routes() -> Router<Shared> {
    Router::new().route("/api/config-files", get(list)).route("/api/config-files/{id}/content", get(read).put(save))
}

async fn list(State(app): State<Shared>) -> Result<Json<Value>, Error> {
    let (directory, _) = config_directory(&app).await?;
    Ok(Json(json!(
        FILES
            .iter()
            .map(|f| json!({"id": f.id, "label": f.label, "path": directory.join(f.name), "language": f.language}))
            .collect::<Vec<_>>()
    )))
}

async fn read(State(app): State<Shared>, Path(id): Path<String>) -> Result<Json<Value>, Error> {
    let file = find(&id)?;
    let target = absolute(&config_directory(&app).await?.0, file)?;
    let shown = target.to_string_lossy().into_owned();
    let document = tokio::task::spawn_blocking(move || fs::load_text(&target.to_string_lossy()))
        .await
        .map_err(|_| error(Status::INTERNAL_SERVER_ERROR, "Unable to read OpenCode configuration"))?
        .map_err(file_error)?;
    Ok(Json(json!({
        "id": file.id, "path": shown, "exists": document.exists,
        "contents": jsonc::string(&document::full(&document)),
        "version": document::expectation(&document),
    })))
}

/// A conditional raw replacement. Use the same lock and commit checks as structured configuration edits.
async fn save(
    State(app): State<Shared>,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Response, Error> {
    let file = find(&id)?;
    let body = match fastify::body(&headers, &bytes)? {
        Some(fastify::Body::Json(body)) if !body.is_null() => body,
        Some(fastify::Body::Text(text)) => Value::String(text),
        _ => json!({}),
    };
    let Some(contents) = body.get("contents").and_then(Value::as_str) else {
        let (expected, path, value) = if body.is_object() {
            ("string", "[\n      \"contents\"\n    ]", body.get("contents"))
        } else {
            ("object", "[]", Some(&body))
        };
        let received = match value {
            None => "undefined",
            Some(Value::Null) => "null",
            Some(Value::Bool(_)) => "boolean",
            Some(Value::Number(_)) => "number",
            Some(Value::Array(_)) => "array",
            Some(Value::Object(_)) => "object",
            Some(Value::String(_)) => "string",
        };
        let message = format!(
            "[\n  {{\n    \"expected\": \"{expected}\",\n    \"code\": \"invalid_type\",\n    \"path\": {path},\n    \"message\": \"Invalid input: expected {expected}, received {received}\"\n  }}\n]"
        );
        return Err(error(Status::BAD_REQUEST, &message));
    };
    let expected = body
        .get("expectedVersion")
        .and_then(Value::as_str)
        .filter(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| error(Status::PRECONDITION_REQUIRED, "A configuration file version is required"))?
        .to_owned();
    let target = absolute(&config_directory(&app).await?.0, file)?;
    let contents = contents.to_owned();
    let runtime = tokio::runtime::Handle::current();
    let version = tokio::task::spawn_blocking(move || {
        replace(&target, &expected, &contents, &app.data, || {
            let changed = || error(Status::CONFLICT, "OpenCode configuration destination changed");
            let latest = runtime.block_on(config_directory(&app)).map_err(|_| changed())?;
            if absolute(&latest.0, file)? != target {
                return Err(changed());
            }
            let service = app.service_activation.guard_idle()?;
            let connection = app.native.guard_config_source(latest.1.as_ref()).ok_or_else(changed)?;
            Ok((service, connection))
        })
    })
    .await
    .map_err(|_| error(Status::INTERNAL_SERVER_ERROR, "Unable to save OpenCode configuration"))??;
    Ok((Status::NO_CONTENT, [(ETAG, format!("\"{version}\""))]).into_response())
}

fn file_error(err: DocError) -> Error {
    match err {
        DocError::Conflict(message) => error(Status::CONFLICT, message),
        DocError::Invalid(message) | DocError::Filesystem(message) => error(Status::BAD_REQUEST, message),
        DocError::Plain => error(Status::INTERNAL_SERVER_ERROR, "OpenCode configuration is unavailable"),
    }
}

fn replace<G>(
    target: &HostPath,
    expected: &str,
    contents: &str,
    recovery: &HostPath,
    recheck: impl FnOnce() -> Result<G, Error>,
) -> Result<String, Error> {
    let mut source = fs::load_text(&target.to_string_lossy()).map_err(file_error)?;
    if document::expectation(&source) != expected {
        return Err(error(Status::CONFLICT, "OpenCode configuration changed since it was opened"));
    }
    if source.exists {
        let version = crate::files::version(jsonc::string(&document::full(&source)).as_bytes());
        fs::with_write_lock(&source, file_error, |verify| {
            let _guard = recheck()?;
            crate::files::save::replace(
                HostPath::new(&source.write),
                recovery,
                Some(&version),
                || verify().map_err(file_error),
                |file| file.write_all(contents.as_bytes()),
            )
        })?;
    } else {
        fs::prepare(&source, &jsonc::utf16(contents)).map_err(file_error)?.commit_checked(file_error, recheck)?;
        source.exists = true;
        if !cfg!(unix) {
            source.mode = 0o666;
        }
    }
    source.bom = contents.starts_with('\u{feff}');
    source.text = jsonc::utf16(contents.strip_prefix('\u{feff}').unwrap_or(contents));
    Ok(document::expectation(&source))
}

#[test]
fn raw_save_preserves_external_changes_and_can_repair_invalid_json() {
    let directory = crate::shared::test_dir("config-file-conflict");
    let path = directory.join("opencode.json");
    let target = path.to_str().unwrap();
    let save = |expected, contents| replace(&path, expected, contents, &directory, || Ok(()));
    let missing = document::expectation(&fs::load_text(target).unwrap());
    std::fs::write(&path, "").unwrap();
    assert!(matches!(save(&missing, "stale"), Err((Status::CONFLICT, _))));
    let opened = document::expectation(&fs::load_text(target).unwrap());
    std::fs::write(&path, "broken {").unwrap();
    assert!(matches!(save(&opened, "stale"), Err((Status::CONFLICT, _))));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken {");

    let reloaded = document::expectation(&fs::load_text(target).unwrap());
    let saved = save(&reloaded, "\u{feff}{\r\n}\r\n").unwrap();
    assert_eq!(saved, document::expectation(&fs::load_text(target).unwrap()));
    assert!(save(&saved, "{}").is_ok());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn raw_save_preserves_restrictive_file_security() {
    let directory = crate::shared::test_dir("config-file-security");
    let path = directory.join("opencode.json");
    std::fs::write(&path, "{}").unwrap();
    #[cfg(windows)]
    crate::shared::data_owner::protect_file_for_test(&path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    #[cfg(unix)]
    let before = std::fs::metadata(&path).unwrap();
    let version = document::expectation(&fs::load_text(path.to_str().unwrap()).unwrap());
    replace(&path, &version, r#"{"updated":true}"#, &directory, || Ok(())).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"updated":true}"#);
    #[cfg(windows)]
    {
        assert!(crate::shared::data_owner::dacl_protected(&path).unwrap());
        assert!(crate::shared::data_owner::owned_by_current_user(&path).unwrap());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let after = std::fs::metadata(&path).unwrap();
        assert_eq!((after.uid(), after.gid(), after.mode()), (before.uid(), before.gid(), before.mode()));
    }
    std::fs::remove_dir_all(directory).unwrap();
}
