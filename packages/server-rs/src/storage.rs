//! Per-instance documents (`storage/instance-store.ts`) beside the settings, and the bounded
//! JSON reads and atomic writes shared with the other stores.
pub fn routes() -> axum::Router<Shared> {
    axum::Router::new().route("/api/storage/instances/{id}", axum::routing::any(instance))
}

use axum::{
    Json,
    extract::{FromRequest, Path as Param, Request, State},
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};
use uuid::Uuid;

use crate::{Error, Shared, error, unavailable};

fn failed() -> Error {
    error(Status::SERVICE_UNAVAILABLE, "Storage unavailable")
}

pub fn read(file: &Path, default: Value) -> Result<Value, Error> {
    read_bounded(file, default, 8 * 1024 * 1024)
}

pub fn read_bounded(file: &Path, default: Value, max: usize) -> Result<Value, Error> {
    use std::io::Read;
    match fs::File::open(file) {
        Ok(file) => {
            let cap = file.metadata().ok().map_or(0, |m| (m.len().min(max as u64) as usize).saturating_add(1));
            let mut bytes = Vec::with_capacity(cap);
            file.take((max + 1) as u64).read_to_end(&mut bytes).map_err(|_| failed())?;
            if bytes.len() > max { Err(failed()) } else { serde_json::from_slice(&bytes).map_err(|_| failed()) }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(default),
        Err(_) => Err(failed()),
    }
}

pub fn write(file: &Path, data: &Value) -> Result<(), Error> {
    use std::io::Write;
    let temp = file.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let result = (|| -> io::Result<()> {
        let mut handle = fs::OpenOptions::new().create_new(true).write(true).open(&temp)?;
        let mut writer = io::BufWriter::new(&mut handle);
        serde_json::to_writer(&mut writer, data)?;
        writer.flush()?;
        drop(writer);
        handle.sync_all()?;
        drop(handle);
        fs::rename(&temp, file)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result.map_err(|_| failed())
}

#[derive(serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    provider_id: String,
    model_id: String,
}
#[derive(serde::Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Instance {
    message_history: Vec<String>,
    agent_model_selections: std::collections::BTreeMap<String, Model>,
}

/// `InstanceStore.sanitizeId` loses case, separators and non-ASCII characters.
fn legacy_name(key: &str) -> String {
    let mut name = String::with_capacity(key.len());
    for c in key.chars() {
        let c = if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') { c.to_ascii_lowercase() } else { '_' };
        if c == '_' && (name.is_empty() || name.ends_with('_')) {
            continue;
        }
        name.push(c);
    }
    if name.ends_with('_') {
        name.pop();
    }
    name
}

/// A lossy filename cannot tell which project wrote it. Retain the earliest
/// known visit per exact spelling; two spellings make the name ambiguous.
type Visits = HashMap<String, Option<u64>>;

fn visits(settings: &crate::settings::Settings) -> Result<HashMap<String, Visits>, Error> {
    let ui = settings.private_state_owner("ui").map_err(|_| failed())?;
    let mut names = HashMap::<String, Visits>::new();
    for row in ui.get("recentFolders").and_then(Value::as_array).into_iter().flatten() {
        let Some(key) = row["path"].as_str() else { continue };
        let visit = row["lastAccessed"].as_u64();
        let paths = names.entry(legacy_name(key)).or_default();
        let time = paths.entry(key.to_owned()).or_default();
        *time = (*time).into_iter().chain(visit).min();
    }
    Ok(names)
}

/// Check only the requested project's parent. A partial listing cannot establish
/// uniqueness; leave the legacy file unclaimed so a later read can retry.
fn sibling_collision(scope: &Path, key: &str) -> Option<bool> {
    const MAX_ENTRIES: usize = 1024;
    let path = Path::new(key);
    if path == scope || (scope.as_os_str().is_empty() && path.is_absolute() && path.parent().is_none()) {
        // Neither the authorized root nor a volume root has in-scope siblings.
        return Some(false);
    }
    let leaf = path.file_name()?;
    let name = legacy_name(leaf.to_str()?);
    let parent = path.parent()?;
    if !crate::fs_util::paths::under(scope, parent) {
        return None;
    }
    let parent = crate::fs_util::paths::resolve_under(scope, parent)?;
    let mut found = false;
    for (index, entry) in fs::read_dir(parent).ok()?.enumerate() {
        if index >= MAX_ENTRIES {
            return None;
        }
        let entry = entry.ok()?;
        let other = entry.file_name();
        if other.as_os_str() == leaf {
            found = true;
        } else if legacy_name(&other.to_string_lossy()) == name && !entry.file_type().ok()?.is_file() {
            return Some(true);
        }
    }
    found.then_some(false)
}

fn lock_owners(instances: &Path) -> Result<fs::File, Error> {
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(instances.join("v2+owners.lock"))
        .map_err(|_| failed())?;
    lock.lock().map_err(|_| failed())?;
    Ok(lock)
}

fn legacy_history(app: &crate::App, key: &str) -> Result<Value, Error> {
    let name = legacy_name(key);
    let instances = &app.settings.location.instances;
    if name.len() + ".json".len() > 255 {
        return Ok(Value::Null);
    }
    let legacy = instances.join(format!("{name}.json"));
    let metadata = match fs::symlink_metadata(&legacy) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Value::Null),
        Ok(meta) if meta.is_file() => meta,
        _ => return Err(failed()),
    };
    let id = format!("{:x}", Sha256::digest(&name));
    let owner = instances.join(format!("{id}.owner"));
    // Serialize the entire decision with the fallback read. A candidate can
    // become ambiguous, but no reader may restore it or substitute another key.
    let _lock = lock_owners(instances)?;
    let current = read_bounded(&owner, Value::Null, 128)?;
    if current.as_bool() == Some(false) {
        return Ok(Value::Null);
    }
    let candidate = json!(format!("{:x}", Sha256::digest(key)));
    let differs = |value: &Value| !value.is_null() && value != &candidate;
    if differs(&current) {
        write(&owner, &Value::Bool(false))?;
        return Ok(Value::Null);
    }
    let snapshot = read(&instances.join("v2+owners"), Value::Null)?;
    let initial = &snapshot[id.as_str()];
    let paths = visits(&app.settings)?.remove(&name).unwrap_or_default();
    let other = |path: &str| path != key && legacy_name(path) == name;
    let open_conflict = app.inner.lock().unwrap().workspaces.iter().any(|w| w.path.to_str().is_some_and(other));
    let conflict = differs(initial) || open_conflict || paths.keys().any(|path| path != key);
    match conflict.then_some(true).or_else(|| sibling_collision(&app.scope, key)) {
        Some(true) => {
            write(&owner, &Value::Bool(false))?;
            return Ok(Value::Null);
        }
        None => return Ok(Value::Null),
        Some(false) => {}
    }
    if let (Ok(created), Ok(saved)) = (fs::metadata(key).and_then(|m| m.created()), metadata.modified())
        && created > saved
    {
        return Ok(Value::Null);
    }
    if current.is_null() {
        if initial.is_null() {
            // A client timestamp can rule out a late visit, never establish uniqueness.
            let saved = metadata.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
            let visit = paths.get(key).copied().flatten();
            if visit.zip(saved).is_none_or(|(visit, saved)| u128::from(visit) > saved.as_millis()) {
                return Ok(Value::Null);
            }
        }
        write(&owner, &candidate)?;
    }
    read(&legacy, Value::Null)
}

/// Snapshot initial candidates before the launcher updates lastAccessed.
/// Check individual files and sibling conflicts only when reading legacy history.
pub(crate) fn remember_legacy_owners(settings: &crate::settings::Settings) -> Result<(), Error> {
    let instances = &settings.location.instances;
    let snapshot = instances.join("v2+owners");
    if !instances.is_dir() || snapshot.try_exists().map_err(|_| failed())? {
        return Ok(());
    }
    let _lock = lock_owners(instances)?;
    if snapshot.try_exists().map_err(|_| failed())? {
        return Ok(());
    }
    let mut candidates = json!({});
    for (name, paths) in visits(settings)? {
        candidates[format!("{:x}", Sha256::digest(name))] = if paths.len() == 1 {
            json!(format!("{:x}", Sha256::digest(paths.keys().next().unwrap())))
        } else {
            Value::Bool(false)
        };
    }
    write(&snapshot, &candidates)
}

/// A workspace ID maps to its root folder. A directory key retains the supplied
/// spelling, including when it belongs to an open project's linked checkout.
async fn instance_file(app: &crate::App, id: &str) -> Result<(PathBuf, String), Error> {
    let key = match app.workspace(id) {
        Ok(workspace) => workspace.path.to_string_lossy().into_owned(),
        Err(error) => {
            let workspaces = app.inner.lock().unwrap().workspaces.clone();
            let mut owned = workspaces.iter().any(|w| w.path.to_str() == Some(id));
            if !owned {
                for w in &workspaces {
                    let Some(directory) = crate::fs_util::paths::canonical_for(&app.scope, &w.path, id) else {
                        continue;
                    };
                    if crate::worktrees::ownership::capture_directory(app, w, &directory)
                        .await
                        .is_some_and(|proof| proof.history_live(&w.path, &directory))
                        && crate::fs_util::paths::canonical_for(&app.scope, &w.path, id).as_ref() == Some(&directory)
                        && app.workspace(&w.id.to_string()).is_ok()
                    {
                        owned = true;
                        break;
                    }
                }
            }
            if !owned {
                return Err(error);
            }
            id.to_owned()
        }
    };
    let instances = &app.settings.location.instances;
    fs::create_dir_all(instances).map_err(|_| failed())?;
    // '+' is outside the legacy alphabet. Hash the exact key, including its spelling.
    let file = instances.join(format!("v2+{:x}.json", Sha256::digest(&key)));
    Ok((file, key))
}

pub async fn instance(
    State(app): State<Shared>,
    Param(id): Param<String>,
    request: Request,
) -> Result<Response, Error> {
    let empty = || json!(Instance::default());
    let value = match *request.method() {
        Method::GET => {
            let (file, key) = instance_file(&app, &id).await?;
            let stored = if file.try_exists().map_err(|_| failed())? {
                read(&file, Value::Null)?
            } else {
                legacy_history(&app, &key)?
            };
            // `{ ...DEFAULT_INSTANCE_DATA, ...parsed }`
            let mut data = empty();
            if let Value::Object(stored) = stored {
                data.as_object_mut().unwrap().extend(stored);
            }
            return Ok(Json(data).into_response());
        }
        Method::PUT => {
            let Json(data) = Json::<Instance>::from_request(request, &app).await.map_err(
                |_: axum::extract::rejection::JsonRejection| error(Status::BAD_REQUEST, "Invalid instance data"),
            )?;
            json!(data)
        }
        // An empty document shadows the legacy fallback for this exact key, even after a restart.
        Method::DELETE => empty(),
        _ => return Ok(unavailable()),
    };
    let (file, _) = instance_file(&app, &id).await?;
    write(&file, &value)?;
    app.emit(json!({"type":"instance.dataChanged","instanceId":id,"data":value}));
    Ok(Status::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, Workspace, auth, files::watch::Watches, opencode::Native, settings};
    use std::{sync::Arc, time::Duration};

    struct History(Shared);

    impl History {
        fn new() -> Self {
            Self(Self::start(crate::shared::test_dir("history")))
        }

        fn start(root: PathBuf) -> Shared {
            let auth = auth::Auth::new(auth::Settings {
                username: "test".into(),
                password: None,
                file: None,
                cookie: "test".into(),
                token: false,
                managed_local: false,
                skip: true,
                idle: Duration::from_secs(60),
                absolute: Duration::from_secs(60),
            })
            .unwrap();
            let location = settings::document::Location::resolve(root.to_str().unwrap());
            Arc::new(App::new(
                auth,
                0,
                root.clone(),
                root,
                false,
                settings::Settings::new(location),
                Value::Null,
                Native::test_connection(([127, 0, 0, 1], 9).into()),
                PathBuf::new(),
                None,
                Watches::new(tokio::sync::mpsc::channel(1).0),
            ))
        }

        fn restart(&mut self) {
            self.0 = Self::start(self.0.root.clone());
        }

        fn recents(&self, rows: &[Value]) {
            fs::write(&self.0.settings.location.state, json!({"ui":{"recentFolders":rows}}).to_string()).unwrap();
        }

        fn legacy(&self, key: &str, data: &str) -> PathBuf {
            let instances = &self.0.settings.location.instances;
            fs::create_dir_all(instances).unwrap();
            let file = instances.join(format!("{}.json", legacy_name(key)));
            fs::write(&file, data).unwrap();
            file
        }

        fn open(&self, path: PathBuf) -> String {
            fs::create_dir_all(&path).unwrap();
            let key = path.to_str().unwrap().to_owned();
            self.0.inner.lock().unwrap().workspaces.push(Workspace {
                id: Uuid::new_v4(),
                request_id: None,
                path,
                name: None,
                status: "ready",
                proxy_path: String::new(),
                binary_id: PathBuf::new(),
                binary_label: String::new(),
                created_at: String::new(),
                updated_at: String::new(),
                location: Value::Null,
                temporary: None,
            });
            key
        }

        async fn request(&self, key: &str, method: Method, body: Value) -> Response {
            let request = Request::builder()
                .method(method)
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body.to_string()))
                .unwrap();
            instance(State(self.0.clone()), Param(key.to_owned()), request).await.into_response()
        }

        async fn get(&self, key: &str) -> Value {
            let response = self.request(key, Method::GET, Value::Null).await;
            assert_eq!(response.status(), Status::OK);
            serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 4096).await.unwrap()).unwrap()
        }
    }

    impl Drop for History {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.root);
        }
    }

    #[tokio::test]
    async fn regression_boot_b1_distinct_projects_keep_separate_history() {
        let history = History::new();
        let a = history.open(history.0.root.join("mon projet"));
        let b = history.open(history.0.root.join("mon_projet"));
        let first =
            json!({"messageHistory":["first"],"agentModelSelections":{"plan":{"providerId":"p","modelId":"m"}}});
        assert_eq!(history.request(&a, Method::PUT, first.clone()).await.status(), Status::NO_CONTENT);
        assert_eq!(history.get(&a).await, first);
        let initial_b = history.get(&b).await;
        let second = json!({"messageHistory":["second"]});
        assert_eq!(history.request(&b, Method::PUT, second).await.status(), Status::NO_CONTENT);
        let after_put = history.get(&a).await;
        assert_eq!(history.request(&b, Method::DELETE, Value::Null).await.status(), Status::NO_CONTENT);
        let after_delete = history.get(&a).await;
        assert_eq!(
            (initial_b, after_put, after_delete),
            (json!(Instance::default()), first.clone(), first),
            "B before PUT, A after PUT B, A after DELETE B"
        );
    }

    #[tokio::test]
    async fn regression_boot_b3_history_round_trips_for_deep_projects() {
        let history = History::new();
        let parent = history.0.root.join("p".repeat(64));
        let prefix = legacy_name(parent.to_str().unwrap()).len() + 1;
        for width in [214, 215, 250] {
            let key = history.open(parent.join("x".repeat(width - prefix)));
            history.recents(&[json!({"path":key,"lastAccessed":1})]);
            let file = history.legacy(&key, r#"{"messageHistory":["old"]}"#);
            assert_eq!(history.get(&key).await["messageHistory"], json!(["old"]));
            let new = json!({"messageHistory":["new"]});
            let response = history.request(&key, Method::PUT, new).await;
            assert_eq!(
                response.status(),
                Status::NO_CONTENT,
                "existing readable history, filename length {}",
                file.file_name().unwrap().len()
            );
            assert_eq!(history.get(&key).await["messageHistory"], json!(["new"]));
            assert_eq!(history.request(&key, Method::DELETE, Value::Null).await.status(), Status::NO_CONTENT);
            assert_eq!(history.get(&key).await, json!(Instance::default()));
        }
        let key = history.open(parent.join("deep".repeat(48)));
        let new = json!({"messageHistory":["deep"]});
        assert_eq!(history.request(&key, Method::PUT, new).await.status(), Status::NO_CONTENT);
        assert_eq!(history.get(&key).await["messageHistory"], json!(["deep"]));
    }

    #[tokio::test]
    async fn regression_boot_reopened_before_migration_restores_history_and_models() {
        let mut history = History::new();
        let key = history.open(history.0.root.join("project"));
        let old =
            json!({"messageHistory":["original"],"agentModelSelections":{"plan":{"providerId":"p","modelId":"m"}}});
        let legacy = history.legacy(&key, &old.to_string());
        let saved = fs::metadata(&legacy).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
        // The previous version reopened this project without another PUT.
        history.recents(&[json!({"path":key,"lastAccessed":saved.as_millis() + 1})]);
        history.restart();
        history.open(key.clone().into());
        assert_eq!(history.get(&key).await, old);
        assert_eq!(fs::read_to_string(legacy).unwrap(), old.to_string());
    }

    #[tokio::test]
    async fn regression_boot_restricted_root_restores_history_and_models_after_restart() {
        let mut history = History::new();
        let key = history.open(history.0.root.clone());
        let old = json!({"messageHistory":["root"],"agentModelSelections":{"plan":{"providerId":"p","modelId":"m"}}});
        let legacy = history.legacy(&key, &old.to_string());
        history.recents(&[json!({"path":key,"lastAccessed":1})]);
        history.restart();
        history.open(history.0.root.clone());
        assert_eq!(history.get(&key).await, old);
        assert_eq!(fs::read_to_string(legacy).unwrap(), old.to_string());
    }

    #[tokio::test]
    async fn regression_boot_first_migration_rejects_a_sibling_missing_from_recents() {
        let mut history = History::new();
        let a = history.open(history.0.root.join("mon projet"));
        let b = history.0.root.join("mon_projet");
        fs::create_dir(&b).unwrap();
        let old = json!({"messageHistory":["A"],"agentModelSelections":{"plan":{"providerId":"p","modelId":"m"}}});
        let legacy = history.legacy(&a, &old.to_string());
        let saved = fs::metadata(&legacy).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
        // A left recents. B was opened without sending before the upgrade.
        history.0.inner.lock().unwrap().workspaces.clear();
        let b = history.open(b);
        history.recents(&[json!({"path":b,"lastAccessed":saved.as_millis() + 1})]);
        history.restart();
        history.open(b.clone().into());
        assert_eq!(history.get(&b).await, json!(Instance::default()));
        assert_eq!(history.request(&b, Method::DELETE, Value::Null).await.status(), Status::NO_CONTENT);
        assert_eq!(fs::read_to_string(legacy).unwrap(), old.to_string());
    }

    #[tokio::test]
    async fn regression_boot_reopen_after_launcher_refresh_keeps_the_preexisting_visit() {
        let mut history = History::new();
        let key = history.open(history.0.root.join("project"));
        let legacy = history.legacy(&key, r#"{"messageHistory":["original"]}"#);
        let saved = fs::metadata(&legacy).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
        let mut rows = (1..200).map(|i| json!({"path":format!("other-{i}"),"lastAccessed":i})).collect::<Vec<_>>();
        rows.push(json!({"path":key,"lastAccessed":saved.as_millis() - 1}));
        history.recents(&rows);
        history.restart();
        history.open(key.clone().into());
        rows.pop();
        rows.insert(0, json!({"path":key,"lastAccessed":saved.as_millis() + 1}));
        history.recents(&rows);
        assert_eq!(history.get(&key).await["messageHistory"], json!(["original"]));
    }

    #[tokio::test]
    async fn regression_boot_deleted_history_cannot_be_reclaimed_by_a_colliding_project() {
        let mut history = History::new();
        let a = history.open(history.0.root.join("mon projet"));
        let old = r#"{"messageHistory":["original"]}"#;
        let legacy = history.legacy(&a, old);
        history.recents(&[json!({"path":a,"lastAccessed":1})]);
        assert_eq!(history.get(&a).await["messageHistory"], json!(["original"]));
        assert_eq!(history.request(&a, Method::DELETE, Value::Null).await.status(), Status::NO_CONTENT);
        // Only B remains, with the original creation date: the claim must prevent reassignment.
        history.0.inner.lock().unwrap().workspaces.clear();
        let b = history.0.root.join("mon_projet");
        fs::rename(&a, &b).unwrap();
        history.recents(&[json!({"path":b,"lastAccessed":2})]);
        history.restart();
        let b = history.open(b);
        assert_eq!(history.get(&b).await, json!(Instance::default()));
        history.open(a.clone().into());
        assert_eq!(history.get(&a).await, json!(Instance::default()));
        assert_eq!(fs::read_to_string(legacy).unwrap(), old);
    }

    #[tokio::test]
    async fn regression_boot_closed_project_outside_recents_stays_ambiguous_with_clock_skew() {
        let mut history = History::new();
        let a = history.open(history.0.root.join("mon projet"));
        history.0.inner.lock().unwrap().workspaces.clear();
        let b = history.open(history.0.root.join("mon_projet"));
        let old = r#"{"messageHistory":["original"]}"#;
        let legacy = history.legacy(&a, old);
        let mut recent = (1..200).map(|i| json!({"path":format!("other-{i}"),"lastAccessed":i})).collect::<Vec<_>>();
        let saved = fs::metadata(&legacy).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
        history.recents(&recent);
        history.restart();
        // B appeared after migration, but its client's clock predates the document.
        recent.push(json!({"path":b,"lastAccessed":saved.as_millis() - 1}));
        history.recents(&recent);
        history.restart();
        history.open(b.clone().into());
        assert_eq!(history.get(&b).await, json!(Instance::default()));
        assert_eq!(fs::read_to_string(&legacy).unwrap(), old);
        let second = json!({"messageHistory":["B"]});
        assert_eq!(history.request(&b, Method::PUT, second).await.status(), Status::NO_CONTENT);
        assert_eq!(history.get(&b).await["messageHistory"], json!(["B"]));
        assert_eq!(history.request(&b, Method::DELETE, Value::Null).await.status(), Status::NO_CONTENT);
        assert_eq!(fs::read_to_string(&legacy).unwrap(), old);
        fs::remove_file(&history.0.settings.location.state).unwrap();
        history.0.inner.lock().unwrap().workspaces.clear();
        history.open(b.clone().into());
        assert_eq!(history.get(&b).await, json!(Instance::default()));
        history.0.inner.lock().unwrap().workspaces.clear();
        recent[199] = json!({"path":a,"lastAccessed":saved.as_millis() - 1});
        history.recents(&recent);
        history.open(a.clone().into());
        assert_eq!(history.get(&a).await, json!(Instance::default()));
        assert_eq!(fs::read_to_string(legacy).unwrap(), old);
    }

    #[tokio::test]
    async fn disputed_legacy_history_stays_unassigned_after_close_and_delete() {
        let history = History::new();
        let a = history.open(history.0.root.join("mon projet"));
        let b = history.open(history.0.root.join("mon_projet"));
        let old = r#"{"messageHistory":["unknown"]}"#;
        let legacy = history.legacy(&a, old);
        assert_eq!(history.get(&a).await, json!(Instance::default()));
        assert_eq!(history.get(&b).await, json!(Instance::default()));
        history.0.inner.lock().unwrap().workspaces.pop();
        history.recents(&[json!({"path":a,"lastAccessed":1})]);
        assert_eq!(history.get(&a).await, json!(Instance::default()));
        assert_eq!(history.request(&a, Method::DELETE, Value::Null).await.status(), Status::NO_CONTENT);
        assert_eq!(history.get(&a).await, json!(Instance::default()));
        assert_eq!(fs::read_to_string(legacy).unwrap(), old);
    }

    #[test]
    fn regression_boot_unrestricted_volume_root_has_no_siblings() {
        let root = if cfg!(windows) { r"Q:\" } else { "/" };
        assert_eq!(sibling_collision(Path::new(""), root), Some(false));
    }

    #[tokio::test]
    async fn regression_boot_positive_candidate_is_revoked_by_another_key_or_recent() {
        for recent_only in [false, true] {
            let mut history = History::new();
            let a = history.open(history.0.root.join("mon_projet"));
            let b = history.open(history.0.root.join("mon").join("projet"));
            let old = r#"{"messageHistory":["B"]}"#;
            let legacy = history.legacy(&b, old);
            history.recents(&[json!({"path":a,"lastAccessed":1})]);
            history.restart();
            history.open(a.clone().into());
            assert_eq!(history.get(&a).await["messageHistory"], json!(["B"]));

            if recent_only {
                history.recents(&[json!({"path":b,"lastAccessed":2})]);
                assert_eq!(history.get(&a).await, json!(Instance::default()));
            } else {
                history.recents(&[]);
                history.0.inner.lock().unwrap().workspaces.clear();
                history.open(b.clone().into());
                assert_eq!(history.get(&b).await, json!(Instance::default()));
            }

            history.recents(&[json!({"path":a,"lastAccessed":3})]);
            history.restart();
            history.open(a.clone().into());
            assert_eq!(history.get(&a).await, json!(Instance::default()));
            assert_eq!(fs::read_to_string(legacy).unwrap(), old);
        }
    }

    #[tokio::test]
    async fn regression_boot_conflict_with_initial_candidate_survives_removal_from_recents() {
        conflict_with_initial_candidate(false).await;
    }

    #[tokio::test]
    async fn regression_boot_conflict_with_initial_candidate_survives_project_recreation() {
        conflict_with_initial_candidate(true).await;
    }

    async fn conflict_with_initial_candidate(recreate: bool) {
        let mut history = History::new();
        let a = history.open(history.0.root.join("mon_projet"));
        let b = history.open(history.0.root.join("mon").join("projet"));
        let old = r#"{"messageHistory":["B"]}"#;
        let legacy = history.legacy(&b, old);
        history.recents(&[json!({"path":a,"lastAccessed":1})]);
        history.restart();

        if recreate {
            // Cross a filesystem clock tick and avoid Windows birth-time reuse at the same path.
            fs::rename(history.0.root.join("mon"), history.0.root.join("previous")).unwrap();
            tokio::time::sleep(Duration::from_millis(25)).await;
            fs::create_dir_all(&b).unwrap();
            if let (Ok(created_a), Ok(created_b)) =
                (fs::metadata(&a).unwrap().created(), fs::metadata(&b).unwrap().created())
            {
                let saved = fs::metadata(&legacy).unwrap().modified().unwrap();
                assert!(created_a <= saved && saved < created_b);
            }
        }
        history.recents(&[json!({"path":b,"lastAccessed":2})]);
        history.open(b.clone().into());
        assert_eq!(history.get(&b).await, json!(Instance::default()));

        history.recents(&[json!({"path":a,"lastAccessed":3})]);
        history.restart();
        history.open(a.clone().into());
        assert_eq!(history.get(&a).await, json!(Instance::default()));
        assert_eq!(fs::read_to_string(legacy).unwrap(), old);
    }

    #[test]
    fn legacy_files_follow_the_reference_names() {
        assert_eq!(legacy_name(r"C:\Users\Ana\Mon Projet"), "c_users_ana_mon_projet");
        assert_eq!(legacy_name("/home/ana/étude__x/"), "home_ana_tude_x");
        assert_eq!(legacy_name("a.b-c"), "a.b-c");
        assert_eq!(legacy_name("___"), "");
        assert_eq!(legacy_name("___A__B___"), "a_b");
        assert_eq!(legacy_name("Café/Project"), "caf_project");
    }

    #[test]
    fn write_and_read_bounded_round_trip_and_enforce_limit() {
        let dir = crate::shared::test_dir("storage-roundtrip");
        let file = dir.join("doc.json");
        assert_eq!(read_bounded(&file, json!({"missing": true}), 128).unwrap(), json!({"missing": true}));
        let payload = json!({"k": "value", "n": 42});
        write(&file, &payload).unwrap();
        assert_eq!(read_bounded(&file, json!(null), 128).unwrap(), payload);
        assert!(read_bounded(&file, json!(null), 8).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
