fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=CODENOMAD_RUNE_VERSION");
    println!("cargo::rerun-if-env-changed=CODENOMAD_UPDATER_PUBKEY");
    println!("cargo::rerun-if-env-changed=TAURI_UPDATER_PUBKEY");
    // `mobile`: Android and iOS, which share the touch shell and reach a remote server only.
    println!("cargo::rustc-check-cfg=cfg(mobile)");
    if matches!(
        std::env::var("CARGO_CFG_TARGET_OS").as_deref(),
        Ok("android" | "ios")
    ) {
        println!("cargo::rustc-cfg=mobile");
    }
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH");
    if arch.as_deref() == Ok("wasm32") {
        println!("cargo::rustc-link-arg=-zstack-size=2097152");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let plist = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("MicrophoneUsage.plist");
        println!("cargo::rerun-if-changed={}", plist.display());
        println!("cargo::rustc-link-arg-bin=codenomad-rune=-Wl,-sectcreate,__TEXT,__info_plist");
        println!("cargo::rustc-link-arg-bin=codenomad-rune=-Xlinker");
        println!(
            "cargo::rustc-link-arg-bin=codenomad-rune={}",
            plist.display()
        );
    }
    // A shipped Windows build is a window program (PE subsystem 2): started from its shortcut,
    // Windows opens no console for it. `test-support` builds stay console programs for probes
    // and captures that print. Configured via linker flags here to satisfy `rune-style-policy`
    // (which forbids `#![cfg_attr(...)]` in `packages/rune-app/src`).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let production = std::env::var_os("CARGO_FEATURE_TEST_SUPPORT").is_none();
        // The app and its native probes build the same Rune tree on the main thread.
        match std::env::var("CARGO_CFG_TARGET_ENV").as_deref() {
            Ok("msvc") => {
                println!("cargo::rustc-link-arg-bin=codenomad-rune=/STACK:8388608");
                println!("cargo::rustc-link-arg-examples=/STACK:8388608");
                if production {
                    println!("cargo::rustc-link-arg-bin=codenomad-rune=/SUBSYSTEM:WINDOWS");
                    println!("cargo::rustc-link-arg-bin=codenomad-rune=/ENTRY:mainCRTStartup");
                }
            }
            Ok("gnu") => {
                println!("cargo::rustc-link-arg-bin=codenomad-rune=-Wl,--stack,8388608");
                println!("cargo::rustc-link-arg-examples=-Wl,--stack,8388608");
                if production {
                    println!("cargo::rustc-link-arg-bin=codenomad-rune=-Wl,--subsystem,windows");
                }
            }
            _ => {}
        }
    }
    // The executable's icon (Explorer, the Start menu shortcut, Apps & features, and each window
    // through `rune::set_app_icon_resource(1)`) and its version, which Tauri's bundle used to embed.
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo::rerun-if-env-changed=CODENOMAD_RUNE_VERSION");
        let icon = "../../images/CodeNomad-Icon.ico";
        println!("cargo::rerun-if-changed={icon}");
        let version = std::env::var("CODENOMAD_RUNE_VERSION")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").into());
        let mut resources = winresource::WindowsResource::new();
        resources
            .set_icon(icon)
            .set("FileDescription", "CodeNomad Rune")
            .set("ProductName", "CodeNomad Rune")
            .set("CompanyName", "neuralnomads")
            .set("FileVersion", &version)
            .set("ProductVersion", &version);
        resources.compile().expect("Windows resources");
    }
}
