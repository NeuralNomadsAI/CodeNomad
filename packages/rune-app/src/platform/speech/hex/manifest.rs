//! Hex v3.4.0 artifact manifest and shared desktop cache discovery,
//! matching `packages/desktop-speech/hex-manifest.mjs` and `hex-cache.mjs`.
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use codenomad_host_process::file_stamp::{FileStamp, check_plain_directory, file_stamp};
use serde_json::{Value, json};

pub const HEX_VERSION: &str = "3.4.0";
pub const MODEL_ID: &str = "parakeet_v3";
#[cfg(target_os = "macos")]
const MAC_CODESIGN_REQUIREMENT: &str = concat!(
    "anchor apple generic and identifier \"anomaly.hex\" ",
    "and certificate 1[field.1.2.840.113635.100.6.2.6] exists ",
    "and certificate leaf[field.1.2.840.113635.100.6.1.13] exists ",
    "and certificate leaf[subject.OU] = \"5NZ4Q7NXJ4\""
);

#[derive(Clone, Copy, Debug)]
pub struct ArtifactSpec {
    pub filename: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    pub url: &'static str,
}

pub const PARAKEET_MODEL: ArtifactSpec = ArtifactSpec {
    filename: "parakeet-tdt-0.6b-v3-Q8_0.gguf",
    bytes: 739_508_576,
    sha256: "5859f77944efcd8eafa23a6350731960b2b55b2203df51f319665c807d802cc7",
    url: "https://huggingface.co/handy-computer/parakeet-tdt-0.6b-v3-gguf/resolve/85ac09ea12fc4b1112fa76810059364bc6adc9de/parakeet-tdt-0.6b-v3-Q8_0.gguf",
};

pub const SILERO_VAD: ArtifactSpec = ArtifactSpec {
    filename: "silero-vad-v6.2-F32.gguf",
    bytes: 1_241_056,
    sha256: "0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6",
    url: "https://huggingface.co/handy-computer/silero-vad-v6.2-gguf/resolve/a9b2d61c20ae4ddf3644edb34969e8185a485448/silero-vad-v6.2-F32.gguf",
};

fn host_os_supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("/usr/bin/uname")
                .arg("-r")
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .trim()
                        .split('.')
                        .next()
                        .and_then(|m| m.parse::<u32>().ok())
                })
                .is_some_and(|major| major >= 24)
        }
        #[cfg(target_os = "linux")]
        {
            std::process::Command::new("/usr/bin/ldd")
                .arg("--version")
                .output()
                .ok()
                .and_then(|o| {
                    let text = String::from_utf8_lossy(&o.stdout);
                    let first = text.lines().next()?;
                    let ver = first.split_whitespace().last()?;
                    let (maj, min) = ver.split_once('.')?;
                    Some((maj.parse::<u32>().ok()?, min.parse::<u32>().ok()?))
                })
                .is_some_and(|(major, minor)| major > 2 || (major == 2 && minor >= 36))
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            true
        }
    })
}

pub fn current_platform_tag() -> Option<(&'static str, &'static str, ArtifactSpec)> {
    if !host_os_supported() {
        return None;
    }
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some((
            "win32",
            "x64",
            ArtifactSpec {
                filename: "hex.exe",
                bytes: 87_241_648,
                sha256: "90bf9543dee8c3c799de95cbb4ccd1c05bcb29863c7212c1bd641979e287af9e",
                url: "https://anoma.ly/release/hex/files/90bf9543dee8c3c799de95cbb4ccd1c05bcb29863c7212c1bd641979e287af9e/hex.exe",
            },
        )),
        ("windows", "aarch64") => Some((
            "win32",
            "arm64",
            ArtifactSpec {
                filename: "hex.exe",
                bytes: 67_292_592,
                sha256: "9f31a38ced09e23d87d5a2e4977db3024de988275593f750f26ba6d8882b7a24",
                url: "https://anoma.ly/release/hex/files/9f31a38ced09e23d87d5a2e4977db3024de988275593f750f26ba6d8882b7a24/hex.exe",
            },
        )),
        ("macos", "aarch64") => Some((
            "darwin",
            "arm64",
            ArtifactSpec {
                filename: "Hex.zip",
                bytes: 35_098_476,
                sha256: "1ab0242dc3bb011c88568903cbf1e9d30310867a46f5168309853d6f8b4ca650",
                url: "https://anoma.ly/release/hex/files/1ab0242dc3bb011c88568903cbf1e9d30310867a46f5168309853d6f8b4ca650/Hex.zip",
            },
        )),
        ("linux", "x86_64") => Some((
            "linux",
            "x64",
            ArtifactSpec {
                filename: "hex",
                bytes: 90_638_008,
                sha256: "7f8132a2202338c1b52c36113d23d7403cf91f220bcdbd9eec82bc726f5f8029",
                url: "https://anoma.ly/release/hex/files/7f8132a2202338c1b52c36113d23d7403cf91f220bcdbd9eec82bc726f5f8029/hex",
            },
        )),
        ("linux", "aarch64") => Some((
            "linux",
            "arm64",
            ArtifactSpec {
                filename: "hex",
                bytes: 81_168_104,
                sha256: "bd549e896874c417b841cd8e1e724bbaca59046978e0ad2b7e72921de4101e0c",
                url: "https://anoma.ly/release/hex/files/bd549e896874c417b841cd8e1e724bbaca59046978e0ad2b7e72921de4101e0c/hex",
            },
        )),
        _ => None,
    }
}

/// Shared Electron/Tauri/Rune desktop user data base directory, or the app's own on a phone.
pub fn desktop_user_data_base() -> Option<PathBuf> {
    #[cfg(mobile)]
    {
        crate::platform::paired_device::mobile_app_data_dir()
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .filter(|v| !v.is_empty())
                    .map(|home| PathBuf::from(home).join("AppData").join("Roaming"))
            })
            .map(|dir| dir.join("CodeNomad"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|home| {
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("CodeNomad")
            })
    }
    #[cfg(all(unix, not(any(target_os = "macos", mobile))))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|home| PathBuf::from(home).join(".config"))
            })
            .map(|dir| dir.join("CodeNomad"))
    }
}

/// Shared Hex binary & model cache directory matching Tauri's `main.rs:2192-2199`.
pub fn default_hex_cache_root() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(|base| PathBuf::from(base).join("CodeNomad").join("device-speech"))
            .or_else(|| desktop_user_data_base().map(|base| base.join("device-speech")))
    }
    #[cfg(not(target_os = "windows"))]
    {
        desktop_user_data_base().map(|base| base.join("device-speech"))
    }
}

#[derive(Clone, Debug)]
pub struct HexInstallation {
    pub executable: PathBuf,
    pub support: PathBuf,
    pub key: String,
    pub version: String,
    pub model: String,
    pub files: Vec<PathBuf>,
    pub directories: Vec<PathBuf>,
    /// Files whose SHA-256 digest must match before spawning Hex (cached per `FileStamp`).
    pub verified_artifacts: Vec<(PathBuf, ArtifactSpec)>,
    /// On macOS, the `Hex.app` bundle that must pass `codesign --verify --deep --strict` and version checks.
    #[cfg(target_os = "macos")]
    pub mac_app: Option<PathBuf>,
    #[cfg(test)]
    pub args_override: Option<Vec<std::ffi::OsString>>,
}

fn read_small_json(path: &Path) -> Option<Value> {
    let stamp = file_stamp(path).ok()?;
    if stamp.len() > 2048 {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    if bytes.len() > 2048 {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

pub(crate) fn partial_stamp(artifact_path: &Path) -> Option<String> {
    let mut part_name = artifact_path.as_os_str().to_os_string();
    part_name.push(".part");
    file_stamp(Path::new(&part_name))
        .ok()
        .map(|s| s.node_stamp())
}

pub(crate) fn receipt_matches(
    artifact_path: &Path,
    spec: ArtifactSpec,
) -> Option<(PathBuf, String)> {
    let stamp = file_stamp(artifact_path).ok()?;
    if stamp.len() != spec.bytes {
        return None;
    }
    let stamp_str = stamp.node_stamp();
    let mut receipt_name = artifact_path.as_os_str().to_os_string();
    receipt_name.push(".verified.json");
    let receipt_path = PathBuf::from(receipt_name);
    let receipt = read_small_json(&receipt_path)?;
    let bytes_ok = receipt.get("bytes").and_then(Value::as_u64) == Some(spec.bytes);
    let sha_ok = receipt.get("sha256").and_then(Value::as_str) == Some(spec.sha256);
    let stamp_ok = receipt.get("stamp").and_then(Value::as_str) == Some(stamp_str.as_str());
    (bytes_ok && sha_ok && stamp_ok).then_some((receipt_path, stamp_str))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_plan_id(
    engine_spec: ArtifactSpec,
    engine_stamp: &str,
    engine_file_stamp: Option<&str>,
    engine_retained: Option<&str>,
    model_stamp: &str,
    model_retained: Option<&str>,
    vad_stamp: &str,
    vad_retained: Option<&str>,
) -> String {
    let payload = json!([
        [
            "engine",
            engine_spec.url,
            engine_spec.sha256,
            engine_spec.bytes,
            true,
            engine_stamp,
            engine_file_stamp,
            engine_retained,
            Value::Null
        ],
        [
            "model",
            PARAKEET_MODEL.url,
            PARAKEET_MODEL.sha256,
            PARAKEET_MODEL.bytes,
            true,
            model_stamp,
            model_stamp,
            model_retained,
            Value::Null
        ],
        [
            "vad",
            SILERO_VAD.url,
            SILERO_VAD.sha256,
            SILERO_VAD.bytes,
            true,
            vad_stamp,
            vad_stamp,
            vad_retained,
            Value::Null
        ]
    ]);
    codenomad_client::speech::sha256_bytes_hex(payload.to_string().as_bytes())
}

/// Discovers a verified Hex v3.4.0 installation prepared in `root` (shared with Tauri/Electron).
/// Matches `packages/desktop-speech/hex-cache.mjs` stamp and plan-ID verification strictly.
pub fn discover_installation(root: &Path) -> Option<HexInstallation> {
    let (platform, arch, engine_spec) = current_platform_tag()?;
    let version_dir = root.join(format!("hex-{HEX_VERSION}"));
    let engine_dir = version_dir.join(format!("{platform}-{arch}"));
    let models_dir = version_dir.join("models");
    for dir in [root, &version_dir, &engine_dir, &models_dir] {
        check_plain_directory(dir).ok()?;
    }

    let ready_path = engine_dir.join("ready.json");
    let ready = read_small_json(&ready_path)?;
    let plan_id = ready
        .get("plan")
        .and_then(Value::as_str)
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))?
        .to_owned();

    let model_path = models_dir.join(PARAKEET_MODEL.filename);
    let vad_path = models_dir.join(SILERO_VAD.filename);
    let (model_receipt, model_stamp) = receipt_matches(&model_path, PARAKEET_MODEL)?;
    let (vad_receipt, vad_stamp) = receipt_matches(&vad_path, SILERO_VAD)?;
    let model_retained = partial_stamp(&model_path);
    let vad_retained = partial_stamp(&vad_path);

    let mut files = vec![
        ready_path,
        model_path.clone(),
        model_receipt,
        vad_path.clone(),
        vad_receipt,
    ];
    let mut directories = vec![
        root.to_path_buf(),
        version_dir.clone(),
        engine_dir.clone(),
        models_dir,
    ];
    let mut verified_artifacts = vec![(model_path, PARAKEET_MODEL), (vad_path, SILERO_VAD)];
    #[cfg(target_os = "macos")]
    let mut mac_app = None;

    let engine_archive_or_bin = engine_dir.join(engine_spec.filename);
    let engine_retained = partial_stamp(&engine_archive_or_bin);

    let (executable, engine_stamp, engine_file_stamp) = if platform == "darwin" {
        let app_dir = engine_dir.join("Hex.app");
        let contents = app_dir.join("Contents");
        let macos = contents.join("MacOS");
        for dir in [&app_dir, &contents, &macos] {
            check_plain_directory(dir).ok()?;
        }
        let exe = macos.join("hex");
        let plist = contents.join("Info.plist");
        let exe_stamp = file_stamp(&exe).ok()?;
        let plist_stamp = file_stamp(&plist).ok()?;
        let app_stamp = format!("{}/{}", exe_stamp.node_stamp(), plist_stamp.node_stamp());
        let mac_verified = engine_dir.join("mac-app.verified.json");
        let mac_receipt = read_small_json(&mac_verified)?;
        if mac_receipt.get("stamp").and_then(Value::as_str) != Some(app_stamp.as_str()) {
            return None;
        }
        let archive_stamp = file_stamp(&engine_archive_or_bin)
            .ok()
            .map(|s| s.node_stamp());
        files.push(exe.clone());
        files.push(plist);
        files.push(mac_verified);
        directories.push(macos);
        directories.push(contents);
        #[cfg(target_os = "macos")]
        {
            directories.push(app_dir.clone());
            mac_app = Some(app_dir);
        }
        #[cfg(not(target_os = "macos"))]
        directories.push(app_dir);
        (exe, app_stamp, archive_stamp)
    } else {
        let (exe_receipt, exe_stamp) = receipt_matches(&engine_archive_or_bin, engine_spec)?;
        files.push(engine_archive_or_bin.clone());
        files.push(exe_receipt);
        verified_artifacts.push((engine_archive_or_bin.clone(), engine_spec));
        (engine_archive_or_bin, exe_stamp.clone(), Some(exe_stamp))
    };

    let expected_plan = compute_plan_id(
        engine_spec,
        &engine_stamp,
        engine_file_stamp.as_deref(),
        engine_retained.as_deref(),
        &model_stamp,
        model_retained.as_deref(),
        &vad_stamp,
        vad_retained.as_deref(),
    );
    if plan_id != expected_plan {
        return None;
    }

    Some(HexInstallation {
        executable,
        support: version_dir,
        key: plan_id,
        version: HEX_VERSION.into(),
        model: MODEL_ID.into(),
        files,
        directories,
        verified_artifacts,
        #[cfg(target_os = "macos")]
        mac_app,
        #[cfg(test)]
        args_override: None,
    })
}

/// Returns `true` only when `path`'s mtime is safely past coarse filesystem timestamp ticks
/// (e.g. Windows NTFS ~15.6 ms ticks and 1 s filesystems), preventing racily-clean cache hits
/// on same-size in-place tampering within the same clock tick.
fn stamp_safe_to_cache(path: &Path) -> bool {
    const SAFE_AGE: std::time::Duration = std::time::Duration::from_secs(2);
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    std::time::SystemTime::now()
        .duration_since(modified)
        .is_ok_and(|age| age >= SAFE_AGE)
}

/// Cryptographically verifies every pinned artifact (SHA-256) and, on macOS,
/// runs `codesign --verify --deep --strict` + `Info.plist` version verification,
/// caching each verified `(PathBuf, FileStamp)` in-process so unchanged files are checked once.
pub fn verify_installation_integrity(install: &HexInstallation) -> Result<(), ()> {
    static VERIFIED_FILES: OnceLock<Mutex<HashMap<PathBuf, (FileStamp, &'static str)>>> =
        OnceLock::new();
    let cache = VERIFIED_FILES.get_or_init(|| Mutex::new(HashMap::new()));

    for (path, spec) in &install.verified_artifacts {
        let before = file_stamp(path).map_err(|_| ())?;
        if before.len() != spec.bytes {
            return Err(());
        }
        let cacheable = stamp_safe_to_cache(path);
        let already_ok = cacheable
            && cache
                .lock()
                .unwrap()
                .get(path)
                .is_some_and(|&(stamp, sha)| stamp == before && sha == spec.sha256);
        if already_ok {
            continue;
        }
        let digest = codenomad_client::speech::sha256_file_hex(path, spec.bytes).map_err(|_| ())?;
        let after = file_stamp(path).map_err(|_| ())?;
        if after != before || digest != spec.sha256 {
            return Err(());
        }
        if cacheable && stamp_safe_to_cache(path) {
            cache
                .lock()
                .unwrap()
                .insert(path.clone(), (after, spec.sha256));
        }
    }

    #[cfg(target_os = "macos")]
    if let Some(app_dir) = &install.mac_app {
        verify_macos_bundle(app_dir)?;
    }

    Ok(())
}

#[cfg(target_os = "macos")]
fn verify_macos_bundle(app_dir: &Path) -> Result<(), ()> {
    use std::process::Command;

    let exe = app_dir.join("Contents").join("MacOS").join("hex");
    let plist = app_dir.join("Contents").join("Info.plist");
    let before = (
        file_stamp(&exe).map_err(|_| ())?,
        file_stamp(&plist).map_err(|_| ())?,
    );
    let codesign_ok = Command::new("/usr/bin/codesign")
        .args([
            "--verify",
            "--deep",
            "--strict",
            &format!("-R={MAC_CODESIGN_REQUIREMENT}"),
        ])
        .arg(app_dir)
        .output()
        .is_ok_and(|o| o.status.success());
    if !codesign_ok {
        return Err(());
    }
    let version_out = Command::new("/usr/libexec/PlistBuddy")
        .args(["-c", "Print :CFBundleShortVersionString"])
        .arg(&plist)
        .output()
        .map_err(|_| ())?;
    if !version_out.status.success()
        || String::from_utf8_lossy(&version_out.stdout).trim() != HEX_VERSION
    {
        return Err(());
    }
    let after = (
        file_stamp(&exe).map_err(|_| ())?,
        file_stamp(&plist).map_err(|_| ())?,
    );
    if after != before {
        return Err(());
    }
    Ok(())
}
