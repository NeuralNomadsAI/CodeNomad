use super::{CancellationToken, Duration, fs, json, lifecycle, provision, test_app};
use provision::{Paths, install, install_checked, namespace};
use std::path::{Path, PathBuf};

const BUNDLE: &[u8] = b"export const desktopPlugin = () => ({}), missionsPlugin = () => ({})\n";

struct Scratch(PathBuf, Option<PathBuf>);

impl Scratch {
    fn new() -> Self {
        Self(crate::shared::test_dir("provision-recovery"), None)
    }

    fn paths(&self) -> Paths {
        namespace(self.0.join("opencode").to_str().unwrap()).unwrap()
    }

    fn alias(&mut self, link: &Path, target: &Path) {
        assert!(self.1.is_none() && link.starts_with(&self.0) && target.starts_with(&self.0));
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let result = std::process::Command::new("cmd")
                .creation_flags(0x0800_0000)
                .args(["/d", "/c", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .unwrap();
            assert!(result.status.success(), "mklink /J failed");
        }
        self.1 = Some(link.to_owned());
        assert_eq!(fs::canonicalize(link).unwrap(), fs::canonicalize(target).unwrap());
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Some(link) = &self.1 {
            #[cfg(unix)]
            let removed = fs::remove_file(link);
            #[cfg(windows)]
            let removed = fs::remove_dir(link);
            if removed.is_err() {
                return;
            }
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(windows)]
#[test]
fn long_local_storage_reopens_for_both_plugins_without_losing_leases() {
    use std::os::windows::ffi::OsStrExt;
    let root = Scratch::new();
    // At 257 UTF-16 units the canonical path keeps its verbatim prefix.
    // Cross that boundary first at presence, then at the feature directory.
    for parent_len in [162usize, 171] {
        let padding = parent_len.saturating_sub(root.0.as_os_str().encode_wide().count() + 1);
        let config = root.0.join("x".repeat(padding)).join("opencode");
        fs::create_dir_all(&config).unwrap();
        let paths = namespace(config.to_str().unwrap()).unwrap();
        let old = install("codenomad", BUNDLE, None, &paths, "old backend").unwrap();
        let missions = install("missions", BUNDLE, None, &paths, "missions").unwrap();
        let new = install("codenomad", BUNDLE, None, &paths, "new backend").unwrap();
        assert_eq!(new.lease.parent(), old.lease.parent());
        assert_eq!(fs::read(old.lease).unwrap(), b"old backend");
        assert_eq!(fs::read(missions.lease).unwrap(), b"missions");
        assert_eq!(fs::read(new.lease).unwrap(), b"new backend");
    }
}

#[test]
fn watched_alias_in_retained_storage_migrates_without_moving_old_leases() {
    let mut root = Scratch::new();
    let paths = root.paths();
    let earlier = Paths { config: paths.config.clone(), data: root.0.join("older") };
    let old = install("codenomad", b"old", None, &earlier, "old backend").unwrap();
    let watched = paths.config.join("nested").join("older");
    fs::create_dir_all(watched.parent().unwrap()).unwrap();
    fs::rename(&earlier.data, &watched).unwrap();
    root.alias(&earlier.data, &watched);

    let new = install("codenomad", BUNDLE, None, &paths, "new backend").unwrap();
    let prior = old.lease.parent().unwrap();
    let destination = paths.data.join("codenomad").join("presence");
    assert_eq!(new.lease.parent(), Some(destination.as_path()));
    assert_eq!(fs::read(&old.lease).unwrap(), b"old backend");
    assert_eq!(fs::read_dir(prior).unwrap().count(), 1);
    assert!(fs::read_to_string(new.entry).unwrap().contains(&json!([destination, prior]).to_string()));
}

#[cfg(windows)]
#[test]
fn long_storage_rejects_verbatim_input_and_watched_junction_with_missing_tail() {
    let mut root = Scratch::new();
    let mut paths = root.paths();
    let nested = "x".repeat(200);
    let watched = paths.config.join(&nested);
    fs::create_dir_all(&watched).unwrap();
    let alias = root.0.join("alias");
    root.alias(&alias, &paths.config);

    for data in [fs::canonicalize(&root.0).unwrap().join("outside"), alias.join(&nested).join("missing")] {
        paths.data = data;
        assert!(install("codenomad", BUNDLE, None, &paths, "").is_err());
        assert!(!paths.data.try_exists().unwrap());
    }
}

#[test]
fn watched_alias_above_new_storage_refuses_missing_tail_before_creation() {
    let mut root = Scratch::new();
    let paths = root.paths();
    fs::create_dir_all(&paths.config).unwrap();
    root.alias(paths.data.parent().unwrap(), &paths.config);

    let result = install("codenomad", BUNDLE, None, &paths, "");
    assert_eq!(fs::read_dir(&paths.config).unwrap().count(), 0, "wrote under discovery: {result:?}");
    assert!(result.is_err());
}

#[test]
fn watched_alias_at_presence_preserves_entry_and_existing_lease() {
    let mut root = Scratch::new();
    let paths = root.paths();
    let old = install("codenomad", b"old", None, &paths, "old backend").unwrap();
    let entry = fs::read(&old.entry).unwrap();
    let prior = old.lease.parent().unwrap();
    let watched = paths.config.join("watched");
    fs::rename(prior, &watched).unwrap();
    root.alias(prior, &watched);

    let result = install("codenomad", BUNDLE, None, &paths, "new backend");
    assert_eq!(fs::read_dir(&watched).unwrap().count(), 1, "another watched lease: {result:?}");
    assert_eq!(fs::read(old.lease).unwrap(), b"old backend");
    assert_eq!(fs::read(old.entry).unwrap(), entry);
    assert!(result.is_err());
}

#[derive(PartialEq)]
enum Loss {
    Lease,
    DirectoryAtHeartbeat,
    DirectoryAtReconnect,
}

#[tokio::test]
async fn reconnect_restores_a_lost_backend_lease() {
    recover("reconnect_restores_a_lost_backend_lease", Loss::Lease).await;
}

#[tokio::test]
async fn lost_presence_directory_recovers_on_heartbeat() {
    recover("lost_presence_directory_recovers_on_heartbeat", Loss::DirectoryAtHeartbeat).await;
}

#[tokio::test]
async fn lost_presence_directory_recovers_on_reconnect() {
    recover("lost_presence_directory_recovers_on_reconnect", Loss::DirectoryAtReconnect).await;
}

async fn recover(test: &str, loss: Loss) {
    // The lifecycle is process-wide. Only the child owns the test environment and starts it.
    let root = Scratch::new();
    if std::env::var_os("CNRS_TEST_LEASE_CHILD").is_none() {
        let assets = root.0.join("assets");
        fs::create_dir_all(assets.join("codenomad")).unwrap();
        fs::write(assets.join("codenomad/plugin.mjs"), BUNDLE).unwrap();
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap());
        child.env_clear();
        #[cfg(windows)]
        child.creation_flags(0x0800_0000).env("SystemRoot", std::env::var_os("SystemRoot").unwrap());
        child
            .args(["--exact", &format!("bundled_plugins::tests::provision_recovery::{test}")])
            .env("CNRS_TEST_LEASE_CHILD", "1")
            .env("CNRS_PROVISION_PLUGINS", "1")
            .env("CODENOMAD_NATIVE_PARENT", "1")
            .env("CNRS_PLUGIN_ASSETS", assets)
            .env("CNRS_PLUGIN_PROFILE_ROOT", &root.0)
            .env("TEMP", &root.0)
            .env("TMP", &root.0)
            .env("TMPDIR", &root.0);
        let result = crate::shared::test_child_output(&mut child).await.unwrap();
        let out = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && out.contains("1 passed"),
            "{out}\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }

    let paths = root.paths();
    fs::create_dir_all(&paths.config).unwrap();
    let config = paths.config.clone();
    let router = axum::Router::new().route(
        "/api/config",
        axum::routing::get(move || async move { axum::Json(json!([{"type":"directory","path":config}])) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let stub = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let app = test_app(&root.0);
    app.native.replace_test_endpoint(address);
    let stop = CancellationToken::new();
    let task = lifecycle::start(&app, stop.clone()).unwrap().unwrap();
    lifecycle::prepare(&app, &app.native.endpoint().unwrap()).await;
    let lease = |feature: &str| {
        let status: serde_json::Value =
            serde_json::from_slice(&fs::read(root.0.join("plugin-provision.json")).unwrap()).unwrap();
        assert_eq!(status["state"], "provisioned", "{status}");
        let rows = status["features"].as_array().unwrap();
        let row = rows.iter().find(|row| row["feature"] == feature).unwrap();
        paths.data.join(feature).join("presence").join(row["lease"].as_str().unwrap())
    };
    let original = lease("codenomad");
    let other = install("codenomad", BUNDLE, None, &paths, "other backend").unwrap();
    let expected = fs::read(&original).unwrap();
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&expected).unwrap()["automation"], true);
    let missions = lease("missions");
    let heartbeat = || fs::metadata(&missions).unwrap().modified().unwrap();
    let initial = heartbeat();
    let other_lease = if loss == Loss::Lease {
        fs::remove_file(&original).unwrap();
        other.lease
    } else {
        let backup = root.0.join("previous-presence");
        fs::rename(original.parent().unwrap(), &backup).unwrap();
        backup.join(other.lease.file_name().unwrap())
    };
    if loss != Loss::DirectoryAtReconnect {
        tokio::time::timeout(Duration::from_secs(8), async {
            while heartbeat() <= initial {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(fs::read(&original).expect("lease missing after heartbeat"), expected);
    }
    if loss == Loss::Lease {
        fs::remove_file(&original).unwrap();
    }
    if loss != Loss::DirectoryAtHeartbeat {
        app.native.replace_test_endpoint(address);
    }
    let endpoint = app.native.endpoint().unwrap();
    lifecycle::prepare(&app, &endpoint).await;
    assert!(lifecycle::has_strict_ready_lease(&app, &endpoint));
    let current = lease("codenomad");
    assert_eq!(current, original);
    let recovered = fs::read(&current);
    stop.cancel();
    task.await.unwrap().unwrap();
    stub.abort();
    assert_eq!(fs::read(other_lease).unwrap(), b"other backend");
    assert!(!current.exists());
    assert_eq!(recovered.expect("lease missing after reconnect to same root"), expected);
}

#[test]
fn interrupted_migration_keeps_a_working_entry() {
    let root = Scratch::new();
    let paths = root.paths();
    let old = install("memory", BUNDLE, None, &paths, "").unwrap();
    let original = fs::read(&old.entry).unwrap();
    let new = paths.config.join("plugins/codenomad.ts");
    // Retire the connection as soon as the legacy entry disappears.
    let result = install_checked("codenomad", BUNDLE, None, &paths, "", || old.entry.exists(), &mut vec![]);
    assert!(
        new.is_file() || fs::read(&old.entry).ok() == Some(original),
        "lost both old and unified plugin entries: {result:?}"
    );
}

#[test]
fn migration_at_presence_capacity_never_publishes_an_unreadable_entry() {
    let root = Scratch::new();
    let paths = root.paths();
    // The old lease predates discovery of this root.
    let watched = Paths { config: root.0.join("seed"), data: paths.config.join("0") };
    let mut old = install("codenomad", BUNDLE, None, &watched, "").unwrap();
    fs::rename(watched.config.join("plugins"), paths.config.join("plugins")).unwrap();
    old.entry = paths.config.join("plugins/codenomad.ts");
    let source = fs::read_to_string(&old.entry).unwrap();
    for count in [7, 8] {
        let dirs: Vec<_> =
            (0..count).map(|i| paths.config.join(i.to_string()).join("codenomad").join("presence")).collect();
        let original = source.replace(&json!(dirs[0]).to_string(), &json!(dirs).to_string());
        assert_ne!(source, original);
        fs::write(&old.entry, &original).unwrap();
        match install("codenomad", BUNDLE, None, &paths, "") {
            Ok(_) => {
                install("codenomad", BUNDLE, None, &paths, "")
                    .unwrap_or_else(|e| panic!("cannot reopen migrated entry with {count} original paths: {e}"));
            }
            Err(_) if count == 8 => assert_eq!(fs::read_to_string(&old.entry).unwrap(), original),
            Err(e) => panic!("migration below capacity failed: {e}"),
        }
        assert!(old.lease.is_file());
    }
}

#[test]
fn migrated_missions_shares_the_desktop_bundle_with_separate_presence() {
    let root = Scratch::new();
    let paths = root.paths();
    let earlier = Paths { config: paths.config.clone(), data: root.0.join("older") };
    let old = install("missions", b"old", None, &earlier, "").unwrap();
    let desktop = install("codenomad", BUNDLE, None, &paths, "").unwrap();
    let missions = install("missions", BUNDLE, None, &paths, "").unwrap();
    assert!(old.lease.is_file());
    assert_ne!(desktop.lease.parent(), missions.lease.parent());
    assert_eq!(missions.lease.parent(), old.lease.parent());
    assert!(fs::read_to_string(&missions.entry).unwrap().contains(&json!(old.lease.parent()).to_string()));
    let import =
        |entry| fs::read_to_string(entry).unwrap().lines().nth(1).unwrap().split_once(" from ").unwrap().1.to_owned();
    assert_eq!(import(desktop.entry), import(missions.entry));
}

#[test]
fn discovery_root_named_codenomad_never_contains_the_heartbeat() {
    let root = Scratch::new();
    for name in ["opencode", ".codenomad", ".CodeNomad"] {
        let paths = namespace(root.0.join(name).to_str().unwrap()).unwrap();
        let sibling = if name == "opencode" { ".codenomad" } else { ".codenomad-plugins" };
        assert_eq!(paths.data.parent().unwrap(), root.0.join(sibling));
        let installed = install("codenomad", BUNDLE, None, &paths, "").unwrap();
        assert!(!installed.lease.starts_with(&paths.config), "heartbeat inside discovery root: {:?}", installed.lease);
    }
}
