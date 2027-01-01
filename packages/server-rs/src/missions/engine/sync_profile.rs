//! Reads `missionProfileDefaults`, validates coordinator selections against OpenCode, and applies queued updates at rest.
use std::{sync::Arc, time::Duration};

use axum::http::{Method, StatusCode as Status, header};
use codenomad_missions::{CoordinatorSync, Execution, Model, ProfileDefaults, parse_profile_defaults};
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::{Engine, RETRY, observe};
use crate::{
    App, Shared,
    host::log_file,
    opencode_wire::{self, Endpoint},
};

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CATALOG_BYTES: usize = 16 * 1024 * 1024;

/// Reads the current `ui.settings.missionProfileDefaults` from config.yaml without caching stale choices.
pub(super) fn read_defaults(app: &App) -> ProfileDefaults {
    let ui = app.settings.raw_config_owner("ui").ok();
    let raw = ui.as_ref().and_then(|doc| doc.get("settings")).and_then(|s| s.get("missionProfileDefaults"));
    parse_profile_defaults(raw)
}

/// Normalizes OpenCode's live session selection (`""` and `"default"` variant map to `None`).
pub(super) fn session_selection(record: &Value) -> Execution {
    let text = |value: &Value| value.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let agent = text(&record["agent"]);
    let model = record.get("model").and_then(Value::as_object).and_then(|m| {
        let provider = text(m.get("providerID")?)?;
        let id = text(m.get("id")?)?;
        let variant = m.get("variant").and_then(text).filter(|v| v != "default");
        Some(Model { provider, id, variant })
    });
    Execution { agent, model }
}

fn catalog_path(base: &str, directory: &str) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("location[directory]", directory);
    format!("{base}?{}", query.finish())
}

fn find_active_model<'a>(models: &'a [Value], model: &Model) -> Option<&'a Value> {
    models.iter().find(|row| {
        row["providerID"].as_str() == Some(model.provider.as_str())
            && row["id"].as_str() == Some(model.id.as_str())
            && row["enabled"] == true
            && row["status"] != "deprecated"
    })
}

fn sanitize_variant(models: &[Value], model: &Model) -> Option<Model> {
    let row = find_active_model(models, model)?;
    if let Some(variant) = &model.variant {
        let supported = row["variants"]
            .as_array()
            .is_some_and(|list| list.iter().any(|item| item["id"].as_str() == Some(variant.as_str())));
        if !supported {
            log_file::warn(
                "missions",
                &format!("Variant {variant} unavailable on {}/{}; using default", model.provider, model.id),
            );
            return Some(Model { provider: model.provider.clone(), id: model.id.clone(), variant: None });
        }
    }
    Some(model.clone())
}

fn agent_allowed(agents: &[Value], id: &str) -> bool {
    agents
        .iter()
        .any(|row| row["id"].as_str() == Some(id) && row["hidden"] != true && row["mode"].as_str() != Some("subagent"))
}

/// Drops an incompatible variant before `POST /api/session` when the catalog lists the base model without it.
pub(super) async fn sanitize_open_coordinator(
    app: &App,
    endpoint: &Endpoint,
    cancel: &CancellationToken,
    directory: &str,
    exec: &Execution,
) -> Execution {
    let Some(model) = exec.model.as_ref().filter(|m| m.variant.is_some()) else {
        return exec.clone();
    };
    let Ok(models) = fetch_catalog(app, endpoint, cancel, "/api/model", directory).await else {
        return exec.clone();
    };
    if find_active_model(&models, model).is_none() {
        return exec.clone();
    }
    Execution { agent: exec.agent.clone(), model: sanitize_variant(&models, model) }
}

enum ReadErr {
    Gone,
    Stopped,
    Failed(String),
}

async fn get_json(
    app: &App,
    endpoint: &Endpoint,
    cancel: &CancellationToken,
    path: &str,
    session: Option<&str>,
) -> Result<Value, ReadErr> {
    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(ReadErr::Stopped),
        res = app.native.request_at(endpoint, Method::GET, path).timeout(TIMEOUT).send() => {
            res.map_err(|_| ReadErr::Failed("OpenCode did not answer".to_owned()))?
        }
    };
    let status = response.status();
    if status == Status::NOT_FOUND
        && let Some(session) = session
    {
        let body = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(ReadErr::Stopped),
            res = opencode_wire::read_json(response, MAX_CATALOG_BYTES) => res.ok(),
        };
        if body.is_some_and(|b| b["_tag"] == "SessionNotFoundError" && b["sessionID"] == session) {
            return Err(ReadErr::Gone);
        }
        return Err(ReadErr::Failed(format!("OpenCode answered HTTP 404 to {path}")));
    }
    if !status.is_success() {
        return Err(ReadErr::Failed(format!("OpenCode answered HTTP {} to {path}", status.as_u16())));
    }
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(ReadErr::Stopped),
        res = opencode_wire::read_json(response, MAX_CATALOG_BYTES) => {
            res.map_err(|_| ReadErr::Failed(format!("OpenCode gave an unexpected answer to {path}")))
        }
    }
}

async fn fetch_catalog(
    app: &App,
    endpoint: &Endpoint,
    cancel: &CancellationToken,
    base: &str,
    directory: &str,
) -> Result<Vec<Value>, String> {
    let path = catalog_path(base, directory);
    let body = match get_json(app, endpoint, cancel, &path, None).await {
        Ok(body) => body,
        Err(ReadErr::Stopped) => return Err("the server is stopping".to_owned()),
        Err(ReadErr::Gone | ReadErr::Failed(_)) => return Err(format!("OpenCode could not read {base}")),
    };
    body.get("data")
        .and_then(Value::as_array)
        .or_else(|| body.as_array())
        .cloned()
        .ok_or_else(|| format!("OpenCode gave an unexpected answer to {base}"))
}

async fn post_selection(
    app: &App,
    endpoint: &Endpoint,
    cancel: &CancellationToken,
    path: &str,
    body: Value,
) -> Result<(), String> {
    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err("the server is stopping".to_owned()),
        res = app.native
            .request_at(endpoint, Method::POST, path)
            .header(header::CONTENT_TYPE, "application/json")
            .json(&body)
            .timeout(TIMEOUT)
            .send() => res.map_err(|_| format!("OpenCode did not answer {path}"))?,
    };
    if !response.status().is_success() {
        return Err(format!("OpenCode answered HTTP {} to {path}", response.status().as_u16()));
    }
    Ok(())
}

impl Engine {
    fn hold_sync(&mut self, mission: &str, generation: i64, err: String) {
        if self.principal.live().is_err() {
            return;
        }
        if self.sync_held.get(mission).is_none_or(|(last_gen, last_err, _)| *last_gen != generation || *last_err != err)
        {
            log_file::warn("missions", &format!("Mission {mission} coordinator sync waits: {err}"));
        }
        self.sync_held.insert(mission.to_owned(), (generation, err, Instant::now() + RETRY));
    }

    async fn sync_is_current(&self, item: &CoordinatorSync) -> Result<bool, String> {
        let (check_id, expected_gen) = (item.mission.clone(), item.generation);
        self.record(move |store| {
            let current = store.coordinator_sync(&check_id)?;
            Ok(current.is_some_and(|row| row.generation == expected_gen) && store.dedicated_session(&check_id)?)
        })
        .await
    }

    /// Applies queued coordinator profile updates on dedicated sessions once they are at rest.
    pub(super) async fn sync_coordinators(&mut self, app: &Shared, endpoint: &Arc<Endpoint>) {
        let (syncs, running) = match self.record(|store| Ok((store.coordinator_syncs()?, store.running()?))).await {
            Ok(data) => data,
            Err(err) => return log_file::warn("missions", &err),
        };
        self.sync_held.retain(|mission, (generation, _, _)| {
            syncs.iter().any(|item| item.mission == *mission && item.generation == *generation)
        });
        for item in syncs {
            if self.principal.live().is_err() {
                return;
            }
            if self
                .sync_held
                .get(&item.mission)
                .is_some_and(|(generation, _, until)| *generation == item.generation && Instant::now() < *until)
            {
                continue;
            }
            let opened = running.iter().find(|run| run.mission == item.mission).and_then(|run| run.opened);
            match self.sync_one(app, endpoint, &item, opened).await {
                Ok(_) => {
                    self.sync_held.remove(&item.mission);
                }
                Err(err) => self.hold_sync(&item.mission, item.generation, err),
            }
        }
    }

    /// Ensures any queued coordinator update for `mission` has settled before sending a turn.
    pub(super) async fn sync_coordinator_for(
        &mut self,
        app: &Shared,
        endpoint: &Arc<Endpoint>,
        mission: &str,
        opened: Option<i64>,
    ) -> Result<bool, String> {
        let id = mission.to_owned();
        let Some(item) = self.record(move |store| store.coordinator_sync(&id)).await? else {
            return Ok(true);
        };
        if self
            .sync_held
            .get(mission)
            .is_some_and(|(generation, _, until)| *generation == item.generation && Instant::now() < *until)
        {
            return Ok(false);
        }
        match self.sync_one(app, endpoint, &item, opened).await {
            Ok(done) => {
                if done {
                    self.sync_held.remove(mission);
                }
                Ok(done)
            }
            Err(err) => {
                self.hold_sync(mission, item.generation, err);
                Ok(false)
            }
        }
    }

    async fn sync_one(
        &self,
        app: &Shared,
        endpoint: &Arc<Endpoint>,
        item: &CoordinatorSync,
        opened: Option<i64>,
    ) -> Result<bool, String> {
        let mission_id = item.mission.clone();
        if !self.record(move |store| store.dedicated_session(&mission_id)).await? {
            let (id, generation) = (item.mission.clone(), item.generation);
            self.record(move |store| store.clear_coordinator_sync(&id, generation)).await?;
            return Ok(true);
        }
        let stop = match observe::latest_stop(app, endpoint, &self.principal.0, &item.session).await {
            Ok(stop) => stop,
            Err(observe::Unread::Gone) => {
                let (id, generation) = (item.mission.clone(), item.generation);
                self.record(move |store| store.clear_coordinator_sync(&id, generation)).await?;
                return Ok(true);
            }
            Err(observe::Unread::Stopped) => return Ok(false),
            Err(observe::Unread::Failed(err)) => return Err(err),
        };
        // Never mutate agent or model mid-turn: OpenCode switches the remainder of an active response.
        match observe::rest(app, endpoint, &self.principal.0, &item.session, stop, opened).await {
            Ok(rest) if rest.observed.at_rest() => {}
            Ok(_) | Err(observe::Unread::Stopped) => return Ok(false),
            Err(observe::Unread::Gone) => {
                let (id, generation) = (item.mission.clone(), item.generation);
                self.record(move |store| store.clear_coordinator_sync(&id, generation)).await?;
                return Ok(true);
            }
            Err(observe::Unread::Failed(err)) => return Err(err),
        }
        let session_path = format!("/api/session/{}", item.session);
        let record = match get_json(app, endpoint, &self.principal.0, &session_path, Some(&item.session)).await {
            Ok(mut body) => body["data"].take(),
            Err(ReadErr::Gone) => {
                let (id, generation) = (item.mission.clone(), item.generation);
                self.record(move |store| store.clear_coordinator_sync(&id, generation)).await?;
                return Ok(true);
            }
            Err(ReadErr::Stopped) => return Ok(false),
            Err(ReadErr::Failed(err)) => return Err(err),
        };
        let directory = record["location"]["directory"]
            .as_str()
            .filter(|dir| !dir.trim().is_empty())
            .ok_or_else(|| "OpenCode gave no directory for coordinator session".to_owned())?;
        let live = session_selection(&record);
        let target_agent = item.agent.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let need_agent = target_agent.is_some_and(|agent| live.agent.as_deref() != Some(agent));
        if let Some(agent) = target_agent.filter(|_| need_agent) {
            let agents = fetch_catalog(app, endpoint, &self.principal.0, "/api/agent", directory).await?;
            if !agent_allowed(&agents, agent) {
                return Err(format!("Agent {agent} is unavailable"));
            }
        }
        let need_model_check = item.model.is_some() && (need_agent || live.model.as_ref() != item.model.as_ref());
        let target_model = match &item.model {
            Some(model) if need_model_check => {
                let models = fetch_catalog(app, endpoint, &self.principal.0, "/api/model", directory).await?;
                Some(
                    sanitize_variant(&models, model)
                        .ok_or_else(|| format!("Model {}/{} is unavailable", model.provider, model.id))?,
                )
            }
            Some(model) => Some(model.clone()),
            None => None,
        };
        let need_model = target_model.as_ref().is_some_and(|model| need_agent || live.model.as_ref() != Some(model));
        if !self.sync_is_current(item).await? {
            return Ok(false);
        }
        // Separate POSTs: if `/agent` succeeds and `/model` fails, the next tick sees the new agent and retries only `/model`.
        if let Some(agent) = target_agent.filter(|_| need_agent) {
            post_selection(
                app,
                endpoint,
                &self.principal.0,
                &format!("/api/session/{}/agent", item.session),
                json!({ "agent": agent }),
            )
            .await?;
            if need_model && !self.sync_is_current(item).await? {
                return Ok(false);
            }
        }
        if let Some(model) = target_model.as_ref().filter(|_| need_model) {
            post_selection(
                app,
                endpoint,
                &self.principal.0,
                &format!("/api/session/{}/model", item.session),
                json!({ "model": model }),
            )
            .await?;
        }
        let (id, generation) = (item.mission.clone(), item.generation);
        self.record(move |store| store.clear_coordinator_sync(&id, generation)).await?;
        Ok(true)
    }
}
