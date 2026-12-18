use super::super::*;

#[test]
fn owners_follow_the_reference_documents() {
    let dir = crate::shared::test_dir("settings-patch");
    let settings = Settings::new(Location::resolve(dir.join("config.yaml").to_str().unwrap()));
    let id = settings.server_id().unwrap();
    assert_eq!(settings.server_id().unwrap(), id);
    let saved = settings.patch(Kind::Config, "server", &json!({"logLevel": "warn", "x": null})).ok();
    assert_eq!(saved, Some(json!({"serverId": id, "logLevel": "WARN"})));
    assert!(matches!(settings.patch(Kind::Config, "ui", &json!([1])), Err(Failure::Invalid(_))));
    settings.patch(Kind::State, "ui", &json!({"recentFolders": [{"path": "p"}]})).ok().unwrap();
    assert_eq!(settings.owner(Kind::State, "ui")["recentFolders"][0]["path"], "p");
    // An unreadable document is displayed empty and never overwritten.
    std::fs::write(&settings.location.state, "a: [\n").unwrap();
    assert!(settings.owner(Kind::State, "ui").is_empty());
    assert!(matches!(settings.patch(Kind::State, "ui", &json!({"a": 1})), Err(Failure::Unreadable)));
    assert_eq!(std::fs::read_to_string(&settings.location.state).unwrap(), "a: [\n");
    // A legacy binary name is repaired on read; a malformed UI owner is unreadable.
    std::fs::write(&settings.location.config, "server:\n  opencodeBinary: opencode\nui:\n  settings: 1\n").unwrap();
    assert_eq!(Value::Object(settings.owner(Kind::Config, "server")), json!({"opencodeBinary": "opencode2"}));
    assert!(std::fs::read_to_string(&settings.location.config).unwrap().contains("opencode2"));
    assert_eq!(settings.raw_config_owner("ui"), Err(Unreadable));
    // M8: unreadable/corrupt config.yaml makes server_id() fail without overwriting config or sidecar.
    let corrupt_dir = crate::shared::test_dir("settings-corrupt-server-id");
    let corrupt_config = corrupt_dir.join("config.yaml");
    std::fs::write(&corrupt_config, "server: [\n").unwrap();
    let corrupt_settings = Settings::new(Location::resolve(corrupt_config.to_str().unwrap()));
    assert!(corrupt_settings.server_id().is_err());
    assert_eq!(std::fs::read_to_string(&corrupt_config).unwrap(), "server: [\n");
    assert!(!corrupt_dir.join("config.yaml.server-id").exists());
    let _ = std::fs::remove_dir_all(corrupt_dir);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn audit_prefs_patch_preserves_unreadable_ui_owners() {
    let dir = crate::shared::test_dir("malformed-ui-owner");
    let settings = Settings::new(Location::resolve(dir.to_str().unwrap()));
    for (kind, yaml, patch) in [
        (Kind::State, "ui: [saved]\n", json!({"serviceUsage": {"version": 1}})),
        (Kind::Config, "ui: [saved]\n", json!({"settings": {"locale": "fr"}})),
        (Kind::Config, "ui: {settings: [saved]}\n", json!({"settings": {"locale": "fr"}})),
    ] {
        let file = settings.file(kind);
        std::fs::write(file, yaml).unwrap();
        let result = settings.patch(kind, "ui", &patch);
        let preserved = std::fs::read_to_string(file).unwrap();
        if preserved != yaml || !matches!(result, Err(Failure::Unreadable)) {
            std::fs::remove_dir_all(&dir).unwrap();
            panic!("expected an unreadable owner refusal for {yaml:?}, got {preserved:?}");
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn audit_prefs_shared_config_keeps_both_profiles_acknowledged_edits() {
    let dir = crate::shared::test_dir("shared-config-patches");
    let open = || Settings::open(Location::resolve(dir.to_str().unwrap())).unwrap();
    let (a, b) = (open(), open());
    let (start, go) = std::sync::mpsc::channel();
    let (done, committed) = std::sync::mpsc::channel();
    let first = std::thread::scope(|scope| {
        scope.spawn(move || {
            go.recv().unwrap();
            assert!(b.patch(Kind::Config, "server", &json!({"logLevel": "INFO"})).is_ok());
            done.send(()).unwrap();
        });
        let mut start = Some(start);
        a.patch_checked_with_order(Kind::Config, "ui", &json!({"settings": {"locale": "fr"}}), &[], |_, _| {
            if let Some(start) = start.take() {
                start.send(()).unwrap();
                // Overlap the two writes within the contention budget.
                let _ = committed.recv_timeout(std::time::Duration::from_millis(40));
            }
            Ok(())
        })
    });
    let saved = Value::Object(document::read(&a.location.config).unwrap());
    std::fs::remove_dir_all(dir).unwrap();
    assert!(first.is_ok());
    assert_eq!(saved["server"]["logLevel"], "INFO");
    assert_eq!(saved["ui"]["settings"]["locale"], "fr");
}

#[test]
fn audit_prefs_environment_save_keeps_config_within_session_admission_limit() {
    let dir = crate::shared::test_dir("environment-config-limit");
    let settings = Settings::new(Location::resolve(dir.to_str().unwrap()));
    let value = "x".repeat(64 * 1024);
    let vars: Doc = (0..15).map(|i| (format!("VAR_{i}"), json!(value))).collect();
    assert!(settings.patch(Kind::Config, "server", &json!({"environmentVariables": vars})).is_ok());
    let before = std::fs::read(&settings.location.config).unwrap();
    assert!(before.len() < 1024 * 1024);
    let save = settings.patch(Kind::Config, "server", &json!({"environmentVariables": {"LAST": value}}));
    let after = std::fs::read(&settings.location.config).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(after.len() <= 1024 * 1024, "next session input would refuse {} bytes", after.len());
    assert!(save.is_err() && after == before);
}

#[test]
fn audit_prefs_suspended_profile_cannot_block_writes_indefinitely() {
    let dir = crate::shared::test_dir("suspended-settings-writer");
    let settings = Settings::new(Location::resolve(dir.to_str().unwrap()));
    let file = &settings.location.config;
    let original = "server: {logLevel: INFO}\n";
    std::fs::write(file, original).unwrap();
    let held = document::lock_for_write(file).unwrap();
    let (release, wait) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let completed = wait.recv_timeout(std::time::Duration::from_secs(4)).is_ok();
        drop(held);
        completed
    });
    let patch = json!({"settings": {"locale": "fr"}});
    let mut published = false;
    let result =
        settings.patch_checked_committed(Kind::Config, "ui", &patch, &[], |_, _| Ok(()), |_, _| published = true);
    let _ = release.send(());
    let returned_while_locked = holder.join().unwrap();
    let preserved = std::fs::read_to_string(file).unwrap();
    let retry = settings.patch(Kind::Config, "ui", &patch);
    std::fs::remove_dir_all(dir).unwrap();
    assert!(returned_while_locked, "save waited for a suspended profile to resume");
    assert!(result.is_err());
    assert!(!published);
    assert_eq!(preserved, original);
    assert_eq!(retry.ok().unwrap()["settings"]["locale"], "fr");
}
