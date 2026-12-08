use super::*;
use crate::platform::{block_on, storage::Store};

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
        assert!(store.apply_profile_policy(policy).await.unwrap().all_ok());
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
        assert!(
            local
                .apply_profile_policy(policy(&profile.0).unwrap())
                .await
                .unwrap()
                .all_ok()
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
