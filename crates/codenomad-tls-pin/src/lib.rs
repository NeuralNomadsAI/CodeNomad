use serde::{Deserialize, Serialize};

/// Lowercase hex SHA-256 of the entire leaf certificate in DER form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct TlsPin(String);

impl TryFrom<String> for TlsPin {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() == 64
            && value
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            Ok(Self(value))
        } else {
            Err("invalid TLS certificate fingerprint")
        }
    }
}

impl TlsPin {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub const PAIRING_PIN_SEPARATOR: &str = "&tlsPin=";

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
pub use native::is_pin_mismatch;
