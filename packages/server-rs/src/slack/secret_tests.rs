//! Synthetic-token tests for dual OS-protected Slack credential storage (`xoxb-` & `xapp-`),
//! Windows DPAPI round-trip & scope isolation, fail-closed unlock errors, and rollback invariants.
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use serde_json::json;

use super::{
    model::now_ms,
    secret::{MACOS_KEYCHAIN_SERVICE, ProtectedToken, ScopedSecretBackend, SecretError},
    store::{ConfigUpdate, SlackState, StoreError, VerifiedBot},
};
use crate::direct::secret::SecretScope;

pub(super) const SYNTH_BOT_A: &str = "xoxb-synthetic-codenomad-test-bot-alpha";
pub(super) const SYNTH_BOT_B: &str = "xoxb-synthetic-codenomad-test-bot-bravo";
pub(super) const SYNTH_APP_A: &str = "xapp-synthetic-codenomad-test-app-alpha";
pub(super) const SYNTH_APP_B: &str = "xapp-synthetic-codenomad-test-app-bravo";

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("cn-sl-secret-{label}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Deterministic in-memory scoped credential store simulating OS keychain protection and failures
/// across all platforms without touching real system keychains.
#[derive(Default)]
pub(super) struct SimulatedScopedKeychain {
    entries: Mutex<HashMap<String, (String, String)>>,
    next_id: AtomicU64,
    fail_protect_prefix: Mutex<Option<&'static str>>,
    fail_unprotect: AtomicBool,
    deleted: Mutex<Vec<String>>,
}

impl SimulatedScopedKeychain {
    fn count(&self) -> usize {
        self.entries.lock().unwrap().len()
    }
}

impl ScopedSecretBackend for SimulatedScopedKeychain {
    fn uses_os_protection(&self) -> bool {
        true
    }

    fn protect(&self, scope: &SecretScope, _data_dir: &Path, plaintext: &str) -> Result<ProtectedToken, SecretError> {
        if self.fail_protect_prefix.lock().unwrap().is_some_and(|p| p == scope.account_prefix) {
            return Err(SecretError::Protect(format!("Simulated OS keychain locked for {}", scope.token_label)));
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let account = format!("{}sim:{id}", scope.account_prefix);
        self.entries.lock().unwrap().insert(account.clone(), (scope.account_prefix.to_owned(), plaintext.to_owned()));
        Ok(ProtectedToken::MacosKeychain { service: scope.macos_service.to_owned(), account })
    }

    fn unprotect(&self, scope: &SecretScope, protected: &ProtectedToken) -> Result<String, SecretError> {
        if self.fail_unprotect.load(Ordering::SeqCst) {
            return Err(SecretError::Unprotect("Simulated OS keychain locked (OSStatus -25308)".to_owned()));
        }
        match protected {
            ProtectedToken::MacosKeychain { service, account } => {
                if service != scope.macos_service || !account.starts_with(scope.account_prefix) {
                    return Err(SecretError::Unprotect("Simulated OS keychain scope mismatch".to_owned()));
                }
                let entries = self.entries.lock().unwrap();
                let Some((prefix, val)) = entries.get(account) else {
                    return Err(SecretError::Unprotect("Simulated OS keychain item missing".to_owned()));
                };
                if prefix != scope.account_prefix {
                    return Err(SecretError::Unprotect("Simulated OS keychain prefix mismatch".to_owned()));
                }
                Ok(val.clone())
            }
            ProtectedToken::WindowsDpapi { .. } => {
                Err(SecretError::UnsupportedScheme("Simulated backend does not support DPAPI".to_owned()))
            }
        }
    }

    fn delete(&self, _scope: &SecretScope, protected: &ProtectedToken) -> Result<(), SecretError> {
        if let ProtectedToken::MacosKeychain { account, .. } = protected {
            self.entries.lock().unwrap().remove(account);
            self.deleted.lock().unwrap().push(account.clone());
        }
        Ok(())
    }
}

fn verified_bot(token: &str) -> VerifiedBot {
    VerifiedBot {
        token: token.to_owned(),
        team_id: "T01234567".to_owned(),
        team_name: Some("Synth Team".to_owned()),
        bot_user_id: "U0BOT1234".to_owned(),
        bot_id: Some("B0BOT1234".to_owned()),
    }
}

#[test]
fn dual_tokens_are_os_protected_never_plaintext_on_disk_and_rolled_back_on_failure() {
    let dir = TempDir::new("dual-os");
    let keychain = Arc::new(SimulatedScopedKeychain::default());
    let state = SlackState::with_secret_backend(&dir.path, keychain.clone());

    // Fail protecting app_token -> bot_token entry created in step 1 must be rolled back!
    *keychain.fail_protect_prefix.lock().unwrap() = Some("app-token:");
    let err = state
        .update_config(
            ConfigUpdate {
                bot: Some(verified_bot(SYNTH_BOT_A)),
                app_token: Some(SYNTH_APP_A.to_owned()),
                enabled: Some(true),
                ..Default::default()
            },
            now_ms(),
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::Secret(_)));
    assert_eq!(keychain.count(), 0, "bot secret must be rolled back when app secret protection fails");

    // Allow both -> saved with zero plaintext on disk and separate scopes.
    *keychain.fail_protect_prefix.lock().unwrap() = None;
    let st = state
        .update_config(
            ConfigUpdate {
                bot: Some(verified_bot(SYNTH_BOT_A)),
                app_token: Some(SYNTH_APP_A.to_owned()),
                enabled: Some(true),
                ..Default::default()
            },
            now_ms(),
        )
        .unwrap();
    assert!(st.configured && st.enabled);
    assert_eq!(st.masked_bot_token.as_deref(), Some("xoxb-***"));
    assert_eq!(st.masked_app_token.as_deref(), Some("xapp-***"));
    assert_eq!(keychain.count(), 2);

    let disk = fs::read_to_string(dir.path.join("slack-bridge.json")).unwrap();
    assert!(!disk.contains(SYNTH_BOT_A), "plaintext bot token must never appear on disk");
    assert!(!disk.contains(SYNTH_APP_A), "plaintext app token must never appear on disk");
    assert!(disk.contains("botTokenProtected") && disk.contains("appTokenProtected"));

    // Reload with locked keychain -> fail closed without overwriting disk!
    keychain.fail_unprotect.store(true, Ordering::SeqCst);
    let reloaded = SlackState::with_secret_backend(&dir.path, keychain.clone());
    let locked_status = reloaded.status(now_ms()).unwrap();
    assert!(locked_status.configured);
    assert!(!locked_status.running);
    assert!(locked_status.last_error.is_some());
    assert!(reloaded.socket_snapshot().unwrap().is_none());
    assert_eq!(fs::read_to_string(dir.path.join("slack-bridge.json")).unwrap(), disk);

    // Unlocking recovers both tokens automatically.
    keychain.fail_unprotect.store(false, Ordering::SeqCst);
    let snap = reloaded.socket_snapshot().unwrap().expect("unlocked snapshot");
    assert_eq!(snap.bot_token, SYNTH_BOT_A);
    assert_eq!(snap.app_token, SYNTH_APP_A);

    // Rotating both tokens deletes previous keychain entries.
    reloaded
        .update_config(
            ConfigUpdate {
                bot: Some(verified_bot(SYNTH_BOT_B)),
                app_token: Some(SYNTH_APP_B.to_owned()),
                ..Default::default()
            },
            now_ms(),
        )
        .unwrap();
    assert_eq!(keychain.count(), 2);

    // Deleting config removes both protected entries.
    reloaded.delete_config().unwrap();
    assert_eq!(keychain.count(), 0);
}

#[test]
fn foreign_or_corrupt_protected_records_fail_closed_without_overwriting_disk() {
    let dir = TempDir::new("foreign");
    let keychain = Arc::new(SimulatedScopedKeychain::default());
    let foreign_json = serde_json::to_vec(&json!({
        "version": 1,
        "botTokenProtected": { "scheme": "windows-dpapi", "ciphertext": "Zm9yZWlnbg==" },
        "appTokenProtected": { "scheme": "macos-keychain", "service": MACOS_KEYCHAIN_SERVICE, "account": "app-token:missing" },
        "teamId": "T01234567",
        "botUserId": "U0BOT1234",
        "enabled": true,
        "autoMirrorNewThreads": false
    }))
    .unwrap();
    let file = dir.path.join("slack-bridge.json");
    fs::write(&file, &foreign_json).unwrap();

    let state = SlackState::with_secret_backend(&dir.path, keychain);
    let st = state.status(now_ms()).unwrap();
    assert!(st.configured);
    assert!(!st.running);
    assert!(st.last_error.is_some());
    assert_eq!(st.masked_bot_token.as_deref(), Some("xoxb-***"));
    assert_eq!(st.masked_app_token.as_deref(), Some("xapp-***"));
    assert!(state.socket_snapshot().unwrap().is_none());
    assert!(state.issue_pairing_code(now_ms()).is_err());
    // Disk bytes preserved intact!
    assert_eq!(fs::read(&file).unwrap(), foreign_json);
}

#[tokio::test]
async fn put_config_rejects_partial_or_metadata_on_locked_store_and_recovers_on_full_replacement() {
    use super::tests::{VALID_APP_TOKEN, VALID_BOT_TOKEN, call_slack_route, setup};
    use crate::auth_types::Principal;
    use axum::http::{Method, StatusCode as Status};
    use tokio_util::sync::CancellationToken;

    let h = setup("locked-recovery").await;
    let keychain = Arc::new(SimulatedScopedKeychain::default());
    let file = h.data_dir.join("slack-bridge.json");
    let foreign_json = serde_json::to_vec(&json!({
        "version": 1,
        "botTokenProtected": { "scheme": "windows-dpapi", "ciphertext": "Zm9yZWlnbg==" },
        "appTokenProtected": { "scheme": "macos-keychain", "service": MACOS_KEYCHAIN_SERVICE, "account": "app-token:missing" },
        "teamId": "T01234567",
        "botUserId": "U0BOT1234",
        "enabled": true,
        "autoMirrorNewThreads": false
    }))
    .unwrap();
    fs::create_dir_all(&h.data_dir).unwrap();
    fs::write(&file, &foreign_json).unwrap();
    h.app.slack.set_test_secret_backend(keychain.clone());

    // Metadata-only update fails closed with 503 before auth.test and keeps disk intact.
    let (status, _, _) = call_slack_route(
        &h.app,
        Method::PUT,
        "/api/slack/config",
        Principal(CancellationToken::new()),
        false,
        Some(json!({ "autoMirrorNewThreads": true })),
    )
    .await;
    assert_eq!(status, Status::SERVICE_UNAVAILABLE);
    assert_eq!(h.sl.auth_test_count.load(Ordering::SeqCst), 0);
    assert_eq!(fs::read(&file).unwrap(), foreign_json);

    // Replacing only one locked credential still fails closed with 503 before auth.test.
    let (status, _, _) = call_slack_route(
        &h.app,
        Method::PUT,
        "/api/slack/config",
        Principal(CancellationToken::new()),
        false,
        Some(json!({ "botToken": VALID_BOT_TOKEN })),
    )
    .await;
    assert_eq!(status, Status::SERVICE_UNAVAILABLE);
    assert_eq!(h.sl.auth_test_count.load(Ordering::SeqCst), 0);
    assert_eq!(fs::read(&file).unwrap(), foreign_json);

    // Supplying replacement credentials for both locked tokens succeeds and unlocks the store.
    let (status, _, body) = call_slack_route(
        &h.app,
        Method::PUT,
        "/api/slack/config",
        Principal(CancellationToken::new()),
        false,
        Some(json!({
            "botToken": VALID_BOT_TOKEN,
            "appToken": VALID_APP_TOKEN,
            "enabled": false
        })),
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["configured"], true);
    assert!(body["lastError"].is_null());
    assert_eq!(h.sl.auth_test_count.load(Ordering::SeqCst), 1);
    assert_eq!(h.sl.open_count.load(Ordering::SeqCst), 1);
    assert_eq!(keychain.count(), 2);
}

#[cfg(windows)]
#[test]
fn windows_dpapi_protects_both_slack_tokens_with_distinct_entropy() {
    use super::secret::{SLACK_APP_TOKEN_SCOPE, SLACK_BOT_TOKEN_SCOPE};
    use crate::direct::secret::SystemScopedSecretBackend;

    let dir = TempDir::new("win-dpapi");
    let backend = SystemScopedSecretBackend;
    assert!(backend.uses_os_protection());

    let bot_prot = backend.protect(&SLACK_BOT_TOKEN_SCOPE, &dir.path, SYNTH_BOT_A).unwrap();
    let app_prot = backend.protect(&SLACK_APP_TOKEN_SCOPE, &dir.path, SYNTH_APP_A).unwrap();

    assert_eq!(backend.unprotect(&SLACK_BOT_TOKEN_SCOPE, &bot_prot).unwrap(), SYNTH_BOT_A);
    assert_eq!(backend.unprotect(&SLACK_APP_TOKEN_SCOPE, &app_prot).unwrap(), SYNTH_APP_A);

    // Cross-scope decryption MUST fail closed due to distinct DPAPI entropy.
    assert!(backend.unprotect(&SLACK_APP_TOKEN_SCOPE, &bot_prot).is_err());
    assert!(backend.unprotect(&SLACK_BOT_TOKEN_SCOPE, &app_prot).is_err());

    // Store persistence via SystemScopedSecretBackend writes DPAPI ciphertexts, zero plaintext.
    let state = SlackState::new(&dir.path);
    state
        .update_config(
            ConfigUpdate {
                bot: Some(verified_bot(SYNTH_BOT_A)),
                app_token: Some(SYNTH_APP_A.to_owned()),
                enabled: Some(true),
                ..Default::default()
            },
            now_ms(),
        )
        .unwrap();
    let raw = fs::read_to_string(dir.path.join("slack-bridge.json")).unwrap();
    assert!(!raw.contains(SYNTH_BOT_A));
    assert!(!raw.contains(SYNTH_APP_A));
    assert!(raw.contains("windows-dpapi"));

    let reloaded = SlackState::new(&dir.path);
    let snap = reloaded.socket_snapshot().unwrap().unwrap();
    assert_eq!(snap.bot_token, SYNTH_BOT_A);
    assert_eq!(snap.app_token, SYNTH_APP_A);
}
