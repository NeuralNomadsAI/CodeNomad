//! Candidate database path resolution (mirroring `database-path.ts`), local regular-file
//! validation, file identity checks, public-HTTP witness verification and bounded binding cache.
use super::storage::storage_directory;
use rusqlite::Connection;
use serde_json::Value;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

const MAX_CACHED_BINDINGS: usize = 8;
pub(super) const MESSAGE_HEAD_PREFIX_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct EndpointKey {
    pub(super) url: String,
    pub(super) pid: u64,
    pub(super) version: String,
    pub(super) generation: u64,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum FileIdentity {
    #[cfg(unix)]
    Unix(u64, u64),
    #[cfg(not(unix))]
    Handle(std::sync::Arc<same_file::Handle>),
}

impl FileIdentity {
    pub(super) fn read(path: &Path) -> std::io::Result<Self> {
        let meta = std::fs::symlink_metadata(path)?;
        if !meta.is_file() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular file"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let ino = meta.ino();
            if ino == 0 {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "zero inode"));
            }
            Ok(Self::Unix(meta.dev(), ino))
        }
        #[cfg(not(unix))]
        {
            Ok(Self::Handle(std::sync::Arc::new(same_file::Handle::from_path(path)?)))
        }
    }
}

#[derive(Clone)]
struct CachedBinding {
    endpoint: EndpointKey,
    path: PathBuf,
    file_id: FileIdentity,
}

#[derive(Default)]
pub(super) struct BindingCache {
    entries: VecDeque<CachedBinding>,
}

impl BindingCache {
    pub(super) fn contains(&mut self, endpoint: &EndpointKey, path: &Path, file_id: &FileIdentity) -> bool {
        if let Some(pos) =
            self.entries.iter().position(|e| &e.endpoint == endpoint && e.path == path && &e.file_id == file_id)
        {
            if let Some(item) = self.entries.remove(pos) {
                self.entries.push_back(item);
            }
            true
        } else {
            false
        }
    }

    pub(super) fn insert(&mut self, endpoint: EndpointKey, path: PathBuf, file_id: FileIdentity) {
        self.entries.retain(|e| !(&e.endpoint == &endpoint && e.path == path));
        while self.entries.len() >= MAX_CACHED_BINDINGS {
            self.entries.pop_front();
        }
        self.entries.push_back(CachedBinding { endpoint, path, file_id });
    }

    pub(super) fn invalidate(&mut self, endpoint: &EndpointKey, path: &Path) {
        self.entries.retain(|e| !(&e.endpoint == endpoint && e.path == path));
    }
}

/// Derives OpenCode's database channel label from the daemon's reported `version`.
pub(super) fn channel_from_version(version: &str) -> Option<String> {
    let trimmed = version.trim().strip_prefix('v').unwrap_or(version.trim());
    if trimmed.is_empty() {
        return None;
    }
    let without_build = trimmed.split('+').next().unwrap_or(trimmed);
    let Some((_, pre)) = without_build.split_once('-') else {
        return Some("latest".into());
    };
    let label = pre.split(['.', '-']).next().unwrap_or("");
    if label.is_empty() {
        return None;
    }
    Some(label.to_owned())
}

fn env_lookup<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
    env.iter()
        .rev()
        .find(|(k, _)| if cfg!(windows) { k.eq_ignore_ascii_case(name) } else { k == name })
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty())
}

fn home_from_env(env: &[(String, String)]) -> Option<PathBuf> {
    if cfg!(windows) {
        if let Some(profile) = env_lookup(env, "USERPROFILE") {
            return Some(PathBuf::from(profile));
        }
        if let (Some(drive), Some(path)) = (env_lookup(env, "HOMEDRIVE"), env_lookup(env, "HOMEPATH")) {
            return Some(PathBuf::from(format!("{drive}{path}")));
        }
        env_lookup(env, "HOME").map(PathBuf::from)
    } else {
        env_lookup(env, "HOME").map(PathBuf::from)
    }
}

/// Mirrors `pruningDatabasePath` in `packages/opencode-plugins/.../database-path.ts` using the
/// daemon's frozen environment and channel.
pub(super) fn database_path_from_env(env: &[(String, String)], channel: &str) -> Option<PathBuf> {
    let data = match env_lookup(env, "XDG_DATA_HOME").filter(|p| is_local_absolute_str(p)) {
        Some(xdg) => PathBuf::from(xdg).join("opencode"),
        None => home_from_env(env)?.join(".local").join("share").join("opencode"),
    };
    if let Some(explicit) = env_lookup(env, "OPENCODE_DB") {
        if explicit == ":memory:" {
            return None;
        }
        return Some(if is_local_absolute_str(explicit) { PathBuf::from(explicit) } else { data.join(explicit) });
    }
    let disable_channel = matches!(env_lookup(env, "OPENCODE_DISABLE_CHANNEL_DB"), Some("1" | "true"));
    let shared = matches!(channel, "latest" | "beta" | "prod") || disable_channel;
    let file = if shared {
        "opencode.db".to_owned()
    } else {
        let sanitized: String = channel
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' })
            .collect();
        format!("opencode-{sanitized}.db")
    };
    Some(data.join(file))
}

/// Rejects relative, UNC, WSL, Windows device, `:memory:` and control-character paths.
pub(super) fn is_local_absolute_str(raw: &str) -> bool {
    if raw.is_empty() || raw == ":memory:" || raw.chars().any(char::is_control) {
        return false;
    }
    let normalized = raw.replace('/', "\\");
    let lower = normalized.to_ascii_lowercase();
    if lower.starts_with("\\\\wsl$\\") || lower.starts_with("\\\\wsl.localhost\\") {
        return false;
    }
    if cfg!(windows) {
        if normalized.starts_with("\\\\") {
            return false;
        }
        let b = normalized.as_bytes();
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
    } else {
        raw.starts_with('/') && !raw.starts_with("//")
    }
}

/// Resolves symlinks (`dunce::canonicalize`), re-checks local-only rules on the target, and
/// returns `(canonical_path, FileIdentity)` only for an existing regular file.
pub(super) fn validate_local_regular_file(candidate: &Path) -> Option<(PathBuf, FileIdentity)> {
    let raw = candidate.to_str()?;
    if !is_local_absolute_str(raw) {
        return None;
    }
    let canonical = dunce::canonicalize(candidate).ok()?;
    let canon_str = canonical.to_str()?;
    if !is_local_absolute_str(canon_str) {
        return None;
    }
    let file_id = FileIdentity::read(&canonical).ok()?;
    Some((canonical, file_id))
}

pub(super) fn is_loopback_url(url: &url::Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let host = url.host_str().unwrap_or_default().trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    host == "localhost"
        || host.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.octets()[0] == 127)
        || host.parse::<std::net::Ipv6Addr>().is_ok_and(|ip| ip.is_loopback())
}

/// Fields extracted from the daemon's `GET /api/session/{id}` before the SQLite transaction.
#[derive(Clone, Debug)]
pub(super) struct SessionWitness {
    pub(super) id: String,
    pub(super) project_id: String,
    pub(super) directory: String,
    pub(super) workspace_id: Option<String>,
    pub(super) slug: String,
    pub(super) time_created: i64,
    pub(super) time_updated: i64,
    pub(super) revert_message_id: Option<String>,
}

impl SessionWitness {
    pub(super) fn from_placement_source(source: &Value) -> Option<Self> {
        let id = source["id"].as_str()?.to_owned();
        let project_id = source["projectID"].as_str()?.to_owned();
        let directory = source["location"]["directory"].as_str()?.to_owned();
        let workspace_id = match source["location"].get("workspaceID") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            _ => return None,
        };
        let slug = source.get("slug")?.as_str()?.to_owned();
        let time = source.get("time")?.as_object()?;
        let time_created = time.get("created")?.as_i64()?;
        let time_updated = time.get("updated")?.as_i64()?;
        let revert_message_id = match source.get("revert") {
            None | Some(Value::Null) => None,
            Some(Value::Object(map)) => map.get("messageID").and_then(Value::as_str).map(str::to_owned),
            _ => return None,
        };
        Some(Self { id, project_id, directory, workspace_id, slug, time_created, time_updated, revert_message_id })
    }
}

/// Witness from `GET /api/session/{id}/message?limit=1&order=desc` on first binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum MessageHeadWitness {
    Empty,
    Head { id: String, kind: String },
}

/// Extracts `MessageHeadWitness` from a full body or a truncated 64 KiB prefix of
/// `GET /api/session/{id}/message?limit=1&order=desc` without materializing large tool payloads.
pub(super) fn parse_message_head_prefix(bytes: &[u8], complete: bool) -> Option<MessageHeadWitness> {
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s,
        Err(err) if !complete && err.error_len().is_none() => std::str::from_utf8(&bytes[..err.valid_up_to()]).ok()?,
        Err(_) => return None,
    };
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    if complete && let Ok(val) = serde_json::from_str::<Value>(text) {
        let rows = val.get("data").and_then(Value::as_array)?;
        let Some(first) = rows.first() else {
            return Some(MessageHeadWitness::Empty);
        };
        let id = first.get("id")?.as_str().filter(|s| !s.is_empty())?.to_owned();
        let kind = first.get("type")?.as_str().filter(|s| !s.is_empty())?.to_owned();
        return Some(MessageHeadWitness::Head { id, kind });
    }
    // Truncated prefix (>64 KiB newest message): scan top-level `"data": [ { "id": ..., "type": ...`.
    let b = text.as_bytes();
    let mut i = skip_ws(b, 0);
    if b.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;
    let data_arr_start = loop {
        i = skip_ws(b, i);
        if b.get(i) == Some(&b',') {
            i += 1;
            i = skip_ws(b, i);
        }
        let (key, next) = parse_json_str(text, i)?;
        i = skip_ws(b, next);
        if b.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws(b, i + 1);
        if key == "data" {
            break i;
        }
        i = skip_json_value(b, i)?;
    };
    if b.get(data_arr_start) != Some(&b'[') {
        return None;
    }
    i = skip_ws(b, data_arr_start + 1);
    if b.get(i) == Some(&b']') {
        return Some(MessageHeadWitness::Empty);
    }
    if b.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;
    let (mut id, mut kind) = (None, None);
    while i < b.len() {
        i = skip_ws(b, i);
        if b.get(i) == Some(&b',') {
            i += 1;
            i = skip_ws(b, i);
        }
        if b.get(i) == Some(&b'}') {
            break;
        }
        let (key, next) = parse_json_str(text, i)?;
        i = skip_ws(b, next);
        if b.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws(b, i + 1);
        match key.as_str() {
            "id" if id.is_none() => {
                let (val, end) = parse_json_str(text, i)?;
                if !val.is_empty() {
                    id = Some(val);
                }
                i = end;
            }
            "type" if kind.is_none() => {
                let (val, end) = parse_json_str(text, i)?;
                if !val.is_empty() {
                    kind = Some(val);
                }
                i = end;
            }
            _ => {
                i = skip_json_value(b, i)?;
            }
        }
        if let (Some(id_v), Some(kind_v)) = (&id, &kind) {
            return Some(MessageHeadWitness::Head { id: id_v.clone(), kind: kind_v.clone() });
        }
    }
    id.zip(kind).map(|(id, kind)| MessageHeadWitness::Head { id, kind })
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\r' | b'\n') {
        i += 1;
    }
    i
}

fn skip_json_str(b: &[u8], start: usize) -> Option<usize> {
    if b.get(start) != Some(&b'"') {
        return None;
    }
    let mut i = start + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

fn parse_json_str(text: &str, start: usize) -> Option<(String, usize)> {
    let end = skip_json_str(text.as_bytes(), start)?;
    Some((serde_json::from_str(&text[start..end]).ok()?, end))
}

fn skip_json_value(b: &[u8], start: usize) -> Option<usize> {
    let mut i = skip_ws(b, start);
    match *b.get(i)? {
        b'"' => skip_json_str(b, i),
        b'{' | b'[' => {
            let mut depth = 0usize;
            while i < b.len() {
                match b[i] {
                    b'"' => i = skip_json_str(b, i)?,
                    b'{' | b'[' => {
                        depth += 1;
                        i += 1;
                    }
                    b'}' | b']' => {
                        depth -= 1;
                        i += 1;
                        if depth == 0 {
                            return Some(i);
                        }
                    }
                    _ => i += 1,
                }
            }
            None
        }
        _ => {
            while i < b.len() && !matches!(b[i], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n') {
                i += 1;
            }
            (i > start).then_some(i)
        }
    }
}

/// Verifies `session_v2` inside the same SQLite read transaction against `SessionWitness`.
/// Returns `(revert_boundary_message_id, db_time_updated)` if all immutable fields match and
/// `db_time_updated >= witness.time_updated`.
pub(super) fn verify_session_row(
    conn: &Connection,
    witness: &SessionWitness,
) -> Result<(Option<String>, i64), &'static str> {
    let dir = storage_directory(&witness.directory);
    let row = conn
        .query_row(
            "SELECT slug, revert, time_created, time_updated FROM session_v2 \
             WHERE id=? AND directory=? AND project_id=? AND workspace_id IS ?",
            rusqlite::params![witness.id, dir, witness.project_id, witness.workspace_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)),
        )
        .map_err(|_| "session_row_mismatch")?;
    let (db_slug, db_revert_raw, db_created, db_updated) = row;
    if db_slug != witness.slug || db_created != witness.time_created {
        return Err("session_identity_mismatch");
    }
    let db_revert_mid = match db_revert_raw {
        None => None,
        Some(raw) => {
            let v: Value = serde_json::from_str(&raw).map_err(|_| "session_revert_json")?;
            v.get("messageID").and_then(Value::as_str).map(str::to_owned)
        }
    };
    if db_revert_mid != witness.revert_message_id {
        return Err("session_revert_mismatch");
    }
    if db_updated < witness.time_updated {
        return Err("session_stale_db");
    }
    Ok((db_revert_mid, db_updated))
}

/// Verifies the newest-message witness inside the same SQLite read transaction.
/// A message arriving after the HTTP probe advances `max(seq)` in SQLite without falsely failing
/// because we verify that the witnessed message exists in `session_message` with matching `type`.
pub(super) fn verify_message_head(
    conn: &Connection,
    session_id: &str,
    head: &MessageHeadWitness,
) -> Result<(), &'static str> {
    match head {
        MessageHeadWitness::Empty => {
            let exists: i64 = conn
                .query_row("SELECT EXISTS(SELECT 1 FROM session_message WHERE session_id=?)", [session_id], |r| {
                    r.get(0)
                })
                .map_err(|_| "head_check_query")?;
            if exists != 0 { Err("head_non_empty_mismatch") } else { Ok(()) }
        }
        MessageHeadWitness::Head { id, kind } => {
            let db_type: String = conn
                .query_row(
                    "SELECT type FROM session_message WHERE session_id=? AND id=?",
                    rusqlite::params![session_id, id],
                    |r| r.get(0),
                )
                .map_err(|_| "head_missing_in_db")?;
            if &db_type != kind { Err("head_type_mismatch") } else { Ok(()) }
        }
    }
}

/// Post-read upper bound check against the daemon's `placement.latest()` session record.
pub(super) fn check_after_updated(db_time_updated: i64, newest_session: &Value) -> bool {
    newest_session
        .get("time")
        .and_then(|t| t.get("updated"))
        .and_then(Value::as_i64)
        .is_some_and(|after| db_time_updated <= after)
}
