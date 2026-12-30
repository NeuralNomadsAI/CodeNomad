//! What an older CodeNomad installed in OpenCode: its plugin entries under `plugins/`, and the record of that
//! installation in the data folder. Only the entries it generated are removed; a file of the user stays.
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use serde_json::Value;

use crate::{Shared, fs_util::nofollow::read_regular_nofollow, opencode, opencode_folder};

const ENTRIES: [&str; 4] = ["codenomad", "session-pruning", "automation", "memory"];
/// Stays until this server holds the Missions: the move pauses them through it.
const MISSIONS: &str = "missions";
const RETIRED_RULES: [(&str, &[&str]); 3] = [
    ("codenomad", &["codenomad.ts", "codenomad-session-pruning.ts"]),
    ("codenomad.automation", &["codenomad-automation.ts"]),
    ("codenomad.memory", &["codenomad-memory.ts"]),
];
const MISSIONS_RULE: (&str, &[&str]) = ("codenomad.missions", &["codenomad-missions.ts"]);
const CONFIG_FILES: [&str; 2] = ["opencode.json", "opencode.jsonc"];
const RECORD: &str = "plugin-provision.json";

/// Why the Missions wait while an older CodeNomad runs.
pub const OLDER_RUNS: &str = "an older CodeNomad is still running, close it";

/// An older CodeNomad still running would lose, mid-session, what its plugin gives it: until it is closed, the Missions
/// do not move and its plugin stays.
pub async fn refuse_beside_older(app: &Shared) -> Result<(), String> {
    match crate::automation::older_runs(app).await {
        true => Err(OLDER_RUNS.into()),
        false => Ok(()),
    }
}

/// In the configuration folder the connected OpenCode reports, which it returns.
pub async fn leave(app: &Shared, endpoint: &opencode::Endpoint, missions: bool) -> Result<PathBuf, String> {
    let folder = opencode_folder::of(app, endpoint).await?;
    refuse_beside_older(app).await?;
    blocking(move || remove(&folder, missions).map(|()| folder)).await
}

/// In the folders this computer knows, for an OpenCode that is not running: the recorded one and the default one.
pub async fn leave_local(app: &Shared, missions: bool) -> Result<Vec<PathBuf>, String> {
    let record = app.data.join(RECORD);
    // The scripts of 2.0.7 go on reading it: see `answer_2_0_7_health`.
    let keep = crate::config::service_of_2_0_7();
    refuse_beside_older(app).await?;
    blocking(move || {
        let folders: Vec<PathBuf> = recorded(&record).into_iter().chain([default_folder()]).collect();
        clean(&record, &folders, missions, keep).map(|()| folders)
    })
    .await
}

/// Whether one of these folders holds an entry again: an older CodeNomad started since installs its own anew.
pub async fn returned(folders: Vec<PathBuf>, missions: bool) -> bool {
    let found = move || {
        let mut folders = folders.iter().filter(|folder| opencode_folder::allowed(folder));
        folders.any(|folder| entries(folder, missions).next().is_some())
    };
    tokio::task::spawn_blocking(found).await.unwrap_or(false)
}

/// The update scripts of a service installed by CodeNomad 2.0.7 roll a release back unless this file says that this
/// very process installed its plugins: none here. The folder it names stays, for [`leave_local`].
pub fn answer_2_0_7_health(data: &Path) -> io::Result<()> {
    let path = data.join(RECORD);
    let status = serde_json::json!({ "version": 1, "state": "provisioned", "pid": std::process::id(), "expected": 0,
        "features": [], "connections": 0, "discovery": recorded(&path) });
    crate::fs_util::private_io::write_private(&path, status.to_string().as_bytes())
}

/// The configuration folder the record names.
fn recorded(record: &Path) -> Option<PathBuf> {
    let document: Value = serde_json::from_slice(&fs::read(record).ok()?).ok()?;
    document["discovery"].as_str().map(PathBuf::from)
}

/// One folder that cannot be cleaned does not keep the others. The record stays until the Missions entry left too:
/// it names the folder where that entry is.
fn clean(record: &Path, folders: &[PathBuf], missions: bool, keep: bool) -> io::Result<()> {
    let mut cleaned = Ok(());
    for folder in folders.iter().filter(|folder| opencode_folder::allowed(folder)) {
        cleaned = cleaned.and(remove(folder, missions));
    }
    if missions && !keep && cleaned.is_ok() {
        match fs::remove_file(record) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
    }
    cleaned
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> io::Result<T> + Send + 'static) -> Result<T, String> {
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
    for path in entries(config, missions) {
        match fs::remove_file(path?) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
    }
    remove_residual_rules(config, missions);
    Ok(())
}

fn entrypoint_absent(path: &Path) -> bool {
    if crate::bench::checked_fixture_path(path).is_err() {
        return false;
    }
    matches!(fs::symlink_metadata(path), Err(err) if err.kind() == io::ErrorKind::NotFound)
}

/// Drops activation rules left in `opencode.json(c)` for retired CodeNomad plugins whose entrypoints are gone.
fn remove_residual_rules(config: &Path, missions: bool) {
    let plugins_dir = config.join("plugins");
    let mut expected = Vec::new();
    for (id, files) in RETIRED_RULES.into_iter().chain(missions.then_some(MISSIONS_RULE)) {
        if !files.iter().all(|name| entrypoint_absent(&plugins_dir.join(name))) {
            continue;
        }
        expected.push(id.to_owned());
        expected.push(format!("-{id}"));
    }
    if expected.is_empty() {
        return;
    }
    let refs: Vec<&str> = expected.iter().map(String::as_str).collect();
    for name in CONFIG_FILES {
        if let Err(err) = crate::plugin_controls::remove_exact_rules(&config.join(name), &refs) {
            crate::host::log_file::warn(
                "missions",
                &format!("Residual plugin rule cleanup skipped for {name}: {err:?}"),
            );
        }
    }
}

/// The entries CodeNomad generated in this folder.
fn entries(config: &Path, missions: bool) -> impl Iterator<Item = io::Result<PathBuf>> {
    ENTRIES.into_iter().chain(missions.then_some(MISSIONS)).filter_map(|feature| {
        let name = if feature == "codenomad" { "codenomad.ts".to_owned() } else { format!("codenomad-{feature}.ts") };
        let path = config.join("plugins").join(name);
        if let Err(err) = crate::bench::checked_fixture_path(&path) {
            return Some(Err(err));
        }
        let bytes = read_regular_nofollow(&path, 256 * 1024)?;
        let ours = std::str::from_utf8(&bytes)
            .is_ok_and(|source| generated(feature, source) || (feature == "automation" && legacy_automation(source)));
        ours.then_some(Ok(path))
    })
}

/// The exact entry the installer wrote.
fn generated(feature: &str, source: &str) -> bool {
    let marker = format!("// Managed by CodeNomad: {} lifecycle v1\n", feature.replace('-', " "));
    static SHAPE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"^import \{ (desktopPlugin|missionsPlugin) \} from "file:(?:[^"\\]|\\.)*"\nexport default (desktopPlugin|missionsPlugin)\(.+\)\n$"#,
        )
        .expect("static entry pattern")
    });
    source.strip_prefix(&marker).and_then(|rest| SHAPE.captures(rest)).is_some_and(|found| found[1] == found[2])
}

/// The entry of CodeNomad before its lifecycle entries: a re-export of its server's own plugin file.
fn legacy_automation(source: &str) -> bool {
    static SHAPE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"^export \{ default \} from ("(?:[^"\\]|\\.)*")\s*$"#).expect("static pattern")
    });
    let Some(found) = SHAPE.captures(source) else { return false };
    let Some(url) = serde_json::from_str::<String>(&found[1]).ok().and_then(|url| reqwest::Url::parse(&url).ok())
    else {
        return false;
    };
    let path = url.path();
    let prefix = path
        .strip_suffix("/opencode/automation-plugin.js")
        .or_else(|| path.strip_suffix("/opencode/automation-plugin.ts"));
    url.scheme() == "file" && prefix.is_some_and(|p| p.ends_with("/server/dist") || p.ends_with("/packages/server/src"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        clean(&record, std::slice::from_ref(&root), false, false).unwrap();
        assert!(record.exists() && !plugins.join("codenomad.ts").exists());
        clean(&record, std::slice::from_ref(&root), true, false).unwrap();
        assert!(!record.exists());

        // The health scripts of 2.0.7 read it after the cleanup too, and it goes on naming the folder.
        fs::write(&record, json!({ "discovery": &root, "pid": 1 }).to_string()).unwrap();
        answer_2_0_7_health(&root).unwrap();
        clean(&record, std::slice::from_ref(&root), true, true).unwrap();
        let status: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
        assert_eq!(
            (status["state"].as_str(), status["pid"].as_u64()),
            (Some("provisioned"), Some(std::process::id().into()))
        );
        assert_eq!(status["features"].as_array().map(Vec::len), status["expected"].as_u64().map(|n| n as usize));
        assert_eq!(recorded(&record), Some(root.clone()));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn residual_plugin_rules_leave_with_their_plugins_without_touching_others() {
        let root = crate::shared::test_dir("older-install-rules");
        let plugins = root.join("plugins");
        fs::create_dir_all(&plugins).unwrap();
        let entry = |feature: &str, export: &str| {
            format!(
                "// Managed by CodeNomad: {feature} lifecycle v1\nimport {{ {export} }} from \
                 \"file:///x/{}.mjs\"\nexport default {export}(\"/x/presence\")\n",
                "a".repeat(64)
            )
        };
        let edited = entry("codenomad", "desktopPlugin") + "// user edit\n";
        fs::write(plugins.join("codenomad.ts"), &edited).unwrap();
        fs::write(plugins.join("codenomad-memory.ts"), entry("memory", "desktopPlugin")).unwrap();
        fs::write(plugins.join("codenomad-missions.ts"), entry("missions", "missionsPlugin")).unwrap();

        let json_path = root.join("opencode.json");
        let jsonc_path = root.join("opencode.jsonc");
        fs::write(
            &json_path,
            json!({
                "plugins": [
                    "@neuralnomads/opencode-blender@^0.5.0",
                    "codenomad",
                    "-codenomad.automation",
                    "codenomad.memory",
                    "codenomad.missions",
                    "-codenomad.missions",
                ],
                "keep": true
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            &jsonc_path,
            "\u{feff}{\n  // Keep this comment\n  \"plugins\": [\n    \"codenomad.missions\"\n  ]\n}\n",
        )
        .unwrap();

        remove(&root, false).unwrap();
        let after_first: Value = serde_json::from_str(&fs::read_to_string(&json_path).unwrap()).unwrap();
        assert_eq!(after_first["keep"], true);
        assert_eq!(
            after_first["plugins"],
            json!(["@neuralnomads/opencode-blender@^0.5.0", "codenomad", "codenomad.missions", "-codenomad.missions"])
        );
        let first_jsonc = fs::read_to_string(&jsonc_path).unwrap();
        assert!(first_jsonc.contains("codenomad.missions"));

        fs::remove_file(plugins.join("codenomad.ts")).unwrap();
        fs::write(plugins.join("codenomad-session-pruning.ts"), &edited).unwrap();
        remove(&root, true).unwrap();
        assert!(!plugins.join("codenomad-missions.ts").exists());
        let after_second: Value = serde_json::from_str(&fs::read_to_string(&json_path).unwrap()).unwrap();
        assert_eq!(after_second["keep"], true);
        assert_eq!(after_second["plugins"], json!(["@neuralnomads/opencode-blender@^0.5.0", "codenomad"]));
        let second_jsonc = fs::read_to_string(&jsonc_path).unwrap();
        assert!(second_jsonc.starts_with('\u{feff}'));
        assert!(second_jsonc.contains("// Keep this comment"));
        assert!(!second_jsonc.contains("codenomad.missions"));
        fs::remove_dir_all(root).unwrap();

        let empty = crate::shared::test_dir("older-install-empty");
        fs::create_dir_all(&empty).unwrap();
        remove(&empty, true).unwrap();
        assert!(!empty.join("opencode.json").exists());
        assert!(!empty.join("opencode.jsonc").exists());
        fs::remove_dir_all(empty).unwrap();

        let broken = crate::shared::test_dir("older-install-broken");
        let broken_plugins = broken.join("plugins");
        fs::create_dir_all(&broken_plugins).unwrap();
        fs::write(broken_plugins.join("codenomad-memory.ts"), entry("memory", "desktopPlugin")).unwrap();
        fs::write(broken.join("opencode.json"), "{ invalid").unwrap();
        remove(&broken, true).unwrap();
        assert!(!broken_plugins.join("codenomad-memory.ts").exists());
        assert_eq!(fs::read_to_string(broken.join("opencode.json")).unwrap(), "{ invalid");
        fs::remove_dir_all(broken).unwrap();
    }
}
