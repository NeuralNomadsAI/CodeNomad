//! Panel script package model, manifest/file validation, ZIP unpacking, and OpenCode agents lease formatting.

use std::{
    collections::BTreeMap,
    io::{Cursor, Read},
};

use axum::http::StatusCode as Status;
use base64::{Engine, engine::general_purpose::STANDARD};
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
pub(in crate::extensions) fn is_module_name(name: &str) -> bool {
    let Some((stem, ext)) = name.split_once('.') else { return false };
    let bytes = stem.as_bytes();
    matches!(ext, "js" | "ts" | "jsx" | "tsx" | "json")
        && (1..=40).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..].iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

fn is_slug(value: &str, max_len: usize) -> bool {
    let bytes = value.as_bytes();
    (1..=max_len).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..].iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// While enabled, the package's OpenCode agents and skills are added to OpenCode.
pub(in crate::extensions) const AGENTS: &str = "opencode.agents";
/// What a package holding `AGENTS` carries for OpenCode: agents, skills and their notices.
pub(in crate::extensions) fn is_opencode_file(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("opencode/") else { return false };
    if let Some(agent) = rest.strip_prefix("agents/") {
        return agent.strip_suffix(".md").is_some_and(|slug| is_slug(slug, 40));
    }
    if let Some(skill) = rest.strip_prefix("skills/") {
        return skill.strip_suffix("/SKILL.md").is_some_and(|slug| is_slug(slug, 64));
    }
    let Some((stem, ext)) = rest.rsplit_once('.') else { return false };
    let bytes = stem.as_bytes();
    matches!(ext, "md" | "txt")
        && (1..=64).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes[1..].iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}
/// The lease `extension-agents.ts` reads at most this much of.
const AGENTS_LIMIT: usize = 1024 * 1024 - 64;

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
        if (name != "manifest.json" && !is_module_name(&name) && !is_opencode_file(&name))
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
        && files.keys().all(|name| is_module_name(name) || agents && is_opencode_file(name))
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

/// The agent and skill files of every enabled package holding `AGENTS`, by path under `opencode/`, in store order:
/// the first file of a path wins, and a package that would overflow the limit is left out.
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
        if Value::Object(next.clone()).to_string().len() <= AGENTS_LIMIT {
            files = next;
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::{is_module_name, is_opencode_file};

    #[test]
    fn module_and_opencode_paths_match_reference_boundaries() {
        let s40 = "a".repeat(40);
        let s41 = "a".repeat(41);
        let s64 = "a".repeat(64);
        let s65 = "a".repeat(65);
        let mod_max = format!("{s40}.ts");
        let mod_over = format!("{s41}.js");
        for valid in ["a.js", "init_1-a.tsx", "data.json", mod_max.as_str()] {
            assert!(is_module_name(valid), "module {valid:?} should match");
        }
        for invalid in ["", ".js", "A.js", "a.b.js", "a.mjs", mod_over.as_str(), "a.js\n"] {
            assert!(!is_module_name(invalid), "module {invalid:?} should not match");
        }
        let doc_max = format!("opencode/{s64}.md");
        let doc_over = format!("opencode/{s65}.md");
        let agent_max = format!("opencode/agents/{s40}.md");
        let agent_over = format!("opencode/agents/{s41}.md");
        let skill_max = format!("opencode/skills/{s64}/SKILL.md");
        let skill_over = format!("opencode/skills/{s65}/SKILL.md");
        for valid in [
            "opencode/README.v1.md",
            "opencode/a.md.md",
            "opencode/NOTICE.txt",
            doc_max.as_str(),
            agent_max.as_str(),
            skill_max.as_str(),
        ] {
            assert!(is_opencode_file(valid), "opencode {valid:?} should match");
        }
        for invalid in [
            "",
            "README.md",
            "opencode/.md",
            "opencode/a.js",
            "opencode/agents/bad_name.md",
            "opencode/agents/foo.txt",
            "opencode/agents/a.md.md",
            agent_over.as_str(),
            "opencode/skills/a/b/SKILL.md",
            skill_over.as_str(),
            doc_over.as_str(),
            "opencode/README.md\n",
        ] {
            assert!(!is_opencode_file(invalid), "opencode {invalid:?} should not match");
        }
    }
}
