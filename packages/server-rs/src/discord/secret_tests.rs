//! Synthetic-token unit and integration tests for OS-protected Discord bot token storage,
//! safe legacy plaintext migration, fail-closed unlock errors, masking, and text bounds.
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

#[cfg(windows)]
use serde_json::Value;
use serde_json::json;

use super::{
    model::{mask_bot_token, now_ms, parse_pairing_command, strip_bot_mention, truncate_chars, validate_bot_token},
    secret::{MACOS_KEYCHAIN_SERVICE, ProtectedToken, SecretBackend, SecretError},
    store::{ConfigUpdate, DiscordState, StoreError},
};

const SYNTH_TOKEN_A: &str = "SYNTH_DC_PREFIX_A.ts0001.SYNTHETIC_PROTECTED_SECRET_AAA111";
const SYNTH_TOKEN_B: &str = "SYNTH_DC_PREFIX_B.ts0002.SYNTHETIC_PROTECTED_SECRET_BBB222";

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("cn-dc-secret-{label}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn legacy_plaintext_json(token: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "version": 1,
        "botToken": token,
        "botId": "111222333444555666",
        "botUsername": "cn_synth_dc_bot",
        "enabled": true,
        "autoMirrorNewThreads": false,
        "defaultChannelId": "900100200300400500",
        "pairedChannels": [{
            "channelId": "900100200300400500",
            "channelType": "dm",
            "pairedByUserId": "500400300200100001",
            "pairedByUsername": "synth_owner",
            "pairedAt": 1700000000000u64
        }],
        "bindings": [{
            "threadId": "dth_legacy_dc_1",
            "channelId": "900100200300400500",
            "createdAt": 1700000000001u64
        }]
    }))
    .unwrap()
}

/// Deterministic in-memory external credential store simulating OS keychain failures and recovery
/// across all platforms (Windows, macOS, Linux CI) without touching real system keychains.
#[derive(Default)]
pub(super) struct SimulatedKeychain {
    entries: Mutex<HashMap<String, String>>,
    next_id: AtomicU64,
    fail_protect: AtomicBool,
    fail_unprotect: AtomicBool,
    deleted: Mutex<Vec<String>>,
}

impl SimulatedKeychain {
    fn count(&self) -> usize {
        self.entries.lock().unwrap().len()
    }
}

impl SecretBackend for SimulatedKeychain {
    fn uses_os_protection(&self) -> bool {
        true
    }

    fn protect(&self, _data_dir: &Path, plaintext: &str) -> Result<ProtectedToken, SecretError> {
        if self.fail_protect.load(Ordering::SeqCst) {
            return Err(SecretError::Protect("Simulated OS keychain locked (OSStatus -25308)".to_owned()));
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let account = format!("bot-token:sim:{id}");
        self.entries.lock().unwrap().insert(account.clone(), plaintext.to_owned());
        Ok(ProtectedToken::MacosKeychain { service: MACOS_KEYCHAIN_SERVICE.to_owned(), account })
    }

    fn unprotect(&self, protected: &ProtectedToken) -> Result<String, SecretError> {
        if self.fail_unprotect.load(Ordering::SeqCst) {
            return Err(SecretError::Unprotect("Simulated OS keychain locked (OSStatus -25308)".to_owned()));
        }
        match protected {
            ProtectedToken::MacosKeychain { account, .. } => self
                .entries
                .lock()
                .unwrap()
                .get(account)
                .cloned()
                .ok_or_else(|| SecretError::Unprotect("Simulated OS keychain item missing".to_owned())),
            ProtectedToken::WindowsDpapi { .. } => {
                Err(SecretError::UnsupportedScheme("Simulated backend does not support DPAPI".to_owned()))
            }
        }
    }

    fn delete(&self, protected: &ProtectedToken) -> Result<(), SecretError> {
        if let ProtectedToken::MacosKeychain { account, .. } = protected {
            self.entries.lock().unwrap().remove(account);
            self.deleted.lock().unwrap().push(account.clone());
        }
        Ok(())
    }
}

#[test]
fn token_validation_masking_truncation_and_command_parsers() {
    assert!(validate_bot_token("too-short").is_err());
    assert!(validate_bot_token("has space in token 1234567890123456789012345").is_err());
    assert!(validate_bot_token("has\nnewline123456789012345678901234567890").is_err());
    assert_eq!(validate_bot_token(SYNTH_TOKEN_A).unwrap(), SYNTH_TOKEN_A);

    let masked = mask_bot_token(SYNTH_TOKEN_A);
    assert_eq!(masked, "SYNTH_:***");
    assert!(!masked.contains("PROTECTED"));
    assert!(!masked.contains("AAA111"));

    assert_eq!(truncate_chars("hello", 0), "");
    assert_eq!(truncate_chars("hello", 1), "…");
    assert_eq!(truncate_chars("hello", 5), "hello");
    assert_eq!(truncate_chars("hello!", 5), "hell…");
    assert_eq!(truncate_chars("héllo 🌍 world", 7), "héllo …");
    assert_eq!(truncate_chars("ééé", 2).chars().count(), 2);

    assert_eq!(strip_bot_mention("<@12345> hello", Some("12345")), "hello");
    assert_eq!(strip_bot_mention("<@!12345>   !pair CN-23456-789AB", Some("12345")), "!pair CN-23456-789AB");
    assert_eq!(strip_bot_mention("<@99999> hello", Some("12345")), "<@99999> hello");

    assert_eq!(parse_pairing_command("!pair CN-23456-789AB", false).as_deref(), Some("CN23456789AB"));
    assert_eq!(parse_pairing_command("pair cn 23456 789ab", false).as_deref(), Some("CN23456789AB"));
    assert_eq!(parse_pairing_command("CN-23456-789AB", false), None);
    assert_eq!(parse_pairing_command("CN-23456-789AB", true).as_deref(), Some("CN23456789AB"));
    assert_eq!(parse_pairing_command("ship it now", true), None);
}

#[cfg(windows)]
#[test]
fn windows_dpapi_protects_new_token_and_reopens_without_plaintext_on_disk() {
    let dir = TempDir::new("dpapi-roundtrip");
    let store_path = dir.path.join("discord-bridge.json");

    let state = DiscordState::new(&dir.path);
    let status = state
        .update_config(
            ConfigUpdate {
                bot_token: Some((
                    SYNTH_TOKEN_A.to_owned(),
                    "111222333444555666".to_owned(),
                    Some("cn_synth_dc_bot".to_owned()),
                )),
                enabled: Some(true),
                ..Default::default()
            },
            now_ms(),
        )
        .unwrap();
    assert!(status.configured);
    assert!(status.enabled);
    assert!(!status.auto_mirror_new_threads, "fresh config must default autoMirrorNewThreads to false");
    assert_eq!(status.masked_token.as_deref(), Some("SYNTH_:***"));

    let raw = fs::read_to_string(&store_path).unwrap();
    assert!(!raw.contains(SYNTH_TOKEN_A), "plaintext Discord bot token must never appear on disk");
    let parsed: Value = serde_json::from_str(&raw).unwrap();
    assert!(parsed.get("botToken").is_none());
    assert_eq!(parsed["botTokenProtected"]["scheme"], "windows-dpapi");

    let reopened = DiscordState::new(&dir.path);
    let snap = reopened.gateway_snapshot().unwrap().expect("DPAPI token must unlock on reopen");
    assert_eq!(snap.bot_token, SYNTH_TOKEN_A);
}

#[test]
fn simulated_os_store_migrates_legacy_plaintext_and_cleans_up_on_rotation() {
    let dir = TempDir::new("sim-migrate");
    let store_path = dir.path.join("discord-bridge.json");
    fs::write(&store_path, legacy_plaintext_json(SYNTH_TOKEN_A)).unwrap();

    let keychain = Arc::new(SimulatedKeychain::default());
    let state = DiscordState::with_secret_backend(&dir.path, keychain.clone());

    let status = state.status(now_ms()).unwrap();
    assert!(status.configured);
    assert_eq!(status.paired_channels.len(), 1);
    assert_eq!(status.bindings.len(), 1);
    assert_eq!(keychain.count(), 1);

    let on_disk = fs::read_to_string(&store_path).unwrap();
    assert!(!on_disk.contains(SYNTH_TOKEN_A), "legacy plaintext token must be scrubbed after migration");
    assert!(on_disk.contains("macos-keychain"));

    // Rotating token stores a new entry and deletes the superseded entry.
    state
        .update_config(
            ConfigUpdate {
                bot_token: Some((
                    SYNTH_TOKEN_B.to_owned(),
                    "111222333444555666".to_owned(),
                    Some("cn_synth_dc_bot".to_owned()),
                )),
                ..Default::default()
            },
            now_ms(),
        )
        .unwrap();
    assert_eq!(keychain.count(), 1);
    assert_eq!(keychain.deleted.lock().unwrap().len(), 1);
}

#[test]
fn foreign_or_locked_secret_fails_closed_without_overwriting_disk_and_recovers_on_replace_or_delete() {
    let dir = TempDir::new("fail-closed");
    let store_path = dir.path.join("discord-bridge.json");
    let foreign_json = serde_json::to_vec(&json!({
        "version": 1,
        "botTokenProtected": { "scheme": "windows-dpapi", "ciphertext": "AAAA_CORRUPT_OR_FOREIGN" },
        "botId": "111222333444555666",
        "botUsername": "cn_synth_dc_bot",
        "enabled": true,
        "pairedChannels": []
    }))
    .unwrap();
    fs::write(&store_path, &foreign_json).unwrap();

    let keychain = Arc::new(SimulatedKeychain::default());
    let state = DiscordState::with_secret_backend(&dir.path, keychain.clone());

    let status = state.status(now_ms()).unwrap();
    assert!(status.configured);
    assert!(!status.running);
    assert!(status.last_error.as_deref().is_some_and(|e| e.contains("DPAPI")));
    assert_eq!(fs::read(&store_path).unwrap(), foreign_json, "locked store must remain untouched on disk");

    // Non-token mutations fail closed with StoreError::Secret.
    let err = state.update_config(ConfigUpdate { enabled: Some(false), ..Default::default() }, now_ms()).unwrap_err();
    assert!(matches!(err, StoreError::Secret(_)));
    assert!(state.gateway_snapshot().unwrap().is_none());

    // Replacing the token recovers cleanly.
    let recovered = state
        .update_config(
            ConfigUpdate {
                bot_token: Some((
                    SYNTH_TOKEN_A.to_owned(),
                    "111222333444555666".to_owned(),
                    Some("cn_synth_dc_bot".to_owned()),
                )),
                ..Default::default()
            },
            now_ms(),
        )
        .unwrap();
    assert!(recovered.last_error.is_none());
    assert_eq!(keychain.count(), 1);

    // Lock the simulated keychain, then verify delete_config cleans up and resets defaults.
    keychain.fail_unprotect.store(true, Ordering::SeqCst);
    let locked_reopen = DiscordState::new(&dir.path);
    locked_reopen.set_test_secret_backend(keychain.clone());
    let locked_status = locked_reopen.status(now_ms()).unwrap();
    assert!(locked_status.last_error.is_some());
    assert_eq!(locked_status.masked_token.as_deref(), Some("111222333444555666:***"));
    locked_reopen.delete_config().unwrap();
    let cleared = locked_reopen.status(now_ms()).unwrap();
    assert!(!cleared.configured);
    assert!(!cleared.auto_mirror_new_threads);
    assert_eq!(keychain.count(), 0);
}
