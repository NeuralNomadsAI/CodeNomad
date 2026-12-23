#[cfg(not(mobile))]
use super::attach::{
    DesktopAcquisition, acquire_or_attach_desktop, attach_target_for_backend, attach_with_hold,
    connect_attach_target,
};
#[cfg(not(mobile))]
use super::owner::run_owner_loop;
use super::{
    HostCommand, LocalHost, Workers,
    plan::{BootInputs, BootPlan, Request, resolve_boot_plan},
};
use std::path::PathBuf;
#[cfg(not(mobile))]
use std::sync::Mutex;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

#[test]
fn explicit_mode_requires_complete_absolute_isolated_inputs() {
    assert!(Request::parse(None, None, None, None).is_none());
    assert!(
        Request::parse(Some("server".into()), None, None, None)
            .unwrap()
            .is_err()
    );
    for profile in ["default", "trial-../escape", "trial-/escape"] {
        assert!(
            Request::parse(
                Some("relative".into()),
                Some("relative".into()),
                Some(profile.into()),
                None
            )
            .unwrap()
            .is_err()
        );
    }
    let executable = std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let existing = env!("CARGO_MANIFEST_DIR").to_string();
    assert!(
        Request::parse(
            Some(executable),
            Some(existing),
            Some("trial-fixture".into()),
            None
        )
        .unwrap()
        .is_err(),
        "an existing directory must never become a trial root"
    );
}
#[test]
fn releasing_ui_ownership_signals_the_worker() {
    let (commands, owner) = mpsc::channel();
    let stopping = Arc::new(AtomicBool::new(false));
    drop(LocalHost {
        owned: true,
        stopping: stopping.clone(),
        commands: Some(commands),
        state_directory: None,
        #[cfg(not(mobile))]
        attach_scope: None,
        #[cfg(not(mobile))]
        attach_hold: None,
        #[cfg(not(mobile))]
        detached_data_dir: None,
    });
    assert!(stopping.load(Ordering::SeqCst));
    assert!(matches!(
        owner.try_recv(),
        Ok(HostCommand::Stop { force: false })
    ));
}

#[cfg(not(mobile))]
#[test]
fn attached_local_host_connects_valid_loopback_targets_and_rejects_foreign_urls() {
    let target = codenomad_host_process::AttachTarget {
        url: "http://127.0.0.1:45123/".into(),
        cookie_name: "codenomad_session_1".into(),
        session_id: "sess_abc1234567890".into(),
    };
    let backend = connect_attach_target(&target).expect("valid loopback attach connects");
    assert_eq!(backend.base, "http://127.0.0.1:45123/");
    assert_eq!(
        backend.session_cookie("codenomad_session_1").as_deref(),
        Some("sess_abc1234567890")
    );
    let round_trip =
        attach_target_for_backend(&backend, "codenomad_session_1").expect("round-trip target");
    assert_eq!(round_trip, target);

    let attached = LocalHost::attached(None);
    assert!(!attached.is_owned());
    assert!(attached.state_directory().is_none());

    for bad_url in [
        "https://127.0.0.1:45123/",
        "http://example.com:45123/",
        "http://127.0.0.1:45123/sub",
    ] {
        let bad = codenomad_host_process::AttachTarget {
            url: bad_url.into(),
            cookie_name: "c".into(),
            session_id: "s".into(),
        };
        assert!(connect_attach_target(&bad).is_err(), "{bad_url}");
    }
}

#[cfg(not(mobile))]
#[test]
fn concurrent_double_click_waits_through_none_and_wait_until_owner_publishes_or_exits() {
    use codenomad_host_process::{AttachProbe, AttachTarget};
    let target = AttachTarget {
        url: "http://127.0.0.1:46000/".into(),
        cookie_name: "codenomad_session_9".into(),
        session_id: "sess_race_ok".into(),
    };

    // Case 1: Owner holds DesktopLease before its coordinator binds (None -> None -> Wait -> Ready).
    let mut probe_step = 0usize;
    let expected = target.clone();
    let never = AtomicBool::new(false);
    let outcome = acquire_or_attach_desktop::<()>(
        std::time::Duration::from_secs(2),
        std::time::Duration::from_secs(1),
        std::time::Duration::from_millis(5),
        &never,
        || Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "busy")),
        || {
            probe_step += 1;
            match probe_step {
                1 | 2 => AttachProbe::None,
                3 => AttachProbe::Wait,
                _ => AttachProbe::Ready(expected.clone()),
            }
        },
    )
    .expect("must attach once owner publishes");
    assert!(matches!(outcome, DesktopAcquisition::Attached(t) if t == target));
    assert_eq!(probe_step, 4);

    // Case 2: Owner exits mid-boot while lease frees -> second process takes ownership cleanly.
    let mut launch_attempts = 0usize;
    let takeover = acquire_or_attach_desktop::<&'static str>(
        std::time::Duration::from_secs(2),
        std::time::Duration::from_secs(1),
        std::time::Duration::from_millis(5),
        &never,
        || {
            launch_attempts += 1;
            if launch_attempts < 3 {
                Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "busy"))
            } else {
                Ok("owner")
            }
        },
        || AttachProbe::None,
    )
    .expect("must acquire lease once departing owner releases it");
    assert!(matches!(takeover, DesktopAcquisition::Owned("owner")));
    assert_eq!(launch_attempts, 3);

    // Case 3: Active booting owner (`Wait`) keeps waiting beyond `idle_timeout` up to `wait_timeout`.
    let mut slow_step = 0usize;
    let expected = target.clone();
    let slow_attach = acquire_or_attach_desktop::<()>(
        std::time::Duration::from_secs(2),
        std::time::Duration::from_millis(15),
        std::time::Duration::from_millis(10),
        &never,
        || Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "busy")),
        || {
            slow_step += 1;
            if slow_step < 5 {
                AttachProbe::Wait
            } else {
                AttachProbe::Ready(expected.clone())
            }
        },
    )
    .expect("slow booting owner must stay within wait_timeout");
    assert!(matches!(slow_attach, DesktopAcquisition::Attached(t) if t == target));
    assert_eq!(slow_step, 5);

    // Case 4: Unresponsive foreign lock holder (`None` only) times out at `idle_timeout`.
    let idle_err = acquire_or_attach_desktop::<()>(
        std::time::Duration::from_secs(2),
        std::time::Duration::from_millis(20),
        std::time::Duration::from_millis(5),
        &never,
        || Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "busy")),
        || AttachProbe::None,
    )
    .err()
    .expect("continuous None must fail at idle_timeout");
    assert_eq!(idle_err.kind(), std::io::ErrorKind::WouldBlock);
}
#[test]
fn persistent_setting_requires_explicit_true_and_complete_inputs() {
    let executable = std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let root = env!("CARGO_MANIFEST_DIR").to_string();
    for value in ["1", "yes", ""] {
        assert!(
            Request::parse(
                Some(executable.clone()),
                Some(root.clone()),
                Some("trial-fixture".into()),
                Some(value.into())
            )
            .unwrap()
            .is_err()
        );
    }
    let request = Request::parse(
        Some(executable),
        Some(root),
        Some("trial-fixture".into()),
        Some("true".into()),
    )
    .unwrap()
    .unwrap();
    assert!(request.persistent);
    assert!(
        Request::parse(None, None, None, Some("true".into()))
            .unwrap()
            .is_err()
    );
}
#[test]
fn final_shutdown_waits_for_owned_worker_completion() {
    let stopping = Arc::new(AtomicBool::new(false));
    let force_stop = Arc::new(AtomicBool::new(false));
    let (commands, stop) = mpsc::channel();
    let (done, result) = mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        assert!(matches!(
            stop.recv(),
            Ok(HostCommand::Stop { force: false })
        ));
        done.send(()).unwrap();
    });
    Workers {
        owners: vec![(stopping, force_stop, commands, worker)],
        #[cfg(not(mobile))]
        attach_holds: Vec::new(),
    }
    .finish(false);
    assert_eq!(result.try_recv(), Ok(()));
}

#[cfg(not(mobile))]
#[test]
fn owner_keeps_server_alive_while_attached_windows_hold_lock_and_stops_when_last_closes() {
    let dir = std::env::temp_dir().join(format!(
        "rune-boot-m1-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let lock_path = dir.join("default.attach.lock");
    let hold_1 = crate::host::hold_attached(&lock_path).expect("first attached hold");
    let hold_2 = crate::host::hold_attached(&lock_path).expect("second attached hold");
    assert!(crate::host::has_attached_windows(&lock_path));

    let (commands, rx) = mpsc::channel();
    let (check_remaining, check_rx) = mpsc::channel();
    let (observed, observed_rx) = mpsc::sync_channel(1);
    let force_stop = Arc::new(AtomicBool::new(false));
    let worker_force = force_stop.clone();
    let worker_lock = lock_path.clone();
    let (exited_tx, exited_rx) = mpsc::sync_channel::<()>(1);
    let force_exited = exited_tx.clone();
    let deadline = std::time::Duration::from_secs(5);
    let worker = std::thread::spawn(move || {
        let mut unit = ();
        run_owner_loop(
            &mut unit,
            &rx,
            &worker_force,
            true,
            std::time::Duration::from_millis(10),
            || {
                let report = check_rx.try_recv().is_ok();
                let attached = crate::host::has_attached_windows(&worker_lock);
                if report {
                    let _ = observed.send(attached);
                }
                attached
            },
            || !crate::host::has_attached_windows(&worker_lock),
            |_| false,
            |_, _| {},
            |_, reply| {
                let _ = reply.send_blocking(crate::host::ManagedRenewal::Transient);
            },
        );
        let _ = exited_tx.send(());
    });

    let assert_renews = || {
        let (reply_tx, reply_rx) = codenomad_client::bounded(1);
        commands.send(HostCommand::Renew(reply_tx)).unwrap();
        assert!(matches!(
            crate::platform::block_on(async {
                tokio::time::timeout(deadline, reply_rx.recv()).await
            }),
            Ok(Ok(crate::host::ManagedRenewal::Transient))
        ));
    };

    // A renewal queued after Stop must be handled by the headless owner.
    commands.send(HostCommand::Stop { force: false }).unwrap();
    assert_renews();
    drop(hold_1);
    check_remaining.send(()).unwrap();
    assert_eq!(observed_rx.recv_timeout(deadline), Ok(true));
    assert_renews();

    // Closing the last attached window lets the owner stop cleanly with no orphan server.
    drop(hold_2);
    exited_rx
        .recv_timeout(deadline)
        .expect("owner must stop once the last attached window closes");
    worker.join().unwrap();
    // The owner's exclusive probe would itself look like an attached window to another probe.
    assert!(!crate::host::has_attached_windows(&lock_path));

    // Forced stop (update/relaunch) stops immediately even while an attached window holds a lock.
    let hold_3 = crate::host::hold_attached(&lock_path).expect("forced stop hold");
    let (force_cmd, force_rx) = mpsc::channel();
    let force_flag = Arc::new(AtomicBool::new(false));
    let force_lock = lock_path.clone();
    let force_worker = std::thread::spawn(move || {
        let mut unit = ();
        run_owner_loop(
            &mut unit,
            &force_rx,
            &force_flag,
            true,
            std::time::Duration::from_millis(10),
            || crate::host::has_attached_windows(&force_lock),
            || !crate::host::has_attached_windows(&force_lock),
            |_| false,
            |_, _| {},
            |_, _| {},
        );
        let _ = force_exited.send(());
    });
    force_cmd.send(HostCommand::Stop { force: true }).unwrap();
    exited_rx
        .recv_timeout(deadline)
        .expect("forced stop must not wait for the attached window");
    force_worker.join().unwrap();

    drop(hold_3);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(mobile))]
#[test]
fn attach_with_hold_falls_back_and_releases_hold_when_owner_vanishes() {
    let dir = std::env::temp_dir().join(format!(
        "rune-boot-m1-race-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let lock_path = dir.join("default.attach.lock");
    let target = codenomad_host_process::AttachTarget {
        url: "http://127.0.0.1:46010/".into(),
        cookie_name: "codenomad_session_9".into(),
        session_id: "sess_race".into(),
    };

    // If the owner disappeared before we acquired the hold, fall back and release the hold.
    let result = attach_with_hold(Some(&lock_path), Some("scope-race"), target.clone(), |_| {
        codenomad_host_process::AttachProbe::None
    })
    .unwrap();
    assert!(result.is_none());
    assert!(!crate::host::has_attached_windows(&lock_path));

    // When the owner is still ready, the returned LocalHost holds the lock until dropped.
    let attached = attach_with_hold(Some(&lock_path), Some("scope-race"), target.clone(), |_| {
        codenomad_host_process::AttachProbe::Ready(target.clone())
    })
    .unwrap()
    .expect("must attach when owner stays ready");
    assert!(crate::host::has_attached_windows(&lock_path));
    drop(attached);
    assert!(!crate::host::has_attached_windows(&lock_path));

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(mobile))]
#[test]
fn acquire_or_attach_desktop_aborts_promptly_when_stopping_is_signalled() {
    let stopping = Arc::new(AtomicBool::new(false));
    let signal = stopping.clone();
    let killer = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(30));
        signal.store(true, Ordering::SeqCst);
    });
    let started = std::time::Instant::now();
    let err = acquire_or_attach_desktop::<()>(
        std::time::Duration::from_secs(60),
        std::time::Duration::from_secs(10),
        std::time::Duration::from_millis(10),
        &stopping,
        || Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "busy")),
        || codenomad_host_process::AttachProbe::Wait,
    )
    .err()
    .expect("stopping must interrupt wait loop");
    assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "startup wait took {:?}",
        started.elapsed()
    );
    killer.join().unwrap();
}

#[test]
fn autonomous_launch_discovers_sibling_and_respects_all_opt_out_guards() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/host-tests")
        .join(format!(
            "boot-sibling-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    std::fs::create_dir_all(&dir).unwrap();
    let fake_exe = dir.join(if cfg!(windows) {
        "codenomad-rune.exe"
    } else {
        "codenomad-rune"
    });
    std::fs::write(&fake_exe, b"rune").unwrap();

    fn make_inputs<'a>(fake_exe: &std::path::Path, args: &'a [String]) -> BootInputs<'a> {
        BootInputs {
            backend: None,
            server_bin: None,
            host_root: None,
            profile: None,
            persistent: None,
            no_autolaunch: None,
            headless: false,
            args,
            current_exe: Some(fake_exe.to_path_buf()),
        }
    }

    // 1. Absent sibling server -> None (manual Connect screen).
    assert!(resolve_boot_plan(make_inputs(&fake_exe, &[])).is_none());

    // 2. Directory named like the server binary -> ignored.
    let sibling = dir.join(if cfg!(windows) {
        "codenomad-rs.exe"
    } else {
        "codenomad-rs"
    });
    std::fs::create_dir(&sibling).unwrap();
    assert!(resolve_boot_plan(make_inputs(&fake_exe, &[])).is_none());
    std::fs::remove_dir(&sibling).unwrap();

    // 3. Symlink pointing outside exe dir -> ignored on Unix.
    #[cfg(unix)]
    {
        let outside = dir.join("outside.bin");
        std::fs::write(&outside, b"outside").unwrap();
        std::os::unix::fs::symlink(&outside, &sibling).unwrap();
        assert!(resolve_boot_plan(make_inputs(&fake_exe, &[])).is_none());
        std::fs::remove_file(&sibling).unwrap();
        std::fs::remove_file(&outside).unwrap();
    }

    // 4. Plain regular sibling file -> BootPlan::Desktop with exact path.
    std::fs::write(&sibling, b"server").unwrap();
    match resolve_boot_plan(make_inputs(&fake_exe, &[])) {
        Some(Ok(BootPlan::Desktop { executable })) => assert_eq!(executable, sibling),
        other => panic!("expected BootPlan::Desktop, got {}", other.is_some()),
    }

    // 5. Explicit RUNE_BACKEND suppresses autonomous launch.
    let mut with_backend = make_inputs(&fake_exe, &[]);
    with_backend.backend = Some("http://127.0.0.1:9899/".into());
    assert!(resolve_boot_plan(with_backend).is_none());

    // 6. Explicit RUNE_NO_AUTOLAUNCH opt-out suppresses autonomous launch.
    for val in ["1", "true", "YES"] {
        let mut opt_out = make_inputs(&fake_exe, &[]);
        opt_out.no_autolaunch = Some(val.into());
        assert!(resolve_boot_plan(opt_out).is_none(), "{val}");
    }

    // 7. Headless and qualification/offscreen CLI flags suppress autonomous launch.
    let mut headless = make_inputs(&fake_exe, &[]);
    headless.headless = true;
    assert!(resolve_boot_plan(headless).is_none());
    for flag in [
        "--snap",
        "--snap=out.png",
        "--tree",
        "--tree=out.json",
        "--scene",
        "--scene=synthetic",
        "--test-support-info",
        "--gallery-shell",
        "--probe-window-restore",
    ] {
        let args = vec![flag.to_owned()];
        assert!(
            resolve_boot_plan(make_inputs(&fake_exe, &args)).is_none(),
            "{flag}"
        );
    }

    // 8. Explicit trial inputs still route to BootPlan::Isolated, never Desktop.
    let trial_root = dir.join("fresh-trial-root");
    let isolated = resolve_boot_plan(BootInputs {
        backend: None,
        server_bin: Some(sibling.to_string_lossy().into_owned()),
        host_root: Some(trial_root.to_string_lossy().into_owned()),
        profile: Some("trial-keep-contract".into()),
        persistent: None,
        no_autolaunch: None,
        headless: false,
        args: &[],
        current_exe: Some(fake_exe),
    });
    assert!(matches!(isolated, Some(Ok(BootPlan::Isolated(_)))));

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(mobile))]
#[test]
fn owner_loop_forwards_close_reason_before_stop_and_while_kept_alive() {
    let (commands, rx) = mpsc::channel();
    let force_stop = Arc::new(AtomicBool::new(false));
    let attached = Arc::new(AtomicBool::new(true));
    let attached_check = attached.clone();
    let attached_retire = attached.clone();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_worker = seen.clone();
    let (forwarded_tx, forwarded_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut unit = ();
        run_owner_loop(
            &mut unit,
            &rx,
            &force_stop,
            true,
            std::time::Duration::from_millis(10),
            || attached_check.load(Ordering::SeqCst),
            || !attached_retire.load(Ordering::SeqCst),
            |_| false,
            |_, detail| {
                seen_worker.lock().unwrap().push(detail.clone());
                let _ = forwarded_tx.send(detail);
            },
            |_, _| {},
        );
    });

    let deadline = std::time::Duration::from_secs(5);
    commands
        .send(HostCommand::CloseReason(
            "cause=close_requested focused=true".into(),
        ))
        .unwrap();
    assert_eq!(
        forwarded_rx.recv_timeout(deadline).unwrap(),
        "cause=close_requested focused=true"
    );

    commands.send(HostCommand::Stop { force: false }).unwrap();
    commands
        .send(HostCommand::CloseReason("cause=profile_quit".into()))
        .unwrap();
    assert_eq!(
        forwarded_rx.recv_timeout(deadline).unwrap(),
        "cause=profile_quit"
    );

    attached.store(false, Ordering::SeqCst);
    worker.join().unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            "cause=close_requested focused=true".to_owned(),
            "cause=profile_quit".to_owned(),
        ]
    );
}
