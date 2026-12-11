//! Loopback-only local developer loader (`POST /api/panel-scripts/dev-folder`) for unpacked
//! right-panel script folders (`manifest.json` + root modules + optional `opencode/` files).

use std::{
    collections::BTreeMap,
    fs::{self, File, Metadata},
    io::Read,
    path::{Path as FsPath, PathBuf},
};

use axum::{
    Extension,
    extract::{Request, State},
    response::Response,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    DISABLED, Failure, INVALID, LIMIT, Manifest, UNAVAILABLE, ZIP_LIMIT, payload, response,
    scripts::{
        AGENTS, MANIFEST, MODULE, MODULES, OPENCODE, Record, read, save, valid_files, valid_manifest, with_store_lock,
    },
};
use crate::{Shared, auth::Principal, files::paths};

const REQUEST_LIMIT: usize = 4096;
const MANIFEST_LIMIT: usize = 4096;
const MAX_DIR_ENTRIES: usize = 256;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DevFolderRequest {
    path: String,
    #[serde(default)]
    enabled: Option<bool>,
}

fn is_symlink_or_reparse(meta: &Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT (0x400) catches NTFS directory junctions and mount points.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(unix)]
fn open_nofollow(path: &FsPath) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    #[cfg(target_os = "linux")]
    const NOFOLLOW: i32 = 0o400000;
    #[cfg(not(target_os = "linux"))]
    const NOFOLLOW: i32 = 0x100;
    #[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
    const NONBLOCK: i32 = 0x0004;
    #[cfg(not(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd")))]
    const NONBLOCK: i32 = 0x0800;
    fs::OpenOptions::new().read(true).custom_flags(NOFOLLOW | NONBLOCK).open(path)
}

#[cfg(windows)]
fn open_nofollow(path: &FsPath) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_FLAG_OPEN_REPARSE_POINT: a link is opened as itself, never followed.
    fs::OpenOptions::new().read(true).custom_flags(0x0020_0000).open(path)
}

fn read_regular_utf8(path: &FsPath, limit: usize, utf8_err: Failure) -> Result<String, Failure> {
    let meta = fs::symlink_metadata(path).map_err(|_| INVALID)?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Err(INVALID);
    }
    if meta.len() > limit as u64 {
        return Err(LIMIT);
    }
    let file = open_nofollow(path).map_err(|_| INVALID)?;
    let handle_meta = file.metadata().map_err(|_| INVALID)?;
    if is_symlink_or_reparse(&handle_meta) || !handle_meta.is_file() {
        return Err(INVALID);
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(|_| INVALID)?;
    if bytes.len() > limit {
        return Err(LIMIT);
    }
    String::from_utf8(bytes).map_err(|_| utf8_err)
}

fn collect_opencode_files(
    opencode_dir: &FsPath,
    files: &mut BTreeMap<String, String>,
    total: &mut usize,
    budget: &mut usize,
) -> Result<(), Failure> {
    let push_file =
        |path: &FsPath, rel: String, files: &mut BTreeMap<String, String>, total: &mut usize| -> Result<(), Failure> {
            if !OPENCODE.is_match(&rel) {
                return Ok(());
            }
            if files.len() >= MODULES {
                return Err(LIMIT);
            }
            let remaining = ZIP_LIMIT.saturating_sub(*total);
            let text = read_regular_utf8(path, remaining, INVALID)?;
            *total = total.saturating_add(text.len());
            if *total > ZIP_LIMIT {
                return Err(LIMIT);
            }
            files.insert(rel, text);
            Ok(())
        };

    for entry in fs::read_dir(opencode_dir).map_err(|_| INVALID)? {
        *budget = budget.checked_sub(1).ok_or(LIMIT)?;
        let entry = entry.map_err(|_| INVALID)?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|_| INVALID)?;
        if is_symlink_or_reparse(&meta) {
            return Err(INVALID);
        }
        if meta.is_file() {
            push_file(&path, format!("opencode/{name}"), files, total)?;
        } else if meta.is_dir() && name == "agents" {
            for agent in fs::read_dir(&path).map_err(|_| INVALID)? {
                *budget = budget.checked_sub(1).ok_or(LIMIT)?;
                let agent = agent.map_err(|_| INVALID)?;
                let Some(agent_name) = agent.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                let agent_path = agent.path();
                let agent_meta = fs::symlink_metadata(&agent_path).map_err(|_| INVALID)?;
                if is_symlink_or_reparse(&agent_meta) {
                    return Err(INVALID);
                }
                if agent_meta.is_file() {
                    push_file(&agent_path, format!("opencode/agents/{agent_name}"), files, total)?;
                }
            }
        } else if meta.is_dir() && name == "skills" {
            for skill in fs::read_dir(&path).map_err(|_| INVALID)? {
                *budget = budget.checked_sub(1).ok_or(LIMIT)?;
                let skill = skill.map_err(|_| INVALID)?;
                let Some(skill_name) = skill.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                let skill_dir = skill.path();
                let skill_meta = fs::symlink_metadata(&skill_dir).map_err(|_| INVALID)?;
                if is_symlink_or_reparse(&skill_meta) {
                    return Err(INVALID);
                }
                if skill_meta.is_dir() {
                    let skill_file = skill_dir.join("SKILL.md");
                    if let Ok(file_meta) = fs::symlink_metadata(&skill_file) {
                        if is_symlink_or_reparse(&file_meta) || !file_meta.is_file() {
                            return Err(INVALID);
                        }
                        push_file(&skill_file, format!("opencode/skills/{skill_name}/SKILL.md"), files, total)?;
                    }
                }
            }
        }
    }
    Ok(())
}

/// Strips trailing path separators so POSIX `lstat` (`symlink_metadata`) checks the link
/// itself rather than following a symlinked directory when a caller passes `/path/to/link/`.
fn strip_trailing_separators(raw: &str) -> &str {
    #[cfg(windows)]
    {
        // Preserve drive roots such as `C:\` or `C:/`.
        let mut s = raw;
        while s.len() > 3 && (s.ends_with('/') || s.ends_with('\\')) {
            s = &s[..s.len() - 1];
        }
        s
    }
    #[cfg(not(windows))]
    {
        let trimmed = raw.trim_end_matches('/');
        if trimmed.is_empty() && raw.starts_with('/') { "/" } else { trimmed }
    }
}

pub(super) fn read_dev_folder(scope: &FsPath, raw_path: &str) -> Result<Record, Failure> {
    let raw_path = strip_trailing_separators(raw_path);
    if !paths::local_absolute(raw_path) || raw_path.split(['/', '\\']).any(|seg| seg == "." || seg == "..") {
        return Err(INVALID);
    }
    let root = FsPath::new(raw_path);
    if !paths::under(scope, root) {
        return Err(INVALID);
    }
    let root_meta = fs::symlink_metadata(root).map_err(|_| INVALID)?;
    if is_symlink_or_reparse(&root_meta) || !root_meta.is_dir() {
        return Err(INVALID);
    }
    let canonical = paths::canonical(scope, root).ok_or(INVALID)?;
    if !paths::under(scope, &canonical) {
        return Err(INVALID);
    }
    let manifest_raw = read_regular_utf8(&canonical.join("manifest.json"), MANIFEST_LIMIT, MANIFEST)?;
    let mut manifest: Manifest = serde_json::from_str(&manifest_raw).map_err(|_| MANIFEST)?;
    manifest.name = manifest.name.trim().into();
    manifest.author = manifest.author.trim().into();
    manifest.license = manifest.license.trim().into();
    if !valid_manifest(&manifest) {
        return Err(MANIFEST);
    }

    let mut files = BTreeMap::new();
    let mut total = manifest_raw.len();
    let mut budget = MAX_DIR_ENTRIES;
    let wants_agents = manifest.permissions.iter().any(|p| p == AGENTS);
    for entry in fs::read_dir(&canonical).map_err(|_| INVALID)? {
        budget = budget.checked_sub(1).ok_or(LIMIT)?;
        let entry = entry.map_err(|_| INVALID)?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if matches!(
            name.as_str(),
            "manifest.json" | "preview.json" | "tsconfig.json" | "package.json" | "package-lock.json"
        ) {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|_| INVALID)?;
        if MODULE.is_match(&name) {
            if is_symlink_or_reparse(&meta) || !meta.is_file() {
                return Err(INVALID);
            }
            if files.len() >= MODULES {
                return Err(LIMIT);
            }
            let remaining = ZIP_LIMIT.saturating_sub(total);
            let text = read_regular_utf8(&path, remaining, INVALID)?;
            total = total.saturating_add(text.len());
            if total > ZIP_LIMIT {
                return Err(LIMIT);
            }
            files.insert(name, text);
        } else if name == "opencode" && wants_agents {
            if is_symlink_or_reparse(&meta) || !meta.is_dir() {
                return Err(INVALID);
            }
            collect_opencode_files(&path, &mut files, &mut total, &mut budget)?;
        }
    }

    if !valid_files(&manifest, &files) {
        return Err(INVALID);
    }

    let mut hasher = Sha256::new();
    hasher.update(b"codenomad-panel-dev-folder-v1\0");
    let manifest_bytes = serde_json::to_vec(&manifest).map_err(|_| MANIFEST)?;
    hasher.update((manifest_bytes.len() as u64).to_le_bytes());
    hasher.update(&manifest_bytes);
    for (name, text) in &files {
        hasher.update((name.len() as u64).to_le_bytes());
        hasher.update(name.as_bytes());
        hasher.update((text.len() as u64).to_le_bytes());
        hasher.update(text.as_bytes());
    }
    let digest = format!("{:x}", hasher.finalize());

    Ok(Record { manifest, files, digest, enabled: false, preferences: json!({}), plugin_id: None })
}

pub(super) async fn dev_folder(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    req: Request,
) -> Response {
    let remote = crate::auth::tls::https_only(&req).is_some();
    response(
        async {
            if remote || principal.0.is_cancelled() {
                return Err(DISABLED);
            }
            let body: DevFolderRequest = payload(req, REQUEST_LIMIT).await?;
            let path = body.path.trim().to_owned();
            if path.is_empty() {
                return Err(INVALID);
            }
            let scope = app.scope.clone();
            let permit = app.extension_jobs.clone().try_acquire_owned().map_err(|_| UNAVAILABLE)?;
            let record = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                read_dev_folder(&scope, &path)
            })
            .await
            .map_err(|_| UNAVAILABLE)??;
            if principal.0.is_cancelled() {
                return Err(DISABLED);
            }
            let requested_enabled = body.enabled;
            let id = record.manifest.id.clone();
            let digest = record.digest.clone();
            let (enabled, changed) = with_store_lock(&app, move |app| {
                let mut data = read(app)?;
                if let Some(position) = data.iter().position(|row| row.manifest.id == record.manifest.id) {
                    let existing = &data[position];
                    let same_publisher = existing.manifest.author == record.manifest.author
                        && existing.manifest.repository == record.manifest.repository;
                    let no_new_permissions =
                        record.manifest.permissions.iter().all(|p| existing.manifest.permissions.contains(p));
                    let next_enabled =
                        requested_enabled.unwrap_or_else(|| existing.enabled && same_publisher && no_new_permissions);
                    if existing.digest == record.digest && existing.enabled == next_enabled {
                        return Ok((next_enabled, false));
                    }
                    let preferences = existing.preferences.clone();
                    let preserved_plugin_id = same_publisher.then(|| existing.plugin_id.clone()).flatten();
                    let mut next = record;
                    next.enabled = next_enabled;
                    next.preferences = preferences;
                    next.plugin_id = preserved_plugin_id;
                    data[position] = next;
                    save(app, &data)?;
                    Ok((next_enabled, true))
                } else {
                    let next_enabled = requested_enabled.unwrap_or(false);
                    let mut next = record;
                    next.enabled = next_enabled;
                    data.push(next);
                    save(app, &data)?;
                    Ok((next_enabled, true))
                }
            })
            .await?;
            Ok(json!({
                "installed": true,
                "id": id,
                "digest": digest,
                "enabled": enabled,
                "changed": changed,
            }))
        }
        .await,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use std::{sync::Arc, time::Duration};

    fn sample_manifest(permissions: &[&str]) -> Value {
        json!({
            "id": "demo.devpanel",
            "name": "Dev Panel",
            "version": "0.1.0",
            "apiVersion": 1,
            "author": "Dev Author",
            "license": "MIT",
            "repository": "https://github.com/example/dev-panel",
            "permissions": permissions
        })
    }

    fn make_test_app(data_dir: &FsPath, scope: &FsPath) -> Shared {
        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: crate::auth::DEFAULT_USERNAME.into(),
            password: None,
            file: None,
            cookie: "dev_folder_test".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            data_dir.join("config.yaml").to_str().unwrap(),
        ));
        let (tx, _) = tokio::sync::mpsc::channel(1);
        Arc::new(crate::App::new(
            auth,
            0,
            data_dir.to_path_buf(),
            scope.to_path_buf(),
            false,
            settings,
            Value::Null,
            crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ))
    }

    #[test]
    fn reads_unpacked_folder_and_enforces_local_absolute_and_scope() {
        let root = crate::shared::test_dir("dev-folder-read");
        let panel_dir = root.join("panel");
        let outside_dir = crate::shared::test_dir("dev-folder-outside");
        fs::create_dir_all(&panel_dir).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();
        for dir in [&panel_dir, &outside_dir] {
            fs::write(
                dir.join("manifest.json"),
                serde_json::to_string_pretty(&sample_manifest(&["session.context", "panel.clipboard", "panel.links"]))
                    .unwrap(),
            )
            .unwrap();
            fs::write(
                dir.join("init.tsx"),
                "const ui = require('@rune/ui'); module.exports = { render() { return ui.text('ok'); } };",
            )
            .unwrap();
        }
        // Extra dev files beside modules (e.g. preview.json, README.md) are ignored cleanly.
        fs::write(panel_dir.join("preview.json"), "{\"context\":{\"sessionId\":\"ses_1\"}}").unwrap();
        fs::write(panel_dir.join("README.md"), "# Dev Panel").unwrap();

        let canonical_scope = dunce::canonicalize(&root).unwrap();
        let record = read_dev_folder(&canonical_scope, panel_dir.to_str().unwrap()).unwrap();
        assert_eq!(record.manifest.id, "demo.devpanel");
        assert!(record.files.contains_key("init.tsx"));
        assert!(!record.files.contains_key("preview.json"));
        assert!(!record.files.contains_key("README.md"));

        // Rejects relative paths, dot-segment traversals, UNC/device paths, and folders outside app.scope.
        assert!(read_dev_folder(&canonical_scope, "relative/path").is_err());
        assert!(read_dev_folder(&canonical_scope, &format!("{}/.", panel_dir.display())).is_err());
        assert!(read_dev_folder(&canonical_scope, &format!("{}\\.", panel_dir.display())).is_err());
        assert!(read_dev_folder(&canonical_scope, r"\\server\share\panel").is_err());
        assert!(read_dev_folder(&canonical_scope, r"\\.\pipe\panel").is_err());
        assert!(read_dev_folder(&canonical_scope, outside_dir.to_str().unwrap()).is_err());

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside_dir);
    }

    #[tokio::test]
    async fn dev_folder_endpoint_hot_reloads_and_preserves_enabled_until_new_permission_added() {
        let root = crate::shared::test_dir("dev-folder-http");
        let data_dir = root.join("data");
        let panel_dir = root.join("panel");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&panel_dir).unwrap();
        fs::write(
            panel_dir.join("manifest.json"),
            serde_json::to_string(&sample_manifest(&["session.context"])).unwrap(),
        )
        .unwrap();
        fs::write(panel_dir.join("init.tsx"), "module.exports = { render() { return null; } };").unwrap();

        let canonical_root = dunce::canonicalize(&root).unwrap();
        let app = make_test_app(&data_dir, &canonical_root);
        let principal = Principal(tokio_util::sync::CancellationToken::new());
        let router = super::super::scripts::routes().layer(Extension(principal)).with_state(app.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let post = |body: Value| {
            let client = client.clone();
            async move {
                let resp = client
                    .post(format!("http://{addr}/api/panel-scripts/dev-folder"))
                    .json(&body)
                    .send()
                    .await
                    .unwrap();
                let status = resp.status();
                let parsed: Value = resp.json().await.unwrap_or(Value::Null);
                (status, parsed)
            }
        };

        // 1. Initial load with enabled: true
        let (status, first) = post(json!({ "path": panel_dir, "enabled": true })).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(first["enabled"], true);
        assert_eq!(first["changed"], true);

        // 2. Same folder unchanged -> changed: false
        let (status, same) = post(json!({ "path": panel_dir })).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(same["changed"], false);
        assert_eq!(same["enabled"], true);

        // 3. Edit init.tsx -> hot-reloads in place keeping enabled: true
        fs::write(panel_dir.join("init.tsx"), "module.exports = { render() { return 'v2'; } };").unwrap();
        let (status, reloaded) = post(json!({ "path": panel_dir })).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(reloaded["changed"], true);
        assert_eq!(reloaded["enabled"], true);
        assert_ne!(reloaded["digest"], first["digest"]);

        // 4. Add a new permission without explicit enabled -> resets to disabled for consent
        fs::write(
            panel_dir.join("manifest.json"),
            serde_json::to_string(&sample_manifest(&["session.context", "panel.clipboard"])).unwrap(),
        )
        .unwrap();
        let (status, expanded) = post(json!({ "path": panel_dir })).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(expanded["changed"], true);
        assert_eq!(expanded["enabled"], false);

        // 5. Remote HTTPS channel is refused with 403 FORBIDDEN.
        let remote_router = super::super::scripts::routes()
            .layer(Extension(Principal(tokio_util::sync::CancellationToken::new())))
            .layer(Extension(crate::auth::tls::Channel {
                origin: "https://example.test:9898".into(),
                origins: Arc::from(["https://example.test:9898".to_owned()]),
                ingress: false,
                socket: tokio_util::sync::CancellationToken::new(),
                principal: Arc::new(std::sync::Mutex::new(None)),
            }))
            .with_state(app.clone());
        let remote_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let remote_addr = remote_listener.local_addr().unwrap();
        let remote_task = tokio::spawn(async move { axum::serve(remote_listener, remote_router).await.unwrap() });
        let remote_resp = client
            .post(format!("http://{remote_addr}/api/panel-scripts/dev-folder"))
            .json(&json!({ "path": panel_dir }))
            .send()
            .await
            .unwrap();
        assert_eq!(remote_resp.status(), StatusCode::FORBIDDEN);
        remote_task.abort();

        task.abort();
        let _ = fs::remove_dir_all(&root);
    }
}
