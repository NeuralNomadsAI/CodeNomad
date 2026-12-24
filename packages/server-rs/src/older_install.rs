//! What an older CodeNomad installed in OpenCode: its plugin entries under `plugins/`, and the record of that
//! installation in the data folder. Only the entries it generated are removed; a file of the user stays.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde_json::Value;

use crate::{Shared, fs_util::nofollow::read_regular_nofollow, opencode, opencode_folder};

const ENTRIES: [&str; 4] = ["codenomad", "session-pruning", "automation", "memory"];
/// Stays until this server holds the Missions: the move pauses them through it.
const MISSIONS: &str = "missions";
const RECORD: &str = "plugin-provision.json";

/// In the configuration folder the connected OpenCode reports.
pub async fn leave(app: &Shared, endpoint: &opencode::Endpoint, missions: bool) -> Result<(), String> {
    let folder = opencode_folder::of(app, endpoint).await?;
    blocking(move || remove(&folder, missions)).await
}

/// In the folders this computer knows, for an OpenCode that is not running: the recorded one and the default one.
pub async fn leave_local(app: &Shared, missions: bool) -> Result<(), String> {
    let record = app.data.join(RECORD);
    blocking(move || {
        let recorded = fs::read(&record).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        let recorded = recorded.and_then(|doc| doc["discovery"].as_str().map(PathBuf::from));
        clean(&record, recorded.into_iter().chain([default_folder()]), missions)
    })
    .await
}

/// One folder that cannot be cleaned does not keep the others. The record stays until the Missions entry left too:
/// it names the folder where that entry is.
fn clean(record: &Path, folders: impl Iterator<Item = PathBuf>, missions: bool) -> io::Result<()> {
    let mut cleaned = Ok(());
    for folder in folders.filter(|folder| opencode_folder::allowed(folder)) {
        cleaned = cleaned.and(remove(&folder, missions));
    }
    if missions && cleaned.is_ok() {
        match fs::remove_file(record) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
    }
    cleaned
}

async fn blocking(work: impl FnOnce() -> io::Result<()> + Send + 'static) -> Result<(), String> {
    tokio::task::spawn_blocking(work).await.map_err(|err| err.to_string())?.map_err(|err| err.to_string())
}

/// OpenCode's own default.
fn default_folder() -> PathBuf {
    let var = |name| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    var("OPENCODE_CONFIG_DIR").unwrap_or_else(|| {
        var("XDG_CONFIG_HOME").unwrap_or_else(|| crate::settings::document::home().join(".config")).join("opencode")
    })
}

/// OpenCode unloads a plugin when its entry disappears. The payloads stay, inert.
fn remove(config: &Path, missions: bool) -> io::Result<()> {
    for feature in ENTRIES.into_iter().chain(missions.then_some(MISSIONS)) {
        let name = if feature == "codenomad" { "codenomad.ts".to_owned() } else { format!("codenomad-{feature}.ts") };
        let path = config.join("plugins").join(name);
        crate::bench::checked_fixture_path(&path)?;
        let Some(bytes) = read_regular_nofollow(&path, 256 * 1024) else { continue };
        let ours = std::str::from_utf8(&bytes)
            .is_ok_and(|source| generated(feature, source) || (feature == "automation" && legacy_automation(source)));
        if ours
            && let Err(err) = fs::remove_file(&path)
            && err.kind() != io::ErrorKind::NotFound
        {
            return Err(err);
        }
    }
    Ok(())
}

/// The exact entry the installer wrote.
fn generated(feature: &str, source: &str) -> bool {
    let marker = format!("// Managed by CodeNomad: {} lifecycle v1\n", feature.replace('-', " "));
    let shape = regex::Regex::new(
        r#"^import \{ (desktopPlugin|missionsPlugin) \} from "file:(?:[^"\\]|\\.)*"\nexport default (desktopPlugin|missionsPlugin)\(.+\)\n$"#,
    )
    .expect("static entry pattern");
    source.strip_prefix(&marker).and_then(|rest| shape.captures(rest)).is_some_and(|found| found[1] == found[2])
}

/// The entry of CodeNomad before its lifecycle entries: a re-export of its server's own plugin file.
fn legacy_automation(source: &str) -> bool {
    let shape = regex::Regex::new(r#"^export \{ default \} from ("(?:[^"\\]|\\.)*")\s*$"#).expect("static pattern");
    let Some(found) = shape.captures(source) else { return false };
    let Some(url) = serde_json::from_str::<String>(&found[1]).ok().and_then(|url| reqwest::Url::parse(&url).ok())
    else {
        return false;
    };
    let tail = regex::Regex::new(r"(?:/server/dist|/packages/server/src)/opencode/automation-plugin\.(?:js|ts)$")
        .expect("static pattern");
    url.scheme() == "file" && tail.is_match(url.path())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_codenomad_generated_leaves_and_missions_wait_for_the_move() {
        let root = crate::shared::test_dir("older-install");
        let plugins = root.join("plugins");
        fs::create_dir_all(&plugins).unwrap();
        let entry = |feature: &str, export: &str| {
            format!(
                "// Managed by CodeNomad: {feature} lifecycle v1\nimport {{ {export} }} from \
                 \"file:///x/{}.mjs\"\nexport default {export}(\"/x/presence\")\n",
                "a".repeat(64)
            )
        };
        let ours = [
            ("codenomad.ts", entry("codenomad", "desktopPlugin")),
            ("codenomad-session-pruning.ts", entry("session pruning", "desktopPlugin")),
            ("codenomad-memory.ts", entry("memory", "desktopPlugin")),
            (
                "codenomad-automation.ts",
                "export { default } from \"file:///a/packages/server/src/opencode/automation-plugin.ts\"\n".to_owned(),
            ),
        ];
        let missions = ("codenomad-missions.ts", entry("missions", "missionsPlugin"));
        // Edited by the user, or theirs under a name of ours.
        let kept = [
            ("mine.ts", entry("codenomad", "desktopPlugin")),
            ("codenomad-other.ts", "export default {}\n".to_owned()),
        ];
        for (name, source) in ours.iter().chain([&missions]).chain(&kept) {
            fs::write(plugins.join(name), source).unwrap();
        }

        remove(&root, false).unwrap();
        assert!(ours.iter().all(|(name, _)| !plugins.join(name).exists()));
        assert!(plugins.join(missions.0).exists());
        remove(&root, true).unwrap();
        assert!(!plugins.join(missions.0).exists());
        assert!(kept.iter().all(|(name, _)| plugins.join(name).exists()));

        let edited = entry("codenomad", "desktopPlugin") + "// mine\n";
        fs::write(plugins.join("codenomad.ts"), &edited).unwrap();
        remove(&root, true).unwrap();
        assert_eq!(fs::read_to_string(plugins.join("codenomad.ts")).unwrap(), edited);

        // The record stays while the Missions entry does.
        let record = root.join(RECORD);
        fs::write(&record, "{}").unwrap();
        fs::write(plugins.join("codenomad.ts"), &ours[0].1).unwrap();
        clean(&record, [root.clone()].into_iter(), false).unwrap();
        assert!(record.exists() && !plugins.join("codenomad.ts").exists());
        clean(&record, [root.clone()].into_iter(), true).unwrap();
        assert!(!record.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
