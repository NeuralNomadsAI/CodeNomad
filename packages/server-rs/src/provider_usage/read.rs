use std::{sync::Arc, time::Duration};

use axum::{
    Extension, Json,
    extract::{Path, RawQuery, State as AxumState},
    http::header,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::{
    Cached, Context, FREE, Provider, State, accounts, codex, google, load,
    owned::{Owned, Query, Refusal, query, settings},
    plans, plugin, resolve, save,
    shared::{FAILED, MISSING, Quota, hash, reason},
    special, subscriptions,
    windows::{merge_model_windows, public},
    xai,
};
use crate::{
    App, Shared, Workspace,
    auth::Principal,
    opencode_wire::Endpoint,
    shared::{js_trim, now_ms},
};

pub(super) async fn route(
    AxumState(app): AxumState<Shared>,
    Extension(principal): Extension<Principal>,
    Path(provider): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    let result = match query(raw.as_deref()).filter(|_| !js_trim(&provider).is_empty()) {
        Some(q) => {
            let until = Instant::now() + Duration::from_secs(15);
            let extra = resolve(js_trim(&provider)).is_some_and(|p| p.id == "opencode-console")
                && !special::free_model(js_trim(&provider), q.model.as_deref());
            let end = if extra { until + Duration::from_secs(15) } else { until };
            tokio::select! {
                r = tokio::time::timeout_at(end, owned_read(&app, &q, js_trim(&provider), until, false)) =>
                    r.unwrap_or(Err(Refusal::Unavailable)),
                _ = principal.0.cancelled() => Err(Refusal::Unavailable),
            }
        }
        None => Err(Refusal::Invalid),
    };
    ([(header::CACHE_CONTROL, "no-store")], result.map(Json)).into_response()
}

pub(crate) async fn read_snapshot_for_session(
    app: &App,
    endpoint: &Arc<Endpoint>,
    session_id: &str,
    directory: &str,
    provider_id: &str,
    model_id: Option<&str>,
    until: Instant,
) -> Option<Value> {
    let provider = js_trim(provider_id);
    if provider.is_empty() || !app.native.current(endpoint) {
        return None;
    }
    let workspaces: Vec<Workspace> = app.inner.lock().unwrap().workspaces.clone();
    let mut workspace_id =
        workspaces.iter().find(|ws| ws.location["directory"].as_str() == Some(directory)).map(|ws| ws.id.to_string());
    if workspace_id.is_none() {
        for ws in &workspaces {
            if crate::worktrees::ownership::resolve(app, ws, directory).await.is_some() {
                workspace_id = Some(ws.id.to_string());
                break;
            }
        }
    }
    let instance = workspace_id?;
    let q = Query {
        instance,
        session: session_id.to_owned(),
        model: model_id.map(str::trim).filter(|m| !m.is_empty()).map(str::to_owned),
    };
    tokio::time::timeout_at(until, owned_read(app, &q, provider, until, true)).await.ok()?.ok()
}

async fn owned_read(
    app: &App,
    q: &Query,
    requested: &str,
    until: Instant,
    retain_scope: bool,
) -> Result<Value, Refusal> {
    let workspace = app.workspace(&q.instance).map_err(|_| Refusal::Workspace)?;
    let endpoint = app.native.acquire(until).await.map_err(|_| Refusal::Unavailable)?;
    let mut owned = Owned { app, query: q, endpoint, workspace, directory: String::new() };
    owned.directory = tokio::time::timeout_at(until, owned.session()).await.map_err(|_| Refusal::Unavailable)??;
    let free = special::free_model(requested, q.model.as_deref());
    let provider = if free { Some(&FREE) } else { resolve(requested) };
    if provider.is_none() && plugin::valid_id(requested) {
        if let Some(snapshot) = plugin::read(&owned, requested, until - Duration::from_secs(3)).await? {
            if owned.session().await? != owned.directory {
                return Err(Refusal::Foreign);
            }
            return Ok(snapshot);
        }
        if owned.session().await? != owned.directory {
            return Err(Refusal::Foreign);
        }
    }
    let state = &app.provider_usage;
    let native = if !free && provider.is_none_or(|p| p.id == "codex") {
        codex::read(state, &owned, requested).await
    } else {
        None
    };
    let (provider, name, reading, stamp) = if let Some((reading, stamp)) = native {
        (resolve("codex"), "Codex", reading, stamp)
    } else if let Some(p) = provider {
        let fence =
            (!matches!(p.id, "codex" | "claude-code")).then(|| accounts::ReadFence::capture(state, &owned.endpoint));
        let mut auth = match p.id {
            "codex" => json!({}),
            "opencode-free" => {
                let limit = until - Duration::from_secs(3);
                match tokio::time::timeout_at(limit, owned.credentials()).await {
                    Ok(Ok(auth)) => auth,
                    _ => {
                        if owned.session().await? != owned.directory {
                            return Err(Refusal::Foreign);
                        }
                        return Ok(public(
                            requested,
                            q.model.as_deref(),
                            Some(p),
                            p.name,
                            special::free_unavailable(),
                            now_ms(),
                        ));
                    }
                }
            }
            _ => tokio::time::timeout_at(until, owned.credentials()).await.map_err(|_| Refusal::Unavailable)??,
        };
        let fence = fence.map(|f| accounts::ReadFence::bind(f, p, &auth));
        let info = if matches!(p.id, "google" | "opencode-console" | "opencode-free" | "codex") {
            None
        } else {
            owned.provider(requested).await.ok()
        };
        if p.id == "claude-code" {
            auth["claude-code"] = subscriptions::claude_host(app).await.map_err(|_| Refusal::Unavailable)?;
        }
        if p.id == "opencode-go" {
            let info = info.as_ref().filter(|p| p["id"] == "opencode-go" || p["canonical"] == "opencode-go");
            let alias = info.map(|p| p["integrationID"].as_str().unwrap_or(requested));
            for id in ["opencode-go", "opencode"] {
                if alias != Some(id) {
                    auth.as_object_mut().unwrap().remove(id);
                }
            }
        }
        let ctx = settings(info.as_ref(), requested, p);
        let ctx_integration = ctx.integration.clone();
        let name = if p.id == "google" && auth["google"]["methodID"] == "antigravity" { "Antigravity" } else { p.name };
        let (mut result, mut stamp) = if matches!(p.id, "opencode-console" | "opencode-free") {
            let deadline = if free { until - Duration::from_secs(3) } else { until };
            let state = state.clone();
            // Console coalesces reads; ending the caller's wait must not cancel the shared transport.
            let task =
                tokio::spawn(
                    async move { reading(&state, p, ctx, auth, Instant::now() + Duration::from_secs(15)).await },
                );
            match tokio::time::timeout_at(deadline, task).await {
                Ok(Ok(value)) => value,
                _ if free => (special::free_unavailable(), now_ms()),
                _ => (Err(reason("opencode-console-network-error")), now_ms()),
            }
        } else {
            reading(state, p, ctx, auth, until).await
        };
        if let Some(fence) = fence
            && !fence.fresh(&owned, p, ctx_integration.as_deref()).await
        {
            result = if free { special::free_unavailable() } else { Err(FAILED) };
            stamp = now_ms();
        }
        (Some(p), name, result, stamp)
    } else {
        (None, requested, Err(MISSING), now_ms())
    };
    if owned.session().await? != owned.directory {
        return Err(Refusal::Foreign);
    }
    // Display can abbreviate a solitary model meter to "7d"; retry needs to distinguish
    // that meter from the account-wide weekly window even on a partial snapshot.
    let mut reading = reading;
    if retain_scope
        && provider.is_some_and(|p| matches!(p.id, "claude" | "claude-code"))
        && let Ok(usage) = &mut reading
    {
        merge_model_windows(usage, q.model.as_deref(), true);
    }
    Ok(public(requested, q.model.as_deref(), provider, name, reading, stamp))
}

async fn reading(state: &State, p: &Provider, ctx: Context, auth: Value, until: Instant) -> (Quota, u64) {
    let identity = hash(&json!([
        p.aliases.iter().map(|a| &auth[*a]).collect::<Vec<_>>(),
        ctx.integration,
        ctx.status,
        ctx.base_url,
        ctx.api_key
    ]));
    let slot = format!("{}:{identity}", p.id);
    let flight = state.flight(&slot);
    let _lock = flight.lock.lock().await;
    if let Some(data) = load(&state.cache, &slot, &identity) {
        return data;
    }
    let quota = async {
        match p.id {
            "codex" => Err(MISSING),
            "github-copilot" => subscriptions::copilot(p, &auth, state.http()).await,
            "claude" | "claude-code" => subscriptions::claude(state, p, &auth).await,
            "google" => google::read(state, &auth).await,
            "xai" => xai::read(state.http(), &auth).await,
            "opencode-free" => special::console(&auth, state.http(), true).await,
            "cursor" | "ollama-cloud" | "opencode-go" | "opencode-console" => {
                special::read(p, &ctx, &auth, state.http()).await
            }
            _ => plans::read(p, &ctx, &auth, state.http()).await,
        }
    };
    let value = match p.id {
        "google" => match tokio::time::timeout_at(until - Duration::from_secs(3), quota).await {
            Ok(reading) => reading,
            Err(_) => return (Err(if auth["google"].is_object() { FAILED } else { MISSING }), now_ms()),
        },
        "opencode-console" | "opencode-free" => match tokio::time::timeout_at(until, quota).await {
            Ok(value) => value,
            Err(_) if p.id == "opencode-free" => return (special::free_unavailable(), now_ms()),
            Err(_) => return (Err(reason("opencode-console-network-error")), now_ms()),
        },
        _ => quota.await,
    };
    let now = now_ms();
    let mut expires = now + if value.is_ok() { 60_000 } else { 5_000 };
    if matches!(p.id, "opencode-console" | "opencode-free")
        && auth["opencode"]["type"] == "oauth"
        && let Some(deadline) = auth["opencode"]["expires"].as_f64()
    {
        expires = expires.min(deadline as u64);
    }
    if p.id != "opencode-free" || value.as_ref().is_ok_and(|u| u.extra.get("ok") == Some(&json!(true))) {
        save(
            &mut state.cache.lock().unwrap(),
            Cached { slot, identity, expires, stamp: now, reading: value.clone() },
            60,
        );
    }
    (value, now)
}
