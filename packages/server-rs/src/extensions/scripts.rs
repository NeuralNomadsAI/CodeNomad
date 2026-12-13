//! Panel scripts: right-panel extensions written in JavaScript/TypeScript (PsychoScript) for
//! the Rune application. A package is a ZIP of `manifest.json` and its script modules (`init.js`,
//! `init.ts`, `init.jsx`, or `init.tsx` plus helper `.js`/`.ts`/`.jsx`/`.tsx`/`.json` files, and with
//! `opencode.agents` the OpenCode agents and skills it adds under `opencode/`); the
//! application runs the modules and reaches this backend through `call`, which answers only the
//! methods of the package's own permissions. Their store is apart from the HTML panel extensions'.

use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{Cursor, Read},
    path::{Path as FsPath, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use axum::{
    Extension,
    extract::{Path, Query, Request, State},
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use super::{
    CONFLICT, DISABLED, Failure, INVALID, LIMIT, MISSING, Manifest, UNAVAILABLE, ZIP_LIMIT, digest, payload,
    payload_bytes, response, valid_fields,
};
use crate::{App, Shared, Workspace, auth::Principal, opencode, opencode_settings, storage, unavailable};

const STORE: &str = "panel-scripts.json";
const STORE_LOCK: &str = "panel-scripts.lock";
const STORE_LIMIT: usize = 16 * 1024 * 1024;
const REQUEST_LIMIT: usize = ZIP_LIMIT.div_ceil(3) * 4 + 4096;
pub(super) const MODULES: usize = 16;
const PREFERENCES_LIMIT: usize = 4096;
pub(super) const CALL_TIMEOUT: Duration = Duration::from_secs(19);
pub(super) const MANIFEST: Failure = (Status::BAD_REQUEST, "manifest");
const CATALOG: &str = "https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad-Panels/main/catalog.json";
const RELEASES: &str = "https://github.com/NeuralNomadsAI/CodeNomad-Panels/releases/download";
const PERMISSIONS: [&str; 16] = [
    "session.context",
    "session.images.read",
    "session.images.prompts",
    "composer.prefill",
    "images.conversation",
    AGENTS,
    "panel.preferences",
    "panel.clipboard",
    "panel.links",
    "repository.workItems.read",
    "repository.worktrees.read",
    "repository.worktrees.write",
    "panel.notes",
    "integration.viewport",
    "plugin.data",
    "plugin.actions",
];
const ENTRIES: [&str; 4] = ["init.js", "init.ts", "init.tsx", "init.jsx"];
pub(super) static MODULE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9_-]{0,39}\.(?:js|ts|jsx|tsx|json)$").unwrap());
/// While enabled, the package's OpenCode agents and skills are added to OpenCode.
pub(super) const AGENTS: &str = "opencode.agents";
/// What a package holding `AGENTS` carries for OpenCode: agents, skills and their notices.
pub(super) static OPENCODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^opencode/(?:agents/[a-z][a-z0-9-]{0,39}\.md|skills/[a-z][a-z0-9-]{0,63}/SKILL\.md|[A-Za-z0-9][A-Za-z0-9._-]{0,63}\.(?:md|txt))$",
    )
    .unwrap()
});
/// The lease `extension-agents.ts` reads at most this much of.
const AGENTS_LEASE_LIMIT: usize = 1024 * 1024 - 64;
static RELEASE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$").unwrap());
static FETCH: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::custom(|redirect| {
            let target = redirect.url();
            if redirect.previous().first().and_then(reqwest::Url::host_str) == Some("github.com")
                && redirect.previous().len() <= 3
                && target.scheme() == "https"
                && matches!(
                    target.host_str(),
                    Some("github.com" | "release-assets.githubusercontent.com" | "objects.githubusercontent.com")
                )
                && target.port().is_none()
                && target.username().is_empty()
                && target.password().is_none()
                && target.fragment().is_none()
            {
                redirect.follow()
            } else {
                redirect.stop()
            }
        }))
        .build()
        .expect("static client")
});

pub fn routes() -> axum::Router<Shared> {
    routes_from(CatalogueSource { index: CATALOG.into(), releases: RELEASES.into() })
}

#[derive(Clone)]
struct CatalogueSource {
    index: Arc<str>,
    releases: Arc<str>,
}

fn routes_from(source: CatalogueSource) -> axum::Router<Shared> {
    use axum::routing::{any, get, post, put};
    axum::Router::new()
        .route("/api/panel-scripts", get(root).post(root))
        .route("/api/panel-scripts/inspect", post(inspect))
        .route("/api/panel-scripts/catalog", get(catalog))
        .route("/api/panel-scripts/catalog/install", post(catalog_install))
        .route("/api/panel-scripts/integrations", get(super::scripts_integration::integrations_catalog))
        .route("/api/panel-scripts/integrations/install", post(super::scripts_integration::integration_install))
        .route("/api/panel-scripts/dev-folder", post(super::script_dev_folder::dev_folder))
        .route("/api/panel-scripts/{id}", any(change))
        .route("/api/panel-scripts/{id}/sources", get(sources))
        .route("/api/panel-scripts/{id}/call", post(call))
        .route("/api/panel-scripts/{id}/data", put(super::script_plugin_data::put_data))
        .route("/api/panel-scripts/{id}/worktree", post(confirm_worktree))
        .route("/api/panel-scripts/{id}/viewport-frame", post(super::scripts_integration::viewport_frame))
        .layer(Extension(source))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub(super) manifest: Manifest,
    pub(super) files: BTreeMap<String, String>,
    pub(super) digest: String,
    pub(super) enabled: bool,
    #[serde(default)]
    pub(super) preferences: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) plugin_id: Option<String>,
}

impl Record {
    pub(super) fn effective_plugin_id(&self) -> &str {
        self.plugin_id.as_deref().unwrap_or(&self.manifest.id)
    }
}

pub(super) fn valid_manifest(m: &Manifest) -> bool {
    let unique = m.permissions.iter().enumerate().all(|(i, p)| !m.permissions[..i].contains(p));
    m.api_version == 1
        && unique
        && m.permissions.iter().any(|p| p == "session.context")
        && m.permissions.iter().all(|p| PERMISSIONS.contains(&p.as_str()))
        && (!m.permissions.iter().any(|p| p == "session.images.prompts")
            || m.permissions.iter().any(|p| p == "session.images.read"))
        && (!m.permissions.iter().any(|p| p == "repository.worktrees.read")
            || m.permissions.iter().any(|p| p == "repository.workItems.read"))
        && (!m.permissions.iter().any(|p| p == "repository.worktrees.write")
            || m.permissions.iter().any(|p| p == "repository.worktrees.read"))
        && valid_fields(m)
}

/// The central directory's own entry count: `ZipArchive` indexes by name and folds duplicates.
fn central_entries(bytes: &[u8], start: u64) -> Option<usize> {
    let mut offset = usize::try_from(start).ok().filter(|offset| *offset <= bytes.len())?;
    let mut count = 0;
    while bytes.get(offset..offset + 4)? == b"PK\x01\x02" {
        let head = bytes.get(offset..offset + 46)?;
        offset +=
            46 + [28, 30, 32].iter().map(|i| u16::from_le_bytes([head[*i], head[*i + 1]]) as usize).sum::<usize>();
        count += 1;
    }
    bytes.get(offset..offset + 4).filter(|end| *end == b"PK\x05\x06").map(|_| count)
}

fn archive(bytes: Vec<u8>) -> Result<Record, Failure> {
    if bytes.len() > ZIP_LIMIT {
        return Err(LIMIT);
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(&bytes)).map_err(|_| INVALID)?;
    if !(2..=MODULES + 1).contains(&zip.len())
        || central_entries(&bytes, zip.central_directory_start()) != Some(zip.len())
    {
        return Err(INVALID);
    }
    let (mut manifest, mut files, mut total) = (None, BTreeMap::new(), 0);
    for index in 0..zip.len() {
        let entry = zip.by_index(index).map_err(|_| INVALID)?;
        let name = String::from_utf8(entry.name_raw().to_vec()).map_err(|_| INVALID)?;
        let limit = if name == "manifest.json" { 4096 } else { ZIP_LIMIT - total };
        if (name != "manifest.json" && !MODULE.is_match(&name) && !OPENCODE.is_match(&name))
            || entry.encrypted()
            || !entry.is_file()
            || entry.unix_mode().is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err(INVALID);
        }
        if entry.size() > limit as u64 {
            return Err(LIMIT);
        }
        let (mut contents, declared) = (Vec::new(), entry.size());
        entry.take(limit as u64 + 1).read_to_end(&mut contents).map_err(|_| INVALID)?;
        total += contents.len();
        if contents.len() > limit || total > ZIP_LIMIT {
            return Err(LIMIT);
        }
        if contents.len() as u64 != declared {
            return Err(INVALID);
        }
        let text = String::from_utf8(contents).map_err(|_| if name == "manifest.json" { MANIFEST } else { INVALID })?;
        if name == "manifest.json" {
            manifest = Some(text);
        } else {
            files.insert(name, text);
        }
    }
    let mut manifest: Manifest = serde_json::from_str(&manifest.ok_or(MANIFEST)?).map_err(|_| MANIFEST)?;
    manifest.name = manifest.name.trim().into();
    manifest.author = manifest.author.trim().into();
    manifest.license = manifest.license.trim().into();
    if !valid_manifest(&manifest) {
        return Err(MANIFEST);
    }
    if !valid_files(&manifest, &files) {
        return Err(INVALID);
    }
    Ok(Record {
        manifest,
        files,
        digest: format!("{:x}", Sha256::digest(&bytes)),
        enabled: false,
        preferences: json!({}),
        plugin_id: None,
    })
}

async fn parse(app: &App, bytes: Vec<u8>) -> Result<Record, Failure> {
    let permit = app.extension_jobs.clone().try_acquire_owned().map_err(|_| UNAVAILABLE)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        archive(bytes)
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}

fn decode(value: String) -> Result<Vec<u8>, Failure> {
    if value.len() > ZIP_LIMIT.div_ceil(3) * 4 {
        return Err(LIMIT);
    }
    STANDARD.decode(value).map_err(|_| INVALID)
}

pub(super) fn has_entry(files: &BTreeMap<String, String>) -> bool {
    let mut found = None;
    for entry in ENTRIES {
        if files.contains_key(entry) {
            if found.is_some() {
                return false;
            }
            found = Some(entry);
        }
    }
    found.is_some_and(|entry| files.get(entry).is_some_and(|text| !text.trim().is_empty()))
}

/// The stored records as written, including those this version cannot run.
fn stored(app: &App) -> Result<Vec<Value>, Failure> {
    let data = storage::read_bounded(&app.data.join(STORE), json!({"version":1,"records":[]}), STORE_LIMIT)
        .map_err(|_| UNAVAILABLE)?;
    match (data["version"].as_u64(), data["records"].as_array()) {
        (Some(1), Some(records)) if records.len() <= 32 => Ok(records.clone()),
        _ => Err(UNAVAILABLE),
    }
}

/// A stored record this version runs. An older (Luau) or a newer package is not one: it stays
/// hidden and kept, so that it never takes the other packages down with it.
fn known(raw: &Value) -> Option<Record> {
    let row: Record = serde_json::from_value(raw.clone()).ok()?;
    runnable(&row).then_some(row)
}

/// One entry module among script modules, and OpenCode files exactly when `AGENTS` is held:
/// then at least one agent or skill.
pub(super) fn valid_files(manifest: &Manifest, files: &BTreeMap<String, String>) -> bool {
    let agents = manifest.permissions.iter().any(|p| p == AGENTS);
    has_entry(files)
        && files.keys().all(|name| MODULE.is_match(name) || agents && OPENCODE.is_match(name))
        && (!agents || files.keys().any(|name| agent_path(name).is_some()))
}

/// An agent or skill file's path under `opencode/`, as the lease names it.
fn agent_path(name: &str) -> Option<&str> {
    name.strip_prefix("opencode/").filter(|path| path.starts_with("agents/") || path.starts_with("skills/"))
}

struct CachedStore {
    path: PathBuf,
    raw: Vec<u8>,
    records: Arc<Vec<Record>>,
}

static STORE_CACHE: LazyLock<Mutex<Vec<CachedStore>>> = LazyLock::new(|| Mutex::new(Vec::new()));
const STORE_CACHE_CAP: usize = 8;
const STORE_LOCK_WAIT: Duration = Duration::from_millis(250);
const STORE_LOCK_POLL: Duration = Duration::from_millis(10);

fn read_store_bytes(path: &FsPath) -> Result<Option<Vec<u8>>, Failure> {
    match File::open(path) {
        Ok(file) => {
            let mut bytes = Vec::new();
            file.take((STORE_LIMIT + 1) as u64).read_to_end(&mut bytes).map_err(|_| UNAVAILABLE)?;
            if bytes.len() > STORE_LIMIT { Err(UNAVAILABLE) } else { Ok(Some(bytes)) }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(UNAVAILABLE),
    }
}

fn parse_store_bytes(bytes: &[u8]) -> Result<Vec<Record>, Failure> {
    let data: Value = serde_json::from_slice(bytes).map_err(|_| UNAVAILABLE)?;
    let raw_records = match (data["version"].as_u64(), data["records"].as_array()) {
        (Some(1), Some(records)) if records.len() <= 32 => records,
        _ => return Err(UNAVAILABLE),
    };
    let rows: Vec<Record> = raw_records.iter().filter_map(known).collect();
    let mut ids = std::collections::HashSet::new();
    let unique = rows.iter().all(|row| ids.insert(row.manifest.id.as_str()));
    drop(ids);
    if unique { Ok(rows) } else { Err(UNAVAILABLE) }
}

/// Reads and validates the store, reusing the parsed records when the exact on-disk bytes are
/// unchanged so hot-path grant checks and reads do not re-parse megabytes of JSON per call.
fn read_cached(app: &App) -> Result<Arc<Vec<Record>>, Failure> {
    let path = app.data.join(STORE);
    let Some(bytes) = read_store_bytes(&path)? else {
        invalidate_store_cache(app);
        return Ok(Arc::new(Vec::new()));
    };
    if let Ok(cache) = STORE_CACHE.lock()
        && let Some(entry) = cache.iter().find(|entry| entry.path == path && entry.raw == bytes)
    {
        return Ok(Arc::clone(&entry.records));
    }
    let records = Arc::new(parse_store_bytes(&bytes)?);
    if let Ok(mut cache) = STORE_CACHE.lock() {
        if let Some(pos) = cache.iter().position(|entry| entry.path == path) {
            cache.remove(pos);
        } else if cache.len() >= STORE_CACHE_CAP {
            cache.remove(0);
        }
        cache.push(CachedStore { path, raw: bytes, records: Arc::clone(&records) });
    }
    Ok(records)
}

fn invalidate_store_cache(app: &App) {
    let path = app.data.join(STORE);
    if let Ok(mut cache) = STORE_CACHE.lock() {
        cache.retain(|entry| entry.path != path);
    }
}

pub(super) fn read(app: &App) -> Result<Vec<Record>, Failure> {
    Ok((*read_cached(app)?).clone())
}

/// Writes `records` beside the stored ones this version cannot run, except one that a record of
/// the same id replaces.
fn persist(app: &App, records: &[Record]) -> Result<(), Failure> {
    let mut all: Vec<Value> = stored(app)?
        .into_iter()
        .filter(|raw| {
            known(raw).is_none() && !records.iter().any(|row| raw["manifest"]["id"] == row.manifest.id.as_str())
        })
        .collect();
    all.extend(records.iter().map(|row| json!(row)));
    let value = json!({"version":1,"records":all});
    if all.len() > 32 || value.to_string().len() > STORE_LIMIT {
        return Err(LIMIT);
    }
    storage::write(&app.data.join(STORE), &value).map_err(|_| UNAVAILABLE)?;
    invalidate_store_cache(app);
    Ok(())
}

fn try_lock_store(app: &App) -> Result<File, Failure> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(app.data.join(STORE_LOCK))
        .map_err(|_| UNAVAILABLE)?;
    file.try_lock().map_err(|_| BUSY)?;
    Ok(file)
}

// Keep the comparison and atomic write together even when backends share a profile.
pub(super) fn lock_store(app: &App) -> Result<File, Failure> {
    let deadline = std::time::Instant::now() + STORE_LOCK_WAIT;
    loop {
        match try_lock_store(app) {
            Ok(file) => return Ok(file),
            Err(failure) if failure == BUSY => {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    return Err(UNAVAILABLE);
                }
                std::thread::sleep(remaining.min(STORE_LOCK_POLL));
            }
            Err(failure) => return Err(failure),
        }
    }
}

pub(super) fn save(app: &App, records: &[Record]) -> Result<(), Failure> {
    persist(app, records)?;
    app.emit(json!({"type":"storage.stateChanged","owner":"panelScripts","value":{}}));
    super::lifecycle::refresh_agents(agents_lease_for(records));
    Ok(())
}

/// Puts the reviewed `record` among `data`. A replacement respects a previous opt-out
/// under the store lock. `seen` is the installed digest the caller read before deciding
/// (`Some(None)`: not installed); another digest by now means the package changed meanwhile.
/// `false`: these exact bytes are already installed, nothing changes.
fn place(data: &mut Vec<Record>, mut record: Record, seen: Option<Option<&str>>) -> Result<bool, Failure> {
    let position = data.iter().position(|row| row.manifest.id == record.manifest.id);
    if seen.is_some_and(|seen| seen != position.map(|position| data[position].digest.as_str())) {
        return Err(CONFLICT);
    }
    if let Some(position) = position
        && data[position].digest == record.digest
    {
        if data[position].plugin_id == record.plugin_id {
            return Ok(false);
        }
        // Backfilling legacy `None -> Some(effective_plugin_id)` keeps the existing trust binding;
        // changing ownership to a different plugin falls through as a replacement.
        if data[position].plugin_id.is_none()
            && record.plugin_id.as_deref() == Some(data[position].effective_plugin_id())
        {
            data[position].plugin_id = record.plugin_id;
            return Ok(true);
        }
    }
    if let Some(position) = position {
        let previous = data.remove(position);
        record.enabled &= previous.enabled;
        record.preferences = previous.preferences;
    }
    data.push(record);
    Ok(true)
}

/// Runs a locked panel-scripts store mutation on Tokio's blocking pool so lock contention waits
/// and atomic fsync writes never block the single-threaded async reactor.
pub(super) async fn with_store_lock<T: Send + 'static>(
    app: &Shared,
    f: impl FnOnce(&App) -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let _locked = lock_store(&app)?;
        f(&app)
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}

#[cfg(test)]
pub(super) fn store(app: &App, record: Record, seen: Option<Option<&str>>) -> Result<Value, Failure> {
    let _locked = lock_store(app)?;
    let mut data = read(app)?;
    if place(&mut data, record, seen)? {
        save(app, &data)?;
    }
    Ok(json!({"installed":true}))
}

pub(super) async fn store_async(app: &Shared, record: Record, seen: Option<Option<String>>) -> Result<Value, Failure> {
    with_store_lock(app, move |app| {
        let mut data = read(app)?;
        if place(&mut data, record, seen.as_ref().map(|seen| seen.as_deref()))? {
            save(app, &data)?;
        }
        Ok(json!({"installed":true,"activationHandled":true}))
    })
    .await
}

/// The store lock is held by another write: worth another try, unlike any other failure.
pub(super) const BUSY: Failure = (axum::http::StatusCode::SERVICE_UNAVAILABLE, "busy");

/// The installed packages this version runs.
pub(super) fn installed(app: &App) -> Result<Arc<Vec<Record>>, Failure> {
    read_cached(app)
}

/// Whether the store would run `record` once stored (an unrunnable one would hide the panel it replaces).
pub(super) fn runnable(record: &Record) -> bool {
    valid_manifest(&record.manifest)
        && digest(&record.digest)
        && valid_files(&record.manifest, &record.files)
        && record.plugin_id.as_deref().is_none_or(super::script_plugin_data::valid_plugin_id)
}

/// Replaces the installed package of `record`'s id, still at exactly `seen`, by `record` with its enabled
/// state and preferences: an update the user already consented to (see `follow_integration_panels`).
pub(super) fn follow(app: &App, record: Record, seen: &str) -> Result<(), Failure> {
    let _locked = try_lock_store(app)?;
    let mut data = read(app)?;
    let position =
        data.iter().position(|row| row.manifest.id == record.manifest.id && row.digest == seen).ok_or(CONFLICT)?;
    // In place: the panel keeps its tab position.
    let previous = std::mem::replace(&mut data[position], record);
    (data[position].enabled, data[position].preferences) = (previous.enabled, previous.preferences);
    if data[position].plugin_id.is_none() {
        data[position].plugin_id = previous.plugin_id;
    }
    save(app, &data)
}

/// One integration panel follow-up at a time; the latest request made meanwhile runs right after it.
type FollowTarget =
    (String, crate::plugin_controls::snapshot::ControlLocation, Option<std::collections::HashSet<String>>);
/// Requests made meanwhile wait their turn, one per workspace and location (the latest one for each).
struct Following {
    running: bool,
    again: Vec<(Principal, FollowTarget)>,
}
static FOLLOWING: std::sync::Mutex<Following> = std::sync::Mutex::new(Following { running: false, again: Vec::new() });

pub(super) fn merge_follow_active_ids(
    existing: Option<std::collections::HashSet<String>>,
    incoming: Option<std::collections::HashSet<String>>,
) -> Option<std::collections::HashSet<String>> {
    match (existing, incoming) {
        (Some(mut a), Some(b)) => {
            a.extend(b);
            Some(a)
        }
        (None, _) | (_, None) => None,
    }
}

/// Checks, in the background, whether active integrations at `target`'s workspace and location ship newer
/// versions of installed panels.
pub(crate) fn follow_integrations(app: &Shared, principal: &Principal, target: FollowTarget) {
    {
        let mut state = FOLLOWING.lock().unwrap();
        if state.running {
            let same = |(_, (workspace, location, _)): &(Principal, FollowTarget)| {
                *workspace == target.0 && location.directory == target.1.directory
            };
            // One per workspace and location (so bounded by them): the latest request replaces the one waiting,
            // in its place in line, unioning active integration IDs so a concurrent read never drops a newly
            // active plugin; revoked sessions leave.
            state.again.retain(|queued| !queued.0.0.is_cancelled());
            match state.again.iter_mut().find(|queued| same(queued)) {
                Some(queued) => {
                    let merged = merge_follow_active_ids(queued.1.2.take(), target.2);
                    *queued = (principal.clone(), (target.0, target.1, merged));
                }
                None => state.again.push((principal.clone(), target)),
            }
            return;
        }
        state.running = true;
    }
    let (app, mut principal, mut target) = (app.clone(), principal.clone(), target);
    tokio::spawn(async move {
        loop {
            super::scripts_integration::follow_integration_panels(app.clone(), principal, target).await;
            let mut state = FOLLOWING.lock().unwrap();
            match (!state.again.is_empty()).then(|| state.again.remove(0)) {
                Some(next) => (principal, target) = next,
                None => {
                    state.running = false;
                    return;
                }
            }
        }
    });
}
fn listed(rows: &[Record]) -> Value {
    json!(
        rows.iter()
            .map(|row| {
                let mut item = json!({"manifest":&row.manifest,"digest":&row.digest,"enabled":row.enabled});
                if let Some(plugin_id) = &row.plugin_id {
                    item["pluginId"] = json!(plugin_id);
                }
                item
            })
            .collect::<Vec<_>>()
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Install {
    archive_base64: String,
    digest: String,
    installed: Option<String>,
    acknowledged: bool,
}

// Keep install bodies compatible with servers that reject unknown JSON fields.
pub(super) fn enable_by_default(req: &Request) -> bool {
    req.uri().query().is_some_and(|query| query.split('&').any(|pair| pair == "enableByDefault=true"))
}

async fn root(State(app): State<Shared>, Extension(principal): Extension<Principal>, req: Request) -> Response {
    let result = async {
        if req.method() == Method::GET {
            return Ok(listed(&read_cached(&app)?));
        }
        let enable = enable_by_default(&req);
        let p: Install = payload(req, REQUEST_LIMIT).await?;
        if !p.acknowledged || !digest(&p.digest) || p.installed.as_deref().is_some_and(|value| !digest(value)) {
            return Err(INVALID);
        }
        let mut record = parse(&app, decode(p.archive_base64)?).await?;
        if principal.0.is_cancelled() {
            return Err(DISABLED);
        }
        if record.digest != p.digest {
            return Err(CONFLICT);
        }
        record.enabled = enable;
        store_async(&app, record, Some(p.installed)).await
    }
    .await;
    response(result)
}

async fn inspect(State(app): State<Shared>, req: Request) -> Response {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Inspect {
        archive_base64: String,
    }
    response(
        async {
            let p: Inspect = payload(req, REQUEST_LIMIT).await?;
            let record = parse(&app, decode(p.archive_base64)?).await?;
            Ok(json!({"manifest":record.manifest,"digest":record.digest}))
        }
        .await,
    )
}

async fn change(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Change {
        digest: String,
        enabled: Option<bool>,
    }
    let removal = *req.method() == Method::DELETE;
    if !removal && *req.method() != Method::PATCH {
        return unavailable();
    }
    response(
        async {
            let p: Change = payload(req, 8192).await?;
            if principal.0.is_cancelled() {
                return Err(DISABLED);
            }
            if !digest(&p.digest) || p.enabled.is_some() == removal {
                return Err(INVALID);
            }
            with_store_lock(&app, move |app| {
                let mut data = read(app)?;
                let position = data.iter().position(|row| row.manifest.id == id).ok_or(MISSING)?;
                if data[position].digest != p.digest {
                    return Err(CONFLICT);
                }
                let removed_plugin = match p.enabled {
                    Some(enabled) => {
                        data[position].enabled = enabled;
                        None
                    }
                    None => Some(data.remove(position).effective_plugin_id().to_owned()),
                };
                save(app, &data)?;
                if removal {
                    // Its notes and pushed snapshots go with it, best effort once the store no longer lists it.
                    let _ = std::fs::remove_dir_all(super::script_notes::folder(app, &id));
                    if let Some(plugin_key) = removed_plugin.as_deref()
                        && !data.iter().any(|row| row.effective_plugin_id() == plugin_key)
                    {
                        app.panel_plugin_data.clear(&[plugin_key]);
                    }
                }
                Ok(json!({"changed":true}))
            })
            .await
        }
        .await,
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Exact {
    digest: String,
}

fn with_granted<T>(
    app: &App,
    id: &str,
    exact: &str,
    f: impl FnOnce(&Record) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let rows = read_cached(app)?;
    let record = rows.iter().find(|row| row.manifest.id == id).ok_or(MISSING)?;
    if record.digest != exact {
        return Err(CONFLICT);
    }
    if !record.enabled {
        return Err(DISABLED);
    }
    f(record)
}

/// Verifies the enabled package `id` is still at exactly `exact`, without cloning its modules.
pub(super) fn granted_check(app: &App, id: &str, exact: &str) -> Result<(), Failure> {
    with_granted(app, id, exact, |_| Ok(()))
}

/// Verifies the enabled package `id` is at `exact` and holds `permission`, without cloning its modules.
pub(super) fn granted_permission(app: &App, id: &str, exact: &str, permission: &str) -> Result<(), Failure> {
    with_granted(app, id, exact, |record| {
        if record.manifest.permissions.iter().any(|held| held == permission) { Ok(()) } else { Err(DISABLED) }
    })
}

async fn sources(
    State(app): State<Shared>,
    Path(id): Path<String>,
    query: Result<Query<Exact>, axum::extract::rejection::QueryRejection>,
) -> Response {
    response((|| {
        let Query(p) = query.map_err(|_| INVALID)?;
        // The script's own modules: OpenCode files are OpenCode's, never the panel's.
        let files: BTreeMap<String, String> = with_granted(&app, &id, &p.digest, |record| {
            Ok(record
                .files
                .iter()
                .filter(|(name, _)| MODULE.is_match(name))
                .map(|(name, text)| (name.clone(), text.clone()))
                .collect())
        })?;
        Ok(json!({"files": files}))
    })())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Call {
    instance_id: String,
    pub(super) digest: String,
    pub(super) method: String,
    #[serde(rename = "sessionID")]
    pub(super) session_id: Option<String>,
    #[serde(default)]
    pub(super) input: Value,
}

/// Each method's permission.
fn permission(method: &str) -> Option<&'static str> {
    Some(match method {
        "images.list" | "images.read" | "images.status" => "session.images.read",
        "conversation.status" | "conversation.open" | "conversation.startNew" => "images.conversation",
        "composer.references" => "composer.prefill",
        "preferences.get" | "preferences.set" => "panel.preferences",
        "workItems.list" | "workItems.open" => "repository.workItems.read",
        "worktrees.list" => "repository.worktrees.read",
        "worktrees.prepare" => "repository.worktrees.write",
        "notes.get" | "notes.set" | "notes.list" | "notes.delete" | "notes.open" => "panel.notes",
        "viewport.state" | "viewport.frame" | "viewport.input" => "integration.viewport",
        "plugin.getData" => "plugin.data",
        "plugin.action" => "plugin.actions",
        _ => return None,
    })
}

pub(super) fn valid_integration_id(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Removes host-local loopback viewport descriptors before returning a viewport call answer over
/// remote HTTPS or a saved-server relay so remote clients stay on `/viewport-frame` and never learn
/// loopback ports or tokens.
pub(crate) fn strip_host_loopback_endpoints(output: &mut Value) {
    if let Some(obj) = output.as_object_mut() {
        obj.remove("direct_stream");
        obj.remove("local_rgba");
    }
}

async fn call(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let remote = crate::auth::tls::https_only(&req).is_some();
    let work = async {
        let bytes = payload_bytes(req, super::script_notes::SET_REQUEST_BYTES).await?;
        let p: Call =
            serde_json::from_slice(&bytes).map_err(|_| if bytes.len() > 16 * 1024 { LIMIT } else { INVALID })?;
        let limit = match p.method.as_str() {
            "notes.set" => super::script_notes::SET_REQUEST_BYTES,
            "plugin.action" => super::script_plugin_data::MAX_ACTION_REQUEST_BYTES + 4096,
            _ => 16 * 1024,
        };
        if bytes.len() > limit {
            return Err(LIMIT);
        }
        let (needed, prompts, cached_prefs, plugin_record) = with_granted(&app, &id, &p.digest, |record| {
            let needed = permission(&p.method).ok_or(INVALID)?;
            if !record.manifest.permissions.iter().any(|held| held == needed) {
                return Err(DISABLED);
            }
            let prompts = p.method == "images.list"
                && record.manifest.permissions.iter().any(|held| held == "session.images.prompts");
            let prefs = (p.method == "preferences.get")
                .then(|| if record.preferences.is_object() { record.preferences.clone() } else { json!({}) });
            let plugin_record = p.method.starts_with("plugin.").then(|| record.clone());
            Ok((needed, prompts, prefs, plugin_record))
        })?;
        if let Some(prefs) = cached_prefs {
            return Ok(prefs);
        }
        if p.method == "preferences.set" {
            return preferences_set(&app, id, p.digest, p.input).await;
        }
        if p.method == "plugin.getData" && p.input.get("scope").and_then(Value::as_str) == Some("global") {
            let record = plugin_record.as_ref().ok_or(UNAVAILABLE)?;
            return super::script_plugin_data::get_global(&app, &id, record);
        }
        let workspace = app.workspace(&p.instance_id).map_err(|_| MISSING)?;
        let deadline = Instant::now() + CALL_TIMEOUT;
        let endpoint = app.native.acquire(deadline).await.map_err(|_| UNAVAILABLE)?;
        let _ = tokio::time::timeout_at(deadline, super::lifecycle::prepare(&app, &endpoint)).await;
        let session = p.session_id.as_deref();
        let plugin = |method: &'static str, session: Option<&str>, input: Value, limit: usize| {
            let (app, workspace, endpoint, session) =
                (app.clone(), workspace.clone(), endpoint.clone(), session.map(str::to_owned));
            async move {
                let remaining = deadline.saturating_duration_since(Instant::now());
                crate::sessions::pruning::panel_method(
                    &app,
                    &workspace,
                    &endpoint,
                    session.as_deref(),
                    method,
                    &input,
                    limit,
                    remaining,
                )
                .await
                .map_err(|()| UNAVAILABLE)
            }
        };
        let answer = match p.method.as_str() {
            "images.list" => {
                let Some(session) = session else { return Ok(json!({"status":"page","entries":[],"cursor":null})) };
                let mut input = json!({"sessionID": session, "prompts": prompts});
                if let Some(cursor) = p.input.as_str() {
                    input["cursor"] = json!(cursor);
                }
                plugin("images", Some(session), input, 1024 * 1024).await?
            }
            "images.read" => {
                let session = session.ok_or(INVALID)?;
                plugin(
                    "imageRead",
                    Some(session),
                    json!({"sessionID": session, "target": p.input["target"]}),
                    12 * 1024 * 1024,
                )
                .await?
            }
            "images.status" => {
                tokio::time::timeout_at(deadline, images_status(&app, &workspace, &endpoint, session, deadline))
                    .await
                    .map_err(|_| UNAVAILABLE)??
            }
            "workItems.list" | "workItems.open" | "worktrees.list" | "worktrees.prepare" => {
                tokio::time::timeout_at(deadline, work_items(&app, &workspace, &endpoint, session, &p.method, p.input))
                    .await
                    .map_err(|_| UNAVAILABLE)??
            }
            // The paths a prefill cites its images by: each target is checked again by the
            // plugin, and one it refuses leaves `null`.
            "composer.references" => {
                let session = session.ok_or(INVALID)?;
                let targets = p.input.as_array().filter(|targets| (1..=16).contains(&targets.len())).ok_or(INVALID)?;
                let mut paths = Vec::with_capacity(targets.len());
                for target in targets {
                    let found = plugin(
                        "imageReference",
                        Some(session),
                        json!({"sessionID": session, "target": target}),
                        16 * 1024,
                    )
                    .await?;
                    paths.push(found["path"].as_str().filter(|_| found["status"] == "path").map(str::to_owned));
                }
                json!({"paths": paths})
            }
            "conversation.status" => {
                let retry_granted = || granted_permission(&app, &id, &p.digest, needed).is_ok();
                let found = crate::sessions::pruning::panel_images_lookup(
                    &app,
                    &workspace,
                    &endpoint,
                    session,
                    deadline,
                    retry_granted,
                )
                .await
                .map_err(|()| UNAVAILABLE)?;
                json!({
                    "lookup": found["status"].as_str().filter(|status| matches!(*status, "found" | "absent")).unwrap_or("unknown"),
                    "imageCount": null,
                    "lastUsed": null,
                    "displayedIsImages": session.is_some() && found["sessionID"].as_str() == session,
                    "gitExclusion": null,
                })
            }
            method if method.starts_with("notes.") => {
                tokio::time::timeout_at(deadline, super::script_notes::call(&app, &endpoint, &workspace, &id, &p))
                    .await
                    .map_err(|_| UNAVAILABLE)??
            }
            method if method.starts_with("plugin.") => {
                let record = plugin_record.as_ref().ok_or(UNAVAILABLE)?;
                tokio::time::timeout_at(
                    deadline,
                    super::script_plugin_data::call(&app, &endpoint, &workspace, &id, record, &p, deadline),
                )
                .await
                .map_err(|_| UNAVAILABLE)??
            }
            "viewport.state" | "viewport.frame" | "viewport.input" => {
                let Some(sid) = session else {
                    return Ok(json!({"status": "unavailable"}));
                };
                let integration =
                    p.input["integration"].as_str().filter(|id| valid_integration_id(id)).ok_or(INVALID)?;
                let rpc_method = match p.method.as_str() {
                    "viewport.state" => "viewportState",
                    "viewport.frame" => "viewportFrame",
                    _ => "viewportInput",
                };
                let route = format!("neuralnomads.{integration}/{rpc_method}");
                let mut payload = if p.input.is_object() { p.input.clone() } else { json!({}) };
                if let Some(obj) = payload.as_object_mut() {
                    obj.insert("sessionID".into(), json!(sid));
                }
                let dir = crate::sessions::pruning::panel_session_directory(&app, &workspace, &endpoint, sid, deadline)
                    .await
                    .map_err(|()| UNAVAILABLE)?;
                granted_check(&app, &id, &p.digest)?;
                let resp = tokio::time::timeout_at(deadline, app.native.rpc(&endpoint, &route, &dir, &payload).send())
                    .await
                    .map_err(|_| UNAVAILABLE)?
                    .map_err(|_| UNAVAILABLE)?;
                if !resp.status().is_success() {
                    json!({"status": "unavailable"})
                } else {
                    let body: Value = super::scripts_integration::read_json_bounded(resp, 16 * 1024 * 1024).await?;
                    let mut output = body.get("output").cloned().unwrap_or(body);
                    if remote {
                        strip_host_loopback_endpoints(&mut output);
                    }
                    output
                }
            }
            mode => {
                let mode = if mode == "conversation.open" { "open" } else { "new" };
                let found =
                    plugin("imagesConversation", session, json!({"mode": mode, "title": "Design"}), 64 * 1024).await?;
                json!({"opened": found["status"] == "found", "created": found["created"] == true, "sessionID": found["sessionID"]})
            }
        };
        // The grant is checked again once the daemon has answered: a package disabled, replaced
        // or removed meanwhile gets nothing.
        granted_check(&app, &id, &p.digest)?;
        Ok(answer)
    };
    tokio::select! {
        biased;
        _ = principal.0.cancelled() => crate::auth::unauthorized().into_response(),
        result = work => response(result),
    }
}

async fn work_items(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<opencode::Endpoint>,
    session: Option<&str>,
    method: &str,
    input: Value,
) -> Result<Value, Failure> {
    use crate::worktrees::{fence, ownership};
    const FOREIGN: Failure = (Status::FORBIDDEN, "forbidden");
    let directory = || async {
        match session {
            Some(id) => opencode::session_location_at(app, endpoint, id).await.map_err(|_| UNAVAILABLE)?.ok_or(FOREIGN),
            None => Ok(workspace.path.to_string_lossy().into_owned()),
        }
    };
    opencode_settings::assert_current(app, endpoint, workspace, None).map_err(|_| UNAVAILABLE)?;
    let location = directory().await?;
    let owned =
        ownership::resolve_checked(app, workspace, &location, true).await.map_err(|_| UNAVAILABLE)?.ok_or(FOREIGN)?;
    let id = fence::identity(&owned.checkout);
    let _hold = fence::enter(std::slice::from_ref(&id)).ok_or(CONFLICT)?;
    let path = std::path::Path::new(&owned.directory);
    let answer = match method {
        "workItems.open" => crate::git::work_items::open(path, input).await.ok_or(INVALID)?,
        "workItems.list" => crate::git::work_items::list(path, input).await.ok_or(INVALID)?,
        "worktrees.list" => {
            crate::worktrees::linked::panel_work_item_branches(app, workspace, endpoint, &owned.checkout)
                .await
                .map_err(|_| UNAVAILABLE)?
        }
        "worktrees.prepare" => {
            let Some(session) = session else { return Ok(json!({"status":"no-session"})) };
            let target: crate::git::work_items::Target = serde_json::from_value(input).map_err(|_| INVALID)?;
            if !target.valid() {
                return Err(INVALID);
            }
            match crate::worktrees::linked::panel_items::plan(app, workspace, session, &target).await {
                Ok(plan) => json!({"status":"confirm","plan":plan,"target":target}),
                Err((status, _)) if status == Status::CONFLICT => json!({"status":"conflict"}),
                Err(_) => return Err(UNAVAILABLE),
            }
        }
        _ => return Err(INVALID),
    };
    if directory().await? != location
        || !ownership::resolve_checked(app, workspace, &location, true)
            .await
            .map_err(|_| UNAVAILABLE)?
            .is_some_and(|latest| latest.directory == owned.directory && fence::identity(&latest.checkout) == id)
    {
        return Err(CONFLICT);
    }
    opencode_settings::assert_current(app, endpoint, workspace, None).map_err(|_| UNAVAILABLE)?;
    Ok(answer)
}

async fn confirm_worktree(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    use crate::{
        git::work_items::Target,
        worktrees::linked::panel_items::{Plan, apply},
    };
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Confirmed {
        instance_id: String,
        digest: String,
        session_id: String,
        target: Target,
        plan: Plan,
    }
    let run = async {
        let Confirmed { instance_id, digest, session_id, target, plan } = payload(req, 16 * 1024).await?;
        if !target.valid() || !opencode::valid_id(&session_id) {
            return Err(INVALID);
        }
        let check_grant = move |app: &App| {
            let has_perm = with_granted(app, &id, &digest, |record| {
                Ok(record.manifest.permissions.iter().any(|permission| permission == "repository.worktrees.write"))
            })
            .map_err(|(status, _)| crate::error(status, "Panel worktree grant changed"))?;
            if !has_perm {
                return Err(crate::error(Status::FORBIDDEN, "Panel worktree permission is required"));
            }
            Ok(())
        };
        check_grant(&app).map_err(|_| DISABLED)?;
        let workspace = app.workspace(&instance_id).map_err(|_| MISSING)?;
        let endpoint = app.native.acquire(Instant::now() + CALL_TIMEOUT).await.map_err(|_| UNAVAILABLE)?;
        // A dropped window does not abandon a dispatched Git/worktree mutation.
        match tokio::spawn(apply(app, workspace, endpoint, principal, session_id, target, plan, check_grant))
            .await
            .map_err(|_| UNAVAILABLE)?
        {
            Ok(answer) => Ok(answer),
            Err((status, _)) if status == Status::CONFLICT => Ok(json!({"status":"conflict"})),
            Err(_) => Err(UNAVAILABLE),
        }
    };
    response(run.await)
}

async fn images_status(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<opencode::Endpoint>,
    session: Option<&str>,
    deadline: Instant,
) -> Result<Value, Failure> {
    use crate::worktrees::ownership::resolve_checked;
    const FOREIGN: Failure = (Status::FORBIDDEN, "forbidden");
    let current = || opencode_settings::assert_current(app, endpoint, workspace, None).map_err(|_| UNAVAILABLE);
    let session_directory = |id| async move {
        opencode::session_location_at(app, endpoint, id).await.map_err(|_| UNAVAILABLE)?.ok_or(FOREIGN)
    };
    current()?;
    let directory = match session {
        Some(id) => session_directory(id).await?,
        None => workspace.location["directory"]
            .as_str()
            .map_or_else(|| workspace.path.to_string_lossy().into_owned(), str::to_owned),
    };
    let location = resolve_checked(app, workspace, &directory, true).await.map_err(|_| UNAVAILABLE)?.ok_or(FOREIGN)?;
    current()?;
    let revalidate = || async {
        current()?;
        if let Some(id) = session
            && session_directory(id).await? != directory
        {
            return Err(CONFLICT);
        }
        let latest = resolve_checked(app, workspace, &directory, true).await.map_err(|_| UNAVAILABLE)?;
        if latest.is_none_or(|latest| latest.directory != location.directory || latest.checkout != location.checkout) {
            return Err(FOREIGN);
        }
        current()
    };
    let settings = match opencode_settings::image_settings(app, workspace, endpoint, &location.directory).await {
        Ok(settings) => Some(settings),
        Err(crate::subagent_depth::Fail::Status(Status::FORBIDDEN, _)) => return Err(FOREIGN),
        Err(_) => None,
    };
    revalidate().await?;
    let agents = opencode_settings::native_get(
        app,
        endpoint,
        "/api/agent",
        &[("location[directory]", location.directory.as_str())],
        deadline.saturating_duration_since(Instant::now()),
        4 * 1024 * 1024,
    )
    .await
    .map_err(|()| UNAVAILABLE)?;
    revalidate().await?;

    let generation = settings.as_ref().map(|settings| &settings["generation"]).filter(|group| !group.is_null());
    let design = agents["data"].as_array().and_then(|agents| agents.iter().find(|agent| agent["id"] == "design"));
    let version = design
        .and_then(|agent| agent["system"].as_str()?.strip_prefix("codenomad-design-content: "))
        .and_then(|rest| rest.lines().next()?.parse::<u32>().ok());
    Ok(json!({
        "generation": match generation {
            None => "unsupported",
            Some(group) if group["effective"] == false => "disabled",
            Some(_) => "available",
        },
        "imageModels": generation.and_then(|group| group["models"].as_array()).is_some_and(|models| !models.is_empty()),
        "designAgent": match (design, version) {
            (None, _) => "absent",
            (Some(_), Some(_)) => "present",
            (Some(_), None) => "user",
        },
        "contentVersion": version,
        "chatModelSeesImages": null,
    }))
}

async fn preferences_set(app: &Shared, id: String, exact: String, input: Value) -> Result<Value, Failure> {
    if !input.is_object() {
        return Ok(json!("invalid"));
    }
    if input.to_string().len() > PREFERENCES_LIMIT {
        return Ok(json!("too-large"));
    }
    with_store_lock(app, move |app| {
        let mut data = read(app)?;
        let position = data.iter().position(|row| row.manifest.id == id && row.digest == exact).ok_or(MISSING)?;
        if !data[position].enabled {
            return Err(DISABLED);
        }
        data[position].preferences = input;
        match persist(app, &data) {
            Err(failure) if failure == LIMIT => Ok(json!("too-large")),
            result => result.map(|()| json!("saved")),
        }
    })
    .await
}

async fn fetch(url: &str, limit: usize) -> Result<Vec<u8>, Failure> {
    let mut response = FETCH.get(url).send().await.map_err(|_| UNAVAILABLE)?;
    if response.status() != Status::OK {
        return Err(UNAVAILABLE);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
        if bytes.len() + chunk.len() > limit {
            return Err(LIMIT);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[derive(Deserialize)]
struct Entry {
    manifest: Manifest,
    #[serde(default)]
    description: String,
    digest: String,
    release: Release,
}
#[derive(Deserialize)]
struct Release {
    tag: String,
    asset: String,
}

async fn listing(source: &CatalogueSource) -> Result<Vec<Entry>, Failure> {
    #[derive(Deserialize)]
    struct Listing {
        extensions: Vec<Entry>,
    }
    let listing: Listing = serde_json::from_slice(&fetch(&source.index, 256 * 1024).await?).map_err(|_| UNAVAILABLE)?;
    Ok(listing
        .extensions
        .into_iter()
        .filter(|entry| {
            valid_manifest(&entry.manifest)
                && digest(&entry.digest)
                && RELEASE.is_match(&entry.release.tag)
                && RELEASE.is_match(&entry.release.asset)
        })
        .take(64)
        .collect())
}

async fn catalog(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Extension(source): Extension<CatalogueSource>,
) -> Response {
    response(
        async {
            let (remote, local) = tokio::join!(
                listing(&source),
                super::scripts_integration::discover_integration_panels(&app, &principal, None),
            );
            let mut merged = local;
            match remote {
                Ok(entries) => {
                    for entry in entries {
                        if !merged.iter().any(|item| item["manifest"]["id"].as_str() == Some(entry.manifest.id.as_str())) {
                            merged.push(json!({"manifest":entry.manifest,"description":entry.description,"digest":entry.digest}));
                        }
                    }
                    Ok(json!(merged))
                }
                Err(_) if !merged.is_empty() => Ok(json!(merged)),
                Err(err) => Err(err),
            }
        }
        .await,
    )
}

async fn catalog_install(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Extension(source): Extension<CatalogueSource>,
    req: Request,
) -> Response {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Chosen {
        id: String,
        digest: String,
        /// The manifest the user reviewed. A client from before the review sends none.
        #[serde(default)]
        manifest: Option<Manifest>,
        /// The installed digest the review was opened over, `null` for a first install. A
        /// client from before the review sends none, and nothing is compared.
        #[serde(default, deserialize_with = "sent")]
        installed: Option<Option<String>>,
        acknowledged: bool,
    }
    fn sent<'de, D: serde::Deserializer<'de>>(value: D) -> Result<Option<Option<String>>, D::Error> {
        Option::<String>::deserialize(value).map(Some)
    }
    response(
        async {
            let enable = enable_by_default(&req);
            let p: Chosen = payload(req, 8192).await?;
            if !p.acknowledged
                || (enable && (p.manifest.is_none() || p.installed.is_none()))
                || !digest(&p.digest)
                || p.installed.as_ref().and_then(Option::as_deref).is_some_and(|value| !digest(value))
            {
                return Err(INVALID);
            }
            let entry = listing(&source).await?.into_iter().find(|entry| entry.manifest.id == p.id).ok_or(MISSING)?;
            if entry.digest != p.digest {
                return Err(CONFLICT);
            }
            let bytes =
                fetch(&format!("{}/{}/{}", source.releases, entry.release.tag, entry.release.asset), ZIP_LIMIT).await?;
            let mut record = parse(&app, bytes).await?;
            if principal.0.is_cancelled() {
                return Err(DISABLED);
            }
            // The catalogue names the exact bytes; their manifest must be the one it lists and
            // the one the user reviewed, or they agreed to something else.
            if record.digest != entry.digest
                || record.manifest != entry.manifest
                || p.manifest.is_some_and(|reviewed| reviewed != record.manifest)
            {
                return Err(CONFLICT);
            }
            record.enabled = enable;
            store_async(&app, record, p.installed).await
        }
        .await,
    )
}

/// The session-pruning lease content carrying the agent and skill files of every enabled package
/// holding `AGENTS` (`extension-agents.ts`), in store order: the first file of a path wins, and a
/// package that would overflow the lease is left out. No such package, or an unreadable store: empty.
fn agents_lease_for(rows: &[Record]) -> String {
    let lease = |files: &serde_json::Map<String, Value>| json!({"version":1,"opencode":files}).to_string();
    let mut files = serde_json::Map::new();
    for row in rows {
        if !row.enabled || !row.manifest.permissions.iter().any(|p| p == AGENTS) {
            continue;
        }
        let mut next = files.clone();
        for (name, text) in &row.files {
            if let Some(path) = agent_path(name) {
                next.entry(path.to_owned()).or_insert_with(|| Value::String(text.clone()));
            }
        }
        if lease(&next).len() <= AGENTS_LEASE_LIMIT {
            files = next;
        }
    }
    if files.is_empty() { String::new() } else { lease(&files) }
}

pub(super) fn agents_lease(app: &App) -> String {
    read_cached(app).map(|rows| agents_lease_for(&rows)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn zip(files: &[(&str, &str)]) -> Vec<u8> {
        use std::io::Write;
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in files {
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

    pub(super) fn manifest(permissions: &str) -> String {
        format!(
            r#"{{"id":"neuralnomads.design","name":"Design","version":"2.0.0","apiVersion":1,"author":"NeuralNomadsAI","license":"MIT","repository":"https://github.com/NeuralNomadsAI/CodeNomad-Extensions","permissions":{permissions}}}"#
        )
    }

    #[test]
    fn a_package_is_a_manifest_and_its_script_modules() {
        let design = manifest(r#"["session.context","session.images.read","panel.preferences"]"#);
        let record = archive(zip(&[
            ("manifest.json", &design),
            ("init.js", "module.exports = {};"),
            ("locales.js", "module.exports = {};"),
        ]))
        .unwrap();
        assert_eq!(record.files.keys().collect::<Vec<_>>(), ["init.js", "locales.js"]);
        assert!(!record.enabled, "an installed package runs only once enabled");
        assert!(
            archive(zip(&[("manifest.json", &design), ("init.ts", "export default {};")])).is_ok(),
            "TypeScript entry module"
        );
        assert!(
            archive(zip(&[("manifest.json", &design), ("init.js", "module.exports = {};"), ("init.ts", "export {};")]))
                .is_err(),
            "ambiguous duplicate entry modules"
        );
        assert!(
            archive(zip(&[("manifest.json", &design), ("locales.js", "module.exports = {};")])).is_err(),
            "no entry module"
        );
        assert!(
            archive(zip(&[("manifest.json", &design), ("init.luau", "return {}")])).is_err(),
            "legacy Luau archives are rejected"
        );
        assert!(
            archive(zip(&[("manifest.json", &design), ("init.js", "module.exports = {};"), ("panel.html", "<p>")]))
                .is_err()
        );
        assert!(
            archive(zip(&[("manifest.json", &design), ("init.js", "module.exports = {};"), ("../x.js", "")])).is_err()
        );
    }

    #[test]
    fn a_replacement_starts_disabled_and_a_stale_review_is_refused() {
        let package = |module: &str| {
            archive(zip(&[("manifest.json", &manifest(r#"["session.context"]"#)), ("init.js", module)])).unwrap()
        };
        let (mut first, second) = (package("module.exports = 1;"), package("module.exports = 2;"));
        let (old, new) = (first.digest.clone(), second.digest.clone());
        (first.enabled, first.preferences) = (true, json!({"columns":3}));
        let mut data = vec![first];
        assert!(place(&mut data, package("module.exports = 2;"), Some(None)).is_err(), "reviewed as a first install");
        assert!(
            place(&mut data, package("module.exports = 2;"), Some(Some(&new))).is_err(),
            "reviewed over another version"
        );
        assert!(data[0].enabled && data[0].digest == old, "a refusal changes nothing");
        assert!(matches!(place(&mut data, second, Some(Some(&old))), Ok(true)));
        assert_eq!((data.len(), data[0].digest.as_str(), data[0].enabled), (1, new.as_str(), false));
        assert_eq!(data[0].preferences, json!({"columns":3}));
        assert!(
            matches!(place(&mut data, package("module.exports = 2;"), Some(Some(&new))), Ok(false)),
            "already these bytes"
        );
    }

    #[test]
    fn only_known_permissions_are_admitted() {
        let admitted = |permissions: &str| {
            archive(zip(&[("manifest.json", &manifest(permissions)), ("init.js", "module.exports = {};")])).is_ok()
        };
        assert!(admitted(r#"["session.context"]"#));
        assert!(admitted(r#"["session.context","integration.viewport"]"#));
        assert!(!admitted(r#"["session.images.read"]"#), "every package reads the context");
        assert!(!admitted(r#"["session.context","process.run"]"#));
        assert!(!admitted(r#"["session.context","session.context"]"#));
        assert!(!admitted(r#"["session.context","session.images.prompts"]"#), "prompts extend the images permission");
    }

    #[test]
    fn opencode_files_come_with_opencode_agents_and_an_agent_or_skill() {
        let admitted = |permissions: &str, extra: &[(&str, &str)]| {
            let base = manifest(permissions);
            let mut files = vec![("manifest.json", base.as_str()), ("init.js", "module.exports = {};")];
            files.extend_from_slice(extra);
            archive(zip(&files)).is_ok()
        };
        let agent = ("opencode/agents/design.md", "---\ndescription: D\n---\nS");
        let skill = ("opencode/skills/design-core/SKILL.md", "---\nname: c\ndescription: C\n---\nC");
        let notice = ("opencode/NOTICE.md", "N");
        let agents = r#"["session.context","opencode.agents"]"#;
        assert!(admitted(agents, &[agent, skill, notice]));
        assert!(admitted(agents, &[skill]));
        assert!(!admitted(agents, &[notice]), "a notice alone adds nothing");
        assert!(!admitted(agents, &[]));
        assert!(!admitted(r#"["session.context"]"#, &[agent]), "OpenCode files need the permission");
        assert!(!admitted(agents, &[agent, ("opencode/agents/sub/x.md", "")]));
        assert!(!admitted(agents, &[agent, ("opencode/skills/x/other.md", "")]));
        assert!(!admitted(agents, &[agent, ("opencode/../init.js", "")]));
    }

    #[test]
    fn a_method_needs_its_own_permission() {
        assert_eq!(permission("images.read"), Some("session.images.read"));
        assert_eq!(permission("preferences.set"), Some("panel.preferences"));
        assert_eq!(permission("notes.set"), Some("panel.notes"));
        assert_eq!(permission("notes.open"), Some("panel.notes"));
        assert_eq!(permission("conversation.open"), Some("images.conversation"));
        assert_eq!(permission("viewport.state"), Some("integration.viewport"));
        assert_eq!(permission("viewport.frame"), Some("integration.viewport"));
        assert_eq!(permission("viewport.input"), Some("integration.viewport"));
        assert!(valid_integration_id("usd"));
        assert!(!valid_integration_id("../usd"));
        assert_eq!(permission("process.run"), None);
    }

    #[test]
    fn strip_host_loopback_endpoints_removes_only_loopback_descriptors() {
        let mut out = json!({
            "status": "ready",
            "width": 800,
            "height": 600,
            "direct_stream": {"port": 49152, "token": "secret"},
            "local_rgba": {"port": 49153, "path": "/api/frame", "token": "secret2"},
        });
        strip_host_loopback_endpoints(&mut out);
        assert_eq!(out, json!({"status": "ready", "width": 800, "height": 600}));
    }
}

#[cfg(test)]
mod route_tests;
