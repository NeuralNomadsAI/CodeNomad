use super::owner::run_owner_loop;
use super::{
    HostCommand, LocalHost, Workers,
    plan::{BootInputs, BootPlan, Request, resolve_boot_plan},
};
use std::path::PathBuf;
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
        stopping: stopping.clone(),
        commands: Some(commands),
        state_directory: None,
        #[cfg(not(mobile))]
        signals: Default::default(),
        reattach: None,
    });
    assert!(stopping.load(Ordering::SeqCst));
    assert!(matches!(owner.try_recv(), Ok(HostCommand::Stop)));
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
    let (commands, stop) = mpsc::channel();
    let (done, result) = mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        assert!(matches!(stop.recv(), Ok(HostCommand::Stop)));
        done.send(()).unwrap();
    });
    Workers {
        owners: vec![(stopping, commands, worker)],
    }
    .finish();
    assert_eq!(result.try_recv(), Ok(()));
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

#[test]
fn owner_loop_forwards_close_reason_until_stop() {
    let (commands, rx) = mpsc::channel();
    for command in [
        HostCommand::CloseReason("cause=close_requested".into()),
        HostCommand::Stop,
        HostCommand::CloseReason("cause=profile_quit".into()),
    ] {
        commands.send(command).unwrap();
    }
    let mut seen = Vec::new();
    run_owner_loop(&mut seen, &rx, |seen, detail| seen.push(detail), |_, _| {});
    assert_eq!(seen, ["cause=close_requested"]);
}
