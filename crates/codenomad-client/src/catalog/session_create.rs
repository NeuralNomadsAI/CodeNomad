//! Default model resolution and native session creation.
use super::{Backend, Project, Result, Session, read_json, valid_id};
use serde_json::{Value, json};

#[derive(Debug)]
pub struct CreateRejected;
impl std::fmt::Display for CreateRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("session creation rejected before admission")
    }
}
impl std::error::Error for CreateRejected {}

impl Backend {
    async fn primary_agent_model(
        &self,
        project: &Project,
        directory: Option<&str>,
    ) -> Option<Value> {
        let mut request = self
            .client
            .get(format!(
                "{}workspaces/{}/instance/api/agent",
                self.base, project.id
            ))
            .timeout(std::time::Duration::from_secs(1));
        if let Some(dir) = directory.filter(|d| !crate::server_path::same(&project.path, d)) {
            request = request.query(&[("directory", dir)]);
        }
        let response = request.send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let body = crate::backend::read_json_limited(response, 512 * 1024)
            .await
            .ok()?;
        let agents = body.get("data").unwrap_or(&body).as_array()?;
        let primary = agents.iter().find(|agent| {
            agent["mode"].as_str() != Some("subagent")
                && !agent["hidden"].as_bool().unwrap_or(false)
        })?;
        model_reference(&primary["model"])
    }

    pub async fn default_model_only(
        &self,
        project: &Project,
        directory: Option<&str>,
    ) -> Option<Value> {
        let mut request = self
            .client
            .get(format!(
                "{}workspaces/{}/instance/api/model/default",
                self.base, project.id
            ))
            .timeout(std::time::Duration::from_secs(1));
        if let Some(dir) = directory.filter(|d| !crate::server_path::same(&project.path, d)) {
            request = request.query(&[("directory", dir)]);
        }
        let response = request.send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let body = crate::backend::read_json_limited(response, 256 * 1024)
            .await
            .ok()?;
        model_reference(body.get("data").unwrap_or(&body))
    }

    pub async fn default_model(&self, project: &Project, directory: Option<&str>) -> Option<Value> {
        if let Some(model) = self.primary_agent_model(project, directory).await {
            return Some(model);
        }
        self.default_model_only(project, directory).await
    }

    pub async fn create_session_with_model(
        &self,
        project: &Project,
        title: &str,
        model: Option<&Value>,
    ) -> Result<Session> {
        self.create_session_with_selection(project, title, None, model, false)
            .await
    }

    pub async fn create_session_with_selection(
        &self,
        project: &Project,
        title: &str,
        agent: Option<&str>,
        model: Option<&Value>,
        strict_selection: bool,
    ) -> Result<Session> {
        if title.trim().is_empty() || title.len() > 512 {
            return Err("session title required".into());
        }
        let url = format!(
            "{}workspaces/{}/instance/api/session",
            self.base, project.id
        );
        let mut body = json!({"title":title.trim(),"location":{"directory":project.path}});
        if let Some(agent) = agent.map(str::trim).filter(|s| !s.is_empty()) {
            body["agent"] = json!(agent);
        }
        if let Some(model) = model {
            body["model"] = model.clone();
        }
        let mut response = self.client.post(&url).json(&body).send().await?;
        if !strict_selection
            && model.is_some()
            && response.status() == reqwest::StatusCode::BAD_REQUEST
        {
            body.as_object_mut().map(|map| map.remove("model"));
            response = self.client.post(&url).json(&body).send().await?;
        }
        if matches!(
            response.status(),
            reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::FORBIDDEN
        ) {
            return Err(CreateRejected.into());
        }
        let data = read_json(response).await?;
        let row = session(&data["data"], project)?;
        let updated = super::inventory::session_updated(&data["data"]);
        let created = super::inventory::session_created(&data["data"]);
        if updated > 0 || created > 0 {
            self.client.record_session_meta_with_times(
                &project.id,
                [(row.id.clone(), project.path.clone(), updated, created)],
            );
        }
        Ok(row)
    }

    pub async fn create_untitled_session(
        &self,
        project: &Project,
        directory: &str,
    ) -> Result<Session> {
        self.create_untitled_session_with_model(project, directory, None)
            .await
    }

    pub async fn create_untitled_session_with_model(
        &self,
        project: &Project,
        directory: &str,
        model: Option<&Value>,
    ) -> Result<Session> {
        self.create_untitled_session_with_selection(project, directory, None, model, false)
            .await
    }

    pub async fn create_untitled_session_with_selection(
        &self,
        project: &Project,
        directory: &str,
        agent: Option<&str>,
        model: Option<&Value>,
        strict_selection: bool,
    ) -> Result<Session> {
        let same_root = crate::server_path::same(&project.path, directory);
        let location = if same_root {
            project.path.as_str()
        } else {
            directory
        };
        let url = format!(
            "{}workspaces/{}/instance/api/session",
            self.base, project.id
        );
        let mut body = json!({"location":{"directory":location}});
        if let Some(agent) = agent.map(str::trim).filter(|s| !s.is_empty()) {
            body["agent"] = json!(agent);
        }
        if let Some(model) = model {
            body["model"] = model.clone();
        }
        let build = |body: &Value| {
            let mut request = self.client.post(&url);
            if !same_root {
                request = request.query(&[("directory", location)]);
            }
            request.json(body)
        };
        let mut response = build(&body).send().await?;
        if !strict_selection
            && model.is_some()
            && response.status() == reqwest::StatusCode::BAD_REQUEST
        {
            body.as_object_mut().map(|map| map.remove("model"));
            response = build(&body).send().await?;
        }
        if matches!(
            response.status(),
            reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::FORBIDDEN
        ) {
            return Err(CreateRejected.into());
        }
        let data = read_json(response).await?;
        let row = session_at(&data["data"], location)?;
        let updated = super::inventory::session_updated(&data["data"]);
        let created = super::inventory::session_created(&data["data"]);
        if updated > 0 || created > 0 {
            self.client.record_session_meta_with_times(
                &project.id,
                [(row.id.clone(), location.to_owned(), updated, created)],
            );
        }
        Ok(row)
    }
}

fn model_reference(data: &Value) -> Option<Value> {
    let id = data["id"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 512)?;
    let provider = data["providerID"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)?;
    let mut value = json!({"providerID": provider, "id": id});
    if let Some(variant) = data["variant"]
        .as_str()
        .filter(|s| !s.is_empty() && *s != "default" && s.len() <= 128)
    {
        value["variant"] = json!(variant);
    }
    Some(value)
}

pub(super) fn session(data: &Value, project: &Project) -> Result<Session> {
    session_at(data, &project.path)
}

pub(super) fn session_at(data: &Value, directory: &str) -> Result<Session> {
    let id = data["id"]
        .as_str()
        .filter(|v| valid_id(v))
        .ok_or("invalid session id")?;
    if !data["location"]["directory"]
        .as_str()
        .is_some_and(|p| crate::server_path::same(p, directory))
        || data["location"].get("workspaceID").is_some()
    {
        return Err("foreign session location".into());
    }
    let title = data["title"].as_str().unwrap_or("");
    if title.len() > 4096 {
        return Err("oversized session title".into());
    }
    Ok(Session {
        id: id.into(),
        title: title.into(),
    })
}
