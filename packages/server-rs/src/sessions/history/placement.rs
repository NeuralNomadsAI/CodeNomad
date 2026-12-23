//! Session placement capture, directory identity verification, and plugin readiness checks.
use crate::{App, Error, Shared, error, shared::panic_guard::Lock};
use axum::http::StatusCode as Status;
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

type Capture = tokio::sync::OnceCell<Result<Placement, Error>>;

#[derive(Default)]
pub struct PlacementFlights(Lock<HashMap<(String, String), Weak<Capture>>>);

impl PlacementFlights {
    pub(super) fn flight(&self, id: &str, session: &str) -> Arc<Capture> {
        let key = (id.into(), session.into());
        let mut flights = self.0.lock().unwrap();
        if let Some(flight) = flights.get(&key).and_then(Weak::upgrade)
            && flight.get().is_none()
        {
            return flight;
        }
        flights.retain(|_, flight| flight.strong_count() > 0);
        let flight = Arc::new(Capture::new());
        flights.insert(key, Arc::downgrade(&flight));
        flight
    }
}
#[derive(Clone, PartialEq, Eq)]
enum DirIdentity {
    #[cfg(unix)]
    Unix(u64, u64),
    #[cfg(not(unix))]
    Handle(Arc<same_file::Handle>),
}

/// Identifies a live directory without opening POSIX FIFOs or symlinks (`lstat` on Unix;
/// `symlink_metadata().is_dir()` before `same_file::Handle` on Windows).
fn directory_identity(path: &std::path::Path) -> std::io::Result<DirIdentity> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "not a directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(DirIdentity::Unix(meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        Ok(DirIdentity::Handle(Arc::new(same_file::Handle::from_path(path)?)))
    }
}

pub(in crate::sessions) struct Placement {
    workspace: crate::Workspace,
    pub(in crate::sessions) endpoint: Arc<crate::opencode::Endpoint>,
    source: Value,
    /// Physical checkout of the session's owned location (root or linked worktree).
    path: std::path::PathBuf,
    anchor: std::path::PathBuf,
    physical: DirIdentity,
    workspace_physical: Option<DirIdentity>,
    checkout: crate::worktrees::ownership::DirectoryProof,
    displays: Vec<Arc<AtomicBool>>,
    media: bool,
    strict_media: bool,
}

/// Serializes a JSON value with lexicographically sorted object keys so the
/// stamp matches regardless of whether `serde_json/preserve_order` is enabled.
fn write_canonical_json(value: &Value, out: &mut String) {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            out.push_str(&value.to_string());
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut entries: Vec<(&str, &Value)> = map.iter().map(|(k, v)| (k.as_str(), v)).collect();
            entries.sort_unstable_by_key(|(a, _)| *a);
            out.push('{');
            for (index, (key, item)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push(':');
                write_canonical_json(item, out);
            }
            out.push('}');
        }
    }
}

fn history_stamp_for_row(row: &Value) -> String {
    let mut canonical = String::new();
    canonical.push('[');
    for (index, field) in
        [&row["id"], &row["projectID"], &row["location"]["directory"], &row["revert"]].into_iter().enumerate()
    {
        if index > 0 {
            canonical.push(',');
        }
        write_canonical_json(field, &mut canonical);
    }
    canonical.push(']');
    super::user_files::digest(canonical.as_bytes())
}

impl Placement {
    pub(super) fn source(&self) -> &Value {
        &self.source
    }

    pub(super) fn history_stamp(&self) -> String {
        history_stamp_for_row(&self.source)
    }

    pub(super) async fn capture(app: &Shared, id: &str, session: &str, references: bool) -> Result<Self, Error> {
        Self::capture_inner(app, id, session, false, false, references).await
    }

    pub(in crate::sessions) async fn capture_for_media(app: &Shared, id: &str, session: &str) -> Result<Self, Error> {
        Self::capture_inner(app, id, session, true, true, false).await
    }

    pub(super) async fn capture_navigation(app: &Shared, id: &str, session: &str) -> Result<Self, Error> {
        // Both navigation lanes use the stronger physical workspace proof required by deferred media.
        Self::capture_inner(app, id, session, true, false, true).await
    }

    async fn capture_inner(
        app: &Shared,
        id: &str,
        session: &str,
        media: bool,
        strict_media: bool,
        fenced: bool,
    ) -> Result<Self, Error> {
        let workspace = app.workspace(id)?;
        let unavailable = || error(Status::SERVICE_UNAVAILABLE, "History placement unavailable");
        let workspace_physical = if media {
            let path = workspace.path.clone();
            let handle = tokio::task::spawn_blocking(move || directory_identity(&path))
                .await
                .map_err(|_| unavailable())?
                .map_err(|_| unavailable())?;
            Some(handle)
        } else {
            None
        };
        let display =
            |path: &std::path::Path| crate::worktrees::fence::capture_display(&crate::worktrees::fence::identity(path));
        let mut displays = Vec::new();
        if fenced {
            displays.push(display(&workspace.path));
        }
        let endpoint = {
            let timeout = if media { Duration::from_secs(30) } else { Duration::from_secs(15) };
            let deadline = tokio::time::Instant::now() + timeout;
            let endpoint = app.native.acquire(deadline).await.map_err(|_| crate::opencode::upstream_error())?;
            let _ = tokio::time::timeout_at(deadline, crate::bundled_plugins::lifecycle::prepare(app, &endpoint)).await;
            endpoint
        };
        let capture = async {
            let current_fast = |displays: &[Arc<AtomicBool>]| {
                app.native.current(&endpoint) && app.workspace(id).is_ok() && displays.iter().all(|d| d.load(Relaxed))
            };
            if media
                && (!current_fast(&displays)
                    || !same_identity_async(workspace.path.clone(), workspace_physical.clone()).await
                    || !current_fast(&displays))
            {
                return Err(error(Status::GONE, "Media operation stale"));
            }
            let source = compact_placement_record(if strict_media {
                crate::opencode::session_record_media_raw_at(app, &endpoint, session).await?
            } else if media {
                crate::opencode::session_record_media_at(app, &endpoint, session).await?
            } else {
                crate::opencode::session_record_opaque_at(
                    app,
                    &endpoint,
                    session,
                    Duration::from_secs(15),
                    true,
                    16 * 1024 * 1024,
                )
                .await?
            });
            if media && !current_fast(&displays) {
                return Err(error(Status::GONE, "Media operation stale"));
            }
            // Reference: `ownsLocation(id, session.location)`, linked worktrees included.
            let forbidden = || error(Status::FORBIDDEN, "Session does not belong to workspace");
            if strict_media && source["id"] != session {
                return Err(forbidden());
            }
            let location = &source["location"];
            if let Some(ws_id) = location.get("workspaceID") {
                if ws_id.as_str().is_some_and(|s| !s.is_empty()) {
                    return Err(forbidden());
                }
                return Err(unavailable());
            }
            let directory = location["directory"]
                .as_str()
                .filter(|d| crate::fs_util::paths::workspace_absolute(d))
                .ok_or_else(unavailable)?;
            if !crate::fs_util::paths::admits_scoped_for(&app.scope, &workspace.path, directory) {
                return Err(forbidden());
            }
            let scope = app.scope.clone();
            let ws_anchor = workspace.path.clone();
            let ws_expected = workspace_physical.clone();
            let dir_owned = directory.to_owned();
            let (path, anchor, physical, root_proof) = tokio::task::spawn_blocking(move || -> Result<_, Error> {
                let unavailable = || error(Status::SERVICE_UNAVAILABLE, "History placement unavailable");
                let forbidden = || error(Status::FORBIDDEN, "Session does not belong to workspace");
                if media
                    && !ws_expected
                        .as_ref()
                        .is_none_or(|expected| directory_identity(&ws_anchor).is_ok_and(|current| &current == expected))
                {
                    return Err(error(Status::GONE, "Media operation stale"));
                }
                let (path, anchor) =
                    crate::worktrees::ownership::resolve_media_path_checked(&scope, Some(&ws_anchor), &dir_owned)
                        .map_err(|_| unavailable())?
                        .ok_or_else(forbidden)?;
                let physical = if anchor == ws_anchor
                    && let Some(expected) = ws_expected
                {
                    expected
                } else {
                    directory_identity(&anchor).map_err(|_| unavailable())?
                };
                // When the session resolves directly to the opened workspace root, construct the
                // root `DirectoryProof` in this same blocking pass instead of spawning two more
                // `media_directory` + `same_identity_async` round-trips.
                let root_proof = if path == ws_anchor && path.starts_with(&scope) {
                    let root_id = crate::fs_util::directory_identity(&ws_anchor).map_err(|_| unavailable())?;
                    Some(crate::worktrees::ownership::DirectoryProof::media_root(ws_anchor, root_id))
                } else {
                    None
                };
                Ok((path, anchor, physical, root_proof))
            })
            .await
            .map_err(|_| unavailable())??;
            if fenced {
                let raw_path = std::path::Path::new(directory);
                if raw_path != workspace.path && raw_path != path.as_path() {
                    displays.push(display(raw_path));
                }
                if path != workspace.path {
                    displays.push(display(&path));
                }
            }
            let proof = if let Some(proof) = root_proof {
                if media && !current_fast(&displays) {
                    return Err(error(Status::GONE, "Media operation stale"));
                }
                Some(proof)
            } else {
                let proof = crate::worktrees::ownership::media_directory(
                    app,
                    &workspace,
                    &endpoint,
                    &path,
                    &anchor,
                    strict_media,
                )
                .await
                .map_err(|_| crate::opencode::upstream_error())?;
                if media
                    && (!current_fast(&displays)
                        || !same_identity_async(workspace.path.clone(), workspace_physical.clone()).await
                        || !current_fast(&displays))
                {
                    return Err(error(Status::GONE, "Media operation stale"));
                }
                proof
            };
            let checkout = proof.ok_or_else(forbidden)?;
            if !strict_media {
                crate::worktrees::ownership::refresh_after_read(app, &workspace, &endpoint, directory);
            }
            Ok(Self {
                workspace,
                endpoint: endpoint.clone(),
                source,
                path,
                anchor,
                physical,
                workspace_physical,
                checkout,
                displays,
                media,
                strict_media,
            })
        };
        if media {
            tokio::select! {
                biased;
                _ = app.native.wait_retired(&endpoint) => Err(error(Status::GONE, "Media operation stale")),
                result = capture => result,
            }
        } else {
            capture.await
        }
    }

    pub(super) async fn current(&self, app: &App, id: &str, session: &str) -> Recheck {
        match self.latest(app, id, session).await {
            Ok(newest) if newest.get("revert") == self.source.get("revert") => Recheck::Current,
            Ok(_) => Recheck::Conflict,
            Err((Status::CONFLICT, _)) => Recheck::Conflict,
            Err(_) => Recheck::Unavailable,
        }
    }

    pub(super) fn operation_current_fast(&self, app: &App, id: &str) -> bool {
        app.native.current(&self.endpoint)
            && app.workspace(id).is_ok_and(|w| {
                w.id == self.workspace.id && w.path == self.workspace.path && w.created_at == self.workspace.created_at
            })
            && self.displays.iter().all(|display| display.load(Relaxed))
    }

    pub(in crate::sessions) async fn operation_current(&self, app: &App, id: &str) -> bool {
        self.operation_current_fast(app, id)
            && same_identity_async(self.workspace.path.clone(), self.workspace_physical.clone()).await
            && self.operation_current_fast(app, id)
    }

    pub(in crate::sessions) async fn latest(&self, app: &App, id: &str, session: &str) -> Result<Value, Error> {
        let changed = || error(Status::CONFLICT, "Session location changed");
        match self.live_checked(app, id).await {
            LiveState::Ok(_) => {}
            LiveState::Unavailable => return Err(crate::opencode::upstream_error()),
            LiveState::Conflict => return Err(changed()),
        }
        // Match TS `session-media.ts:65-90` and `session-navigation.ts:64-87` exact order:
        // re-read `session.get`, then verify fresh worktree catalogue ownership (OpenCode has
        // no atomic combined session + worktree read; shared limitation tracked in `solid-backlog.md`).
        let newest = compact_placement_record(if self.strict_media || self.media {
            crate::opencode::session_record_media_raw_at(app, &self.endpoint, session).await?
        } else {
            crate::opencode::session_record_opaque_at(
                app,
                &self.endpoint,
                session,
                Duration::from_secs(15),
                false,
                16 * 1024 * 1024,
            )
            .await?
        });
        let mid_state = self.live_checked(app, id).await;
        if matches!(mid_state, LiveState::Unavailable) {
            return Err(crate::opencode::upstream_error());
        }
        // Validate `newest.location` shape BEFORE comparing against `self.source` so a malformed
        // final `session.get` (e.g. `workspaceID: null`) reports unavailable (`502`/`404`/
        // `blocked/unavailable`) rather than conflict (`409`/`blocked/conflict`, TS `location.ts:5-11`).
        let newest_loc = &newest["location"];
        if !newest_loc["directory"].as_str().is_some_and(crate::fs_util::paths::workspace_absolute)
            || newest_loc.get("workspaceID").is_some_and(|w| !w.as_str().is_some_and(|s| !s.is_empty()))
        {
            return Err(crate::opencode::upstream_error());
        }
        if newest["id"] != self.source["id"]
            || newest["location"]["directory"] != self.source["location"]["directory"]
            || newest["location"].get("workspaceID") != self.source["location"].get("workspaceID")
            || (!self.strict_media && newest["projectID"] != self.source["projectID"])
        {
            return Err(changed());
        }
        let cur_anchor = match mid_state {
            LiveState::Ok(anchor) => anchor,
            LiveState::Conflict => return Err(changed()),
            LiveState::Unavailable => return Err(crate::opencode::upstream_error()),
        };
        // For sessions anchored directly at the opened workspace root, `mid_state` already proved
        // workspace identity, canonical path, anchor identity, and `self.checkout` liveness after
        // `session.get` with no intervening async work, so repeating `media_directory` + `live_checked`
        // only duplicates the exact same root `directory_identity` checks.
        if self.path == self.workspace.path && self.checkout.is_root_only(&self.workspace.path) {
            if !self.operation_current_fast(app, id) {
                return Err(crate::opencode::upstream_error());
            }
            return Ok(newest);
        }
        let current = crate::worktrees::ownership::media_directory(
            app,
            &self.workspace,
            &self.endpoint,
            &self.path,
            &cur_anchor,
            self.strict_media,
        )
        .await
        .map_err(|_| crate::opencode::upstream_error())?;
        let end_state = self.live_checked(app, id).await;
        if matches!(end_state, LiveState::Unavailable) {
            return Err(crate::opencode::upstream_error());
        }
        let current = current.ok_or_else(changed)?;
        if !self.checkout.same_checkout(&current) || !matches!(end_state, LiveState::Ok(_)) {
            return Err(changed());
        }
        Ok(newest)
    }

    pub(in crate::sessions) async fn live(&self, app: &App, id: &str) -> bool {
        matches!(self.live_checked(app, id).await, LiveState::Ok(_))
    }

    async fn live_checked(&self, app: &App, id: &str) -> LiveState {
        if !self.operation_current_fast(app, id) {
            return LiveState::Unavailable;
        }
        let Some(raw_dir) = self.source["location"]["directory"].as_str().map(str::to_owned) else {
            return LiveState::Conflict;
        };
        let scope = app.scope.clone();
        let workspace_path = self.workspace.path.clone();
        let workspace_physical = self.workspace_physical.clone();
        let path = self.path.clone();
        let anchor = self.anchor.clone();
        let physical = self.physical.clone();
        let checkout = self.checkout.clone();
        let probe = tokio::task::spawn_blocking(move || {
            let workspace_ok = workspace_physical
                .as_ref()
                .is_none_or(|expected| directory_identity(&workspace_path).is_ok_and(|current| &current == expected));
            if !workspace_ok {
                return Probe::Unavailable;
            }
            let Some((resolved, cur_anchor)) =
                crate::worktrees::ownership::resolve_media_path(&scope, Some(&workspace_path), &raw_dir)
            else {
                return Probe::Conflict;
            };
            if resolved != path {
                return Probe::Conflict;
            }
            let anchor_ok = if cur_anchor.as_path() == anchor.as_path() || cur_anchor.starts_with(&anchor) {
                // Workspace root identity is checked via `workspace_ok` (and `physical` when
                // `anchor == workspace_path`). A subfolder recreated in place under an intact
                // workspace/checkout remains valid (TS `session-navigation.ts:64-87`,
                // `session-media.ts:65-90`, `worktree-directory.ts:166-193`).
                anchor != workspace_path
                    || workspace_physical.as_ref() == Some(&physical)
                    || directory_identity(&anchor).is_ok_and(|current| current == physical)
            } else {
                // TS `session-navigation.ts:64-87`, `session-media.ts:61-76`, and
                // `worktree-directory.ts:166-193`: if only a session's subfolder disappears while
                // its checkout stays intact, ownership resolves through the existing ancestor.
                anchor.starts_with(&cur_anchor)
                    && std::fs::symlink_metadata(&path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
            };
            if !anchor_ok {
                return Probe::Conflict;
            }
            let canonical_root = (path == workspace_path).then_some(workspace_path.as_path());
            if checkout.live_with_canonical_root(&path, canonical_root) {
                Probe::Ok(cur_anchor)
            } else {
                // A benign Git config edit (e.g. `user.name`) invalidates the cached config stamp
                // without changing ownership; fall back to a fresh ownership recheck (TS
                // `session-navigation.ts:64-96`).
                Probe::Reprove(cur_anchor)
            }
        })
        .await
        .unwrap_or(Probe::Conflict);
        match probe {
            Probe::Unavailable => LiveState::Unavailable,
            Probe::Conflict => {
                if self.operation_current_fast(app, id) {
                    LiveState::Conflict
                } else {
                    LiveState::Unavailable
                }
            }
            Probe::Ok(cur_anchor) => {
                if self.operation_current_fast(app, id) {
                    LiveState::Ok(cur_anchor)
                } else {
                    LiveState::Unavailable
                }
            }
            Probe::Reprove(cur_anchor) => {
                if !self.operation_current_fast(app, id) {
                    return LiveState::Unavailable;
                }
                let ok = crate::worktrees::ownership::media_directory(
                    app,
                    &self.workspace,
                    &self.endpoint,
                    &self.path,
                    &cur_anchor,
                    self.strict_media,
                )
                .await
                .ok()
                .flatten()
                .is_some_and(|fresh| self.checkout.same_checkout(&fresh));
                if !self.operation_current_fast(app, id) {
                    LiveState::Unavailable
                } else if ok {
                    LiveState::Ok(cur_anchor)
                } else {
                    LiveState::Conflict
                }
            }
        }
    }

    pub(super) async fn check_cached_readiness(&self, app: &Shared, id: &str) -> Option<&str> {
        let directory = self.source["location"]["directory"].as_str()?;
        if !crate::bundled_plugins::lifecycle::has_ready_lease(app, &self.endpoint)
            || !self.operation_current_fast(app, id)
        {
            return None;
        }
        if !crate::bundled_plugins::lifecycle::check_cached_ready(app, &self.endpoint, directory).await {
            return None;
        }
        self.operation_current_fast(app, id).then_some(directory)
    }

    pub(super) fn invalidate_cached_readiness(&self, app: &Shared) {
        if let Some(directory) = self.source["location"]["directory"].as_str() {
            crate::bundled_plugins::lifecycle::invalidate_cached_ready(app, &self.endpoint, directory);
        }
    }

    pub(super) async fn prepare_readiness(&self, app: &Shared, id: &str) -> Result<&str, Recheck> {
        self.prepare_readiness_until(app, id, tokio::time::Instant::now() + Duration::from_secs(5)).await
    }

    pub(super) async fn prepare_readiness_until(
        &self,
        app: &Shared,
        id: &str,
        budget: tokio::time::Instant,
    ) -> Result<&str, Recheck> {
        let directory = self.source["location"]["directory"].as_str().ok_or(Recheck::Unavailable)?;
        // Share a single 5 s readiness budget across plugin catalogue activation and presence
        // challenge, matching TS `desktop-plugin-lifecycle.ts:135-154`. Provisioning already ran
        // once on connection acquisition (`Placement::capture`); do not re-provision here.
        let deadline = budget.min(tokio::time::Instant::now() + Duration::from_secs(5));
        // Check that this exact captured endpoint already owns the active pruning readiness lease
        // BEFORE polling `/api/plugin` (matching TS `desktop-plugin-lifecycle.ts:147-154`).
        if !crate::bundled_plugins::lifecycle::has_ready_lease(app, &self.endpoint) {
            return Err(Recheck::Unavailable);
        }
        let still_valid =
            || self.operation_current_fast(app, id) && self.displays.iter().all(|display| display.load(Relaxed));
        let url = self.endpoint.url.join("/api/plugin").map_err(|_| Recheck::Unavailable)?;
        let mode = if crate::bundled_plugins::lifecycle::provisioning_active(&self.endpoint) {
            crate::sessions::pending::PluginPollMode::Provisioned
        } else {
            crate::sessions::pending::PluginPollMode::Builtin
        };
        crate::sessions::pending::await_plugin_with_mode(
            crate::sessions::pending::CODENOMAD_PLUGIN,
            directory,
            deadline,
            mode,
            || {
                still_valid().then(|| {
                    app.native
                        .client_for(&self.endpoint)
                        .get(url.clone())
                        .basic_auth("opencode", Some(&self.endpoint.password))
                })
            },
        )
        .await
        .map_err(|_| Recheck::Unavailable)?;
        match self.live_checked(app, id).await {
            LiveState::Ok(_) => {}
            LiveState::Unavailable => return Err(Recheck::Unavailable),
            LiveState::Conflict => return Err(Recheck::Conflict),
        }
        crate::bundled_plugins::lifecycle::ready_at(app, &self.endpoint, directory, deadline, still_valid)
            .await
            .map_err(|_| Recheck::Unavailable)?;
        Ok(directory)
    }

    pub(super) async fn ready(&self, app: &Shared, id: &str, session: &str) -> Result<&str, Recheck> {
        let directory = self.prepare_readiness(app, id).await?;
        match self.current(app, id, session).await {
            Recheck::Current => Ok(directory),
            other => Err(other),
        }
    }
}

fn compact_placement_record(mut record: Value) -> Value {
    let mut out = serde_json::Map::new();
    if let Some(id) = record.get_mut("id").map(Value::take) {
        out.insert("id".into(), id);
    }
    if let Some(project) = record.get_mut("projectID").map(Value::take) {
        out.insert("projectID".into(), project);
    }
    if let Some(loc) = record.get_mut("location").and_then(Value::as_object_mut) {
        let mut compact_loc = serde_json::Map::new();
        if let Some(dir) = loc.remove("directory") {
            compact_loc.insert("directory".into(), dir);
        }
        if let Some(ws) = loc.remove("workspaceID") {
            compact_loc.insert("workspaceID".into(), ws);
        }
        out.insert("location".into(), Value::Object(compact_loc));
    }
    if let Some(revert) = record.get_mut("revert").map(Value::take) {
        out.insert("revert".into(), revert);
    }
    if let Some(time) = record.get_mut("time").map(Value::take) {
        out.insert("time".into(), time);
    }
    Value::Object(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Recheck {
    Current,
    Conflict,
    Unavailable,
}

enum LiveState {
    Ok(std::path::PathBuf),
    Conflict,
    Unavailable,
}

enum Probe {
    Ok(std::path::PathBuf),
    Reprove(std::path::PathBuf),
    Conflict,
    Unavailable,
}

async fn same_identity_async(path: std::path::PathBuf, expected: Option<DirIdentity>) -> bool {
    let Some(expected) = expected else {
        return true;
    };
    tokio::task::spawn_blocking(move || directory_identity(&path).is_ok_and(|physical| physical == expected))
        .await
        .unwrap_or(false)
}

pub(in crate::sessions) async fn prepare(
    app: &Shared,
    endpoint: &Arc<crate::opencode::Endpoint>,
    directory: &str,
    deadline: tokio::time::Instant,
    still_valid: impl Fn() -> bool,
) -> Option<()> {
    if !still_valid() || !crate::bundled_plugins::lifecycle::has_ready_lease(app, endpoint) {
        return None;
    }
    let url = endpoint.url.join("/api/plugin").ok()?;
    let mode = if crate::bundled_plugins::lifecycle::provisioning_active(endpoint) {
        crate::sessions::pending::PluginPollMode::Provisioned
    } else {
        crate::sessions::pending::PluginPollMode::Builtin
    };
    crate::sessions::pending::await_plugin_with_mode(
        crate::sessions::pending::CODENOMAD_PLUGIN,
        directory,
        deadline,
        mode,
        || {
            (app.native.current(endpoint) && still_valid()).then(|| {
                app.native.client_for(endpoint).get(url.clone()).basic_auth("opencode", Some(&endpoint.password))
            })
        },
    )
    .await
    .ok()?;
    crate::bundled_plugins::lifecycle::ready_at(app, endpoint, directory, deadline, still_valid).await.ok()
}

#[tokio::test]
async fn overlapping_routes_share_one_capture_and_later_routes_recapture() {
    let flights = PlacementFlights::default();
    let window = flights.flight("workspace", "session");
    let outline = flights.flight("workspace", "session");
    assert!(Arc::ptr_eq(&window, &outline));
    assert!(!Arc::ptr_eq(&window, &flights.flight("workspace", "other")));
    let capture = async {
        tokio::task::yield_now().await;
        Err(error(Status::SERVICE_UNAVAILABLE, "fixture ended"))
    };
    let (one, two) = tokio::join!(
        window.get_or_init(|| capture),
        outline.get_or_init(|| async { panic!("duplicate placement capture") })
    );
    assert!(std::ptr::eq(one, two));
    assert!(!Arc::ptr_eq(&window, &flights.flight("workspace", "session")));
}

#[test]
fn history_stamp_is_invariant_to_revert_object_key_order() {
    let insertion_order: Value = serde_json::from_str(
        r#"{"id":"ses_1","projectID":"proj_1","location":{"directory":"/repo"},"revert":{"messageID":"msg_1","snapshot":"snap_1","files":[{"z":1,"a":2}]}}"#,
    )
    .unwrap();
    let sorted_order: Value = serde_json::from_str(
        r#"{"id":"ses_1","projectID":"proj_1","location":{"directory":"/repo"},"revert":{"files":[{"a":2,"z":1}],"messageID":"msg_1","snapshot":"snap_1"}}"#,
    )
    .unwrap();
    let expected = super::user_files::digest(
        br#"["ses_1","proj_1","/repo",{"files":[{"a":2,"z":1}],"messageID":"msg_1","snapshot":"snap_1"}]"#,
    );
    assert_eq!(history_stamp_for_row(&insertion_order), expected);
    assert_eq!(history_stamp_for_row(&sorted_order), expected);

    let unreverted = serde_json::json!({
        "id": "ses_1",
        "projectID": "proj_1",
        "location": { "directory": "/repo" }
    });
    assert_eq!(history_stamp_for_row(&unreverted), super::user_files::digest(br#"["ses_1","proj_1","/repo",null]"#));
}
