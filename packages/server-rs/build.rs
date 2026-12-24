fn main() {
    println!("cargo::rerun-if-env-changed=CNRS_BUILD_VERSION");
    println!("cargo::rerun-if-env-changed=TAURI_UPDATER_PUBKEY");
    pairing_page();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        build_login_launcher();
        // The runtime works on the main thread, where a debug build needs more than the 1 MiB of Windows.
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo::rustc-link-arg-bins=/STACK:8388608");
        }
    }
}

fn pairing_page() {
    use serde_json::{Map, Value};
    use std::{fs, path::Path};

    fn read(path: impl AsRef<Path>) -> String {
        let path = path.as_ref();
        println!("cargo::rerun-if-changed={}", path.display());
        fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
    }

    let catalogue = Path::new("../../crates/rune-theme-codenomad/assets");
    let index: Value = serde_json::from_str(&read(catalogue.join("catalogues.json"))).unwrap();
    let scripts = Path::new("../../scripts/rune");
    let keys: Map<String, Value> = serde_json::from_str(&read(scripts.join("web-pair-keys.json"))).unwrap();
    let mut messages = Map::new();
    for locale in index["locales"].as_array().unwrap().iter().map(|locale| locale.as_str().unwrap()) {
        let strings: Value = serde_json::from_str(&read(catalogue.join(format!("catalogues/{locale}.json")))).unwrap();
        let mut localized = Map::new();
        localized.insert("direction".into(), index["directions"][locale].clone());
        for (name, key) in &keys {
            let key = key.as_str().unwrap();
            let value = strings[key].as_str().unwrap_or_else(|| panic!("Missing {locale} message {key}"));
            localized.insert(name.clone(), Value::String(value.to_owned()));
        }
        messages.insert(locale.to_owned(), Value::Object(localized));
    }
    let script = read(scripts.join("web-pair.mjs"))
        .replace("__RUNE_WEB_PAIR_MESSAGES__", &Value::Object(messages).to_string().replace('<', "\\u003c"));
    let html = read("src/auth/pages/remote-pair.html").replace("<!--PAIR_SCRIPT-->", &script);
    fs::write(Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("remote-pair.html"), html).unwrap();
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
