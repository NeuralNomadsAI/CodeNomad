fn main() {
    println!("cargo::rerun-if-env-changed=CNRS_BUILD_VERSION");
    println!("cargo::rerun-if-env-changed=TAURI_UPDATER_PUBKEY");
}
