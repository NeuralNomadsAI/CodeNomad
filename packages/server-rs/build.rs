fn main() {
    println!("cargo::rerun-if-env-changed=CNRS_BUILD_VERSION");
    println!("cargo::rerun-if-env-changed=TAURI_UPDATER_PUBKEY");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        build_login_launcher();
    }
}

fn build_login_launcher() {
    use std::{env, path::PathBuf, process::Command};

    let source = "src/opencode/login_launcher_windows.rs";
    println!("cargo::rerun-if-changed={source}");
    let output =
        PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory")).join("opencode-login-launcher.exe");
    let mut compiler = Command::new(env::var_os("RUSTC").expect("Cargo rustc"));
    compiler
        .args([source, "--edition=2024", "-C", "opt-level=s", "-C", "panic=abort", "-C", "target-feature=+crt-static"])
        .arg("--target")
        .arg(env::var_os("TARGET").expect("Cargo target"))
        .arg("-o")
        .arg(output);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut compiler, 0x0800_0000);
    assert!(compiler.status().expect("Launch rustc for the OpenCode login helper").success());
}
