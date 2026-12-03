use super::*;
#[cfg(windows)]
use codenomad_desktop_webview::{ViewKind, resolve_storage};
use std::{fs::FileTimes, time::SystemTime};

struct TestRoot(PathBuf);

impl TestRoot {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("rune-profile-{}", nonce().unwrap()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn selection(&self) -> Selection {
        Selection::new(
            None,
            &self.0,
            &self.0,
            self.0.join("roaming/CodeNomad"),
            &self.0,
        )
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_entry(selection: &Selection, name: &str) {
    let directory = selection.directory();
    fs::create_dir_all(&directory).unwrap();
    write_choices(
        &directory,
        Map::from_iter([(selection.choice_key(), Value::String(name.into()))]),
    )
    .unwrap();
}

#[test]
#[cfg(windows)]
fn pascals_remembered_windows_profile_selects_the_tauri_cookie_paths() {
    let fixture = TestRoot::new();
    let home = Path::new(r"C:\Users\Admin");
    let selection = Selection::new(
        Some("~/.config/CodeNomad/../codenomad/CONFIG.json"),
        home,
        home,
        fixture.0.join("roaming/CodeNomad"),
        &fixture.0,
    );
    const KEY: &str = "76d0f163a4643304851f3ed133da92c284f3f09eb3df8fc6b4dc086b479cce23";
    assert_eq!(selection.choice_key(), KEY);
    let dir = selection.directory();
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(selection.electron_base.join("scopes/dev-6e9e384a83d5f6f0")).unwrap();
    let file = dir.join(CHOICES);
    fs::write(
        &file,
        format!(r#"{{"version":1,"choices":{{"{KEY}":"dev"}}}}"#),
    )
    .unwrap();
    let local = fixture.0.join("local");
    let preview = |key| {
        resolve_storage(
            key,
            &selection.config_identity,
            &selection.default_identity,
            &local,
            ViewKind::WebPreview,
        )
    };
    let (key, pinned) = selection.resolve(None, None, true).unwrap();
    assert_eq!(key, "dev");
    assert!(!pinned);
    let dev = preview(&key);
    assert_eq!(
        dev.storage_directory,
        local.join(
            "ai.neuralnomads.codenomad.client-v2/scopes/dev-6e9e384a83d5f6f0/browser/shared-v1"
        )
    );
    let sidecar = resolve_storage(
        &key,
        &selection.config_identity,
        &selection.default_identity,
        &local,
        ViewKind::SideCar,
    );
    assert_eq!(
        sidecar.storage_directory,
        dev.webview_data_directory.join("sidecars/shared-v1")
    );
    assert_ne!(sidecar.data_store_identifier, dev.data_store_identifier);

    fs::write(
        file,
        format!(r#"{{"version":1,"choices":{{"{KEY}":"default"}}}}"#),
    )
    .unwrap();
    let (key, pinned) = selection.resolve(None, None, true).unwrap();
    assert_eq!(key, "stable");
    assert!(!pinned);
    let stable = preview(&key);
    assert_eq!(
        stable.storage_directory,
        local.join("ai.neuralnomads.codenomad.client-v2/browser/shared-v1")
    );
    assert_ne!(stable.data_store_identifier, dev.data_store_identifier);
}

#[test]
fn overrides_and_unpackaged_runs_do_not_change_the_remembered_choice() {
    let root = TestRoot::new();
    let selection = root.selection();
    selection.choose("team").unwrap();
    for (profile, alias, packaged, expected) in [
        (Some("work"), Some("dev-v2"), true, "work"),
        (Some(" default "), Some("dev-v2"), true, "stable"),
        (Some("  "), Some("default"), true, "default"),
        (None, Some("Beta Channel"), false, "beta-channel"),
        (None, None, false, "dev"),
    ] {
        assert_eq!(
            selection.resolve(profile, alias, packaged),
            Ok((expected.into(), true))
        );
        assert_eq!(selection.remembered().as_deref(), Some("team"));
    }
    assert!(
        selection
            .resolve(Some("../invalid"), Some("dev"), true)
            .is_err()
    );
}

#[test]
fn fallback_chooses_only_restorable_state_and_keeps_future_version_untouched() {
    const WORKSPACE: &str =
        r#"{"version":1,"snapshot":{"session":{"tabs":[{"kind":"workspace"}]}}}"#;
    const SIDECAR: &str = r#"{"version":1,"snapshot":{"session":{"tabs":[{"kind":"sidecar"}]}}}"#;
    let root = TestRoot::new();
    let selection = root.selection();
    let state = |key: &str, content, seconds| {
        let file = selection
            .named_folder(key)
            .unwrap()
            .join("client-state/client-state.json");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, content).unwrap();
        File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_times(
                FileTimes::new()
                    .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)),
            )
            .unwrap();
    };
    state("dev", WORKSPACE, 20);
    state("dev-v2", SIDECAR, 30);
    let directory = selection.directory();
    fs::create_dir_all(&directory).unwrap();
    let choices = directory.join(CHOICES);
    fs::write(&choices, b"{").unwrap();
    assert_eq!(
        selection.resolve(None, None, true),
        Ok(("dev".into(), false))
    );
    assert_eq!(selection.remembered().as_deref(), Some("dev"));

    state("dev-v2", WORKSPACE, 30);
    fs::write(&choices, r#"{"version":2,"choices":{}}"#).unwrap();
    assert_eq!(
        selection.resolve(None, None, true),
        Ok(("dev-v2".into(), false))
    );
    assert_eq!(
        fs::read_to_string(&choices).unwrap(),
        r#"{"version":2,"choices":{}}"#
    );
    assert!(selection.choose("default").is_err());
}

#[test]
fn deleted_and_invalid_choices_fall_back_without_opening_a_named_scope() {
    let root = TestRoot::new();
    let selection = root.selection();
    write_entry(&selection, "missing");
    assert_eq!(selection.remembered(), None);
    assert_eq!(
        selection.resolve(None, None, true),
        Ok(("stable".into(), false))
    );
    assert_eq!(selection.remembered().as_deref(), Some("stable"));
    write_entry(&selection, "../invalid");
    assert_eq!(
        selection.resolve(None, None, true),
        Ok(("stable".into(), false))
    );
}

#[test]
fn changing_next_launch_creates_the_named_folder_and_respects_the_shared_lock() {
    let root = TestRoot::new();
    let selection = root.selection();
    let lock = SelectionLock::acquire(&selection.directory())
        .unwrap()
        .unwrap();
    assert!(selection.choose("team").is_err());
    assert_eq!(selection.remembered(), None);
    assert_eq!(
        selection.resolve(None, None, true),
        Ok(("stable".into(), false))
    );
    assert_eq!(selection.remembered(), None);
    drop(lock);

    selection.choose("team").unwrap();
    assert!(selection.named_folder("team").unwrap().is_dir());
    assert_eq!(
        selection.resolve(None, None, true),
        Ok(("team".into(), false))
    );
    fs::remove_dir(selection.named_folder("team").unwrap()).unwrap();
    selection.forget_scope("team", &selection.scope_dir("team").unwrap());
    assert!(read_choices(&selection.directory()).unwrap().is_empty());
}
