use super::{
    MAX_BYTES, RestoreMode, WebDepartInput, WebDepartKeys, WebDepartStorage, WebRestoreKeys,
    WebRestoreState, depart_web_state, native::Files, save_web_exit_state, set_web_restore_enabled,
    suppress_unbacked_warning_for,
};

#[test]
fn diagnostic_storage_blob_repair_depends_on_length() {
    let dir = Root::new();
    let original = b"abc";
    let digest = codenomad_client::speech::sha256_bytes_hex(original);
    let snapshot = serde_json::to_vec(&serde_json::json!({
        "version":1,"revision":7,"savedAt":42,"layout":{},
        "session":{"activeTabIndex":0,"tabs":[{
            "kind":"workspace","folder":"/fixture","drafts":{"ses_test":"test"},
            "attachmentDrafts":["ses_test"],
            "attachmentParts":{"ses_test":{"complete":true,"parts":[
                {"type":"device","name":"note.txt","mime":"text/plain","blob":digest,"token":null}
            ]}}
        }]}
    }))
    .unwrap();
    let store = crate::platform::block_on(super::Store::open(dir.0.clone())).unwrap();
    let save = || {
        store
            .save_draft_snapshot_exit::<crate::workspace::Snapshot>(
                snapshot.clone(),
                [(digest.clone(), std::sync::Arc::from(original.as_slice()))].into(),
            )
            .unwrap()
    };
    let blob = dir.0.join("composer-draft-blobs").join(&digest);
    save();
    assert_eq!(fs::read(&blob).unwrap(), original);
    for len in [2, 3] {
        fs::write(&blob, vec![0; len]).unwrap();
        save();
        assert_eq!(fs::read(&blob).unwrap(), original, "corrupt length {len}");
    }
}

#[test]
#[cfg(all(windows, feature = "test-support"))]
fn diagnostic_storage_expiry_of_first_pairing_after_second_is_saved() {
    assert_replacement_survives_expiry("https://second.example", "fixture-first", None);
}

#[test]
#[cfg(all(windows, feature = "test-support"))]
fn diagnostic_storage_expiry_of_first_pairing_after_same_origin_replacement() {
    assert_replacement_survives_expiry("https://first.example", "fixture-second", None);
}

#[test]
#[cfg(all(windows, feature = "test-support"))]
fn diagnostic_storage_expiry_of_first_pairing_after_certificate_change() {
    assert_replacement_survives_expiry(
        "https://first.example",
        "fixture-first",
        Some("ab".repeat(32).try_into().unwrap()),
    );
}

#[cfg(all(windows, feature = "test-support"))]
fn assert_replacement_survives_expiry(
    origin: &str,
    credential: &str,
    pin: Option<codenomad_client::pairing::TlsPin>,
) {
    use crate::platform::paired_device::{SavedPairing, load_in, save_in};
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.pairing_store_dir = Some(dir.path().into());
    let earlier =
        SavedPairing::new("https://first.example".into(), "fixture-first".into(), None).unwrap();
    let newer = SavedPairing::new(origin.into(), credential.into(), pin).unwrap();
    save_in(dir.path(), &earlier).unwrap();
    launcher.connection = Some(
        crate::backend::Backend::connect_with_device_cookie(
            &earlier.server_origin,
            earlier.credential(),
        )
        .unwrap(),
    );
    launcher.remember_pairing(earlier);
    save_in(dir.path(), &newer).unwrap();
    assert_eq!(load_in(dir.path()), Some(newer.clone()));
    assert_eq!(
        launcher.paired_authentication_error(false),
        "remoteBrowse.pairingExpired"
    );
    assert_eq!(load_in(dir.path()), Some(newer));
}
use std::{fs, path::PathBuf};

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let parent =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/rune-store-tests");
        fs::create_dir_all(&parent).unwrap();
        let root = parent.join(format!(
            "trial-rune-store-{}",
            codenomad_client::http::client_id().unwrap()
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn open(&self) -> Files {
        Files::open(self.0.join("rune")).unwrap()
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn restart_retains_last_complete_write_and_releases_lock() {
    let root = Root::new();
    let first = root.open();
    assert_eq!(first.load().unwrap(), None);
    first.save(br#"{"draft":"first"}"#).unwrap();
    assert!(Files::open(root.0.join("rune")).is_err());
    first.save(br#"{"draft":"second"}"#).unwrap();
    drop(first);
    let second = root.open();
    assert_eq!(second.load().unwrap().unwrap(), br#"{"draft":"second"}"#);
    assert_eq!(fs::read_dir(root.0.join("rune")).unwrap().count(), 2);
}

#[test]
fn optional_outline_bytes_round_trip_without_touching_restored_drafts() {
    let root = Root::new();
    crate::platform::block_on(async {
        let path = root.0.join("rune");
        let first = super::Store::open(path.clone()).await.unwrap();
        first.stage(b"workspace", &[]);
        first.save(b"workspace".to_vec()).await.unwrap();
        first.save_file_drafts(b"document").unwrap();
        first.save_outlines(b"structure".to_vec()).await.unwrap();
        drop(first);
        let second = super::Store::open(path.clone()).await.unwrap();
        assert_eq!(second.load_outlines().await.unwrap().unwrap(), b"structure");
        fs::write(
            path.join("outlines-v1.json"),
            vec![0; super::OUTLINE_BYTES + 1],
        )
        .unwrap();
        assert!(second.load_outlines().await.is_err());
        assert_eq!(second.load().await.unwrap().unwrap(), b"workspace");
        assert_eq!(
            second.load_file_drafts().await.unwrap().unwrap(),
            b"document"
        );
    });
}

#[test]
fn recent_transcript_cache_cannot_reappear_from_a_write_admitted_before_clear() {
    let root = Root::new();
    crate::platform::block_on(async {
        let filename = crate::chat::session_cache::FILE;
        let store = super::Store::open(root.0.join("rune")).await.unwrap();
        assert!(
            store
                .start_save_startup_cache(filename, 128, || b"settled".to_vec())
                .await
                .unwrap()
        );
        let late = store.start_save_startup_cache(filename, 128, || b"stale".to_vec());
        assert!(store.clear_startup_state().await.unwrap().all_ok());
        assert!(!late.await.unwrap());
        assert!(
            store
                .load_startup_cache(filename, 128)
                .await
                .unwrap()
                .is_none()
        );
    });
}

#[test]
fn oversized_write_preserves_previous_snapshot() {
    let root = Root::new();
    let store = root.open();
    store.save(b"retained").unwrap();
    assert!(store.save(&vec![0; MAX_BYTES + 1]).is_err());
    assert_eq!(store.load().unwrap().unwrap(), b"retained");
    fs::rename(root.0.join("rune/state.json"), root.0.join("retained.json")).unwrap();
    fs::create_dir(root.0.join("rune/state.json")).unwrap();
    assert!(store.save(b"replacement").is_err());
    assert_eq!(fs::read(root.0.join("retained.json")).unwrap(), b"retained");
}

#[test]
fn truncated_data_remains_available_for_validation_without_overwrite() {
    let root = Root::new();
    let store = root.open();
    fs::write(root.0.join("rune/state.json"), b"{\"version\":").unwrap();
    assert_eq!(store.load().unwrap().unwrap(), b"{\"version\":");
    fs::write(root.0.join("rune/state.json"), vec![0; MAX_BYTES + 1]).unwrap();
    assert!(store.load().is_err());
    assert_eq!(
        fs::metadata(root.0.join("rune/state.json")).unwrap().len(),
        MAX_BYTES as u64 + 1
    );
}

#[test]
fn relative_directory_and_file_in_place_of_directory_are_rejected() {
    assert!(Files::open("relative".into()).is_err());
    let root = Root::new();
    fs::write(root.0.join("rune"), b"foreign").unwrap();
    assert!(Files::open(root.0.join("rune")).is_err());
    assert_eq!(fs::read(root.0.join("rune")).unwrap(), b"foreign");
}

#[test]
#[allow(clippy::await_holding_lock)]
fn stale_async_file_draft_write_cannot_overwrite_newer_write() {
    let root = Root::new();
    let path = root.0.join("rune");
    // Unpolled background write admitted before an exit flush cannot outrank or overwrite it.
    let store = crate::platform::block_on(super::Store::open(path.clone())).unwrap();
    let unpolled_stale = store.start_file_drafts_save(b"stale-before-exit".to_vec());
    store.save_file_drafts_exit(b"exit-fresh".to_vec()).unwrap();
    crate::platform::block_on(async {
        assert!(!unpolled_stale.await.unwrap());
        assert_eq!(
            store.load_file_drafts().await.unwrap().unwrap(),
            b"exit-fresh"
        );
        // Contended file-draft lock: older write waiting on the mutex skips once superseded,
        // while independent state/preferences operations do not block on file-draft I/O.
        let guard = store.lock_file_drafts();
        #[cfg(target_os = "windows")]
        {
            let pref_store = store.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(pref_store.save_preferences_frame(b"{}").is_ok());
            });
            assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(2)), Ok(true));
        }
        let older = store.start_file_drafts_save(b"older".to_vec());
        let older_task = tokio::spawn(older);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !store.file_draft_worker_running() || store.file_draft_pending() {
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
        // Submitting multiple writes while the single worker is blocked replaces the pending slot
        // without spawning extra blocking tasks; the displaced middle write resolves immediately.
        let middle = store.start_file_drafts_save(b"middle".to_vec());
        let newer = store.start_file_drafts_save(b"newer".to_vec());
        assert!(!middle.await.unwrap());
        let newer_task = tokio::spawn(newer);
        drop(guard);
        assert!(!older_task.await.unwrap().unwrap());
        assert!(newer_task.await.unwrap().unwrap());
        assert_eq!(store.load_file_drafts().await.unwrap().unwrap(), b"newer");
        // A timed-out write already dequeued by the worker cancels its state and skips
        // disk I/O once the lock frees.
        let guard = store.lock_file_drafts();
        let timed_out = tokio::spawn(store.start_file_drafts_save_with_timeout(
            b"timed-out".to_vec(),
            std::time::Duration::from_millis(500),
        ));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !store.file_draft_worker_running() || store.file_draft_pending() {
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
        assert!(timed_out.await.unwrap().is_err());
        drop(guard);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while store.file_draft_worker_running() || store.files_refcount() > 1 {
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
        assert_eq!(store.load_file_drafts().await.unwrap().unwrap(), b"newer");
        // An already-expired deadline is rejected directly by the worker without publishing.
        let expired = store.start_file_drafts_save_with_deadlines(
            b"already-expired".to_vec(),
            std::time::Instant::now() - std::time::Duration::from_millis(1),
            std::time::Duration::from_secs(3),
        );
        assert!(matches!(expired.await, Ok(false)));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while store.file_draft_worker_running() || store.files_refcount() > 1 {
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
        assert_eq!(store.load_file_drafts().await.unwrap().unwrap(), b"newer");
    });
    drop(store);
    crate::platform::block_on(async {
        let reopened = super::Store::open(path).await.unwrap();
        assert_eq!(
            reopened.load_file_drafts().await.unwrap().unwrap(),
            b"newer"
        );
    });
}

#[test]
fn pre_rename_staleness_cancels_publication_and_removes_temp_file() {
    let root = Root::new();
    let files = root.open();
    assert!(
        files
            .save_file_with(
                "workspace-file-drafts.json",
                super::FILE_DRAFT_BYTES,
                b"kept",
                || true,
                |tmp, dst| {
                    fs::rename(tmp, dst)?;
                    Ok(true)
                },
            )
            .unwrap()
    );
    let checks = std::cell::Cell::new(0usize);
    let published = files
        .save_file_with(
            "workspace-file-drafts.json",
            super::FILE_DRAFT_BYTES,
            b"stale-after-sync",
            || {
                checks.set(checks.get() + 1);
                true
            },
            |_, _| {
                checks.set(checks.get() + 1);
                Ok(false)
            },
        )
        .unwrap();
    assert!(!published);
    assert_eq!(checks.get(), 2);
    assert_eq!(
        fs::read(root.0.join("rune/workspace-file-drafts.json")).unwrap(),
        b"kept"
    );
    // Only state.lock and workspace-file-drafts.json remain; the temporary file is removed.
    assert_eq!(fs::read_dir(root.0.join("rune")).unwrap().count(), 2);
}

#[test]
fn dropping_files_unlocks_immediately_even_with_cloned_lock_descriptor() {
    let root = Root::new();
    let dir = root.0.join("rune");
    let first = Files::open(dir.clone()).unwrap();
    // Simulate a concurrent Unix fork holding a duplicate of the lock descriptor before exec.
    #[cfg(unix)]
    let _dup_before_exec = first.clone_lock_for_test();
    assert!(Files::open(dir.clone()).is_err());
    drop(first);
    let reopened = Files::open(dir).expect("Drop must explicitly unlock before closing");
    assert_eq!(reopened.load().unwrap(), None);
}

#[test]
fn unbacked_warning_suppresses_android_trial_headless_and_qualification_only() {
    assert!(suppress_unbacked_warning_for(true, false, &[], None));
    assert!(suppress_unbacked_warning_for(false, true, &[], None));
    assert!(suppress_unbacked_warning_for(
        false,
        false,
        &[],
        Some("trial-bench")
    ));
    assert!(suppress_unbacked_warning_for(
        false,
        false,
        &[String::from("--probe-launcher")],
        None
    ));
    assert!(!suppress_unbacked_warning_for(
        false,
        false,
        &[],
        Some("stable")
    ));
    assert!(!suppress_unbacked_warning_for(false, false, &[], None));
}

#[derive(Default)]
pub(crate) struct MemoryWebStorage {
    pub(crate) items: std::collections::BTreeMap<String, String>,
    pub(crate) fail_keys: std::collections::BTreeSet<String>,
}

impl WebDepartStorage for MemoryWebStorage {
    fn set_item(&mut self, key: &str, value: &str) -> std::result::Result<(), ()> {
        if self.fail_keys.contains(key) {
            return Err(());
        }
        self.items.insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    fn remove_item(&mut self, key: &str) -> std::result::Result<(), ()> {
        if self.fail_keys.contains(key) {
            return Err(());
        }
        self.items.remove(key);
        Ok(())
    }
}

pub(crate) fn test_web_keys() -> WebDepartKeys<'static> {
    WebDepartKeys {
        state: "state",
        file_drafts: "file-drafts",
        released: "released",
    }
}

#[test]
fn web_save_exit_after_clear_unsuppresses_departure_and_enforces_released_marker() {
    let keys = test_web_keys;
    let final_snapshot = br#"{"tabs":[{"kind":"workspace"}]}"#.to_vec();

    // Positive witness: a post-Clear exit save clears snapshot suppression so departure writes
    // the released marker before releasing server records.
    let mut store = MemoryWebStorage::default();
    store.items.insert("released".to_owned(), "1".to_owned());
    let mut staged = Vec::new();
    let mut suppressed = true;
    save_web_exit_state(
        &mut store,
        "state",
        "released",
        final_snapshot.clone(),
        &mut staged,
        &mut suppressed,
    )
    .unwrap();
    assert!(!suppressed);
    assert_eq!(staged, final_snapshot);
    assert!(!store.items.contains_key("released"));
    assert!(depart_web_state(
        &mut store,
        WebDepartInput {
            retain_records: false,
            frozen: false,
            restore: RestoreMode::Enabled,
            snapshot_suppressed: suppressed,
            snapshot: Some(&staged),
            pending_file_drafts: Some(None),
            max_file_draft_bytes: 256 * 1024,
            keys: keys(),
        },
    ));
    assert_eq!(
        store.items.get("state").map(String::as_str),
        Some(r#"{"tabs":[{"kind":"workspace"}]}"#)
    );
    assert_eq!(store.items.get("released").map(String::as_str), Some("1"));

    // Counter-example 1: if writing the released marker fails quota after a post-Clear exit save,
    // departure must retain server records instead of taking the suppressed short-circuit.
    let mut quota_release = MemoryWebStorage::default();
    let mut staged = Vec::new();
    let mut suppressed = true;
    save_web_exit_state(
        &mut quota_release,
        "state",
        "released",
        final_snapshot.clone(),
        &mut staged,
        &mut suppressed,
    )
    .unwrap();
    quota_release.fail_keys.insert("released".to_owned());
    assert!(!depart_web_state(
        &mut quota_release,
        WebDepartInput {
            retain_records: false,
            frozen: false,
            restore: RestoreMode::Enabled,
            snapshot_suppressed: suppressed,
            snapshot: Some(&staged),
            pending_file_drafts: Some(None),
            max_file_draft_bytes: 256 * 1024,
            keys: keys(),
        },
    ));
    assert!(!quota_release.items.contains_key("released"));

    // Counter-example 2: a quota error or empty payload during exit save leaves suppression and
    // staged bytes untouched, and retain_on_exit keeps server records intact.
    let mut quota_state = MemoryWebStorage::default();
    quota_state.fail_keys.insert("state".to_owned());
    let mut staged = Vec::new();
    let mut suppressed = true;
    assert!(
        save_web_exit_state(
            &mut quota_state,
            "state",
            "released",
            final_snapshot,
            &mut staged,
            &mut suppressed,
        )
        .is_err()
    );
    assert!(suppressed);
    assert!(staged.is_empty());
    assert!(
        save_web_exit_state(
            &mut quota_state,
            "state",
            "released",
            Vec::new(),
            &mut staged,
            &mut suppressed,
        )
        .is_err()
    );
    assert!(suppressed);
    assert!(!depart_web_state(
        &mut quota_state,
        WebDepartInput {
            retain_records: true,
            frozen: false,
            restore: RestoreMode::Enabled,
            snapshot_suppressed: suppressed,
            snapshot: Some(&staged),
            pending_file_drafts: Some(None),
            max_file_draft_bytes: 256 * 1024,
            keys: keys(),
        },
    ));
    assert!(quota_state.items.is_empty());
}

#[test]
fn web_set_restore_enabled_keeps_open_drafts_only_after_disabled_purge_and_preserves_unopened_drafts()
 {
    let restore_keys = WebRestoreKeys {
        state: "state",
        released: "released",
        file_drafts: "file-drafts",
        outlines: "outlines",
        reading_places: "places",
        preview_history: "preview-history",
        restore_disabled: "restore-disabled",
    };
    let both_drafts = r#"[{"path":"open.rs","text":"open"},{"path":"unopened.rs","text":"saved"}]"#;
    let open_only = br#"[{"path":"open.rs","text":"open"}]"#.to_vec();
    let snapshot = br#"{"tabs":[{"kind":"workspace"}]}"#.to_vec();
    let depart = |store: &mut MemoryWebStorage, restore, suppressed, pending: Option<&[u8]>| {
        depart_web_state(
            store,
            WebDepartInput {
                retain_records: false,
                frozen: false,
                restore,
                snapshot_suppressed: suppressed,
                snapshot: Some(&snapshot),
                pending_file_drafts: Some(pending),
                max_file_draft_bytes: 256 * 1024,
                keys: test_web_keys(),
            },
        )
    };

    // Positive witness: enabling from Disabled succeeds after purging leftover startup keys,
    // keeping staged open-editor drafts so pagehide persists them.
    let mut store = MemoryWebStorage::default();
    store.items.insert("restore-disabled".into(), "true".into());
    store.items.insert("file-drafts".into(), both_drafts.into());
    store.items.insert("places".into(), "old position".into());
    let mut restore = RestoreMode::Disabled;
    let mut suppressed = false;
    let mut staged = Vec::new();
    let mut pending = Some(open_only.clone());
    assert!(
        set_web_restore_enabled(
            &mut store,
            restore_keys,
            true,
            WebRestoreState {
                restore: &mut restore,
                snapshot_suppressed: &mut suppressed,
                staged_snapshot: &mut staged,
                pending_file_drafts: &mut pending,
            },
        )
        .unwrap()
    );
    assert_eq!(restore, RestoreMode::Enabled);
    assert_eq!(pending.as_deref(), Some(open_only.as_slice()));
    assert!(!store.items.contains_key("file-drafts"));
    assert!(!store.items.contains_key("places"));
    assert!(depart(&mut store, restore, suppressed, pending.as_deref()));
    assert_eq!(
        store.items.get("file-drafts").map(String::as_str),
        Some(r#"[{"path":"open.rs","text":"open"}]"#)
    );

    // Counter-example 1: enabling from Unknown or Enabled must drop open-only staged drafts so
    // pagehide does not overwrite FILE_DRAFTS and lose unopened drafts.
    for initial in [RestoreMode::Unknown, RestoreMode::Enabled] {
        let mut store = MemoryWebStorage::default();
        store.items.insert("file-drafts".into(), both_drafts.into());
        let mut restore = initial;
        let mut suppressed = false;
        let mut staged = snapshot.clone();
        let mut pending = Some(open_only.clone());
        assert!(
            set_web_restore_enabled(
                &mut store,
                restore_keys,
                true,
                WebRestoreState {
                    restore: &mut restore,
                    snapshot_suppressed: &mut suppressed,
                    staged_snapshot: &mut staged,
                    pending_file_drafts: &mut pending,
                },
            )
            .unwrap()
        );
        assert_eq!(restore, RestoreMode::Enabled);
        assert!(pending.is_none());
        assert!(depart(&mut store, restore, suppressed, pending.as_deref()));
        assert_eq!(
            store.items.get("file-drafts").map(String::as_str),
            Some(both_drafts)
        );
    }

    // Counter-example 2: failed disable or failed enable drops open-only staged drafts so
    // pagehide preserves both open and unopened drafts already stored in FILE_DRAFTS.
    for (initial, enabled, fail_key) in [
        (RestoreMode::Enabled, false, "restore-disabled"),
        (RestoreMode::Disabled, true, "file-drafts"),
        (RestoreMode::Unknown, true, "restore-disabled"),
    ] {
        let mut store = MemoryWebStorage::default();
        store.items.insert("file-drafts".into(), both_drafts.into());
        store.fail_keys.insert(fail_key.into());
        let mut restore = initial;
        let mut suppressed = false;
        let mut staged = snapshot.clone();
        let mut pending = Some(open_only.clone());
        assert!(
            set_web_restore_enabled(
                &mut store,
                restore_keys,
                enabled,
                WebRestoreState {
                    restore: &mut restore,
                    snapshot_suppressed: &mut suppressed,
                    staged_snapshot: &mut staged,
                    pending_file_drafts: &mut pending,
                },
            )
            .is_err()
        );
        assert_eq!(restore, initial);
        assert!(pending.is_none());
        let _ = depart(&mut store, restore, suppressed, pending.as_deref());
        assert_eq!(
            store.items.get("file-drafts").map(String::as_str),
            Some(both_drafts)
        );
    }
}

#[test]
fn pre_rename_snapshot_and_blob_supersession_skips_publish_and_keeps_previous_blobs() {
    let root = Root::new();
    let files = root.open();
    let make_snapshot = |rev: u64, digest: &str| {
        serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "revision": rev,
            "savedAt": 42,
            "layout": {},
            "session": {
                "activeTabIndex": 0,
                "tabs": [{
                    "kind": "workspace",
                    "folder": "/fixture",
                    "drafts": { "ses_test": format!("rev-{rev}") },
                    "attachmentDrafts": ["ses_test"],
                    "attachmentParts": {
                        "ses_test": {
                            "complete": true,
                            "parts": [{
                                "type": "device",
                                "name": "note.txt",
                                "mime": "text/plain",
                                "blob": digest,
                                "token": null
                            }]
                        }
                    }
                }]
            }
        }))
        .unwrap()
    };
    let blob1 = b"blob-one";
    let digest1 = codenomad_client::speech::sha256_bytes_hex(blob1);
    let snap1 = make_snapshot(1, &digest1);
    let payloads1 = [(digest1.clone(), std::sync::Arc::from(blob1.as_slice()))].into();
    assert!(
        files
            .save_snapshot_with::<crate::workspace::Snapshot>(&snap1, &payloads1, || true)
            .unwrap()
    );

    let blob2 = b"blob-two";
    let digest2 = codenomad_client::speech::sha256_bytes_hex(blob2);
    let snap2 = make_snapshot(2, &digest2);
    let payloads2 = [(digest2.clone(), std::sync::Arc::from(blob2.as_slice()))].into();
    // still_current is checked on: (1) save_snapshot_with entry, (2) before blob2 write,
    // (3) save_file_inner entry for state.json, and (4) pre-rename inside publish.
    let checks = std::sync::atomic::AtomicUsize::new(0);
    let published = files
        .save_snapshot_with::<crate::workspace::Snapshot>(&snap2, &payloads2, || {
            checks.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 3
        })
        .unwrap();
    assert!(!published);
    assert_eq!(checks.load(std::sync::atomic::Ordering::SeqCst), 4);
    assert_eq!(files.load().unwrap().as_deref(), Some(snap1.as_slice()));
    let blob_dir = root.0.join("rune/composer-draft-blobs");
    assert_eq!(fs::read(blob_dir.join(&digest1)).unwrap(), blob1);
    assert!(!blob_dir.join(&digest2).exists());
    assert!(
        fs::read_dir(root.0.join("rune"))
            .unwrap()
            .filter_map(|e| e.ok())
            .all(|e| !e.file_name().to_string_lossy().ends_with(".tmp"))
    );
}

#[test]
#[allow(clippy::await_holding_lock)]
fn file_draft_clear_cancels_contended_in_flight_write_and_prevents_resurrection() {
    let root = Root::new();
    let path = root.0.join("rune");
    crate::platform::block_on(async {
        let store = super::Store::open(path.clone()).await.unwrap();
        store.save_file_drafts(b"initial").unwrap();
        let guard = store.lock_file_drafts();
        let stale = tokio::spawn(store.start_file_drafts_save(b"stale-before-clear".to_vec()));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !store.file_draft_worker_running() || store.file_draft_pending() {
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
        store.begin_startup_mutation();
        drop(guard);
        assert!(store.clear_startup_state().await.unwrap().all_ok());
        assert!(!stale.await.unwrap().unwrap());
        assert_eq!(store.load_file_drafts().await.unwrap(), None);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while store.file_draft_worker_running() || store.files_refcount() > 1 {
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    });
    crate::platform::block_on(async {
        let reopened = super::Store::open(path).await.unwrap();
        assert_eq!(reopened.load_file_drafts().await.unwrap(), None);
    });
}

#[test]
fn file_draft_save_releases_files_before_waking_caller() {
    let root = Root::new();
    let path = root.0.join("rune");
    let store = crate::platform::block_on(super::Store::open(path.clone())).unwrap();
    assert!(
        crate::platform::block_on(store.start_file_drafts_save(b"ready-to-reopen".to_vec()))
            .unwrap()
    );
    assert!(!store.file_draft_worker_running());
    assert_eq!(store.files_refcount(), 1);
    drop(store);
    let reopened = crate::platform::block_on(super::Store::open(path)).unwrap();
    assert_eq!(
        crate::platform::block_on(reopened.load_file_drafts())
            .unwrap()
            .as_deref(),
        Some(&b"ready-to-reopen"[..])
    );
}
