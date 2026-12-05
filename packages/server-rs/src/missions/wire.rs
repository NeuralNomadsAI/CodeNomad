//! Shared Missions wire helpers: canonical JSON, HMAC-SHA256 signing,
//! UTF-8/UTF-16 sizing, location comparison, and strict query parsing.
use hmac::{Hmac, Mac};
use serde_json::{Map, Value};
use sha2::Sha256;

pub(crate) const SAFE: u64 = 9_007_199_254_740_991;
pub(crate) const PANEL_PAGE_BYTES: usize = 64 * 1024;
pub(crate) const PANEL_REQUEST_BYTES: usize = 16 * 1024;

/// `canonicalAuthority`: sorted keys (UTF-16 order) at every depth, JSON.stringify scalars.
pub(crate) fn canonical(v: &Value) -> String {
    fn visit(v: &Value, out: &mut String) {
        match v {
            Value::Object(o) => {
                let mut keys: Vec<&String> = o.keys().collect();
                keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
                out.push('{');
                for (i, k) in keys.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&serde_json::to_string(k).unwrap_or_default());
                    out.push(':');
                    visit(&o[*k], out);
                }
                out.push('}');
            }
            Value::Array(a) => {
                out.push('[');
                for (i, x) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    visit(x, out);
                }
                out.push(']');
            }
            other => out.push_str(&serde_json::to_string(other).unwrap_or_default()),
        }
    }
    let mut out = String::new();
    visit(v, &mut out);
    out
}

/// HMAC-SHA256 over the canonical JSON encoding.
pub(crate) fn sign(v: &Value, key: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("HMAC key");
    mac.update(canonical(v).as_bytes());
    format!("{:x}", mac.finalize().into_bytes())
}

/// `missionPanelBytes`: UTF-8 bytes of the JSON encoding.
pub(crate) fn bytes(v: &Value) -> usize {
    serde_json::to_string(v).map_or(usize::MAX, |s| s.len())
}

/// JavaScript `.length` (UTF-16 code units).
pub(crate) fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `sameLocation`: exact directory match without a remote workspaceID.
pub(crate) fn same_location(a: &Value, directory: &str) -> bool {
    a["directory"] == directory && a.get("workspaceID").is_none()
}

/// Strict query parser: percent-decodes keys and values, refusing duplicate keys or invalid UTF-8.
pub(crate) fn query(raw: Option<&str>) -> Option<Map<String, Value>> {
    let mut out = Map::new();
    for part in raw.unwrap_or_default().split('&').filter(|p| !p.is_empty()) {
        let (k, v) = part.split_once('=').unwrap_or((part, ""));
        let decode = |s: &str| {
            percent_encoding::percent_decode_str(&s.replace('+', " "))
                .decode_utf8()
                .ok()
                .map(|s| s.into_owned())
        };
        let (k, v) = (decode(k)?, decode(v)?);
        if out.insert(k, Value::String(v)).is_some() {
            return None;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn canonical_sorts_nested_keys_and_sign_matches_hmac() {
        let value = json!({"b": 1, "a": {"z": true, "m": [2, 1]}});
        assert_eq!(canonical(&value), r#"{"a":{"m":[2,1],"z":true},"b":1}"#);
        let sig = sign(&value, "secret");
        assert_eq!(sig.len(), 64);
        assert_eq!(sig, sign(&json!({"a": {"m": [2, 1], "z": true}, "b": 1}), "secret"));
    }

    #[test]
    fn query_decodes_and_rejects_duplicates() {
        let parsed = query(Some("directory=%2Ftmp%2Fa+b&taskMode=native")).unwrap();
        assert_eq!(parsed["directory"], "/tmp/a b");
        assert_eq!(parsed["taskMode"], "native");
        assert!(query(Some("a=1&a=2")).is_none());
    }
}
