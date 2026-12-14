//! Native integration cases use the shared owned-process and daemon attestation fixture.
use std::{path::Path, process::Command};

fn run_fixture(script: &str) {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cli =
        std::env::var_os("CODENOMAD_NATIVE_CLI").expect("Set CODENOMAD_NATIVE_CLI to the private OpenCode executable");
    let mut bun = Command::new(if cfg!(windows) { "bun.cmd" } else { "bun" });
    bun.current_dir(workspace).arg(script).arg(cli).env("RUNE_SERVER_EXE", env!("CARGO_BIN_EXE_codenomad-rs"));
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut bun, 0x0800_0000);
    let status = bun.status().expect("Launch the native fixture with the checkout's Bun shim on PATH");
    assert!(status.success(), "{script} exited with {status}");
}

#[test]
#[ignore = "requires an isolated native OpenCode CLI; see dev-docs/NATIVE_FIXTURES.md"]
fn worktree_family_placement_and_rollback() {
    run_fixture("scripts/test-opencode-location-native.mjs");
}

#[test]
#[ignore = "requires an isolated native OpenCode CLI; see dev-docs/NATIVE_FIXTURES.md"]
fn event_relay_isolates_recipients() {
    run_fixture("scripts/test-native-event-relay.mjs");
}

#[test]
fn qualification_native_runtime() {
    use std::{env, fs};

    // Both runtime names lead back to libtest, never to a JS interpreter. The dummy CLI
    // argument doubles as the filter selecting this recorder in the grandchild.
    const RECORDER: &str = "qualification_native_runtime";
    let exe = env::current_exe().unwrap();
    if let Some(record) = env::var_os("CNRS_RUNTIME_RECORD") {
        let runtime = exe.file_stem().unwrap().to_str().unwrap();
        let script = env::args().nth(1).unwrap();
        assert_eq!(env::args().nth(2).as_deref(), Some(RECORDER));
        assert_eq!(env::var("RUNE_SERVER_EXE").unwrap(), env!("CARGO_BIN_EXE_codenomad-rs"));
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_eq!(env::current_dir().unwrap(), dunce::canonicalize(workspace).unwrap());
        fs::write(record, format!("{runtime} {script}")).unwrap();
        return;
    }

    let dir = env::temp_dir().join(format!("cnrs-runtime-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&dir).unwrap();
    let runtime = if cfg!(windows) { "bun-recorder" } else { "bun" };
    for name in ["node", runtime] {
        fs::copy(&exe, dir.join(format!("{name}{}", env::consts::EXE_SUFFIX))).unwrap();
    }
    #[cfg(windows)]
    fs::write(dir.join("bun.cmd"), "@echo off\r\n\"%~dp0bun-recorder.exe\" %*\r\n").unwrap();
    for (case, script) in [
        ("worktree_family_placement_and_rollback", "scripts/test-opencode-location-native.mjs"),
        ("event_relay_isolates_recipients", "scripts/test-native-event-relay.mjs"),
    ] {
        let mut child = Command::new(&exe);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut child, 0x0800_0000);
        let record = dir.join(case);
        let output = child
            .env_clear()
            .envs(
                env::vars_os()
                    .filter(|(k, _)| k.eq_ignore_ascii_case("SystemRoot") || k.eq_ignore_ascii_case("ComSpec")),
            )
            .env("PATH", &dir)
            .env("CODENOMAD_NATIVE_CLI", RECORDER)
            .env("CNRS_RUNTIME_RECORD", &record)
            .args(["--ignored", "--exact", case, "--nocapture"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{case}: {}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(fs::read_to_string(record).unwrap(), format!("{runtime} {script}"));
    }
    fs::remove_dir_all(dir).unwrap();
}
