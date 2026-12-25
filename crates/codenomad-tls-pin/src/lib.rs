use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};

/// A pinned server: the lowercase hex SHA-256 of its leaf certificate in DER form and, once known,
/// that of the leaf's public key (SubjectPublicKeyInfo), which later certificates of the same key
/// match. Clones share what they learn. Equality and serialisation are the leaf's alone: store
/// [`TlsPin::key`] beside it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TlsPin {
    leaf: String,
    key: Arc<OnceLock<String>>,
}

fn sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl TryFrom<String> for TlsPin {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if !sha256_hex(&value) {
            return Err("invalid TLS certificate fingerprint");
        }
        Ok(Self {
            leaf: value,
            key: Arc::default(),
        })
    }
}

impl From<TlsPin> for String {
    fn from(pin: TlsPin) -> Self {
        pin.leaf
    }
}

impl PartialEq for TlsPin {
    fn eq(&self, other: &Self) -> bool {
        self.leaf == other.leaf
    }
}

impl Eq for TlsPin {}

impl TlsPin {
    pub fn as_str(&self) -> &str {
        &self.leaf
    }

    pub fn key(&self) -> Option<&str> {
        self.key.get().map(String::as_str)
    }

    /// Records the public key read from a verified leaf, a pairing link or this device's own
    /// storage. The first one stays; anything but a SHA-256 is ignored.
    pub fn learn(&self, key: &str) {
        if sha256_hex(key) {
            let _ = self.key.set(key.to_owned());
        }
    }
}

pub const PAIRING_PIN_SEPARATOR: &str = "&tlsPin=";

/// The link's query parameter naming the server's public key. Outside the fragment, which older
/// applications read whole.
pub const PAIRING_KEY_PARAMETER: &str = "tlsKey";

/// `url#fragment` carrying the server's public key; unchanged without one.
pub fn keyed_link(url: &str, key: Option<&str>) -> String {
    match key.filter(|key| sha256_hex(key)) {
        Some(key) => url.replacen('#', &format!("?{PAIRING_KEY_PARAMETER}={key}#"), 1),
        None => url.to_owned(),
    }
}

/// Split a bare pairing code and its optional pin. Malformed pins never become unpinned links.
pub fn pairing_fragment(fragment: &str) -> Option<(&str, Option<TlsPin>)> {
    match fragment.split_once(PAIRING_PIN_SEPARATOR) {
        Some((code, pin)) if !code.contains(['&', '=']) => {
            Some((code, Some(pin.to_owned().try_into().ok()?)))
        }
        None => Some((fragment, None)),
        _ => None,
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::{is_pin_mismatch, key_of};
