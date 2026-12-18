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

use super::{
    Failure, Kind, conditional, config_files, device_tabs,
    document::Doc,
    normalize::{self, assert_voice_conversation_patch, check_conversation_default, host_only, normalize_server},
    patch_owner,
    publish::{publish, publish_with_order, sanitized},
    remote_project_history, remote_servers,
};
use crate::{App, Error, Shared, error, shared::fastify, unavailable};

/// Multi-backend server profiles: guarded like `routes/settings.ts`'s `guardServerProfiles`.
const SERVER_PROFILES: &[&str] = &["remoteServers"];

pub(super) const SERVER_PROFILES_REVISION: &str = "x-codenomad-server-profiles-revision";
pub(crate) const RECENT_FOLDERS_REVISION: &str = "x-codenomad-recent-folders-revision";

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
            let include_memory =
                memory_opt_in.is_none() || remote_servers::multi_backend_explicitly_enabled(&app.settings);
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
        && !remote_servers::multi_backend_explicitly_enabled(&app.settings)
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
            app_adopt.adopt_configured_opencode_binary().await;
        })
        .await;
    }
    let include_memory =
        name != "server" || memory_opt_in.is_none() || remote_servers::multi_backend_explicitly_enabled(&app.settings);
    Ok(Json(sanitized(&name, saved, include_memory)).into_response())
}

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

pub(crate) fn notify_device_tabs_changed(app: &App, id: Uuid) {
    let id = id.to_string();
    let (doc, order) = app.settings.state_owner_with_order("ui");
    if doc.get("deviceTabs").and_then(|tabs| tabs.get(&id)).is_some() {
        publish_with_order(app, Kind::State, "ui", Value::Object(doc), &order);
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

pub(super) async fn read_state(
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

pub(super) async fn patch_state(State(app): State<Shared>, request: axum::extract::Request) -> Result<Response, Error> {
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
            && (local || browser && remote_servers::multi_backend_enabled(&app.settings))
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
                if current != updated && !remote_servers::profile_pins_preserved(current.as_ref(), updated.as_ref()) {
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
