//! Native integration cases use the shared owned-process and daemon attestation fixture.
use std::{path::Path, process::Command};

fn run_fixture(script: &str) {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cli =
        std::env::var_os("CODENOMAD_NATIVE_CLI").expect("Set CODENOMAD_NATIVE_CLI to the private OpenCode executable");
    let mut node = Command::new("node");
    node.current_dir(workspace).arg(script).arg(cli).env("RUNE_SERVER_EXE", env!("CARGO_BIN_EXE_codenomad-rs"));
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut node, 0x0800_0000);
    let status = node.status().expect("Launch the native OpenCode fixture");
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
