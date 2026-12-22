//! OS-protected credential storage for the native Telegram bot token.
//!
//! - **Windows**: Current-User DPAPI (`CryptProtectData` / `CryptUnprotectData` with
//!   `CRYPTPROTECT_UI_FORBIDDEN` and CodeNomad-scoped entropy). Ciphertext is stored in
//!   `telegram-bridge.json`; no plaintext bot token is written to disk.
//! - **macOS**: User login Keychain (`kSecClassGenericPassword` via `security-framework`).
//!   Only the `(service, account)` reference is stored in `telegram-bridge.json`; no plaintext
//!   bot token is written to disk.
//! - **Linux / other Unix**: No universal headless OS keystore is bundled in standalone
//!   `server-rs`; tokens remain in owner-only `0600` storage inside the `0700` private data
//!   directory, while foreign DPAPI/Keychain records fail closed without being overwritten.
use std::path::Path;

use serde::{Deserialize, Serialize};

#[cfg(target_os = "macos")]
use sha2::{Digest, Sha256};

#[cfg(any(windows, target_os = "macos"))]
use super::model::validate_bot_token;

#[cfg(windows)]
const DPAPI_ENTROPY: &[u8] = b"codenomad.telegram.bot-token.v1";
#[cfg(windows)]
const MAX_DPAPI_CIPHERTEXT_B64: usize = 64 * 1024;

#[cfg(any(target_os = "macos", test))]
pub const MACOS_KEYCHAIN_SERVICE: &str = "ai.neuralnomads.codenomad.telegram";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scheme", rename_all = "kebab-case")]
pub enum ProtectedToken {
    /// Windows Current-User DPAPI ciphertext (standard base64).
    WindowsDpapi { ciphertext: String },
    /// macOS login Keychain generic-password reference (secret stored in Keychain, never JSON).
    MacosKeychain { service: String, account: String },
}

/// Sanitized credential-store error. Never includes secret token bytes or raw ciphertext.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretError {
    Protect(String),
    Unprotect(String),
    #[cfg(target_os = "macos")]
    Delete(String),
    UnsupportedScheme(String),
}

impl SecretError {
    pub fn message(&self) -> &str {
        match self {
            Self::Protect(m) | Self::Unprotect(m) | Self::UnsupportedScheme(m) => m.as_str(),
            #[cfg(target_os = "macos")]
            Self::Delete(m) => m.as_str(),
        }
    }
}

pub trait SecretBackend: Send + Sync {
    /// Returns `true` when this platform/backend protects tokens through an OS credential store
    /// and forbids writing plaintext `botToken` values to `telegram-bridge.json`.
    fn uses_os_protection(&self) -> bool;

    /// Protects a validated bot token and returns the persisted descriptor.
    fn protect(&self, data_dir: &Path, plaintext: &str) -> Result<ProtectedToken, SecretError>;

    /// Unprotects a stored descriptor and returns the validated plaintext bot token.
    fn unprotect(&self, protected: &ProtectedToken) -> Result<String, SecretError>;

    /// Removes any external OS credential entry referenced by `protected` (idempotent).
    fn delete(&self, protected: &ProtectedToken) -> Result<(), SecretError>;
}

pub struct SystemSecretBackend;

impl SecretBackend for SystemSecretBackend {
    fn uses_os_protection(&self) -> bool {
        cfg!(any(windows, target_os = "macos"))
    }

    fn protect(&self, data_dir: &Path, plaintext: &str) -> Result<ProtectedToken, SecretError> {
        #[cfg(windows)]
        {
            let _ = data_dir;
            windows_dpapi::protect(plaintext)
        }
        #[cfg(target_os = "macos")]
        {
            macos_keychain::protect(data_dir, plaintext)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = (data_dir, plaintext);
            Err(SecretError::UnsupportedScheme(
                "System credential store protection is not implemented on this platform".to_owned(),
            ))
        }
    }

    fn unprotect(&self, protected: &ProtectedToken) -> Result<String, SecretError> {
        #[cfg(windows)]
        {
            match protected {
                ProtectedToken::WindowsDpapi { ciphertext } => windows_dpapi::unprotect(ciphertext),
                ProtectedToken::MacosKeychain { .. } => Err(SecretError::UnsupportedScheme(
                    "Stored Telegram bot token uses macOS Keychain and cannot be unlocked on Windows. Replace the token or remove the bot configuration."
                        .to_owned(),
                )),
            }
        }
        #[cfg(target_os = "macos")]
        {
            match protected {
                ProtectedToken::MacosKeychain { service, account } => macos_keychain::unprotect(service, account),
                ProtectedToken::WindowsDpapi { .. } => Err(SecretError::UnsupportedScheme(
                    "Stored Telegram bot token uses Windows DPAPI and cannot be unlocked on macOS. Replace the token or remove the bot configuration."
                        .to_owned(),
                )),
            }
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let label = match protected {
                ProtectedToken::WindowsDpapi { .. } => "Windows DPAPI",
                ProtectedToken::MacosKeychain { .. } => "macOS Keychain",
            };
            Err(SecretError::UnsupportedScheme(format!(
                "Stored Telegram bot token uses {label} and cannot be unlocked on this platform. Replace the token or remove the bot configuration."
            )))
        }
    }

    fn delete(&self, protected: &ProtectedToken) -> Result<(), SecretError> {
        #[cfg(target_os = "macos")]
        {
            if let ProtectedToken::MacosKeychain { service, account } = protected {
                return macos_keychain::delete(service, account);
            }
        }
        let _ = protected;
        Ok(())
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        // SAFETY: `b` is a valid mutable reference to an initialized byte.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

#[cfg(windows)]
mod windows_dpapi {
    use super::{
        DPAPI_ENTROPY, MAX_DPAPI_CIPHERTEXT_B64, ProtectedToken, SecretError, validate_bot_token, zeroize_bytes,
    };
    use base64::{Engine, engine::general_purpose::STANDARD};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData},
    };

    struct DpapiBuffer {
        ptr: *mut u8,
        len: usize,
        zero_on_drop: bool,
    }

    impl DpapiBuffer {
        fn as_slice(&self) -> &[u8] {
            if self.ptr.is_null() || self.len == 0 {
                &[]
            } else {
                // SAFETY: `self.ptr` was allocated by Win32 DPAPI with `self.len` readable bytes.
                unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
            }
        }
    }

    impl Drop for DpapiBuffer {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                // SAFETY: `self.ptr` was allocated by Win32 DPAPI via `LocalAlloc` with `self.len` bytes.
                unsafe {
                    if self.zero_on_drop && self.len > 0 {
                        zeroize_bytes(std::slice::from_raw_parts_mut(self.ptr, self.len));
                    }
                    LocalFree(self.ptr as _);
                }
            }
        }
    }

    pub(super) fn protect(plaintext: &str) -> Result<ProtectedToken, SecretError> {
        let raw = plaintext.as_bytes();
        let cb_in = u32::try_from(raw.len())
            .map_err(|_| SecretError::Protect("Telegram bot token exceeds Windows DPAPI size limit".to_owned()))?;
        let mut in_blob = CRYPT_INTEGER_BLOB { cbData: cb_in, pbData: raw.as_ptr() as *mut u8 };
        let mut entropy_blob =
            CRYPT_INTEGER_BLOB { cbData: DPAPI_ENTROPY.len() as u32, pbData: DPAPI_ENTROPY.as_ptr() as *mut u8 };
        let mut out_blob = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };

        // SAFETY: `in_blob` and `entropy_blob` point to valid immutable byte slices for the
        // duration of `CryptProtectData`; Win32 allocates `out_blob.pbData` via `LocalAlloc`,
        // which we release immediately via `LocalFree` after copying.
        let ok = unsafe {
            CryptProtectData(
                &in_blob,
                std::ptr::null(),
                &entropy_blob,
                std::ptr::null_mut(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 {
            let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            return Err(SecretError::Protect(format!(
                "Windows DPAPI failed to protect the Telegram bot token (error {code}). The token was not saved."
            )));
        }
        let out_guard = DpapiBuffer { ptr: out_blob.pbData, len: out_blob.cbData as usize, zero_on_drop: false };
        let ciphertext = STANDARD.encode(out_guard.as_slice());
        drop(out_guard);
        if ciphertext.is_empty() {
            return Err(SecretError::Protect(
                "Windows DPAPI returned an empty protected payload. The token was not saved.".to_owned(),
            ));
        }
        // Keep `in_blob`/`entropy_blob` alive until after the FFI call.
        let _ = (&mut in_blob, &mut entropy_blob);
        Ok(ProtectedToken::WindowsDpapi { ciphertext })
    }

    pub(super) fn unprotect(ciphertext_b64: &str) -> Result<String, SecretError> {
        if ciphertext_b64.is_empty() || ciphertext_b64.len() > MAX_DPAPI_CIPHERTEXT_B64 {
            return Err(SecretError::Unprotect(
                "Stored Windows DPAPI Telegram token payload is malformed. Replace the token or remove the bot configuration."
                    .to_owned(),
            ));
        }
        let cipher = STANDARD.decode(ciphertext_b64).map_err(|_| {
            SecretError::Unprotect(
                "Stored Windows DPAPI Telegram token payload is not valid base64. Replace the token or remove the bot configuration."
                    .to_owned(),
            )
        })?;
        let cb_in = u32::try_from(cipher.len()).map_err(|_| {
            SecretError::Unprotect(
                "Stored Windows DPAPI Telegram token payload is too large. Replace the token or remove the bot configuration."
                    .to_owned(),
            )
        })?;
        let in_blob = CRYPT_INTEGER_BLOB { cbData: cb_in, pbData: cipher.as_ptr() as *mut u8 };
        let entropy_blob =
            CRYPT_INTEGER_BLOB { cbData: DPAPI_ENTROPY.len() as u32, pbData: DPAPI_ENTROPY.as_ptr() as *mut u8 };
        let mut out_blob = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };

        // SAFETY: `in_blob` and `entropy_blob` reference live byte slices; `out_blob.pbData` is
        // allocated by Win32 and owned by `DpapiBuffer` which zeros before `LocalFree`.
        let ok = unsafe {
            CryptUnprotectData(
                &in_blob,
                std::ptr::null_mut(),
                &entropy_blob,
                std::ptr::null_mut(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 {
            let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            return Err(SecretError::Unprotect(format!(
                "Windows DPAPI could not decrypt the stored Telegram bot token (error {code}). Replace the token or remove the bot configuration."
            )));
        }
        let out_guard = DpapiBuffer { ptr: out_blob.pbData, len: out_blob.cbData as usize, zero_on_drop: true };
        let bytes = out_guard.as_slice().to_vec();
        drop(out_guard);
        let text = match String::from_utf8(bytes) {
            Ok(s) => s,
            Err(err) => {
                let mut raw = err.into_bytes();
                zeroize_bytes(&mut raw);
                return Err(SecretError::Unprotect(
                    "Decrypted Telegram bot token is not valid UTF-8. Replace the token or remove the bot configuration."
                        .to_owned(),
                ));
            }
        };
        match validate_bot_token(&text) {
            Ok(valid) => {
                let mut raw = text.into_bytes();
                zeroize_bytes(&mut raw);
                Ok(valid)
            }
            Err(_) => {
                let mut raw = text.into_bytes();
                zeroize_bytes(&mut raw);
                Err(SecretError::Unprotect(
                    "Decrypted Telegram bot token is malformed. Replace the token or remove the bot configuration."
                        .to_owned(),
                ))
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod macos_keychain {
    use super::{
        Digest, MACOS_KEYCHAIN_SERVICE, Path, ProtectedToken, SecretError, Sha256, validate_bot_token, zeroize_bytes,
    };
    use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

    const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
    const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;

    fn validate_ref(service: &str, account: &str) -> Result<(), SecretError> {
        if service != MACOS_KEYCHAIN_SERVICE
            || !account.starts_with("bot-token:")
            || account.len() > 128
            || !account.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(SecretError::Unprotect(
                "Stored macOS Keychain Telegram token reference is invalid. Replace the token or remove the bot configuration."
                    .to_owned(),
            ));
        }
        Ok(())
    }

    fn account_for(data_dir: &Path) -> String {
        let canonical = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
        let digest = Sha256::digest(canonical.to_string_lossy().as_bytes());
        let mut prefix = String::with_capacity(12);
        for b in &digest[..6] {
            use std::fmt::Write;
            let _ = write!(&mut prefix, "{b:02x}");
        }
        format!("bot-token:{prefix}:{}", uuid::Uuid::new_v4().simple())
    }

    pub(super) fn protect(data_dir: &Path, plaintext: &str) -> Result<ProtectedToken, SecretError> {
        let account = account_for(data_dir);
        set_generic_password(MACOS_KEYCHAIN_SERVICE, &account, plaintext.as_bytes()).map_err(|err| {
            let code = err.code();
            if code == ERR_SEC_INTERACTION_NOT_ALLOWED {
                SecretError::Protect(
                    "macOS Keychain is locked or unavailable in this session (OSStatus -25308). Unlock the login keychain and retry."
                        .to_owned(),
                )
            } else {
                SecretError::Protect(format!(
                    "macOS Keychain failed to save the Telegram bot token (OSStatus {code}). The token was not saved."
                ))
            }
        })?;
        Ok(ProtectedToken::MacosKeychain { service: MACOS_KEYCHAIN_SERVICE.to_owned(), account })
    }

    pub(super) fn unprotect(service: &str, account: &str) -> Result<String, SecretError> {
        validate_ref(service, account)?;
        let bytes = get_generic_password(service, account).map_err(|err| {
            let code = err.code();
            if code == ERR_SEC_INTERACTION_NOT_ALLOWED {
                SecretError::Unprotect(
                    "macOS Keychain is locked or unavailable in this session (OSStatus -25308). Unlock the login keychain and refresh."
                        .to_owned(),
                )
            } else if code == ERR_SEC_ITEM_NOT_FOUND {
                SecretError::Unprotect(
                    "Stored Telegram bot token was not found in macOS Keychain. Replace the token or remove the bot configuration."
                        .to_owned(),
                )
            } else {
                SecretError::Unprotect(format!(
                    "macOS Keychain could not unlock the stored Telegram bot token (OSStatus {code}). Replace the token or remove the bot configuration."
                ))
            }
        })?;
        let text = match String::from_utf8(bytes) {
            Ok(s) => s,
            Err(err) => {
                let mut raw = err.into_bytes();
                zeroize_bytes(&mut raw);
                return Err(SecretError::Unprotect(
                    "Telegram bot token in macOS Keychain is not valid UTF-8. Replace the token or remove the bot configuration."
                        .to_owned(),
                ));
            }
        };
        match validate_bot_token(&text) {
            Ok(valid) => {
                let mut raw = text.into_bytes();
                zeroize_bytes(&mut raw);
                Ok(valid)
            }
            Err(_) => {
                let mut raw = text.into_bytes();
                zeroize_bytes(&mut raw);
                Err(SecretError::Unprotect(
                    "Telegram bot token in macOS Keychain is malformed. Replace the token or remove the bot configuration."
                        .to_owned(),
                ))
            }
        }
    }

    pub(super) fn delete(service: &str, account: &str) -> Result<(), SecretError> {
        validate_ref(service, account)?;
        match delete_generic_password(service, account) {
            Ok(()) => Ok(()),
            Err(err) if err.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
            Err(err) => Err(SecretError::Delete(format!(
                "macOS Keychain could not delete the Telegram bot token (OSStatus {}).",
                err.code()
            ))),
        }
    }
}
