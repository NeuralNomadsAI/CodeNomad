//! The `version` in the `package.json` of a plugin installed from Git, read where OpenCode keeps the package (its
//! `@opencode/Npm` `resolve`, 2.6.7). Read only, and only for the running commit: any doubt gives none, and the commit
//! is shown.
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{
    snapshot::PackageVersionInfo,
    spec::{git_alias, git_plugin_revision, is_hex_revision, valid_package_name},
};
use crate::{fs_util::nofollow::read_regular_nofollow, opencode_settings::has_control_chars};

const MOST: usize = 64;
const MANIFEST: usize = 64 * 1024;
const LOCK: usize = 4 * 1024 * 1024;

/// By spec, the version of each Git plugin of `runtime`, OpenCode's plugin inventory.
pub(super) async fn read(config: Option<PathBuf>, runtime: &[Value]) -> HashMap<String, PackageVersionInfo> {
    let sources: Vec<(String, String)> = runtime
        .iter()
        .filter(|entry| entry["source"]["type"] == "package")
        .filter_map(|entry| {
            let target = entry["source"]["target"].as_str()?;
            let revision = git_plugin_revision(target, entry["source"]["version"].as_str())?;
            Some((target.to_owned(), revision.to_owned()))
        })
        .take(MOST)
        .collect();
    if sources.is_empty() {
        return HashMap::new();
    }
    let read = tokio::task::spawn_blocking(move || {
        let Some(cache) = crate::sessions::history::cache_directory(config.as_deref()) else { return HashMap::new() };
        let found = sources.into_iter().filter_map(|(target, revision)| {
            let version = version(&cache, &target, &revision)?;
            Some((target, PackageVersionInfo { revision, version }))
        });
        found.collect()
    });
    read.await.unwrap_or_default()
}

fn version(cache: &Path, target: &str, revision: &str) -> Option<String> {
    let root = newest_generation(&cache.join("npm").join(key(target)))?;
    let name = match git_alias(target) {
        Some(name) => name,
        None => {
            let manifest = json(&root.join("package.json"), MANIFEST)?;
            let dependencies = manifest["dependencies"].as_object().filter(|all| all.len() == 1)?;
            dependencies.keys().next()?.clone()
        }
    };
    if !valid_package_name(&name) {
        return None;
    }
    // The commit npm locked: the first of its two lock files that names one.
    let locked = ["package-lock.json", "node_modules/.package-lock.json"].into_iter().find_map(|file| {
        let lock = json(&root.join(file), LOCK)?;
        let resolved = lock["packages"][format!("node_modules/{name}")]["resolved"].as_str()?;
        let commit = resolved.rsplit_once('#')?.1.split("::").next()?;
        is_hex_revision(commit).then(|| commit.to_owned())
    })?;
    if locked != revision {
        return None;
    }
    let manifest = json(&root.join("node_modules").join(&name).join("package.json"), MANIFEST)?;
    let version = manifest["version"].as_str()?;
    let shown = (1..=256).contains(&version.encode_utf16().count())
        && version == crate::shared::js_trim(version)
        && !has_control_chars(version);
    shown.then(|| version.to_owned())
}

fn json(path: &Path, limit: usize) -> Option<Value> {
    serde_json::from_slice(&read_regular_nofollow(path, limit)?).ok()
}

/// OpenCode installs each update in a folder numbered after the last, and marks a refused one `<number>.rejected`.
fn newest_generation(root: &Path) -> Option<PathBuf> {
    let names: Vec<String> =
        fs::read_dir(root).ok()?.take(1024).filter_map(|entry| entry.ok()?.file_name().into_string().ok()).collect();
    names
        .iter()
        .filter(|name| !names.contains(&format!("{name}.rejected")))
        .filter_map(|name| Some((name.parse::<u64>().ok()?, name)))
        .max()
        .map(|(_, name)| root.join(name))
}

/// The folder OpenCode names after a Git spec: `git-<last segment>-<hash of the spec>`.
fn key(spec: &str) -> String {
    let head = spec.split('#').next().unwrap_or(spec);
    let decoded = percent_encoding::percent_decode_str(head).decode_utf8().map_or_else(|_| head.into(), |d| d);
    let repository = match decoded.len().checked_sub(4) {
        Some(end) if decoded.get(end..).is_some_and(|tail| tail.eq_ignore_ascii_case(".git")) => &decoded[..end],
        _ => &decoded[..],
    };
    let last = repository.rsplit(['/', ':', '\\']).next().unwrap_or_default();
    let mut slug = String::new();
    let mut replaced = false;
    for c in last.chars() {
        let kept = c.is_ascii_alphanumeric() || "._-".contains(c);
        if kept {
            slug.push(c);
        } else if !replaced {
            slug.push('-');
        }
        replaced = !kept;
    }
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "repository" } else { slug };
    let hash = format!("{:x}", Sha256::digest(spec.as_bytes()));
    format!("git-{slug}-{}", &hash[..12])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wrong folder name would not be seen: the commit would show, as if nothing were known.
    #[test]
    fn the_version_is_read_where_opencode_2_6_7_installs_a_git_plugin() {
        let cache = crate::shared::test_dir("git-versions");
        let spec = "git+https://example.com/acme/My%20Plugin.git#main";
        assert_eq!(key(spec), "git-My-Plugin-7b3e5a0b1c82");
        let revision = "a".repeat(40);
        let install = cache.join("npm").join(key(spec)).join("2");
        let package = install.join("node_modules/@acme/plugin");
        fs::create_dir_all(&package).unwrap();
        fs::write(install.join("package.json"), r#"{"dependencies":{"@acme/plugin":"x"}}"#).unwrap();
        let resolved = format!("git+ssh://git@example.com/acme/plugin.git#{revision}");
        let lock = serde_json::json!({ "packages": { "node_modules/@acme/plugin": { "resolved": resolved } } });
        fs::write(install.join("package-lock.json"), lock.to_string()).unwrap();
        fs::write(package.join("package.json"), r#"{"version":"1.4.0"}"#).unwrap();
        assert_eq!(version(&cache, spec, &revision).as_deref(), Some("1.4.0"));
        // Another commit is running than the one installed last.
        assert_eq!(version(&cache, spec, &"b".repeat(40)), None);
        fs::remove_dir_all(cache).unwrap();
    }
}
