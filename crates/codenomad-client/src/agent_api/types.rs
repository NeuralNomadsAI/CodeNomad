use crate::history::{Result, valid_id};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::Arc;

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
    pub can_save: bool,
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

pub(super) fn encode_uri_component(input: &str) -> String {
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

pub(super) fn target(message: &Value, call: &Value) -> Option<ToolSource> {
    let id = |value: &Value| value.as_str().filter(|id| valid_id(id)).map(str::to_owned);
    Some(ToolSource {
        message: id(message)?,
        call: id(call)?,
    })
}

pub(super) fn tool_source(row: &Value) -> Option<ToolSource> {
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

pub(super) fn push_scanned_directory(scanned: &mut Vec<String>, directory: &str) {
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
pub(super) fn root_directory(session: &Value, id: &str) -> Option<String> {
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
