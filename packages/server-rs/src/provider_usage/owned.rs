use std::sync::Arc;

use axum::{
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::{
    Context, Provider, plans,
    shared::{Fields, text},
};
use crate::{App, Workspace, error, opencode_wire::Endpoint, shared::js_trim};

pub(super) struct Query {
    pub(super) instance: String,
    pub(super) session: String,
    pub(super) model: Option<String>,
}

pub(super) fn query(raw: Option<&str>) -> Option<Query> {
    let mut fields = Fields::new();
    for entry in raw.unwrap_or("").split('&').filter(|s| !s.is_empty()) {
        let (key, val) = entry.split_once('=').unwrap_or((entry, ""));
        let key = crate::search::query::part(key);
        if key.is_empty() {
            continue;
        }
        if !matches!(key.as_str(), "instanceId" | "sessionId" | "modelId") {
            return None;
        }
        let val = crate::search::query::part(val);
        let val = js_trim(&val);
        if val.chars().count() > 256 || val.is_empty() && key != "modelId" || fields.insert(key, json!(val)).is_some() {
            return None;
        }
    }
    Some(Query {
        instance: fields.get("instanceId")?.as_str()?.into(),
        session: fields.get("sessionId")?.as_str()?.into(),
        model: fields.get("modelId").and_then(Value::as_str).map(str::to_owned),
    })
}

#[derive(Clone, Copy)]
pub(super) enum Refusal {
    Unavailable,
    Session,
    Workspace,
    Foreign,
    Invalid,
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let (status, text) = match self {
            Self::Unavailable => (Status::SERVICE_UNAVAILABLE, "Provider usage unavailable"),
            Self::Session => (Status::NOT_FOUND, "Session not found"),
            Self::Workspace => (Status::NOT_FOUND, "Workspace not found"),
            Self::Foreign => (Status::FORBIDDEN, "Session does not belong to workspace"),
            Self::Invalid => (Status::BAD_REQUEST, "Invalid usage request"),
        };
        error(status, text).into_response()
    }
}

pub(super) struct Owned<'a> {
    pub(super) app: &'a App,
    pub(super) query: &'a Query,
    pub(super) endpoint: Arc<Endpoint>,
    pub(super) workspace: Workspace,
    pub(super) directory: String,
}

impl Owned<'_> {
    pub(super) fn current(&self) -> Result<(), Refusal> {
        if !self.app.native.endpoint().is_some_and(|e| Arc::ptr_eq(&e, &self.endpoint)) {
            return Err(Refusal::Unavailable);
        }
        if !self.app.workspace(&self.query.instance).is_ok_and(|w| {
            w.id == self.workspace.id && w.path == self.workspace.path && w.created_at == self.workspace.created_at
        }) {
            return Err(Refusal::Foreign);
        }
        Ok(())
    }

    pub(super) async fn native(&self, path: &str, location: bool) -> Result<Value, Refusal> {
        self.current()?;
        let mut url = self.endpoint.url.join(path).map_err(|_| Refusal::Unavailable)?;
        if location {
            url.query_pairs_mut().append_pair("location[directory]", &self.directory);
        }
        let response = self
            .app
            .native
            .client
            .get(url)
            .basic_auth("opencode", Some(&self.endpoint.password))
            .send()
            .await
            .map_err(|_| Refusal::Unavailable)?;
        let status = response.status();
        let data =
            crate::opencode_wire::read_json(response, 8 * 1024 * 1024).await.map_err(|_| Refusal::Unavailable)?;
        self.current()?;
        if status == Status::NOT_FOUND && data["_tag"] == "SessionNotFoundError" && path.starts_with("/api/session/") {
            return Err(Refusal::Session);
        }
        if status != Status::OK {
            return Err(Refusal::Unavailable);
        }
        Ok(data)
    }

    pub(super) async fn session(&self) -> Result<String, Refusal> {
        if matches!(self.query.session.as_str(), "." | "..") {
            return Err(Refusal::Unavailable);
        }
        let p = self.native(&format!("/api/session/{}", plans::encode(&self.query.session)), false).await?;
        let s = &p["data"];
        let directory = s["location"]["directory"].as_str().ok_or(Refusal::Unavailable)?;
        if s["id"] != self.query.session
            || s["location"].get("workspaceID").is_some()
            || !crate::worktrees::owns(self.app, &self.workspace, directory).await
        {
            return Err(Refusal::Foreign);
        }
        self.current()?;
        Ok(directory.to_owned())
    }

    pub(super) async fn credentials(&self) -> Result<Value, Refusal> {
        let p = self.native("/api/credential", false).await?;
        p["data"].as_array().map(|entries| project(entries)).ok_or(Refusal::Unavailable)
    }

    pub(super) async fn provider(&self, id: &str) -> Result<Value, Refusal> {
        self.binding("provider", id).await
    }

    pub(super) async fn binding(&self, kind: &str, id: &str) -> Result<Value, Refusal> {
        if matches!(id, "" | "." | "..") {
            return Err(Refusal::Unavailable);
        }
        let doc = self.native(&format!("/api/{kind}/{}", plans::encode(id)), true).await?;
        if doc["location"]["directory"] != self.directory
            || doc["location"].get("workspaceID").is_some()
            || doc["data"]["id"] != id
        {
            return Err(Refusal::Unavailable);
        }
        Ok(doc["data"].clone())
    }
}

pub(super) fn project(entries: &[Value]) -> Value {
    let mut auth = Fields::new();
    for e in entries {
        let v = &e["value"];
        let Some(id) = e["integrationID"].as_str() else { continue };
        if e["active"] != true || !matches!(v["type"].as_str(), Some("key" | "oauth")) {
            continue;
        }
        let metadata = &v["metadata"];
        let mut out = if v["type"] == "key" {
            if id == "opencode" && auth.get(id).is_some_and(|e| e["type"] == "oauth") {
                continue;
            }
            json!({"type":"api","key":v["key"]})
        } else {
            let mut out = json!({"type":"oauth"});
            for field in ["methodID", "access", "refresh", "expires"] {
                if let Some(v) = v.get(field) {
                    out[field] = v.clone();
                }
            }
            if let Some(account) = metadata["accountID"].as_str() {
                out["accountId"] = json!(account);
            }
            if id == "google" {
                if let Some(id) = e.get("id") {
                    out["credentialID"] = id.clone();
                }
                if let Some(meta) = v.get("metadata") {
                    out["metadata"] = meta.clone();
                }
            }
            if id == "github-copilot"
                && let Some(url) = metadata.get("enterpriseUrl")
            {
                out["enterpriseUrl"] = url.clone();
            }
            out
        };
        if let Some(org) = metadata["orgID"].as_str() {
            out["orgId"] = json!(org);
        }
        if let Some(server) = metadata.get("server").filter(|s| id == "opencode" || s.is_string()) {
            out["server"] = server.clone();
        }
        auth.insert(id.into(), out);
    }
    Value::Object(auth)
}

pub(super) fn settings(p: Option<&Value>, requested: &str, provider: &Provider) -> Context {
    let mut out = Context { status: if p.is_some() { "available" } else { "unavailable" }, ..Default::default() };
    if let Some(p) = p {
        if provider.id != "opencode-go" || p["id"] == "opencode-go" || p["canonical"] == "opencode-go" {
            out.integration = Some(p["integrationID"].as_str().unwrap_or(requested).to_owned());
        }
        let s = &p["settings"];
        if let Some(base) = s.get("baseURL") {
            out.base_url = Some(base.as_str().map(js_trim).unwrap_or("").into());
        }
        for field in ["baseURL", "apiKey"] {
            if let Some(raw) = s[field].as_str() {
                let lower = raw.to_ascii_lowercase();
                if lower.contains("{env:") || lower.contains("{file:") {
                    out.status = "unresolved";
                } else if field == "apiKey" {
                    out.api_key = text(&s[field]).map(str::to_owned);
                }
            }
        }
    }
    if provider.id == "kimi-for-coding" && out.integration.is_none() {
        out.integration = Some(requested.to_ascii_lowercase());
    }
    out
}
