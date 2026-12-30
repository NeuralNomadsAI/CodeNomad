//! Workspace (project) lifecycle requests and creation claims.
use super::{Backend, Project, Result, read_json, valid_id};
use futures_lite::StreamExt;
use serde_json::{Value, json};

#[derive(Debug, Default)]
pub struct CreationRefused {
    /// Set when OpenCode is what must be dealt with first.
    pub opencode: Option<RefusedOpenCode>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefusedOpenCode {
    Missing,
    /// Must be updated, with the minimum release when its own is what is refused.
    Outdated {
        installed: String,
        minimum: Option<String>,
    },
}
impl std::fmt::Display for CreationRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("workspace creation refused before publication")
    }
}
impl std::error::Error for CreationRefused {}

async fn creation_response(response: reqwest::Response) -> Result<Value> {
    // The server refuses an OpenCode it cannot work with before publishing anything.
    if response.status() == reqwest::StatusCode::UPGRADE_REQUIRED {
        // `super::read_json` rejects an error status before reading what it says.
        let data = crate::backend::read_json(response).await?;
        if data["error"] != "opencode_update_required" {
            return Err("workspace creation rejected with uncertain ownership".into());
        }
        let version = |key: &str| {
            data[key]
                .as_str()
                .filter(|v| !v.is_empty() && v.len() <= 64 && !v.contains(char::is_control))
                .map(str::to_owned)
        };
        let by_release = data["reason"]
            .as_str()
            .is_none_or(|reason| reason == "native_contract");
        let opencode = if data["reason"] == "missing" {
            Some(RefusedOpenCode::Missing)
        } else {
            version("actualVersion")
                .zip(version("minimumVersion"))
                .map(|(installed, minimum)| RefusedOpenCode::Outdated {
                    installed,
                    minimum: by_release.then_some(minimum),
                })
        };
        return Err(CreationRefused { opencode }.into());
    }
    if response.status() != reqwest::StatusCode::BAD_REQUEST {
        return read_json(response).await;
    }
    let mut bytes = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk?;
        if bytes.len() + chunk.len() > 512 {
            return Err("workspace creation rejection unavailable".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let message = std::str::from_utf8(&bytes)?;
    // These terminal validations precede record publication in the shared servers.
    if matches!(
        message,
        "Workspace directory is not authorized"
            | "OpenCode location is unavailable"
            | "Workspace folder changed during opening"
            | "Too many open workspaces"
            | "Too many workspace creations are already in progress"
            | "Workspace directory is being removed"
            | "Workspace manager is shutting down"
    ) {
        return Err(CreationRefused::default().into());
    }
    Err("workspace creation rejected with uncertain ownership".into())
}

impl Backend {
    /// Creates an independent occurrence; the request retains cleanup ownership until released.
    pub async fn create_project(&self, path: &str, request_id: &str) -> Result<Project> {
        if !crate::server_path::absolute(path) {
            return Err(CreationRefused::default().into());
        }
        let request_id = claim(request_id)?;
        let data = creation_response(
            self.client
                .post(format!("{}api/workspaces", self.base))
                .json(&json!({"path":path,"requestId":request_id}))
                .send()
                .await?,
        )
        .await?;
        if data["requestId"].as_str() != Some(request_id) {
            return Err("workspace creation claim mismatch".into());
        }
        project(&data)
    }

    pub async fn cancel_project_creation(&self, request_id: &str) -> Result<()> {
        let request_id = claim(request_id)?;
        no_content(
            self.client
                .post(format!("{}api/workspaces/creation/cancel", self.base))
                .json(&json!({"requestId":request_id}))
                .send()
                .await?,
        )
    }

    pub async fn release_project_creation(
        &self,
        workspace_id: &str,
        request_id: &str,
    ) -> Result<()> {
        if !valid_id(workspace_id) {
            return Err("invalid workspace id".into());
        }
        let request_id = claim(request_id)?;
        no_content(
            self.client
                .post(format!(
                    "{}api/workspaces/{workspace_id}/creation/release",
                    self.base
                ))
                .json(&json!({"requestId":request_id}))
                .send()
                .await?,
        )
    }

    /// Removes only the logical record; ordinary DELETE retains its physical folder.
    pub async fn release_project(&self, workspace_id: &str) -> Result<()> {
        if !valid_id(workspace_id) {
            return Err("invalid workspace id".into());
        }
        no_content(
            self.client
                .delete(format!("{}api/workspaces/{workspace_id}", self.base))
                .send()
                .await?,
        )
    }

    pub async fn projects(&self) -> Result<Vec<Project>> {
        let data = read_json(
            self.client
                .get(format!("{}api/workspaces", self.base))
                .send()
                .await?,
        )
        .await?;
        data.as_array()
            .filter(|v| v.len() <= 128)
            .ok_or("invalid workspace inventory")?
            .iter()
            .map(|item| {
                let p = project(item)?;
                if let Some(name) = item["name"].as_str() {
                    self.client.record_workspace_name(&p.id, name);
                }
                Ok(p)
            })
            .collect()
    }

    pub async fn open_project(&self, path: &str) -> Result<Project> {
        if !crate::server_path::absolute(path) {
            return Err("absolute folder required".into());
        }
        // Reuse an already-open physical folder without creating another server occurrence.
        if let Some(found) = self
            .projects()
            .await?
            .into_iter()
            .find(|p| crate::server_path::same(&p.path, path))
        {
            return Ok(found);
        }
        project(
            &read_json(
                self.client
                    .post(format!("{}api/workspaces", self.base))
                    .json(&json!({"path":path}))
                    .send()
                    .await?,
            )
            .await?,
        )
    }

    pub async fn workspace_missing(&self, id: &str) -> Result<bool> {
        Ok(self
            .projects()
            .await?
            .into_iter()
            .all(|workspace| workspace.id != id))
    }
}

fn claim(request_id: &str) -> Result<&str> {
    let request_id = request_id.trim();
    if request_id.is_empty() || !crate::within_utf16_units(request_id, 128) {
        return Err("invalid workspace creation request".into());
    }
    Ok(request_id)
}

fn no_content(response: reqwest::Response) -> Result<()> {
    let response = response.error_for_status()?;
    if response.status() != reqwest::StatusCode::NO_CONTENT {
        return Err("invalid workspace release acknowledgement".into());
    }
    Ok(())
}

pub(super) fn project(data: &Value) -> Result<Project> {
    let id = data["id"]
        .as_str()
        .filter(|v| valid_id(v))
        .ok_or("invalid workspace id")?;
    let path = data["location"]["directory"]
        .as_str()
        .filter(|v| crate::server_path::absolute(v))
        .ok_or("invalid workspace location")?;
    if data["location"].get("workspaceID").is_some() {
        return Err("foreign workspace location".into());
    }
    Ok(Project {
        id: id.into(),
        path: path.into(),
        temporary: data["temporary"].as_bool().unwrap_or(false),
    })
}
