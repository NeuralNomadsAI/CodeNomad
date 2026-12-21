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

const WORKSPACE: &str = r#"{"version":1,"snapshot":{"session":{"tabs":[{"kind":"workspace"}]}}}"#;

fn write_state(path: &Path, content: &str, seconds: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(
            FileTimes::new().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)),
        )
        .unwrap();
}

#[test]
fn fallback_chooses_only_restorable_state_and_keeps_future_version_untouched() {
    const SIDECAR: &str = r#"{"version":1,"snapshot":{"session":{"tabs":[{"kind":"sidecar"}]}}}"#;
    let root = TestRoot::new();
    let selection = root.selection();
    let state = |key: &str, content, seconds| {
        let file = selection
            .named_folder(key)
            .unwrap()
            .join("client-state/client-state.json");
        write_state(&file, content, seconds);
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

#[test]
fn diagnosis_boot_choice_requires_a_usable_folder() {
    let root = TestRoot::new();
    let selection = root.selection();
    selection.choose("first").unwrap();
    assert_eq!(selection.remembered().as_deref(), Some("first"));
    let path = selection.named_folder("second").unwrap();
    fs::write(&path, b"preserve").unwrap();
    assert!(selection.choose("second").is_err());
    assert_eq!(selection.remembered().as_deref(), Some("first"));
    assert_eq!(selection.resolve(None, None, true).unwrap().0, "first");
    assert_eq!(fs::read(path).unwrap(), b"preserve");
}

#[test]
fn diagnosis_boot_resolve_remembers_a_temporarily_unusable_profile() {
    let root = TestRoot::new();
    let selection = root.selection();
    selection.choose("team").unwrap();
    let folder = selection.named_folder("team").unwrap();
    let choices = selection.directory().join(CHOICES);
    let before = fs::read(&choices).unwrap();
    for path in [folder.as_path(), folder.parent().unwrap()] {
        let aside = root.0.join("aside");
        fs::rename(path, &aside).unwrap();
        fs::write(path, b"unavailable").unwrap();
        assert_eq!(selection.resolve(None, None, true).unwrap().0, "stable");
        assert_eq!(fs::read(&choices).unwrap(), before);
        selection.forget_scope("team", &selection.scope_dir("team").unwrap());
        assert_eq!(fs::read(&choices).unwrap(), before);
        fs::remove_file(path).unwrap();
        fs::rename(&aside, path).unwrap();
        assert_eq!(selection.resolve(None, None, true).unwrap().0, "team");
    }
    fs::remove_dir(&folder).unwrap();
    assert_eq!(selection.resolve(None, None, true).unwrap().0, "stable");
    assert_eq!(selection.remembered().as_deref(), Some("stable"));
}

#[test]
fn diagnosis_boot_automatic_choice_preserves_future_file() {
    let root = TestRoot::new();
    let selection = root.selection();
    let dir = selection.directory();
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(CHOICES);
    for len in [MAX_BYTES, MAX_BYTES + 1] {
        let mut bytes = br#"{"version":2,"choices":{}}"#.to_vec();
        bytes.resize(len as usize, b' ');
        fs::write(&path, &bytes).unwrap();
        assert_eq!(selection.resolve(None, None, true).unwrap().0, "stable");
        assert!(selection.choose("team").is_err());
        assert!(
            fs::read(&path).unwrap() == bytes,
            "choices v2 ({len} bytes)"
        );
    }
}

#[test]
fn diagnosis_boot_detection_honors_shared_disable() {
    let root = TestRoot::new();
    let selection = root.selection();
    let dev = selection
        .named_folder("dev")
        .unwrap()
        .join("client-state/client-state.json");
    const DISABLED: &str = r#"{"version":1,"restoreEnabled":false}"#;
    let [current, shared, electron, tauri] = &selection.default_state_files;
    write_state(&dev, WORKSPACE, 10);
    let detect = || super::super::transition::detect(&selection);
    assert_eq!(detect(), "dev");
    write_state(electron, WORKSPACE, 20);
    assert_eq!(detect(), "stable");
    write_state(tauri, DISABLED, 5);
    assert_eq!(detect(), "dev");
    fs::remove_file(tauri).unwrap();
    write_state(shared, WORKSPACE, 5);
    assert_eq!(detect(), "dev");
    write_state(shared, DISABLED, 30);
    write_state(current, WORKSPACE, 15);
    assert_eq!(detect(), "stable");
    fs::remove_file(current).unwrap();
    assert_eq!(selection.resolve(None, None, true).unwrap().0, "dev");
    assert_eq!(selection.remembered().as_deref(), Some("dev"));
}

#[cfg(not(mobile))]
#[test]
fn diagnosis_boot_resolve_delete_excludes_first_window_before_registry_creation() {
    use super::super::{DeleteOutcome, Roots, delete_in_roots, presence};
    use crate::platform::storage::windows::{Start, Window};
    let root = TestRoot::new();
    let selection = root.selection();
    let roots = Roots {
        electron_base: selection.electron_base.clone(),
        webview_root: root.0.join("local/webview"),
        tauri_data_parent: root.0.join("tauri-data"),
    };
    selection.choose("team").unwrap();
    let name = selection.scope_dir("team").unwrap();
    let dir = roots.rune_state_root().join(&name);
    fs::create_dir_all(roots.rune_state_root()).unwrap();
    let delete = || delete_in_roots(&roots, None, &format!("scope:{name}"));
    // Pause deletion after its idle check, before removing the only shared scope.
    let guard = presence::idle_windows(&dir, true).unwrap();
    // A fork can retain a duplicate until exec, even after the parent releases the gate.
    #[cfg(unix)]
    let _dup_before_exec = guard.as_ref().unwrap().clone_lock_for_test();
    assert!(
        Window::open(dir.clone(), Start::Ordinary)
            .unwrap()
            .is_none()
    );
    assert!(!dir.exists());
    assert_eq!(delete(), DeleteOutcome::InUse);
    assert!(selection.named_folder("team").unwrap().is_dir());
    drop(guard);
    let window = Window::open(dir.clone(), Start::Ordinary).unwrap().unwrap();
    assert_eq!(delete(), DeleteOutcome::InUse);
    drop(window);
    assert_eq!(delete(), DeleteOutcome::Deleted);
}

#[cfg(not(mobile))]
#[test]
fn diagnosis_boot_profile_open_before_presence_blocks_delete() {
    use super::super::{
        DeleteOutcome, ProfileStatus, Roots, delete_in_roots, presence, rune_scope_status,
    };
    use crate::platform::storage::windows::{Start, Window};
    let root = TestRoot::new();
    let selection = root.selection();
    let roots = Roots {
        electron_base: selection.electron_base.clone(),
        webview_root: root.0.join("local/webview"),
        tauri_data_parent: root.0.join("tauri-data"),
    };
    selection.choose("team").unwrap();
    let name = selection.scope_dir("team").unwrap();
    let dir = roots.rune_state_root().join(&name);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("workspace-file-drafts.json");
    let draft = br#"[["srv","project","/project","a.txt",null,"saved draft",null]]"#;
    fs::write(&path, draft).unwrap();
    let hold =
        crate::host::hold_attached(&presence::lock_path(&roots.rune_state_root(), &name)).unwrap();
    let delete = || delete_in_roots(&roots, None, &format!("scope:{name}"));
    assert_eq!(delete(), DeleteOutcome::InUse);
    assert!(path.exists());
    drop(hold);
    let window = Window::open(dir.clone(), Start::Ordinary).unwrap().unwrap();
    assert_eq!(rune_scope_status(&roots, &name), ProfileStatus::InUse);
    assert_eq!(delete(), DeleteOutcome::InUse);
    assert_eq!(fs::read(&path).unwrap(), draft);
    assert!(selection.named_folder("team").unwrap().is_dir());
    drop(window);
    assert_eq!(rune_scope_status(&roots, &name), ProfileStatus::Available);
    assert_eq!(delete(), DeleteOutcome::Deleted);
    assert!(!dir.exists());
}
