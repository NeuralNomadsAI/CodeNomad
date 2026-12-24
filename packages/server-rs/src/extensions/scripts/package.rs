//! Panel script package model, manifest/file validation, ZIP unpacking, and OpenCode agents lease formatting.

use std::{
    collections::BTreeMap,
    io::{Cursor, Read},
    sync::LazyLock,
};

use axum::http::StatusCode as Status;
use base64::{Engine, engine::general_purpose::STANDARD};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::super::{Failure, INVALID, LIMIT, Manifest, UNAVAILABLE, ZIP_LIMIT, digest, valid_fields};
use crate::App;

pub(in crate::extensions) const MODULES: usize = 16;
pub(in crate::extensions) const MANIFEST: Failure = (Status::BAD_REQUEST, "manifest");
const PERMISSIONS: [&str; 16] = [
    "session.context",
    "session.images.read",
    "session.images.prompts",
    "composer.prefill",
    "images.conversation",
    AGENTS,
    "panel.preferences",
    "panel.clipboard",
    "panel.links",
    "repository.workItems.read",
    "repository.worktrees.read",
    "repository.worktrees.write",
    "panel.notes",
    "integration.viewport",
    "plugin.data",
    "plugin.actions",
];
const ENTRIES: [&str; 4] = ["init.js", "init.ts", "init.tsx", "init.jsx"];
pub(in crate::extensions) static MODULE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9_-]{0,39}\.(?:js|ts|jsx|tsx|json)$").unwrap());
/// While enabled, the package's OpenCode agents and skills are added to OpenCode.
pub(in crate::extensions) const AGENTS: &str = "opencode.agents";
/// What a package holding `AGENTS` carries for OpenCode: agents, skills and their notices.
pub(in crate::extensions) static OPENCODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^opencode/(?:agents/[a-z][a-z0-9-]{0,39}\.md|skills/[a-z][a-z0-9-]{0,63}/SKILL\.md|[A-Za-z0-9][A-Za-z0-9._-]{0,63}\.(?:md|txt))$",
    )
    .unwrap()
});
/// The lease `extension-agents.ts` reads at most this much of.
const AGENTS_LEASE_LIMIT: usize = 1024 * 1024 - 64;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::extensions) struct Record {
    pub(in crate::extensions) manifest: Manifest,
    pub(in crate::extensions) files: BTreeMap<String, String>,
    pub(in crate::extensions) digest: String,
    pub(in crate::extensions) enabled: bool,
    #[serde(default)]
    pub(in crate::extensions) preferences: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::extensions) plugin_id: Option<String>,
}

impl Record {
    pub(in crate::extensions) fn effective_plugin_id(&self) -> &str {
        self.plugin_id.as_deref().unwrap_or(&self.manifest.id)
    }
}

pub(in crate::extensions) fn valid_manifest(m: &Manifest) -> bool {
    let unique = m.permissions.iter().enumerate().all(|(i, p)| !m.permissions[..i].contains(p));
    m.api_version == 1
        && unique
        && m.permissions.iter().any(|p| p == "session.context")
        && m.permissions.iter().all(|p| PERMISSIONS.contains(&p.as_str()))
        && (!m.permissions.iter().any(|p| p == "session.images.prompts")
            || m.permissions.iter().any(|p| p == "session.images.read"))
        && (!m.permissions.iter().any(|p| p == "repository.worktrees.read")
            || m.permissions.iter().any(|p| p == "repository.workItems.read"))
        && (!m.permissions.iter().any(|p| p == "repository.worktrees.write")
            || m.permissions.iter().any(|p| p == "repository.worktrees.read"))
        && valid_fields(m)
}

/// The central directory's own entry count: `ZipArchive` indexes by name and folds duplicates.
fn central_entries(bytes: &[u8], start: u64) -> Option<usize> {
    let mut offset = usize::try_from(start).ok().filter(|offset| *offset <= bytes.len())?;
    let mut count = 0;
    while bytes.get(offset..offset + 4)? == b"PK\x01\x02" {
        let head = bytes.get(offset..offset + 46)?;
        offset +=
            46 + [28, 30, 32].iter().map(|i| u16::from_le_bytes([head[*i], head[*i + 1]]) as usize).sum::<usize>();
        count += 1;
    }
    bytes.get(offset..offset + 4).filter(|end| *end == b"PK\x05\x06").map(|_| count)
}

pub(super) fn archive(bytes: Vec<u8>) -> Result<Record, Failure> {
    if bytes.len() > ZIP_LIMIT {
        return Err(LIMIT);
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(&bytes)).map_err(|_| INVALID)?;
    if !(2..=MODULES + 1).contains(&zip.len())
        || central_entries(&bytes, zip.central_directory_start()) != Some(zip.len())
    {
        return Err(INVALID);
    }
    let (mut manifest, mut files, mut total) = (None, BTreeMap::new(), 0);
    for index in 0..zip.len() {
        let entry = zip.by_index(index).map_err(|_| INVALID)?;
        let name = String::from_utf8(entry.name_raw().to_vec()).map_err(|_| INVALID)?;
        let limit = if name == "manifest.json" { 4096 } else { ZIP_LIMIT - total };
        if (name != "manifest.json" && !MODULE.is_match(&name) && !OPENCODE.is_match(&name))
            || entry.encrypted()
            || !entry.is_file()
            || entry.unix_mode().is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err(INVALID);
        }
        if entry.size() > limit as u64 {
            return Err(LIMIT);
        }
        let (mut contents, declared) = (Vec::new(), entry.size());
        entry.take(limit as u64 + 1).read_to_end(&mut contents).map_err(|_| INVALID)?;
        total += contents.len();
        if contents.len() > limit || total > ZIP_LIMIT {
            return Err(LIMIT);
        }
        if contents.len() as u64 != declared {
            return Err(INVALID);
        }
        let text = String::from_utf8(contents).map_err(|_| if name == "manifest.json" { MANIFEST } else { INVALID })?;
        if name == "manifest.json" {
            manifest = Some(text);
        } else {
            files.insert(name, text);
        }
    }
    let mut manifest: Manifest = serde_json::from_str(&manifest.ok_or(MANIFEST)?).map_err(|_| MANIFEST)?;
    manifest.name = manifest.name.trim().into();
    manifest.author = manifest.author.trim().into();
    manifest.license = manifest.license.trim().into();
    if !valid_manifest(&manifest) {
        return Err(MANIFEST);
    }
    if !valid_files(&manifest, &files) {
        return Err(INVALID);
    }
    Ok(Record {
        manifest,
        files,
        digest: format!("{:x}", Sha256::digest(&bytes)),
        enabled: false,
        preferences: json!({}),
        plugin_id: None,
    })
}

pub(super) async fn parse(app: &App, bytes: Vec<u8>) -> Result<Record, Failure> {
    let permit = app.extension_jobs.clone().try_acquire_owned().map_err(|_| UNAVAILABLE)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        archive(bytes)
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}

pub(super) fn decode(value: String) -> Result<Vec<u8>, Failure> {
    if value.len() > ZIP_LIMIT.div_ceil(3) * 4 {
        return Err(LIMIT);
    }
    STANDARD.decode(value).map_err(|_| INVALID)
}

fn has_entry(files: &BTreeMap<String, String>) -> bool {
    let mut found = None;
    for entry in ENTRIES {
        if files.contains_key(entry) {
            if found.is_some() {
                return false;
            }
            found = Some(entry);
        }
    }
    found.is_some_and(|entry| files.get(entry).is_some_and(|text| !text.trim().is_empty()))
}

/// One entry module among script modules, and OpenCode files exactly when `AGENTS` is held:
/// then at least one agent or skill.
pub(in crate::extensions) fn valid_files(manifest: &Manifest, files: &BTreeMap<String, String>) -> bool {
    let agents = manifest.permissions.iter().any(|p| p == AGENTS);
    has_entry(files)
        && files.keys().all(|name| MODULE.is_match(name) || agents && OPENCODE.is_match(name))
        && (!agents || files.keys().any(|name| agent_path(name).is_some()))
}

/// An agent or skill file's path under `opencode/`, as the lease names it.
fn agent_path(name: &str) -> Option<&str> {
    name.strip_prefix("opencode/").filter(|path| path.starts_with("agents/") || path.starts_with("skills/"))
}

/// Whether the store would run `record` once stored (an unrunnable one would hide the panel it replaces).
pub(in crate::extensions) fn runnable(record: &Record) -> bool {
    valid_manifest(&record.manifest)
        && digest(&record.digest)
        && valid_files(&record.manifest, &record.files)
        && record.plugin_id.as_deref().is_none_or(super::super::script_plugin_data::valid_plugin_id)
}

/// The session-pruning lease content carrying the agent and skill files of every enabled package
/// holding `AGENTS` (`extension-agents.ts`), in store order: the first file of a path wins, and a
/// package that would overflow the lease is left out. No such package, or an unreadable store: empty.
pub(super) fn agents_lease_for(rows: &[Record]) -> String {
    let files = agent_files_for(rows);
    if files.is_empty() { String::new() } else { lease(&files) }
}

fn lease(files: &serde_json::Map<String, Value>) -> String {
    json!({"version":1,"opencode":files}).to_string()
}

/// The files of `agents_lease_for`, by path under `opencode/`.
pub(super) fn agent_files_for(rows: &[Record]) -> serde_json::Map<String, Value> {
    let mut files = serde_json::Map::new();
    for row in rows {
        if !row.enabled || !row.manifest.permissions.iter().any(|p| p == AGENTS) {
            continue;
        }
        let mut next = files.clone();
        for (name, text) in &row.files {
            if let Some(path) = agent_path(name) {
                next.entry(path.to_owned()).or_insert_with(|| Value::String(text.clone()));
            }
        }
        if lease(&next).len() <= AGENTS_LEASE_LIMIT {
            files = next;
        }
    }
    files
}
