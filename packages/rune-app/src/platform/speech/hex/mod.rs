//! Pure-Rust local Hex dictation runtime (desktop only).
pub(crate) mod http;
pub(crate) mod manifest;
pub(crate) mod preference;
pub(crate) mod prepare;
pub(crate) mod preview;
pub(crate) mod service;

use std::sync::OnceLock;

pub use http::HexError;
pub use preference::DictationEngine;

static HEX_SERVICE: OnceLock<service::HexService> = OnceLock::new();

fn shared_service() -> &'static service::HexService {
    HEX_SERVICE.get_or_init(service::HexService::default)
}

#[cfg(not(test))]
pub fn read_selected_engine() -> Result<Option<DictationEngine>, ()> {
    let path = preference::default_preference_path().ok_or(())?;
    preference::read_preference(&path)
}

pub async fn transcribe_wav(
    wav: Vec<u8>,
    cancelled: &codenomad_client::Receiver<()>,
) -> Result<String, HexError> {
    let root = manifest::default_hex_cache_root().ok_or(HexError::Unavailable)?;
    let install = manifest::discover_installation(&root).ok_or(HexError::Unavailable)?;
    shared_service().transcribe(install, wav, cancelled).await
}

pub fn stop_service() {
    if let Some(svc) = HEX_SERVICE.get() {
        svc.stop();
    }
}

pub fn retire_service_if_idle() {
    if let Some(svc) = HEX_SERVICE.get() {
        svc.retire_if_idle();
    }
}

pub fn cancel_service_retire() {
    if let Some(svc) = HEX_SERVICE.get() {
        svc.cancel_retire();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn preference_tells_no_choice_apart_and_fails_closed_on_unknown_or_invalid() {
        let dir = std::env::temp_dir().join(format!("rune-hex-pref-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("choice.json");
        let rev = "01234567-89ab-cdef-0123-456789abcdef";
        assert_eq!(preference::read_preference(&file), Ok(None));

        fs::write(
            &file,
            format!(r#"{{"version":1,"engine":"hex","revision":"{rev}"}}"#),
        )
        .unwrap();
        assert_eq!(
            preference::read_preference(&file),
            Ok(Some(DictationEngine::Hex))
        );

        // Unknown engine values MUST fail closed so audio is never silently uploaded to cloud API.
        fs::write(
            &file,
            format!(r#"{{"version":1,"engine":"other","revision":"{rev}"}}"#),
        )
        .unwrap();
        assert_eq!(preference::read_preference(&file), Err(()));

        // Missing or non-UUID revision MUST fail closed, matching Electron/Tauri readers.
        fs::write(&file, r#"{"version":1,"engine":"api","revision":"short"}"#).unwrap();
        assert_eq!(preference::read_preference(&file), Err(()));
        fs::write(&file, r#"{"version":1,"engine":"api"}"#).unwrap();
        assert_eq!(preference::read_preference(&file), Err(()));

        // Corrupt JSON must fail closed instead of silently uploading to cloud API.
        fs::write(&file, b"{corrupt-json").unwrap();
        assert_eq!(preference::read_preference(&file), Err(()));

        // A `system` choice without its mark was saved by the removed SAPI engine.
        fs::write(
            &file,
            format!(r#"{{"version":1,"engine":"system","revision":"{rev}"}}"#),
        )
        .unwrap();
        assert_eq!(preference::read_preference(&file), Err(()));

        fs::write(
            &file,
            format!(r#"{{"version":1,"engine":"api","revision":"{rev}"}}"#),
        )
        .unwrap();
        assert_eq!(
            preference::read_preference(&file),
            Ok(Some(DictationEngine::Api))
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn integrity_verification_rejects_tampered_artifact_of_same_size() {
        let dir = std::env::temp_dir().join(format!("rune-hex-integrity-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("fake-hex.bin");
        let good_bytes = b"verified-binary-payload-1234";
        fs::write(&bin, good_bytes).unwrap();
        let expected_sha: &'static str =
            Box::leak(codenomad_client::speech::sha256_bytes_hex(good_bytes).into_boxed_str());
        let spec = manifest::ArtifactSpec {
            filename: "fake-hex.bin",
            bytes: good_bytes.len() as u64,
            sha256: expected_sha,
            url: "https://example.invalid/fake-hex.bin",
        };
        let install = manifest::HexInstallation {
            executable: bin.clone(),
            support: dir.clone(),
            key: "plan".into(),
            version: manifest::HEX_VERSION.into(),
            model: manifest::MODEL_ID.into(),
            files: vec![bin.clone()],
            directories: vec![dir.clone()],
            verified_artifacts: vec![(bin.clone(), spec)],
            #[cfg(target_os = "macos")]
            mac_app: None,
            args_override: None,
        };
        assert!(manifest::verify_installation_integrity(&install).is_ok());

        // Same-size replacement with tampered bytes must be rejected.
        let tampered_bytes = b"TAMPERED-binary-payload-1234";
        assert_eq!(tampered_bytes.len(), good_bytes.len());
        fs::write(&bin, tampered_bytes).unwrap();
        assert!(manifest::verify_installation_integrity(&install).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn endpoint_validates_ready_frame_strictly() {
        let token = format!("hex_{}", "a".repeat(64));
        let valid = format!(
            r#"{{"type":"ready","apiVersion":"2","pid":42,"url":"http://127.0.0.1:9123","token":"{token}"}}"#
        );
        assert!(http::Endpoint::from_ready(valid.as_bytes(), 42, "parakeet_v3").is_ok());
        // Wrong PID rejected.
        assert!(http::Endpoint::from_ready(valid.as_bytes(), 99, "parakeet_v3").is_err());
        // Non-loopback URL rejected.
        let bad_url = format!(
            r#"{{"type":"ready","apiVersion":"2","pid":42,"url":"http://0.0.0.0:9123","token":"{token}"}}"#
        );
        assert!(http::Endpoint::from_ready(bad_url.as_bytes(), 42, "parakeet_v3").is_err());
        // Short token rejected.
        let bad_tok = r#"{"type":"ready","apiVersion":"2","pid":42,"url":"http://127.0.0.1:9123","token":"hex_1234"}"#;
        assert!(http::Endpoint::from_ready(bad_tok.as_bytes(), 42, "parakeet_v3").is_err());
    }

    #[test]
    fn snapshot_detects_receipt_removal_or_artifact_replacement() {
        let dir = std::env::temp_dir().join(format!("rune-hex-snap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let model = dir.join("model.gguf");
        let receipt = dir.join("ready.json");
        fs::write(&model, b"model-v1").unwrap();
        fs::write(&receipt, b"ready").unwrap();

        let snap = service::Snapshot::read(
            std::slice::from_ref(&dir),
            &[model.clone(), receipt.clone()],
        )
        .unwrap();
        assert!(snap.unchanged());

        fs::remove_file(&receipt).unwrap();
        assert!(!snap.unchanged());

        fs::write(&receipt, b"ready").unwrap();
        let snap2 =
            service::Snapshot::read(std::slice::from_ref(&dir), std::slice::from_ref(&model))
                .unwrap();
        let replacement = dir.join("model.new");
        fs::write(&replacement, b"model-v2-different").unwrap();
        let _ = fs::remove_file(&model);
        fs::rename(&replacement, &model).unwrap();
        assert!(!snap2.unchanged());
        let _ = fs::remove_dir_all(&dir);
    }
}
