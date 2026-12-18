use super::*;
use std::path::PathBuf;
use std::time::Duration;

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/rune-native-storage-tests");
        fs::create_dir_all(&parent).unwrap();
        let dir = parent.join(format!(
            "trial-native-storage-{}",
            codenomad_client::http::client_id().unwrap()
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(target_os = "windows")]
#[test]
fn preferences_frame_does_not_block_on_state_lock() {
    let dir = TestDir::new();
    let store = crate::platform::block_on(Store::open(dir.0.join("rune"))).unwrap();
    let _state_guard = store.state_lock.lock().unwrap();
    let pref_store = store.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let saved = pref_store.save_preferences_frame(br#"{"x":10}"#).is_ok();
        let loaded = pref_store.preferences_frame();
        let _ = tx.send((saved, loaded));
    });
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)),
        Ok((true, Some(br#"{"x":10}"#.to_vec())))
    );
}

#[test]
fn dir_sync_failure_after_marker_rename_reconciles_state_and_cleanup() {
    let dir = TestDir::new();
    let rune_dir = dir.0.join("rune");
    crate::platform::block_on(async {
        let store = Store::open(rune_dir.clone()).await.unwrap();
        store.stage(b"workspace", &[]);
        store.save(b"workspace".to_vec()).await.unwrap();
        store.save_outlines(b"outlines".to_vec()).await.unwrap();
        store.save_file_drafts(b"drafts").unwrap();

        let disabled = store
            .set_restore_enabled_with_sync(false, |_| {
                Err(std::io::Error::other("simulated dir sync failure"))
            })
            .await
            .unwrap();
        assert!(disabled);
        {
            let gate = store.gate.lock().unwrap();
            assert!(gate.restore == RestoreMode::Disabled);
            assert!(!gate.frozen);
        }
        assert!(!store.restore_enabled().await.unwrap());
        assert_eq!(store.load().await.unwrap(), None);
        assert_eq!(store.load_outlines().await.unwrap(), None);
        assert_eq!(store.load_file_drafts().await.unwrap(), None);
        store.stage(b"blocked", &[]);
        assert!(store.save(b"blocked".to_vec()).await.is_err());
        assert_eq!(store.load().await.unwrap(), None);

        let enabled = store
            .set_restore_enabled_with_sync(true, |_| {
                Err(std::io::Error::other("simulated dir sync failure"))
            })
            .await
            .unwrap();
        assert!(enabled);
        {
            let gate = store.gate.lock().unwrap();
            assert!(gate.restore == RestoreMode::Enabled);
            assert!(!gate.frozen);
        }
        assert!(store.restore_enabled().await.unwrap());
        store.stage(b"live", &[]);
        store.save(b"live".to_vec()).await.unwrap();
        assert_eq!(store.load().await.unwrap().as_deref(), Some(&b"live"[..]));
    });
    assert!(
        fs::read_dir(&rune_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .all(|e| !e.file_name().to_string_lossy().ends_with(".tmp"))
    );
}

#[test]
fn pre_rename_marker_failure_returns_error_without_removing_startup_files() {
    let dir = TestDir::new();
    let rune_dir = dir.0.join("rune");
    crate::platform::block_on(async {
        let store = Store::open(rune_dir.clone()).await.unwrap();
        store.stage(b"preserved", &[]);
        store.save(b"preserved".to_vec()).await.unwrap();
        fs::create_dir(rune_dir.join("restore-enabled.json")).unwrap();

        assert!(
            store
                .set_restore_enabled_with_sync(false, |_| Ok(()))
                .await
                .is_err()
        );
        {
            let gate = store.gate.lock().unwrap();
            assert!(gate.restore == RestoreMode::Unknown);
            assert!(!gate.frozen);
        }
        assert_eq!(
            store.load().await.unwrap().as_deref(),
            Some(&b"preserved"[..])
        );
    });
}
