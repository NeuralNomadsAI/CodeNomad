use super::revive::{revive_opencode_login_with, unit_environment_covers};
use super::*;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

/// The revival try-locks the process-wide login-start lock, so the tests whose outcome
/// depends on that lock run one at a time.
static REVIVE_TESTS: std::sync::LazyLock<tokio::sync::Mutex<()>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));

struct CountingOwner {
    installed: AtomicBool,
    target: std::sync::Mutex<Option<std::path::PathBuf>>,
    installed_calls: AtomicUsize,
    installs: AtomicUsize,
    removes: AtomicUsize,
    resets: AtomicUsize,
    revives: AtomicUsize,
    starts: AtomicUsize,
    pinned: std::sync::Mutex<Option<Vec<(String, String)>>>,
    revived_binary: std::sync::Mutex<Option<std::path::PathBuf>>,
}

impl CountingOwner {
    fn new(installed: bool) -> Self {
        Self::with_target(installed, installed.then(|| std::path::PathBuf::from("/bin/codenomad-rs")))
    }

    fn with_target(installed: bool, target: Option<std::path::PathBuf>) -> Self {
        Self {
            installed: AtomicBool::new(installed),
            target: std::sync::Mutex::new(target),
            installed_calls: AtomicUsize::new(0),
            installs: AtomicUsize::new(0),
            removes: AtomicUsize::new(0),
            resets: AtomicUsize::new(0),
            revives: AtomicUsize::new(0),
            starts: AtomicUsize::new(0),
            pinned: std::sync::Mutex::new(Some(Vec::new())),
            revived_binary: std::sync::Mutex::new(None),
        }
    }
}

impl LoginOwner for CountingOwner {
    async fn entry(&self) -> Result<InstalledEntry, Failure> {
        self.installed_calls.fetch_add(1, Ordering::SeqCst);
        if self.installed.load(Ordering::SeqCst) {
            Ok(InstalledEntry::Owned { target: self.target.lock().unwrap().clone() })
        } else {
            Ok(InstalledEntry::Absent)
        }
    }

    async fn install_launch(&self, launch: &Launch) -> Result<(), Failure> {
        self.installs.fetch_add(1, Ordering::SeqCst);
        *self.target.lock().unwrap() = Some(std::path::PathBuf::from(&launch.command));
        self.installed.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn remove_owned(&self) -> Result<(), Failure> {
        self.removes.fetch_add(1, Ordering::SeqCst);
        *self.target.lock().unwrap() = None;
        self.installed.store(false, Ordering::SeqCst);
        Ok(())
    }

    async fn reset_failed(&self) -> Result<(), Failure> {
        self.resets.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn pinned_environment(&self) -> Option<Vec<(String, String)>> {
        self.pinned.lock().unwrap().clone()
    }

    async fn revive_failed(
        &self,
        expected_binary: &std::path::Path,
        claim: &AtomicBool,
        still_current: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<LoginUnitRevival, Failure> {
        self.revives.fetch_add(1, Ordering::SeqCst);
        // Mirrors the owner contract: a superseded acquisition is abandoned before the
        // reset and again right before the start (the fake performs no reset);
        // only a revival that starts the unit spends the claim.
        if !still_current() {
            return Ok(LoginUnitRevival::Idle);
        }
        if !still_current() {
            return Ok(LoginUnitRevival::Idle);
        }
        if claim.swap(true, Ordering::SeqCst) {
            return Ok(LoginUnitRevival::Idle);
        }
        *self.revived_binary.lock().unwrap() = Some(expected_binary.to_owned());
        self.starts.fetch_add(1, Ordering::SeqCst);
        Ok(LoginUnitRevival::Started)
    }
}

/// An app over `data`, with OpenCode pinned to `/pinned/opencode`.
fn fixture_app(data: &std::path::Path) -> crate::App {
    std::fs::create_dir_all(data).unwrap();
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        data.join("config.yaml").to_str().unwrap(),
    ));
    let _ = settings.patch(
        crate::settings::Kind::Config,
        "server",
        &json!({"opencodeBinary": "/other/configured-opencode"}),
    );
    let native = crate::opencode::Native::connect("/pinned/opencode").unwrap();
    native.pin_binary();
    crate::App::new(
        auth,
        0,
        data.to_path_buf(),
        data.to_path_buf(),
        true,
        settings,
        json!({}),
        native,
        "/pinned/opencode".into(),
        None,
        crate::files::watch::Watches::new(tx),
    )
}

#[tokio::test]
async fn selection_honors_pinned_binary_over_settings() {
    let data = crate::shared::test_dir("login-start-pinned");
    let app = fixture_app(&data);

    assert_eq!(selection(&app).await, "/pinned/opencode");

    let _ = std::fs::remove_dir_all(&data);
}

#[tokio::test]
async fn test_builds_never_touch_the_host_login_unit() {
    assert!(host_owner(OPENCODE_SPEC).is_none());
    assert!(host_owner(SERVER_SPEC).is_none());
    let data = crate::shared::test_dir("login-start-untouched");
    let Json(state) = read(State(Arc::new(fixture_app(&data)))).await.unwrap();
    assert_eq!(state, json!({"state":"unavailable"}));
    let _ = std::fs::remove_dir_all(&data);
}

#[tokio::test]
async fn client_disconnect_keeps_locks_held_until_detached_work_completes() {
    let root = crate::shared::test_dir("login-start-disconnect");
    let xdg = root.join("xdg data");
    let unit_file = root.join("codenomad-server-login.service");
    let src1 = root.join("app1");
    let src2 = root.join("app2");
    for (dir, tag) in [(&src1, "v1"), (&src2, "v2")] {
        std::fs::create_dir_all(dir.join("public")).unwrap();
        std::fs::write(dir.join("codenomad-rs"), format!("bin-{tag}")).unwrap();
        std::fs::write(dir.join("public").join("index.html"), format!("<html>{tag}</html>")).unwrap();
    }

    let serial = Arc::new(tokio::sync::Mutex::new(()));
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();

    let req = run_serialized(Arc::clone(&serial), {
        let xdg = xdg.clone();
        let src1_exe = src1.join("codenomad-rs");
        let unit_file = unit_file.clone();
        async move {
            let guard = appimage_stage::StageGuard::acquire(Some(xdg.as_os_str()), None, Duration::from_secs(5))
                .map_err(|_| Failure::Failed)?;
            let staged1 = appimage_stage::stage_payload_in(&src1_exe, &guard.versions_dir, guard.has_lock())
                .map_err(|_| Failure::Failed)?;
            let _ = entered_tx.send(staged1.clone());
            let _ = release_rx.await;
            let s = staged1.to_string_lossy();
            let cond = s.replace('%', "%%");
            let exec = s.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%").replace('$', "$$");
            std::fs::write(
                &unit_file,
                format!(
                    "[Unit]\nDescription=CodeNomad: start CodeNomad server at login\nConditionPathExists={cond}\n\n[Service]\nExecStart=\"{exec}\" \"serve\"\n"
                ),
            )
            .map_err(|_| Failure::Failed)?;
            let _ = appimage_stage::cleanup_unused_in(&guard.base, Some(&unit_file), Some(&staged1));
            drop(guard);
            let _ = done_tx.send(());
            Ok(())
        }
    });
    let mut req = Box::pin(req);
    let staged1 = tokio::select! {
        res = &mut req => panic!("request finished before pause: {res:?}"),
        staged = entered_rx => staged.unwrap(),
    };
    drop(req);

    assert!(serial.try_lock().is_err(), "SERIAL must remain held after request drop");
    let lock_err = appimage_stage::StageGuard::acquire(Some(xdg.as_os_str()), None, Duration::from_millis(80))
        .err()
        .expect(".stage.lock must remain held after request drop");
    assert_eq!(lock_err.kind(), std::io::ErrorKind::TimedOut);

    let second = tokio::spawn({
        let serial = Arc::clone(&serial);
        let xdg = xdg.clone();
        let src2_exe = src2.join("codenomad-rs");
        let unit_file = unit_file.clone();
        async move {
            run_serialized(serial, async move {
                let guard = appimage_stage::StageGuard::acquire(Some(xdg.as_os_str()), None, Duration::from_secs(5))
                    .map_err(|_| Failure::Failed)?;
                let staged2 = appimage_stage::stage_payload_in(&src2_exe, &guard.versions_dir, guard.has_lock())
                    .map_err(|_| Failure::Failed)?;
                let _ = appimage_stage::cleanup_unused_in(&guard.base, Some(&unit_file), Some(&staged2));
                Ok(())
            })
            .await
        }
    });

    let _ = release_tx.send(());
    done_rx.await.unwrap();
    second.await.unwrap().unwrap();
    assert!(staged1.is_file(), "version named by the unit must survive");
    assert!(staged1.parent().unwrap().join("public").join("index.html").is_file());
    assert!(serial.try_lock().is_ok(), "SERIAL must be released once work finishes");

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn refresh_counts_probes_on_non_linux_and_rechecks_on_linux() {
    // 1. Non-Linux (recheck = false): normal refresh makes 1 install and matches origin/dev probe counts (1 + 1).
    let server = CountingOwner::new(true);
    let legacy = CountingOwner::new(false);
    refresh_desktop_daemon(
        &server,
        Some(&legacy),
        false,
        |_| true,
        || std::future::ready(Ok(())),
        |()| std::future::ready(Ok(server_launch_for("/bin/codenomad-rs"))),
        |(), _| std::future::ready(()),
    )
    .await;
    assert_eq!(server.installs.load(Ordering::SeqCst), 1);
    assert_eq!(server.installed_calls.load(Ordering::SeqCst), 1);
    assert_eq!(legacy.installed_calls.load(Ordering::SeqCst), 1);

    // 2. Non-Linux (recheck = false): both off -> 0 installs, 1 + 1 probes.
    let server = CountingOwner::new(false);
    let legacy = CountingOwner::new(false);
    refresh_desktop_daemon(
        &server,
        Some(&legacy),
        false,
        |_| true,
        || std::future::ready(Ok(())),
        |()| std::future::ready(Ok(server_launch_for("/bin/codenomad-rs"))),
        |(), _| std::future::ready(()),
    )
    .await;
    assert_eq!(server.installs.load(Ordering::SeqCst), 0);
    assert_eq!(server.installed_calls.load(Ordering::SeqCst), 1);
    assert_eq!(legacy.installed_calls.load(Ordering::SeqCst), 1);

    // 3. Non-Linux (recheck = false): legacy migration -> 1 install, 1 remove, 1 + 1 probes.
    let server = CountingOwner::new(false);
    let legacy = CountingOwner::new(true);
    refresh_desktop_daemon(
        &server,
        Some(&legacy),
        false,
        |_| true,
        || std::future::ready(Ok(())),
        |()| std::future::ready(Ok(server_launch_for("/bin/codenomad-rs"))),
        |(), _| std::future::ready(()),
    )
    .await;
    assert_eq!(server.installs.load(Ordering::SeqCst), 1);
    assert_eq!(legacy.removes.load(Ordering::SeqCst), 1);
    assert_eq!(server.installed_calls.load(Ordering::SeqCst), 1);
    assert_eq!(legacy.installed_calls.load(Ordering::SeqCst), 1);

    // 4. Linux (recheck = true): normal refresh makes 1 install, rechecks under lock & after staging (3 probes total,
    //    reusing refresh_server_locked's result instead of calling installed() a 4th time).
    let server = CountingOwner::new(true);
    let legacy = CountingOwner::new(false);
    refresh_desktop_daemon(
        &server,
        Some(&legacy),
        true,
        |_| true,
        || std::future::ready(Ok(())),
        |()| std::future::ready(Ok(server_launch_for("/staged/codenomad-rs"))),
        |(), _| std::future::ready(()),
    )
    .await;
    assert_eq!(server.installs.load(Ordering::SeqCst), 1);
    assert_eq!(server.installed_calls.load(Ordering::SeqCst), 3);
    assert_eq!(legacy.installed_calls.load(Ordering::SeqCst), 1);

    // 5. Linux (recheck = true): turned off while waiting for lock -> skips build_launch and install.
    let server = CountingOwner::new(true);
    let built = AtomicBool::new(false);
    refresh_desktop_daemon(
        &server,
        None,
        true,
        |_| true,
        || {
            server.installed.store(false, Ordering::SeqCst);
            std::future::ready(Ok(()))
        },
        |()| {
            built.store(true, Ordering::SeqCst);
            std::future::ready(Ok(server_launch_for("/staged/codenomad-rs")))
        },
        |(), _| std::future::ready(()),
    )
    .await;
    assert!(!built.load(Ordering::SeqCst));
    assert_eq!(server.installs.load(Ordering::SeqCst), 0);

    // 6. Linux (recheck = true): turned off during staging -> does not reinstall.
    let server = CountingOwner::new(true);
    refresh_desktop_daemon(
        &server,
        None,
        true,
        |_| true,
        || std::future::ready(Ok(())),
        |()| {
            server.installed.store(false, Ordering::SeqCst);
            std::future::ready(Ok(server_launch_for("/staged/codenomad-rs")))
        },
        |(), _| std::future::ready(()),
    )
    .await;
    assert!(!server.installed.load(Ordering::SeqCst));
    assert_eq!(server.installs.load(Ordering::SeqCst), 0);

    // 7. Linux (recheck = true): legacy disappears during build_launch -> migration does not install server.
    let server = CountingOwner::new(false);
    let legacy = CountingOwner::new(true);
    let migrated = migrate_owners_async(
        &legacy,
        &server,
        (),
        true,
        |()| {
            legacy.installed.store(false, Ordering::SeqCst);
            std::future::ready(Ok(server_launch_for("/staged/codenomad-rs")))
        },
        |(), _| std::future::ready(()),
    )
    .await
    .unwrap();
    assert_eq!(migrated, (false, false));
    assert_eq!(server.installs.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn contended_lock_from_staged_copy_leaves_unit_unchanged_in_refresh() {
    let root = crate::shared::test_dir("login-start-staged-contended");
    let src = root.join("app");
    let xdg = root.join("xdg");
    std::fs::create_dir_all(src.join("public")).unwrap();
    std::fs::write(src.join("codenomad-rs"), b"v1").unwrap();
    std::fs::write(src.join("public").join("index.html"), "<html>v1</html>").unwrap();

    // Another process holds .stage.lock while staging a newer version.
    let held = appimage_stage::StageGuard::acquire(Some(xdg.as_os_str()), None, Duration::from_secs(5)).unwrap();
    let staged_exe =
        appimage_stage::stage_payload_in(&src.join("codenomad-rs"), &held.versions_dir, held.has_lock()).unwrap();

    // Refresh from the running staged copy (no APPDIR) hits TimedOut -> leaves unit untouched.
    let server = CountingOwner::with_target(true, Some(staged_exe.clone()));
    let built = AtomicBool::new(false);
    refresh_desktop_daemon(
        &server,
        None,
        true,
        |target| should_refresh_target(target, &staged_exe, None, Some(xdg.as_os_str()), None),
        || {
            std::future::ready(
                appimage_stage::acquire_guard_for(
                    &staged_exe,
                    None,
                    Some(xdg.as_os_str()),
                    None,
                    appimage_stage::GuardMode::Opportunistic,
                    Duration::from_millis(80),
                )
                .map_err(|_| Failure::Failed),
            )
        },
        |_| {
            built.store(true, Ordering::SeqCst);
            std::future::ready(Ok(server_launch_for(staged_exe.to_str().unwrap())))
        },
        |_, _| std::future::ready(()),
    )
    .await;
    assert!(!built.load(Ordering::SeqCst));
    assert_eq!(server.installs.load(Ordering::SeqCst), 0);

    drop(held);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn startup_refresh_only_rewrites_own_entry_or_a_broken_target() {
    let root = crate::shared::test_dir("login-start-own-entry");
    let main_dir = root.join("Install Café Main");
    let portable_dir = root.join("Portable Copie");
    std::fs::create_dir_all(&main_dir).unwrap();
    std::fs::create_dir_all(&portable_dir).unwrap();
    let bin_name = if cfg!(windows) { "codenomad-rs.exe" } else { "codenomad-rs" };
    let main_exe = main_dir.join(bin_name);
    let portable_exe = portable_dir.join(bin_name);
    std::fs::write(&main_exe, b"main").unwrap();
    std::fs::write(&portable_exe, b"portable").unwrap();

    // 1. Entry points to another existing installation -> left untouched silently (0 locks, 0 installs, 0 legacy probes).
    let server = CountingOwner::with_target(true, Some(main_exe.clone()));
    let legacy = CountingOwner::new(false);
    let guard_taken = AtomicBool::new(false);
    refresh_desktop_daemon(
        &server,
        Some(&legacy),
        false,
        |target| should_refresh_target(target, &portable_exe, None, None, None),
        || {
            guard_taken.store(true, Ordering::SeqCst);
            std::future::ready(Ok(()))
        },
        |()| std::future::ready(Ok(server_launch_for(portable_exe.to_str().unwrap()))),
        |(), _| std::future::ready(()),
    )
    .await;
    assert!(!guard_taken.load(Ordering::SeqCst));
    assert_eq!(server.installs.load(Ordering::SeqCst), 0);
    assert_eq!(server.installed_calls.load(Ordering::SeqCst), 1);
    assert_eq!(legacy.installed_calls.load(Ordering::SeqCst), 0);
    assert_eq!(server.target.lock().unwrap().as_deref(), Some(main_exe.as_path()));

    // 2. Same path (including case-insensitive + accents + spaces on Windows) -> refreshed.
    let same_spelling = if cfg!(windows) {
        std::path::PathBuf::from(main_exe.to_string_lossy().to_uppercase())
    } else {
        main_dir.join(".").join(bin_name)
    };
    let server = CountingOwner::with_target(true, Some(same_spelling));
    refresh_desktop_daemon(
        &server,
        Some(&legacy),
        false,
        |target| should_refresh_target(target, &main_exe, None, None, None),
        || std::future::ready(Ok(())),
        |()| std::future::ready(Ok(server_launch_for(main_exe.to_str().unwrap()))),
        |(), _| std::future::ready(()),
    )
    .await;
    assert_eq!(server.installs.load(Ordering::SeqCst), 1);
    assert_eq!(server.target.lock().unwrap().as_deref(), Some(main_exe.as_path()));

    // 3. Entry points to a file that no longer exists -> broken entry is repaired.
    let missing_exe = root.join("Deleted Install").join(bin_name);
    let server = CountingOwner::with_target(true, Some(missing_exe));
    refresh_desktop_daemon(
        &server,
        Some(&legacy),
        false,
        |target| should_refresh_target(target, &portable_exe, None, None, None),
        || std::future::ready(Ok(())),
        |()| std::future::ready(Ok(server_launch_for(portable_exe.to_str().unwrap()))),
        |(), _| std::future::ready(()),
    )
    .await;
    assert_eq!(server.installs.load(Ordering::SeqCst), 1);
    assert_eq!(server.target.lock().unwrap().as_deref(), Some(portable_exe.as_path()));

    // 4. Unreadable target (None) -> left untouched silently.
    let server = CountingOwner::with_target(true, None);
    refresh_desktop_daemon(
        &server,
        Some(&legacy),
        false,
        |target| should_refresh_target(target, &portable_exe, None, None, None),
        || std::future::ready(Ok(())),
        |()| std::future::ready(Ok(server_launch_for(portable_exe.to_str().unwrap()))),
        |(), _| std::future::ready(()),
    )
    .await;
    assert_eq!(server.installs.load(Ordering::SeqCst), 0);

    // 5. Linux re-reads under the lock: an entry that moves to another installation while the guard is
    // taken, or while the launch is built, is left to that installation.
    for moves_during_build in [false, true] {
        let server = CountingOwner::with_target(true, Some(main_exe.clone()));
        let built = AtomicBool::new(false);
        let take_over = || *server.target.lock().unwrap() = Some(portable_exe.clone());
        refresh_desktop_daemon(
            &server,
            Some(&legacy),
            true,
            |target| should_refresh_target(target, &main_exe, None, None, None),
            || {
                if !moves_during_build {
                    take_over();
                }
                std::future::ready(Ok(()))
            },
            |()| {
                built.store(true, Ordering::SeqCst);
                if moves_during_build {
                    take_over();
                }
                std::future::ready(Ok(server_launch_for(main_exe.to_str().unwrap())))
            },
            |(), _| std::future::ready(()),
        )
        .await;
        assert_eq!(built.load(Ordering::SeqCst), moves_during_build);
        assert_eq!(server.installs.load(Ordering::SeqCst), 0);
        assert_eq!(server.target.lock().unwrap().as_deref(), Some(portable_exe.as_path()));
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn acquire_revival_never_touches_the_host_login_unit_in_tests() {
    let lifecycle = crate::opencode::daemon::Lifecycle::new("opencode".into(), reqwest::Client::new());
    assert_eq!(revive_opencode_login(&lifecycle, &[], &|| true).await, LoginUnitRevival::Idle);
}

#[test]
fn unit_environment_covers_requires_pins_to_match_and_deltas_to_be_pinned() {
    let inherited = vec![("PATH".to_owned(), "/bin".to_owned())];
    // The profile pins nothing: the session environment already provides everything.
    assert!(unit_environment_covers(&inherited, &inherited, &[]));
    // A profile override the unit does not pin: the systemd daemon would miss it.
    let level = vec![("OPENCODE_LOG_LEVEL".to_owned(), "debug".to_owned())];
    assert!(!unit_environment_covers(&level, &inherited, &[]));
    // The unit pins a PATH the acquisition would not set: it would override the session.
    let stale = vec![("PATH".to_owned(), "/login/PATH".to_owned())];
    assert!(!unit_environment_covers(&inherited, &inherited, &stale));
    // A pinned variable the acquisition keeps: unit and lazy spawn agree.
    let agree = vec![("PATH".to_owned(), "/bin".to_owned())];
    assert!(unit_environment_covers(&inherited, &inherited, &agree));
    // A profile override the unit pins with the same value.
    let pinned = vec![("OPENCODE_LOG_LEVEL".to_owned(), "debug".to_owned())];
    assert!(unit_environment_covers(&level, &[], &pinned));
}

#[tokio::test]
async fn acquire_revival_scopes_to_standalone_servers_and_matches_the_unit_environment() {
    let _revive_tests = REVIVE_TESTS.lock().await;
    let binary = std::path::Path::new("/fixture/opencode");
    let claim = AtomicBool::new(false);
    // 1. Desktop-daemon servers never revive: the desktop refresh migrates or removes the entry.
    let owner = CountingOwner::new(true);
    revive_opencode_login_with(true, Some(&owner), binary, &[], &claim, &|| true).await;
    assert_eq!(owner.revives.load(Ordering::SeqCst), 0);
    // 2. No owner (test/bench isolation, or a platform without one): idle.
    assert_eq!(
        revive_opencode_login_with(false, None::<&CountingOwner>, binary, &[], &claim, &|| true).await,
        LoginUnitRevival::Idle
    );
    // 3. A profile variable the unit does not pin blocks the revival.
    let owner = CountingOwner::new(true);
    let mut environment = crate::opencode::launch::daemon_environment_with_overrides(None).unwrap();
    environment.push(("OPENCODE_LOG_LEVEL".to_owned(), "debug".to_owned()));
    revive_opencode_login_with(false, Some(&owner), binary, &environment, &claim, &|| true).await;
    assert_eq!(owner.revives.load(Ordering::SeqCst), 0);
    // 4. A pinned PATH the acquisition would not set blocks the revival.
    let owner = CountingOwner::new(true);
    *owner.pinned.lock().unwrap() = Some(vec![("PATH".to_owned(), "/login/PATH".to_owned())]);
    revive_opencode_login_with(false, Some(&owner), binary, &[], &claim, &|| true).await;
    assert_eq!(owner.revives.load(Ordering::SeqCst), 0);
    // 5. The inherited environment with nothing pinned revives through the owner,
    //    handing it the binary the acquisition is about to run.
    let environment = crate::opencode::launch::daemon_environment_with_overrides(None).unwrap();
    let owner = CountingOwner::new(true);
    assert_eq!(
        revive_opencode_login_with(false, Some(&owner), binary, &environment, &claim, &|| true).await,
        LoginUnitRevival::Started
    );
    assert_eq!(owner.revived_binary.lock().unwrap().as_deref(), Some(binary));
    // 6. A unit whose environment lines this build does not write is never revived.
    let owner = CountingOwner::new(true);
    *owner.pinned.lock().unwrap() = None;
    revive_opencode_login_with(false, Some(&owner), binary, &[], &claim, &|| true).await;
    assert_eq!(owner.revives.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn acquire_revival_is_claimed_at_most_once_per_process() {
    let _revive_tests = REVIVE_TESTS.lock().await;
    let binary = std::path::Path::new("/fixture/opencode");
    let claim = AtomicBool::new(false);
    let environment = crate::opencode::launch::daemon_environment_with_overrides(None).unwrap();
    let owner = CountingOwner::new(true);
    assert_eq!(
        revive_opencode_login_with(false, Some(&owner), binary, &environment, &claim, &|| true).await,
        LoginUnitRevival::Started
    );
    assert_eq!(
        revive_opencode_login_with(false, Some(&owner), binary, &environment, &claim, &|| true).await,
        LoginUnitRevival::Idle
    );
    assert_eq!(owner.starts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn acquire_revival_is_abandoned_when_the_flight_is_no_longer_current() {
    let _revive_tests = REVIVE_TESTS.lock().await;
    let binary = std::path::Path::new("/fixture/opencode");
    let claim = AtomicBool::new(false);
    let environment = crate::opencode::launch::daemon_environment_with_overrides(None).unwrap();
    let owner = CountingOwner::new(true);
    assert_eq!(
        revive_opencode_login_with(false, Some(&owner), binary, &environment, &claim, &|| false).await,
        LoginUnitRevival::Idle
    );
    assert_eq!(owner.starts.load(Ordering::SeqCst), 0);
    assert!(!claim.load(Ordering::SeqCst));
}

#[tokio::test]
async fn acquire_revival_is_abandoned_when_superseded_before_the_start() {
    let _revive_tests = REVIVE_TESTS.lock().await;
    let binary = std::path::Path::new("/fixture/opencode");
    let claim = AtomicBool::new(false);
    let environment = crate::opencode::launch::daemon_environment_with_overrides(None).unwrap();
    let owner = CountingOwner::new(true);
    // Current at the first check, superseded by the time the owner would start the unit.
    let checks = std::sync::atomic::AtomicU32::new(0);
    let still_current = || checks.fetch_add(1, Ordering::SeqCst) == 0;
    assert_eq!(
        revive_opencode_login_with(false, Some(&owner), binary, &environment, &claim, &still_current).await,
        LoginUnitRevival::Idle
    );
    assert_eq!(owner.starts.load(Ordering::SeqCst), 0);
    assert!(!claim.load(Ordering::SeqCst));
}

#[tokio::test]
async fn acquire_revival_declines_while_the_login_start_lock_is_held() {
    let _revive_tests = REVIVE_TESTS.lock().await;
    let binary = std::path::Path::new("/fixture/opencode");
    let claim = AtomicBool::new(false);
    let environment = crate::opencode::launch::daemon_environment_with_overrides(None).unwrap();
    let owner = CountingOwner::new(true);
    // A toggle or refresh holding the login-start lock: the revival declines, it never waits.
    let _held = super::SERIAL.clone().lock_owned().await;
    assert_eq!(
        revive_opencode_login_with(false, Some(&owner), binary, &environment, &claim, &|| true).await,
        LoginUnitRevival::Idle
    );
    assert_eq!(owner.revives.load(Ordering::SeqCst), 0);
    assert!(!claim.load(Ordering::SeqCst));
}

#[tokio::test]
async fn boot_refresh_clears_the_owned_server_unit_and_never_revives_one() {
    // 1. Owned entry with our target: the failure memory is cleared before the rebuild,
    //    so a failed rebuild (guard acquisition fails) still clears it; nothing is started.
    let server = CountingOwner::new(true);
    let legacy = CountingOwner::new(true);
    refresh_desktop_daemon(
        &server,
        Some(&legacy),
        false,
        |_| true,
        || std::future::ready(Err(Failure::Failed)),
        |()| std::future::ready(Ok(server_launch_for("/staged/codenomad-rs"))),
        |(), _| std::future::ready(()),
    )
    .await;
    assert_eq!(server.resets.load(Ordering::SeqCst), 1);
    assert_eq!(server.installs.load(Ordering::SeqCst), 0);
    assert_eq!(server.revives.load(Ordering::SeqCst), 0);
    assert_eq!(legacy.revives.load(Ordering::SeqCst), 0);
    assert_eq!(legacy.removes.load(Ordering::SeqCst), 0);

    // 2. Successful rebuild: reset once, install once, the surviving legacy entry is
    //    removed after the rebuild (existing migration behavior) and never revived.
    let server = CountingOwner::new(true);
    let legacy = CountingOwner::new(true);
    refresh_desktop_daemon(
        &server,
        Some(&legacy),
        false,
        |_| true,
        || std::future::ready(Ok(())),
        |()| std::future::ready(Ok(server_launch_for("/staged/codenomad-rs"))),
        |(), _| std::future::ready(()),
    )
    .await;
    assert_eq!(server.resets.load(Ordering::SeqCst), 1);
    assert_eq!(server.installs.load(Ordering::SeqCst), 1);
    assert_eq!(legacy.revives.load(Ordering::SeqCst), 0);
    assert_eq!(legacy.removes.load(Ordering::SeqCst), 1);

    // 3. Owned entry whose target belongs to another installation: no reset at all.
    let server = CountingOwner::new(true);
    let legacy = CountingOwner::new(false);
    refresh_desktop_daemon(
        &server,
        Some(&legacy),
        false,
        |_| false,
        || std::future::ready(Ok(())),
        |()| std::future::ready(Ok(server_launch_for("/staged/codenomad-rs"))),
        |(), _| std::future::ready(()),
    )
    .await;
    assert_eq!(server.resets.load(Ordering::SeqCst), 0);
    assert_eq!(legacy.revives.load(Ordering::SeqCst), 0);

    // 4. Absent server entry with a surviving legacy entry (the migration path):
    //    the server is never reset, the legacy entry is migrated and removed, never revived.
    let server = CountingOwner::new(false);
    let legacy = CountingOwner::new(true);
    refresh_desktop_daemon(
        &server,
        Some(&legacy),
        false,
        |_| true,
        || std::future::ready(Ok(())),
        |()| std::future::ready(Ok(server_launch_for("/staged/codenomad-rs"))),
        |(), _| std::future::ready(()),
    )
    .await;
    assert_eq!(server.resets.load(Ordering::SeqCst), 0);
    assert_eq!(server.installs.load(Ordering::SeqCst), 1);
    assert_eq!(legacy.revives.load(Ordering::SeqCst), 0);
    assert_eq!(legacy.removes.load(Ordering::SeqCst), 1);
}

#[cfg(unix)]
#[test]
fn unit_exec_start_reads_one_line_and_rejects_a_second() {
    use super::platform::unit_exec_start;
    let ours = "ExecStart=\"/fixture/opencode\" serve\n";
    assert_eq!(unit_exec_start(ours).as_deref(), Some(std::path::Path::new("/fixture/opencode")));
    // systemd strips leading whitespace: an indented line is the same line to it.
    assert_eq!(unit_exec_start(&format!("  {ours}")).as_deref(), Some(std::path::Path::new("/fixture/opencode")));
    // A second `ExecStart=` line: systemd refuses to load such a unit — not the writer's form.
    assert_eq!(unit_exec_start(&format!("{ours}ExecStart=\"/other/opencode\"\n")), None);
    assert_eq!(unit_exec_start(&format!("{ours}  ExecStart=\"/other/opencode\"\n")), None);
}
