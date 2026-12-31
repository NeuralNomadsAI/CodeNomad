//! Read the published Solid snapshot without joining its ownership or publication protocol.
use super::{
    FILE_WRAP_KEY, MAX_DRAFT, MAX_DRAFTS, MAX_TABS, NO_SESSION_DRAFT_ID, Snapshot, Tab, Workspace,
    draft_id, encode_for_save, integer, is_recovered_draft_id, normalize_project_name,
    panel_layout, safe_key, snapshot_string_units,
};
use crate::composer::{draft::MAX_PARTS, draft_storage::SavedParts};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use codenomad_client::{absolute_server_path, speech::sha256_bytes_hex};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

const ROOT_LIMIT: u64 = 32 * 1024 * 1024;
const PART_LIMIT: u64 = 1024 * 1024;
const GRAPH_LIMIT: u64 = 256 * PART_LIMIT;
const MAX_KEYS: usize = 4096;

pub(super) fn load(sources: &[PathBuf]) -> Option<Vec<u8>> {
    // Both shared files are authoritative, including an explicit restore disable.
    let (shared, app_legacy) = sources.split_at(sources.len().min(2));
    let current = || shared.iter().find(|path| !missing(path));
    if let Some(path) = current() {
        return read_stable(path, decode_snapshot).map(|(_, bytes)| bytes);
    }
    let legacy = app_legacy
        .iter()
        .filter_map(|path| read_stable(path, decode_legacy))
        .collect::<Vec<_>>();
    match current() {
        Some(path) => read_stable(path, decode_snapshot).map(|(_, bytes)| bytes),
        None => legacy
            .into_iter()
            .collect::<Option<Vec<_>>>()?
            .into_iter()
            .max_by_key(|(saved_at, _)| *saved_at)
            .map(|(_, bytes)| bytes),
    }
}

// A recognized disable or an unsupported version fences the app-specific legacy migration.
fn decode_legacy(path: &Path, bytes: &[u8]) -> Option<Option<(u64, Vec<u8>)>> {
    let state: Value = serde_json::from_slice(bytes).ok()?;
    let version = state["version"].as_u64()?;
    if version > 1 || (version == 1 && state["restoreEnabled"] == false) {
        return Some(None);
    }
    decode_snapshot(path, bytes).map(Some)
}

fn missing(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(error) if error.kind() == ErrorKind::NotFound)
}

fn read_stable<T>(path: &Path, mut decode: impl FnMut(&Path, &[u8]) -> Option<T>) -> Option<T> {
    // Tauri may publish another root and collect the old partitions while this reader is open.
    // Accept a degraded graph only from a root that stayed published through the read.
    plain_directories(path.parent()?).then_some(())?;
    let mut before = read(path, ROOT_LIMIT)?;
    for _ in 0..2 {
        let result = decode(path, &before);
        plain_directories(path.parent()?).then_some(())?;
        let after = read(path, ROOT_LIMIT)?;
        if after == before {
            return result;
        }
        before = after;
    }
    None
}

fn decode_snapshot(path: &Path, bytes: &[u8]) -> Option<(u64, Vec<u8>)> {
    let envelope: Value = serde_json::from_slice(bytes).ok()?;
    let version = envelope["version"].as_u64()?;
    let partitions = path.parent()?.join("partitions");
    if matches!(version, 1 | 2) {
        return import_record(&envelope, version, &partitions);
    }
    if version != 3 {
        return None;
    }
    let active = envelope["activeWindowId"].as_str()?;
    let order = envelope["windowOrder"].as_array()?;
    let windows = envelope["windows"].as_object()?;
    let ids = order
        .iter()
        .map(Value::as_str)
        .collect::<Option<BTreeSet<_>>>()?;
    if order.len() > 16
        || ids.len() != order.len()
        || windows.len() != ids.len()
        || !ids.contains(active)
        || !windows.keys().all(|id| ids.contains(id.as_str()))
    {
        return None;
    }
    // Rune opens one workspace window. Use Tauri's active window, or the latest
    // valid saved window when the active one has no recoverable state.
    let import = |id| import_record(windows.get(id)?, version, &partitions);
    import(active).or_else(|| {
        order
            .iter()
            .filter_map(Value::as_str)
            .filter(|id| *id != active)
            .filter_map(import)
            .max_by_key(|(saved_at, _)| *saved_at)
    })
}

fn import_record(record: &Value, version: u64, partitions: &Path) -> Option<(u64, Vec<u8>)> {
    match (version, record.get("restoreEnabled")) {
        (_, Some(Value::Bool(true))) | (1, None) => {}
        _ => return None,
    }
    let root = record.get("snapshot")?;
    if serde_json::to_vec(root).ok()?.len() > PART_LIMIT as usize {
        return None;
    }
    integer(root.get("revision")).ok()?;
    let saved_at = integer(root.get("savedAt")).ok()?;
    let layout = root["layout"].as_object()?;
    let protocol = record.get(if version == 2 {
        "protocolVersion"
    } else {
        "partitionProtocolVersion"
    });
    let (session, mut graph) = match root.get("version") {
        Some(v) if v.as_u64() == Some(2) && version != 1 => {
            if protocol?.as_u64()? != 1 || record.get("partitionKeys")? != &root["partitionKeys"] {
                return None;
            }
            if let Some(extensions) = root.get("extensions")
                && !extensions.as_array()?.iter().all(|extension| {
                    matches!(
                        extension.as_str(),
                        Some("outline-index-v1" | "session-catalog-v1")
                    )
                })
            {
                return None;
            }
            let mut graph = Graph::new(partitions, &root["partitionKeys"])?;
            let manifest = graph.read(root["sessionPartition"].as_str()?)?;
            if manifest["format"].as_u64()? != 2 {
                return None;
            }
            (manifest.get("session")?.clone(), Some(graph))
        }
        v if (v.is_none() || v.and_then(Value::as_u64) == Some(1))
            && version != 2
            && protocol.is_none()
            && record.get("partitionKeys").is_none() =>
        {
            (root.get("session")?.clone(), None)
        }
        _ => return None,
    };
    let (tabs, active) = if session.is_null() {
        (Vec::new(), None)
    } else {
        let raw_tabs = session["tabs"].as_array()?;
        let index = session["activeTabIndex"].as_i64()?;
        if raw_tabs.len() > MAX_TABS
            || (raw_tabs.is_empty() && index != -1)
            || (!raw_tabs.is_empty() && !(0..raw_tabs.len() as i64).contains(&index))
        {
            return None;
        }
        let tabs = raw_tabs
            .iter()
            .map(|tab| import_tab(tab, graph.as_mut()))
            .collect::<Option<Vec<_>>>()?;
        (tabs, usize::try_from(index).ok())
    };
    if graph.is_some_and(|graph| graph.declared != graph.keys) {
        return None;
    }
    let snapshot = Snapshot {
        revision: 1,
        saved_at,
        panel_widths: panel_layout::widths_from_layout_map(layout),
        file_wrap: match layout.get(FILE_WRAP_KEY).and_then(Value::as_str) {
            Some("on") => Some(true),
            Some("off") => Some(false),
            _ => None,
        },
        tabs,
        active,
    };
    snapshot_string_units(&snapshot).ok()?;
    let (bytes, _) = encode_for_save(&snapshot).ok()?;
    Some((saved_at, bytes))
}

fn import_tab(tab: &Value, mut graph: Option<&mut Graph<'_>>) -> Option<Tab> {
    match tab.get("kind").or_else(|| tab.get("type"))?.as_str()? {
        "blank" => return Some(Tab::Blank),
        "sidecar" => return Some(Tab::SideCar(tab["sidecarId"].as_str()?.to_owned())),
        "workspace" | "instance" => {}
        _ => return None,
    }
    let folder = tab["folder"].as_str()?;
    if !absolute_server_path(folder) || folder.contains('\0') {
        return None;
    }
    let text = |name| tab.get(name).and_then(Value::as_str);
    let backend_id = match tab.get("backendId") {
        None => None,
        Some(value) => {
            let id = value.as_str()?;
            if !safe_key(id)
                || id.is_empty()
                || id.len() > 64
                || !id.bytes().all(super::id_character)
            {
                return None;
            }
            (id != "local").then(|| id.to_owned())
        }
    };
    if backend_id.is_none()
        && (tab.get("serverId").is_some() || text("workspaceId").is_some_and(|id| id.contains('~')))
    {
        return None;
    }
    let server_id = backend_id
        .as_ref()
        .and_then(|_| text("serverId"))
        .map(str::to_owned);
    let document = match &mut graph {
        Some(graph) => graph.read(tab["workspacePartition"].as_str()?)?,
        None => Value::Null,
    };
    let state = if graph.is_some() { &document } else { tab };
    let session_id = |field| {
        state
            .get(field)
            .and_then(Value::as_str)
            .filter(|id| {
                codenomad_client::history::valid_id(id)
                    && safe_key(id)
                    && !id.starts_with("ses_cn_schedule_")
            })
            .map(str::to_owned)
    };
    let parent = session_id("activeParentSessionId");
    let active_session_id = session_id("activeSessionId").or_else(|| parent.clone());
    let restore_parent_session = parent.filter(|parent| Some(parent) != active_session_id.as_ref());
    let occurrence = match tab.get("occurrence") {
        Some(value) => value.as_u64()?,
        None => 0,
    };
    let mut workspace = Workspace {
        folder: folder.into(),
        backend_id,
        server_id,
        project_name: text("projectName").and_then(normalize_project_name),
        occurrence,
        workspace_id: text("workspaceId").map(str::to_owned),
        active_session_id,
        temporary: false,
        drafts: BTreeMap::new(),
        attachment_drafts: BTreeSet::new(),
        attachment_parts: BTreeMap::new(),
        view: super::ViewState {
            restore_parent_session,
            ..Default::default()
        },
    };
    if let Some(graph) = graph {
        let format = state["format"].as_u64()?;
        if !matches!(format, 1 | 2) {
            return None;
        }
        if let Some(keys) = state.get("catalogPartitions") {
            for key in keys.as_array()? {
                graph.declare(key.as_str()?)?;
            }
        }
        let mut attachments = Vec::new();
        for (id, reference) in state["sessions"].as_object()? {
            let key = if format == 1 {
                reference.as_str()?
            } else {
                let key = reference["documentPartition"].as_str()?;
                let keys = key_set(&reference["partitionKeys"])?;
                if !keys.contains(key) {
                    return None;
                }
                for key in &keys {
                    graph.declare(key)?;
                }
                key
            };
            graph.declare(key)?;
            let Some(leaf) = graph.read(key) else {
                continue;
            };
            let Some(leaf_format @ (1 | 2)) = leaf["format"].as_u64() else {
                continue;
            };
            add_draft(&mut workspace, id, leaf.get("draft"))?;
            if leaf.get("attachments").is_some() {
                attachments.push((id, key, leaf_format, reference));
            }
        }
        attachments.sort_by_key(|(id, ..)| attachment_rank(&workspace, id));
        for (id, key, leaf_format, reference) in attachments {
            let leaf = graph.read(key)?;
            let parts = leaf.get("attachments")?;
            let keys = key_set(&reference["partitionKeys"]);
            add_parts(&mut workspace, id, parts, |source| {
                if leaf_format == 1 {
                    return source["value"].as_str().map(str::to_owned);
                }
                graph.pasted_text(source, keys.as_ref()?)
            })?;
        }
    } else {
        if let Some(drafts) = state.get("drafts") {
            for (id, draft) in drafts.as_object()? {
                add_draft(&mut workspace, id, Some(draft))?;
            }
        }
        if let Some(attachments) = state.get("attachments") {
            let mut entries: Vec<_> = attachments.as_object()?.iter().collect();
            entries.sort_by_key(|(id, _)| attachment_rank(&workspace, id));
            for (id, parts) in entries {
                add_parts(&mut workspace, id, parts, |source| {
                    source["value"].as_str().map(str::to_owned)
                })?;
            }
        }
    }
    Some(Tab::Workspace(workspace))
}

fn attachment_rank(workspace: &Workspace, id: &str) -> (u8, bool) {
    let priority = if workspace.active_session_id.as_deref() == Some(id) {
        0
    } else if id == NO_SESSION_DRAFT_ID {
        1
    } else if is_recovered_draft_id(id) {
        2
    } else {
        3
    };
    (priority, !workspace.drafts.contains_key(id))
}

fn add_draft(workspace: &mut Workspace, id: &str, value: Option<&Value>) -> Option<()> {
    if let Some(text) = value.and_then(Value::as_str)
        && draft_id(id)
        && codenomad_client::within_utf16_units(text, MAX_DRAFT)
    {
        if workspace.drafts.len() >= MAX_DRAFTS {
            return None;
        }
        workspace.drafts.insert(id.into(), text.into());
    }
    Some(())
}

fn add_parts(
    workspace: &mut Workspace,
    id: &str,
    value: &Value,
    mut text: impl FnMut(&Value) -> Option<String>,
) -> Option<()> {
    let rows = value.as_array()?;
    if rows.is_empty() {
        return Some(());
    }
    if !draft_id(id) {
        return None;
    }
    if workspace.attachment_drafts.len() >= MAX_DRAFTS {
        // A text-only copy would otherwise let the user send a different prompt.
        workspace.drafts.remove(id);
        return Some(());
    }
    let parts: Vec<_> = rows
        .iter()
        .take(MAX_PARTS)
        .filter_map(|row| {
            let source = row.get("source")?;
            let shape = match source["type"].as_str()? {
                "agent" => json!({"type": "agent", "name": source["name"]}),
                "skill" => json!({"type": "skill", "id": source["id"], "name": source["name"]}),
                "text" => {
                    let filename = row["filename"].as_str()?;
                    let payload = text(source)?;
                    if filename == payload && payload.starts_with("./") {
                        json!({"type": "path", "path": attachment_path(&payload)})
                    } else {
                        let number = filename.strip_prefix("paste-")?.strip_suffix(".txt")?;
                        let number: u64 = number.parse().ok()?;
                        json!({"type": "pasted", "id": number.to_string(), "text": payload})
                    }
                }
                "file"
                    if source.get("data").is_none() && source.get("dataPartitions").is_none() =>
                {
                    let (path, uri) =
                        project_attachment(source["path"].as_str()?, row["url"].as_str()?)?;
                    json!({"type": "project", "path": path, "uri": uri, "name": row["filename"],
                        "directory": source["mime"].as_str() == Some("inode/directory")})
                }
                _ => return None,
            };
            SavedParts::decode(&json!({"complete": true, "parts": [&shape]}))?
                .valid()
                .then_some(shape)
        })
        .collect();
    // An attachment type Rune cannot restore must not silently turn into a sendable text-only draft.
    let saved = match SavedParts::decode(&json!({
        "complete": parts.len() == rows.len(), "parts": parts
    })) {
        Some(saved) if saved.valid() => saved,
        _ => SavedParts::missing(),
    };
    workspace.attachment_drafts.insert(id.into());
    workspace.attachment_parts.insert(id.into(), saved);
    Some(())
}

fn attachment_path(path: &str) -> &str {
    if path == "./" {
        path
    } else {
        path.trim_end_matches('/')
    }
}

fn project_attachment(path: &str, url: &str) -> Option<(String, String)> {
    // Solid submits the stored URI, whose directory can be a linked worktree.
    let target = url.strip_prefix("file://")?;
    if path != url {
        return Some((
            attachment_path(path).to_owned(),
            codenomad_client::server_file_uri(target).ok()?,
        ));
    }
    // Editing a queued prompt stores the canonical URI in both fields.
    let parsed = reqwest::Url::parse(url).ok()?;
    if parsed.host_str().is_some() || parsed.query().is_some() || parsed.fragment().is_some() {
        return None;
    }
    let encoded = parsed.path().trim_end_matches('/').rsplit('/').next()?;
    let filename = percent_encoding::percent_decode_str(encoded)
        .decode_utf8()
        .ok()?;
    if filename.contains(['/', '\\']) {
        return None;
    }
    Some((format!("./{filename}"), parsed.into()))
}

fn key_set(value: &Value) -> Option<BTreeSet<&str>> {
    let values = value.as_array()?;
    if values.len() > MAX_KEYS {
        return None;
    }
    let mut keys = BTreeSet::new();
    for key in values {
        let key = key.as_str()?;
        if key.len() != 64
            || !key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            || keys.last().is_some_and(|last| *last >= key)
        {
            return None;
        }
        keys.insert(key);
    }
    Some(keys)
}

struct Graph<'a> {
    directory: &'a Path,
    keys: BTreeSet<&'a str>,
    declared: BTreeSet<&'a str>,
    remaining: u64,
    verified: BTreeMap<&'a str, Option<Vec<u8>>>,
}

impl<'a> Graph<'a> {
    fn new(directory: &'a Path, keys: &'a Value) -> Option<Self> {
        plain_directories(directory).then_some(())?;
        Some(Self {
            directory,
            keys: key_set(keys)?,
            declared: BTreeSet::new(),
            remaining: GRAPH_LIMIT,
            verified: BTreeMap::new(),
        })
    }

    fn declare(&mut self, key: &str) -> Option<()> {
        self.declared.insert(*self.keys.get(key)?);
        Some(())
    }

    fn read(&mut self, key: &str) -> Option<Value> {
        self.declare(key)?;
        let key = *self.keys.get(key)?;
        let bytes = self.verified.entry(key).or_insert_with(|| {
            let bytes = read(&self.directory.join(key), PART_LIMIT.min(self.remaining));
            if let Some(bytes) = &bytes {
                self.remaining -= bytes.len() as u64;
            }
            bytes.filter(|bytes| sha256_bytes_hex(bytes) == key)
        });
        serde_json::from_slice(bytes.as_deref()?).ok()
    }

    fn pasted_text(&mut self, source: &Value, allowed: &BTreeSet<&str>) -> Option<String> {
        let [key] = source["valuePartitions"].as_array()?.as_slice() else {
            // Rune's paste budget fits inside one Solid blob partition.
            return None;
        };
        let key = key.as_str()?;
        if !allowed.contains(key) {
            return None;
        }
        let blob = self.read(key)?;
        match blob["format"].as_u64()? {
            1 => {}
            2 if blob["index"].as_u64()? == 0 => {}
            _ => return None,
        }
        String::from_utf8(STANDARD.decode(blob["data"].as_str()?).ok()?).ok()
    }
}

fn read(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let entry = fs::symlink_metadata(path).ok()?;
    if !entry.is_file() || crate::platform::data_profiles::linked(&entry) {
        return None;
    }
    let file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > limit {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

fn plain_directories(path: &Path) -> bool {
    path.is_absolute()
        && path.ancestors().all(|directory| {
            fs::symlink_metadata(directory).is_ok_and(|entry| {
                entry.is_dir() && !crate::platform::data_profiles::linked(&entry)
            })
        })
}

#[cfg(test)]
mod tests;
