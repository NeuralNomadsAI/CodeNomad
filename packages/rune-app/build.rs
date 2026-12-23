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
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios") {
        println!("cargo::rerun-if-env-changed=IPHONEOS_DEPLOYMENT_TARGET");
        let out_dir = std::path::PathBuf::from(
            std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR for build scripts"),
        );
        let target = std::env::var("TARGET").unwrap_or_default();
        let abi = std::env::var("CARGO_CFG_TARGET_ABI").unwrap_or_default();
        let is_sim = abi == "sim" || target.ends_with("-sim") || target.starts_with("x86_64-");
        let sdk = if is_sim {
            "iphonesimulator"
        } else {
            "iphoneos"
        };
        let min_flag = if is_sim {
            "-mios-simulator-version-min"
        } else {
            "-miphoneos-version-min"
        };
        let min_ver = std::env::var("IPHONEOS_DEPLOYMENT_TARGET")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "16.0".to_owned());
        let clang_arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
            Ok("aarch64") => "arm64",
            Ok("x86_64") => "x86_64",
            other => panic!("unsupported iOS target architecture: {other:?}"),
        };
        let sdk_out = std::process::Command::new("xcrun")
            .args(["--sdk", sdk, "--show-sdk-path"])
            .output()
            .expect("failed to query iOS SDK path via xcrun");
        assert!(
            sdk_out.status.success(),
            "xcrun --sdk {sdk} --show-sdk-path failed: {}",
            String::from_utf8_lossy(&sdk_out.stderr)
        );
        let sdk_path = String::from_utf8(sdk_out.stdout)
            .expect("non-UTF-8 iOS SDK path")
            .trim()
            .to_owned();
        let lib = out_dir.join("libcodenomad_ios.a");
        let mut objects = Vec::new();
        for name in ["QrScanner", "VoiceSession"] {
            let src =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("ios/{name}.m"));
            println!("cargo::rerun-if-changed={}", src.display());
            let obj = out_dir.join(format!("{name}.o"));
            let status = std::process::Command::new("xcrun")
                .args([
                    "--sdk",
                    sdk,
                    "clang",
                    "-isysroot",
                    &sdk_path,
                    "-c",
                    "-fobjc-arc",
                    "-arch",
                    clang_arch,
                    &format!("{min_flag}={min_ver}"),
                    "-O2",
                    "-Wall",
                    "-Wextra",
                ])
                .arg(&src)
                .arg("-o")
                .arg(&obj)
                .status()
                .expect("failed to invoke xcrun clang for the iOS sources");
            assert!(
                status.success(),
                "xcrun clang failed compiling ios/{name}.m"
            );
            objects.push(obj);
        }
        let ar_status = std::process::Command::new("xcrun")
            .args(["ar", "rcs"])
            .arg(&lib)
            .args(&objects)
            .status()
            .expect("failed to invoke xcrun ar for libcodenomad_ios.a");
        assert!(
            ar_status.success(),
            "xcrun ar failed archiving libcodenomad_ios.a"
        );
        println!("cargo::rustc-link-search=native={}", out_dir.display());
        println!("cargo::rustc-link-lib=static=codenomad_ios");
        println!("cargo::rustc-link-lib=dylib=objc");
        for framework in ["AVFoundation", "UIKit", "Foundation", "QuartzCore"] {
            println!("cargo::rustc-link-lib=framework={framework}");
        }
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
            .set("FileDescription", "CodeNomad")
            .set("ProductName", "CodeNomad")
            .set("CompanyName", "neuralnomads")
            .set("FileVersion", &version)
            .set("ProductVersion", &version);
        resources.compile().expect("Windows resources");
    }
}
