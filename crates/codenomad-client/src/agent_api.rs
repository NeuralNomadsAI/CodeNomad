//! Bounded native control contracts. Credentials and model configuration never enter display models.
use crate::{
    backend::{Backend, read_json},
    history::{Result, valid_id},
};
use futures_lite::StreamExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};

const CONTROL_READ_BUDGET: Duration = Duration::from_secs(15);
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
pub struct ModelLimit {
    #[serde(default)]
    pub input: Option<u64>,
    #[serde(default)]
    pub context: Option<u64>,
    #[serde(default)]
    pub output: Option<u64>,
}

impl ModelLimit {
    /// Preferred context budget: positive `limit.input`, falling back to positive `limit.context`.
    pub fn available(&self) -> Option<u64> {
        self.input
            .filter(|&limit| limit > 0)
            .or_else(|| self.context.filter(|&limit| limit > 0))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub reference: Value,
    pub label: String,
    pub included: bool,
    pub limit: Option<ModelLimit>,
}
#[derive(Clone)]
pub struct Permission {
    pub id: String,
    pub session_id: String,
    pub action: String,
    pub resources: Vec<String>,
    pub message: String,
    pub supported: bool,
    pub tool: Option<ToolSource>,
    pub diff: Option<PermissionDiff>,
}

impl Permission {
    pub fn target_session<'a>(&'a self, current: &'a str) -> &'a str {
        if self.session_id.is_empty() {
            current
        } else {
            self.session_id.as_str()
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PermissionDiff {
    Source {
        text: Arc<str>,
        path: Option<PermissionDiffPath>,
    },
    Deferred,
    Unavailable,
}
impl PermissionDiff {
    pub const PAGE_UNITS: usize = 10_000;

    pub fn fingerprint(diff: Option<&Self>) -> Result<String> {
        match diff {
            None => Ok("none".into()),
            Some(Self::Source { text, path }) => {
                let path = path.as_ref().map_or_else(
                    || "-".to_owned(),
                    |path| {
                        path.fingerprint
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect()
                    },
                );
                Ok(format!("{:x}:{path}", Sha256::digest(text.as_bytes())))
            }
            Some(Self::Deferred | Self::Unavailable) => Err("permission diff unavailable".into()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionDiffPath {
    pub label: String,
    fingerprint: [u8; 32],
}

impl From<&str> for PermissionDiffPath {
    fn from(path: &str) -> Self {
        let name = path
            .rsplit(['/', '\\'])
            .next()
            .filter(|name| !name.is_empty());
        Self {
            label: crate::agent_permissions::truncate_utf8(name.unwrap_or(path), 4096)
                .0
                .into(),
            fingerprint: Sha256::digest(path.as_bytes()).into(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormLocation {
    pub directory: String,
    pub workspace_id: Option<String>,
}

impl FormLocation {
    pub fn request_headers(&self) -> Vec<(&'static str, String)> {
        let mut headers = vec![(
            "x-opencode-directory",
            encode_uri_component(&self.directory),
        )];
        if let Some(workspace_id) = &self.workspace_id {
            let context = json!({
                "directory": self.directory,
                "workspaceID": workspace_id,
            })
            .to_string();
            headers.push(("x-codenomad-location", encode_uri_component(&context)));
        }
        headers
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FormOwner {
    #[default]
    Session,
    OtherSession(String),
    Global(Option<FormLocation>),
}

impl FormOwner {
    pub fn session_id<'a>(&'a self, current: &'a str) -> &'a str {
        match self {
            Self::Session => current,
            Self::OtherSession(id) => id.as_str(),
            Self::Global(_) => "global",
        }
    }
}

#[derive(Clone)]
pub struct Form {
    pub id: String,
    pub title: String,
    pub fields: Vec<Value>,
    pub tool: Option<ToolSource>,
    pub infer_websearch: bool,
    pub owner: FormOwner,
}

fn encode_uri_component(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        let unescaped = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            );
        if unescaped {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ToolSource {
    pub message: String,
    pub call: String,
}

fn target(message: &Value, call: &Value) -> Option<ToolSource> {
    let id = |value: &Value| value.as_str().filter(|id| valid_id(id)).map(str::to_owned);
    Some(ToolSource {
        message: id(message)?,
        call: id(call)?,
    })
}

fn tool_source(row: &Value) -> Option<ToolSource> {
    let source = &row["source"];
    if source["type"] != "tool" {
        return None;
    }
    let (message, call) = (source["messageID"].as_str()?, source["id"].as_str()?);
    if !valid_id(message) || call.is_empty() || call.len() > 512 {
        return None;
    }
    Some(ToolSource {
        message: message.into(),
        call: call.into(),
    })
}
#[derive(Clone)]
pub struct FormsSnapshot {
    pub forms: Vec<Form>,
    /// Whether every project directory was authoritatively scanned without errors or truncation.
    /// When `false`, previously known external forms from unscanned directories are retained.
    pub global_complete: bool,
    pub scanned_global_directories: Vec<String>,
    /// Workspace-wide pending permissions belonging to sessions other than the active session.
    pub external_permissions: Vec<Permission>,
    /// Whether `external_permissions` came from an authoritative workspace pending scan.
    pub external_permissions_known: bool,
    /// Whether every project directory was scanned completely for `external_permissions`.
    pub external_permissions_complete: bool,
}

impl FormsSnapshot {
    pub fn complete(forms: Vec<Form>) -> Self {
        Self {
            forms,
            global_complete: true,
            scanned_global_directories: Vec::new(),
            external_permissions: Vec::new(),
            external_permissions_known: false,
            external_permissions_complete: false,
        }
    }

    pub fn merge_prior(self, prior: &[Form], settled_id: Option<&str>) -> Vec<Form> {
        if self.global_complete {
            return self.forms;
        }
        let mut merged = self.forms;
        let mut seen: std::collections::HashSet<String> =
            merged.iter().map(|form| form.id.clone()).collect();
        for existing in prior {
            if merged.len() >= 128 {
                break;
            }
            if settled_id == Some(existing.id.as_str()) {
                continue;
            }
            match &existing.owner {
                FormOwner::Session => continue,
                FormOwner::OtherSession(_) => {
                    if seen.insert(existing.id.clone()) {
                        merged.push(existing.clone());
                    }
                }
                FormOwner::Global(location) => {
                    let dir_scanned = location.as_ref().is_some_and(|loc| {
                        self.scanned_global_directories
                            .iter()
                            .any(|scanned| crate::same_server_path(scanned, &loc.directory))
                    });
                    if !dir_scanned && seen.insert(existing.id.clone()) {
                        merged.push(existing.clone());
                    }
                }
            }
        }
        merged
    }
}

struct GlobalFormsScan {
    forms: Vec<Form>,
    complete: bool,
    scanned_directories: Vec<String>,
    external_permissions: Vec<Permission>,
    external_permissions_known: bool,
    external_permissions_complete: bool,
}

impl GlobalFormsScan {
    fn incomplete() -> Self {
        Self {
            forms: Vec::new(),
            complete: false,
            scanned_directories: Vec::new(),
            external_permissions: Vec::new(),
            external_permissions_known: false,
            external_permissions_complete: false,
        }
    }
}

enum PendingRequestsOutcome {
    Supported(GlobalFormsScan),
    Unsupported,
    Failed,
}

fn push_scanned_directory(scanned: &mut Vec<String>, directory: &str) {
    if !directory.trim().is_empty()
        && !scanned
            .iter()
            .any(|existing| crate::same_server_path(existing, directory))
    {
        scanned.push(directory.to_owned());
    }
}

pub struct Snapshot {
    pub models: Option<Vec<Model>>,
    pub current: Option<Value>,
    pub agent: Option<String>,
    pub is_child: bool,
    pub directory: Option<String>,
    pub session_known: bool,
    pub usage: Option<crate::content::Usage>,
    pub running: bool,
    pub root_directory: Option<String>,
    pub permissions: Option<Vec<Permission>>,
    pub forms: Option<Vec<Form>>,
}

/// Metadata from the session read already made by the interruption dock.
fn root_directory(session: &Value, id: &str) -> Option<String> {
    let row = &session["data"];
    if row["id"] != id || !row["parentID"].is_null() {
        return None;
    }
    row["location"]["directory"]
        .as_str()
        .filter(|path| {
            crate::absolute_server_path(path) && row["location"]["workspaceID"].is_null()
        })
        .map(str::to_owned)
}
pub enum Action {
    Model(Value),
    Agent(String),
    AgentModel(String, Value),
    Permission(
        String,
        String,
        String,
        Option<PermissionDiff>,
        Option<String>,
    ),
    Answer(String, Value, Vec<Value>, FormOwner),
    Cancel(String, FormOwner),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormReplyOutcome {
    Ok,
    ValidationRejected(Option<String>),
    Failed,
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

    async fn notification_session_within(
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

    fn control_url(&self, path: &str) -> String {
        format!(
            "{}workspaces/{}/instance/api/{path}",
            self.base, self.workspace
        )
    }
    async fn control_get_permissions_within(
        &self,
        path: &str,
        timeout: Duration,
    ) -> Result<Vec<Permission>> {
        self.control_get_permissions_for_within(&self.session, path, timeout)
            .await
    }
    async fn control_get_permissions_for_within(
        &self,
        session: &str,
        path: &str,
        timeout: Duration,
    ) -> Result<Vec<Permission>> {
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
    async fn control_get_within(&self, path: &str, timeout: Duration) -> Result<Value> {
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
    async fn session_inactive_at_within(&self, directory: &str, budget: Duration) -> bool {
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
    async fn control_post(&self, path: &str, input: Value) -> Result<()> {
        self.client
            .post(self.control_url(path))
            .json(&input)
            .timeout(Duration::from_secs(10))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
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
    async fn model_catalog_within(&self, directory: &str, timeout: Duration) -> Option<Vec<Model>> {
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
    fn decode_session_snapshot(
        &self,
        session: &Result<Value>,
        models: Option<Vec<Model>>,
        permissions: Option<Vec<Permission>>,
        forms: Option<Vec<Form>>,
    ) -> (Snapshot, Option<String>) {
        let current = session
            .as_ref()
            .ok()
            .map(|v| v["data"]["model"].clone())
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
    pub async fn permissions_snapshot(&self) -> Option<Vec<Permission>> {
        self.control_get_permissions_within(
            &format!("session/{}/permission", self.session),
            CONTROL_READ_BUDGET,
        )
        .await
        .ok()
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
    pub async fn forms_snapshot(&self) -> Option<FormsSnapshot> {
        let deadline = crate::runtime::Instant::now() + CONTROL_READ_BUDGET;
        let session_raw = self
            .control_get_within(
                &format!("session/{}/form", self.session),
                CONTROL_READ_BUDGET,
            )
            .await
            .ok()?;
        let mut out = forms(&session_raw, &self.session).ok()?;
        let mut seen: std::collections::HashSet<String> =
            out.iter().map(|form| form.id.clone()).collect();
        let global = self.global_forms_within(deadline).await;
        let mut truncated = false;
        for form in global.forms {
            if out.len() >= 128 {
                truncated = true;
                break;
            }
            if seen.insert(form.id.clone()) {
                out.push(form);
            }
        }
        Some(FormsSnapshot {
            forms: out,
            global_complete: global.complete && !truncated,
            scanned_global_directories: if truncated {
                Vec::new()
            } else {
                global.scanned_directories
            },
            external_permissions: global.external_permissions,
            external_permissions_known: global.external_permissions_known,
            external_permissions_complete: global.external_permissions_complete,
        })
    }

    async fn workspace_form_directories(
        &self,
        deadline: crate::runtime::Instant,
    ) -> Option<(Vec<String>, bool)> {
        let timeout = deadline.saturating_duration_since(crate::runtime::Instant::now());
        if timeout.is_zero() {
            return None;
        }
        let response = self
            .client
            .get(format!(
                "{}api/workspaces/{}/worktrees",
                self.base, self.workspace
            ))
            .timeout(timeout)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .ok()?;
        let data = read_json(response).await.ok()?;
        let trees = data["worktrees"].as_array()?;
        if trees.len() > 128 {
            return None;
        }
        let mut dirs = Vec::new();
        let mut all_fit = true;
        for tree in trees {
            if tree["nestedFolderMissing"].as_bool() == Some(true) {
                continue;
            }
            let Some(dir) = tree["serviceDirectory"]
                .as_str()
                .or_else(|| tree["directory"].as_str())
                .filter(|d| !d.trim().is_empty() && !d.contains('\0') && d.len() <= 4096)
            else {
                all_fit = false;
                continue;
            };
            if !dirs.iter().any(|existing: &String| existing == dir) {
                if dirs.len() >= 64 {
                    all_fit = false;
                    break;
                }
                dirs.push(dir.to_owned());
            }
        }
        Some((dirs, all_fit))
    }

    async fn pending_requests_global_forms(
        &self,
        directories: &[String],
        all_dirs_fit: bool,
        deadline: crate::runtime::Instant,
    ) -> PendingRequestsOutcome {
        if directories.is_empty() {
            return PendingRequestsOutcome::Unsupported;
        }
        let timeout = deadline.saturating_duration_since(crate::runtime::Instant::now());
        if timeout.is_zero() {
            return PendingRequestsOutcome::Failed;
        }
        let query: Vec<(&str, &str)> = directories
            .iter()
            .take(64)
            .map(|dir| ("directories", dir.as_str()))
            .collect();
        let response = match self
            .client
            .get(format!(
                "{}api/workspaces/{}/pending-requests",
                self.base, self.workspace
            ))
            .query(&query)
            .timeout(timeout)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(_) => return PendingRequestsOutcome::Failed,
        };
        let status = response.status();
        if matches!(status.as_u16(), 404 | 405 | 501) {
            return PendingRequestsOutcome::Unsupported;
        }
        if !status.is_success() {
            return PendingRequestsOutcome::Failed;
        }
        let Ok(body) = read_json(response).await else {
            return PendingRequestsOutcome::Failed;
        };
        if body["supported"] == false {
            return PendingRequestsOutcome::Unsupported;
        }
        if body["supported"] != true {
            return PendingRequestsOutcome::Failed;
        }
        let Some(entries) = body["directories"].as_array() else {
            return PendingRequestsOutcome::Failed;
        };
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut ext_perms = Vec::new();
        let mut seen_perms = std::collections::HashSet::new();
        let mut perms_truncated = false;
        let mut scanned_directories = Vec::new();
        let mut all_ok = all_dirs_fit && entries.len() <= 64;
        for entry in entries.iter().take(64) {
            if entry["status"] != "ok" {
                all_ok = false;
                continue;
            }
            let Some(entry_dir) = entry["directory"].as_str().filter(|d| !d.trim().is_empty())
            else {
                all_ok = false;
                continue;
            };
            let Some(locations) = entry["locations"].as_array() else {
                all_ok = false;
                continue;
            };
            let mut entry_complete = locations.len() <= 64;
            let mut loc_dirs = Vec::new();
            for loc_entry in locations.iter().take(64) {
                let location = parse_form_location(&loc_entry["location"], Some(entry_dir));
                if let Some(ref loc) = location {
                    loc_dirs.push(loc.directory.clone());
                }
                if let Some(perm_val) = loc_entry.get("permissions") {
                    if perm_val.as_array().is_some_and(|rows| rows.len() > 128) {
                        perms_truncated = true;
                        entry_complete = false;
                    }
                    if let Ok(parsed) = crate::agent_permissions::parse_array_any(perm_val) {
                        for perm in parsed {
                            if perm.session_id == self.session {
                                continue;
                            }
                            if ext_perms.len() >= 128 {
                                perms_truncated = true;
                                entry_complete = false;
                                break;
                            }
                            if seen_perms.insert(perm.id.clone()) {
                                ext_perms.push(perm);
                            }
                        }
                    } else {
                        perms_truncated = true;
                        entry_complete = false;
                    }
                } else {
                    perms_truncated = true;
                    entry_complete = false;
                }
                if let Some(form_rows) = loc_entry["forms"].as_array() {
                    if form_rows.len() > 128 {
                        entry_complete = false;
                    } else {
                        let before = out.len();
                        decode_workspace_form_rows(
                            form_rows,
                            &self.session,
                            true,
                            &location,
                            &mut seen,
                            &mut out,
                        );
                        if out.len() >= 128 && out.len() > before {
                            entry_complete = false;
                            all_ok = false;
                            break;
                        }
                    }
                } else {
                    entry_complete = false;
                }
            }
            if entry_complete {
                push_scanned_directory(&mut scanned_directories, entry_dir);
                for dir in loc_dirs {
                    push_scanned_directory(&mut scanned_directories, &dir);
                }
            } else {
                all_ok = false;
            }
            if out.len() >= 128 {
                all_ok = false;
                break;
            }
        }
        let all_requested_scanned = directories.iter().all(|requested| {
            scanned_directories
                .iter()
                .any(|scanned| crate::same_server_path(scanned, requested))
        });
        let complete = all_ok && all_requested_scanned;
        PendingRequestsOutcome::Supported(GlobalFormsScan {
            forms: out,
            complete,
            scanned_directories,
            external_permissions: ext_perms,
            external_permissions_known: true,
            external_permissions_complete: complete && !perms_truncated,
        })
    }

    async fn list_global_forms_at(
        &self,
        location: Option<&FormLocation>,
        include_other_sessions: bool,
        deadline: crate::runtime::Instant,
    ) -> Result<(Vec<Form>, Option<FormLocation>, bool)> {
        let timeout = deadline.saturating_duration_since(crate::runtime::Instant::now());
        if timeout.is_zero() {
            return Err("control read timed out".into());
        }
        let mut req = self.client.get(self.control_url("form")).timeout(timeout);
        let fallback_dir = location.map(|loc| loc.directory.as_str());
        if let Some(loc) = location {
            req = req.query(&[("location[directory]", loc.directory.as_str())]);
            if let Some(workspace_id) = &loc.workspace_id {
                let context = json!({
                    "directory": loc.directory,
                    "workspaceID": workspace_id,
                })
                .to_string();
                req = req.header("x-codenomad-location", encode_uri_component(&context));
            }
        }
        let response = req.send().await?.error_for_status()?;
        let body = read_json(response).await?;
        let rows = rows(&body)?;
        let resolved_location = parse_form_location(&body["location"], fallback_dir);
        let complete = body["complete"].as_bool() != Some(false) && rows.len() <= 128;
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        decode_workspace_form_rows(
            rows,
            &self.session,
            include_other_sessions,
            &resolved_location,
            &mut seen,
            &mut out,
        );
        Ok((out, resolved_location, complete))
    }

    async fn global_forms_within(&self, deadline: crate::runtime::Instant) -> GlobalFormsScan {
        let Some((directories, all_dirs_fit)) = self.workspace_form_directories(deadline).await
        else {
            // Worktree discovery failed: attempt a best-effort unscoped read so new default-scope
            // forms appear, while keeping the scan incomplete to retain other worktrees' forms.
            if let Ok((forms, resolved_location, complete)) =
                self.list_global_forms_at(None, true, deadline).await
            {
                let mut scanned_directories = Vec::new();
                if complete && let Some(loc) = resolved_location {
                    push_scanned_directory(&mut scanned_directories, &loc.directory);
                }
                return GlobalFormsScan {
                    forms,
                    complete: false,
                    scanned_directories,
                    external_permissions: Vec::new(),
                    external_permissions_known: false,
                    external_permissions_complete: false,
                };
            }
            return GlobalFormsScan::incomplete();
        };
        if directories.is_empty() {
            if let Ok((forms, resolved_location, complete)) =
                self.list_global_forms_at(None, true, deadline).await
            {
                let mut scanned_directories = Vec::new();
                if complete && let Some(loc) = resolved_location {
                    push_scanned_directory(&mut scanned_directories, &loc.directory);
                }
                return GlobalFormsScan {
                    forms,
                    complete: all_dirs_fit && complete,
                    scanned_directories,
                    external_permissions: Vec::new(),
                    external_permissions_known: false,
                    external_permissions_complete: false,
                };
            }
            return GlobalFormsScan::incomplete();
        }
        match self
            .pending_requests_global_forms(&directories, all_dirs_fit, deadline)
            .await
        {
            PendingRequestsOutcome::Supported(scan) => return scan,
            PendingRequestsOutcome::Failed => return GlobalFormsScan::incomplete(),
            PendingRequestsOutcome::Unsupported => {}
        }
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut scanned_directories = Vec::new();
        let mut all_ok = all_dirs_fit && directories.len() <= 16;
        for dir in directories.iter().take(16) {
            let loc = FormLocation {
                directory: dir.clone(),
                workspace_id: None,
            };
            match self.list_global_forms_at(Some(&loc), true, deadline).await {
                Ok((forms, resolved_location, complete)) => {
                    let mut truncated = false;
                    for form in forms {
                        if out.len() >= 128 {
                            truncated = true;
                            break;
                        }
                        if seen.insert(form.id.clone()) {
                            out.push(form);
                        }
                    }
                    if complete && !truncated {
                        push_scanned_directory(&mut scanned_directories, dir);
                        if let Some(resolved) = resolved_location {
                            push_scanned_directory(&mut scanned_directories, &resolved.directory);
                        }
                    } else {
                        all_ok = false;
                    }
                    if truncated {
                        break;
                    }
                }
                Err(_) => {
                    all_ok = false;
                }
            }
        }
        GlobalFormsScan {
            forms: out,
            complete: all_ok,
            scanned_directories,
            external_permissions: Vec::new(),
            external_permissions_known: false,
            external_permissions_complete: false,
        }
    }

    async fn pending_forms_for_owner(&self, owner: &FormOwner) -> Result<Vec<Form>> {
        match owner {
            FormOwner::Session => forms(
                &self
                    .control_get(&format!("session/{}/form", self.session))
                    .await?,
                &self.session,
            ),
            FormOwner::OtherSession(session_id) => {
                if !valid_id(session_id) {
                    return Err("invalid session id".into());
                }
                forms(
                    &self
                        .control_get(&format!("session/{session_id}/form"))
                        .await?,
                    session_id,
                )
            }
            FormOwner::Global(location) => {
                let deadline = crate::runtime::Instant::now() + CONTROL_READ_BUDGET;
                match self
                    .list_global_forms_at(location.as_ref(), false, deadline)
                    .await
                {
                    Ok((found, _, _))
                        if !found.is_empty()
                            || location.as_ref().is_none_or(|l| l.workspace_id.is_none()) =>
                    {
                        Ok(found)
                    }
                    result => {
                        if let Some(loc) = location
                            && loc.workspace_id.is_some()
                            && let PendingRequestsOutcome::Supported(scan) = self
                                .pending_requests_global_forms(
                                    std::slice::from_ref(&loc.directory),
                                    true,
                                    deadline,
                                )
                                .await
                            && (scan.complete
                                || scan
                                    .scanned_directories
                                    .iter()
                                    .any(|d| crate::same_server_path(d, &loc.directory)))
                        {
                            return Ok(scan
                                .forms
                                .into_iter()
                                .filter(|f| f.owner == *owner)
                                .collect());
                        }
                        result.map(|(found, _, _)| found)
                    }
                }
            }
        }
    }

    fn owner_form_base(&self, owner: &FormOwner) -> String {
        match owner {
            FormOwner::Session => format!("session/{}", self.session),
            FormOwner::OtherSession(session_id) => format!("session/{session_id}"),
            FormOwner::Global(_) => "session/global".into(),
        }
    }

    fn apply_owner_headers(
        &self,
        mut req: reqwest::RequestBuilder,
        owner: &FormOwner,
    ) -> reqwest::RequestBuilder {
        if let FormOwner::Global(Some(location)) = owner {
            for (name, value) in location.request_headers() {
                req = req.header(name, value);
            }
        }
        req
    }
    async fn action_model_within(
        &self,
        reference: &Value,
        budget: Duration,
    ) -> Result<(Snapshot, Option<String>)> {
        let path = format!("session/{}", self.session);
        let deadline = crate::runtime::Instant::now() + budget;
        let session = self
            .control_get_within(&path, budget)
            .await
            .map_err(|_| "model catalogue changed")?;
        let directory = session["data"]["location"]["directory"]
            .as_str()
            .ok_or("model catalogue changed")?;
        let remaining = deadline.saturating_duration_since(crate::runtime::Instant::now());
        let rows = self
            .model_catalog_within(directory, remaining)
            .await
            .ok_or("model catalogue changed")?;
        if !rows.iter().any(|m| m.reference == *reference) {
            return Err("model catalogue changed".into());
        }
        self.control_post(&format!("{path}/model"), json!({"model":reference}))
            .await?;
        let fresh = self.control_get(&path).await?;
        if fresh["data"]["model"] != *reference {
            return Err("model change is unconfirmed".into());
        }
        Ok(self.decode_session_snapshot(&Ok(fresh), None, None, None))
    }
    pub async fn apply_model(&self, reference: &Value) -> Result<(Snapshot, Option<String>)> {
        self.action_model_within(reference, CONTROL_READ_BUDGET)
            .await
    }
    async fn action_agent_within(
        &self,
        agent: &str,
        budget: Duration,
    ) -> Result<(Snapshot, Option<String>)> {
        if agent.trim().is_empty() || agent.len() > 256 {
            return Err("invalid agent selection".into());
        }
        let path = format!("session/{}", self.session);
        let session = self
            .control_get_within(&path, budget)
            .await
            .map_err(|_| "agent catalogue changed")?;
        let directory = session["data"]["location"]["directory"]
            .as_str()
            .ok_or("agent catalogue changed")?;
        let is_child = !session["data"]["parentID"].is_null();
        let current_agent = session["data"]["agent"].as_str();
        let rows = self
            .prompt_agent_catalog(directory)
            .await
            .ok_or("agent catalogue changed")?;
        let allowed = rows.iter().any(|entry| {
            entry.id == agent
                && (is_child || entry.primary || current_agent == Some(entry.id.as_str()))
        });
        if !allowed {
            return Err("agent catalogue changed".into());
        }
        self.control_post(&format!("{path}/agent"), json!({"agent": agent}))
            .await?;
        let fresh = self.control_get(&path).await?;
        if fresh["data"]["agent"].as_str() != Some(agent) {
            return Err("agent change is unconfirmed".into());
        }
        Ok(self.decode_session_snapshot(&Ok(fresh), None, None, None))
    }
    pub async fn apply_agent(&self, agent: &str) -> Result<(Snapshot, Option<String>)> {
        self.action_agent_within(agent, CONTROL_READ_BUDGET).await
    }
    pub async fn apply_agent_and_model(
        &self,
        agent: &str,
        reference: &Value,
    ) -> Result<(Snapshot, Option<String>)> {
        let _first = self.action_agent_within(agent, CONTROL_READ_BUDGET).await?;
        self.action_model_within(reference, CONTROL_READ_BUDGET)
            .await
    }
    pub async fn agent_action(&self, action: &Action) -> Result<()> {
        match action {
            Action::Model(reference) => self.apply_model(reference).await.map(|_| ()),
            Action::Agent(agent) => self.apply_agent(agent).await.map(|_| ()),
            Action::AgentModel(agent, reference) => self
                .apply_agent_and_model(agent, reference)
                .await
                .map(|_| ()),
            Action::Permission(id, decision, message, expected_diff, target_session) => {
                let session = target_session.as_deref().unwrap_or(&self.session);
                if !matches!(decision.as_str(), "once" | "always" | "reject")
                    || !valid_id(id)
                    || !valid_id(session)
                    || message.encode_utf16().count() > 4096
                {
                    return Err("invalid permission reply".into());
                }
                let target_path = format!("session/{session}");
                if decision != "reject" {
                    let pending = self
                        .control_get_permissions_for_within(
                            session,
                            &format!("{target_path}/permission"),
                            CONTROL_READ_BUDGET,
                        )
                        .await?;
                    let Some(permission) = pending.iter().find(|p| p.id == *id) else {
                        return Err("permission is no longer pending".into());
                    };
                    if !permission.supported {
                        return Err("invalid permission reply".into());
                    }
                    let current = if permission.diff == Some(PermissionDiff::Deferred) {
                        let detail = self.permission_detail_for(Some(session), id).await?;
                        if !detail.supported {
                            return Err("invalid permission reply".into());
                        }
                        detail.diff
                    } else {
                        permission.diff.clone()
                    };
                    if current != *expected_diff {
                        return Err("permission diff changed".into());
                    }
                }
                // Denial only needs the relay's exact pending-request check.
                let mut reply = self
                    .client
                    .post(self.control_url(&format!("{target_path}/permission/{id}/reply")))
                    .header("x-codenomad-permission-review", "v1");
                if decision != "reject" {
                    let patch = PermissionDiff::fingerprint(expected_diff.as_ref())?;
                    reply = reply.header(
                        "x-codenomad-permission-diff",
                        format!("{:x}", Sha256::digest(format!("{session}\0{id}\0{patch}"))),
                    );
                }
                reply
                    .json(&json!({"decision":decision,"message":message}))
                    .timeout(Duration::from_secs(10))
                    .send()
                    .await?
                    .error_for_status()?;
                Ok(())
            }
            Action::Answer(id, answer, fields, owner) => {
                let pending = self.pending_forms_for_owner(owner).await?;
                if !pending.iter().any(|f| f.id == *id && f.fields == *fields) {
                    return Err("question changed".into());
                }
                let base = self.owner_form_base(owner);
                let req = self
                    .client
                    .post(self.control_url(&format!("{base}/form/{id}/reply")))
                    .json(&json!({"answer": answer}))
                    .timeout(Duration::from_secs(10));
                self.apply_owner_headers(req, owner)
                    .send()
                    .await?
                    .error_for_status()?;
                Ok(())
            }
            Action::Cancel(id, owner) => {
                let pending = self.pending_forms_for_owner(owner).await?;
                if !pending.iter().any(|f| f.id == *id) {
                    return Err("question is no longer pending".into());
                }
                let base = self.owner_form_base(owner);
                let req = self
                    .client
                    .delete(self.control_url(&format!("{base}/form/{id}")))
                    .timeout(Duration::from_secs(10));
                self.apply_owner_headers(req, owner)
                    .send()
                    .await?
                    .error_for_status()?;
                Ok(())
            }
        }
    }
    pub async fn agent_form_action(&self, action: &Action) -> FormReplyOutcome {
        let Action::Answer(id, answer, fields, owner) = action else {
            return match self.agent_action(action).await {
                Ok(()) => FormReplyOutcome::Ok,
                Err(_) => FormReplyOutcome::Failed,
            };
        };
        let Ok(pending) = self.pending_forms_for_owner(owner).await else {
            return FormReplyOutcome::Failed;
        };
        if !pending.iter().any(|f| f.id == *id && f.fields == *fields) {
            return FormReplyOutcome::Failed;
        }
        let base = self.owner_form_base(owner);
        let req = self
            .client
            .post(self.control_url(&format!("{base}/form/{id}/reply")))
            .json(&json!({"answer": answer}))
            .timeout(Duration::from_secs(10));
        let Ok(response) = self.apply_owner_headers(req, owner).send().await else {
            return FormReplyOutcome::Failed;
        };
        let status = response.status();
        if status.is_success() {
            return FormReplyOutcome::Ok;
        }
        if matches!(status.as_u16(), 400 | 422) {
            const MAX_REJECTION_BODY_BYTES: usize = 16_384;
            let mut buf = Vec::new();
            let mut chunks = response.bytes_stream();
            while let Some(chunk) = chunks.next().await {
                let Ok(chunk) = chunk else {
                    break;
                };
                let remaining = MAX_REJECTION_BODY_BYTES.saturating_sub(buf.len());
                if remaining == 0 {
                    break;
                }
                let take = chunk.len().min(remaining);
                buf.extend_from_slice(&chunk[..take]);
                if buf.len() >= MAX_REJECTION_BODY_BYTES {
                    break;
                }
            }
            drop(chunks);
            let text = String::from_utf8_lossy(&buf).trim().to_string();
            let body = (!text.is_empty()).then_some(text);
            return FormReplyOutcome::ValidationRejected(body);
        }
        FormReplyOutcome::Failed
    }
    pub async fn interrupt(&self) -> Result<()> {
        self.control_post(
            &format!("session/{}/interrupt", self.session),
            json!({"resume":true}),
        )
        .await
    }
}
fn string(value: &Value, max: usize) -> Result<String> {
    value
        .as_str()
        .filter(|s| s.len() <= max)
        .map(str::to_string)
        .ok_or_else(|| "invalid control string".into())
}
fn model_cost(raw: &Value) -> Value {
    let entry = raw.get(0).unwrap_or(raw);
    json!({
        "input": entry["input"].as_f64().unwrap_or(0.0),
        "output": entry["output"].as_f64().unwrap_or(0.0),
    })
}

fn limit_u64(value: &Value) -> Option<u64> {
    if let Some(n) = value.as_u64() {
        return Some(n);
    }
    value
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0 && n.fract() == 0.0 && *n <= 9_007_199_254_740_991.0)
        .map(|n| n as u64)
}

fn decode_model_limit(value: &Value) -> Option<ModelLimit> {
    let map = value.as_object()?;
    let limit = ModelLimit {
        input: map.get("input").and_then(limit_u64),
        context: map.get("context").and_then(limit_u64),
        output: map.get("output").and_then(limit_u64),
    };
    (limit.input.is_some() || limit.context.is_some() || limit.output.is_some()).then_some(limit)
}

pub fn models(value: &Value) -> Result<Vec<Model>> {
    models_with_providers(value, &std::collections::BTreeMap::new())
}

pub fn models_with_providers(
    value: &Value,
    provider_names: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<Model>> {
    let rows = value["data"]
        .as_array()
        .filter(|v| v.len() <= 2048)
        .ok_or("invalid model catalogue")?;
    let mut out = vec![];
    for row in rows.iter().filter(|r| r["enabled"] == true) {
        let id = string(&row["id"], 512)?;
        let provider = string(&row["providerID"], 256)?;
        let name = string(&row["name"], 512)?;
        if id.is_empty() || provider.is_empty() {
            return Err("empty model identity".into());
        }
        let provider_label = provider_names
            .get(&provider)
            .map(String::as_str)
            .or_else(|| {
                row["providerName"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or(&provider);
        let cost = model_cost(&row["cost"]);
        let included = cost["input"].as_f64() == Some(0.0) && cost["output"].as_f64() == Some(0.0);
        let limit = decode_model_limit(&row["limit"]);
        out.push(Model {
            reference: json!({"id":id,"providerID":provider}),
            label: format!("{provider_label} · {name}"),
            included,
            limit,
        });
        if let Some(variants) = row["variants"].as_array().filter(|v| v.len() <= 32) {
            for variant in variants {
                let v = string(&variant["id"], 256)?;
                let variant_limit = decode_model_limit(&variant["limit"]).or(limit);
                out.push(Model {
                    reference: json!({"id":id,"providerID":provider,"variant":v}),
                    label: format!("{provider_label} · {name} · {v}"),
                    included,
                    limit: variant_limit,
                });
            }
        }
        if out.len() > 4096 {
            return Err("model catalogue bound reached".into());
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|m| seen.insert(m.reference.to_string()));
    Ok(out)
}
fn rows(value: &Value) -> Result<&Vec<Value>> {
    value["data"]
        .as_array()
        .filter(|v| v.len() <= 128)
        .ok_or_else(|| "pending request bound reached".into())
}
pub fn permissions(value: &Value, session: &str) -> Result<Vec<Permission>> {
    crate::agent_permissions::parse_value(value, session)
}
fn parse_form_location(value: &Value, fallback_dir: Option<&str>) -> Option<FormLocation> {
    let valid_dir = |s: &str| !s.trim().is_empty() && !s.contains('\0') && s.len() <= 4096;
    let directory = value["directory"]
        .as_str()
        .filter(|d| valid_dir(d))
        .or_else(|| fallback_dir.filter(|d| valid_dir(d)))?
        .to_owned();
    let workspace_id = value["workspaceID"]
        .as_str()
        .filter(|id| !id.trim().is_empty() && !id.contains('\0') && id.len() <= 256)
        .map(str::to_owned);
    Some(FormLocation {
        directory,
        workspace_id,
    })
}

fn decode_form_row(
    row: &Value,
    owner: FormOwner,
    seen: &mut std::collections::HashSet<String>,
) -> Result<Form> {
    let id = string(&row["id"], 256)?;
    if !valid_id(&id) || !seen.insert(id.clone()) {
        return Err("invalid question identity".into());
    }
    let fields = row["fields"]
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 32)
        .ok_or("invalid question fields")?
        .clone();
    let metadata = &row["metadata"];
    let source = metadata
        .get("tool")
        .filter(|v| v.is_object())
        .or_else(|| metadata.get("source").filter(|v| v.is_object()))
        .unwrap_or(&Value::Null);
    let explicit = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| source.get(*key))
            .or_else(|| {
                keys.iter()
                    .filter(|key| **key != "id")
                    .find_map(|key| metadata.get(*key))
            })
            .unwrap_or(&Value::Null)
    };
    let tool = target(
        explicit(&["messageID", "messageId"]),
        explicit(&["id", "callID", "callId"]),
    )
    .or_else(|| tool_source(row));
    Ok(Form {
        id,
        title: string(&row["title"], 4096)?,
        fields,
        infer_websearch: metadata["kind"] == "websearch.provider",
        tool,
        owner,
    })
}

fn decode_workspace_form_rows(
    rows: &[Value],
    active_session: &str,
    include_other_sessions: bool,
    location: &Option<FormLocation>,
    seen: &mut std::collections::HashSet<String>,
    out: &mut Vec<Form>,
) {
    for row in rows {
        if out.len() >= 128 {
            break;
        }
        let Some(sid) = row["sessionID"].as_str() else {
            continue;
        };
        let owner = if sid == "global" {
            FormOwner::Global(location.clone())
        } else if include_other_sessions && sid != active_session && valid_id(sid) {
            FormOwner::OtherSession(sid.to_owned())
        } else {
            continue;
        };
        if let Ok(form) = decode_form_row(row, owner, seen) {
            out.push(form);
        }
    }
}

pub fn forms(value: &Value, session: &str) -> Result<Vec<Form>> {
    let mut out = vec![];
    let mut seen = std::collections::HashSet::new();
    for row in rows(value)? {
        if row["sessionID"] != session {
            return Err("foreign question".into());
        }
        out.push(decode_form_row(row, FormOwner::Session, &mut seen)?);
    }
    Ok(out)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    };

    fn test_backend(addr: std::net::SocketAddr, session: &str) -> Backend {
        let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        backend.workspace = "ws1".into();
        backend.session = session.into();
        backend.session_directory = Some("/repo".into());
        backend
    }

    struct StopGate {
        stopped: Mutex<bool>,
        changed: Condvar,
    }

    impl StopGate {
        fn new() -> Self {
            Self {
                stopped: Mutex::new(false),
                changed: Condvar::new(),
            }
        }
        fn wait(&self, timeout: Duration) {
            let guard = self.stopped.lock().unwrap();
            if !*guard {
                let _ = self.changed.wait_timeout_while(guard, timeout, |s| !*s);
            }
        }
        fn stop(&self) {
            *self.stopped.lock().unwrap() = true;
            self.changed.notify_all();
        }
    }

    fn read_http_request_line(stream: &mut TcpStream) -> Option<String> {
        let mut bytes = Vec::with_capacity(512);
        let mut chunk = [0u8; 512];
        while !bytes.windows(4).any(|w| w == b"\r\n\r\n") && bytes.len() < 16_384 {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => bytes.extend_from_slice(&chunk[..n]),
            }
        }
        if bytes.is_empty() {
            return None;
        }
        String::from_utf8_lossy(&bytes)
            .lines()
            .next()
            .map(str::to_owned)
    }

    struct TestServer {
        addr: std::net::SocketAddr,
        stop: Arc<AtomicBool>,
        gate: Arc<StopGate>,
        accept_thread: Option<std::thread::JoinHandle<()>>,
        workers: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
    }

    impl TestServer {
        fn spawn(handler: impl Fn(String, &StopGate) -> String + Send + Sync + 'static) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_accept = stop.clone();
            let gate = Arc::new(StopGate::new());
            let gate_accept = gate.clone();
            let handler = Arc::new(handler);
            let workers = Arc::new(Mutex::new(Vec::new()));
            let workers_accept = workers.clone();
            let accept_thread = std::thread::spawn(move || {
                while !stop_accept.load(Ordering::SeqCst) {
                    let Ok((mut stream, _)) = listener.accept() else {
                        break;
                    };
                    if stop_accept.load(Ordering::SeqCst) {
                        break;
                    }
                    let handler = handler.clone();
                    let gate = gate_accept.clone();
                    let worker = std::thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let Some(line) = read_http_request_line(&mut stream) else {
                            return;
                        };
                        let body = handler(line, &gate);
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                    });
                    workers_accept.lock().unwrap().push(worker);
                }
            });
            Self {
                addr,
                stop,
                gate,
                accept_thread: Some(accept_thread),
                workers,
            }
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            self.gate.stop();
            let _ = TcpStream::connect(self.addr);
            if let Some(handle) = self.accept_thread.take() {
                let _ = handle.join();
            }
            let workers = std::mem::take(&mut *self.workers.lock().unwrap());
            for worker in workers {
                let _ = worker.join();
            }
        }
    }

    #[test]
    fn session_inactive_at_enforces_shared_budget_across_active_and_session_reads() {
        let session_requested = Arc::new(AtomicBool::new(false));
        let session_requested_srv = session_requested.clone();
        let server = TestServer::spawn(move |line, gate| {
            if line.contains("/session/active?") {
                // Consume more than half of the 900 ms shared budget.
                gate.wait(Duration::from_millis(500));
                r#"{"data":{}}"#.into()
            } else if line.contains("/session/ses_idle HTTP") {
                session_requested_srv.store(true, Ordering::SeqCst);
                // Reply with a valid idle root session after 700 ms: longer than the remaining
                // ~400 ms shared budget, but shorter than a fresh 900 ms budget.
                gate.wait(Duration::from_millis(700));
                r#"{"data":{"id":"ses_idle","location":{"directory":"/repo"},"time":{"busy":1,"idle":2}}}"#.into()
            } else {
                r#"{"data":{}}"#.into()
            }
        });
        let backend = test_backend(server.addr, "ses_idle");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let inactive =
            rt.block_on(backend.session_inactive_at_within("/repo", Duration::from_millis(900)));
        assert!(
            session_requested.load(Ordering::SeqCst),
            "GET /session/{{id}} must be dispatched after GET /session/active"
        );
        assert!(
            !inactive,
            "session verification exceeding the remaining shared deadline must time out instead of receiving a fresh budget"
        );
    }

    #[test]
    fn model_action_enforces_shared_budget_across_session_and_catalog() {
        let model_requested = Arc::new(AtomicBool::new(false));
        let post_requested = Arc::new(AtomicBool::new(false));
        let current_model = Arc::new(Mutex::new("m0".to_owned()));
        let session_reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let model_requested_srv = model_requested.clone();
        let post_requested_srv = post_requested.clone();
        let current_model_srv = current_model.clone();
        let session_reads_srv = session_reads.clone();
        let server = TestServer::spawn(move |line, gate| {
            if line.starts_with("GET ") && line.contains("/session/ses_m_budget HTTP") {
                if session_reads_srv.fetch_add(1, Ordering::SeqCst) == 0 {
                    gate.wait(Duration::from_millis(500));
                }
                let model = current_model_srv.lock().unwrap().clone();
                format!(
                    r#"{{"data":{{"id":"ses_m_budget","location":{{"directory":"/repo"}},"model":{{"id":"{model}","providerID":"p1"}},"time":{{"busy":0,"idle":1}}}}}}"#
                )
            } else if line.starts_with("GET ") && line.contains("/api/model?") {
                model_requested_srv.store(true, Ordering::SeqCst);
                // Reply with a matching model after 700 ms: exceeds the remaining ~400 ms shared
                // deadline under a 900 ms budget, but succeeds under a fresh 900 ms or 2000 ms budget.
                gate.wait(Duration::from_millis(700));
                r#"{"data":[{"id":"m1","providerID":"p1","name":"Model 1","enabled":true,"cost":[{"input":0,"output":0}]}]}"#.into()
            } else if line.starts_with("POST ") && line.contains("/session/ses_m_budget/model HTTP")
            {
                post_requested_srv.store(true, Ordering::SeqCst);
                *current_model_srv.lock().unwrap() = "m1".into();
                r#"{"ok":true}"#.into()
            } else {
                r#"{"ok":true}"#.into()
            }
        });
        let backend = test_backend(server.addr, "ses_m_budget");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = rt.block_on(backend.action_model_within(
            &json!({"id":"m1","providerID":"p1"}),
            Duration::from_millis(900),
        ));
        assert!(
            model_requested.load(Ordering::SeqCst),
            "GET /api/model must be dispatched during Action::Model precondition check"
        );
        assert!(
            !post_requested.load(Ordering::SeqCst),
            "POST /model must never be dispatched when GET /api/model exceeds the shared deadline"
        );
        assert!(
            result.is_err(),
            "model catalog exceeding the remaining shared deadline must fail Action::Model"
        );

        // Positive control with the exact same server delays (500 ms + 700 ms = 1200 ms) under a
        // sufficient 2000 ms shared budget: proves POST + confirmation succeed when budget suffices.
        model_requested.store(false, Ordering::SeqCst);
        session_reads.store(0, Ordering::SeqCst);
        let (confirmed, _) = rt
            .block_on(backend.action_model_within(
                &json!({"id":"m1","providerID":"p1"}),
                Duration::from_millis(2000),
            ))
            .expect("Action::Model must succeed when the shared budget covers session + catalog");
        assert!(model_requested.load(Ordering::SeqCst));
        assert!(post_requested.load(Ordering::SeqCst));
        assert_eq!(*current_model.lock().unwrap(), "m1");
        assert_eq!(
            confirmed.current,
            Some(json!({"id":"m1","providerID":"p1"}))
        );
    }

    #[test]
    fn notification_session_enforces_shared_budget_across_session_and_pending_read() {
        let form_requested = Arc::new(AtomicBool::new(false));
        let form_requested_srv = form_requested.clone();
        let server = TestServer::spawn(move |line, gate| {
            if line.contains("/session/ses_notif/form") {
                form_requested_srv.store(true, Ordering::SeqCst);
                gate.wait(Duration::from_millis(700));
                r#"{"data":[{"id":"form_1","sessionID":"ses_notif","title":"Q","fields":[{"id":"q1","label":"Proceed?","type":"text"}]}]}"#
                    .into()
            } else if line.contains("/session/ses_notif HTTP") {
                gate.wait(Duration::from_millis(500));
                r#"{"data":{"id":"ses_notif","title":"Notify","location":{"directory":"/repo"}}}"#
                    .into()
            } else {
                r#"{"data":[]}"#.into()
            }
        });
        let backend = test_backend(server.addr, "ses_notif");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let timed_out = rt.block_on(
            backend.notification_session_within(Some((true, "form_1")), Duration::from_millis(900)),
        );
        assert!(form_requested.load(Ordering::SeqCst));
        assert!(
            timed_out.is_none(),
            "pending read exceeding remaining shared budget must fail notification_session"
        );
        let ok = rt.block_on(
            backend
                .notification_session_within(Some((true, "form_1")), Duration::from_millis(2000)),
        );
        assert_eq!(ok.as_deref(), Some("Notify"));
    }

    #[test]
    fn permissions_and_forms_snapshots_read_only_their_own_endpoint() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_srv = seen.clone();
        let server = TestServer::spawn(move |line, _| {
            seen_srv.lock().unwrap().push(line.clone());
            if line.contains("/session/ses_split/permission") {
                r#"{"data":[{"id":"perm_1","sessionID":"ses_split","action":"bash","resources":["git status"]}]}"#.into()
            } else if line.contains("/session/ses_split/form") {
                r#"{"data":[{"id":"form_1","sessionID":"ses_split","title":"Confirm","fields":[{"id":"q1","label":"Proceed?","type":"text"}]}]}"#.into()
            } else {
                r#"{"data":[]}"#.into()
            }
        });
        let backend = test_backend(server.addr, "ses_split");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let perms = rt.block_on(backend.permissions_snapshot()).unwrap();
        assert_eq!(perms.len(), 1);
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert!(seen.lock().unwrap()[0].contains("/session/ses_split/permission"));
        let forms = rt.block_on(backend.forms_snapshot()).unwrap();
        assert_eq!(forms.forms.len(), 1);
        let requests = seen.lock().unwrap().clone();
        assert!(
            requests
                .iter()
                .any(|line| line.contains("/session/ses_split/form")),
            "forms_snapshot must read session form endpoint: {requests:?}"
        );
        assert!(
            !requests
                .iter()
                .skip(1)
                .any(|line| line.contains("/permission") || line.contains("/model")),
            "forms_snapshot must not read unrelated permission or model endpoints: {requests:?}"
        );
    }

    #[test]
    fn model_action_checks_only_session_and_models_without_permission_or_form_reads() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_server = seen.clone();
        let current_model = Arc::new(Mutex::new("m0".to_owned()));
        let current_model_server = current_model.clone();
        let server = TestServer::spawn(move |line, _| {
            seen_server.lock().unwrap().push(line.clone());
            if line.starts_with("GET ") && line.contains("/api/model?") {
                r#"{"data":[{"id":"m1","providerID":"p1","name":"Model 1","enabled":true,"cost":[{"input":0,"output":0}]}]}"#.into()
            } else if line.starts_with("POST ") && line.contains("/session/ses_m/model") {
                *current_model_server.lock().unwrap() = "m1".into();
                r#"{"ok":true}"#.into()
            } else {
                let model = current_model_server.lock().unwrap().clone();
                format!(
                    r#"{{"data":{{"id":"ses_m","location":{{"directory":"/repo"}},"model":{{"id":"{model}","providerID":"p1"}},"time":{{"busy":0,"idle":1}}}}}}"#
                )
            }
        });
        let backend = test_backend(server.addr, "ses_m");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(backend.agent_action(&Action::Model(json!({"id":"m1","providerID":"p1"}))))
            .unwrap();
        drop(server);
        assert_eq!(*current_model.lock().unwrap(), "m1");
        let requests = seen.lock().unwrap().clone();
        assert_eq!(
            requests.len(),
            4,
            "exact 4-step Action::Model sequence: {requests:?}"
        );
        assert!(requests[0].starts_with("GET ") && requests[0].contains("/session/ses_m HTTP"));
        assert!(requests[1].starts_with("GET ") && requests[1].contains("/api/model?"));
        assert!(
            requests[2].starts_with("POST ") && requests[2].contains("/session/ses_m/model HTTP")
        );
        assert!(requests[3].starts_with("GET ") && requests[3].contains("/session/ses_m HTTP"));
        assert!(
            requests
                .iter()
                .all(|line| !line.contains("/permission") && !line.contains("/form")),
            "Action::Model must not read unrelated permission or form endpoints: {requests:?}"
        );
    }

    #[test]
    fn apply_agent_switches_and_confirms_session_agent() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let current_agent = std::sync::Arc::new(std::sync::Mutex::new(String::from("build")));
        let seen_ref = seen.clone();
        let agent_ref = current_agent.clone();
        let server = TestServer::spawn(move |line, _| {
            seen_ref.lock().unwrap().push(line.clone());
            if line.contains("/api/agent") {
                r#"{"location":{"directory":"/repo"},"data":[{"name":"build","mode":"primary","description":"Default coding agent"},{"name":"plan","mode":"primary","description":"Planning agent"},{"name":"explore","mode":"subagent","description":"Subagent only"}]}"#.to_string()
            } else if line.starts_with("POST ") && line.contains("/session/ses_a/agent ") {
                *agent_ref.lock().unwrap() = "plan".into();
                r#"{"ok":true}"#.to_string()
            } else {
                let agent = agent_ref.lock().unwrap().clone();
                format!(
                    r#"{{"data":{{"id":"ses_a","location":{{"directory":"/repo"}},"agent":"{agent}","model":{{"id":"m1","providerID":"p1"}},"time":{{"busy":0,"idle":1}}}}}}"#
                )
            }
        });
        let backend = test_backend(server.addr, "ses_a");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (snap, _) = rt.block_on(backend.apply_agent("plan")).unwrap();
        assert_eq!(snap.agent.as_deref(), Some("plan"));
        assert!(rt.block_on(backend.apply_agent("explore")).is_err());
        drop(server);
        assert_eq!(*current_agent.lock().unwrap(), "plan");
        let requests = seen.lock().unwrap().clone();
        assert!(requests[0].starts_with("GET ") && requests[0].contains("/session/ses_a HTTP"));
        assert!(requests[1].starts_with("GET ") && requests[1].contains("/api/agent?"));
        assert!(
            requests[2].starts_with("POST ") && requests[2].contains("/session/ses_a/agent HTTP")
        );
        assert!(requests[3].starts_with("GET ") && requests[3].contains("/session/ses_a HTTP"));
    }

    #[test]
    fn permissions_truncate_oversized_fields_at_utf8_boundaries_and_keep_siblings_usable() {
        // Place 3-byte ('漢') and 4-byte ('🚀') characters straddling the 4096-byte boundary.
        let long_action = format!("{}{}", "a".repeat(4094), "🚀tail");
        let long_resource = format!("{}{}", "b".repeat(4095), "漢tail");
        let long_message = format!("{}{}", "é".repeat(2047), "🚀extra");
        let many_resources: Vec<Value> = (0..80).map(|i| json!(format!("file_{i}.rs"))).collect();

        let payload = json!({
            "data": [
                42,
                {"id": "", "sessionID": "ses_1", "action": "bash", "resources": []},
                {"id": "../bad", "sessionID": "ses_1", "action": "bash", "resources": []},
                {"id": "perm_valid", "sessionID": "ses_1", "action": "bash", "resources": ["git status"], "message": "ok"},
                {"id": "perm_dup", "sessionID": "ses_1", "action": "read", "resources": ["a.txt"]},
                {"id": "perm_dup", "sessionID": "ses_1", "action": "bash", "resources": ["rm -rf /"]},
                {"id": "perm_action", "sessionID": "ses_1", "action": long_action, "resources": ["cmd"]},
                {"id": "perm_res_bytes", "sessionID": "ses_1", "action": "bash", "resources": [long_resource]},
                {"id": "perm_res_count", "sessionID": "ses_1", "action": "read", "resources": many_resources},
                {"id": "perm_msg", "sessionID": "ses_1", "action": "bash", "resources": ["ls"], "message": long_message},
                {"id": "perm_bad_fields", "sessionID": "ses_1", "action": 123, "resources": "not-array", "message": false},
                {"id": "perm_mixed_res", "sessionID": "ses_1", "action": "edit", "resources": ["a.rs", 99, "b.rs"]}
            ]
        });

        let parsed = permissions(&payload, "ses_1")
            .expect("oversized or malformed entries must not fail list");
        let ids: Vec<&str> = parsed.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "perm_valid",
                "perm_dup",
                "perm_action",
                "perm_res_bytes",
                "perm_res_count",
                "perm_msg",
                "perm_bad_fields",
                "perm_mixed_res",
            ]
        );

        assert!(parsed[0].supported);
        assert_eq!(parsed[0].action, "bash");
        assert_eq!(parsed[0].resources, vec!["git status"]);
        assert_eq!(parsed[0].message, "ok");

        // Duplicate permission ID must demote the kept entry so approvals are refused while reject works.
        assert!(!parsed[1].supported);

        // 4094 'a' + '🚀' (4 bytes) -> must cut cleanly at 4094 bytes without splitting '🚀'.
        assert!(!parsed[2].supported);
        assert_eq!(parsed[2].action.len(), 4094);
        assert!(parsed[2].action.chars().all(|c| c == 'a'));

        // 4095 'b' + '漢' (3 bytes) -> must cut cleanly at 4095 bytes without splitting '漢'.
        assert!(!parsed[3].supported);
        assert_eq!(parsed[3].resources.len(), 1);
        assert_eq!(parsed[3].resources[0].len(), 4095);

        // > 64 resources -> capped at 64, marked unsupported for approval.
        assert!(!parsed[4].supported);
        assert_eq!(parsed[4].resources.len(), 64);
        assert_eq!(parsed[4].resources[0], "file_0.rs");
        assert_eq!(parsed[4].resources[63], "file_63.rs");

        // 2047 * 2 = 4094 bytes of 'é' + '🚀' (4 bytes) -> cut at 4094 bytes.
        assert!(!parsed[5].supported);
        assert_eq!(parsed[5].message.len(), 4094);
        assert!(parsed[5].message.chars().all(|c| c == 'é'));

        // Malformed action/resources/message fields on an owned id stay bounded so user can reject.
        assert!(!parsed[6].supported);
        assert!(parsed[6].action.is_empty());
        assert!(parsed[6].resources.is_empty());
        assert!(parsed[6].message.is_empty());

        // Non-string resource elements are skipped and mark permission unsupported for approval.
        assert!(!parsed[7].supported);
        assert_eq!(parsed[7].resources, vec!["a.rs", "b.rs"]);

        // Foreign, missing, null, or numeric sessionID must fail closed, even past index 128.
        for bad_session in [
            json!({"id":"p_other","sessionID":"other","action":"bash","resources":[]}),
            json!({"id":"p_missing","action":"bash","resources":[]}),
            json!({"id":"p_null","sessionID":null,"action":"bash","resources":[]}),
            json!({"id":"p_num","sessionID":123,"action":"bash","resources":[]}),
        ] {
            assert!(permissions(&json!({"data":[bad_session]}), "ses_1").is_err());
        }
        let mut over_128: Vec<Value> = (0..140)
            .map(|i| json!({"id": format!("p_{i}"), "sessionID": "ses_1", "action": "read", "resources": []}))
            .collect();
        over_128.push(json!({"id": "p_foreign_tail", "sessionID": "other", "action": "bash", "resources": []}));
        assert!(permissions(&json!({"data": over_128}), "ses_1").is_err());

        // > 128 malformed entries before a valid entry must not hide the valid entry.
        let mut malformed_prefix: Vec<Value> = (0..135)
            .map(|_| json!({"id": "../bad", "sessionID": "ses_1", "action": "bash", "resources": []}))
            .collect();
        malformed_prefix.push(json!({"id": "p_after_malformed", "sessionID": "ses_1", "action": "read", "resources": ["ok.rs"]}));
        let recovered = permissions(&json!({"data": malformed_prefix}), "ses_1").unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].id, "p_after_malformed");
        assert!(recovered[0].supported);
    }

    #[test]
    fn permission_metadata_keeps_the_exact_patch_and_prefers_file_path() {
        let patch = " @@ -1 +1 @@\r\n-old\r\n+🦀\r\n";
        let parse = |metadata| {
            permissions(
                &json!({"data": [{
                    "id": "p_edit", "sessionID": "ses_1", "action": "edit",
                    "resources": ["example.rs"], "metadata": metadata
                }]}),
                "ses_1",
            )
            .unwrap()
            .remove(0)
        };
        for (file_path, expected) in [(json!("a/b.rs"), "a/b.rs"), (json!(false), "b/c.rs")] {
            let request = parse(json!({"diff": patch, "filePath": file_path, "path": "b/c.rs"}));
            assert_eq!(
                request.diff,
                Some(PermissionDiff::Source {
                    text: patch.into(),
                    path: Some(expected.into())
                })
            );
            assert!(request.supported);
        }
        for diff in [json!({"patch": patch}), json!(" \t\r\n\u{feff}")] {
            let request = parse(json!({"diff": diff}));
            assert_eq!(request.diff, None);
            assert!(request.supported);
        }
    }

    #[test]
    fn permission_queue_retains_small_patches_after_the_large_patch_budget() {
        let short = "変".repeat(PermissionDiff::PAGE_UNITS);
        let long_path = format!("{}/same.rs", "d".repeat(5000));
        let row = |id, patch, path| {
            json!({
                "id": id, "sessionID": "ses_limit", "action": "edit",
                "resources": ["same.rs"], "metadata": {"diff": patch, "filePath": path}
            })
        };
        let rows = json!({"data": [
            row("p_large", "x".repeat(32 * 1024 * 1024), ""),
            row("p_unavailable", "y".repeat(31_000), ""),
            row("p_short", short.clone(), long_path.as_str())
        ]});
        let requests = permissions(&rows, "ses_limit").unwrap();
        assert_eq!(requests[1].diff, Some(PermissionDiff::Deferred));
        assert!(requests[1].supported);
        assert!(requests[2].supported);
        assert_eq!(
            requests[2].diff,
            Some(PermissionDiff::Source {
                text: short.into(),
                path: Some(long_path.as_str().into()),
            }),
        );
        let p = PermissionDiffPath::from(long_path.as_str());
        assert_eq!(p.label, "same.rs");
        assert_ne!(p, PermissionDiffPath::from("other/same.rs"));
    }

    #[test]
    fn approving_revalidates_the_patch_before_post_but_rejecting_does_not_require_a_match() {
        let posts = Arc::new(Mutex::new(Vec::new()));
        let captured = posts.clone();
        let source = json!({"data": [{
            "id": "p_edit", "sessionID": "ses_1", "action": "edit",
            "resources": ["a.rs"], "metadata": {"diff": "-old\n+new\n", "path": "a.rs"}
        }]})
        .to_string();
        let server = TestServer::spawn(move |line, _| {
            if line.starts_with("POST ") {
                captured.lock().unwrap().push(line);
                r#"{"ok":true}"#.into()
            } else {
                source.clone()
            }
        });
        let backend = test_backend(server.addr, "ses_1");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let reply = |decision: &str, diff| {
            rt.block_on(backend.agent_action(&Action::Permission(
                "p_edit".into(),
                decision.into(),
                String::new(),
                diff,
                None,
            )))
        };
        let changed = Some(PermissionDiff::Source {
            text: "-old\n+other\n".into(),
            path: Some("a.rs".into()),
        });
        assert!(reply("once", None).is_err());
        assert!(reply("always", changed.clone()).is_err());
        assert!(posts.lock().unwrap().is_empty());
        reply("reject", changed).unwrap();
        let current = rt
            .block_on(backend.permissions_snapshot())
            .unwrap()
            .remove(0);
        reply("once", current.diff).unwrap();
        assert_eq!(posts.lock().unwrap().len(), 2);
    }

    #[test]
    fn deferred_patches_load_by_request_and_denial_uses_the_compact_queue() {
        let paths = Arc::new(Mutex::new(Vec::new()));
        let captured = paths.clone();
        let patch = "-old\n+new\n".repeat(3_100);
        let summary = json!({"data": [
            {"id":"p_large","sessionID":"s","action":"edit","resources":["large.rs"],
             "metadata":{"codenomadPatchDeferred":true}},
            {"id":"p_next","sessionID":"s","action":"edit","resources":["next.rs"],
             "metadata":{"codenomadPatchDeferred":true}},
        ]})
        .to_string();
        let detail = json!({"data": {
            "id":"p_next","sessionID":"s","action":"edit","resources":["next.rs"],
            "metadata":{"diff":patch}
        }})
        .to_string();
        let server = TestServer::spawn(move |line, _| {
            captured.lock().unwrap().push(line.clone());
            if line.starts_with("POST ") {
                r#"{"ok":true}"#.into()
            } else if line.contains("/permission/p_next ") {
                detail.clone()
            } else {
                summary.clone()
            }
        });
        let backend = test_backend(server.addr, "s");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let rows = rt.block_on(backend.permissions_snapshot()).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|row| row.diff == Some(PermissionDiff::Deferred))
        );
        rt.block_on(backend.agent_action(&Action::Permission(
            "p_large".into(),
            "reject".into(),
            String::new(),
            None,
            None,
        )))
        .unwrap();
        assert!(
            !paths
                .lock()
                .unwrap()
                .iter()
                .any(|line| line.contains("/permission/p_large "))
        );
        let exact = rt.block_on(backend.permission_detail("p_next")).unwrap();
        assert_eq!(
            exact.diff,
            Some(PermissionDiff::Source {
                text: patch.into(),
                path: None
            })
        );
        rt.block_on(backend.agent_action(&Action::Permission(
            "p_next".into(),
            "once".into(),
            String::new(),
            exact.diff,
            None,
        )))
        .unwrap();
    }

    #[test]
    fn large_permission_response_above_16mib_streams_and_remains_rejectable() {
        let posts = Arc::new(Mutex::new(Vec::<String>::new()));
        let posts_srv = posts.clone();
        let big_diff = "d".repeat(18 * 1024 * 1024);
        let list_body = json!({
            "data": [
                {
                    "id": "perm_huge_meta",
                    "sessionID": "ses_big",
                    "action": "edit",
                    "resources": ["src/large.rs"],
                    "source": {"type": "tool", "messageID": "msg_1", "id": "call_1"},
                    "metadata": {"diff": big_diff, "partID": "prt_meta"}
                },
                {
                    "id": "perm_sibling",
                    "sessionID": "ses_big",
                    "action": "bash",
                    "resources": ["git status"]
                }
            ]
        })
        .to_string();
        assert!(list_body.len() > 16 * 1024 * 1024);
        let server = TestServer::spawn(move |line, _| {
            if line.starts_with("POST ") {
                posts_srv.lock().unwrap().push(line.clone());
                r#"{"ok":true}"#.into()
            } else {
                list_body.clone()
            }
        });
        let backend = test_backend(server.addr, "ses_big");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let snapshot = rt
            .block_on(backend.permissions_snapshot())
            .expect("> 16 MiB permission payload must stream without bricking the dock");
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot[0].id, "perm_huge_meta");
        assert!(snapshot[0].supported);
        assert_eq!(
            snapshot[0].tool,
            Some(ToolSource {
                message: "msg_1".into(),
                call: "prt_meta".into(),
            })
        );
        assert_eq!(snapshot[1].id, "perm_sibling");
        rt.block_on(backend.agent_action(&Action::Permission(
            "perm_huge_meta".into(),
            "reject".into(),
            "too large".into(),
            None,
            None,
        )))
        .expect("reject must succeed on > 16 MiB permission response");
        assert_eq!(posts.lock().unwrap().len(), 1);
    }

    #[test]
    fn permission_stream_enforces_hard_cap_and_128_entry_limit() {
        // > 128 valid permissions keep the first 128, while still scanning past 128 for duplicates.
        let mut many: Vec<Value> = (0..135)
            .map(|i| {
                json!({
                    "id": format!("perm_{i}"),
                    "sessionID": "ses_cap",
                    "action": "read",
                    "resources": [format!("f_{i}.rs")]
                })
            })
            .collect();
        many.push(json!({
            "id": "perm_3",
            "sessionID": "ses_cap",
            "action": "bash",
            "resources": ["rm -rf /"]
        }));
        let parsed = permissions(&json!({"data": many}), "ses_cap").unwrap();
        assert_eq!(parsed.len(), 128);
        assert!(parsed[0].supported);
        assert!(
            !parsed[3].supported,
            "duplicate id past 128 must still demote kept permission"
        );

        // Hard stream cap rejects cleanly without hanging; mid-stream foreign sessionID fails closed.
        let oversized = json!({
            "data": [{
                "id": "perm_1",
                "sessionID": "ses_cap",
                "action": "edit",
                "resources": ["a.rs"],
                "metadata": {"diff": "x".repeat(4096)}
            }]
        })
        .to_string();
        let foreign_stream = json!({
            "data": [
                {
                    "id": "perm_1",
                    "sessionID": "ses_cap",
                    "action": "edit",
                    "resources": ["a.rs"],
                    "metadata": {"diff": "x".repeat(2048)}
                },
                {
                    "id": "perm_2",
                    "sessionID": "ses_other",
                    "action": "edit",
                    "resources": ["b.rs"]
                }
            ]
        })
        .to_string();
        let server = TestServer::spawn(move |line, _| {
            if line.contains("/foreign") {
                foreign_stream.clone()
            } else {
                oversized.clone()
            }
        });
        let backend = test_backend(server.addr, "ses_cap");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        let cap_err = rt.block_on(async {
            let resp = backend
                .client
                .get(format!("http://{}/cap", server.addr))
                .send()
                .await
                .unwrap();
            crate::agent_permissions::read_permissions_with_limits(resp, "ses_cap", 256, 1024).await
        });
        assert!(
            cap_err
                .err()
                .expect("stream cap should reject")
                .to_string()
                .contains("oversized")
        );

        let foreign_err = rt.block_on(async {
            let resp = backend
                .client
                .get(format!("http://{}/foreign", server.addr))
                .send()
                .await
                .unwrap();
            crate::agent_permissions::read_permissions_with_limits(resp, "ses_cap", 256, 65_536)
                .await
        });
        assert!(
            foreign_err
                .err()
                .expect("foreign sessionID mid-stream should reject")
                .to_string()
                .contains("foreign permission")
        );
    }

    #[test]
    fn bounded_permission_allows_reject_and_never_blocks_valid_sibling_replies() {
        let posts = Arc::new(Mutex::new(Vec::<String>::new()));
        let posts_srv = posts.clone();
        let oversized = format!("{}{}", "x".repeat(4095), "🚀");
        let list_body = json!({
            "data": [
                {"id": "perm_valid", "sessionID": "ses_p", "action": "bash", "resources": ["git status"]},
                {"id": "perm_over", "sessionID": "ses_p", "action": "bash", "resources": [oversized]},
                {"id": "bad/../id", "sessionID": "ses_p", "action": "bash", "resources": []}
            ]
        })
        .to_string();
        let server = TestServer::spawn(move |line, _| {
            if line.starts_with("POST ") {
                posts_srv.lock().unwrap().push(line.clone());
                r#"{"ok":true}"#.into()
            } else {
                list_body.clone()
            }
        });
        let backend = test_backend(server.addr, "ses_p");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        // Approving a bounded/truncated permission must fail without posting.
        assert!(
            rt.block_on(backend.agent_action(&Action::Permission(
                "perm_over".into(),
                "once".into(),
                String::new(),
                None,
                None,
            )))
            .is_err()
        );
        assert!(
            rt.block_on(backend.agent_action(&Action::Permission(
                "perm_over".into(),
                "always".into(),
                String::new(),
                None,
                None,
            )))
            .is_err()
        );
        assert!(posts.lock().unwrap().is_empty());

        // Rejecting the bounded permission must succeed.
        rt.block_on(backend.agent_action(&Action::Permission(
            "perm_over".into(),
            "reject".into(),
            "too large".into(),
            None,
            None,
        )))
        .expect("reject on bounded permission must succeed");

        // Approving a valid sibling in the same list must also succeed.
        rt.block_on(backend.agent_action(&Action::Permission(
            "perm_valid".into(),
            "once".into(),
            String::new(),
            None,
            None,
        )))
        .expect("valid sibling permission must remain actionable");

        let sent = posts.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert!(sent[0].contains("/session/ses_p/permission/perm_over/reply"));
        assert!(sent[1].contains("/session/ses_p/permission/perm_valid/reply"));
    }

    #[test]
    fn interrupt_posts_resume_true() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = Arc::new(Mutex::new((String::new(), String::new())));
        let captured_srv = captured.clone();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..pos]).into_owned();
                    let content_len = head
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if raw.len() >= pos + 4 + content_len {
                        let first = head.lines().next().unwrap_or("").to_owned();
                        let body = String::from_utf8_lossy(&raw[pos + 4..pos + 4 + content_len])
                            .into_owned();
                        *captured_srv.lock().unwrap() = (first, body);
                        break;
                    }
                }
            }
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
            );
        });
        let backend = test_backend(addr, "ses_stop");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(backend.interrupt())
            .expect("interrupt must succeed");
        let _ = handle.join();
        let (request_line, body) = captured.lock().unwrap().clone();
        assert!(
            request_line
                .starts_with("POST /workspaces/ws1/instance/api/session/ses_stop/interrupt "),
            "unexpected request line: {request_line}"
        );
        let parsed: Value = serde_json::from_str(&body).expect("valid JSON body");
        assert_eq!(parsed, json!({"resume": true}));
    }

    #[test]
    fn form_reply_streams_at_most_16kib_on_400_and_treats_503_as_transient_failure() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let handle = std::thread::spawn(move || {
            let fields_json = r#"[{"key":"code","type":"string","required":true}]"#;
            let form_body = format!(
                r#"{{"data":[{{"id":"f1","sessionID":"ses_f","title":"Q","fields":{fields_json}}}]}}"#
            );
            let mut reply_count = 0usize;
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let first_line = head.lines().next().unwrap_or("");
                if first_line.starts_with("GET ") && first_line.contains("/form HTTP") {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        form_body.len(),
                        form_body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                } else if first_line.starts_with("POST ") && first_line.contains("/form/f1/reply") {
                    reply_count += 1;
                    if reply_count == 1 {
                        // Stream 20 KiB then hold the connection open for 5s before closing:
                        // client must stop at 16 KiB without waiting for EOF.
                        let _ = stream.write_all(
                            b"HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                        );
                        let chunk = "x".repeat(20_000);
                        let header = format!("{:x}\r\n", chunk.len());
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(chunk.as_bytes());
                        let _ = stream.write_all(b"\r\n");
                        let _ = stream.flush();
                        std::thread::sleep(Duration::from_secs(3));
                    } else {
                        let msg = "service unavailable";
                        let resp = format!(
                            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            msg.len(),
                            msg
                        );
                        let _ = stream.write_all(resp.as_bytes());
                    }
                }
            }
        });
        let backend = test_backend(addr, "ses_f");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let action = Action::Answer(
            "f1".into(),
            json!({"code": "abc"}),
            vec![json!({"key":"code","type":"string","required":true})],
            FormOwner::Session,
        );
        let t0 = std::time::Instant::now();
        let outcome_400 = rt.block_on(backend.agent_form_action(&action));
        assert!(
            t0.elapsed() < Duration::from_secs(2),
            "400 rejection must stop reading after 16 KiB without waiting for slow EOF"
        );
        match outcome_400 {
            FormReplyOutcome::ValidationRejected(Some(body)) => {
                assert_eq!(body.len(), 16_384);
            }
            other => panic!("expected capped ValidationRejected, got {other:?}"),
        }
        let outcome_503 = rt.block_on(backend.agent_form_action(&action));
        assert_eq!(
            outcome_503,
            FormReplyOutcome::Failed,
            "HTTP 503 must classify as transient Failed, not ValidationRejected"
        );
        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        let _ = handle.join();
    }

    #[test]
    fn global_forms_discovered_and_routed_with_native_location_headers() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let recorded = Arc::new(Mutex::new(
            Vec::<(String, Option<String>, Option<String>)>::new(),
        ));
        let recorded_srv = recorded.clone();
        let mode = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mode_srv = mode.clone();
        let handle = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let first_line = head.lines().next().unwrap_or("").to_string();
                let header = |name: &str| {
                    head.lines().find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case(name).then(|| v.trim().to_string())
                    })
                };
                let dir_hdr = header("x-opencode-directory");
                let loc_hdr = header("x-codenomad-location");
                recorded_srv
                    .lock()
                    .unwrap()
                    .push((first_line.clone(), dir_hdr, loc_hdr));
                let cur_mode = mode_srv.load(Ordering::SeqCst);
                let (status_line, body) = if first_line.starts_with("GET ")
                    && first_line.contains("/session/ses_g/form")
                {
                    (
                        "200 OK",
                        r#"{"data":[{"id":"f_sess","sessionID":"ses_g","title":"Session Q","fields":[{"key":"ok","type":"boolean"}]}]}"#.to_string(),
                    )
                } else if first_line.starts_with("GET ")
                    && first_line.contains("/api/workspaces/ws1/worktrees")
                {
                    match cur_mode {
                        0 => (
                            "200 OK",
                            r#"{"worktrees":[{"directory":"/工作/100% ready"}]}"#.to_string(),
                        ),
                        1 => (
                            "200 OK",
                            r#"{"worktrees":[{"directory":"/worktree"}]}"#.to_string(),
                        ),
                        2 => (
                            "200 OK",
                            r#"{"worktrees":[{"directory":"/工作/100% ready"}]}"#.to_string(),
                        ),
                        _ => (
                            "500 Internal Server Error",
                            r#"{"error":"worktrees down"}"#.to_string(),
                        ),
                    }
                } else if first_line.starts_with("GET ")
                    && first_line.contains("/api/workspaces/ws1/pending-requests")
                {
                    match cur_mode {
                        0 => (
                            "200 OK",
                            r#"{"supported":true,"directories":[{"directory":"/工作/100% ready","status":"ok","locations":[{"location":{"directory":"/工作/100% ready","workspaceID":"ws-legacy"},"permissions":[],"forms":[{"id":"f_global_legacy","sessionID":"global","title":"MCP Auth","fields":[{"key":"auth","type":"external","url":"https://example.com/auth"}]},{"id":"f_other","sessionID":"ses_other","title":"Other","fields":[{"key":"x","type":"string"}]}]}]}]}"#.to_string(),
                        ),
                        1 => ("200 OK", r#"{"supported":false}"#.to_string()),
                        _ => (
                            "200 OK",
                            r#"{"supported":true,"directories":[{"directory":"/工作/100% ready","status":"error","reason":"changed"}]}"#.to_string(),
                        ),
                    }
                } else if first_line.starts_with("GET ")
                    && first_line.contains("/instance/api/form")
                {
                    if cur_mode == 0 {
                        (
                            "200 OK",
                            r#"{"location":{"directory":"/工作/100% ready","workspaceID":"ws-legacy"},"data":[{"id":"f_global_legacy","sessionID":"global","title":"MCP Auth","fields":[{"key":"auth","type":"external","url":"https://example.com/auth"}]}]}"#.to_string(),
                        )
                    } else if cur_mode == 1 {
                        (
                            "200 OK",
                            r#"{"location":{"directory":"/worktree"},"data":[{"id":"f_global_plain","sessionID":"global","title":"MCP Plain","fields":[{"key":"auth","type":"external","url":"https://example.com/plain"}]},{"id":"f_foreign","sessionID":"ses_other","title":"Foreign","fields":[{"key":"x","type":"string"}]}]}"#.to_string(),
                        )
                    } else {
                        ("503 Service Unavailable", r#"{"error":"busy"}"#.to_string())
                    }
                } else {
                    ("200 OK", r#"{"ok":true}"#.to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        let backend = test_backend(addr, "ses_g");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        // Mode 0: pending-requests discovers global form + other-session form.
        let discovered_snap = rt.block_on(backend.forms_snapshot()).unwrap();
        assert!(discovered_snap.global_complete);
        let discovered = discovered_snap.forms;
        assert_eq!(
            discovered.len(),
            3,
            "must include session form + global form + other-session form"
        );
        assert_eq!(discovered[0].id, "f_sess");
        assert_eq!(discovered[0].owner, FormOwner::Session);
        assert_eq!(discovered[1].id, "f_global_legacy");
        let expected_legacy_loc = FormLocation {
            directory: "/工作/100% ready".into(),
            workspace_id: Some("ws-legacy".into()),
        };
        assert_eq!(
            discovered[1].owner,
            FormOwner::Global(Some(expected_legacy_loc.clone()))
        );
        assert_eq!(discovered[2].id, "f_other");
        assert_eq!(
            discovered[2].owner,
            FormOwner::OtherSession("ses_other".into())
        );
        recorded.lock().unwrap().clear();

        let reply_outcome = rt.block_on(backend.agent_form_action(&Action::Answer(
            "f_global_legacy".into(),
            json!({"auth": true}),
            discovered[1].fields.clone(),
            discovered[1].owner.clone(),
        )));
        assert_eq!(reply_outcome, FormReplyOutcome::Ok);
        rt.block_on(backend.agent_action(&Action::Cancel(
            "f_global_legacy".into(),
            discovered[1].owner.clone(),
        )))
        .unwrap();

        let calls = recorded.lock().unwrap().clone();
        let reply_call = calls
            .iter()
            .find(|(line, _, _)| {
                line.starts_with("POST ")
                    && line.contains("/session/global/form/f_global_legacy/reply")
            })
            .expect("global form reply must target /session/global/form/{id}/reply");
        assert_eq!(
            reply_call.1.as_deref(),
            Some("%2F%E5%B7%A5%E4%BD%9C%2F100%25%20ready")
        );
        assert!(
            reply_call
                .2
                .as_deref()
                .is_some_and(|v| v.contains("ws-legacy")),
            "legacy global form reply must carry x-codenomad-location: {:?}",
            reply_call.2
        );
        let cancel_call = calls
            .iter()
            .find(|(line, _, _)| {
                line.starts_with("DELETE ") && line.contains("/session/global/form/f_global_legacy")
            })
            .expect("global form cancel must target /session/global/form/{id}");
        assert_eq!(
            cancel_call.1.as_deref(),
            Some("%2F%E5%B7%A5%E4%BD%9C%2F100%25%20ready")
        );
        assert!(cancel_call.2.is_some());

        // Mode 1: fallback to GET /api/form when pending-requests is unsupported; no workspaceID
        // means x-opencode-directory only (no x-codenomad-location).
        mode.store(1, Ordering::SeqCst);
        let discovered_fallback_snap = rt.block_on(backend.forms_snapshot()).unwrap();
        assert!(discovered_fallback_snap.global_complete);
        let discovered_fallback = discovered_fallback_snap.forms;
        assert_eq!(discovered_fallback.len(), 3);
        assert_eq!(discovered_fallback[1].id, "f_global_plain");
        assert_eq!(
            discovered_fallback[1].owner,
            FormOwner::Global(Some(FormLocation {
                directory: "/worktree".into(),
                workspace_id: None,
            }))
        );
        assert_eq!(discovered_fallback[2].id, "f_foreign");
        assert_eq!(
            discovered_fallback[2].owner,
            FormOwner::OtherSession("ses_other".into())
        );
        recorded.lock().unwrap().clear();
        let plain_outcome = rt.block_on(backend.agent_form_action(&Action::Answer(
            "f_global_plain".into(),
            json!({"auth": true}),
            discovered_fallback[1].fields.clone(),
            discovered_fallback[1].owner.clone(),
        )));
        assert_eq!(plain_outcome, FormReplyOutcome::Ok);
        let plain_calls = recorded.lock().unwrap().clone();
        let plain_reply = plain_calls
            .iter()
            .find(|(line, _, _)| {
                line.starts_with("POST ")
                    && line.contains("/session/global/form/f_global_plain/reply")
            })
            .expect("plain global form reply must target /session/global/form/{id}/reply");
        assert_eq!(plain_reply.1.as_deref(), Some("%2Fworktree"));
        assert_eq!(plain_reply.2, None);

        // Mode 2: pending-requests status:"error" marks scan incomplete and retains prior external forms.
        mode.store(2, Ordering::SeqCst);
        let partial_snap = rt.block_on(backend.forms_snapshot()).unwrap();
        assert!(!partial_snap.global_complete);
        assert!(partial_snap.scanned_global_directories.is_empty());
        let merged = partial_snap.merge_prior(&discovered, None);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[1].id, "f_global_legacy");
        assert_eq!(merged[2].id, "f_other");

        // Mode 3: worktrees 500 + unscoped /api/form 503 marks scan incomplete and retains prior external forms.
        mode.store(3, Ordering::SeqCst);
        let failed_wt_snap = rt.block_on(backend.forms_snapshot()).unwrap();
        assert!(!failed_wt_snap.global_complete);
        assert!(failed_wt_snap.scanned_global_directories.is_empty());
        let merged_wt = failed_wt_snap.merge_prior(&discovered, None);
        assert_eq!(merged_wt.len(), 3);
        assert_eq!(merged_wt[1].id, "f_global_legacy");
        assert_eq!(merged_wt[2].id, "f_other");

        // Session-owned form sends neither location header.
        recorded.lock().unwrap().clear();
        let sess_outcome = rt.block_on(backend.agent_form_action(&Action::Answer(
            "f_sess".into(),
            json!({"ok": true}),
            discovered_fallback[0].fields.clone(),
            FormOwner::Session,
        )));
        assert_eq!(sess_outcome, FormReplyOutcome::Ok);
        let sess_calls = recorded.lock().unwrap().clone();
        let sess_reply = sess_calls
            .iter()
            .find(|(line, _, _)| {
                line.starts_with("POST ") && line.contains("/session/ses_g/form/f_sess/reply")
            })
            .expect("session form reply must target /session/{id}/form/{id}/reply");
        assert_eq!(sess_reply.1, None);
        assert_eq!(sess_reply.2, None);

        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        let _ = handle.join();
    }

    #[test]
    fn models_decode_limits_and_available_budget() {
        let payload = json!({
            "data": [
                {
                    "id": "claude-sonnet-4-5",
                    "providerID": "anthropic",
                    "name": "Claude Sonnet 4.5",
                    "enabled": true,
                    "cost": [{"input": 3.0, "output": 15.0}],
                    "limit": {"input": 168_000, "context": 200_000, "output": 32_000},
                    "variants": [
                        {"id": "high"},
                        {"id": "extended", "limit": {"context": 1_000_000, "output": 64_000}}
                    ]
                },
                {
                    "id": "gpt-5",
                    "providerID": "openai",
                    "name": "GPT-5",
                    "enabled": true,
                    "cost": [{"input": 0.0, "output": 0.0}],
                    "limit": {"input": 0, "context": 128_000.0}
                },
                {
                    "id": "no-limit",
                    "providerID": "local",
                    "name": "Local",
                    "enabled": true,
                    "cost": [{"input": 0.0, "output": 0.0}]
                },
                {
                    "id": "malformed-limit",
                    "providerID": "local",
                    "name": "Malformed",
                    "enabled": true,
                    "cost": [{"input": 0.0, "output": 0.0}],
                    "limit": {"input": -1, "context": "bad", "output": 8192}
                }
            ]
        });

        let decoded = models(&payload).unwrap();
        assert_eq!(decoded.len(), 6);

        let base = &decoded[0];
        assert_eq!(
            base.limit,
            Some(ModelLimit {
                input: Some(168_000),
                context: Some(200_000),
                output: Some(32_000),
            })
        );
        assert_eq!(base.limit.unwrap().available(), Some(168_000));

        // Variant without its own limit inherits the parent model's limit.
        assert_eq!(decoded[1].limit, base.limit);
        // Variant with an explicit limit overrides the parent model's limit.
        assert_eq!(
            decoded[2].limit,
            Some(ModelLimit {
                input: None,
                context: Some(1_000_000),
                output: Some(64_000),
            })
        );
        assert_eq!(decoded[2].limit.unwrap().available(), Some(1_000_000));

        // Non-positive input falls back to positive context (including exact integer f64).
        assert_eq!(
            decoded[3].limit,
            Some(ModelLimit {
                input: Some(0),
                context: Some(128_000),
                output: None,
            })
        );
        assert_eq!(decoded[3].limit.unwrap().available(), Some(128_000));

        // Missing limit stays None.
        assert_eq!(decoded[4].limit, None);

        // Invalid fields are ignored without failing catalog decoding.
        assert_eq!(
            decoded[5].limit,
            Some(ModelLimit {
                input: None,
                context: None,
                output: Some(8192),
            })
        );
        assert_eq!(decoded[5].limit.unwrap().available(), None);

        // Direct serde deserialization honors #[serde(default)].
        let partial: ModelLimit = serde_json::from_value(json!({"context": 64_000})).unwrap();
        assert_eq!(
            partial,
            ModelLimit {
                input: None,
                context: Some(64_000),
                output: None,
            }
        );
        assert_eq!(partial.available(), Some(64_000));
    }

    #[test]
    fn parse_array_any_keeps_multi_session_permissions_and_rejects_global_or_empty() {
        let raw = json!([
            {"id": "p-a", "sessionID": "ses-a", "action": "bash", "resources": ["echo hi"]},
            {"id": "p-b", "sessionID": "ses-b", "action": "edit", "resources": ["README.md"]},
            {"id": "p-global", "sessionID": "global", "action": "edit", "resources": ["x"]},
            {"id": "p-empty", "sessionID": "", "action": "edit", "resources": ["y"]}
        ]);
        let any = crate::agent_permissions::parse_array_any(&raw).unwrap();
        assert_eq!(any.len(), 2);
        assert_eq!(any[0].id, "p-a");
        assert_eq!(any[0].session_id, "ses-a");
        assert!(any[0].supported);
        assert_eq!(any[1].id, "p-b");
        assert_eq!(any[1].session_id, "ses-b");
        assert!(any[1].supported);

        let strict = permissions(
            &json!({"data": [
                {"id": "p-a", "sessionID": "ses-a", "action": "bash", "resources": ["echo hi"]},
                {"id": "p-b", "sessionID": "ses-b", "action": "edit", "resources": ["README.md"]}
            ]}),
            "ses-a",
        );
        assert!(
            strict.is_err(),
            "strict per-session decode must reject foreign session permissions"
        );
    }

    #[test]
    fn pending_requests_collects_external_permissions_and_routes_target_session_reply() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let recorded_srv = recorded.clone();
        let handle = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let first_line = head.lines().next().unwrap_or("").to_string();
                recorded_srv.lock().unwrap().push(first_line.clone());
                let (status_line, body) = if first_line.starts_with("GET ")
                    && first_line.contains("/session/ses_active/form")
                {
                    ("200 OK", r#"{"data":[]}"#.to_string())
                } else if first_line.starts_with("GET ")
                    && first_line.contains("/session/ses_other/form")
                {
                    (
                        "200 OK",
                        r#"{"data":[{"id":"form_other","sessionID":"ses_other","title":"Other question","fields":[{"key":"ok","type":"boolean"}]}]}"#.to_string(),
                    )
                } else if first_line.starts_with("GET ")
                    && first_line.contains("/api/workspaces/ws1/worktrees")
                {
                    (
                        "200 OK",
                        r#"{"worktrees":[{"directory":"/repo"}]}"#.to_string(),
                    )
                } else if first_line.starts_with("GET ")
                    && first_line.contains("/api/workspaces/ws1/pending-requests")
                {
                    (
                        "200 OK",
                        r#"{"supported":true,"directories":[{"directory":"/repo","status":"ok","locations":[{"location":{"directory":"/repo"},"permissions":[{"id":"perm_active","sessionID":"ses_active","action":"read","resources":["a.rs"]},{"id":"perm_other","sessionID":"ses_other","action":"bash","resources":["cargo test"]}],"forms":[{"id":"form_other","sessionID":"ses_other","title":"Other question","fields":[{"key":"ok","type":"boolean"}]}]}]}]}"#.to_string(),
                    )
                } else if first_line.starts_with("POST ")
                    && first_line.contains("/session/ses_other/permission/perm_other/reply")
                {
                    ("200 OK", r#"{"ok":true}"#.to_string())
                } else if first_line.starts_with("GET ")
                    && first_line.contains("/session/ses_other/permission")
                {
                    (
                        "200 OK",
                        r#"{"data":[{"id":"perm_other","sessionID":"ses_other","action":"bash","resources":["cargo test"]}]}"#.to_string(),
                    )
                } else if first_line.starts_with("POST ")
                    && first_line.contains("/session/ses_other/form/form_other/reply")
                {
                    ("200 OK", r#"{"ok":true}"#.to_string())
                } else {
                    ("404 Not Found", r#"{"error":"unexpected"}"#.to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let mut backend = Backend::unauthenticated(&format!("http://{addr}")).unwrap();
        backend.workspace = "ws1".into();
        backend.session = "ses_active".into();
        backend.session_directory = Some("/repo".into());

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let snap = rt.block_on(backend.forms_snapshot()).unwrap();
        assert!(snap.external_permissions_known);
        assert!(snap.external_permissions_complete);
        assert_eq!(snap.external_permissions.len(), 1);
        assert_eq!(snap.external_permissions[0].id, "perm_other");
        assert_eq!(snap.external_permissions[0].session_id, "ses_other");
        assert_eq!(snap.forms.len(), 1);
        assert_eq!(snap.forms[0].id, "form_other");
        assert_eq!(
            snap.forms[0].owner,
            FormOwner::OtherSession("ses_other".into())
        );

        rt.block_on(backend.agent_action(&Action::Permission(
            "perm_other".into(),
            "once".into(),
            String::new(),
            None,
            Some("ses_other".into()),
        )))
        .unwrap();
        let form_outcome = rt.block_on(backend.agent_form_action(&Action::Answer(
            "form_other".into(),
            json!({"ok": true}),
            snap.forms[0].fields.clone(),
            FormOwner::OtherSession("ses_other".into()),
        )));
        assert_eq!(form_outcome, FormReplyOutcome::Ok);

        let requests = recorded.lock().unwrap().clone();
        assert!(
            requests.iter().any(|line| line.starts_with("POST ")
                && line.contains("/session/ses_other/permission/perm_other/reply")),
            "permission reply must target the owning session route: {requests:?}"
        );
        assert!(
            requests.iter().any(|line| line.starts_with("POST ")
                && line.contains("/session/ses_other/form/form_other/reply")),
            "other-session form reply must target the owning session route: {requests:?}"
        );

        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        let _ = handle.join();
    }
}
