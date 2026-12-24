//! Candidate database path resolution (mirroring `database-path.ts`), local regular-file
//! validation, file identity checks, and per-generation binding/candidate cache.
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

/// Tests run many daemons at once in one process: none may push out the database another named.
const MAX_CACHED_BINDINGS: usize = if cfg!(test) { 256 } else { 8 };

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CachedCandidate {
    Resolved { db_path: PathBuf, blobs_dir: Option<PathBuf> },
    LastingFallback(&'static str),
}

#[derive(Default)]
pub(super) struct BindingCache {
    entries: VecDeque<CachedBinding>,
    endpoint_states: VecDeque<(EndpointKey, CachedCandidate)>,
    /// Daemons without the route the proof writes through. It says nothing about their database path.
    without_proof_route: VecDeque<EndpointKey>,
    /// The database file each daemon process was first seen on, at each path. OpenCode keeps that
    /// file open whatever takes its place. One small entry per daemon seen, kept.
    pins: Vec<CachedBinding>,
}

impl BindingCache {
    /// Records the file at `path` for this daemon. `false` when another one was recorded there.
    pub(super) fn pin(&mut self, endpoint: &EndpointKey, path: &Path, file_id: &FileIdentity) -> bool {
        let same = |pin: &&CachedBinding| {
            pin.endpoint.pid == endpoint.pid && pin.endpoint.url == endpoint.url && pin.path == path
        };
        if let Some(pin) = self.pins.iter().find(same) {
            return &pin.file_id == file_id;
        }

        self.pins.push(CachedBinding { endpoint: endpoint.clone(), path: path.to_owned(), file_id: file_id.clone() });
        true
    }

    pub(super) fn lacks_proof_route(&self, endpoint: &EndpointKey) -> bool {
        self.without_proof_route.contains(endpoint)
    }

    pub(super) fn set_lacks_proof_route(&mut self, endpoint: EndpointKey) {
        while self.without_proof_route.len() >= MAX_CACHED_BINDINGS {
            self.without_proof_route.pop_front();
        }
        self.without_proof_route.push_back(endpoint);
    }

    pub(super) fn candidate(&self, endpoint: &EndpointKey) -> Option<CachedCandidate> {
        self.endpoint_states.iter().find(|(k, _)| k == endpoint).map(|(_, v)| v.clone())
    }

    pub(super) fn set_candidate(&mut self, endpoint: EndpointKey, state: CachedCandidate) {
        self.endpoint_states.retain(|(k, _)| k != &endpoint);
        while self.endpoint_states.len() >= MAX_CACHED_BINDINGS {
            self.endpoint_states.pop_front();
        }
        self.endpoint_states.push_back((endpoint, state));
    }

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
        // A file proven at a path already pinned to another one is not remembered.
        if !self.pin(&endpoint, &path, &file_id) {
            return;
        }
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

/// Persistent fallback causes cached for the current daemon generation (avoiding repeated config
/// reads and HTTP probes). Transient causes (busy, session changed, file replaced) stay uncached.
pub(super) fn is_lasting_fallback(cause: &'static str) -> bool {
    matches!(
        cause,
        "non_local_or_unattested_endpoint"
            | "no_local_daemon_lifecycle"
            | "wsl_daemon"
            | "unknown_channel"
            | "daemon_env_unavailable"
            | "candidate_path_unavailable"
            | "candidate_not_local_regular_file"
            | "unknown_session_schema"
            | "unknown_message_schema"
            | "unexpected_base_schema"
    )
}

/// Derives OpenCode's database channel label from `endpoint.version`.
/// Only a strictly numeric `major.minor.patch` base can yield `"latest"` (or a prerelease channel).
pub(super) fn channel_from_version(version: &str) -> Option<String> {
    let trimmed = version.trim();
    let trimmed = trimmed.strip_prefix('v').unwrap_or(trimmed);
    let without_build = trimmed.split('+').next().unwrap_or(trimmed);
    let (base, pre) = match without_build.split_once('-') {
        Some((b, p)) => (b, Some(p)),
        None => (without_build, None),
    };
    let mut parts = base.split('.');
    let valid_base = parts.next().is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        && parts.next().is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        && parts.next().is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        && parts.next().is_none();
    if !valid_base {
        return None;
    }
    let Some(pre) = pre else {
        return Some("latest".into());
    };
    let label = pre.split(['.', '-']).next().unwrap_or("");
    if label.is_empty() || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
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
    let raw = if cfg!(windows) {
        if let Some(profile) = env_lookup(env, "USERPROFILE") {
            profile.to_owned()
        } else if let (Some(drive), Some(path)) = (env_lookup(env, "HOMEDRIVE"), env_lookup(env, "HOMEPATH")) {
            format!("{drive}{path}")
        } else {
            env_lookup(env, "HOME")?.to_owned()
        }
    } else {
        env_lookup(env, "HOME")?.to_owned()
    };
    is_local_absolute_str(&raw).then(|| PathBuf::from(raw))
}

fn is_rooted_or_drive_prefixed(raw: &str) -> bool {
    let b = raw.as_bytes();
    raw.starts_with('/') || raw.starts_with('\\') || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

fn opencode_data_dir(env: &[(String, String)]) -> Option<PathBuf> {
    if let Some(xdg) = env_lookup(env, "XDG_DATA_HOME") {
        if !is_local_absolute_str(xdg) {
            return None;
        }
        return Some(PathBuf::from(xdg).join("opencode"));
    }
    Some(home_from_env(env)?.join(".local").join("share").join("opencode"))
}

pub(super) fn opencode_cache_dir(env: &[(String, String)]) -> Option<PathBuf> {
    if let Some(xdg) = env_lookup(env, "XDG_CACHE_HOME") {
        return is_local_absolute_str(xdg).then(|| PathBuf::from(xdg).join("opencode"));
    }
    Some(home_from_env(env)?.join(".cache").join("opencode"))
}

/// Where OpenCode puts its database, from the
/// daemon's frozen environment and channel. A set non-local `XDG_DATA_HOME` or a rooted,
/// UNC, WSL or drive-relative `OPENCODE_DB` is refused outright rather than falling back.
pub(super) fn database_path_from_env(env: &[(String, String)], channel: &str) -> Option<PathBuf> {
    if let Some(explicit) = env_lookup(env, "OPENCODE_DB") {
        if explicit == ":memory:" || explicit.chars().any(char::is_control) {
            return None;
        }
        if is_local_absolute_str(explicit) {
            return Some(PathBuf::from(explicit));
        }
        if is_rooted_or_drive_prefixed(explicit) {
            return None;
        }
        return Some(opencode_data_dir(env)?.join(explicit));
    }
    let data = opencode_data_dir(env)?;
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

/// Mirrors `databaseBlobsDir` in `media-blob.ts` using the daemon's frozen environment: when
/// `OPENCODE_DB` relocates the database file, OpenCode's BlobStore still writes under
/// `<opencodeDataDirectory>/blobs`; otherwise blobs sit next to the canonical database file.
/// Allows a `blobs` directory reached through a local link, while refusing UNC or non-local paths.
pub(super) fn blobs_dir_from_env(env: &[(String, String)], canonical_db_path: &Path) -> Option<PathBuf> {
    let raw = if let Some(explicit) = env_lookup(env, "OPENCODE_DB")
        && explicit != ":memory:"
    {
        opencode_data_dir(env)?.join("blobs")
    } else {
        canonical_db_path.parent()?.join("blobs")
    };
    validate_local_blobs_dir(&raw)
}

/// Validates that a blobs directory (allowing links on the directory itself or its ancestors)
/// stays on the local filesystem and is never a UNC, WSL, device or non-directory path.
pub(super) fn validate_local_blobs_dir(dir: &Path) -> Option<PathBuf> {
    let raw = dir.to_str()?;
    if !is_local_absolute_str(raw) {
        return None;
    }
    match dunce::canonicalize(dir) {
        Ok(canonical) => {
            let canon_str = canonical.to_str()?;
            (is_local_absolute_str(canon_str) && canonical.is_dir()).then_some(canonical)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut ancestor = dir.parent();
            while let Some(cur) = ancestor {
                match dunce::canonicalize(cur) {
                    Ok(canonical) => {
                        let canon_str = canonical.to_str()?;
                        return (is_local_absolute_str(canon_str) && canonical.is_dir()).then(|| dir.to_path_buf());
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => ancestor = cur.parent(),
                    Err(_) => return None,
                }
            }
            None
        }
        Err(_) => None,
    }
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

/// A database file that could be a daemon's.
pub(super) struct Candidate {
    pub(super) path: PathBuf,
    pub(super) blobs_dir: Option<PathBuf>,
    pub(super) file_id: FileIdentity,
}

fn candidate(env: &[(String, String)], channel: &str) -> Result<Candidate, &'static str> {
    let named = database_path_from_env(env, channel).ok_or("candidate_path_unavailable")?;
    let (path, file_id) = validate_local_regular_file(&named).ok_or("candidate_not_local_regular_file")?;
    let blobs_dir = blobs_dir_from_env(env, &path);
    Ok(Candidate { path, blobs_dir, file_id })
}

/// The file the daemon's environment names and, when it is another one, the file named by `own`, this
/// process's `OPENCODE_DB`: an OpenCode started with that variable writes there. With two, only the
/// proof can tell which.
pub(super) fn candidates(
    mut env: Vec<(String, String)>,
    own: Option<String>,
    channel: &str,
) -> Result<(Candidate, Option<Candidate>), &'static str> {
    let usual = candidate(&env, channel);
    let Some(own) = own.filter(|own| !own.is_empty()) else { return Ok((usual?, None)) };
    env.push(("OPENCODE_DB".into(), own));
    match (usual, candidate(&env, channel).ok()) {
        (Ok(usual), named) => {
            let other = named.filter(|named| named.path != usual.path);
            Ok((usual, other))
        }
        (Err(_), Some(named)) => Ok((named, None)),
        (Err(cause), None) => Err(cause),
    }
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
