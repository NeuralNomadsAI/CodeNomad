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
use sha2::{Digest, Sha256};
use std::{
    fs::{File as OpenFile, OpenOptions},
    io::{self, Read, Write},
    path::{Path as HostPath, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::opencode_wire;
use crate::{Error, Shared, error, shared::fastify};

static CONFIG_FILE_WRITES: Mutex<()> = Mutex::new(());
const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;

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

async fn config_directory(app: &Shared) -> Result<(PathBuf, Arc<opencode_wire::Endpoint>), Error> {
    let unavailable = || error(Status::SERVICE_UNAVAILABLE, "OpenCode configuration directory is unavailable");
    for attempt in 0..2 {
        let endpoint = app
            .native
            .attach_running(tokio::time::Instant::now() + Duration::from_secs(10))
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        match opencode_wire::global_config_directory(app.native.client_for(&endpoint), &endpoint).await {
            Ok(directory)
                if app.native.current(&endpoint)
                    && crate::fs_util::paths::local_absolute(&directory)
                    && !directory.contains(char::is_control) =>
            {
                return Ok((PathBuf::from(directory), endpoint));
            }
            Err(opencode_wire::GlobalConfigError::Connection | opencode_wire::GlobalConfigError::Authentication)
                if attempt == 0 =>
            {
                app.native.invalidate(&endpoint);
            }
            _ => break,
        }
    }
    Err(unavailable())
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

fn file_exists(directory: &HostPath, file: &File) -> bool {
    absolute(directory, file)
        .and_then(|target| resolved(&target))
        .ok()
        .and_then(|target| open_current(&target, false).ok())
        .is_some()
}

async fn list(State(app): State<Shared>) -> Result<Json<Value>, Error> {
    let (directory, _) = config_directory(&app).await?;
    tokio::task::spawn_blocking(move || {
        Ok(Json(json!(
            FILES
                .iter()
                .map(|f| {
                    json!({
                        "id": f.id,
                        "label": f.label,
                        "path": directory.join(f.name),
                        "language": f.language,
                        "exists": file_exists(&directory, f),
                    })
                })
                .collect::<Vec<_>>()
        )))
    })
    .await
    .map_err(|_| error(Status::INTERNAL_SERVER_ERROR, "Unable to list OpenCode configuration"))?
}

async fn read(State(app): State<Shared>, Path(id): Path<String>) -> Result<Json<Value>, Error> {
    let file = find(&id)?;
    let target = absolute(&config_directory(&app).await?.0, file)?;
    tokio::task::spawn_blocking(move || {
        let target = resolved(&target)?;
        let contents = read_current(&target).map_err(file_error)?;
        Ok(Json(json!({
            "id": file.id, "path": target.to_str(), "exists": contents.is_some(),
            "contents": String::from_utf8_lossy(contents.as_deref().unwrap_or_default()),
            "version": version(&target, contents.as_deref()),
            "contentHash": contents.as_deref().map(|bytes| format!("{:x}", Sha256::digest(bytes))),
        })))
    })
    .await
    .map_err(|_| error(Status::INTERNAL_SERVER_ERROR, "Unable to read OpenCode configuration"))?
}

/// A conditional raw save at the daemon's selected directory.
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
        .map(|value| {
            value
                .as_str()
                .filter(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(str::to_owned)
                .ok_or_else(|| error(Status::BAD_REQUEST, "Invalid configuration file version"))
        })
        .transpose()?;
    let target = absolute(&config_directory(&app).await?.0, file)?;
    let contents = contents.to_owned();
    let runtime = tokio::runtime::Handle::current();
    let version = tokio::task::spawn_blocking(move || {
        save_current(&target, expected.as_deref(), contents.as_bytes(), || {
            let changed = || error(Status::CONFLICT, "OpenCode configuration destination changed");
            let latest = runtime.block_on(config_directory(&app)).map_err(|_| changed())?;
            if absolute(&latest.0, file)? != target {
                return Err(changed());
            }
            let service = app.service_activation.guard_idle()?;
            let connection = app.native.guard_current(&latest.1).ok_or_else(changed)?;
            Ok((service, connection))
        })
    })
    .await
    .map_err(|_| error(Status::INTERNAL_SERVER_ERROR, "Unable to save OpenCode configuration"))??;
    Ok((Status::NO_CONTENT, [(ETAG, format!("\"{version}\""))]).into_response())
}

fn resolved(target: &HostPath) -> Result<PathBuf, Error> {
    let path = crate::fs_util::links::write_target(target.to_path_buf(), true, false).or_else(|err| {
        // A missing global directory can be created on Save.
        if target
            .parent()
            .is_some_and(|parent| parent.symlink_metadata().is_err_and(|e| e.kind() == io::ErrorKind::NotFound))
        {
            Ok(target.to_path_buf())
        } else {
            Err(err)
        }
    })?;
    crate::bench::checked_fixture_path(&path).map(|path| path.into_owned()).map_err(file_error)
}

fn file_error(err: io::Error) -> Error {
    error(Status::BAD_REQUEST, &err.to_string())
}

fn version(path: &HostPath, contents: Option<&[u8]>) -> String {
    let mut hash = Sha256::new();
    hash.update(path.as_os_str().as_encoded_bytes());
    hash.update([0, u8::from(contents.is_some())]);
    hash.update(contents.unwrap_or_default());
    format!("{:x}", hash.finalize())
}

fn open_current(path: &HostPath, write: bool) -> io::Result<OpenFile> {
    let mut options = OpenOptions::new();
    options.read(!write).write(write);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("OpenCode configuration target is not a regular file"));
    }
    Ok(file)
}

fn read_current(path: &HostPath) -> io::Result<Option<Vec<u8>>> {
    let mut file = match open_current(path, false) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let mut contents = Vec::new();
    (&mut file).take((MAX_FILE_BYTES + 1) as u64).read_to_end(&mut contents)?;
    if contents.len() > MAX_FILE_BYTES {
        return Err(io::Error::other("OpenCode configuration file is too large"));
    }
    Ok(Some(contents))
}

fn write_current(path: &HostPath, exists: bool, contents: &[u8]) -> Result<(), Error> {
    let file = if exists {
        open_current(path, true)
    } else {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(file_error)?;
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(path)
    }
    .map_err(|err| match err.kind() {
        io::ErrorKind::AlreadyExists => config_changed(),
        io::ErrorKind::NotFound if exists => config_changed(),
        _ => file_error(err),
    })?;
    finish_write(file, contents, |file| file.set_len(contents.len() as u64).and_then(|()| file.sync_all()))
}

fn config_changed() -> Error {
    error(Status::CONFLICT, "OpenCode configuration changed since it was opened")
}

fn partial_write() -> Error {
    (
        Status::INTERNAL_SERVER_ERROR,
        Json(json!({
            "code": "config_file_partial_write",
            "error": "Save failed. The configuration file may be partially written.",
        })),
    )
}

fn finish_write<W: Write>(
    mut file: W,
    contents: &[u8],
    finish: impl FnOnce(&W) -> io::Result<()>,
) -> Result<(), Error> {
    file.write_all(contents).and_then(|()| finish(&file)).map_err(|_| partial_write())
}

fn save_current<G>(
    target: &HostPath,
    expected: Option<&str>,
    contents: &[u8],
    recheck: impl FnOnce() -> Result<G, Error>,
) -> Result<String, Error> {
    let _locked = CONFIG_FILE_WRITES.lock().unwrap();
    let _guard = recheck()?;
    let target = resolved(target)?;
    let previous = read_current(&target).map_err(file_error)?;
    if expected.is_some_and(|expected| version(&target, previous.as_deref()) != expected) {
        return Err(config_changed());
    }
    // Reopen the live name immediately after checking its version. The lock
    // excludes other Config Files saves; external editors can still race the reopen.
    write_current(&target, previous.is_some(), contents)?;
    let saved = if previous.is_none() { resolved(&target).map_err(|_| partial_write())? } else { target };
    Ok(version(&saved, Some(contents)))
}

#[test]
fn a_partly_written_file_returns_an_uncertain_error() {
    struct Partial<'a>(&'a mut Vec<u8>);
    impl Write for Partial<'_> {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if self.0.is_empty() {
                self.0.push(data[0]);
                return Ok(1);
            }
            Err(io::Error::other("write failed after one byte"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut written = Vec::new();
    let (status, Json(body)) = finish_write(Partial(&mut written), b"{}", |_| panic!("write failed")).unwrap_err();
    assert_eq!(written, b"{");
    assert_eq!(status, Status::INTERNAL_SERVER_ERROR);
    assert_eq!(body["code"], "config_file_partial_write");
    assert!(body["error"].as_str().unwrap().contains("partially written"));
}

#[test]
fn raw_save_preserves_external_changes_and_can_repair_invalid_utf8() {
    let directory = crate::shared::test_dir("config-file-conflict");
    let path = directory.join("opencode.json");
    let target = resolved(&path).unwrap();
    let save = |expected: &str, contents: &[u8]| save_current(&path, Some(expected), contents, || Ok(()));
    let missing = version(&target, None);
    std::fs::write(&path, "").unwrap();
    assert!(matches!(save(&missing, b"stale"), Err((Status::CONFLICT, _))));
    let opened = version(&target, Some(b""));
    std::fs::write(&path, b"broken \xff").unwrap();
    assert!(matches!(save(&opened, b"stale"), Err((Status::CONFLICT, _))));
    assert_eq!(std::fs::read(&path).unwrap(), b"broken \xff");
    let identity = crate::fs_util::host_identity(&path).unwrap();
    let reloaded = read_current(&target).unwrap().unwrap();
    assert_eq!(String::from_utf8_lossy(&reloaded), "broken \u{fffd}");
    let repaired = save(&version(&target, Some(&reloaded)), b"{}").unwrap();
    assert_eq!(repaired, version(&target, Some(b"{}")));
    assert_eq!(std::fs::read(&path).unwrap(), b"{}");
    assert_eq!(crate::fs_util::host_identity(&path).unwrap(), identity);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(save(&missing, b"[]").unwrap(), version(&target, Some(b"[]")));
    assert_eq!(std::fs::read(&path).unwrap(), b"[]");
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn raw_save_reopens_the_live_file_after_an_external_replacement() {
    let directory = crate::shared::test_dir("raw-config-reopen");
    let path = directory.join("opencode.json");
    let detached = directory.join("old.json");
    std::fs::write(&path, b"old baseline").unwrap();
    let previous = read_current(&path).unwrap();
    let replacement = directory.join("replacement.json");
    std::fs::write(&replacement, b"external revision").unwrap();
    std::fs::hard_link(&path, &detached).unwrap();
    std::fs::rename(&replacement, &path).unwrap();
    write_current(&path, previous.is_some(), b"saved").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"saved");
    assert_eq!(std::fs::read(&detached).unwrap(), previous.unwrap());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn first_save_below_a_symlinked_ancestor_returns_the_live_version() {
    let directory = crate::shared::test_dir("raw-config-created-alias");
    let physical = directory.join("real");
    let link = directory.join("link");
    std::fs::create_dir(&physical).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&physical, &link).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let output = std::process::Command::new("cmd")
            .creation_flags(0x0800_0000)
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(&physical)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }
    let path = link.join("new").join("opencode.json");
    let opened = version(&resolved(&path).unwrap(), None);
    let saved = save_current(&path, Some(&opened), b"{}", || Ok(())).unwrap();
    assert_eq!(saved, version(&resolved(&path).unwrap(), Some(b"{}")));
    save_current(&path, Some(&saved), b"[]", || Ok(())).unwrap();
    assert_eq!(std::fs::read(physical.join("new").join("opencode.json")).unwrap(), b"[]");
    std::fs::remove_dir_all(directory).unwrap();
}

#[cfg(unix)]
#[test]
fn raw_save_follows_the_exact_non_utf8_symlink_target() {
    use std::{
        ffi::OsStr,
        os::unix::{ffi::OsStrExt, fs::symlink},
    };
    let directory = crate::shared::test_dir("raw-config-non-utf8");
    let target = directory.join(OsStr::from_bytes(b"target-\xff.json"));
    let lookalike = directory.join("target-\u{fffd}.json");
    let alias = directory.join("opencode.json");
    if let Err(err) = std::fs::write(&target, b"{}") {
        if err.raw_os_error() == Some(libc::EILSEQ) {
            // UTF-8-enforcing filesystems (such as macOS APFS) cannot create non-UTF-8 filenames.
            std::fs::remove_dir_all(directory).unwrap();
            return;
        }
        panic!("failed to write non-UTF-8 symlink target: {err}");
    }
    std::fs::write(&lookalike, b"{}").unwrap();
    symlink(target.file_name().unwrap(), &alias).unwrap();
    assert_eq!(resolved(&alias).unwrap(), target);
    let expected = version(&target, Some(b"{}"));
    save_current(&alias, Some(&expected), b"[]", || Ok(())).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"[]");
    assert_eq!(std::fs::read(&lookalike).unwrap(), b"{}");
    std::fs::remove_dir_all(directory).unwrap();
}
