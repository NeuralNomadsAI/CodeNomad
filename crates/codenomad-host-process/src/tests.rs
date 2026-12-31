use super::*;
use std::{
    fs,
    path::PathBuf,
    process::Stdio,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

// The ordinary test is inert. Only the process explicitly spawned below enters
// this fixture; its sole descendant inherits this spawn's OS containment.
#[test]
fn fixture_child() {
    let Some(root) = std::env::var_os("CODENOMAD_OWNED_PROCESS_TEST_ROOT") else {
        return;
    };
    assert!(
        std::env::var("CODENOMAD_PROFILE")
            .unwrap()
            .starts_with("trial-")
    );
    let root = PathBuf::from(root);
    if std::env::var_os("CODENOMAD_OWNED_PROCESS_GRANDCHILD").is_none() {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "tests::fixture_child", "--nocapture"])
            .env("CODENOMAD_OWNED_PROCESS_GRANDCHILD", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let mut child = command.spawn().unwrap();
        fs::write(root.join("child-ready"), b"owned").unwrap();
        // Reap on POSIX if the test independently asks the descendant to stop.
        let _ = child.wait();
    } else {
        fs::write(root.join("grandchild-ready"), b"owned").unwrap();
        fs::write(
            root.join(format!("grandchild-ready-{}", std::process::id())),
            b"owned",
        )
        .unwrap();
        loop {
            thread::sleep(Duration::from_secs(1));
        }
    }
}

#[test]
fn termination_confines_and_stops_owned_descendants() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/host-process-tests")
        .join(format!("trial-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "tests::fixture_child", "--nocapture"])
        .env("CODENOMAD_PROFILE", "trial-host-process")
        .env("CODENOMAD_OWNED_PROCESS_TEST_ROOT", &root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = OwnedProcess::spawn(&mut command).unwrap();
    let bystander_root = root.join("bystander");
    fs::create_dir(&bystander_root).unwrap();
    let mut other_command = Command::new(std::env::current_exe().unwrap());
    other_command
        .args(["--exact", "tests::fixture_child", "--nocapture"])
        .env("CODENOMAD_PROFILE", "trial-host-process-bystander")
        .env("CODENOMAD_OWNED_PROCESS_TEST_ROOT", &bystander_root)
        .env("CODENOMAD_OWNED_PROCESS_GRANDCHILD", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut bystander = OwnedProcess::spawn(&mut other_command).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !root.join("grandchild-ready").exists() {
        assert!(Instant::now() < deadline, "Owned grandchild became ready");
        assert!(child.try_wait().unwrap().is_none());
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!child.family_is_empty().unwrap());
    child.terminate().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let exited = child.try_wait().unwrap().is_some();
        if exited && child.family_is_empty().unwrap() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Owned family stopped and was reaped"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        bystander.try_wait().unwrap().is_none(),
        "Separate owned family remains alive"
    );
    bystander.terminate().unwrap();
}

#[test]
fn reusing_command_isolates_separate_owned_families() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/host-process-tests")
        .join(format!("trial-reuse-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let mut shared = Command::new(std::env::current_exe().unwrap());
    shared
        .args(["--exact", "tests::fixture_child", "--nocapture"])
        .env("CODENOMAD_PROFILE", "trial-host-process-reuse")
        .env("CODENOMAD_OWNED_PROCESS_TEST_ROOT", &root)
        .env("CODENOMAD_OWNED_PROCESS_GRANDCHILD", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut first = OwnedProcess::spawn(&mut shared).unwrap();
    let mut second = OwnedProcess::spawn(&mut shared).unwrap();
    assert!(
        !shared.get_envs().any(
            |(k, v)| k.to_string_lossy().starts_with("CODENOMAD_FIXTURE_TREE_") && v.is_some()
        ),
        "Reused Command must not retain per-spawn tree markers"
    );
    let first_ready = root.join(format!("grandchild-ready-{}", first.id()));
    let second_ready = root.join(format!("grandchild-ready-{}", second.id()));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !first_ready.exists() || !second_ready.exists() {
        assert!(
            Instant::now() < deadline,
            "Both reused-command children became ready"
        );
        thread::sleep(Duration::from_millis(10));
    }
    first.terminate().unwrap();
    let stop_deadline = Instant::now() + Duration::from_secs(5);
    while first.try_wait().unwrap().is_none() || !first.family_is_empty().unwrap() {
        assert!(
            Instant::now() < stop_deadline,
            "First family stopped cleanly"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        second.try_wait().unwrap().is_none(),
        "Terminating first family from reused Command must not stop second family"
    );
    second.terminate().unwrap();
}

#[test]
fn detached_fixture_child() {
    let Some(root) = std::env::var_os("CODENOMAD_DETACHED_TEST_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let markers: Vec<String> = std::env::vars_os()
        .filter_map(|(k, v)| {
            let key = k.to_string_lossy().into_owned();
            is_family_marker_env(&key).then(|| format!("{key}={}", v.to_string_lossy()))
        })
        .collect();
    // The parent treats the final name as the signal that the report is complete.
    let publish = |name: &str, text: String| {
        let path = root.join(name);
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, text).unwrap();
        fs::rename(tmp, path).unwrap();
    };
    if std::env::var_os("CODENOMAD_DETACHED_HELPER").is_none() {
        // Server child inside OwnedProcess reports every CODENOMAD_FIXTURE_TREE_* marker it received.
        publish("server-markers", markers.join("\n"));
        loop {
            thread::sleep(Duration::from_secs(1));
        }
    } else {
        let marker_report = if markers.is_empty() {
            "clean".to_owned()
        } else {
            markers.join(",")
        };
        publish("detached-env", marker_report);
        let stop_file = root.join("stop-detached");
        let deadline = Instant::now() + Duration::from_secs(20);
        while !stop_file.exists() && Instant::now() < deadline {
            fs::write(root.join("detached-heartbeat"), b"alive").unwrap();
            thread::sleep(Duration::from_millis(25));
        }
        fs::write(root.join("detached-exited"), b"done").unwrap();
    }
}

#[test]
fn spawn_detached_strips_family_markers_and_survives_owned_termination() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/host-process-tests")
        .join(format!("trial-detached-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&root).unwrap();

    let mut server_cmd = Command::new(std::env::current_exe().unwrap());
    server_cmd
        .args(["--exact", "tests::detached_fixture_child", "--nocapture"])
        .env("CODENOMAD_PROFILE", "trial-host-process-detached")
        .env("CODENOMAD_DETACHED_TEST_ROOT", &root)
        .env("CODENOMAD_FIXTURE_TREE_INHERITED_7", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut owned = OwnedProcess::spawn(&mut server_cmd).unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    while !root.join("server-markers").exists() {
        assert!(Instant::now() < deadline, "Owned server child started");
        thread::sleep(Duration::from_millis(10));
    }
    let server_markers = fs::read_to_string(root.join("server-markers")).unwrap();

    // Host spawns the detached helper forwarding the server's markers (mirroring service_start).
    let mut helper_cmd = Command::new(std::env::current_exe().unwrap());
    helper_cmd
        .args(["--exact", "tests::detached_fixture_child", "--nocapture"])
        .env("CODENOMAD_DETACHED_TEST_ROOT", &root)
        .env("CODENOMAD_DETACHED_HELPER", "1")
        .env("CODENOMAD_FIXTURE_TREE_EXPLICIT_99", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for line in server_markers.lines() {
        if let Some((k, v)) = line.split_once('=') {
            helper_cmd.env(k, v);
        }
    }
    let mut detached = spawn_detached(&mut helper_cmd).unwrap();

    let helper_deadline = Instant::now() + Duration::from_secs(10);
    while !root.join("detached-env").exists() {
        assert!(Instant::now() < helper_deadline, "Detached helper started");
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        fs::read_to_string(root.join("detached-env")).unwrap(),
        "clean",
        "spawn_detached must strip all CODENOMAD_FIXTURE_TREE_* markers"
    );

    owned.terminate().unwrap();
    let stop_deadline = Instant::now() + Duration::from_secs(5);
    while owned.try_wait().unwrap().is_none() || !owned.family_is_empty().unwrap() {
        assert!(
            Instant::now() < stop_deadline,
            "Owned family must empty without counting detached helper"
        );
        thread::sleep(Duration::from_millis(10));
    }

    // Remove previous heartbeat and verify the detached helper is still alive and writing.
    let heartbeat = root.join("detached-heartbeat");
    let _ = fs::remove_file(&heartbeat);
    let alive_deadline = Instant::now() + Duration::from_secs(2);
    while !heartbeat.exists() {
        assert!(
            Instant::now() < alive_deadline,
            "Detached helper must survive OwnedProcess termination"
        );
        thread::sleep(Duration::from_millis(15));
    }

    // Signal the detached helper to exit cleanly and reap it so no test process lingers.
    fs::write(root.join("stop-detached"), b"stop").unwrap();
    let exit_deadline = Instant::now() + Duration::from_secs(5);
    while detached.try_wait().unwrap().is_none() && Instant::now() < exit_deadline {
        thread::sleep(Duration::from_millis(15));
    }
    let _ = detached.kill();
    let _ = detached.wait();
    let _ = fs::remove_dir_all(&root);
}
