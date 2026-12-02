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
const GLOBAL_FORMS_BUDGET: Duration = Duration::from_secs(35);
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
    /// Whether an unscoped global `/form` read (`FormOwner::Global(None)`) completed without
    /// truncation, allowing partial snapshots to retire settled location-less global forms.
    pub scanned_unscoped_global: bool,
    /// Other session IDs authoritatively scanned (e.g. targeted failed-mutation reconciliation
    /// via `GET session/{id}/form`), allowing partial snapshots to retire settled forms for those
    /// sessions without a full workspace sweep.
    pub scanned_other_sessions: Vec<String>,
    /// Directories attempted during this pass (including failed batches) so follow-up schedulers
    /// can distinguish forward traversal past broken worktrees from a true stall without treating
    /// failed directories as authoritatively scanned.
    pub attempted_global_directories: Vec<String>,
    /// Source directory mapping `(request_id, directory)` for discovered `OtherSession` forms and
    /// external permissions so partial multi-pass sweeps can retire settled items when their
    /// owning directory is authoritatively scanned clean.
    pub external_item_directories: Vec<(String, String)>,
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
            scanned_unscoped_global: false,
            scanned_other_sessions: Vec::new(),
            attempted_global_directories: Vec::new(),
            external_item_directories: Vec::new(),
            external_permissions: Vec::new(),
            external_permissions_known: false,
            external_permissions_complete: false,
        }
    }

    pub fn merge_prior(self, prior: &[Form], settled_id: Option<&str>) -> Vec<Form> {
        let empty = std::collections::HashMap::new();
        self.merge_prior_with_dirs(prior, settled_id, &empty)
    }

    pub fn merge_prior_with_dirs(
        self,
        prior: &[Form],
        settled_id: Option<&str>,
        prior_dirs: &std::collections::HashMap<String, String>,
    ) -> Vec<Form> {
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
                FormOwner::OtherSession(other_sid) => {
                    let session_scanned = self
                        .scanned_other_sessions
                        .iter()
                        .any(|scanned| scanned == other_sid);
                    let dir_scanned = prior_dirs.get(&existing.id).is_some_and(|dir| {
                        self.scanned_global_directories
                            .iter()
                            .any(|scanned| crate::same_server_path(scanned, dir))
                    });
                    if !session_scanned && !dir_scanned && seen.insert(existing.id.clone()) {
                        merged.push(existing.clone());
                    }
                }
                FormOwner::Global(location) => {
                    let covered = match location.as_ref() {
                        Some(loc) => self
                            .scanned_global_directories
                            .iter()
                            .any(|scanned| crate::same_server_path(scanned, &loc.directory)),
                        None => self.scanned_unscoped_global,
                    };
                    if !covered && seen.insert(existing.id.clone()) {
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
    scanned_unscoped_global: bool,
    attempted_directories: Vec<String>,
    external_item_directories: Vec<(String, String)>,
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
            scanned_unscoped_global: false,
            attempted_directories: Vec::new(),
            external_item_directories: Vec::new(),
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

enum PendingRequestsBatchOutcome {
    Entries(Vec<Value>),
    Unsupported,
    Failed { timed_out: bool },
}

struct PendingScanAccumulator<'a> {
    session: &'a str,
    out: Vec<Form>,
    seen: std::collections::HashSet<String>,
    ext_perms: Vec<Permission>,
    seen_perms: std::collections::HashSet<String>,
    perms_truncated: bool,
    scanned_directories: Vec<String>,
    attempted_directories: Vec<String>,
    external_item_directories: Vec<(String, String)>,
    any_batch_ok: bool,
    all_ok: bool,
    first_incomplete_pos: Option<usize>,
}

impl<'a> PendingScanAccumulator<'a> {
    fn new(session: &'a str, all_dirs_fit: bool) -> Self {
        Self {
            session,
            out: Vec::new(),
            seen: std::collections::HashSet::new(),
            ext_perms: Vec::new(),
            seen_perms: std::collections::HashSet::new(),
            perms_truncated: false,
            scanned_directories: Vec::new(),
            attempted_directories: Vec::new(),
            external_item_directories: Vec::new(),
            any_batch_ok: false,
            all_ok: all_dirs_fit,
            first_incomplete_pos: None,
        }
    }

    fn record_attempted(&mut self, batch: &[String]) {
        const MAX_ATTEMPTED: usize = 4096;
        for dir in batch {
            if self.attempted_directories.len() >= MAX_ATTEMPTED {
                break;
            }
            self.attempted_directories.push(dir.clone());
        }
    }

    fn ingest_batch(&mut self, batch_start: usize, outcome: PendingRequestsBatchOutcome) {
        let entries = match outcome {
            PendingRequestsBatchOutcome::Entries(entries) => {
                self.any_batch_ok = true;
                entries
            }
            PendingRequestsBatchOutcome::Failed { .. }
            | PendingRequestsBatchOutcome::Unsupported => {
                self.all_ok = false;
                self.first_incomplete_pos.get_or_insert(batch_start);
                return;
            }
        };
        if self.out.len() >= 128 {
            self.all_ok = false;
            self.first_incomplete_pos.get_or_insert(batch_start);
            return;
        }
        let mut batch_ok = entries.len() <= 64;
        if !batch_ok {
            self.all_ok = false;
        }
        for entry in entries.iter().take(64) {
            if entry["status"] != "ok" {
                self.all_ok = false;
                batch_ok = false;
                continue;
            }
            let Some(entry_dir) = entry["directory"].as_str().filter(|d| !d.trim().is_empty())
            else {
                self.all_ok = false;
                batch_ok = false;
                continue;
            };
            let Some(locations) = entry["locations"].as_array() else {
                self.all_ok = false;
                batch_ok = false;
                continue;
            };
            let mut entry_complete = locations.len() <= 64;
            let mut loc_dirs = Vec::new();
            for loc_entry in locations.iter().take(64) {
                let location = parse_form_location(&loc_entry["location"], Some(entry_dir));
                let item_dir = location
                    .as_ref()
                    .map_or(entry_dir, |loc| loc.directory.as_str());
                if let Some(ref loc) = location {
                    loc_dirs.push(loc.directory.clone());
                }
                if let Some(perm_val) = loc_entry.get("permissions") {
                    if perm_val.as_array().is_some_and(|rows| rows.len() > 128) {
                        self.perms_truncated = true;
                        entry_complete = false;
                    }
                    if let Ok(parsed) = crate::agent_permissions::parse_array_any(perm_val) {
                        for perm in parsed {
                            if perm.session_id == self.session {
                                continue;
                            }
                            if self.ext_perms.len() >= 128 {
                                self.perms_truncated = true;
                                entry_complete = false;
                                break;
                            }
                            if self.seen_perms.insert(perm.id.clone()) {
                                self.external_item_directories
                                    .push((perm.id.clone(), item_dir.to_owned()));
                                self.ext_perms.push(perm);
                            }
                        }
                    } else {
                        self.perms_truncated = true;
                        entry_complete = false;
                    }
                } else {
                    self.perms_truncated = true;
                    entry_complete = false;
                }
                if let Some(form_rows) = loc_entry["forms"].as_array() {
                    if form_rows.len() > 128 {
                        entry_complete = false;
                    } else {
                        let before = self.out.len();
                        decode_workspace_form_rows(
                            form_rows,
                            self.session,
                            true,
                            &location,
                            &mut self.seen,
                            &mut self.out,
                        );
                        for form in &self.out[before..] {
                            if matches!(form.owner, FormOwner::OtherSession(_)) {
                                self.external_item_directories
                                    .push((form.id.clone(), item_dir.to_owned()));
                            }
                        }
                        if self.out.len() >= 128 && self.out.len() > before {
                            entry_complete = false;
                            self.all_ok = false;
                            batch_ok = false;
                            break;
                        }
                    }
                } else {
                    entry_complete = false;
                }
            }
            if entry_complete {
                push_scanned_directory(&mut self.scanned_directories, entry_dir);
                for dir in loc_dirs {
                    push_scanned_directory(&mut self.scanned_directories, &dir);
                }
            } else {
                self.all_ok = false;
                batch_ok = false;
            }
            if self.out.len() >= 128 {
                self.all_ok = false;
                batch_ok = false;
                break;
            }
        }
        if !batch_ok {
            self.first_incomplete_pos.get_or_insert(batch_start);
        }
    }
}

fn split_pending_request_batches_capped(
    directories: &[String],
    max_dirs: Option<usize>,
) -> Vec<Vec<String>> {
    const MAX_BATCH_DIRS: usize = 16;
    const MAX_QUERY_BYTES: usize = 6000;
    let limit = max_dirs.unwrap_or(MAX_BATCH_DIRS).clamp(1, MAX_BATCH_DIRS);
    let mut batches = Vec::new();
    let mut current = Vec::new();
    let mut query_bytes = 0usize;
    for dir in directories {
        // Worst-case percent-encoded contribution: `directories=` (12) + 3 * len + `&` (1).
        let encoded = 13 + dir.len().saturating_mul(3);
        if !current.is_empty()
            && (current.len() >= limit || query_bytes.saturating_add(encoded) > MAX_QUERY_BYTES)
        {
            batches.push(std::mem::take(&mut current));
            query_bytes = 0;
        }
        current.push(dir.clone());
        query_bytes = query_bytes.saturating_add(encoded);
    }
    if !current.is_empty() {
        batches.push(current);
    }
    batches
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
    /// Reads only the active session's Forms (fast, never blocked by the global worktree sweep).
    pub async fn session_forms_snapshot(&self) -> Option<Vec<Form>> {
        let session_raw = self
            .control_get_within(
                &format!("session/{}/form", self.session),
                CONTROL_READ_BUDGET,
            )
            .await
            .ok()?;
        forms(&session_raw, &self.session).ok()
    }

    /// Runs the workspace-wide global forms/permissions scan and merges it onto `session_forms`.
    pub async fn global_forms_snapshot(&self, session_forms: Vec<Form>) -> FormsSnapshot {
        self.merge_global_forms(session_forms, GLOBAL_FORMS_BUDGET)
            .await
    }

    /// Runs ONLY the workspace-wide global forms/permissions scan without re-reading the active
    /// session's `/form` endpoint (used when session Forms are fetched on their own lane).
    pub async fn global_forms_only_snapshot(&self) -> FormsSnapshot {
        self.merge_global_forms(Vec::new(), GLOBAL_FORMS_BUDGET)
            .await
    }

    /// Reconciles a failed form mutation against only its owning scope (the active session plus,
    /// for another session or global form, that exact owner) without blocking on a full sweep.
    pub async fn reconcile_form_owner_snapshot(&self, action: &Action) -> Option<FormsSnapshot> {
        let owner = match action {
            Action::Answer(_, _, _, owner) | Action::Cancel(_, owner) => owner,
            _ => return self.forms_snapshot().await,
        };
        let mut out = self.session_forms_snapshot().await?;
        let mut seen: std::collections::HashSet<String> =
            out.iter().map(|form| form.id.clone()).collect();
        let mut scanned_global_directories = Vec::new();
        let mut scanned_unscoped_global = false;
        let mut scanned_other_sessions = Vec::new();
        let deadline = crate::runtime::Instant::now() + CONTROL_READ_BUDGET;
        match owner {
            FormOwner::Session => {}
            FormOwner::OtherSession(session_id) => {
                if valid_id(session_id) {
                    let timeout =
                        deadline.saturating_duration_since(crate::runtime::Instant::now());
                    if !timeout.is_zero()
                        && let Ok(response) = self
                            .client
                            .get(self.control_url(&format!("session/{session_id}/form")))
                            .timeout(timeout)
                            .send()
                            .await
                    {
                        let status = response.status();
                        if status.as_u16() == 404 {
                            // Confirmed absent session: retire any stale form for this owner.
                            scanned_other_sessions.push(session_id.clone());
                        } else if status.is_success()
                            && let Ok(raw) = read_json(response).await
                            && let Ok(other_forms) = forms(&raw, session_id)
                        {
                            let mut truncated = false;
                            for mut form in other_forms {
                                if out.len() >= 128 {
                                    truncated = true;
                                    break;
                                }
                                if session_id != &self.session {
                                    form.owner = FormOwner::OtherSession(session_id.clone());
                                }
                                if seen.insert(form.id.clone()) {
                                    out.push(form);
                                }
                            }
                            if !truncated {
                                scanned_other_sessions.push(session_id.clone());
                            }
                        }
                    }
                }
            }
            FormOwner::Global(location) => {
                let mut reconciled = false;
                if let Ok((global_forms, resolved_location, complete)) = self
                    .list_global_forms_at(location.as_ref(), true, deadline)
                    .await
                    && (!global_forms.is_empty()
                        || location.as_ref().is_none_or(|l| l.workspace_id.is_none()))
                {
                    let mut truncated = false;
                    for form in global_forms {
                        if out.len() >= 128 {
                            truncated = true;
                            break;
                        }
                        if seen.insert(form.id.clone()) {
                            out.push(form);
                        }
                    }
                    if complete && !truncated {
                        if let Some(loc) = location {
                            push_scanned_directory(&mut scanned_global_directories, &loc.directory);
                        } else {
                            scanned_unscoped_global = true;
                        }
                        if let Some(resolved) = resolved_location {
                            push_scanned_directory(
                                &mut scanned_global_directories,
                                &resolved.directory,
                            );
                        }
                        reconciled = true;
                    }
                }
                if !reconciled
                    && let Some(loc) = location
                    && loc.workspace_id.is_some()
                    && let PendingRequestsOutcome::Supported(scan) = self
                        .pending_requests_global_forms(
                            std::slice::from_ref(&loc.directory),
                            true,
                            deadline,
                        )
                        .await
                {
                    let mut truncated = false;
                    for form in scan.forms {
                        if out.len() >= 128 {
                            truncated = true;
                            break;
                        }
                        if seen.insert(form.id.clone()) {
                            out.push(form);
                        }
                    }
                    if !truncated {
                        for dir in scan.scanned_directories {
                            push_scanned_directory(&mut scanned_global_directories, &dir);
                        }
                    }
                }
            }
        }
        Some(FormsSnapshot {
            forms: out,
            global_complete: false,
            scanned_global_directories,
            scanned_unscoped_global,
            scanned_other_sessions,
            attempted_global_directories: Vec::new(),
            external_item_directories: Vec::new(),
            external_permissions: Vec::new(),
            external_permissions_known: false,
            external_permissions_complete: false,
        })
    }

    pub async fn forms_snapshot(&self) -> Option<FormsSnapshot> {
        self.forms_snapshot_with_budgets(CONTROL_READ_BUDGET, GLOBAL_FORMS_BUDGET)
            .await
    }

    async fn forms_snapshot_with_budgets(
        &self,
        session_budget: Duration,
        global_budget: Duration,
    ) -> Option<FormsSnapshot> {
        let session_raw = self
            .control_get_within(&format!("session/{}/form", self.session), session_budget)
            .await
            .ok()?;
        let out = forms(&session_raw, &self.session).ok()?;
        Some(self.merge_global_forms(out, global_budget).await)
    }

    async fn merge_global_forms(
        &self,
        mut out: Vec<Form>,
        global_budget: Duration,
    ) -> FormsSnapshot {
        let mut seen: std::collections::HashSet<String> =
            out.iter().map(|form| form.id.clone()).collect();
        let global_deadline = crate::runtime::Instant::now() + global_budget;
        let global = self.global_forms_within(global_deadline).await;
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
        FormsSnapshot {
            forms: out,
            global_complete: global.complete && !truncated,
            scanned_global_directories: if truncated {
                Vec::new()
            } else {
                global.scanned_directories
            },
            scanned_unscoped_global: !truncated && global.scanned_unscoped_global,
            scanned_other_sessions: Vec::new(),
            attempted_global_directories: global.attempted_directories,
            external_item_directories: global.external_item_directories,
            external_permissions: global.external_permissions,
            external_permissions_known: global.external_permissions_known,
            external_permissions_complete: global.external_permissions_complete,
        }
    }

    async fn workspace_form_directories(
        &self,
        deadline: crate::runtime::Instant,
    ) -> Option<(Vec<String>, bool)> {
        const MAX_WORKTREE_INVENTORY: usize = 4096;
        const WORKTREE_INVENTORY_BYTES: usize = 8 * 1024 * 1024;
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
        let data = crate::backend::read_json_limited(response, WORKTREE_INVENTORY_BYTES)
            .await
            .ok()?;
        let trees = data["worktrees"].as_array()?;
        if trees.len() > MAX_WORKTREE_INVENTORY {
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
                if dirs.len() >= MAX_WORKTREE_INVENTORY {
                    all_fit = false;
                    break;
                }
                dirs.push(dir.to_owned());
            }
        }
        Some((dirs, all_fit))
    }

    async fn pending_requests_batch(
        &self,
        batch: &[String],
        deadline: crate::runtime::Instant,
    ) -> PendingRequestsBatchOutcome {
        let now = crate::runtime::Instant::now();
        let timeout = deadline.saturating_duration_since(now);
        if timeout.is_zero() {
            return PendingRequestsBatchOutcome::Failed { timed_out: true };
        }
        let query: Vec<(&str, &str)> = batch
            .iter()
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
            Err(err) => {
                let timed_out = err.is_timeout()
                    || deadline
                        .saturating_duration_since(crate::runtime::Instant::now())
                        .is_zero();
                return PendingRequestsBatchOutcome::Failed { timed_out };
            }
        };
        let status = response.status();
        if matches!(status.as_u16(), 404 | 405 | 501) {
            return PendingRequestsBatchOutcome::Unsupported;
        }
        if !status.is_success() {
            return PendingRequestsBatchOutcome::Failed { timed_out: false };
        }
        let Ok(mut body) = read_json(response).await else {
            let timed_out = deadline
                .saturating_duration_since(crate::runtime::Instant::now())
                .is_zero();
            return PendingRequestsBatchOutcome::Failed { timed_out };
        };
        if body["supported"] == false {
            return PendingRequestsBatchOutcome::Unsupported;
        }
        if body["supported"] != true {
            return PendingRequestsBatchOutcome::Failed { timed_out: false };
        }
        let Some(Value::Array(entries)) = body.get_mut("directories").map(Value::take) else {
            return PendingRequestsBatchOutcome::Failed { timed_out: false };
        };
        PendingRequestsBatchOutcome::Entries(entries)
    }

    async fn pending_requests_global_forms(
        &self,
        directories: &[String],
        all_dirs_fit: bool,
        deadline: crate::runtime::Instant,
    ) -> PendingRequestsOutcome {
        const PENDING_REQUESTS_CONCURRENCY: usize = 4;
        const MAX_SPLIT_RPCS: usize = 32;
        const MAX_CONSECUTIVE_SINGLETON_FAILURES: usize = 4;
        const MAX_SINGLE_BATCH_TIMEOUT: Duration = Duration::from_secs(5);
        const MIN_SINGLE_BATCH_TIMEOUT: Duration = Duration::from_millis(250);
        if directories.is_empty() {
            return PendingRequestsOutcome::Unsupported;
        }
        let saved = self.client.pending_scan_state(&self.workspace);
        let start_offset = saved.cursor % directories.len();
        let mut learned_batch_size = saved.max_batch_size;
        let ordered: Vec<String> = if start_offset == 0 {
            directories.to_vec()
        } else {
            directories[start_offset..]
                .iter()
                .chain(&directories[..start_offset])
                .cloned()
                .collect()
        };

        // Reconstruct any carried-forward unfinished splits from the previous sweep (filtering
        // removed worktrees and re-chunking to `learned_batch_size` if known), then interleave
        // them with fresh rotated batches so a persistently slow split can never starve later worktrees.
        let mut carried_dirs: Vec<String> = Vec::new();
        let mut carried_queue: std::collections::VecDeque<(usize, Vec<String>, bool)> =
            std::collections::VecDeque::new();
        for split in saved.pending_splits {
            let mut filtered: Vec<String> = Vec::new();
            for dir in split {
                let Some(canonical) = ordered
                    .iter()
                    .find(|known| crate::same_server_path(known, &dir))
                else {
                    continue;
                };
                if !carried_dirs
                    .iter()
                    .any(|seen| crate::same_server_path(seen, canonical))
                {
                    carried_dirs.push(canonical.clone());
                    filtered.push(canonical.clone());
                }
            }
            if !filtered.is_empty() {
                for chunk in split_pending_request_batches_capped(&filtered, learned_batch_size) {
                    let pos = ordered
                        .iter()
                        .position(|d| crate::same_server_path(d, &chunk[0]))
                        .unwrap_or(0);
                    carried_queue.push_back((pos, chunk, true));
                }
            }
        }
        let remaining_ordered: Vec<(usize, String)> = ordered
            .iter()
            .enumerate()
            .filter(|(_, dir)| {
                !carried_dirs
                    .iter()
                    .any(|seen| crate::same_server_path(seen, dir))
            })
            .map(|(idx, dir)| (idx, dir.clone()))
            .collect();
        let mut fresh_queue: std::collections::VecDeque<(usize, Vec<String>, bool)> =
            std::collections::VecDeque::new();
        if !remaining_ordered.is_empty() {
            let rem_dirs: Vec<String> = remaining_ordered.iter().map(|(_, d)| d.clone()).collect();
            let mut cursor = 0usize;
            for chunk in split_pending_request_batches_capped(&rem_dirs, learned_batch_size) {
                let start_pos = remaining_ordered
                    .get(cursor)
                    .map(|(pos, _)| *pos)
                    .unwrap_or(0);
                cursor += chunk.len();
                fresh_queue.push_back((start_pos, chunk, false));
            }
        }
        let mut pending_batches: std::collections::VecDeque<(usize, Vec<String>, bool)> =
            std::collections::VecDeque::with_capacity(carried_queue.len() + fresh_queue.len());
        let fresh_first = learned_batch_size.is_none();
        while !carried_queue.is_empty() || !fresh_queue.is_empty() {
            if fresh_first {
                if let Some(item) = fresh_queue.pop_front() {
                    pending_batches.push_back(item);
                }
                if let Some(item) = carried_queue.pop_front() {
                    pending_batches.push_back(item);
                }
            } else {
                if let Some(item) = carried_queue.pop_front() {
                    pending_batches.push_back(item);
                }
                if let Some(item) = fresh_queue.pop_front() {
                    pending_batches.push_back(item);
                }
            }
        }
        let Some((first_start, first_batch, first_was_split)) = pending_batches.pop_front() else {
            return PendingRequestsOutcome::Unsupported;
        };

        let batch_rpc_deadline = |has_other_work: bool| -> crate::runtime::Instant {
            let now = crate::runtime::Instant::now();
            let remaining = deadline.saturating_duration_since(now);
            if !has_other_work || remaining.is_zero() {
                return deadline;
            }
            let cap = (remaining / 3)
                .max(MIN_SINGLE_BATCH_TIMEOUT)
                .min(MAX_SINGLE_BATCH_TIMEOUT)
                .min(remaining);
            now + cap
        };

        let first_has_other = !pending_batches.is_empty() || first_batch.len() > 1;
        let first_outcome = self
            .pending_requests_batch(&first_batch, batch_rpc_deadline(first_has_other))
            .await;
        if matches!(first_outcome, PendingRequestsBatchOutcome::Unsupported) {
            // Preserve the numeric scan cursor so the legacy `/form` fallback continues rotating
            // past the first 16 worktrees across successive unsupported probes.
            self.client.clear_pending_splits(&self.workspace);
            return PendingRequestsOutcome::Unsupported;
        }

        let mut acc = PendingScanAccumulator::new(&self.session, all_dirs_fit);
        // Depth-first stack of failed multi-directory batches so we drill ONE oversized batch
        // all the way down to a readable size (down to singletons in log2(16)*2 = 8 RPCs)
        // instead of burning the split budget on size-8 halves across different batches.
        let mut split_stack: Vec<(usize, Vec<String>)> = Vec::new();
        let mut split_rpcs = 0usize;
        let mut consecutive_singleton_failures = 0usize;
        // Smallest sub-batch size where BOTH halves failed — distinguishes a systematic batch
        // payload limit (e.g. 4 MiB cap) from a single broken worktree inside a healthy batch.
        let mut min_both_failed_len: Option<usize> = None;

        let rechunk_queues =
            |limit: usize,
             stack: &mut Vec<(usize, Vec<String>)>,
             queue: &mut std::collections::VecDeque<(usize, Vec<String>, bool)>| {
                // Move remaining stack entries into smaller chunks at the front of `queue` so the
                // concurrent wave loop processes them immediately at the learned working size.
                let mut drained_stack = Vec::new();
                while let Some((st, batch)) = stack.pop() {
                    let mut offset = 0usize;
                    for chunk in split_pending_request_batches_capped(&batch, Some(limit)) {
                        let c_len = chunk.len();
                        drained_stack.push((st + offset, chunk, true));
                        offset += c_len;
                    }
                }
                for item in drained_stack.into_iter().rev() {
                    queue.push_front(item);
                }
                let old_queue: Vec<_> = queue.drain(..).collect();
                for (st, batch, from_split) in old_queue {
                    if batch.len() > limit {
                        let mut offset = 0usize;
                        for chunk in split_pending_request_batches_capped(&batch, Some(limit)) {
                            let c_len = chunk.len();
                            queue.push_back((st + offset, chunk, from_split));
                            offset += c_len;
                        }
                    } else {
                        queue.push_back((st, batch, from_split));
                    }
                }
            };

        let first_budget_exhausted = deadline
            .saturating_duration_since(crate::runtime::Instant::now())
            .is_zero();
        let mut stopped_early = false;
        let mut defer_splits_until_main_done = false;
        let mut carried_unsplit: Vec<(usize, Vec<String>)> = Vec::new();
        match first_outcome {
            PendingRequestsBatchOutcome::Entries(_) => {
                acc.record_attempted(&first_batch);
                acc.ingest_batch(first_start, first_outcome);
            }
            PendingRequestsBatchOutcome::Failed { timed_out: true } if first_budget_exhausted => {
                stopped_early = true;
                acc.all_ok = false;
                acc.first_incomplete_pos = Some(
                    acc.first_incomplete_pos
                        .map_or(first_start, |p| p.min(first_start)),
                );
                if first_was_split {
                    carried_unsplit.push((first_start, first_batch.clone()));
                }
            }
            PendingRequestsBatchOutcome::Failed { timed_out } if first_batch.len() > 1 => {
                split_stack.push((first_start, first_batch.clone()));
                if timed_out && !pending_batches.is_empty() {
                    defer_splits_until_main_done = true;
                }
            }
            PendingRequestsBatchOutcome::Failed { .. } => {
                consecutive_singleton_failures += 1;
                acc.record_attempted(&first_batch);
                acc.ingest_batch(first_start, first_outcome);
            }
            PendingRequestsBatchOutcome::Unsupported => unreachable!(),
        }

        let mut run_main = !stopped_early;
        loop {
            while !defer_splits_until_main_done
                && !split_stack.is_empty()
                && split_rpcs + 2 <= MAX_SPLIT_RPCS
                && consecutive_singleton_failures < MAX_CONSECUTIVE_SINGLETON_FAILURES
                && acc.out.len() < 128
                && !deadline
                    .saturating_duration_since(crate::runtime::Instant::now())
                    .is_zero()
            {
                let Some((sub_start, batch)) = split_stack.pop() else {
                    break;
                };
                let mid = batch.len() / 2;
                let left = batch[..mid].to_vec();
                let right = batch[mid..].to_vec();
                let halves = vec![(sub_start, left), (sub_start + mid, right)];
                split_rpcs += 2;
                let has_more_after =
                    !pending_batches.is_empty() || !split_stack.is_empty() || mid > 1;
                let rpc_deadline = batch_rpc_deadline(has_more_after);
                let wave: Vec<_> = halves
                    .iter()
                    .map(|(_, sub)| self.pending_requests_batch(sub, rpc_deadline))
                    .collect();
                let outcomes = crate::runtime::join_all(wave).await;
                let split_budget_exhausted = deadline
                    .saturating_duration_since(crate::runtime::Instant::now())
                    .is_zero();
                let mut tightened_to: Option<usize> = None;
                let mut failed_halves: Vec<(usize, Vec<String>)> = Vec::new();
                let mut failed_count = 0usize;
                let mut any_timed_out = false;
                let mut max_failed_half_len = 0usize;
                let mut min_ok_len: Option<usize> = None;
                for ((h_start, h_batch), outcome) in halves.into_iter().zip(outcomes) {
                    if matches!(outcome, PendingRequestsBatchOutcome::Unsupported) {
                        self.client.clear_pending_splits(&self.workspace);
                        return PendingRequestsOutcome::Unsupported;
                    }
                    match outcome {
                        PendingRequestsBatchOutcome::Entries(_) => {
                            consecutive_singleton_failures = 0;
                            let ok_len = h_batch.len();
                            min_ok_len = Some(min_ok_len.map_or(ok_len, |prev| prev.min(ok_len)));
                            acc.record_attempted(&h_batch);
                            acc.ingest_batch(h_start, outcome);
                        }
                        PendingRequestsBatchOutcome::Failed { timed_out: true }
                            if split_budget_exhausted =>
                        {
                            stopped_early = true;
                            acc.all_ok = false;
                            any_timed_out = true;
                            carried_unsplit.push((h_start, h_batch));
                        }
                        PendingRequestsBatchOutcome::Failed { timed_out } => {
                            failed_count += 1;
                            any_timed_out |= timed_out;
                            max_failed_half_len = max_failed_half_len.max(h_batch.len());
                            if h_batch.len() > 1 {
                                failed_halves.push((h_start, h_batch));
                            } else {
                                consecutive_singleton_failures += 1;
                                acc.record_attempted(&h_batch);
                                acc.ingest_batch(
                                    h_start,
                                    PendingRequestsBatchOutcome::Failed { timed_out },
                                );
                            }
                        }
                        PendingRequestsBatchOutcome::Unsupported => unreachable!(),
                    }
                }
                if failed_count == 2 && !any_timed_out && max_failed_half_len > 1 {
                    min_both_failed_len = Some(
                        min_both_failed_len
                            .map_or(max_failed_half_len, |prev| prev.min(max_failed_half_len)),
                    );
                }
                if let (Some(ok_len), Some(both_failed)) = (min_ok_len, min_both_failed_len)
                    && ok_len < both_failed
                    && learned_batch_size.is_none_or(|prev| ok_len < prev)
                {
                    learned_batch_size = Some(ok_len);
                    tightened_to = Some(ok_len);
                }
                // Push failed halves right-then-left so the leftmost half pops first (depth-first).
                for failed in failed_halves.into_iter().rev() {
                    split_stack.push(failed);
                }
                if let Some(limit) = tightened_to {
                    rechunk_queues(limit, &mut split_stack, &mut pending_batches);
                }
                if any_timed_out && !pending_batches.is_empty() {
                    defer_splits_until_main_done = true;
                }
            }

            if !run_main {
                break;
            }
            if pending_batches.is_empty() {
                if defer_splits_until_main_done && !split_stack.is_empty() {
                    defer_splits_until_main_done = false;
                    run_main = false;
                    continue;
                }
                break;
            }
            if acc.out.len() >= 128
                || deadline
                    .saturating_duration_since(crate::runtime::Instant::now())
                    .is_zero()
            {
                stopped_early = true;
                acc.all_ok = false;
                if let Some((pos, _, _)) = pending_batches.front() {
                    acc.first_incomplete_pos.get_or_insert(*pos);
                }
                break;
            }

            let mut wave_batches = Vec::with_capacity(PENDING_REQUESTS_CONCURRENCY);
            while wave_batches.len() < PENDING_REQUESTS_CONCURRENCY {
                let Some(next) = pending_batches.pop_front() else {
                    break;
                };
                wave_batches.push(next);
            }
            let wave_has_other = !pending_batches.is_empty()
                || !split_stack.is_empty()
                || wave_batches.iter().any(|(_, b, _)| b.len() > 1);
            let rpc_deadline = batch_rpc_deadline(wave_has_other);
            let wave: Vec<_> = wave_batches
                .iter()
                .map(|(_, batch, _)| self.pending_requests_batch(batch, rpc_deadline))
                .collect();
            let outcomes = crate::runtime::join_all(wave).await;
            let wave_budget_exhausted = deadline
                .saturating_duration_since(crate::runtime::Instant::now())
                .is_zero();
            let mut failed_in_wave: Vec<(usize, Vec<String>)> = Vec::new();
            let mut wave_timed_out = false;
            for ((b_start, batch, from_split), outcome) in wave_batches.into_iter().zip(outcomes) {
                if matches!(outcome, PendingRequestsBatchOutcome::Unsupported) {
                    self.client.clear_pending_splits(&self.workspace);
                    return PendingRequestsOutcome::Unsupported;
                }
                match outcome {
                    PendingRequestsBatchOutcome::Entries(_) => {
                        consecutive_singleton_failures = 0;
                        acc.record_attempted(&batch);
                        acc.ingest_batch(b_start, outcome);
                    }
                    PendingRequestsBatchOutcome::Failed { timed_out: true }
                        if wave_budget_exhausted =>
                    {
                        stopped_early = true;
                        acc.all_ok = false;
                        acc.first_incomplete_pos =
                            Some(acc.first_incomplete_pos.map_or(b_start, |p| p.min(b_start)));
                        if from_split {
                            carried_unsplit.push((b_start, batch));
                        }
                    }
                    PendingRequestsBatchOutcome::Failed { timed_out } if batch.len() > 1 => {
                        wave_timed_out |= timed_out;
                        failed_in_wave.push((b_start, batch));
                    }
                    PendingRequestsBatchOutcome::Failed { timed_out } => {
                        consecutive_singleton_failures += 1;
                        acc.record_attempted(&batch);
                        acc.ingest_batch(
                            b_start,
                            PendingRequestsBatchOutcome::Failed { timed_out },
                        );
                    }
                    PendingRequestsBatchOutcome::Unsupported => unreachable!(),
                }
            }
            for failed in failed_in_wave.into_iter().rev() {
                split_stack.push(failed);
            }
            if wave_timed_out && !pending_batches.is_empty() {
                defer_splits_until_main_done = true;
            }
            if pending_batches.is_empty() {
                defer_splits_until_main_done = false;
                run_main = false;
            }
        }

        // Collect any unfinished splits (from `carried_unsplit`, `split_stack`, plus unconsumed
        // carried splits in `pending_batches`) so the next sweep resumes smaller units instead of
        // retrying a full 16-directory batch. If splitting bailed out because singletons
        // themselves are failing, record those batches as attempted instead of looping forever on
        // broken prefixes.
        let bailed_on_singleton_failures =
            consecutive_singleton_failures >= MAX_CONSECUTIVE_SINGLETON_FAILURES;
        let mut next_pending_splits: Vec<Vec<String>> = Vec::new();
        for (start, batch) in carried_unsplit {
            acc.all_ok = false;
            acc.first_incomplete_pos =
                Some(acc.first_incomplete_pos.map_or(start, |p| p.min(start)));
            next_pending_splits.push(batch);
        }
        while let Some((start, batch)) = split_stack.pop() {
            acc.all_ok = false;
            acc.first_incomplete_pos =
                Some(acc.first_incomplete_pos.map_or(start, |p| p.min(start)));
            if bailed_on_singleton_failures {
                acc.record_attempted(&batch);
            } else if batch.len() > 1 {
                let mid = batch.len() / 2;
                next_pending_splits.push(batch[..mid].to_vec());
                next_pending_splits.push(batch[mid..].to_vec());
            } else {
                next_pending_splits.push(batch);
            }
        }
        let first_unconsumed_non_split = pending_batches
            .iter()
            .find(|(_, _, from_split)| !*from_split)
            .map(|(pos, _, _)| *pos);
        for (start, batch, from_split) in pending_batches {
            if from_split {
                acc.all_ok = false;
                acc.first_incomplete_pos =
                    Some(acc.first_incomplete_pos.map_or(start, |p| p.min(start)));
                next_pending_splits.push(batch);
            }
        }

        let all_requested_scanned = directories.iter().all(|requested| {
            acc.scanned_directories
                .iter()
                .any(|scanned| crate::same_server_path(scanned, requested))
        });
        let complete = acc.any_batch_ok
            && acc.all_ok
            && all_requested_scanned
            && next_pending_splits.is_empty();
        if complete {
            self.client
                .set_pending_scan_state(&self.workspace, crate::http::PendingScanState::default());
        } else {
            let advance = if !acc.any_batch_ok && stopped_early {
                first_unconsumed_non_split.unwrap_or(0)
            } else if let Some(pos) = acc.first_incomplete_pos {
                if pos > 0 {
                    pos
                } else if !first_was_split && directories.len() > first_batch.len() {
                    first_batch.len()
                } else {
                    0
                }
            } else {
                0
            };
            let next_cursor = (start_offset + advance) % directories.len();
            self.client.set_pending_scan_state(
                &self.workspace,
                crate::http::PendingScanState {
                    cursor: next_cursor,
                    pending_splits: next_pending_splits.clone(),
                    max_batch_size: learned_batch_size,
                },
            );
        }
        if !acc.any_batch_ok && !stopped_early {
            return PendingRequestsOutcome::Failed;
        }
        PendingRequestsOutcome::Supported(GlobalFormsScan {
            forms: acc.out,
            complete,
            scanned_directories: acc.scanned_directories,
            scanned_unscoped_global: false,
            attempted_directories: acc.attempted_directories,
            external_item_directories: acc.external_item_directories,
            external_permissions: acc.ext_perms,
            external_permissions_known: acc.any_batch_ok,
            external_permissions_complete: complete && !acc.perms_truncated,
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
                let mut external_item_directories = Vec::new();
                if let Some(loc) = resolved_location {
                    if complete {
                        push_scanned_directory(&mut scanned_directories, &loc.directory);
                    }
                    for form in &forms {
                        if matches!(form.owner, FormOwner::OtherSession(_)) {
                            external_item_directories
                                .push((form.id.clone(), loc.directory.clone()));
                        }
                    }
                }
                return GlobalFormsScan {
                    forms,
                    complete: false,
                    scanned_directories,
                    scanned_unscoped_global: complete,
                    attempted_directories: Vec::new(),
                    external_item_directories,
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
                let mut external_item_directories = Vec::new();
                if let Some(loc) = resolved_location {
                    if complete {
                        push_scanned_directory(&mut scanned_directories, &loc.directory);
                    }
                    for form in &forms {
                        if matches!(form.owner, FormOwner::OtherSession(_)) {
                            external_item_directories
                                .push((form.id.clone(), loc.directory.clone()));
                        }
                    }
                }
                return GlobalFormsScan {
                    forms,
                    complete: all_dirs_fit && complete,
                    scanned_directories,
                    scanned_unscoped_global: complete,
                    attempted_directories: Vec::new(),
                    external_item_directories,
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
        let mut attempted_directories = Vec::new();
        let mut external_item_directories = Vec::new();
        let start_offset = self.client.pending_scan_cursor(&self.workspace) % directories.len();
        let mut all_ok = all_dirs_fit && directories.len() <= 16;
        let mut tried = 0usize;
        for dir in directories[start_offset..]
            .iter()
            .chain(&directories[..start_offset])
            .take(16)
        {
            // Never mark or advance past directories that could not be queried because the budget
            // already expired.
            if deadline
                .saturating_duration_since(crate::runtime::Instant::now())
                .is_zero()
            {
                all_ok = false;
                break;
            }
            tried += 1;
            attempted_directories.push(dir.clone());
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
                            if matches!(form.owner, FormOwner::OtherSession(_)) {
                                external_item_directories.push((form.id.clone(), dir.clone()));
                            }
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
        if all_ok {
            self.client.set_pending_scan_cursor(&self.workspace, 0);
        } else if tried > 0 && directories.len() > 1 {
            self.client.set_pending_scan_cursor(
                &self.workspace,
                (start_offset + tried) % directories.len(),
            );
        }
        GlobalFormsScan {
            forms: out,
            complete: all_ok,
            scanned_directories,
            scanned_unscoped_global: false,
            attempted_directories,
            external_item_directories,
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

    #[test]
    fn pending_requests_batches_over_128_worktrees_without_dropping_deep_worktree_forms() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let batch_sizes = Arc::new(Mutex::new(Vec::<usize>::new()));
        let batch_sizes_srv = batch_sizes.clone();
        let handle = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                let mut buf = [0u8; 16384];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let head = String::from_utf8_lossy(&buf[..n]);
                let first_line = head.lines().next().unwrap_or("");
                let (status_line, body) = if first_line.starts_with("GET ")
                    && first_line.contains("/session/ses_active/form")
                {
                    ("200 OK", r#"{"data":[]}"#.to_string())
                } else if first_line.starts_with("GET ")
                    && first_line.contains("/api/workspaces/ws1/worktrees")
                {
                    let mut trees = vec![json!({"directory": "/repo"})];
                    for i in 1..150 {
                        trees.push(json!({"directory": format!("/repo/.wt/{i}")}));
                    }
                    ("200 OK", json!({"worktrees": trees}).to_string())
                } else if first_line.starts_with("GET ")
                    && first_line.contains("/api/workspaces/ws1/pending-requests?")
                {
                    let target = first_line.split_whitespace().nth(1).unwrap_or("");
                    let parsed = reqwest::Url::parse(&format!("http://localhost{target}")).unwrap();
                    let dirs: Vec<String> = parsed
                        .query_pairs()
                        .filter(|(k, _)| k == "directories")
                        .map(|(_, v)| v.into_owned())
                        .collect();
                    batch_sizes_srv.lock().unwrap().push(dirs.len());
                    let entries: Vec<Value> = dirs
                        .into_iter()
                        .map(|dir| {
                            let forms = if dir == "/repo/.wt/140" {
                                json!([{
                                    "id": "form_deep",
                                    "sessionID": "ses_deep",
                                    "title": "Deep worktree form",
                                    "fields": [{"key": "ok", "type": "boolean"}]
                                }])
                            } else {
                                json!([])
                            };
                            json!({
                                "directory": dir,
                                "status": "ok",
                                "locations": [{
                                    "location": {"directory": dir},
                                    "permissions": [],
                                    "forms": forms
                                }]
                            })
                        })
                        .collect();
                    (
                        "200 OK",
                        json!({"supported": true, "directories": entries}).to_string(),
                    )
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
        assert!(snap.global_complete);
        assert!(snap.external_permissions_complete);
        assert_eq!(snap.forms.len(), 1);
        assert_eq!(snap.forms[0].id, "form_deep");
        let sizes = batch_sizes.lock().unwrap().clone();
        assert!(
            sizes.len() > 1 && sizes.iter().all(|&n| n > 0 && n <= 64),
            "expected multiple bounded pending-requests batches: {sizes:?}"
        );
        assert_eq!(sizes.iter().sum::<usize>(), 150);

        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        let _ = handle.join();
    }

    #[test]
    fn pending_requests_preserves_progress_across_budget_exhaustion_to_reach_late_batch() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let slow_first_pass = Arc::new(AtomicBool::new(true));
        let slow_srv = slow_first_pass.clone();
        let record_pass2 = Arc::new(AtomicBool::new(false));
        let record_pass2_srv = record_pass2.clone();
        let pass2_first_dirs = Arc::new(Mutex::new(Vec::<String>::new()));
        let pass2_first_dirs_srv = pass2_first_dirs.clone();
        let handle = std::thread::spawn(move || {
            let mut workers = Vec::new();
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                let stop_conn = stop_srv.clone();
                let slow_conn = slow_srv.clone();
                let record_conn = record_pass2_srv.clone();
                let dirs_conn = pass2_first_dirs_srv.clone();
                workers.push(std::thread::spawn(move || {
                    let mut buf = [0u8; 16384];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let head = String::from_utf8_lossy(&buf[..n]);
                    let first_line = head.lines().next().unwrap_or("");
                    let (status_line, body) = if first_line.starts_with("GET ")
                        && first_line.contains("/session/ses_active/form")
                    {
                        ("200 OK", r#"{"data":[]}"#.to_string())
                    } else if first_line.starts_with("GET ")
                        && first_line.contains("/api/workspaces/ws1/worktrees")
                    {
                        let mut trees = vec![json!({"directory": "/repo"})];
                        for i in 1..80 {
                            trees.push(json!({"directory": format!("/repo/.wt/{i}")}));
                        }
                        ("200 OK", json!({"worktrees": trees}).to_string())
                    } else if first_line.starts_with("GET ")
                        && first_line.contains("/api/workspaces/ws1/pending-requests?")
                    {
                        let target = first_line.split_whitespace().nth(1).unwrap_or("");
                        let parsed =
                            reqwest::Url::parse(&format!("http://localhost{target}")).unwrap();
                        let dirs: Vec<String> = parsed
                            .query_pairs()
                            .filter(|(k, _)| k == "directories")
                            .map(|(_, v)| v.into_owned())
                            .collect();
                        if record_conn.load(Ordering::SeqCst) {
                            if let Some(first_dir) = dirs.first() {
                                dirs_conn.lock().unwrap().push(first_dir.clone());
                            }
                        }
                        // On the first pass, sleep past the short budget for non-root batches so
                        // batch 0 completes while batches 1..3 time out and cursor advances to 16.
                        if slow_conn.load(Ordering::SeqCst) && !dirs.iter().any(|d| d == "/repo") {
                            for _ in 0..25 {
                                if stop_conn.load(Ordering::SeqCst) {
                                    return;
                                }
                                std::thread::sleep(Duration::from_millis(10));
                            }
                        }
                        let entries: Vec<Value> = dirs
                            .into_iter()
                            .map(|dir| {
                                let forms = if dir == "/repo/.wt/75" {
                                    json!([{
                                        "id": "form_late",
                                        "sessionID": "ses_late",
                                        "title": "Late batch form",
                                        "fields": [{"key": "ok", "type": "boolean"}]
                                    }])
                                } else {
                                    json!([])
                                };
                                json!({
                                    "directory": dir,
                                    "status": "ok",
                                    "locations": [{
                                        "location": {"directory": dir},
                                        "permissions": [],
                                        "forms": forms
                                    }]
                                })
                            })
                            .collect();
                        (
                            "200 OK",
                            json!({"supported": true, "directories": entries}).to_string(),
                        )
                    } else {
                        ("404 Not Found", r#"{"error":"unexpected"}"#.to_string())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }));
            }
            for worker in workers {
                let _ = worker.join();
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
        // Pass 1 exhausts the 100ms global budget after batch 0 (0..16), preserving progress at 16.
        let first = rt
            .block_on(
                backend.forms_snapshot_with_budgets(
                    Duration::from_secs(5),
                    Duration::from_millis(100),
                ),
            )
            .unwrap();
        assert!(!first.global_complete);
        assert!(first.forms.is_empty());
        assert_eq!(backend.client.pending_scan_cursor("ws1"), 16);

        // Pass 2 resumes at directory index 16 (`/repo/.wt/16`) so wave 0 covers indices 16..80
        // (discovering `form_late` at `/repo/.wt/75`) before wave 1 wraps back to `/repo`.
        slow_first_pass.store(false, Ordering::SeqCst);
        record_pass2.store(true, Ordering::SeqCst);
        let second = rt
            .block_on(
                backend.forms_snapshot_with_budgets(Duration::from_secs(5), Duration::from_secs(5)),
            )
            .unwrap();
        assert!(second.global_complete);
        assert_eq!(second.forms.len(), 1);
        assert_eq!(second.forms[0].id, "form_late");
        let recorded = pass2_first_dirs.lock().unwrap().clone();
        assert_eq!(
            recorded.len(),
            5,
            "second scan should issue all 5 batches (4 resumed + 1 wrapped)"
        );
        assert_eq!(
            recorded[0], "/repo/.wt/16",
            "second scan's initial batch must resume at saved cursor 16 rather than restarting at /repo"
        );
        let mut remaining = recorded[1..].to_vec();
        remaining.sort();
        assert_eq!(
            remaining,
            vec!["/repo", "/repo/.wt/32", "/repo/.wt/48", "/repo/.wt/64"],
            "remaining concurrent wave must cover 32..80 and wrap back to /repo"
        );
        assert_eq!(backend.client.pending_scan_cursor("ws1"), 0);

        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        let _ = handle.join();
    }

    fn read_http_head(stream: &mut TcpStream) -> Option<String> {
        let mut buf = Vec::with_capacity(4096);
        let mut chunk = [0u8; 4096];
        loop {
            let n = stream.read(&mut chunk).ok()?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() >= 65_536 {
                break;
            }
        }
        (!buf.is_empty()).then(|| String::from_utf8_lossy(&buf).into_owned())
    }

    #[test]
    fn pending_requests_repeated_wave_exhaustion_over_160_dirs_advances_fairly_without_oscillating()
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        // Track which batch index starts each pass (fast batch 0) vs subsequent wave (explicitly
        // parked on `wave_gate` until the pass's budget expires and releases the gate).
        let pass_first_batch = Arc::new(Mutex::new(Option::<String>::None));
        let pass_first_srv = pass_first_batch.clone();
        let wave_gate = Arc::new((Mutex::new(0usize), std::sync::Condvar::new()));
        let wave_gate_srv = wave_gate.clone();
        let handle = std::thread::spawn(move || {
            let mut workers = Vec::new();
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                let stop_conn = stop_srv.clone();
                let first_conn = pass_first_srv.clone();
                let gate_conn = wave_gate_srv.clone();
                workers.push(std::thread::spawn(move || {
                    let Some(head) = read_http_head(&mut stream) else {
                        return;
                    };
                    let first_line = head.lines().next().unwrap_or("");
                    let (status_line, body) = if first_line.starts_with("GET ")
                        && first_line.contains("/session/ses_active/form")
                    {
                        ("200 OK", r#"{"data":[]}"#.to_string())
                    } else if first_line.starts_with("GET ")
                        && first_line.contains("/api/workspaces/ws1/worktrees")
                    {
                        let mut trees = vec![json!({"directory": "/repo"})];
                        for i in 1..160 {
                            trees.push(json!({"directory": format!("/repo/.wt/{i}")}));
                        }
                        ("200 OK", json!({"worktrees": trees}).to_string())
                    } else if first_line.starts_with("GET ")
                        && first_line.contains("/api/workspaces/ws1/pending-requests?")
                    {
                        let target = first_line.split_whitespace().nth(1).unwrap_or("");
                        let parsed =
                            reqwest::Url::parse(&format!("http://localhost{target}")).unwrap();
                        let dirs: Vec<String> = parsed
                            .query_pairs()
                            .filter(|(k, _)| k == "directories")
                            .map(|(_, v)| v.into_owned())
                            .collect();
                        let is_batch0 = first_conn.lock().unwrap().as_deref()
                            == dirs.first().map(String::as_str);
                        if !is_batch0 {
                            let (lock, cv) = &*gate_conn;
                            let mut epoch = lock.lock().unwrap();
                            let seen = *epoch;
                            while *epoch == seen && !stop_conn.load(Ordering::SeqCst) {
                                epoch = cv.wait(epoch).unwrap();
                            }
                            return;
                        }
                        let entries: Vec<Value> = dirs
                            .into_iter()
                            .map(|dir| {
                                let forms = if dir == "/repo/.wt/155" {
                                    json!([{
                                        "id": "form_155",
                                        "sessionID": "ses_155",
                                        "title": "Deepest worktree form",
                                        "fields": [{"key": "ok", "type": "boolean"}]
                                    }])
                                } else {
                                    json!([])
                                };
                                json!({
                                    "directory": dir,
                                    "status": "ok",
                                    "locations": [{
                                        "location": {"directory": dir},
                                        "permissions": [],
                                        "forms": forms
                                    }]
                                })
                            })
                            .collect();
                        (
                            "200 OK",
                            json!({"supported": true, "directories": entries}).to_string(),
                        )
                    } else {
                        ("404 Not Found", r#"{"error":"unexpected"}"#.to_string())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }));
            }
            for worker in workers {
                let _ = worker.join();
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
        let mut observed_cursors = Vec::new();
        let mut discovered_155 = false;
        // 160 dirs = 10 batches of 16. Even when wave 1 (batches 1..4) times out on EVERY pass
        // with batches 5..9 still unstarted, the cursor must advance monotonically by 16 per pass
        // (`16, 32, 48, 64, 80, 96, 112, 128, 144, 0`) instead of oscillating `0 <-> 80`.
        for pass in 0..10usize {
            let expected_start = if pass == 0 {
                "/repo".to_string()
            } else {
                format!("/repo/.wt/{}", pass * 16)
            };
            *pass_first_batch.lock().unwrap() = Some(expected_start);
            let snap = rt
                .block_on(backend.forms_snapshot_with_budgets(
                    Duration::from_secs(5),
                    Duration::from_millis(250),
                ))
                .unwrap();
            {
                let (lock, cv) = &*wave_gate;
                *lock.lock().unwrap() += 1;
                cv.notify_all();
            }
            assert!(!snap.global_complete);
            if snap.forms.iter().any(|f| f.id == "form_155") {
                discovered_155 = true;
            }
            observed_cursors.push(backend.client.pending_scan_cursor("ws1"));
        }
        assert_eq!(
            observed_cursors,
            vec![16, 32, 48, 64, 80, 96, 112, 128, 144, 0],
            "repeated wave exhaustion must step cleanly through all 10 batches without oscillating"
        );
        assert!(
            discovered_155,
            "deepest worktree /repo/.wt/155 must be reached across repeated partial passes"
        );

        stop.store(true, Ordering::SeqCst);
        {
            let (lock, cv) = &*wave_gate;
            *lock.lock().unwrap() += 1;
            cv.notify_all();
        }
        let _ = TcpStream::connect(addr);
        let _ = handle.join();
    }

    #[test]
    fn pending_requests_failed_leading_batches_still_reach_healthy_trailing_worktrees() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let handle = std::thread::spawn(move || {
            let mut workers = Vec::new();
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                workers.push(std::thread::spawn(move || {
                    let Some(head) = read_http_head(&mut stream) else {
                        return;
                    };
                    let first_line = head.lines().next().unwrap_or("");
                    let (status_line, body) = if first_line.starts_with("GET ")
                        && first_line.contains("/session/ses_active/form")
                    {
                        ("200 OK", r#"{"data":[]}"#.to_string())
                    } else if first_line.starts_with("GET ")
                        && first_line.contains("/api/workspaces/ws1/worktrees")
                    {
                        let mut trees = vec![json!({"directory": "/repo"})];
                        for i in 1..160 {
                            trees.push(json!({"directory": format!("/repo/.wt/{i}")}));
                        }
                        ("200 OK", json!({"worktrees": trees}).to_string())
                    } else if first_line.starts_with("GET ")
                        && first_line.contains("/api/workspaces/ws1/pending-requests?")
                    {
                        let target = first_line.split_whitespace().nth(1).unwrap_or("");
                        let parsed =
                            reqwest::Url::parse(&format!("http://localhost{target}")).unwrap();
                        let dirs: Vec<String> = parsed
                            .query_pairs()
                            .filter(|(k, _)| k == "directories")
                            .map(|(_, v)| v.into_owned())
                            .collect();
                        // Fail the first 5 batches (dirs 0..80) with HTTP 500; batches 5..9 are healthy.
                        let is_broken = dirs.first().is_some_and(|first| {
                            first == "/repo"
                                || first
                                    .strip_prefix("/repo/.wt/")
                                    .and_then(|s| s.parse::<usize>().ok())
                                    .is_some_and(|idx| idx < 80)
                        });
                        if is_broken {
                            ("500 Internal Server Error", r#"{"error":"broken batch"}"#.to_string())
                        } else {
                            let entries: Vec<Value> = dirs
                                .into_iter()
                                .map(|dir| {
                                    let forms = if dir == "/repo/.wt/155" {
                                        json!([{
                                            "id": "form_healthy_155",
                                            "sessionID": "ses_155",
                                            "title": "Healthy trailing form",
                                            "fields": [{"key": "ok", "type": "boolean"}]
                                        }])
                                    } else {
                                        json!([])
                                    };
                                    json!({
                                        "directory": dir,
                                        "status": "ok",
                                        "locations": [{
                                            "location": {"directory": dir},
                                            "permissions": [],
                                            "forms": forms
                                        }]
                                    })
                                })
                                .collect();
                            (
                                "200 OK",
                                json!({"supported": true, "directories": entries}).to_string(),
                            )
                        }
                    } else {
                        ("404 Not Found", r#"{"error":"unexpected"}"#.to_string())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }));
            }
            for worker in workers {
                let _ = worker.join();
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
        assert!(
            !snap.global_complete,
            "failed leading batches must keep global_complete false"
        );
        assert!(
            snap.forms.iter().any(|f| f.id == "form_healthy_155"),
            "failing leading batches must not prevent reaching healthy trailing worktrees"
        );
        assert!(
            snap.attempted_global_directories.len() == 160,
            "all 160 directories must be recorded as attempted"
        );
        assert!(
            snap.scanned_global_directories.len() == 80,
            "only the 80 healthy directories may be recorded as authoritatively scanned"
        );

        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        let _ = handle.join();
    }

    #[test]
    fn reconcile_other_session_form_owner_retires_settled_form_and_preserves_siblings() {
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
                let Some(head) = read_http_head(&mut stream) else {
                    continue;
                };
                let first_line = head.lines().next().unwrap_or("").to_owned();
                recorded_srv.lock().unwrap().push(first_line.clone());
                let (status_line, body) = if first_line.contains("/session/ses_active/form ") {
                    ("200 OK", r#"{"data":[]}"#.to_string())
                } else if first_line.contains("/session/ses_child/form ") {
                    // Settled elsewhere: owner returns an authoritative empty list.
                    ("200 OK", r#"{"data":[]}"#.to_string())
                } else if first_line.contains("/session/ses_deleted/form ") {
                    ("404 Not Found", r#"{"error":"not found"}"#.to_string())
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
        let prior = vec![
            Form {
                id: "form_child".into(),
                title: "Child".into(),
                fields: vec![],
                tool: None,
                infer_websearch: false,
                owner: FormOwner::OtherSession("ses_child".into()),
            },
            Form {
                id: "form_sibling".into(),
                title: "Sibling".into(),
                fields: vec![],
                tool: None,
                infer_websearch: false,
                owner: FormOwner::OtherSession("ses_sibling".into()),
            },
        ];

        // Reconciling a failed reply for `ses_child` reads `/session/ses_child/form` and retires
        // `form_child` while preserving `form_sibling` from an unscanned session.
        let snap = rt
            .block_on(backend.reconcile_form_owner_snapshot(&Action::Cancel(
                "form_child".into(),
                FormOwner::OtherSession("ses_child".into()),
            )))
            .unwrap();
        assert_eq!(snap.scanned_other_sessions, vec!["ses_child".to_string()]);
        let merged = snap.merge_prior(&prior, None);
        assert!(
            !merged.iter().any(|f| f.id == "form_child"),
            "settled OtherSession form must be retired once its owner session confirms empty"
        );
        assert!(
            merged.iter().any(|f| f.id == "form_sibling"),
            "unrelated OtherSession form must be preserved by targeted owner reconciliation"
        );

        // Reconciling a deleted session (HTTP 404) also retires its stale form.
        let snap_404 = rt
            .block_on(backend.reconcile_form_owner_snapshot(&Action::Cancel(
                "form_gone".into(),
                FormOwner::OtherSession("ses_deleted".into()),
            )))
            .unwrap();
        assert_eq!(
            snap_404.scanned_other_sessions,
            vec!["ses_deleted".to_string()]
        );

        let seen_reqs = recorded.lock().unwrap().clone();
        assert!(
            seen_reqs
                .iter()
                .any(|line| line.contains("/session/ses_child/form ")),
            "reconciliation must query /session/ses_child/form directly: {seen_reqs:?}"
        );
        assert!(
            !seen_reqs.iter().any(|line| line.contains("/api/form")),
            "OtherSession reconciliation must not query default global /form: {seen_reqs:?}"
        );

        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        let _ = handle.join();
    }

    #[test]
    fn reconcile_unscoped_global_none_form_retires_on_authoritative_empty_and_fallback_cursor_stops_on_budget()
     {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let handle = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                let Some(head) = read_http_head(&mut stream) else {
                    continue;
                };
                let first_line = head.lines().next().unwrap_or("");
                let (status_line, body) = if first_line.contains("/session/ses_active/form ") {
                    ("200 OK", r#"{"data":[]}"#.to_string())
                } else if first_line.contains("/api/workspaces/ws1/worktrees ") {
                    let trees: Vec<_> = (0..16)
                        .map(|i| json!({"directory": format!("/repo/.wt/{i}")}))
                        .collect();
                    ("200 OK", json!({"worktrees": trees}).to_string())
                } else if first_line.contains("/api/workspaces/ws1/pending-requests?") {
                    ("404 Not Found", r#"{"error":"unsupported"}"#.to_string())
                } else if first_line.contains("/instance/api/form") {
                    if first_line.contains("wt%2F0") || first_line.contains("wt/0") {
                        std::thread::sleep(Duration::from_millis(120));
                    }
                    ("200 OK", r#"{"data":[]}"#.to_string())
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

        // 1. Reconciling a settled `Global(None)` form against an authoritative empty response
        //    with no location header must set `scanned_unscoped_global` and retire the form.
        let prior = vec![Form {
            id: "form_unscoped".into(),
            title: "Unscoped".into(),
            fields: vec![],
            tool: None,
            infer_websearch: false,
            owner: FormOwner::Global(None),
        }];
        let snap = rt
            .block_on(backend.reconcile_form_owner_snapshot(&Action::Cancel(
                "form_unscoped".into(),
                FormOwner::Global(None),
            )))
            .unwrap();
        assert!(snap.scanned_unscoped_global);
        assert!(
            snap.merge_prior(&prior, None).is_empty(),
            "settled Global(None) form must retire on authoritative empty unscoped read"
        );

        // 2. Legacy fallback over 16 worktrees where directory 0 consumes the entire 80ms budget:
        //    only directory 0 is counted as attempted and cursor advances to 1 (never skipping
        //    unqueried directories 1..15 back to 0).
        let snap_budget = rt
            .block_on(
                backend
                    .forms_snapshot_with_budgets(Duration::from_secs(5), Duration::from_millis(80)),
            )
            .unwrap();
        assert!(!snap_budget.global_complete);
        assert_eq!(
            snap_budget.attempted_global_directories,
            vec!["/repo/.wt/0".to_string()],
            "fallback loop must not record directories it never queried after budget expiry"
        );
        assert_eq!(
            backend.client.pending_scan_cursor("ws1"),
            1,
            "fallback cursor must advance only by the queried count (1), never skipping to 0"
        );

        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        let _ = handle.join();
    }

    #[test]
    fn legacy_form_fallback_records_directory_provenance_and_retires_settled_external_form() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let settled = Arc::new(AtomicBool::new(false));
        let settled_srv = settled.clone();
        let handle = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                let Some(head) = read_http_head(&mut stream) else {
                    continue;
                };
                let first_line = head.lines().next().unwrap_or("");
                let (status_line, body) = if first_line.contains("/session/ses_active/form ") {
                    ("200 OK", r#"{"data":[]}"#.to_string())
                } else if first_line.contains("/api/workspaces/ws1/worktrees ") {
                    // 20 worktrees (> 16 legacy fallback window) so every pass is partial.
                    let trees: Vec<_> = (0..20)
                        .map(|i| json!({"directory": format!("/repo/.wt/{i}")}))
                        .collect();
                    ("200 OK", json!({"worktrees": trees}).to_string())
                } else if first_line.contains("/api/workspaces/ws1/pending-requests?") {
                    ("404 Not Found", r#"{"error":"unsupported"}"#.to_string())
                } else if first_line.contains("/instance/api/form") {
                    if !settled_srv.load(Ordering::SeqCst)
                        && (first_line.contains("wt%2F2&")
                            || first_line.contains("wt%2F2 ")
                            || first_line.contains("wt/2 "))
                    {
                        (
                            "200 OK",
                            json!({
                                "data": [{
                                    "id": "frm_wt2",
                                    "sessionID": "ses_other_wt2",
                                    "title": "Confirm wt2",
                                    "fields": [{"key": "ok", "type": "boolean"}]
                                }]
                            })
                            .to_string(),
                        )
                    } else {
                        ("200 OK", r#"{"data":[]}"#.to_string())
                    }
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

        // Pass 1 (dirs 0..16): discovers `frm_wt2` in `/repo/.wt/2` and records directory provenance.
        let pass1 = rt.block_on(backend.forms_snapshot()).unwrap();
        assert!(
            !pass1.global_complete,
            "20 directories must be partial in legacy fallback"
        );
        assert!(
            pass1.forms.iter().any(|f| f.id == "frm_wt2"),
            "pass 1 must discover external session form in /repo/.wt/2"
        );
        assert!(
            pass1
                .external_item_directories
                .iter()
                .any(|(id, dir)| id == "frm_wt2" && dir == "/repo/.wt/2"),
            "legacy fallback must record directory provenance for discovered OtherSession forms: {:?}",
            pass1.external_item_directories
        );
        let mut prior_dirs: std::collections::HashMap<String, String> =
            pass1.external_item_directories.iter().cloned().collect();
        let forms_after_pass1 = pass1.merge_prior_with_dirs(&[], None, &prior_dirs);
        assert!(forms_after_pass1.iter().any(|f| f.id == "frm_wt2"));

        // Settle `frm_wt2` on the server. Pass 2 rotates over dirs 16..20 and 0..12, scanning
        // `/repo/.wt/2` clean while still partial (`global_complete == false`).
        settled.store(true, Ordering::SeqCst);
        let pass2 = rt.block_on(backend.forms_snapshot()).unwrap();
        assert!(!pass2.global_complete);
        assert!(
            pass2
                .scanned_global_directories
                .iter()
                .any(|d| d == "/repo/.wt/2"),
            "rotating pass 2 must scan /repo/.wt/2 clean: {:?}",
            pass2.scanned_global_directories
        );
        for (id, dir) in &pass2.external_item_directories {
            prior_dirs.insert(id.clone(), dir.clone());
        }
        let forms_after_pass2 = pass2.merge_prior_with_dirs(&forms_after_pass1, None, &prior_dirs);
        assert!(
            !forms_after_pass2.iter().any(|f| f.id == "frm_wt2"),
            "settled OtherSession form discovered via legacy fallback must retire once its directory scans clean"
        );

        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        let _ = handle.join();
    }

    #[test]
    fn pending_requests_splits_failed_batch_to_cover_healthy_siblings_in_same_batch() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let handle = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                let Some(head) = read_http_head(&mut stream) else {
                    continue;
                };
                let first_line = head.lines().next().unwrap_or("");
                let (status_line, body) = if first_line.contains("/session/ses_active/form ") {
                    ("200 OK", r#"{"data":[]}"#.to_string())
                } else if first_line.contains("/api/workspaces/ws1/worktrees ") {
                    // 32 short worktrees -> two 16-directory batches ([0..16], [16..32]).
                    let trees: Vec<_> = (0..32)
                        .map(|i| json!({"directory": format!("/repo/.wt/{i}")}))
                        .collect();
                    ("200 OK", json!({"worktrees": trees}).to_string())
                } else if first_line.contains("/api/workspaces/ws1/pending-requests?") {
                    let req_path = first_line.split_whitespace().nth(1).unwrap_or("");
                    let parsed =
                        reqwest::Url::parse(&format!("http://localhost{req_path}")).unwrap();
                    let dirs: Vec<String> = parsed
                        .query_pairs()
                        .filter(|(k, _)| k == "directories")
                        .map(|(_, v)| v.into_owned())
                        .collect();
                    // `/repo/.wt/3` poisons any RPC batch that includes it, simulating an
                    // oversized or broken worktree in the same 16-directory batch as `/repo/.wt/5`.
                    if dirs.iter().any(|d| d == "/repo/.wt/3") {
                        (
                            "500 Internal Server Error",
                            r#"{"error":"batch failed"}"#.to_string(),
                        )
                    } else {
                        let entries: Vec<_> = dirs
                            .iter()
                            .map(|dir| {
                                if dir == "/repo/.wt/5" {
                                    json!({
                                        "directory": dir,
                                        "status": "ok",
                                        "locations": [{
                                            "location": {"directory": dir},
                                            "permissions": [{
                                                "id": "perm_wt5_same_batch",
                                                "sessionID": "ses_wt5",
                                                "action": "bash",
                                                "resources": ["ls"]
                                            }],
                                            "forms": [{
                                                "id": "frm_wt5_same_batch",
                                                "sessionID": "ses_wt5",
                                                "title": "Healthy sibling in failed batch",
                                                "fields": [{"key": "ok", "type": "boolean"}]
                                            }]
                                        }]
                                    })
                                } else {
                                    json!({
                                        "directory": dir,
                                        "status": "ok",
                                        "locations": [{
                                            "location": {"directory": dir},
                                            "permissions": [],
                                            "forms": []
                                        }]
                                    })
                                }
                            })
                            .collect();
                        (
                            "200 OK",
                            json!({"supported": true, "directories": entries}).to_string(),
                        )
                    }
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
        assert!(
            !snap.global_complete,
            "snapshot must remain incomplete while /repo/.wt/3 fails"
        );
        assert!(
            snap.forms.iter().any(|f| f.id == "frm_wt5_same_batch"),
            "splitting the failed batch must discover forms from healthy sibling /repo/.wt/5 in the same batch"
        );
        assert!(
            snap.external_permissions
                .iter()
                .any(|p| p.id == "perm_wt5_same_batch"),
            "splitting the failed batch must discover permissions from healthy sibling /repo/.wt/5 in the same batch"
        );
        assert!(
            snap.scanned_global_directories
                .iter()
                .any(|d| d == "/repo/.wt/5"),
            "healthy sibling /repo/.wt/5 must be recorded as authoritatively scanned"
        );
        assert!(
            !snap
                .scanned_global_directories
                .iter()
                .any(|d| d == "/repo/.wt/3"),
            "poison worktree /repo/.wt/3 must NOT be marked scanned"
        );

        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        let _ = handle.join();
    }

    #[test]
    fn pending_requests_depth_first_reaches_singletons_and_carries_splits_across_sweeps() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let seen_batch_sizes = Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
        let sizes_srv = seen_batch_sizes.clone();
        let handle = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                let Some(head) = read_http_head(&mut stream) else {
                    continue;
                };
                let first_line = head.lines().next().unwrap_or("");
                let (status_line, body) = if first_line.contains("/session/ses_active/form ") {
                    ("200 OK", r#"{"data":[]}"#.to_string())
                } else if first_line.contains("/api/workspaces/ws1/worktrees ") {
                    // 32 directories -> two 16-directory batches initially.
                    let trees: Vec<_> = (0..32)
                        .map(|i| json!({"directory": format!("/repo/.wt/{i}")}))
                        .collect();
                    ("200 OK", json!({"worktrees": trees}).to_string())
                } else if first_line.contains("/api/workspaces/ws1/pending-requests?") {
                    let req_path = first_line.split_whitespace().nth(1).unwrap_or("");
                    let parsed =
                        reqwest::Url::parse(&format!("http://localhost{req_path}")).unwrap();
                    let dirs: Vec<String> = parsed
                        .query_pairs()
                        .filter(|(k, _)| k == "directories")
                        .map(|(_, v)| v.into_owned())
                        .collect();
                    sizes_srv.lock().unwrap().push(dirs.len());
                    // Simulate a 4 MiB aggregate payload limit: every multi-directory batch
                    // (16, 8, 4, 2) fails, while singleton directory reads succeed!
                    if dirs.len() > 1 {
                        (
                            "500 Internal Server Error",
                            r#"{"error":"payload exceeds 4 MiB"}"#.to_string(),
                        )
                    } else {
                        let dir = &dirs[0];
                        let forms = if dir == "/repo/.wt/1" || dir == "/repo/.wt/31" {
                            json!([{
                                "id": format!("frm_{}", dir.rsplit('/').next().unwrap()),
                                "sessionID": format!("ses_{}", dir.rsplit('/').next().unwrap()),
                                "title": "Singleton form",
                                "fields": [{"key": "ok", "type": "boolean"}]
                            }])
                        } else {
                            json!([])
                        };
                        let entry = json!({
                            "directory": dir,
                            "status": "ok",
                            "locations": [{
                                "location": {"directory": dir},
                                "permissions": [],
                                "forms": forms
                            }]
                        });
                        (
                            "200 OK",
                            json!({"supported": true, "directories": [entry]}).to_string(),
                        )
                    }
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

        // 1. Depth-first splitting drills 16 -> 8 -> 4 -> 2 -> 1, learns singleton batching,
        //    and covers all 32 readable worktrees without repeating doomed 16-dir batches.
        let snap = rt.block_on(backend.forms_snapshot()).unwrap();
        assert!(
            snap.global_complete,
            "depth-first splitting must reach singletons and complete all 32 readable worktrees"
        );
        assert!(snap.forms.iter().any(|f| f.id == "frm_1"));
        assert!(snap.forms.iter().any(|f| f.id == "frm_31"));
        let sizes = seen_batch_sizes.lock().unwrap().clone();
        let multi_16 = sizes.iter().filter(|&&n| n == 16).count();
        assert_eq!(
            multi_16, 1,
            "after learning singleton batch size from batch 0, must NOT retry 16-dir batches: {sizes:?}"
        );

        // 2. Carried-forward unfinished splits resume from smaller sub-batches on the next sweep
        //    instead of restarting at 16-directory batches.
        seen_batch_sizes.lock().unwrap().clear();
        backend.client.set_pending_scan_state(
            "ws1",
            crate::http::PendingScanState {
                cursor: 0,
                pending_splits: vec![
                    vec!["/repo/.wt/0".into(), "/repo/.wt/1".into()],
                    vec!["/repo/.wt/2".into(), "/repo/.wt/3".into()],
                ],
                max_batch_size: Some(1),
            },
        );
        let carried = rt.block_on(backend.forms_snapshot()).unwrap();
        assert!(carried.global_complete);
        assert!(carried.forms.iter().any(|f| f.id == "frm_1"));
        assert!(carried.forms.iter().any(|f| f.id == "frm_31"));
        let carried_sizes = seen_batch_sizes.lock().unwrap().clone();
        assert!(
            carried_sizes.iter().all(|&n| n == 1),
            "carried split state with max_batch_size=1 must immediately issue singleton reads: {carried_sizes:?}"
        );

        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        let _ = handle.join();
    }

    #[test]
    fn legacy_form_fallback_preserves_cursor_across_repeated_unsupported_probes() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let handle = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                let Some(head) = read_http_head(&mut stream) else {
                    continue;
                };
                let first_line = head.lines().next().unwrap_or("");
                let (status_line, body) = if first_line.contains("/session/ses_active/form ") {
                    ("200 OK", r#"{"data":[]}"#.to_string())
                } else if first_line.contains("/api/workspaces/ws1/worktrees ") {
                    // 20 directories: exceeds the 16-dir legacy fallback window per sweep.
                    let trees: Vec<_> = (0..20)
                        .map(|i| json!({"directory": format!("/repo/.wt/{i}")}))
                        .collect();
                    ("200 OK", json!({"worktrees": trees}).to_string())
                } else if first_line.contains("/api/workspaces/ws1/pending-requests?") {
                    // Legacy server returns 404 on every sweep's probe.
                    ("404 Not Found", r#"{"error":"not found"}"#.to_string())
                } else if first_line.contains("/api/form?") {
                    let req_path = first_line.split_whitespace().nth(1).unwrap_or("");
                    let parsed =
                        reqwest::Url::parse(&format!("http://localhost{req_path}")).unwrap();
                    let dir = parsed
                        .query_pairs()
                        .find(|(k, _)| k == "location[directory]")
                        .map(|(_, v)| v.into_owned())
                        .unwrap_or_default();
                    let forms = if dir == "/repo/.wt/18" {
                        json!([{
                            "id": "frm_wt18",
                            "sessionID": "ses_wt18",
                            "title": "Late legacy form",
                            "fields": [{"key": "ok", "type": "boolean"}]
                        }])
                    } else {
                        json!([])
                    };
                    ("200 OK", json!({"data": forms}).to_string())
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

        // Pass 1 covers the first 16 worktrees and saves cursor = 16.
        let snap1 = rt.block_on(backend.forms_snapshot()).unwrap();
        assert!(!snap1.global_complete);
        assert_eq!(backend.client.pending_scan_cursor("ws1"), 16);

        // Pass 2 probes /pending-requests -> 404 again, MUST keep cursor = 16, and reach /repo/.wt/18!
        let snap2 = rt.block_on(backend.forms_snapshot()).unwrap();
        assert!(
            snap2.forms.iter().any(|f| f.id == "frm_wt18"),
            "repeated 404 /pending-requests probe must NOT wipe legacy /form fallback cursor: {:?}",
            snap2.scanned_global_directories
        );

        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        let _ = handle.join();
    }

    #[test]
    fn pending_requests_caps_hanging_leading_batch_so_healthy_trailing_worktrees_are_not_starved() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let handle = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                // Handle each connection on its own thread so a hanging batch does not block
                // subsequent healthy batches on the test server.
                std::thread::spawn(move || {
                    let Some(head) = read_http_head(&mut stream) else {
                        return;
                    };
                    let first_line = head.lines().next().unwrap_or("");
                    let (status_line, body) = if first_line.contains("/session/ses_active/form ") {
                        ("200 OK", r#"{"data":[]}"#.to_string())
                    } else if first_line.contains("/api/workspaces/ws1/worktrees ") {
                        // 32 directories -> batch 0 (`0..16`, hangs) + batch 1 (`16..32`, healthy).
                        let trees: Vec<_> = (0..32)
                            .map(|i| json!({"directory": format!("/repo/.wt/{i}")}))
                            .collect();
                        ("200 OK", json!({"worktrees": trees}).to_string())
                    } else if first_line.contains("/api/workspaces/ws1/pending-requests?") {
                        let req_path = first_line.split_whitespace().nth(1).unwrap_or("");
                        let parsed =
                            reqwest::Url::parse(&format!("http://localhost{req_path}")).unwrap();
                        let dirs: Vec<String> = parsed
                            .query_pairs()
                            .filter(|(k, _)| k == "directories")
                            .map(|(_, v)| v.into_owned())
                            .collect();
                        // Any batch touching `0..16` stalls longer than the entire sweep budget.
                        let touches_slow = dirs.iter().any(|d| {
                            d.rsplit('/')
                                .next()
                                .and_then(|n| n.parse::<usize>().ok())
                                .is_some_and(|idx| idx < 16)
                        });
                        if touches_slow {
                            std::thread::sleep(Duration::from_millis(1600));
                        }
                        let entries: Vec<_> = dirs
                            .iter()
                            .map(|dir| {
                                let forms = if dir == "/repo/.wt/20" {
                                    json!([{
                                        "id": "frm_wt20",
                                        "sessionID": "ses_wt20",
                                        "title": "Healthy trailing form",
                                        "fields": [{"key": "ok", "type": "boolean"}]
                                    }])
                                } else {
                                    json!([])
                                };
                                json!({
                                    "directory": dir,
                                    "status": "ok",
                                    "locations": [{
                                        "location": {"directory": dir},
                                        "permissions": [],
                                        "forms": forms
                                    }]
                                })
                            })
                            .collect();
                        (
                            "200 OK",
                            json!({"supported": true, "directories": entries}).to_string(),
                        )
                    } else {
                        ("404 Not Found", r#"{"error":"unexpected"}"#.to_string())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                });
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

        // Sweep 1: leading batch `0..16` hits the per-batch cap (1/3 of 1200ms = 400ms),
        // defers splitting while fresh batches remain, and immediately reaches `16..32`!
        let snap1 = rt
            .block_on(
                backend.forms_snapshot_with_budgets(
                    Duration::from_secs(5),
                    Duration::from_millis(1200),
                ),
            )
            .unwrap();
        assert!(
            snap1.forms.iter().any(|f| f.id == "frm_wt20"),
            "hanging leading batch must be capped so healthy trailing worktrees are discovered on sweep 1"
        );

        // Sweep 2 (with carried splits from `0..16`): interleaving carried splits with fresh
        // batches ensures healthy `16..32` is STILL discovered even while `0..16` keeps hanging.
        let snap2 = rt
            .block_on(
                backend.forms_snapshot_with_budgets(
                    Duration::from_secs(5),
                    Duration::from_millis(1200),
                ),
            )
            .unwrap();
        assert!(
            snap2.forms.iter().any(|f| f.id == "frm_wt20"),
            "carried splits from a persistently hanging batch must not starve healthy trailing worktrees on sweep 2"
        );

        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        let _ = handle.join();
    }
}
