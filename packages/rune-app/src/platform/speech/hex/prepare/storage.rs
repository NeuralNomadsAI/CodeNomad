use std::{
    fs::{self, OpenOptions},
    io::Write,
    net::TcpListener,
    path::Path,
    time::Duration,
};

use codenomad_client::speech::sha256_bytes_hex;
use codenomad_host_process::file_stamp::file_stamp;
use serde_json::json;

use super::super::manifest::ArtifactSpec;
#[cfg(target_os = "macos")]
use super::super::manifest::HEX_VERSION;
#[cfg(unix)]
use super::HexComponent;
#[cfg(target_os = "macos")]
use super::inspect::mac_app_stamp;
use super::inspect::{PartInspection, receipt_path};
use super::{HexPrepareError, normalize_lock_spelling};

#[cfg(target_os = "macos")]
const MAC_CODESIGN_REQUIREMENT: &str = r#"anchor apple generic and identifier "anomaly.hex" and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = "5NZ4Q7NXJ4""#;

pub(super) async fn acquire_cache_lock(root: &Path) -> Result<TcpListener, HexPrepareError> {
    fs::create_dir_all(root).map_err(|_| HexPrepareError::Failed)?;
    let canonical = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let spelling = normalize_lock_spelling(&canonical.to_string_lossy(), cfg!(windows));
    let digest = sha256_bytes_hex(spelling.as_bytes());
    let prefix = u16::from_str_radix(&digest[..4], 16).unwrap_or(0);
    let port = 16_384 + (prefix % 16_384);
    // A concurrent fork can briefly hold a copy of the previous listener until exec.
    // Keep the shared port fixed so another preparation still excludes us.
    let mut retries = 10;
    loop {
        match TcpListener::bind(("127.0.0.1", port)) {
            Ok(lock) => return Ok(lock),
            Err(err) if err.kind() != std::io::ErrorKind::AddrInUse => {
                return Err(HexPrepareError::Failed);
            }
            Err(_) if retries == 0 => return Err(HexPrepareError::Busy),
            Err(_) => retries -= 1,
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

pub(super) fn publish_atomic(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    fs::create_dir_all(parent)?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tmp = parent.join(format!(".tmp-{}-{nonce:x}", std::process::id()));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp)?;
    file.write_all(content)?;
    file.sync_all()?;
    drop(file);
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn write_verified_receipt(path: &Path, spec: ArtifactSpec) -> Result<String, HexPrepareError> {
    let stamp = file_stamp(path).map_err(|_| HexPrepareError::Failed)?;
    if stamp.len() != spec.bytes {
        return Err(HexPrepareError::Failed);
    }
    let stamp_str = stamp.node_stamp();
    let payload = json!({
        "bytes": spec.bytes,
        "sha256": spec.sha256,
        "stamp": stamp_str,
    });
    let bytes = serde_json::to_vec(&payload).map_err(|_| HexPrepareError::Failed)?;
    publish_atomic(&receipt_path(path), &bytes).map_err(|_| HexPrepareError::Failed)?;
    Ok(stamp_str)
}

pub(super) fn seal_part(part: &PartInspection, _engine_dir: &Path) -> Result<(), HexPrepareError> {
    #[cfg(all(unix, not(target_os = "macos")))]
    if part.component == HexComponent::Engine {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&part.path, fs::Permissions::from_mode(0o700));
    }
    #[cfg(target_os = "macos")]
    if part.component == HexComponent::Engine {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let temp = _engine_dir.join(format!("extract-{}-{nonce:x}", std::process::id()));
        fs::create_dir_all(&temp).map_err(|_| HexPrepareError::Failed)?;
        let staged_app = temp.join("Hex.app");
        let final_app = _engine_dir.join("Hex.app");
        let outcome = (|| -> Result<(), HexPrepareError> {
            let extract = std::process::Command::new("/usr/bin/ditto")
                .args(["-x", "-k"])
                .arg(&part.path)
                .arg(&temp)
                .status()
                .map_err(|_| HexPrepareError::Failed)?;
            if !extract.success() {
                return Err(HexPrepareError::Failed);
            }
            if mac_app_stamp(&staged_app).is_none() {
                return Err(HexPrepareError::Failed);
            }
            let verify_sig = std::process::Command::new("/usr/bin/codesign")
                .args([
                    "--verify",
                    "--deep",
                    "--strict",
                    &format!("-R={MAC_CODESIGN_REQUIREMENT}"),
                ])
                .arg(&staged_app)
                .status()
                .map_err(|_| HexPrepareError::Failed)?;
            if !verify_sig.success() {
                return Err(HexPrepareError::Failed);
            }
            let ver_out = std::process::Command::new("/usr/libexec/PlistBuddy")
                .args(["-c", "Print :CFBundleShortVersionString"])
                .arg(staged_app.join("Contents").join("Info.plist"))
                .output()
                .map_err(|_| HexPrepareError::Failed)?;
            if !ver_out.status.success()
                || String::from_utf8_lossy(&ver_out.stdout).trim() != HEX_VERSION
            {
                return Err(HexPrepareError::Failed);
            }
            let _ = fs::remove_dir_all(&final_app);
            fs::rename(&staged_app, &final_app).map_err(|_| HexPrepareError::Failed)?;
            let final_stamp = mac_app_stamp(&final_app).ok_or(HexPrepareError::Failed)?;
            let receipt_bytes = serde_json::to_vec(&json!({ "stamp": final_stamp }))
                .map_err(|_| HexPrepareError::Failed)?;
            publish_atomic(&_engine_dir.join("mac-app.verified.json"), &receipt_bytes)
                .map_err(|_| HexPrepareError::Failed)?;
            Ok(())
        })();
        let _ = fs::remove_dir_all(&temp);
        outcome?;
        let _ = write_verified_receipt(&part.path, part.spec)?;
        let _ = fs::remove_file(&part.partial);
        return Ok(());
    }
    let _ = write_verified_receipt(&part.path, part.spec)?;
    let _ = fs::remove_file(&part.partial);
    Ok(())
}
