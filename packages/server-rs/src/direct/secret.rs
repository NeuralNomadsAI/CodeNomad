//! Shared OS-protected credential storage for native Direct-channel bridges
//! (Telegram, Discord, Slack, and future messaging bridges).
//!
//! - **Windows**: Current-User DPAPI (`CryptProtectData` / `CryptUnprotectData` with
//!   `CRYPTPROTECT_UI_FORBIDDEN` and bridge-scoped domain entropy). Ciphertext is stored
//!   in the bridge JSON store; no plaintext secret is written to disk.
//! - **macOS**: User login Keychain (`kSecClassGenericPassword` via `security-framework`).
//!   Only the `(service, account)` reference is stored in JSON; no plaintext secret is
//!   written to disk.
//! - **Linux / other Unix**: No universal headless OS keystore is bundled in standalone
//!   `server-rs`; tokens remain in owner-only `0600` storage inside the `0700` private data
//!   directory, while foreign DPAPI/Keychain records fail closed without being overwritten.
use std::path::Path;

use serde::{Deserialize, Serialize};

#[cfg(target_os = "macos")]
use sha2::{Digest, Sha256};

#[cfg(windows)]
const MAX_DPAPI_CIPHERTEXT_B64: usize = 64 * 1024;

/// Platform-scoped credential parameters binding each bridge token to its own DPAPI entropy,
/// macOS Keychain service/account namespace, display label, and format validator.
#[derive(Clone, Copy)]
#[allow(dead_code)] // Each OS target reads only its own credential-store fields.
pub struct SecretScope {
    pub dpapi_entropy: &'static [u8],
    pub macos_service: &'static str,
    pub account_prefix: &'static str,
    pub token_label: &'static str,
    pub validate: fn(&str) -> Result<String, &'static str>,
}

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
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    Protect(String),
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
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

pub trait ScopedSecretBackend: Send + Sync {
    /// Returns `true` when this platform/backend protects tokens through an OS credential store
    /// and forbids writing plaintext secrets to disk.
    fn uses_os_protection(&self) -> bool;

    /// Protects a validated secret and returns the persisted descriptor.
    fn protect(&self, scope: &SecretScope, data_dir: &Path, plaintext: &str) -> Result<ProtectedToken, SecretError>;

    /// Unprotects a stored descriptor and returns the validated plaintext secret.
    fn unprotect(&self, scope: &SecretScope, protected: &ProtectedToken) -> Result<String, SecretError>;

    /// Removes any external OS credential entry referenced by `protected` (idempotent).
    fn delete(&self, scope: &SecretScope, protected: &ProtectedToken) -> Result<(), SecretError>;
}

pub struct SystemScopedSecretBackend;

impl ScopedSecretBackend for SystemScopedSecretBackend {
    fn uses_os_protection(&self) -> bool {
        cfg!(any(windows, target_os = "macos"))
    }

    fn protect(&self, scope: &SecretScope, data_dir: &Path, plaintext: &str) -> Result<ProtectedToken, SecretError> {
        #[cfg(windows)]
        {
            let _ = data_dir;
            windows_dpapi::protect(scope, plaintext)
        }
        #[cfg(target_os = "macos")]
        {
            macos_keychain::protect(scope, data_dir, plaintext)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = (scope, data_dir, plaintext);
            Err(SecretError::UnsupportedScheme(
                "System credential store protection is not implemented on this platform".to_owned(),
            ))
        }
    }

    fn unprotect(&self, scope: &SecretScope, protected: &ProtectedToken) -> Result<String, SecretError> {
        let label = scope.token_label;
        #[cfg(windows)]
        {
            match protected {
                ProtectedToken::WindowsDpapi { ciphertext } => windows_dpapi::unprotect(scope, ciphertext),
                ProtectedToken::MacosKeychain { .. } => Err(SecretError::UnsupportedScheme(format!(
                    "Stored {label} uses macOS Keychain and cannot be unlocked on Windows. Replace the token or remove the bot configuration."
                ))),
            }
        }
        #[cfg(target_os = "macos")]
        {
            match protected {
                ProtectedToken::MacosKeychain { service, account } => {
                    macos_keychain::unprotect(scope, service, account)
                }
                ProtectedToken::WindowsDpapi { .. } => Err(SecretError::UnsupportedScheme(format!(
                    "Stored {label} uses Windows DPAPI and cannot be unlocked on macOS. Replace the token or remove the bot configuration."
                ))),
            }
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let scheme = match protected {
                ProtectedToken::WindowsDpapi { .. } => "Windows DPAPI",
                ProtectedToken::MacosKeychain { .. } => "macOS Keychain",
            };
            Err(SecretError::UnsupportedScheme(format!(
                "Stored {label} uses {scheme} and cannot be unlocked on this platform. Replace the token or remove the bot configuration."
            )))
        }
    }

    fn delete(&self, scope: &SecretScope, protected: &ProtectedToken) -> Result<(), SecretError> {
        #[cfg(target_os = "macos")]
        {
            if let ProtectedToken::MacosKeychain { service, account } = protected {
                return macos_keychain::delete(scope, service, account);
            }
        }
        let _ = (scope, protected);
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
    use super::{MAX_DPAPI_CIPHERTEXT_B64, ProtectedToken, SecretError, SecretScope, zeroize_bytes};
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

    pub(super) fn protect(scope: &SecretScope, plaintext: &str) -> Result<ProtectedToken, SecretError> {
        let label = scope.token_label;
        let bytes = plaintext.as_bytes();
        let cb_data =
            u32::try_from(bytes.len()).map_err(|_| SecretError::Protect(format!("{label} is too large to protect")))?;
        let in_blob = CRYPT_INTEGER_BLOB { cbData: cb_data, pbData: bytes.as_ptr() as *mut u8 };
        let entropy_blob = CRYPT_INTEGER_BLOB {
            cbData: scope.dpapi_entropy.len() as u32,
            pbData: scope.dpapi_entropy.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };

        // SAFETY: `in_blob` and `entropy_blob` point to valid read-only byte slices for the
        // duration of `CryptProtectData`; Win32 allocates `out_blob.pbData` via `LocalAlloc`,
        // released by `DpapiBuffer` on drop.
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
                "Windows DPAPI failed to protect the {label} (error {code}). The token was not saved."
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
        Ok(ProtectedToken::WindowsDpapi { ciphertext })
    }

    pub(super) fn unprotect(scope: &SecretScope, ciphertext_b64: &str) -> Result<String, SecretError> {
        let label = scope.token_label;
        if ciphertext_b64.is_empty() || ciphertext_b64.len() > MAX_DPAPI_CIPHERTEXT_B64 {
            return Err(SecretError::Unprotect(format!(
                "Stored Windows DPAPI {label} payload is malformed. Replace the token or remove the bot configuration."
            )));
        }
        let cipher = STANDARD.decode(ciphertext_b64).map_err(|_| {
            SecretError::Unprotect(format!(
                "Stored Windows DPAPI {label} payload is not valid base64. Replace the token or remove the bot configuration."
            ))
        })?;
        let cb_in = u32::try_from(cipher.len()).map_err(|_| {
            SecretError::Unprotect(format!(
                "Stored Windows DPAPI {label} payload is too large. Replace the token or remove the bot configuration."
            ))
        })?;
        let in_blob = CRYPT_INTEGER_BLOB { cbData: cb_in, pbData: cipher.as_ptr() as *mut u8 };
        let entropy_blob = CRYPT_INTEGER_BLOB {
            cbData: scope.dpapi_entropy.len() as u32,
            pbData: scope.dpapi_entropy.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };

        // SAFETY: `in_blob` and `entropy_blob` reference live byte slices; `out_blob.pbData` is
        // allocated by Win32 and owned by `DpapiBuffer` which zeroes before `LocalFree`.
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
                "Windows DPAPI could not decrypt the stored {label} (error {code}). Replace the token or remove the bot configuration."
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
                return Err(SecretError::Unprotect(format!(
                    "Decrypted {label} is not valid UTF-8. Replace the token or remove the bot configuration."
                )));
            }
        };
        match (scope.validate)(&text) {
            Ok(valid) => {
                let mut raw = text.into_bytes();
                zeroize_bytes(&mut raw);
                Ok(valid)
            }
            Err(_) => {
                let mut raw = text.into_bytes();
                zeroize_bytes(&mut raw);
                Err(SecretError::Unprotect(format!(
                    "Decrypted {label} is malformed. Replace the token or remove the bot configuration."
                )))
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod macos_keychain {
    use super::{Digest, Path, ProtectedToken, SecretError, SecretScope, Sha256, zeroize_bytes};
    use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

    const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
    const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;

    fn validate_ref(scope: &SecretScope, service: &str, account: &str) -> Result<(), SecretError> {
        let label = scope.token_label;
        if service != scope.macos_service
            || !account.starts_with(scope.account_prefix)
            || account.len() > 128
            || !account.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(SecretError::Unprotect(format!(
                "Stored macOS Keychain {label} reference is invalid. Replace the token or remove the bot configuration."
            )));
        }
        Ok(())
    }

    fn account_for(scope: &SecretScope, data_dir: &Path) -> String {
        let canonical = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
        let digest = Sha256::digest(canonical.to_string_lossy().as_bytes());
        let mut prefix = String::with_capacity(12);
        for b in &digest[..6] {
            use std::fmt::Write;
            let _ = write!(&mut prefix, "{b:02x}");
        }
        format!("{}{prefix}:{}", scope.account_prefix, uuid::Uuid::new_v4().simple())
    }

    pub(super) fn protect(
        scope: &SecretScope,
        data_dir: &Path,
        plaintext: &str,
    ) -> Result<ProtectedToken, SecretError> {
        let label = scope.token_label;
        let account = account_for(scope, data_dir);
        set_generic_password(scope.macos_service, &account, plaintext.as_bytes()).map_err(|err| {
            let code = err.code();
            if code == ERR_SEC_INTERACTION_NOT_ALLOWED {
                SecretError::Protect(
                    "macOS Keychain is locked or unavailable in this session (OSStatus -25308). Unlock the login keychain and retry."
                        .to_owned(),
                )
            } else {
                SecretError::Protect(format!(
                    "macOS Keychain failed to save the {label} (OSStatus {code}). The token was not saved."
                ))
            }
        })?;
        Ok(ProtectedToken::MacosKeychain { service: scope.macos_service.to_owned(), account })
    }

    pub(super) fn unprotect(scope: &SecretScope, service: &str, account: &str) -> Result<String, SecretError> {
        let label = scope.token_label;
        validate_ref(scope, service, account)?;
        let bytes = get_generic_password(service, account).map_err(|err| {
            let code = err.code();
            if code == ERR_SEC_INTERACTION_NOT_ALLOWED {
                SecretError::Unprotect(
                    "macOS Keychain is locked or unavailable in this session (OSStatus -25308). Unlock the login keychain and refresh."
                        .to_owned(),
                )
            } else if code == ERR_SEC_ITEM_NOT_FOUND {
                SecretError::Unprotect(format!(
                    "Stored {label} was not found in macOS Keychain. Replace the token or remove the bot configuration."
                ))
            } else {
                SecretError::Unprotect(format!(
                    "macOS Keychain could not unlock the stored {label} (OSStatus {code}). Replace the token or remove the bot configuration."
                ))
            }
        })?;
        let text = match String::from_utf8(bytes) {
            Ok(s) => s,
            Err(err) => {
                let mut raw = err.into_bytes();
                zeroize_bytes(&mut raw);
                return Err(SecretError::Unprotect(format!(
                    "{label} in macOS Keychain is not valid UTF-8. Replace the token or remove the bot configuration."
                )));
            }
        };
        match (scope.validate)(&text) {
            Ok(valid) => {
                let mut raw = text.into_bytes();
                zeroize_bytes(&mut raw);
                Ok(valid)
            }
            Err(_) => {
                let mut raw = text.into_bytes();
                zeroize_bytes(&mut raw);
                Err(SecretError::Unprotect(format!(
                    "{label} in macOS Keychain is malformed. Replace the token or remove the bot configuration."
                )))
            }
        }
    }

    pub(super) fn delete(scope: &SecretScope, service: &str, account: &str) -> Result<(), SecretError> {
        let label = scope.token_label;
        validate_ref(scope, service, account)?;
        match delete_generic_password(service, account) {
            Ok(()) => Ok(()),
            Err(err) if err.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
            Err(err) => Err(SecretError::Delete(format!(
                "macOS Keychain failed to remove the {label} (OSStatus {}).",
                err.code()
            ))),
        }
    }
}
