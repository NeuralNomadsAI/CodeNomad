#[cfg(windows)]
use std::path::PathBuf;
use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use notify::EventKind;

#[cfg(windows)]
use super::state::WatchKey;
use super::{CheckoutWatcherRegistry, WatcherLease};

async fn wait_revoked(lease: &WatcherLease) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let notified = lease.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if lease.revoked.load(Ordering::Acquire) {
                return;
            }
            notified.await;
        }
    })
    .await
    .expect("subscriber must receive checkout revocation");
}

#[test]
fn last_lease_releases_its_path_even_when_the_runtime_refuses_cleanup() {
    let registry = Arc::new(CheckoutWatcherRegistry::new());
    let dir = crate::shared::test_dir("watch-shutdown");
    let lease = registry.subscribe_blocking(vec![dir.clone()]).unwrap();
    assert_eq!(registry.path_refcount(&dir), 1);

    // Keep a current handle but close its blocking pool before returning the lease.
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let handle = runtime.handle().clone();
    drop(runtime);
    {
        let _entered = handle.enter();
        drop(lease);
    }
    assert_eq!(registry.subscriber_count(), 0);
    assert_eq!(registry.pending_unwatches.load(Ordering::Acquire), 0);
    assert_eq!(registry.watched_path_count(), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn registry_multiplexes_one_watcher_with_raii_cleanup_and_targeted_delivery() {
    let registry = Arc::new(CheckoutWatcherRegistry::new());
    let dir_a = crate::shared::test_dir("watch-mux-a");
    let dir_b = crate::shared::test_dir("watch-mux-b");

    let mut leases_a = Vec::new();
    for _ in 0..16 {
        let target = [(dir_a.clone(), None)];
        let lease = registry
            .try_subscribe_fast(&target)
            .unwrap_or_else(|| registry.subscribe_blocking(vec![dir_a.clone()]).unwrap());
        leases_a.push(lease);
    }
    let lease_b = registry.subscribe_blocking(vec![dir_b.clone()]).unwrap();

    #[cfg(not(target_os = "macos"))]
    assert_eq!(registry.watcher_creations(), 1, "16 concurrent subscriptions must share 1 OS watcher");
    #[cfg(target_os = "macos")]
    assert_eq!(registry.watcher_creations(), 2, "macOS keeps one watcher per distinct path without cross-path purge");
    assert_eq!(registry.path_refcount(&dir_a), 16);
    assert_eq!(registry.path_refcount(&dir_b), 1);
    assert_eq!(registry.subscriber_count(), 17);

    // Unrelated non-git file modification in dir_a must NOT spuriously trip leases.
    let mut normal_file_ev =
        notify::Event::new(EventKind::Modify(notify::event::ModifyKind::Data(notify::event::DataChange::Content)));
    normal_file_ev.paths.push(dir_a.join("README.md"));
    registry.inject_event(Ok(normal_file_ev));
    assert!(leases_a.iter().all(|l| !l.revoked.load(Ordering::Acquire)));
    assert!(!lease_b.revoked.load(Ordering::Acquire));

    // Real filesystem `.git` creation/removal in dir_a must trip ALL 16 leases on dir_a,
    // without tripping lease_b on dir_b.
    std::fs::write(dir_a.join(".git"), b"gitdir: /tmp/fake\n").unwrap();
    std::fs::remove_file(dir_a.join(".git")).unwrap();
    for lease in &leases_a {
        wait_revoked(lease).await;
    }
    assert!(!lease_b.revoked.load(Ordering::Acquire), "dir_b subscriber must remain unaffected");

    // Drop half of leases_a: refcount drops from 16 to 8 synchronously via fast path.
    leases_a.truncate(8);
    assert_eq!(registry.path_refcount(&dir_a), 8);
    assert_eq!(registry.subscriber_count(), 9);

    // Drop all leases: subscribers drop synchronously and RAII cleanup removes all watched paths.
    drop(leases_a);
    drop(lease_b);
    assert_eq!(registry.subscriber_count(), 0);
    registry.wait_pending_unwatches().await;
    assert_eq!(registry.watched_path_count(), 0);

    let _ = std::fs::remove_dir_all(&dir_a);
    let _ = std::fs::remove_dir_all(&dir_b);
}

#[tokio::test]
async fn registry_fails_closed_on_rescan_error_and_recovers_while_prior_lease_is_still_alive() {
    let registry = Arc::new(CheckoutWatcherRegistry::new());
    let dir_a = crate::shared::test_dir("watch-fail-a");
    let dir_b = crate::shared::test_dir("watch-fail-b");
    let missing = dir_a.join("does-not-exist-checkout");

    // Partial failure: watching [dir_a, missing] fails on `missing` and rolls back `dir_a`.
    assert!(registry.subscribe_blocking(vec![dir_a.clone(), missing]).is_err());
    assert_eq!(registry.watched_path_count(), 0, "failed watch must roll back previously added paths");
    assert_eq!(registry.subscriber_count(), 0, "failed watch must remove subscriber entry");

    // Rescan / overflow flag fails closed across ALL active subscribers, even on Access kind.
    let lease_a = registry.subscribe_blocking(vec![dir_a.clone()]).unwrap();
    let lease_b = registry.subscribe_blocking(vec![dir_b.clone()]).unwrap();
    let rescan =
        notify::Event::new(EventKind::Access(notify::event::AccessKind::Any)).set_flag(notify::event::Flag::Rescan);
    registry.inject_event(Ok(rescan));
    assert!(lease_a.revoked.load(Ordering::Acquire), "Rescan must fail closed for all subscribers");
    assert!(lease_b.revoked.load(Ordering::Acquire), "Rescan must fail closed for all subscribers");
    drop(lease_a);
    drop(lease_b);
    registry.wait_pending_unwatches().await;

    // Notify error trips all active subscribers, refuses try_subscribe_fast, and immediately
    // replaces the watcher when a new subscriber arrives while the prior lease is STILL ALIVE.
    let prior_lease = registry.subscribe_blocking(vec![dir_a.clone()]).unwrap();
    let creations_before_err = registry.watcher_creations();
    registry.inject_event(Err(notify::Error::generic("simulated buffer overflow")));
    assert!(prior_lease.revoked.load(Ordering::Acquire));
    assert!(
        registry.try_subscribe_fast(&[(dir_a.clone(), None)]).is_none(),
        "fast path must refuse admission while watcher is errored"
    );
    // Prior lease is still alive; subscribe_blocking replaces the errored watcher immediately.
    let fresh_lease = registry.subscribe_blocking(vec![dir_a.clone()]).unwrap();
    assert!(
        registry.watcher_creations() > creations_before_err,
        "subscribe_blocking must replace an errored watcher even while an old lease is still held"
    );
    assert!(!fresh_lease.revoked.load(Ordering::Acquire));
    assert_eq!(registry.path_refcount(&dir_a), 2);
    // Fresh watcher actively detects real `.git` revocation for fresh_lease.
    std::fs::write(dir_a.join(".git"), b"gitdir: /tmp/fake\n").unwrap();
    std::fs::remove_file(dir_a.join(".git")).unwrap();
    wait_revoked(&fresh_lease).await;

    drop(prior_lease);
    drop(fresh_lease);
    registry.wait_pending_unwatches().await;
    assert_eq!(registry.watched_path_count(), 0);

    let _ = std::fs::remove_dir_all(&dir_a);
    let _ = std::fs::remove_dir_all(&dir_b);
}

#[tokio::test]
async fn registry_rewatches_recreated_directory_while_prior_lease_is_still_alive() {
    let registry = Arc::new(CheckoutWatcherRegistry::new());
    let parent = crate::shared::test_dir("watch-recreate-parent");
    let dir = parent.join("checkout");
    std::fs::create_dir_all(&dir).unwrap();

    let lease1 = registry.subscribe_blocking(vec![dir.clone()]).unwrap();
    // Simulate notify dropping its OS watch when the directory is deleted/moved while
    // `lease1` still holds `refcount == 1`, then physically remove and recreate `dir`.
    registry.simulate_os_watch_drop(&dir);
    let mut rm_ev = notify::Event::new(EventKind::Remove(notify::event::RemoveKind::Folder));
    rm_ev.paths.push(dir.clone());
    registry.inject_event(Ok(rm_ev));
    assert!(lease1.revoked.load(Ordering::Acquire));
    assert!(registry.try_subscribe_fast(&[(dir.clone(), None)]).is_none(), "stale path must bypass try_subscribe_fast");

    let moved_aside = parent.join("checkout-old");
    std::fs::rename(&dir, &moved_aside).unwrap();
    std::fs::create_dir_all(&dir).unwrap();

    // While lease1 is still alive, lease2 must re-watch the recreated directory cleanly.
    // Without re-watching, the real `.git` revocation below would never fire because the
    // previous OS watch was dropped above.
    let lease2 = registry.subscribe_blocking(vec![dir.clone()]).unwrap();
    assert!(!lease2.revoked.load(Ordering::Acquire));
    assert_eq!(registry.path_refcount(&dir), 2);
    std::fs::write(dir.join(".git"), b"gitdir: /tmp/recreated\n").unwrap();
    std::fs::remove_file(dir.join(".git")).unwrap();
    wait_revoked(&lease2).await;

    drop(lease1);
    drop(lease2);
    registry.wait_pending_unwatches().await;
    assert_eq!(registry.watched_path_count(), 0);
    let _ = std::fs::remove_dir_all(&parent);
}

#[tokio::test]
async fn registry_routes_ancestor_rename_under_watched_repo_and_windows_case_variants() {
    let registry = Arc::new(CheckoutWatcherRegistry::new());
    let repo = crate::shared::test_dir("watch-ancestor-repo");
    let dot_cn = repo.join(".codenomad");
    let wt = dot_cn.join("worktrees").join("wt1");
    std::fs::create_dir_all(&wt).unwrap();

    let lease_repo = registry.subscribe_blocking(vec![repo.clone()]).unwrap();
    let lease_wt = registry.subscribe_blocking(vec![wt.clone()]).unwrap();

    // Renaming `<repo>/.codenomad` has parent `<repo>` (which IS in `by_path`), yet must STILL
    // revoke `<repo>/.codenomad/worktrees/wt1` via the unconditional ancestor check.
    let mut rename_ev =
        notify::Event::new(EventKind::Modify(notify::event::ModifyKind::Name(notify::event::RenameMode::From)));
    rename_ev.paths.push(dot_cn.clone());
    registry.inject_event(Ok(rename_ev));
    assert!(
        lease_wt.revoked.load(Ordering::Acquire),
        "renaming <repo>/.codenomad must revoke nested worktree even when <repo> is also watched"
    );
    assert!(!lease_repo.revoked.load(Ordering::Acquire), "unrelated repo subdir rename must not trip repo itself");

    #[cfg(windows)]
    {
        // Windows case-insensitive + verbatim prefix + forward-slash normalization.
        let upper_verbatim = PathBuf::from(format!("\\\\?\\{}", wt.to_string_lossy().to_ascii_uppercase()));
        assert_eq!(WatchKey::from_path(&wt), WatchKey::from_path(&upper_verbatim));
        let forward_slashes = PathBuf::from(wt.to_string_lossy().replace('\\', "/").to_ascii_lowercase());
        assert_eq!(WatchKey::from_path(&wt), WatchKey::from_path(&forward_slashes));

        let lease_case = registry.subscribe_blocking(vec![upper_verbatim]).unwrap();
        assert_eq!(registry.path_refcount(&wt), 2, "case variants must share the same refcounted entry");
        let mut mixed_git_ev = notify::Event::new(EventKind::Remove(notify::event::RemoveKind::File));
        mixed_git_ev.paths.push(PathBuf::from(format!("{}/.GIT", wt.to_string_lossy().to_ascii_lowercase())));
        registry.inject_event(Ok(mixed_git_ev));
        assert!(lease_case.revoked.load(Ordering::Acquire), "mixed-case Windows event must trip subscriber");
        drop(lease_case);
    }

    drop(lease_repo);
    drop(lease_wt);
    registry.wait_pending_unwatches().await;
    assert_eq!(registry.watched_path_count(), 0);
    let _ = std::fs::remove_dir_all(&repo);
}

#[tokio::test]
async fn registry_detects_silent_directory_identity_change_without_remove_event() {
    let registry = Arc::new(CheckoutWatcherRegistry::new());
    let parent = crate::shared::test_dir("watch-silent-identity-parent");
    let dir = parent.join("checkout");
    std::fs::create_dir_all(&dir).unwrap();
    let old_id = crate::fs_util::directory_identity(&dir).unwrap();

    let lease1 = registry.subscribe_blocking(vec![dir.clone()]).unwrap();
    // Matching in-memory identity succeeds on the syscall-free fast path.
    let fast_same = registry.try_subscribe_fast(&[(dir.clone(), Some(old_id.clone()))]);
    assert!(fast_same.is_some(), "matching directory identity should take the fast path");
    drop(fast_same);

    // Simulate Windows ReadDirectoryChangesW silently dropping its watch WITHOUT delivering
    // any Remove event, then physically replace the directory on disk with a new identity.
    registry.simulate_os_watch_drop(&dir);
    let moved_aside = parent.join("checkout-old");
    std::fs::rename(&dir, &moved_aside).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let new_id = crate::fs_util::directory_identity(&dir).unwrap();
    assert_ne!(old_id, new_id, "recreated directory must have a fresh directory identity");

    // No Remove event was injected; `try_subscribe_fast` must still reject the stale entry
    // because the new OwnedProof in-memory identity differs from `entry.identity`.
    assert!(
        registry.try_subscribe_fast(&[(dir.clone(), Some(new_id.clone()))]).is_none(),
        "mismatched OwnedProof identity must bypass try_subscribe_fast even without a Remove event"
    );

    // Fallback to `subscribe_blocking` detects the identity change, trips the prior `lease1`
    // armed on the old directory identity, and re-arms the OS watch on the recreated directory
    // so real `.git` revocation fires immediately for `lease2`.
    assert!(!lease1.revoked.load(Ordering::Acquire), "no Remove event was injected before re-subscribe");
    let lease2 = registry.subscribe_blocking(vec![dir.clone()]).unwrap();
    assert!(
        lease1.revoked.load(Ordering::Acquire),
        "re-arming a watch after directory identity replacement must immediately trip prior leases"
    );
    assert!(!lease2.revoked.load(Ordering::Acquire));
    assert_eq!(registry.path_refcount(&dir), 2);
    std::fs::write(dir.join(".git"), b"gitdir: /tmp/silent-recreated\n").unwrap();
    std::fs::remove_file(dir.join(".git")).unwrap();
    wait_revoked(&lease2).await;

    drop(lease1);
    drop(lease2);
    registry.wait_pending_unwatches().await;
    assert_eq!(registry.watched_path_count(), 0);
    let _ = std::fs::remove_dir_all(&parent);
}

#[tokio::test]
async fn registry_marks_watched_paths_stale_when_by_path_is_empty() {
    let registry = Arc::new(CheckoutWatcherRegistry::new());
    let parent = crate::shared::test_dir("watch-watched-paths-gap");
    let dir = parent.join("checkout");
    std::fs::create_dir_all(&dir).unwrap();

    let lease1 = registry.subscribe_blocking(vec![dir.clone()]).unwrap();
    // Simulate the transient window where subscriber removal has emptied `by_path` while
    // `watched_paths` still tracks the OS watch (before deferred `release_blocking` runs).
    registry.remove_subscriber(lease1.sub_id, &lease1.watch_keys);
    assert_eq!(registry.subscriber_count(), 0);

    let mut rm_ev = notify::Event::new(EventKind::Remove(notify::event::RemoveKind::Folder));
    rm_ev.paths.push(dir.clone());
    registry.inject_event(Ok(rm_ev));

    assert!(
        registry.try_subscribe_fast(&[(dir.clone(), None)]).is_none(),
        "structural event during empty by_path window must mark watched_paths entry stale"
    );

    drop(lease1);
    registry.wait_pending_unwatches().await;
    assert_eq!(registry.watched_path_count(), 0);
    assert!(registry.subscriptions.lock().unwrap().watched_paths.is_empty());
    let _ = std::fs::remove_dir_all(&parent);
}

#[tokio::test]
async fn registry_ignores_folder_create_and_metadata_on_watched_dirs_but_revokes_git_folder() {
    let registry = Arc::new(CheckoutWatcherRegistry::new());
    let parent = crate::shared::test_dir("watch-dir-revoke-filter");
    let dir = parent.join("checkout");
    std::fs::create_dir_all(&dir).unwrap();

    let lease = registry.subscribe_blocking(vec![dir.clone()]).unwrap();

    for path in [&dir, &parent] {
        let mut mkdir_ev = notify::Event::new(EventKind::Create(notify::event::CreateKind::Folder));
        mkdir_ev.paths.push(path.clone());
        registry.inject_event(Ok(mkdir_ev));

        let mut meta_ev = notify::Event::new(EventKind::Modify(notify::event::ModifyKind::Metadata(
            notify::event::MetadataKind::Any,
        )));
        meta_ev.paths.push(path.clone());
        registry.inject_event(Ok(meta_ev));
    }

    assert!(
        !lease.revoked.load(Ordering::Acquire),
        "folder create and metadata events on watched dir or ancestor must not revoke lease"
    );

    let mut git_dir_ev = notify::Event::new(EventKind::Create(notify::event::CreateKind::Folder));
    git_dir_ev.paths.push(dir.join(".git"));
    registry.inject_event(Ok(git_dir_ev));

    assert!(
        lease.revoked.load(Ordering::Acquire),
        "creating a .git directory inside a watched checkout must still revoke lease"
    );

    drop(lease);
    registry.wait_pending_unwatches().await;
    assert_eq!(registry.watched_path_count(), 0);
    let _ = std::fs::remove_dir_all(&parent);
}
