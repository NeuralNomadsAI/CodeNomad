use super::*;
use crate::platform::{block_on, storage::Store};

fn assert_cleared(update: ProfileUpdate) {
    assert!(matches!(update, ProfileUpdate::Cleared { outcome, .. } if outcome.all_ok()));
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn profile_quit_requires_other_preferences_to_close_and_blocks_new_ones() {
    let profile = Profile::new();
    let _window = profile.open(Start::Ordinary);
    let first = preferences_exit_guard(&profile.0, false).unwrap();
    let second = preferences_exit_guard(&profile.0, false).unwrap();
    drop(first);
    assert!(preferences_exit_guard(&profile.0, true).is_err());
    drop(second);

    let quit = preferences_exit_guard(&profile.0, true).unwrap();
    assert!(preferences_exit_guard(&profile.0, false).is_err());
    drop(quit);
    assert!(preferences_exit_guard(&profile.0, false).is_ok());
}

struct Profile(PathBuf);

impl Profile {
    fn new() -> Self {
        Self(std::env::temp_dir().join(codenomad_client::http::client_id().unwrap()))
    }

    fn open(&self, start: Start<'_>) -> Window {
        Window::open(self.0.clone(), start).unwrap().unwrap()
    }

    fn saved(&self) -> Registry {
        Registry::read(&transaction(&self.0).unwrap()).unwrap()
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

mod diagnostic_storage {
    use super::*;

    const SNAPSHOT: &[u8] = br#"{"version":1,"revision":7,"savedAt":42,"layout":{},"session":{"tabs":[{"kind":"blank"}],"activeTabIndex":0}}"#;
    const DRAFT: &[u8] =
        br#"[["installation","/project","/project","note.rs",null,"unsaved",null]]"#;

    fn profile() -> Profile {
        let id = codenomad_client::http::client_id().unwrap();
        Profile(Path::new(env!("CARGO_MANIFEST_DIR")).join(id))
    }

    async fn store(window: &Window) -> Store {
        Store::open_window(
            window.storage.clone(),
            window.profile.clone(),
            window.leads_profile,
            window.is_main(),
        )
        .await
        .unwrap()
    }

    #[test]
    fn repairing_a_malformed_preference_on_cold_start_preserves_drafts() {
        let p = profile();
        block_on(async {
            let first = p.open(Start::Ordinary);
            let saved = store(&first).await;
            assert!(crate::workspace::decode(SNAPSHOT).is_ok());
            saved.save(SNAPSHOT.to_vec()).await.unwrap();
            assert!(crate::files::document::store::Store::default().hydrate_file_drafts(DRAFT));
            saved.save_file_drafts(DRAFT).unwrap();
            drop((saved, first));
            std::fs::write(p.0.join("restore-enabled.json"), b"{bad").unwrap();
            let next = p.open(Start::Ordinary);
            let cold = store(&next).await;
            assert!(cold.restore_enabled().await.is_err());
            assert_eq!(cold.load_file_drafts().await.unwrap().unwrap(), DRAFT);
            cold.begin_startup_mutation();
            let repair = cold.set_restore_enabled(true).await;
            let current = policy(&p.0).unwrap();
            assert!(!cold.needs_profile_policy(&current));
            assert_eq!(cold.load().await.unwrap().unwrap(), SNAPSHOT);
            assert_eq!(cold.load_file_drafts().await.unwrap().unwrap(), DRAFT);
            assert!(repair.unwrap());
            assert!(cold.restore_enabled().await.unwrap());
        });
    }

    #[test]
    fn audit_host_final_policy_repair_in_another_window_preserves_drafts() {
        observe_policy_repair(false);
    }

    #[test]
    fn audit_host_final_policy_repair_after_clear_retires_drafts() {
        observe_policy_repair(true);
    }

    fn observe_policy_repair(clear: bool) {
        let p = profile();
        let main = p.open(Start::Ordinary);
        let second = p.open(Start::New);
        block_on(async {
            let owner = store(&main).await;
            let saved = store(&second).await;
            saved.save(SNAPSHOT.to_vec()).await.unwrap();
            saved.save_file_drafts(DRAFT).unwrap();
            drop(saved);

            std::fs::write(p.0.join("restore-enabled.json"), b"{bad").unwrap();
            let sibling = store(&second).await;
            assert!(sibling.restore_enabled().await.is_err());
            assert_eq!(sibling.load_file_drafts().await.unwrap().unwrap(), DRAFT);
            owner.begin_startup_mutation();
            assert!(owner.set_restore_enabled(true).await.unwrap());
            if clear {
                assert!(owner.clear_startup_state().await.unwrap().all_ok());
            }

            let current = policy(&p.0).unwrap();
            assert_eq!(current.generation != second.generation, clear);
            if sibling.needs_profile_policy(&current) {
                sibling.begin_startup_mutation();
                let update = sibling.apply_profile_policy(current).await.unwrap();
                if clear {
                    assert_cleared(update);
                } else {
                    assert!(matches!(update, ProfileUpdate::Reload));
                }
            }
            let drafts = sibling.load_file_drafts().await.unwrap();
            let state = sibling.load().await.unwrap();
            assert_eq!(drafts.as_deref(), (!clear).then_some(DRAFT));
            assert_eq!(state.as_deref(), (!clear).then_some(SNAPSHOT));
            let write = sibling.start_save_outlines_with(|| b"[]".to_vec());
            assert!(write.await.unwrap());
        });
    }

    #[test]
    fn audit_host_final_unknown_preference_preserves_unregistered_main_across_restarts() {
        let p = profile();
        block_on(async {
            let legacy = Store::open(p.0.clone()).await.unwrap();
            legacy.save(SNAPSHOT.to_vec()).await.unwrap();
            legacy.save_file_drafts(DRAFT).unwrap();
            drop(legacy);
            std::fs::write(p.0.join("restore-enabled.json"), b"{bad").unwrap();

            for repair in [false, true] {
                let main = p.open(Start::Ordinary);
                let cold = store(&main).await;
                assert!(cold.restore_enabled().await.is_err());
                if repair {
                    cold.begin_startup_mutation();
                    assert!(cold.set_restore_enabled(true).await.unwrap());
                }
                assert_eq!(cold.load().await.unwrap().unwrap(), SNAPSHOT);
                assert_eq!(cold.load_file_drafts().await.unwrap().unwrap(), DRAFT);
            }
        });
    }

    #[test]
    fn audit_host_final_unknown_preference_keeps_cleared_remote_drafts_hidden() {
        let p = profile();
        let remote = profile();
        block_on(async {
            let main = p.open(Start::Ordinary);
            let legacy = Store::open(remote.0.clone()).await.unwrap();
            legacy.save_file_drafts(DRAFT).unwrap();
            drop(legacy);
            let owner = store(&main).await;
            assert!(owner.clear_startup_state().await.unwrap().all_ok());
            drop((owner, main));
            std::fs::write(p.0.join("restore-enabled.json"), b"{bad").unwrap();

            let _main = p.open(Start::Ordinary);
            let cold = Store::open_window(remote.0.clone(), p.0.clone(), true, true)
                .await
                .unwrap();
            assert!(cold.restore_enabled().await.is_err());
            cold.begin_startup_mutation();
            assert!(cold.set_restore_enabled(true).await.unwrap());
            assert_eq!(cold.load_file_drafts().await.unwrap(), None);
        });
    }

    #[test]
    fn late_outline_cannot_reopen_a_closed_secondary() {
        let p = profile();
        let _main = p.open(Start::Ordinary);
        let mut second = p.open(Start::New);
        block_on(async {
            let secondary = store(&second).await;
            let late = secondary.start_save_outlines_with(|| b"[]".to_vec());
            drop(secondary);
            second.close(false).unwrap();
            assert_eq!(p.saved().windows, [MAIN]);
            assert!(!matches!(late.await, Ok(true)));
            second
                .save_frame(None, || panic!("closed window wrote a frame"))
                .unwrap();
            assert_eq!(p.saved().windows, [MAIN]);
        });
    }

    #[test]
    fn pre_clear_transcript_write_cannot_publish_in_another_window() {
        let p = profile();
        let main = p.open(Start::Ordinary);
        let second = p.open(Start::New);
        block_on(async {
            let owner = store(&main).await;
            let sibling = store(&second).await;
            let file = crate::chat::session_cache::FILE;
            let outline = sibling.start_save_outlines_with(|| b"[]".to_vec());
            let late = sibling.start_save_startup_cache(file, 128, || b"[]".to_vec());
            assert!(owner.clear_startup_state().await.unwrap().all_ok());
            assert!(!matches!(outline.await, Ok(true)));
            assert!(!matches!(late.await, Ok(true)));
            assert_eq!(sibling.load_startup_cache(file, 128).await.unwrap(), None);
        });
    }

    #[test]
    fn reconnect_after_local_clear_retires_offline_transcript_cache() {
        let p = profile();
        let remote = profile();
        let main = p.open(Start::Ordinary);
        block_on(async {
            let open_remote = || Store::open_window(remote.0.clone(), p.0.clone(), true, true);
            let connected = open_remote().await.unwrap();
            let file = crate::chat::session_cache::FILE;
            connected.save_outlines(b"[]".to_vec()).await.unwrap();
            assert!(
                connected
                    .start_save_startup_cache(file, 128, || b"[]".to_vec())
                    .await
                    .unwrap()
            );
            drop(connected);
            let owner = store(&main).await;
            assert!(owner.clear_startup_state().await.unwrap().all_ok());
            drop(owner);
            let restored = open_remote().await.unwrap();
            assert!(restored.restore_enabled().await.unwrap());
            let outlines = restored.load_outlines().await.unwrap();
            let transcripts = restored.load_startup_cache(file, 128).await.unwrap();
            assert_eq!((outlines, transcripts), (None, None));
        });
    }

    #[test]
    fn two_window_policy_stamp_detects_same_length_clear_and_restart_preserves_latest() {
        let p = profile();
        let main = p.open(Start::Ordinary);
        let second = p.open(Start::New);
        let second_id = second.id.clone();
        block_on(async {
            let owner = store(&main).await;
            let sibling = store(&second).await;
            owner.save(b"main-before-clear".to_vec()).await.unwrap();
            owner.save_file_drafts(b"main-draft-before-clear").unwrap();
            sibling.save(b"second-before-clear".to_vec()).await.unwrap();
            sibling
                .save_file_drafts(b"second-draft-before-clear")
                .unwrap();

            let stamp_before = policy_stamp(&p.0);
            let stale_snapshot = sibling.start_save(b"stale-pre-clear-snapshot".to_vec());
            let stale_draft = sibling.start_file_drafts_save(b"stale-pre-clear-draft".to_vec());

            assert!(owner.clear_startup_state().await.unwrap().all_ok());
            let stamp_after = policy_stamp(&p.0);
            assert_ne!(
                stamp_before, stamp_after,
                "policy_stamp must detect a Clear even within the same filesystem mtime tick"
            );
            assert!(stale_snapshot.await.is_err());
            assert!(stale_draft.await.is_err());

            let current = policy(&p.0).unwrap();
            assert!(sibling.needs_profile_policy(&current));
            sibling.begin_startup_mutation();
            assert_cleared(sibling.apply_profile_policy(current).await.unwrap());
            assert_eq!(sibling.load().await.unwrap(), None);
            assert_eq!(sibling.load_file_drafts().await.unwrap(), None);

            owner.save(b"main-after-clear".to_vec()).await.unwrap();
            owner.save_file_drafts(b"main-draft-after-clear").unwrap();
            sibling.save(b"second-after-clear".to_vec()).await.unwrap();
            sibling
                .save_file_drafts(b"second-draft-after-clear")
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while sibling.file_draft_worker_running() || sibling.files_refcount() > 1 {
                assert!(Instant::now() < deadline);
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            drop((owner, sibling, main, second));

            let main = p.open(Start::Ordinary);
            let args = [main.child_arg(&second_id)];
            let second = p.open(Start::from_args(&args).unwrap());
            let owner = store(&main).await;
            let sibling = store(&second).await;
            assert_eq!(
                owner.load().await.unwrap().as_deref(),
                Some(&b"main-after-clear"[..])
            );
            assert_eq!(
                owner.load_file_drafts().await.unwrap().as_deref(),
                Some(&b"main-draft-after-clear"[..])
            );
            assert_eq!(
                sibling.load().await.unwrap().as_deref(),
                Some(&b"second-after-clear"[..])
            );
            assert_eq!(
                sibling.load_file_drafts().await.unwrap().as_deref(),
                Some(&b"second-draft-after-clear"[..])
            );
        });
    }

    #[test]
    fn an_unreadable_policy_at_delivery_preserves_files_and_blocks_writes() {
        let p = profile();
        let main = p.open(Start::Ordinary);
        let second = p.open(Start::New);
        block_on(async {
            let owner = store(&main).await;
            let sibling = store(&second).await;
            sibling.save(SNAPSHOT.to_vec()).await.unwrap();
            sibling.save_file_drafts(DRAFT).unwrap();
            assert!(owner.set_restore_enabled(false).await.unwrap());
            let observed = policy(&p.0).unwrap();
            std::fs::write(p.0.join("restore-enabled.json"), b"{bad").unwrap();
            sibling.begin_startup_mutation();
            assert!(sibling.apply_profile_policy(observed).await.is_err());
            assert!(sibling.start_save(b"blocked".to_vec()).await.is_err());
            assert_eq!(sibling.load().await.unwrap().unwrap(), SNAPSHOT);
            assert_eq!(sibling.load_file_drafts().await.unwrap().unwrap(), DRAFT);
        });
    }

    #[test]
    fn failed_accept_generation_in_apply_profile_policy_unfreezes_gate_and_blocks_writes() {
        let p = profile();
        let main = p.open(Start::Ordinary);
        let second = p.open(Start::New);
        block_on(async {
            let owner = store(&main).await;
            let sibling = store(&second).await;
            assert!(owner.clear_startup_state().await.unwrap().all_ok());
            let policy_file = second.storage.join("window-policy.json");
            std::fs::remove_file(&policy_file).unwrap();
            std::fs::create_dir(&policy_file).unwrap();

            let current = policy(&p.0).unwrap();
            sibling.begin_startup_mutation();
            assert!(sibling.apply_profile_policy(current).await.is_err());
            {
                let gate = sibling.gate.lock().unwrap();
                assert!(
                    !gate.frozen,
                    "failed apply_profile_policy must not leak gate.frozen"
                );
                assert_eq!(gate.restore, crate::platform::storage::RestoreMode::Unknown);
            }
            assert!(sibling.start_save(b"blocked".to_vec()).await.is_err());
        });
    }
}

#[test]
fn ordinary_start_restores_all_saved_windows_toward_the_last_active() {
    let profile = Profile::new();
    let unrelated = Profile::new();
    let main = profile.open(Start::Ordinary);
    let active = profile.open(Start::New);
    let other = profile.open(Start::Ordinary);
    active.focused().unwrap();
    assert_eq!(
        profile.saved().windows,
        [main.id.as_str(), active.id.as_str(), other.id.as_str()]
    );
    assert_eq!(profile.saved().active.as_deref(), Some(active.id.as_str()));
    assert_eq!(unrelated.open(Start::Ordinary).id, MAIN);
    assert_eq!(unrelated.saved().windows, [MAIN]);
    let (active_id, other_id) = (active.id.clone(), other.id.clone());
    // Drop the leases without a close callback, as on a fast process exit.
    drop((main, active, other));
    let restored = profile.open(Start::Ordinary);
    assert_eq!(restored.children, [other_id, active_id]);
}

#[test]
fn quit_preserves_windows_and_restore_children_only_open_their_own_id() {
    let profile = Profile::new();
    let mut main = profile.open(Start::Ordinary);
    let mut active = profile.open(Start::New);
    let mut other = profile.open(Start::New);
    active.focused().unwrap();
    for window in [&mut active, &mut main, &mut other] {
        window.close(true).unwrap();
    }
    let (active_id, other_id) = (active.id.clone(), other.id.clone());
    drop((main, active, other));

    let main = profile.open(Start::Ordinary);
    assert_eq!(main.id, MAIN);
    assert!(!main.active_on_start);
    assert_eq!(main.children, [other_id, active_id.clone()]);
    let args = [main.child_arg(&active_id)];
    let child = profile.open(Start::from_args(&args).unwrap());
    assert_eq!(child.id, active_id);
    assert!(child.active_on_start);
    assert!(child.children.is_empty());
    assert!(
        Window::open(profile.0.clone(), Start::from_args(&args).unwrap())
            .unwrap()
            .is_none()
    );
    assert!(Start::from_args(&["--restore-window=../../main".into()]).is_none());
}

#[test]
fn explicit_secondary_close_is_not_replayed_but_last_window_is_preserved() {
    let profile = Profile::new();
    let mut main = profile.open(Start::Ordinary);
    let mut other = profile.open(Start::New);
    other.focused().unwrap();
    other.close(false).unwrap();
    assert_eq!(profile.saved().windows, [MAIN]);
    main.close(false).unwrap();
    drop((main, other));
    let main = profile.open(Start::Ordinary);
    assert_eq!(main.id, MAIN);
    assert!(main.active_on_start);
    assert!(main.children.is_empty());
}

#[test]
fn profile_quit_signals_siblings_rejects_launches_and_keeps_membership() {
    let profile = Profile::new();
    let mut main = profile.open(Start::Ordinary);
    let mut secondary = profile.open(Start::New);
    assert!(main.close(true).unwrap());
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let signal = quit_signal(&profile.0).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while !profile_quitting(&signal).unwrap() {
                assert!(Instant::now() < deadline, "profile never requested quit");
                std::thread::yield_now();
            }
            assert!(
                Window::open(profile.0.clone(), Start::New)
                    .unwrap()
                    .is_none()
            );
            assert!(!secondary.close(false).unwrap());
            drop(secondary);
        });
        main.quit_other_windows().unwrap();
    });
    assert_eq!(profile.saved().windows.len(), 2);
}

#[test]
fn first_surviving_window_can_clear_startup_state_after_main_was_closed() {
    let profile = Profile::new();
    let mut main = profile.open(Start::Ordinary);
    let secondary = profile.open(Start::New);
    let secondary_id = secondary.id.clone();
    block_on(async {
        let owner = Store::open_window(main.storage.clone(), profile.0.clone(), true, true)
            .await
            .unwrap();
        let store = Store::open_window(secondary.storage.clone(), profile.0.clone(), false, false)
            .await
            .unwrap();
        assert!(!store.manages_startup_state());
        drop(owner);
        main.close(false).unwrap();
        store.refresh_profile_control();
        assert!(store.manages_startup_state());
        let sibling = profile.open(Start::New);
        let sibling_store = Store::open_window(
            sibling.storage.clone(),
            profile.0.clone(),
            sibling.leads_profile,
            false,
        )
        .await
        .unwrap();
        assert!(store.manages_startup_state());
        assert!(!sibling_store.manages_startup_state());
        assert!(store.clear_startup_state().await.unwrap().all_ok());
        assert_eq!(profile.saved().windows, [secondary_id]);
        assert!(!sibling_store.restore_enabled().await.unwrap());
    });
}

#[test]
fn a_live_sibling_restarts_saving_only_after_accepting_the_new_profile_policy() {
    let profile = Profile::new();
    let main = profile.open(Start::Ordinary);
    let sibling = profile.open(Start::New);
    block_on(async {
        let owner = Store::open_window(main.storage.clone(), profile.0.clone(), true, true)
            .await
            .unwrap();
        let store = Store::open_window(sibling.storage.clone(), profile.0.clone(), false, false)
            .await
            .unwrap();
        store.save(b"old workspace".to_vec()).await.unwrap();
        let stale = store.start_save(b"queued before Clear".to_vec());
        assert!(owner.clear_startup_state().await.unwrap().all_ok());
        assert!(stale.await.is_err());
        assert_eq!(profile.saved().windows, [MAIN]);
        let policy = policy(&profile.0).unwrap();
        store.begin_startup_mutation();
        assert_cleared(store.apply_profile_policy(policy).await.unwrap());
        assert!(store.load().await.unwrap().is_none());
        assert_eq!(profile.saved().windows, [MAIN]);
        store.save(b"new workspace".to_vec()).await.unwrap();
        assert_eq!(profile.saved().windows, [MAIN, sibling.id.as_str()]);
        assert_eq!(
            store.load().await.unwrap().as_deref(),
            Some(&b"new workspace"[..])
        );
    });
}

#[test]
fn clear_rejects_late_window_frame_saves_from_the_old_generation() {
    let profile = Profile::new();
    let main = profile.open(Start::Ordinary);
    let sibling = profile.open(Start::New);
    let frame = main.storage.join("window-frame.json");
    main.save_frame(None, || std::fs::write(&frame, b"old placement").is_ok())
        .unwrap();
    assert!(frame.exists());
    clear(&profile.0, Some(&main.storage)).unwrap();
    main.save_frame(None, || std::fs::write(&frame, b"stale placement").is_ok())
        .unwrap();
    assert!(!frame.exists());
    let sibling_frame = sibling.storage.join("window-frame.json");
    sibling
        .save_frame(None, || panic!("cleared sibling wrote a frame"))
        .unwrap();
    assert!(!sibling_frame.exists());
    let updated = profile.saved().generation;
    sibling.focused().unwrap();
    sibling
        .save_frame(Some(&updated), || {
            std::fs::create_dir_all(&sibling.storage).unwrap();
            std::fs::write(&sibling_frame, b"new placement").is_ok()
        })
        .unwrap();
    assert!(sibling_frame.exists());
    assert_eq!(profile.saved().windows, [MAIN, sibling.id.as_str()]);
    assert_eq!(profile.saved().active.as_deref(), Some(sibling.id.as_str()));
}

#[test]
fn connection_namespaces_keep_each_windows_state_separate_even_across_clear() {
    let profile = Profile::new();
    let remote = Profile::new();
    let main = profile.open(Start::Ordinary);
    let sibling = profile.open(Start::New);
    let remote_path = remote.0.join(sibling.storage.file_name().unwrap());
    block_on(async {
        let owner = Store::open_window(main.storage.clone(), profile.0.clone(), true, true)
            .await
            .unwrap();
        let local = Store::open_window(sibling.storage.clone(), profile.0.clone(), false, false)
            .await
            .unwrap();
        let connected = Store::open_window(remote_path.clone(), profile.0.clone(), false, false)
            .await
            .unwrap();
        local.save(b"local workspace".to_vec()).await.unwrap();
        connected.save(b"remote workspace".to_vec()).await.unwrap();
        assert_eq!(
            local.load().await.unwrap().as_deref(),
            Some(&b"local workspace"[..])
        );
        drop(connected);
        assert!(owner.clear_startup_state().await.unwrap().all_ok());
        local.begin_startup_mutation();
        assert_cleared(
            local
                .apply_profile_policy(policy(&profile.0).unwrap())
                .await
                .unwrap(),
        );
        local.save(b"new local workspace".to_vec()).await.unwrap();
        assert!(profile.saved().windows.contains(&sibling.id));
        let connected = Store::open_window(remote_path, profile.0.clone(), false, false)
            .await
            .unwrap();
        assert!(connected.load().await.unwrap().is_none());
    });
}

#[test]
fn local_clear_retires_an_existing_remote_snapshot_of_the_main_window() {
    let profile = Profile::new();
    let remote = Profile::new();
    let main = profile.open(Start::Ordinary);
    block_on(async {
        let legacy = Store::open(remote.0.clone()).await.unwrap();
        legacy.save(b"old remote workspace".to_vec()).await.unwrap();
        drop(legacy);
        let connected = Store::open_window(remote.0.clone(), profile.0.clone(), true, true)
            .await
            .unwrap();
        assert_eq!(
            connected.load().await.unwrap().as_deref(),
            Some(&b"old remote workspace"[..])
        );
        drop(connected);
        let local = Store::open_window(main.storage.clone(), profile.0.clone(), true, true)
            .await
            .unwrap();
        assert!(local.clear_startup_state().await.unwrap().all_ok());
        drop(local);
        let reconnected = Store::open_window(remote.0.clone(), profile.0.clone(), true, true)
            .await
            .unwrap();
        assert!(reconnected.load().await.unwrap().is_none());
    });
}

#[test]
fn new_window_does_not_restore_and_disable_or_clear_invalidates_old_children() {
    let profile = Profile::new();
    let main = profile.open(Start::Ordinary);
    let secondary = profile.open(Start::New);
    let args = [main.child_arg(&secondary.id)];
    drop((main, secondary));
    let new = profile.open(Start::from_args(&["--new-window".into()]).unwrap());
    assert_ne!(new.id, MAIN);
    assert!(!new.load_frame);
    assert!(new.children.is_empty());
    drop(new);

    block_on(async {
        let store = Store::open(profile.0.clone()).await.unwrap();
        assert!(store.set_restore_enabled(false).await.unwrap());
        assert!(profile.saved().windows.is_empty());
        let disabled = profile.open(Start::Ordinary);
        assert!(!disabled.load_frame);
        assert!(disabled.children.is_empty());
        assert!(
            Window::open(profile.0.clone(), Start::from_args(&args).unwrap())
                .unwrap()
                .is_none()
        );
        drop(disabled);
        store.set_restore_enabled(true).await.unwrap();

        let main = profile.open(Start::Ordinary);
        let secondary = profile.open(Start::New);
        let args = [main.child_arg(&secondary.id)];
        assert!(store.clear_startup_state().await.unwrap().all_ok());
        secondary.focused().unwrap();
        drop((main, secondary));
        assert!(profile.saved().windows.is_empty());
        assert!(
            Window::open(profile.0.clone(), Start::from_args(&args).unwrap())
                .unwrap()
                .is_none()
        );
    });
}

#[test]
fn window_state_and_placement_round_trip_independently() {
    use crate::platform::frame_file::{read_plain_file, write_plain_file};
    let profile = Profile::new();
    let main = profile.open(Start::Ordinary);
    let secondary = profile.open(Start::New);
    let secondary_id = secondary.id.clone();
    block_on(async {
        let first = Store::open(main.storage.clone()).await.unwrap();
        let second = Store::open_window(secondary.storage.clone(), profile.0.clone(), false, false)
            .await
            .unwrap();
        first.save(b"main workspace".to_vec()).await.unwrap();
        second.save(b"secondary workspace".to_vec()).await.unwrap();
        write_plain_file(
            &main.storage.join("window-frame.json"),
            "frame",
            b"main frame",
        )
        .unwrap();
        write_plain_file(
            &secondary.storage.join("window-frame.json"),
            "frame",
            b"secondary frame",
        )
        .unwrap();
        drop((first, second, main, secondary));

        let main = profile.open(Start::Ordinary);
        let args = [main.child_arg(&secondary_id)];
        let secondary = profile.open(Start::from_args(&args).unwrap());
        for (window, workspace, frame) in [
            (&main, &b"main workspace"[..], &b"main frame"[..]),
            (
                &secondary,
                &b"secondary workspace"[..],
                &b"secondary frame"[..],
            ),
        ] {
            let store = if window.is_main() {
                Store::open(window.storage.clone()).await.unwrap()
            } else {
                Store::open_window(window.storage.clone(), profile.0.clone(), false, false)
                    .await
                    .unwrap()
            };
            assert_eq!(store.load().await.unwrap().as_deref(), Some(workspace));
            assert_eq!(
                read_plain_file(&window.storage.join("window-frame.json")).as_deref(),
                Some(frame)
            );
        }
    });
}
