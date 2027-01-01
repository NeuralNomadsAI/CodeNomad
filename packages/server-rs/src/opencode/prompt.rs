//! Prompt attachment admission from `server/prompt-attachment-budget.ts` and
//! `http-server.ts::readPromptFilePaths`; native fields keep their upstream validation.
use crate::{App, Error, Workspace, error, shared::decode_component};
use axum::http::{HeaderMap, StatusCode as Status, header};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub const BODY_LIMIT: usize = 32 * 1024 * 1024;
const FILE_LIMIT: usize = TOTAL_LIMIT;
const TOTAL_LIMIT: usize = 20 * 1024 * 1024;

pub(crate) fn parse(headers: &HeaderMap, bytes: &[u8]) -> Result<Value, Error> {
    let invalid = || error(Status::BAD_REQUEST, "Session input requires a JSON object");
    if bytes.is_empty() {
        return Ok(serde_json::json!({}));
    }
    if !headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("application/json"))
    {
        return Err(invalid());
    }
    let data: Value = serde_json::from_slice(bytes).map_err(|_| {
        (
            Status::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "statusCode":400,"error":"Bad Request","message":"Invalid JSON request body"
            })),
        )
    })?;
    if !data.is_object() { Err(invalid()) } else { Ok(data) }
}

fn invalid_data() -> Error {
    error(Status::BAD_REQUEST, "Prompt attachment data is invalid")
}
fn invalid_file() -> Error {
    error(Status::BAD_REQUEST, "Prompt file does not belong to workspace")
}
/// Byte offset of the first `;base64` marker in a data URI's metadata, in any ASCII case.
pub(crate) fn base64_marker(metadata: &str) -> Option<usize> {
    let bytes = metadata.as_bytes();
    let mut i = 0;
    while let Some(rel) = memchr::memchr(b';', &bytes[i..]) {
        let start = i + rel;
        if bytes.get(start + 1..start + 7).is_some_and(|s| s.eq_ignore_ascii_case(b"base64"))
            && matches!(bytes.get(start + 7), None | Some(b';'))
        {
            return Some(start);
        }
        i = start + 1;
    }
    None
}

/// A data URI's metadata and payload; the `data:` prefix matches in any case.
pub(crate) fn data_uri(uri: &str) -> Option<(&str, &str)> {
    if !uri.get(..5)?.eq_ignore_ascii_case("data:") {
        return None;
    }
    uri[5..].split_once(',')
}

fn inline_size(uri: &str) -> Option<usize> {
    let (metadata, payload) = data_uri(uri)?;
    if base64_marker(metadata).is_some() {
        let plain = payload.trim_end_matches('=');
        let padding = payload.len() - plain.len();
        if payload.len() % 4 != 0
            || padding > 2
            || !plain.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
        {
            return None;
        }
        Some(payload.len() / 4 * 3 - padding)
    } else {
        Some(decode_component(payload)?.len())
    }
}

/// Count only `files[].uri` data bodies, as the reference does; `source` stays native input.
fn inline_budget(files: &[Value]) -> Result<(), Error> {
    let (mut count, mut total) = (0, 0);
    for uri in files.iter().filter_map(|file| file["uri"].as_str()) {
        if !uri.get(..5).is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:")) {
            continue;
        }
        let size = inline_size(uri).ok_or_else(invalid_data)?;
        count += 1;
        total += size;
        if size > FILE_LIMIT || count > 10 || total > TOTAL_LIMIT {
            return Err(error(Status::PAYLOAD_TOO_LARGE, "Prompt attachments exceed the supported limits"));
        }
    }
    Ok(())
}

pub(crate) fn budget(body: &Value) -> Result<(), Error> {
    match body.get("files").and_then(Value::as_array) {
        Some(files) => inline_budget(files),
        None => Ok(()),
    }
}

/// Known public authority selectors retain the reference's validation even though
/// native prompt fields are forwarded transparently.
pub(crate) fn locations(body: &Value, default: &str) -> Result<Vec<String>, Error> {
    let invalid = || error(Status::BAD_REQUEST, "Location does not belong to workspace");
    let mut directories = Vec::new();
    let mut add = |directory: Option<&Value>| -> Result<(), Error> {
        let directory = match directory {
            None | Some(Value::Null) => default,
            Some(value) => value.as_str().ok_or_else(invalid)?,
        };
        if crate::shared::js_trim(directory).is_empty() || directory.contains('\0') {
            return Err(invalid());
        }
        directories.push(directory.into());
        Ok(())
    };
    if body.get("workspace").is_some() || body.get("workspaceID").is_some() {
        return Err(invalid());
    }
    if body.get("directory").is_some() {
        add(body.get("directory"))?;
    }
    if let Some(location) = body.get("location").filter(|value| !value.is_null()) {
        let location = location.as_object().ok_or_else(invalid)?;
        if location.contains_key("workspace") || location.contains_key("workspaceID") {
            return Err(invalid());
        }
        add(location.get("directory"))?;
    }
    Ok(directories)
}

pub(crate) fn context(value: &Value) -> Result<&str, Error> {
    let invalid = || error(Status::BAD_REQUEST, "Invalid location context");
    let object = value.as_object().filter(|object| object.len() == 1).ok_or_else(invalid)?;
    object
        .get("directory")
        .and_then(Value::as_str)
        .filter(|directory| !crate::shared::js_trim(directory).is_empty() && !directory.contains('\0'))
        .ok_or_else(invalid)
}

fn valid_file_query(query: &str) -> bool {
    if query.is_empty() {
        return false;
    }
    let (mut start, mut end) = (None, None);
    for pair in query.split('&') {
        let Some((key, raw)) = pair.split_once('=') else { return false };
        if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        let Ok(value) = raw.parse::<u64>() else { return false };
        if value == 0 {
            return false;
        }
        match key {
            "start" if start.is_none() => start = Some(value),
            "end" if end.is_none() => end = Some(value),
            _ => return false,
        }
    }
    matches!((start, end), (Some(_), None)) || matches!((start, end), (Some(s), Some(e)) if s <= e)
}

fn is_valid_media_ref(uri: &str) -> bool {
    uri.strip_prefix("media:")
        .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

fn contains_encoded_sep(path: &str) -> bool {
    let bytes = path.as_bytes();
    let mut i = 0;
    while let Some(rel) = memchr::memchr(b'%', &bytes[i..]) {
        let at = i + rel;
        if bytes
            .get(at + 1..at + 3)
            .is_some_and(|hex| hex.eq_ignore_ascii_case(b"2f") || hex.eq_ignore_ascii_case(b"5c"))
        {
            return true;
        }
        i = at + 1;
    }
    false
}

fn file_path(uri: &str) -> Result<Option<String>, Error> {
    use crate::fs_util::node_path::Style;
    if Style::host().is_absolute(uri) || Style::Win32.is_absolute(uri) {
        return if uri.contains('\0') { Err(invalid_file()) } else { Ok(Some(uri.into())) };
    }
    let parsed = reqwest::Url::parse(uri).map_err(|_| invalid_file())?;
    match parsed.scheme() {
        "data" | "http" | "https" => Ok(None),
        "media" => {
            if is_valid_media_ref(uri) {
                Ok(None)
            } else {
                Err(invalid_file())
            }
        }
        "file" => {
            if parsed.host_str().is_some_and(|s| s != "localhost")
                || parsed.query().is_some_and(|query| !valid_file_query(query))
                || parsed.fragment().is_some()
                || contains_encoded_sep(parsed.path())
            {
                return Err(invalid_file());
            }
            let decoded = decode_component(parsed.path()).ok_or_else(invalid_file)?;
            let bytes = decoded.as_bytes();
            let local =
                if bytes.len() >= 4 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2..4] == *b":/" {
                    &decoded[1..]
                } else {
                    &decoded
                };
            if local.is_empty() || local.contains('\0') { Err(invalid_file()) } else { Ok(Some(local.into())) }
        }
        _ => Err(invalid_file()),
    }
}

fn rejected_raw_network_prefix(candidate: &str) -> bool {
    candidate.starts_with("//")
        || candidate.starts_with(r"\/")
        || candidate.starts_with(r"/\")
        || candidate.starts_with(r"\??\")
}

fn physical(scope: &Path, anchor: Option<&Path>, candidate: &str) -> Option<PathBuf> {
    if rejected_raw_network_prefix(candidate) {
        return None;
    }
    // Refuse lexical network/device/foreign-share forms before physical reads.
    let normalized = crate::fs_util::node_path::Style::host().normalize(candidate);
    let admitted = match anchor {
        Some(anchor) => crate::fs_util::paths::admits_scoped_for(scope, anchor, &normalized),
        None => crate::fs_util::paths::under(scope, Path::new(&normalized)),
    };
    if !admitted {
        return None;
    }
    // Resolve exactly the path forwarded to native, including physical symlink/.. semantics.
    crate::fs_util::paths::canonicalize(candidate).ok().filter(|target| match anchor {
        Some(anchor) => crate::fs_util::paths::admits_canonical(scope, anchor, target),
        None => crate::fs_util::paths::under(scope, target),
    })
}

async fn owns_physical(app: &App, workspace: &Workspace, target: &Path) -> Result<bool, Error> {
    Box::pin(owns_physical_inner(app, workspace, target)).await
}

async fn owns_physical_inner(app: &App, workspace: &Workspace, target: &Path) -> Result<bool, Error> {
    use crate::worktrees::linked::{ReadMode, http_read};
    if target.starts_with(&workspace.path) {
        return Ok(crate::fs_util::paths::canonicalize(&workspace.path).ok().as_ref() == Some(&workspace.path));
    }
    let read =
        |mode| async move { http_read(app, workspace, mode).await.map_err(|_| super::pre_dispatch_unavailable()) };
    let prove = |catalogue: std::sync::Arc<crate::worktrees::linked::Catalogue>, check_admin: bool| {
        let opened = workspace.path.clone();
        let target = target.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let root_live = catalogue.root_live_for(&opened);
            let owned = root_live && catalogue.trees.iter().any(|tree| tree.contains_live(&target));
            let admin_changed = check_admin && root_live && !owned && catalogue.worktrees_admin_changed();
            (owned, root_live, admin_changed)
        })
    };
    for mode in [ReadMode::Registered, ReadMode::Validated] {
        let hit = read(mode).await?;
        let Some(catalogue) = hit.snapshot.catalogue() else { return Ok(false) };
        let check_admin = !hit.registered_only && hit.from_cache && hit.refreshed_on_miss;
        let (owned, root_live, admin_changed) =
            prove(catalogue, check_admin).await.map_err(|_| super::pre_dispatch_unavailable())?;
        if owned {
            return Ok(true);
        }
        if !hit.registered_only {
            if !hit.from_cache || (root_live && hit.refreshed_on_miss && !admin_changed) {
                return Ok(false);
            }
            let retry = if root_live { ReadMode::RefreshOnMiss(hit.generation) } else { ReadMode::Fresh };
            if let Some(catalogue) = read(retry).await?.snapshot.catalogue() {
                return prove(catalogue, false)
                    .await
                    .map(|(owned, _, _)| owned)
                    .map_err(|_| super::pre_dispatch_unavailable());
            }
        }
    }
    Ok(false)
}

pub(crate) struct Location {
    pub directory: String,
    pub checkout: PathBuf,
    pub authority: Option<crate::worktrees::ownership::DirectoryAuthority>,
}

impl PartialEq for Location {
    fn eq(&self, other: &Self) -> bool {
        self.directory == other.directory && self.checkout == other.checkout
    }
}

impl Eq for Location {}

impl Location {
    /// TS's non-strict request inventory keeps a resolved prospective path
    /// for up to 10 s. Only an absent checkout can reuse that request proof;
    /// an existing or redirected checkout must pass live resolution again.
    pub(crate) fn removed_prospectively(&self, raw: &str, observed: tokio::time::Instant) -> bool {
        let absent =
            |path: &Path| std::fs::symlink_metadata(path).is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound);
        let directory = Path::new(&self.directory);
        observed.elapsed() < std::time::Duration::from_secs(10)
            && directory != self.checkout
            && directory.starts_with(&self.checkout)
            && absent(&self.checkout)
            && crate::worktrees::ownership::resolve_directory(raw).as_deref() == Some(directory)
    }
}

pub(crate) async fn directory(app: &App, workspace: &Workspace, candidate: &str) -> Result<Location, Error> {
    observe_directory(app, workspace, candidate).await.map(|(location, _, _)| location)
}

/// Resolve a prompt directory selector while capturing its deletion display
/// token before the async ownership lookup, closing the TOCTOU window where a
/// CodeNomad deletion finishes during resolution.
pub(crate) async fn observe_directory(
    app: &App,
    workspace: &Workspace,
    candidate: &str,
) -> Result<(Location, std::sync::Arc<std::sync::atomic::AtomicBool>, tokio::time::Instant), Error> {
    let foreign = || error(Status::FORBIDDEN, "Location does not belong to workspace");
    let candidate = crate::shared::js_trim(candidate);
    if rejected_raw_network_prefix(candidate) {
        return Err(foreign());
    }
    let normalized = crate::fs_util::node_path::Style::host().normalize(candidate);
    if !crate::fs_util::paths::admits_scoped_for(&app.scope, &workspace.path, &normalized) {
        return Err(foreign());
    }
    let target = crate::worktrees::ownership::resolve_directory(candidate)
        .filter(|target| target.starts_with(&app.scope))
        .ok_or_else(foreign)?;
    let live = crate::worktrees::fence::capture_display(&crate::worktrees::fence::identity(&target));
    let directory = target.to_str().ok_or_else(foreign)?.to_owned();
    let (owner, authority) = crate::worktrees::ownership::resolve_prompt(app, workspace, &directory)
        .await
        .map_err(|_| super::pre_dispatch_unavailable())?
        .filter(|(owned, _)| owned.directory == directory)
        .ok_or_else(foreign)?;
    let observed = tokio::time::Instant::now();
    #[cfg(test)]
    crate::worktrees::fence_test_trace::after_prompt_resolve().await;
    let authority = (target != workspace.path).then_some(authority);
    Ok((Location { directory, checkout: owner.checkout, authority }, live, observed))
}

pub(crate) fn translate(body: &mut Value, directories: &BTreeMap<String, String>) {
    let replace = |value: &mut Value| {
        if let Some(directory) = value.as_str().and_then(|directory| directories.get(directory)) {
            *value = Value::String(directory.clone());
        }
    };
    for key in ["directory", "cwd"] {
        if let Some(value) = body.get_mut(key) {
            replace(value);
        }
    }
    if let Some(value) = body.get_mut("location").and_then(|location| location.get_mut("directory")) {
        replace(value);
    }
}

pub async fn validate(
    app: &App,
    workspace: &Workspace,
    body: &serde_json::Map<String, Value>,
) -> Result<Option<crate::worktrees::ownership::DirectoryAuthority>, Error> {
    let Some(files) = body.get("files") else { return Ok(None) };
    let files = files.as_array().ok_or_else(invalid_file)?;
    let paths = files
        .iter()
        .map(|file| {
            let uri = file
                .as_object()
                .and_then(|file| file.get("uri"))
                .and_then(Value::as_str)
                .filter(|uri| !crate::shared::js_trim(uri).is_empty())
                .ok_or_else(invalid_file)?;
            file_path(uri)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let foreign = || error(Status::FORBIDDEN, "Prompt file does not belong to workspace");
    for _ in 0..4 {
        let authority = crate::worktrees::ownership::DirectoryAuthority::capture(app, workspace);
        let mut used_inventory = false;
        let mut owned = true;
        for path in paths.iter().flatten() {
            let target = physical(&app.scope, Some(&workspace.path), path).ok_or_else(foreign)?;
            used_inventory |= !target.starts_with(&workspace.path);
            if !owns_physical(app, workspace, &target).await? {
                owned = false;
                break;
            }
        }
        if !used_inventory || authority.current(app) {
            return if owned { Ok(used_inventory.then_some(authority)) } else { Err(foreign()) };
        }
    }
    Err(super::pre_dispatch_unavailable())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    #[cfg(unix)]
    fn raw_parent_after_a_symlink_keeps_physical_authority() {
        let base = crate::shared::test_dir("prompt-raw-parent");
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(outside.join("sub")).unwrap();
        std::fs::write(root.join("file"), "owned").unwrap();
        std::fs::write(outside.join("file"), "foreign").unwrap();
        std::os::unix::fs::symlink(outside.join("sub"), root.join("link")).unwrap();
        let raw = root.join("link/../file");
        assert_eq!(physical(&base, None, raw.to_str().unwrap()), Some(outside.join("file")));
        assert!(physical(&root, None, raw.to_str().unwrap()).is_none());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn data_sizes_follow_javascript_budget() {
        for (uri, expected) in [
            ("data:;base64,", Some(0)),
            ("DATA:;BASE64,AA==", Some(1)),
            ("data:;base64,abc", None),
            ("data:;base64,AB==", Some(1)),
            ("data:,é", Some(2)),
            ("data:,%C3%A9", Some(2)),
            ("data:,%zz", None),
            ("data:,%ED%A0%80", None),
        ] {
            assert_eq!(inline_size(uri), expected, "{uri}");
        }
        assert_eq!(inline_budget(&vec![json!({"uri":"data:,a"}); 10]).is_ok(), true);
        assert_eq!(inline_budget(&vec![json!({"uri":"data:,a"}); 11]).unwrap_err().0, Status::PAYLOAD_TOO_LARGE);

        let six_mib = format!("data:video/mp4;base64,{}", "A".repeat((6 * 1024 * 1024 / 3) * 4));
        assert!(inline_budget(&[json!({"uri": six_mib})]).is_ok());

        let twenty_mib = format!("data:video/mp4;base64,{}", "A".repeat(20 * 1024 * 1024 / 3 * 4));
        assert!(inline_budget(&[json!({"uri": twenty_mib})]).is_ok());

        let over_twenty_mib = format!("data:video/mp4;base64,{}", "A".repeat((20 * 1024 * 1024 / 3 + 1) * 4));
        assert_eq!(inline_budget(&[json!({"uri": over_twenty_mib})]).unwrap_err().0, Status::PAYLOAD_TOO_LARGE);
    }

    #[test]
    fn file_uri_paths_preserve_encoded_names() {
        assert_eq!(file_path("file:///D:/a%20b%23%25.txt").unwrap(), Some("D:/a b#%.txt".into()));
        assert_eq!(file_path("file:///D:/src/main.rs?start=10&end=25").unwrap(), Some("D:/src/main.rs".into()));
        assert_eq!(file_path("file:///D:/src/main.rs?start=7").unwrap(), Some("D:/src/main.rs".into()));
        assert_eq!(file_path("file:///D:/src/main.rs?start=7&end=7").unwrap(), Some("D:/src/main.rs".into()));
        assert_eq!(file_path("file:///D:/src/main.rs?end=25&start=10").unwrap(), Some("D:/src/main.rs".into()));
        assert!(file_path("https://fixture.invalid/a").unwrap().is_none());
        assert!(file_path(&format!("media:{}", "0123456789abcdef".repeat(4))).unwrap().is_none());
        let bad_media_upper = format!("media:{}", "A".repeat(64));
        let bad_media_query = format!("media:{}?x=1", "a".repeat(64));
        let bad_media_frag = format!("media:{}#x", "a".repeat(64));
        let bad_media_auth = format!("media://host/{}", "a".repeat(64));
        let bad_media_scheme = format!("MEDIA:{}", "a".repeat(64));
        for uri in [
            "relative.txt",
            "file://foreign/a",
            "file://foreign/a?start=1&end=2",
            "file:///D:/a%2fb",
            "file:///D:/a%2fb?start=1&end=2",
            "file:///D:/a?x",
            "file:///D:/a?",
            "file:///D:/a?start=0",
            "file:///D:/a?start=-1",
            "file:///D:/a?start=10&end=5",
            "file:///D:/a?end=5",
            "file:///D:/a?start=1&start=2",
            "file:///D:/a?start=1&extra=2",
            "file:///D:/a?start=1#x",
            "file:///D:/a#x",
            "file:///D:/%zz",
            "media:",
            "media:abc",
            "media:../etc/passwd",
            bad_media_upper.as_str(),
            bad_media_query.as_str(),
            bad_media_frag.as_str(),
            bad_media_auth.as_str(),
            bad_media_scheme.as_str(),
        ] {
            assert!(file_path(uri).is_err(), "{uri}");
        }
        assert!(file_path("file:///D:/a%20b").unwrap().is_some());
        for encoded in ["file:///D:/a%2Fb", "file:///D:/a%5Cb", "file:///D:/a%5cb", "file:///D:/a%%2Fb"] {
            assert!(file_path(encoded).is_err(), "{encoded}");
        }
        for (metadata, expected) in [
            (";base64", Some(0)),
            ("image/png;base64", Some(9)),
            ("text/plain;charset=utf-8;BASE64;extra", Some(24)),
            (";;base64", Some(1)),
            ("text/plain;base64x", None),
            ("text/plain;base64\n", None),
            ("base64", None),
        ] {
            assert_eq!(base64_marker(metadata), expected, "{metadata:?}");
        }
    }
}
