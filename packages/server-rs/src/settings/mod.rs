//! `settings/service.ts` and `server/routes/settings.ts` for the owners the UI uses: `config.yaml`
//! owners and `state.yaml`'s `ui`, shared with the TypeScript server, and the OpenCode config files.
mod conditional;
pub mod config_files;
mod device_tabs;
pub mod document;
mod migrate;
mod normalize;
mod patches;
pub mod profile;
mod remote_project_history;

use std::sync::Mutex;

use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode as Status},
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{App, Error, Shared, error, shared::fastify, unavailable};
use document::{Doc, Location, Unreadable, merge, owner};
pub(crate) use normalize::check_memory_patch;
pub(crate) use normalize::server_log_level;
use normalize::{
    assert_voice_conversation_patch, check_conversation_default, host_only, normalize_config, normalize_server,
    sanitize_server, speech_pairing,
};
use patches::{apply_secure_env_vars_mask, preserve_legacy_transcript_defaults, strip_new_object_nulls};

/// Multi-backend server profiles: guarded like `routes/settings.ts`'s `guardServerProfiles`.
const SERVER_PROFILES: &[&str] = &["remoteServers"];

pub struct Settings {
    pub location: Location,
    write: Mutex<()>,
    #[cfg(test)]
    write_enter: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    #[cfg(test)]
    write_exit: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    #[cfg(test)]
    desktop_voice_env: Mutex<Option<(Option<String>, String)>>,
    #[cfg(test)]
    speech_env: Mutex<Option<(Option<String>, Option<String>)>>,
}

#[cfg(test)]
impl Settings {
    pub(crate) fn set_desktop_voice_env_for_test(&self, identity: Option<String>, channel: String) {
        *self.desktop_voice_env.lock().unwrap_or_else(|e| e.into_inner()) = Some((identity, channel));
    }
    pub(crate) fn desktop_voice_env_for_test(&self) -> Option<(Option<String>, String)> {
        self.desktop_voice_env.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub(crate) fn set_speech_env_for_test(&self, api_key: Option<&str>, base_url: Option<&str>) {
        *self.speech_env.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((api_key.map(str::to_owned), base_url.map(str::to_owned)));
    }
    pub(crate) fn speech_env_for_test(&self) -> Option<(Option<String>, Option<String>)> {
        self.speech_env.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub(crate) fn lock_write_for_test(&self) -> std::sync::MutexGuard<'_, ()> {
        self.write.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) fn arm_write_hooks(&self) -> (tokio::sync::oneshot::Receiver<()>, tokio::sync::oneshot::Receiver<()>) {
        let (enter_tx, enter_rx) = tokio::sync::oneshot::channel();
        let (exit_tx, exit_rx) = tokio::sync::oneshot::channel();
        *self.write_enter.lock().unwrap_or_else(|e| e.into_inner()) = Some(enter_tx);
        *self.write_exit.lock().unwrap_or_else(|e| e.into_inner()) = Some(exit_tx);
        (enter_rx, exit_rx)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Config,
    State,
}

pub enum Failure {
    Invalid(String),
    Unreadable,
    HostOnly,
    /// `MissionPreferenceConflictError`
    Conflict,
    PaletteConflict,
    ServerProfilesConflict,
    RecentFoldersChanged,
}
impl Failure {
    pub fn message(self) -> String {
        match self {
            Failure::Invalid(message) => message,
            Failure::Unreadable => "Settings document could not be read authoritatively".into(),
            Failure::HostOnly => "This setting can be changed on the host only".into(),
            Failure::Conflict => "Mission preferences changed; reload before saving".into(),
            Failure::PaletteConflict => "Palette presets changed; reload before saving".into(),
            Failure::ServerProfilesConflict => "Saved servers changed; reload before saving".into(),
            Failure::RecentFoldersChanged => "Recent folders changed; reload before saving".into(),
        }
    }
    fn response(self) -> Error {
        let status = match self {
            Failure::Invalid(_) => Status::BAD_REQUEST,
            Failure::Unreadable => Status::SERVICE_UNAVAILABLE,
            Failure::HostOnly => Status::FORBIDDEN,
            Failure::Conflict | Failure::PaletteConflict | Failure::ServerProfilesConflict => Status::CONFLICT,
            Failure::RecentFoldersChanged => Status::PRECONDITION_FAILED,
        };
        error(status, &self.message())
    }
}
impl From<Unreadable> for Failure {
    fn from(_: Unreadable) -> Self {
        Failure::Unreadable
    }
}

impl Settings {
    pub fn open(location: Location) -> std::io::Result<Self> {
        for path in [&location.config, &location.state, &location.legacy_json, &location.instances] {
            crate::bench::checked_fixture_path(path)?;
        }
        migrate::layout(&location)?;
        Ok(Self::new(location))
    }

    pub fn new(location: Location) -> Self {
        Settings {
            location,
            write: Mutex::new(()),
            #[cfg(test)]
            write_enter: Mutex::new(None),
            #[cfg(test)]
            write_exit: Mutex::new(None),
            #[cfg(test)]
            desktop_voice_env: Mutex::new(None),
            #[cfg(test)]
            speech_env: Mutex::new(None),
        }
    }
    fn file(&self, kind: Kind) -> &std::path::Path {
        if kind == Kind::Config { &self.location.config } else { &self.location.state }
    }

    /// `getServerId`: the persisted `server.serverId`, else a claimed identity saved there.
    pub fn server_id(&self) -> Result<Uuid, Box<dyn std::error::Error>> {
        let _write = self.write.lock().unwrap();
        let stored = |doc: &Doc| -> Result<Option<Uuid>, Box<dyn std::error::Error>> {
            match owner_strict(doc, Kind::Config, "server").map_err(|_| "Invalid server settings")?.get("serverId") {
                None => Ok(None),
                Some(id) => Ok(Some(Uuid::try_parse(id.as_str().ok_or("Invalid server identity")?)?)),
            }
        };
        let unreadable = |_| "Settings document could not be read";
        if let Some(id) = stored(&document::read(&self.location.config).map_err(unreadable)?)? {
            return Ok(id);
        }
        let _lock = document::lock_for_write(&self.location.config)?;
        let id = document::claim_identity(&self.location.config)?;
        let mut doc = document::read(&self.location.config).map_err(unreadable)?;
        if let Some(current) = stored(&doc)? {
            return if current == id { Ok(id) } else { Err("Conflicting persisted server identity".into()) };
        }
        let mut server = owner(doc.get("server"));
        server.insert("serverId".into(), json!(id));
        doc.insert("server".into(), Value::Object(server));
        document::write(&self.location.config, &doc)?;
        Ok(id)
    }

    /// `getDoc`: the display document (an unreadable one is empty); config is normalized,
    /// and repaired on disk only when it is read authoritatively.
    fn doc(&self, kind: Kind) -> Doc {
        let file = self.file(kind);
        if kind == Kind::State {
            let (mut current, order) = document::read_with_history_order(file).unwrap_or_default();
            remote_project_history::compact_doc(&mut current, None, &order);
            return current;
        }
        let current = document::read(file).unwrap_or_default();
        let normalized = normalize_config(current.clone());
        if normalized != current {
            let _write = self.write.lock().unwrap();
            if let Ok(_lock) = document::lock_for_write(file)
                && let Ok(fresh) = document::read(file)
            {
                let repaired = normalize_config(fresh.clone());
                if repaired != fresh {
                    let _ = document::write(file, &repaired);
                }
                return repaired;
            }
        }
        normalized
    }

    /// `getOwner`: a display owner (`server` normalized, anything else an empty mapping).
    pub fn owner(&self, kind: Kind, name: &str) -> Doc {
        let value = owner(self.doc(kind).get(name));
        if kind == Kind::Config && name == "server" { normalize_server(value) } else { value }
    }

    /// Reads the normalized `server` config owner under the settings write lock so derived state
    /// (such as the release feed monitor) updates strictly in commit order without inverting locks.
    pub fn with_server_owner_locked<T>(&self, f: impl FnOnce(&Doc) -> T) -> T {
        let _write = self.write.lock().unwrap();
        let lock = document::lock_for_write(&self.location.config).ok();
        let current = document::read(&self.location.config).unwrap_or_default();
        let normalized = normalize_config(current.clone());
        if lock.is_some() && normalized != current {
            let _ = document::write(&self.location.config, &normalized);
        }
        let server = normalize_server(owner(normalized.get("server")));
        f(&server)
    }

    fn state_owner_with_order(&self, name: &str) -> (Doc, Vec<String>) {
        let file = self.file(Kind::State);
        let (mut current, mut order) = document::read_with_history_order(file).unwrap_or_default();
        if name == "ui"
            && let Some(compacted_order) = remote_project_history::compact_doc(&mut current, None, &order)
        {
            order = compacted_order;
        }
        (owner(current.get(name)), order)
    }

    /// `getRawConfigOwner`: fresh authority, without normalization or fallbacks.
    pub fn raw_config_owner(&self, name: &str) -> Result<Doc, Unreadable> {
        owner_strict(&document::read(&self.location.config)?, Kind::Config, name)
    }

    /// Whether `ui.settings.respectGitignore` is enabled (defaults to `false`).
    pub fn respect_gitignore(&self) -> bool {
        self.raw_config_owner("ui")
            .ok()
            .and_then(|ui| ui.get("settings")?.get("respectGitignore")?.as_bool())
            .unwrap_or(false)
    }

    pub(crate) fn private_state_owner(&self, name: &str) -> Result<Doc, Unreadable> {
        self.private_state_owner_with_order(name).map(|(doc, _)| doc)
    }

    fn private_state_owner_with_order(&self, name: &str) -> Result<(Doc, Vec<String>), Unreadable> {
        let (mut doc, mut order) = document::read_with_history_order(&self.location.state)?;
        if name == "ui"
            && let Some(compacted_order) = remote_project_history::compact_doc(&mut doc, None, &order)
        {
            order = compacted_order;
        }
        Ok((owner_strict(&doc, Kind::State, name)?, order))
    }

    pub(crate) fn replace_private_state(
        &self,
        name: &str,
        key: &str,
        expected: Option<&Value>,
        value: Option<Value>,
    ) -> Result<bool, Unreadable> {
        let _write = self.write.lock().unwrap();
        let _lock = document::lock_for_write(&self.location.state).map_err(|_| Unreadable)?;
        let (mut doc, mut order) = document::read_with_history_order(&self.location.state)?;
        let history_order = remote_project_history::compact_doc(&mut doc, None, &order);
        if let Some(compacted) = &history_order {
            order = compacted.clone();
        }
        let mut owner = owner_strict(&doc, Kind::State, name)?;
        if owner.get(key) != expected {
            return Ok(false);
        }
        match value {
            Some(value) => owner.insert(key.to_owned(), value),
            None => owner.remove(key),
        };
        doc.insert(name.to_owned(), Value::Object(owner));
        let final_order = if !order.is_empty() { Some(order.as_slice()) } else { None };
        document::write_with_history_order(&self.location.state, &doc, final_order).map_err(|_| Unreadable)?;
        Ok(true)
    }

    /// `mergePatchOwner`: the merge starts from the document on disk now (an unreadable state
    /// document is refused rather than overwritten). Returns the saved owner.
    #[cfg(test)]
    pub fn patch(&self, kind: Kind, name: &str, patch: &Value) -> Result<Value, Failure> {
        self.patch_checked_with_order(kind, name, patch, &[], |_, _| Ok(())).map(|(saved, _)| saved)
    }
    pub(crate) fn patch_checked_committed(
        &self,
        kind: Kind,
        name: &str,
        patch: &Value,
        patch_history_order: &[String],
        mut check: impl FnMut(&Doc, &Doc) -> Result<(), Failure>,
        on_committed: impl FnOnce(&Value, &[String]),
    ) -> Result<(Value, Vec<String>), Failure> {
        if !patch.is_object() {
            return Err(Failure::Invalid("Patch must be a JSON object".into()));
        }
        #[cfg(test)]
        struct ExitSignal<'a>(&'a Mutex<Option<tokio::sync::oneshot::Sender<()>>>);
        #[cfg(test)]
        impl Drop for ExitSignal<'_> {
            fn drop(&mut self) {
                if let Some(tx) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    let _ = tx.send(());
                }
            }
        }
        #[cfg(test)]
        let _exit_signal = ExitSignal(&self.write_exit);
        #[cfg(test)]
        if let Some(tx) = self.write_enter.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(());
        }
        let _write = self.write.lock().unwrap();
        let file = self.file(kind);
        let _lock = document::lock_for_write(file).map_err(|_| Unreadable)?;
        let (mut before, mut combined_order) = if kind == Kind::State {
            document::read_with_history_order(file)?
        } else {
            (document::read(file)?, Vec::new())
        };
        if kind == Kind::State
            && let Some(before_order) = remote_project_history::compact_doc(&mut before, None, &combined_order)
        {
            combined_order = before_order;
        }
        let current = owner_strict(&before, kind, name)?;
        let effective = if kind == Kind::Config && name == "ui" {
            preserve_legacy_transcript_defaults(before.get("ui"), patch)
        } else if kind == Kind::Config && name == "server" {
            let paired = speech_pairing(patch, &current);
            std::borrow::Cow::Owned(apply_secure_env_vars_mask(before.get("server"), &paired)?.into_owned())
        } else if kind == Kind::State && name != "sessionPermissionBlocks" {
            strip_new_object_nulls(before.get(name), patch)
        } else {
            std::borrow::Cow::Borrowed(patch)
        };
        let merged = owner(Some(&merge(&Value::Object(current), effective.as_ref())));
        let merged = if kind == Kind::Config && name == "server" { normalize_server(merged) } else { merged };
        if kind == Kind::State && name == "ui" {
            check_palette_patch(before.get(name), &merged, patch)?;
        }
        let mut doc = before.clone();
        let mut merged = merged;
        if kind == Kind::State
            && name == "ui"
            && let Some(tabs) = merged.get_mut("deviceTabs").and_then(Value::as_object_mut)
        {
            for snapshot in tabs.values_mut() {
                device_tabs::compact_windows(snapshot);
                let Some(rows) = snapshot.get_mut("rows").and_then(Value::as_object_mut) else { continue };
                if rows.len() > 200 {
                    let mut times: Vec<_> =
                        rows.iter().map(|(key, row)| (row["time"].as_u64().unwrap_or_default(), key.clone())).collect();
                    times.sort_unstable();
                    for (_, key) in times.into_iter().take(rows.len() - 200) {
                        rows.remove(&key);
                    }
                }
            }
        }
        doc.insert(name.into(), Value::Object(merged));
        let history_order = if kind == Kind::State {
            let mut seen: std::collections::HashSet<String> = combined_order.iter().cloned().collect();
            for key in patch_history_order {
                if seen.insert(key.clone()) {
                    combined_order.push(key.clone());
                }
            }
            remote_project_history::compact_doc(&mut doc, Some(&before), &combined_order)
        } else {
            None
        };
        check(&before, &doc)?;
        let mut rename_failure: Option<Failure> = None;
        let write_result = document::write_with_history_order_checked(file, &doc, history_order.as_deref(), |yaml| {
            // Match opencode/session_environment.rs on environment edits. Large Missions libraries
            // remain editable, and oversized profiles can be repaired one deletion at a time.
            if kind == Kind::Config
                && name == "server"
                && yaml.len() > 1024 * 1024
                && (effective.get("environmentVariables").is_some() || effective.get("secureEnvVars").is_some())
                && !file.metadata().is_ok_and(|stat| stat.len() > yaml.len() as u64)
            {
                return Err(std::io::Error::other("Environment settings exceed the session configuration limit"));
            }
            if let Err(failure) = check(&before, &doc) {
                rename_failure = Some(failure);
                return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "pre-rename check rejected"));
            }
            Ok(())
        });
        if let Some(failure) = rename_failure {
            return Err(failure);
        }
        write_result.map_err(|e| Failure::Invalid(e.to_string()))?;
        let final_order = history_order.unwrap_or(combined_order);
        let saved = Value::Object(owner(doc.get(name)));
        on_committed(&saved, &final_order);
        Ok((saved, final_order))
    }
    #[cfg(test)]
    fn patch_checked_with_order(
        &self,
        kind: Kind,
        name: &str,
        patch: &Value,
        patch_history_order: &[String],
        check: impl FnMut(&Doc, &Doc) -> Result<(), Failure>,
    ) -> Result<(Value, Vec<String>), Failure> {
        self.patch_checked_committed(kind, name, patch, patch_history_order, check, |_, _| {})
    }
}

// Match normalize_presets and ColorSchemeColors::from_json without rewriting unreadable entries.
fn visible_preset(id: &str, preset: &Value) -> bool {
    const COLORS: [&str; 13] = [
        "surfaceBase",
        "surfaceSecondary",
        "surfaceMuted",
        "borderBase",
        "textPrimary",
        "textMuted",
        "accentPrimary",
        "statusSuccess",
        "statusWarning",
        "statusError",
        "userAccent",
        "agentAccent",
        "compactionAccent",
    ];
    !id.is_empty()
        && id.len() <= 128
        && preset["name"].as_str().is_some_and(|name| !name.trim().is_empty())
        && matches!(preset["appearance"].as_str(), Some("light" | "dark"))
        && COLORS.iter().all(|&key| {
            preset["colors"][key].as_str().is_some_and(|hex| {
                hex.len() == 7
                    && hex.starts_with('#')
                    && hex.bytes().skip(1).all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
            })
        })
}

fn check_palette_patch(before: Option<&Value>, after: &Doc, patch: &Value) -> Result<(), Failure> {
    const MAX_PRESETS: usize = 50;
    let existing = before.and_then(|ui| ui["colorSchemePresets"].as_object());
    let presets = after.get("colorSchemePresets").and_then(Value::as_object);
    let complete = |preset: &Value| {
        preset["name"].is_string()
            && matches!(preset["appearance"].as_str(), Some("light" | "dark"))
            && preset["colors"].is_object()
    };
    if let (Some(changes), Some(presets)) = (patch["colorSchemePresets"].as_object(), presets) {
        let mut created = false;
        for id in changes.keys() {
            let Some(preset) = presets.get(id) else { continue };
            let previous = existing.and_then(|saved| saved.get(id));
            if previous.is_none() && !complete(preset) {
                return Err(Failure::PaletteConflict);
            }
            created |= visible_preset(id, preset) && !previous.is_some_and(|old| visible_preset(id, old));
        }
        if created && presets.iter().filter(|(id, preset)| visible_preset(id, preset)).count() > MAX_PRESETS {
            return Err(Failure::PaletteConflict);
        }
    }
    // Deletion keeps the inline colors. Only explicit selections need a live preset.
    for (selection, mode) in [
        (&patch["activeColorSchemePresetId"], None),
        (&patch["appearancePreferences"]["light"]["presetId"], Some("light")),
        (&patch["appearancePreferences"]["dark"]["presetId"], Some("dark")),
    ] {
        if selection.is_null() {
            continue;
        }
        let id = selection.as_str().ok_or(Failure::PaletteConflict)?;
        let preset = presets.and_then(|saved| saved.get(id)).ok_or(Failure::PaletteConflict)?;
        if !complete(preset) || mode.is_some_and(|mode| preset["appearance"] != mode) {
            return Err(Failure::PaletteConflict);
        }
    }
    Ok(())
}

/// `getAuthoritativeOwner`: a present owner that is not a mapping is unreadable.
fn owner_strict(doc: &Doc, kind: Kind, name: &str) -> Result<Doc, Unreadable> {
    let Some(value) = doc.get(name) else { return Ok(Doc::new()) };
    let value = value.as_object().ok_or(Unreadable)?;
    if kind == Kind::Config && name == "ui" && value.get("settings").is_some_and(|s| !s.is_object()) {
        return Err(Unreadable);
    }
    Ok(value.clone())
}

/// `SettingsService.publish` for an owner write.
fn publish(app: &App, kind: Kind, name: &str, value: Value) {
    publish_with_order(app, kind, name, value, &[]);
}

pub(crate) fn publish_with_order(app: &App, kind: Kind, name: &str, value: Value, history_order: &[String]) {
    if kind == Kind::Config && name == "ui" {
        crate::search::invalidate_all();
    }
    if kind == Kind::Config
        && name == "server"
        && let Some(map) = value.as_object()
    {
        app.releases.record_feed(crate::config::update_feed(map), &app.settings.location.config);
        if map.get("memoryEnabled") == Some(&Value::Bool(true)) {
            app.memory_sync.invalidate();
        }
    }
    let (event_type, value) = match kind {
        Kind::Config => ("storage.configChanged", sanitized(name, value, false)),
        Kind::State => (
            "storage.stateChanged",
            if matches!(name, "sessionFavorites" | "sessionPermissionBlocks") { json!({}) } else { value },
        ),
    };
    let event = json!({"type": event_type, "owner": name, "value": value});
    if kind == Kind::State
        && name == "ui"
        && !history_order.is_empty()
        && let Some(map) = event["value"].as_object()
    {
        #[derive(serde::Serialize)]
        struct OrderedEvent<'a> {
            #[serde(rename = "type")]
            event_type: &'a str,
            owner: &'a str,
            value: remote_project_history::OrderedStateOwner<'a>,
        }
        if let Ok(text) = serde_json::to_string(&OrderedEvent {
            event_type,
            owner: name,
            value: remote_project_history::OrderedStateOwner(map, history_order),
        }) {
            app.emit_serialized(event, text);
            return;
        }
    }
    app.emit(event);
}
fn sanitized(name: &str, value: Value, include_memory: bool) -> Value {
    match value {
        Value::Object(mut server) if name == "server" => {
            if !include_memory {
                server.remove("memoryEnabled");
            }
            Value::Object(sanitize_server(server))
        }
        value => value,
    }
}

/// `mergePatchOwner` for other domains (memory, SideCars, Stats), published like the reference's.
pub fn patch_owner(app: &App, kind: Kind, name: &str, patch: Value) -> Result<Value, Failure> {
    patch_owner_checked(app, kind, name, patch, |_, _| Ok(()), || {})
}

/// `mergePatchOwner` with a pre-commit authorization check and post-commit hook executed under the
/// settings write lock.
pub fn patch_owner_checked(
    app: &App,
    kind: Kind,
    name: &str,
    patch: Value,
    check: impl FnMut(&Doc, &Doc) -> Result<(), Failure>,
    on_committed: impl FnOnce(),
) -> Result<Value, Failure> {
    let (saved, _) = app.settings.patch_checked_committed(kind, name, &patch, &[], check, |saved, order| {
        on_committed();
        publish_with_order(app, kind, name, saved.clone(), order);
    })?;
    Ok(saved)
}

pub fn routes() -> Router<Shared> {
    let unavailable = || async { unavailable() };
    Router::new()
        .route("/api/storage/config/{owner}", get(read_config).patch(patch_config).fallback(unavailable))
        .route("/api/storage/state/ui", get(read_state).patch(patch_state).fallback(unavailable))
        .merge(config_files::routes())
}

async fn read_config(
    State(app): State<Shared>,
    Path(name): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    memory_opt_in: Option<Extension<crate::auth_types::MemoryOptInRequired>>,
) -> Result<Response, Error> {
    let authoritative = query.iter().any(|(key, value)| key == "authoritative" && value == "1");
    Ok(match name.as_str() {
        "ui" => Json(app.settings.raw_config_owner("ui").map_err(|e| Failure::from(e).response())?).into_response(),
        "server" => {
            let server = if authoritative {
                normalize_server(app.settings.raw_config_owner("server").map_err(|e| Failure::from(e).response())?)
            } else {
                app.settings.owner(Kind::Config, "server")
            };
            let include_memory = memory_opt_in.is_none() || crate::previews::backend::explicitly_enabled(&app);
            Json(sanitized(&name, Value::Object(server), include_memory)).into_response()
        }
        _ => unavailable(),
    })
}

/// `PATCH /api/storage/config/:owner`, or `?conditional=missions-v1` for the Missions preferences.
async fn patch_config(
    State(app): State<Shared>,
    Path(name): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    channel: Option<Extension<crate::auth_types::Channel>>,
    memory_opt_in: Option<Extension<crate::auth_types::MemoryOptInRequired>>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Response, Error> {
    let patch = match fastify::body(&headers, &bytes)? {
        None => json!({}),
        Some(fastify::Body::Json(value)) => value,
        Some(fastify::Body::Text(text)) => Value::String(text),
    };
    if name == "server"
        && memory_opt_in.is_some()
        && patch.get("memoryEnabled").is_some()
        && !crate::previews::backend::explicitly_enabled(&app)
    {
        return Err(Failure::HostOnly.response());
    }
    let mut conditionals = query.into_iter().filter_map(|(key, mode)| (key == "conditional").then_some(mode));
    let conditional = match (conditionals.next(), conditionals.next()) {
        (None, _) => None,
        (Some(mode), None) => Some(mode),
        (Some(_), Some(_)) => return Err(Failure::Invalid("Unknown conditional patch mode".into()).response()),
    };
    let mut binary_changed = false;
    // Requests through the HTTPS listener are never local.
    let remote = channel.is_some();
    let check_host = |before: &Doc, after: &Doc| if remote { host_only(before, after) } else { Ok(()) };
    let saved = match conditional.as_deref() {
        Some("missions-v1") => conditional::apply_committed(&app.settings, &name, &patch, check_host, |saved| {
            publish(&app, Kind::Config, &name, saved.clone());
        }),
        Some(mode) if mode != "atomic-v1" => Err(Failure::Invalid("Unknown conditional patch mode".into())),
        None | Some(_) => {
            let patch = if patch.is_null() { json!({}) } else { patch };
            if name == "server" {
                assert_voice_conversation_patch(&patch).map_err(Failure::response)?;
            }
            app.settings
                .patch_checked_committed(
                    Kind::Config,
                    &name,
                    &patch,
                    &[],
                    |before, after| {
                        check_host(before, after)?;
                        if name == "ui" {
                            check_conversation_default(before, after)?;
                        }
                        if name == "server" {
                            normalize::check_memory_patch(before, &patch, memory_opt_in.is_some())?;
                            let before_bin = before.get("server").and_then(|s| s.get("opencodeBinary"));
                            let after_bin = after.get("server").and_then(|s| s.get("opencodeBinary"));
                            binary_changed = before_bin != after_bin;
                        }
                        Ok(())
                    },
                    |saved, _| publish(&app, Kind::Config, &name, saved.clone()),
                )
                .map(|(saved, _)| saved)
        }
    };
    let saved = saved.map_err(Failure::response)?;
    if binary_changed {
        let app_adopt = app.clone();
        // Detach so cancelling this HTTP request (e.g. remote device revocation) never leaves
        // the active binary selection behind the already-committed profile change.
        let _ = tokio::spawn(async move {
            crate::opencode::adopt_configured_binary(&app_adopt).await;
            crate::opencode::login_start::refresh(&app_adopt);
        })
        .await;
    }
    let include_memory =
        name != "server" || memory_opt_in.is_none() || crate::previews::backend::explicitly_enabled(&app);
    Ok(Json(sanitized(&name, saved, include_memory)).into_response())
}

const SERVER_PROFILES_REVISION: &str = "x-codenomad-server-profiles-revision";
pub(crate) const RECENT_FOLDERS_REVISION: &str = "x-codenomad-recent-folders-revision";

fn state_revision(value: Option<&Value>) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(value.map(Value::to_string).unwrap_or_default()))
}

pub(crate) fn forget_device_tabs(app: &App, id: Uuid) {
    let id = id.to_string();
    if app.settings.owner(Kind::State, "ui").get("deviceTabs").and_then(|tabs| tabs.get(&id)).is_some() {
        let _ = patch_owner(app, Kind::State, "ui", json!({"deviceTabs":{(id):null}}));
    }
}

fn visible_tabs(app: &App, doc: &mut Doc, caller: Option<Uuid>) {
    let Some(tabs) = doc.get_mut("deviceTabs").and_then(Value::as_object_mut) else { return };
    let registry = app.devices.as_ref().map(|d| d.lock().unwrap());
    tabs.retain(|key, snapshot| {
        if key == "computer" {
            return true;
        }
        let Some(name) = key.parse().ok().and_then(|id| registry.as_ref()?.paired_name(id)) else { return false };
        let Some(snapshot) = snapshot.as_object_mut() else { return false };
        device_tabs::combine_windows(snapshot, caller.is_some_and(|id| id.to_string() == *key));
        snapshot.insert("deviceName".into(), json!(name));
        true
    });
    if let Some(id) = caller
        && let Some(own) = tabs.remove(&id.to_string())
    {
        tabs.insert("mobile".into(), own);
    }
}

async fn read_state(
    State(app): State<Shared>,
    Query(query): Query<Vec<(String, String)>>,
    request: axum::extract::Request,
) -> Result<Response, Error> {
    let authoritative = query.iter().any(|(key, value)| key == "authoritative" && value == "1");
    let (mut doc, order) = if authoritative {
        let _write = app.settings.write.lock().unwrap();
        app.settings.private_state_owner_with_order("ui").map_err(|e| Failure::from(e).response())?
    } else {
        app.settings.state_owner_with_order("ui")
    };
    visible_tabs(&app, &mut doc, request.extensions().get::<crate::auth_types::BrowserDevice>().map(|d| d.0));
    let json = Json(remote_project_history::OrderedStateOwner(&doc, &order));
    if !authoritative {
        return Ok(json.into_response());
    }
    let revisions = [
        (SERVER_PROFILES_REVISION, state_revision(doc.get("remoteServers"))),
        (RECENT_FOLDERS_REVISION, state_revision(doc.get("recentFolders"))),
    ];
    Ok((revisions, json).into_response())
}
async fn patch_state(State(app): State<Shared>, request: axum::extract::Request) -> Result<Response, Error> {
    let local = crate::auth_types::https_only(&request).is_none();
    let browser = request.extensions().get::<crate::auth_types::BrowserDevice>().is_some();
    let principal = request.extensions().get::<crate::auth_types::Principal>().map(|p| p.0.clone());
    let (head, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, 1024 * 1024)
        .await
        .map_err(|_| error(Status::PAYLOAD_TOO_LARGE, "Request body is too large"))?;
    // Fastify's parsers, then `request.body ?? {}`.
    let patch = match fastify::body(&head.headers, &bytes)? {
        None | Some(fastify::Body::Json(Value::Null)) => json!({}),
        Some(fastify::Body::Json(value)) => value,
        Some(fastify::Body::Text(text)) => Value::String(text),
    };
    let caller = head.extensions.get::<crate::auth_types::BrowserDevice>().map(|d| d.0);
    let mut patch = patch;
    if let Some(tabs) = patch.get_mut("deviceTabs") {
        let Some(tabs) = tabs.as_object_mut() else { return Ok(unavailable()) };
        if tabs.len() != 1 {
            return Ok(unavailable());
        }
        if let Some(id) = caller {
            let Some(mut snapshot) = tabs.remove("mobile").filter(Value::is_object) else { return Ok(unavailable()) };
            if !device_tabs::admit_window(&mut snapshot) {
                return Ok(unavailable());
            }
            tabs.insert(id.to_string(), snapshot);
        } else if !local || !tabs.contains_key("computer") {
            return Ok(unavailable());
        }
    }
    let profiles = patch.get("remoteServers").is_some();
    let allow_profiles = || {
        principal.as_ref().is_some_and(|p| !p.is_cancelled())
            && (local || browser && crate::previews::backend::enabled(&app))
    };
    if patch.as_object().is_some_and(|ui| SERVER_PROFILES.iter().any(|key| ui.contains_key(*key))) && !allow_profiles()
    {
        return Ok(unavailable());
    }
    let history_order = remote_project_history::json_history_key_order(&bytes);
    let precondition = |header: &'static str, present: bool, message: &str| {
        let mut values = head.headers.get_all(header).into_iter();
        let expected = values.next();
        if expected.is_some() && (!present || values.next().is_some()) {
            return Err(Failure::Invalid(message.into()).response());
        }
        Ok(expected)
    };
    let expected = precondition(SERVER_PROFILES_REVISION, profiles, "Invalid server profiles precondition")?;
    let recent = precondition(
        RECENT_FOLDERS_REVISION,
        patch.get("recentFolders").is_some(),
        "Invalid recent folders precondition",
    )?;
    let (saved, final_order) = app
        .settings
        .patch_checked_committed(
            Kind::State,
            "ui",
            &patch,
            &history_order,
            |before, after| {
                let profile_list = |doc: &Doc| doc.get("ui").and_then(|ui| ui.get("remoteServers")).cloned();
                let current = profile_list(before);
                let updated = profile_list(after);
                if current != updated && !allow_profiles() {
                    return Err(Failure::HostOnly);
                }
                if current != updated
                    && !crate::previews::backend::profile_pins_preserved(current.as_ref(), updated.as_ref())
                {
                    return Err(Failure::ServerProfilesConflict);
                }
                if let Some(expected) = expected
                    && expected != state_revision(current.as_ref()).as_str()
                {
                    return Err(Failure::ServerProfilesConflict);
                }
                if let Some(recent) = recent
                    && recent != state_revision(before.get("ui").and_then(|ui| ui.get("recentFolders"))).as_str()
                {
                    return Err(Failure::RecentFoldersChanged);
                }
                Ok(())
            },
            |saved, order| publish_with_order(&app, Kind::State, "ui", saved.clone(), order),
        )
        .map_err(Failure::response)?;
    if profiles || !patch.is_object() {
        app.previews.owners.reconcile(&app);
    }
    let mut saved = saved;
    if let Some(doc) = saved.as_object_mut() {
        visible_tabs(&app, doc, caller);
    }
    Ok(match saved.as_object() {
        Some(map) => Json(remote_project_history::OrderedStateOwner(map, &final_order)).into_response(),
        None => Json(saved).into_response(),
    })
}

#[cfg(test)]
mod tests;
