use super::decode::{forms, models};
use super::types::{Form, Model, Permission, Snapshot, root_directory};
use super::{CONTROL_READ_BUDGET, PermissionList};
use crate::{
    backend::{Backend, read_json},
    history::{Result, valid_id},
};
use serde_json::Value;
use std::time::Duration;

pub(super) enum OwnerAbsence {
    Deleted,
    Local(crate::catalog::SessionAbsence),
}

// A workspace can disappear while the native session and its queues remain live.
pub(super) async fn owner_absence(
    response: reqwest::Response,
    session: &str,
) -> Option<OwnerAbsence> {
    use crate::catalog::SessionAbsence;
    let status = response.status().as_u16();
    let body = crate::backend::read_json_limited(response, 4096)
        .await
        .ok()?;
    match status {
        403 if body["reason"] == "session_located_elsewhere" => {
            Some(OwnerAbsence::Local(SessionAbsence::LocatedElsewhere))
        }
        404 if body["_tag"] == "SessionNotFoundError" && body["sessionID"] == session => {
            Some(OwnerAbsence::Deleted)
        }
        404 if body.get("_tag").is_none()
            && body.get("sessionID").is_none()
            && matches!(
                body["error"].as_str(),
                Some("session not found" | "session deleted")
            ) =>
        {
            Some(OwnerAbsence::Local(SessionAbsence::NotFound))
        }
        _ => None,
    }
}

impl Backend {
    pub async fn notification_label(&self) -> Option<String> {
        if !valid_id(&self.session) || self.session.starts_with("ses_cn_schedule_") {
            return None;
        }
        let project = self
            .projects()
            .await
            .ok()?
            .into_iter()
            .find(|project| project.id == self.workspace)?;
        let session = self.bind_root_session(&project, &self.session).await.ok()?;
        let title = session.title.trim();
        Some(
            if title.is_empty() {
                self.session.as_str()
            } else {
                title
            }
            .chars()
            .take(256)
            .collect(),
        )
    }

    pub async fn notification_session(&self, pending: Option<(bool, &str)>) -> Option<String> {
        self.notification_session_within(pending, CONTROL_READ_BUDGET)
            .await
    }

    pub(super) async fn notification_session_within(
        &self,
        pending: Option<(bool, &str)>,
        budget: Duration,
    ) -> Option<String> {
        if !valid_id(&self.session) || self.session.starts_with("ses_cn_schedule_") {
            return None;
        }
        let deadline = crate::runtime::Instant::now() + budget;
        let path = format!("session/{}", self.session);
        let record = self.control_get_within(&path, budget).await.ok()?;
        let directory = root_directory(&record, &self.session)?;
        let remaining = deadline.saturating_duration_since(crate::runtime::Instant::now());
        let present = match pending {
            Some((true, id)) => forms(
                &self
                    .control_get_within(&format!("{path}/form"), remaining)
                    .await
                    .ok()?,
                &self.session,
            )
            .ok()?
            .iter()
            .any(|form| form.id == id),
            Some((false, id)) => self
                .control_get_permissions_within(&format!("{path}/permission"), remaining)
                .await
                .ok()?
                .rows
                .iter()
                .any(|permission| permission.id == id),
            None => self.session_inactive_at_within(&directory, remaining).await,
        };
        present.then(|| {
            record["data"]["title"]
                .as_str()
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .unwrap_or(&self.session)
                .chars()
                .take(256)
                .collect()
        })
    }

    pub(super) fn control_url(&self, path: &str) -> String {
        format!(
            "{}workspaces/{}/instance/api/{path}",
            self.base, self.workspace
        )
    }
    pub(super) async fn control_get_permissions_within(
        &self,
        path: &str,
        timeout: Duration,
    ) -> Result<PermissionList> {
        self.control_get_permissions_for_within(&self.session, path, timeout)
            .await
    }
    pub(super) async fn control_get_permissions_for_within(
        &self,
        session: &str,
        path: &str,
        timeout: Duration,
    ) -> Result<PermissionList> {
        if timeout.is_zero() {
            return Err("control read timed out".into());
        }
        crate::agent_permissions::read_permissions(
            self.client
                .get(self.control_url(path))
                .header("x-codenomad-permission-diff", "summary-v1")
                .timeout(timeout)
                .send()
                .await?
                .error_for_status()?,
            session,
        )
        .await
    }
    pub(super) async fn control_get_within(&self, path: &str, timeout: Duration) -> Result<Value> {
        if timeout.is_zero() {
            return Err("control read timed out".into());
        }
        read_json(
            self.client
                .get(self.control_url(path))
                .timeout(timeout)
                .send()
                .await?
                .error_for_status()?,
        )
        .await
    }
    pub async fn control_get(&self, path: &str) -> Result<Value> {
        self.control_get_within(path, CONTROL_READ_BUDGET).await
    }
    pub async fn session_inactive_at(&self, directory: &str) -> bool {
        self.session_inactive_at_within(directory, CONTROL_READ_BUDGET)
            .await
    }
    pub(super) async fn session_inactive_at_within(
        &self,
        directory: &str,
        budget: Duration,
    ) -> bool {
        if !crate::absolute_server_path(directory) {
            return false;
        }
        let deadline = crate::runtime::Instant::now() + budget;
        let Ok(response) = self
            .client
            .get(self.control_url("session/active"))
            .query(&[("directory", directory)])
            .timeout(budget)
            .send()
            .await
            .and_then(|r| r.error_for_status())
        else {
            return false;
        };
        if !read_json(response).await.ok().is_some_and(|value| {
            value["data"]
                .as_object()
                .is_some_and(|active| !active.contains_key(&self.session))
        }) {
            return false;
        }
        // The relay can omit a member it could not scope during the active-list read.
        let remaining = deadline.saturating_duration_since(crate::runtime::Instant::now());
        let Ok(record) = self
            .control_get_within(&format!("session/{}", self.session), remaining)
            .await
        else {
            return false;
        };
        let time = &record["data"]["time"];
        root_directory(&record, &self.session)
            .as_deref()
            .is_some_and(|current| crate::same_server_path(current, directory))
            && matches!((time["busy"].as_u64(), time["idle"].as_u64()), (Some(busy), Some(idle)) if busy <= idle)
    }
    pub(super) async fn control_post(&self, path: &str, input: Value) -> Result<()> {
        let response = self
            .client
            .post(self.control_url(path))
            .json(&input)
            .timeout(Duration::from_secs(10))
            .send()
            .await?;
        super::confirm_control(response)
    }
    pub async fn model_catalog(&self, directory: &str) -> Option<Vec<Model>> {
        self.model_catalog_within(directory, CONTROL_READ_BUDGET)
            .await
    }
    pub async fn provider_names(
        &self,
        directory: &str,
    ) -> std::collections::BTreeMap<String, String> {
        self.provider_names_within(directory, CONTROL_READ_BUDGET)
            .await
    }
    async fn provider_names_within(
        &self,
        directory: &str,
        timeout: Duration,
    ) -> std::collections::BTreeMap<String, String> {
        let mut names = std::collections::BTreeMap::new();
        if timeout.is_zero() {
            return names;
        }
        let Ok(response) = self
            .client
            .get(self.control_url("provider"))
            .query(&[("location[directory]", directory)])
            .timeout(timeout)
            .send()
            .await
            .and_then(|r| r.error_for_status())
        else {
            return names;
        };
        let Ok(value) = read_json(response).await else {
            return names;
        };
        let Some(rows) = value["data"].as_array().filter(|v| v.len() <= 2048) else {
            return names;
        };
        for row in rows {
            if let Some(id) = row["id"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                let name = row["name"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(id);
                names.insert(id.to_owned(), name.to_owned());
            }
        }
        names
    }
    pub(super) async fn model_catalog_within(
        &self,
        directory: &str,
        timeout: Duration,
    ) -> Option<Vec<Model>> {
        if timeout.is_zero() {
            return None;
        }
        let response = self
            .client
            .get(self.control_url("model"))
            .query(&[("location[directory]", directory)])
            .timeout(timeout)
            .send()
            .await;
        match response.and_then(|r| r.error_for_status()) {
            Ok(response) => read_json(response).await.ok().and_then(|v| models(&v).ok()),
            Err(_) => None,
        }
    }
    pub async fn prompt_agent_catalog(
        &self,
        directory: &str,
    ) -> Option<Vec<crate::prompt_catalogue::Named>> {
        self.prompt_catalogue(directory, crate::prompt_catalogue::Catalogue::Agents)
            .await
            .ok()
    }
    pub(super) fn decode_session_snapshot(
        &self,
        session: &Result<Value>,
        models: Option<Vec<Model>>,
        permissions: Option<Vec<Permission>>,
        forms: Option<Vec<Form>>,
    ) -> (Snapshot, Option<String>) {
        let current = session
            .as_ref()
            .ok()
            .map(|v| {
                let mut model = v["data"]["model"].clone();
                // OpenCode can echo an omitted variant as "default".
                if let Some(fields) = model.as_object_mut()
                    && fields.get("variant").and_then(Value::as_str) == Some("default")
                {
                    fields.remove("variant");
                }
                model
            })
            .filter(|v| !v.is_null());
        let agent = session
            .as_ref()
            .ok()
            .and_then(|v| v["data"]["agent"].as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty() && value.len() <= 256)
            .map(str::to_owned);
        let raw_directory = session
            .as_ref()
            .ok()
            .and_then(|v| v["data"]["location"]["directory"].as_str())
            .map(str::to_owned);
        let running = session.as_ref().ok().is_some_and(|v| {
            v["data"]["time"]["busy"].as_f64().unwrap_or(0.0)
                > v["data"]["time"]["idle"].as_f64().unwrap_or(0.0)
        });
        let is_child = session.as_ref().ok().is_some_and(|v| {
            let parent = &v["data"]["parentID"];
            !parent.is_null() && parent.as_str() != Some("")
        });
        let snapshot = Snapshot {
            models,
            current,
            agent,
            is_child,
            directory: raw_directory
                .as_deref()
                .filter(|directory| crate::absolute_server_path(directory))
                .map(str::to_owned),
            session_known: session.is_ok(),
            usage: session
                .as_ref()
                .ok()
                .and_then(|v| crate::content::Usage::decode(&v["data"])),
            running,
            root_directory: session
                .as_ref()
                .ok()
                .and_then(|row| root_directory(row, &self.session)),
            permissions,
            forms,
        };
        (snapshot, raw_directory)
    }
    pub async fn session_snapshot(&self) -> (Snapshot, Option<String>) {
        let session = self.control_get(&format!("session/{}", self.session)).await;
        self.decode_session_snapshot(&session, None, None, None)
    }
    pub async fn permissions_snapshot(&self) -> Option<PermissionList> {
        self.control_get_permissions_within(
            &format!("session/{}/permission", self.session),
            CONTROL_READ_BUDGET,
        )
        .await
        .ok()
    }

    pub async fn permissions_snapshot_for(&self, session: &str) -> Option<PermissionList> {
        self.permission_owner_read(session)
            .await
            .map(|result| result.unwrap_or_default())
    }

    /// Only a successful list or a matching native deletion proves absence across
    /// occurrences. A local departure can retire this occurrence's dock rows only.
    pub async fn permission_owner_read(
        &self,
        session: &str,
    ) -> Option<std::result::Result<PermissionList, crate::catalog::SessionAbsence>> {
        if !valid_id(session) {
            return None;
        }
        let response = self
            .client
            .get(self.control_url(&format!("session/{session}/permission")))
            .header("x-codenomad-permission-diff", "summary-v1")
            .timeout(CONTROL_READ_BUDGET)
            .send()
            .await
            .ok()?;
        if matches!(response.status().as_u16(), 403 | 404) {
            return Some(match owner_absence(response, session).await? {
                OwnerAbsence::Deleted => Ok(PermissionList::default()),
                OwnerAbsence::Local(reason) => Err(reason),
            });
        }
        if !response.status().is_success() {
            return None;
        }
        crate::agent_permissions::read_permissions(response, session)
            .await
            .ok()
            .map(Ok)
    }

    pub async fn permission_detail(&self, id: &str) -> Result<Permission> {
        self.permission_detail_for(None, id).await
    }

    pub async fn permission_detail_for(
        &self,
        session: Option<&str>,
        id: &str,
    ) -> Result<Permission> {
        let target_session = session.unwrap_or(&self.session);
        if !valid_id(id) || !valid_id(target_session) {
            return Err("invalid permission id".into());
        }
        let response = self
            .client
            .get(self.control_url(&format!("session/{target_session}/permission/{id}")))
            .timeout(CONTROL_READ_BUDGET)
            .send()
            .await?
            .error_for_status()?;
        crate::agent_permissions::read_detail(response, target_session, id).await
    }
}
