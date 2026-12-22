//! Synthetic-token unit and integration tests for OS-protected Telegram bot token storage,
//! safe legacy plaintext migration, fail-closed unlock errors, and rollback invariants.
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
    model::now_ms,
    secret::{MACOS_KEYCHAIN_SERVICE, ProtectedToken, SecretBackend, SecretError},
    store::{ConfigUpdate, StoreError, TelegramState},
};

const SYNTH_TOKEN_A: &str = "999000111:SYNTHETIC_PROTECTED_SECRET_AAA111";
const SYNTH_TOKEN_B: &str = "999000111:SYNTHETIC_PROTECTED_SECRET_BBB222";

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("cn-tg-secret-{label}-{}", uuid::Uuid::new_v4()));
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
        "botId": 999000111,
        "botUsername": "cn_synth_bot",
        "enabled": true,
        "autoMirrorNewThreads": true,
        "defaultChatId": 4242,
        "pairedChats": [{
            "chatId": 4242,
            "chatType": "private",
            "title": "Synthetic Owner",
            "username": "synth_owner",
            "pairedByUserId": 4242,
            "pairedAt": 1700000000000u64
        }],
        "bindings": [{
            "threadId": "dth_legacy_1",
            "chatId": 4242,
            "messageThreadId": 10,
            "createdAt": 1700000000001u64
        }],
        "lastUpdateId": 77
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

#[cfg(windows)]
#[test]
fn windows_dpapi_protects_new_token_and_reopens_without_plaintext_on_disk() {
    let dir = TempDir::new("dpapi-roundtrip");
    let store_path = dir.path.join("telegram-bridge.json");

    let state = TelegramState::new(&dir.path);
    let status = state
        .update_config(
            ConfigUpdate {
                bot_token: Some((SYNTH_TOKEN_A.to_owned(), 999000111, Some("cn_synth_bot".to_owned()))),
                enabled: Some(true),
                auto_mirror_new_threads: Some(true),
                default_chat_id: None,
            },
            now_ms(),
        )
        .unwrap();
    assert!(status.configured);
    assert!(status.enabled);
    assert_eq!(status.masked_token.as_deref(), Some("999000111:***"));

    // Verify disk JSON contains DPAPI ciphertext and zero plaintext secret bytes.
    let raw = fs::read_to_string(&store_path).unwrap();
    assert!(!raw.contains(SYNTH_TOKEN_A), "plaintext token must never be written to disk on Windows");
    assert!(!raw.contains("SYNTHETIC_PROTECTED_SECRET"), "token secret fragment must not appear on disk");
    let parsed: Value = serde_json::from_str(&raw).unwrap();
    assert!(parsed.get("botToken").is_none());
    assert_eq!(parsed["botTokenProtected"]["scheme"], "windows-dpapi");
    assert!(!parsed["botTokenProtected"]["ciphertext"].as_str().unwrap_or("").is_empty());

    // Reopen from disk in a fresh TelegramState and verify real DPAPI decryption.
    let reopened = TelegramState::new(&dir.path);
    let reopened_status = reopened.status(now_ms()).unwrap();
    assert!(reopened_status.configured);
    assert!(reopened_status.enabled);
    assert_eq!(reopened_status.masked_token.as_deref(), Some("999000111:***"));
    assert!(reopened_status.last_error.is_none());

    let snap = reopened.poll_snapshot().unwrap().expect("active poll snapshot");
    assert_eq!(snap.bot_token, SYNTH_TOKEN_A);
}

#[cfg(windows)]
#[test]
fn windows_dpapi_migrates_legacy_plaintext_config_preserving_all_state() {
    let dir = TempDir::new("dpapi-migrate");
    let store_path = dir.path.join("telegram-bridge.json");
    fs::write(&store_path, legacy_plaintext_json(SYNTH_TOKEN_A)).unwrap();

    let state = TelegramState::new(&dir.path);
    let status = state.status(now_ms()).unwrap();
    assert!(status.configured);
    assert!(status.enabled);
    assert_eq!(status.masked_token.as_deref(), Some("999000111:***"));
    assert_eq!(status.default_chat_id, Some(4242));
    assert_eq!(status.paired_chats.len(), 1);
    assert_eq!(status.paired_chats[0].chat_id, 4242);
    assert_eq!(status.bindings.len(), 1);
    assert_eq!(status.bindings[0].thread_id, "dth_legacy_1");

    // Plaintext must now be replaced atomically on disk with DPAPI ciphertext.
    let migrated_raw = fs::read_to_string(&store_path).unwrap();
    assert!(!migrated_raw.contains(SYNTH_TOKEN_A));
    let parsed: Value = serde_json::from_str(&migrated_raw).unwrap();
    assert!(parsed.get("botToken").is_none());
    assert_eq!(parsed["botTokenProtected"]["scheme"], "windows-dpapi");
    assert_eq!(parsed["lastUpdateId"], 77);

    // Reopen again to confirm migrated DPAPI record loads cleanly.
    let reopened = TelegramState::new(&dir.path);
    let snap = reopened.poll_snapshot().unwrap().expect("migrated poll snapshot");
    assert_eq!(snap.bot_token, SYNTH_TOKEN_A);
    assert_eq!(snap.last_update_id, Some(77));
}

#[cfg(windows)]
#[test]
fn windows_dpapi_undecryptable_ciphertext_fails_closed_without_data_loss_and_allows_recovery() {
    let dir = TempDir::new("dpapi-corrupt");
    let store_path = dir.path.join("telegram-bridge.json");
    let original = serde_json::to_vec(&json!({
        "version": 1,
        "botTokenProtected": {
            "scheme": "windows-dpapi",
            "ciphertext": "bm90LWEtdmFsaWQtZHBhcGktYmxvYg=="
        },
        "botId": 999000111,
        "botUsername": "cn_synth_bot",
        "enabled": true,
        "autoMirrorNewThreads": true,
        "defaultChatId": 4242,
        "pairedChats": [{
            "chatId": 4242,
            "chatType": "private",
            "title": "Synthetic Owner",
            "pairedByUserId": 4242,
            "pairedAt": 1700000000000u64
        }],
        "bindings": []
    }))
    .unwrap();
    fs::write(&store_path, &original).unwrap();

    let state = TelegramState::new(&dir.path);
    let status = state.status(now_ms()).unwrap();
    assert!(status.configured);
    assert!(!status.running);
    assert_eq!(status.masked_token.as_deref(), Some("999000111:***"));
    assert!(
        status.last_error.as_deref().is_some_and(|m| m.contains("Windows DPAPI")),
        "expected explicit DPAPI error, got {:?}",
        status.last_error
    );
    assert!(state.poll_snapshot().unwrap().is_none(), "locked token must not poll");

    // Non-token mutations must return explicit Secret error without touching disk.
    let err = state
        .update_config(
            ConfigUpdate {
                bot_token: None,
                enabled: Some(false),
                auto_mirror_new_threads: None,
                default_chat_id: None,
            },
            now_ms(),
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::Secret(ref m) if m.contains("Windows DPAPI")));
    assert!(matches!(state.issue_pairing_code(now_ms()), Err(StoreError::Secret(_))));
    assert_eq!(fs::read(&store_path).unwrap(), original, "locked store file must stay byte-for-byte untouched");

    // Replacing with a new verified token for the same bot recovers cleanly and keeps pairings.
    let recovered = state
        .update_config(
            ConfigUpdate {
                bot_token: Some((SYNTH_TOKEN_B.to_owned(), 999000111, Some("cn_synth_bot".to_owned()))),
                enabled: None,
                auto_mirror_new_threads: None,
                default_chat_id: None,
            },
            now_ms(),
        )
        .unwrap();
    assert!(recovered.last_error.is_none());
    assert_eq!(recovered.paired_chats.len(), 1);
    let snap = state.poll_snapshot().unwrap().expect("recovered poll snapshot");
    assert_eq!(snap.bot_token, SYNTH_TOKEN_B);
    assert!(!fs::read_to_string(&store_path).unwrap().contains(SYNTH_TOKEN_B));
}

#[test]
fn simulated_secret_store_failures_never_fallback_to_plaintext_or_lose_legacy_config() {
    let dir = TempDir::new("sim-fail-closed");
    let store_path = dir.path.join("telegram-bridge.json");
    let original_legacy = legacy_plaintext_json(SYNTH_TOKEN_A);
    fs::write(&store_path, &original_legacy).unwrap();

    let backend = Arc::new(SimulatedKeychain::default());
    backend.fail_protect.store(true, Ordering::SeqCst);

    // 1. Legacy migration failure returns explicit Secret error and keeps the file untouched.
    let state = TelegramState::with_secret_backend(&dir.path, backend.clone());
    let err = state.status(now_ms()).unwrap_err();
    assert!(matches!(err, StoreError::Secret(ref m) if m.contains("OSStatus -25308")));
    assert_eq!(fs::read(&store_path).unwrap(), original_legacy, "failed migration must not alter or delete file");
    assert_eq!(backend.count(), 0);

    // 2. Once OS store recovers, the next read migrates atomically with zero data loss.
    backend.fail_protect.store(false, Ordering::SeqCst);
    let migrated = state.status(now_ms()).unwrap();
    assert!(migrated.configured);
    assert_eq!(migrated.paired_chats.len(), 1);
    assert_eq!(migrated.bindings.len(), 1);
    assert_eq!(backend.count(), 1);
    let on_disk = fs::read_to_string(&store_path).unwrap();
    assert!(!on_disk.contains(SYNTH_TOKEN_A), "plaintext must be removed after migration");
    assert!(on_disk.contains("macos-keychain"));

    // 3. Reopening while OS store is locked enters Locked state without touching disk,
    //    rejects non-token mutations, and auto-unlocks once OS store is unlocked.
    backend.fail_unprotect.store(true, Ordering::SeqCst);
    let locked_bytes = fs::read(&store_path).unwrap();
    let reopened = TelegramState::with_secret_backend(&dir.path, backend.clone());
    let locked_status = reopened.status(now_ms()).unwrap();
    assert!(locked_status.configured);
    assert!(!locked_status.running);
    assert!(locked_status.last_error.as_deref().is_some_and(|m| m.contains("OSStatus -25308")));
    assert!(reopened.poll_snapshot().unwrap().is_none());
    assert!(matches!(reopened.issue_pairing_code(now_ms()), Err(StoreError::Secret(_))));
    assert_eq!(fs::read(&store_path).unwrap(), locked_bytes);

    backend.fail_unprotect.store(false, Ordering::SeqCst);
    let unlocked_status = reopened.status(now_ms()).unwrap();
    assert!(unlocked_status.last_error.is_none());
    assert_eq!(reopened.poll_snapshot().unwrap().unwrap().bot_token, SYNTH_TOKEN_A);

    // 4. Token rotation writes new key and deletes old key; failed protect leaves old token intact.
    backend.fail_protect.store(true, Ordering::SeqCst);
    let save_err = reopened
        .update_config(
            ConfigUpdate {
                bot_token: Some((SYNTH_TOKEN_B.to_owned(), 999000111, Some("cn_synth_bot".to_owned()))),
                enabled: None,
                auto_mirror_new_threads: None,
                default_chat_id: None,
            },
            now_ms(),
        )
        .unwrap_err();
    assert!(matches!(save_err, StoreError::Secret(_)));
    assert_eq!(reopened.poll_snapshot().unwrap().unwrap().bot_token, SYNTH_TOKEN_A);
    assert_eq!(fs::read(&store_path).unwrap(), locked_bytes);

    backend.fail_protect.store(false, Ordering::SeqCst);
    reopened
        .update_config(
            ConfigUpdate {
                bot_token: Some((SYNTH_TOKEN_B.to_owned(), 999000111, Some("cn_synth_bot".to_owned()))),
                enabled: None,
                auto_mirror_new_threads: None,
                default_chat_id: None,
            },
            now_ms(),
        )
        .unwrap();
    assert_eq!(backend.count(), 1, "previous external keychain entry must be deleted after rotation");
    assert_eq!(reopened.poll_snapshot().unwrap().unwrap().bot_token, SYNTH_TOKEN_B);

    // 5. delete_config removes both disk reference and external keychain entry.
    reopened.delete_config().unwrap();
    assert_eq!(backend.count(), 0);
    assert!(!reopened.status(now_ms()).unwrap().configured);
}

#[test]
fn foreign_scheme_and_dual_token_files_fail_closed_without_overwriting() {
    // Foreign scheme (e.g. macOS Keychain file opened on Windows/Linux, or DPAPI on macOS/Linux).
    let dir = TempDir::new("foreign-scheme");
    let store_path = dir.path.join("telegram-bridge.json");
    let foreign = if cfg!(target_os = "macos") {
        json!({
            "version": 1,
            "botTokenProtected": { "scheme": "windows-dpapi", "ciphertext": "ZmFrZQ==" },
            "botId": 999000111,
            "enabled": true
        })
    } else {
        json!({
            "version": 1,
            "botTokenProtected": {
                "scheme": "macos-keychain",
                "service": MACOS_KEYCHAIN_SERVICE,
                "account": "bot-token:foreign:1"
            },
            "botId": 999000111,
            "enabled": true
        })
    };
    let foreign_bytes = serde_json::to_vec(&foreign).unwrap();
    fs::write(&store_path, &foreign_bytes).unwrap();

    let state = TelegramState::new(&dir.path);
    let status = state.status(now_ms()).unwrap();
    assert!(status.configured);
    assert!(!status.running);
    assert!(status.last_error.as_deref().is_some_and(|m| m.contains("cannot be unlocked on")));
    assert_eq!(fs::read(&store_path).unwrap(), foreign_bytes);

    // Dual-field file (both botToken and botTokenProtected) must fail closed without rewriting.
    let dir2 = TempDir::new("dual-field");
    let store_path2 = dir2.path.join("telegram-bridge.json");
    let dual = serde_json::to_vec(&json!({
        "version": 1,
        "botToken": SYNTH_TOKEN_A,
        "botTokenProtected": { "scheme": "windows-dpapi", "ciphertext": "ZmFrZQ==" }
    }))
    .unwrap();
    fs::write(&store_path2, &dual).unwrap();

    let state2 = TelegramState::new(&dir2.path);
    assert!(matches!(state2.status(now_ms()), Err(StoreError::Io(_))));
    assert_eq!(fs::read(&store_path2).unwrap(), dual);
}

#[tokio::test]
async fn route_surfaces_explicit_503_on_secret_store_failure_without_leaking_token() {
    use axum::http::{Method, StatusCode as Status};
    use tokio_util::sync::CancellationToken;

    use super::tests::{VALID_TOKEN, call_tg_route, setup};
    use crate::auth::Principal;

    let h = setup("tg-secret-route").await;
    let principal = Principal(CancellationToken::new());
    let sim = Arc::new(SimulatedKeychain::default());
    sim.fail_protect.store(true, Ordering::SeqCst);
    h.app.telegram.set_test_secret_backend(sim.clone());

    // PUT /api/telegram/config fails explicitly with 503 and never leaks the submitted token.
    let (st, cc, body) = call_tg_route(
        &h.app,
        Method::PUT,
        "/api/telegram/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::SERVICE_UNAVAILABLE);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert!(body["error"].as_str().is_some_and(|m| m.contains("OSStatus -25308")));
    assert!(!body.to_string().contains(VALID_TOKEN));

    // Once OS store works, save succeeds and subsequent lock surfaces in status + blocks pairing.
    sim.fail_protect.store(false, Ordering::SeqCst);
    let (st, _, _) = call_tg_route(
        &h.app,
        Method::PUT,
        "/api/telegram/config",
        principal.clone(),
        false,
        Some(json!({ "botToken": VALID_TOKEN, "enabled": true })),
    )
    .await;
    assert_eq!(st, Status::OK);

    sim.fail_unprotect.store(true, Ordering::SeqCst);
    // Force reload from disk with the locked backend.
    h.app.telegram.set_test_secret_backend(sim.clone());

    let (st, _, status_body) =
        call_tg_route(&h.app, Method::GET, "/api/telegram/status", principal.clone(), false, None).await;
    assert_eq!(st, Status::OK);
    assert_eq!(status_body["configured"], true);
    assert_eq!(status_body["running"], false);
    assert!(status_body["lastError"].as_str().is_some_and(|m| m.contains("OSStatus -25308")));

    let (st, _, pair_err) =
        call_tg_route(&h.app, Method::POST, "/api/telegram/pairing", principal.clone(), false, None).await;
    assert_eq!(st, Status::SERVICE_UNAVAILABLE);
    assert!(pair_err["error"].as_str().is_some_and(|m| m.contains("OSStatus -25308")));

    // DELETE /api/telegram/config still allows explicit removal of a locked bot config.
    let (st, _, _) = call_tg_route(&h.app, Method::DELETE, "/api/telegram/config", principal, false, None).await;
    assert_eq!(st, Status::NO_CONTENT);
}

#[tokio::test]
async fn non_status_caller_unlock_wakes_poll_loop() {
    use std::time::Duration;

    let dir = TempDir::new("unlock-wake");
    let backend = Arc::new(SimulatedKeychain::default());
    let state = TelegramState::with_secret_backend(&dir.path, backend.clone());
    state
        .update_config(
            ConfigUpdate {
                bot_token: Some((SYNTH_TOKEN_A.to_owned(), 999000111, Some("cn_synth_bot".to_owned()))),
                enabled: Some(true),
                auto_mirror_new_threads: None,
                default_chat_id: None,
            },
            now_ms(),
        )
        .unwrap();

    // Reopen while OS store is locked and simulate poll_loop parking on `wake`.
    backend.fail_unprotect.store(true, Ordering::SeqCst);
    let reopened = TelegramState::with_secret_backend(&dir.path, backend.clone());
    let wake = reopened.wake.notified();
    tokio::pin!(wake);
    wake.as_mut().enable();
    assert!(reopened.poll_snapshot().unwrap().is_none());

    // Unlock OS store and trigger load_locked via a non-status() caller (e.g. outbound mirror check).
    backend.fail_unprotect.store(false, Ordering::SeqCst);
    assert!(!reopened.is_direct_message_mirrored("dth_1", "dmsg_1"));

    // The parked poll_loop waiter must be woken immediately without needing GET /status.
    tokio::time::timeout(Duration::from_secs(1), wake).await.expect("unlock via non-status caller must wake poll_loop");
    assert_eq!(reopened.poll_snapshot().unwrap().unwrap().bot_token, SYNTH_TOKEN_A);
}
