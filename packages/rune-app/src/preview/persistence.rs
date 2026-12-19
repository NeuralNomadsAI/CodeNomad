//! Bounded JSON persistence for per-session web preview navigation history.
use codenomad_client::previews::BrowserHistory;
use serde_json::{Map, Value, json};
use std::cmp::Reverse;

pub(crate) const MAX_BYTES: usize = crate::platform::storage::PREVIEW_HISTORY_BYTES;
const MAX_SESSIONS: usize = 64;
const MAX_SESSION_ID_LEN: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SavedSession {
    pub(crate) session_id: String,
    pub(crate) entries: Vec<String>,
    pub(crate) index: usize,
    pub(crate) updated_at: u64,
}

fn valid_session_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_SESSION_ID_LEN && !id.chars().any(char::is_control)
}

pub(crate) fn snapshot_entries(host: &super::Host) -> Vec<SavedSession> {
    let mut entries: Vec<SavedSession> = host
        .sessions
        .iter()
        .filter_map(|(session_id, preview)| {
            if !valid_session_id(session_id) || preview.history.is_empty() {
                return None;
            }
            Some(SavedSession {
                session_id: session_id.clone(),
                entries: preview.history.urls(),
                index: preview.history.index(),
                updated_at: host.history_touched.get(session_id).copied().unwrap_or(0),
            })
        })
        .collect();
    entries.sort_by(|a, b| {
        Reverse(a.updated_at)
            .cmp(&Reverse(b.updated_at))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    entries.truncate(MAX_SESSIONS);
    entries
}

pub(crate) fn encode(sessions: &[SavedSession]) -> Vec<u8> {
    let mut ordered: Vec<&SavedSession> = sessions
        .iter()
        .filter(|entry| valid_session_id(&entry.session_id) && !entry.entries.is_empty())
        .collect();
    ordered.sort_by(|a, b| {
        Reverse(a.updated_at)
            .cmp(&Reverse(b.updated_at))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    ordered.truncate(MAX_SESSIONS);

    loop {
        let mut map = Map::with_capacity(ordered.len());
        for entry in &ordered {
            map.insert(
                entry.session_id.clone(),
                json!({
                    "entries": entry.entries,
                    "index": entry.index,
                    "updatedAt": entry.updated_at,
                }),
            );
        }
        let bytes = serde_json::to_vec(&json!({
            "version": 1,
            "sessions": Value::Object(map),
        }))
        .unwrap_or_else(|_| br#"{"version":1,"sessions":{}}"#.to_vec());
        if bytes.len() <= MAX_BYTES || ordered.is_empty() {
            return bytes;
        }
        ordered.pop();
    }
}

pub(crate) fn decode(bytes: &[u8]) -> Vec<(String, BrowserHistory, u64)> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Vec::new();
    }
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return Vec::new();
    };
    let Some(root) = value.as_object() else {
        return Vec::new();
    };
    if root.get("version").and_then(Value::as_u64) != Some(1) {
        return Vec::new();
    }
    let Some(sessions) = root.get("sessions").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut restored = Vec::new();
    for (session_id, raw) in sessions {
        if !valid_session_id(session_id) {
            continue;
        }
        let Some(obj) = raw.as_object() else {
            continue;
        };
        let Some(raw_entries) = obj.get("entries").and_then(Value::as_array) else {
            continue;
        };
        let entries: Vec<String> = raw_entries
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        let Some(index) = obj
            .get("index")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
        else {
            continue;
        };
        let updated_at = obj.get("updatedAt").and_then(Value::as_u64).unwrap_or(0);
        if let Some(history) = BrowserHistory::from_urls(entries, index) {
            restored.push((session_id.clone(), history, updated_at));
        }
    }
    restored.sort_by(|a, b| Reverse(a.2).cmp(&Reverse(b.2)).then_with(|| a.0.cmp(&b.0)));
    restored.truncate(MAX_SESSIONS);
    restored
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::{Host, SessionPreview};

    #[test]
    fn encode_decode_round_trip_and_invalid_url_filtering() {
        let mut h = BrowserHistory::new("http://localhost:3000/");
        h.visit("http://localhost:3000/docs");
        h.visit("https://example.com/guide");
        assert_eq!(h.back(), Some("http://localhost:3000/docs"));

        let saved = vec![SavedSession {
            session_id: "ses_1".into(),
            entries: h.urls(),
            index: h.index(),
            updated_at: 42,
        }];
        let bytes = encode(&saved);
        let decoded = decode(&bytes);
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].0, "ses_1");
        assert_eq!(decoded[0].1, h);
        assert_eq!(decoded[0].2, 42);

        let mixed = serde_json::to_vec(&json!({
            "version": 1,
            "sessions": {
                "ses_bad": {
                    "entries": ["javascript:alert(1)", "file:///etc/hosts"],
                    "index": 0,
                    "updatedAt": 10
                },
                "ses_partial": {
                    "entries": [
                        "http://localhost:5173/start",
                        "javascript:alert(1)",
                        "http://localhost:5173/next",
                        "https://user:pass@example.com/nope"
                    ],
                    "index": 2,
                    "updatedAt": 20
                }
            }
        }))
        .unwrap();
        let decoded = decode(&mixed);
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].0, "ses_partial");
        assert_eq!(
            decoded[0].1.urls(),
            vec!["http://localhost:5173/start", "http://localhost:5173/next"]
        );
        assert_eq!(decoded[0].1.index(), 1);
    }

    #[test]
    fn encode_and_decode_enforce_session_and_byte_limits() {
        let many: Vec<SavedSession> = (0..80)
            .map(|i| SavedSession {
                session_id: format!("ses_{i:03}"),
                entries: vec![format!("http://localhost:3000/{i}")],
                index: 0,
                updated_at: i as u64,
            })
            .collect();
        let bytes = encode(&many);
        assert!(bytes.len() <= MAX_BYTES);
        let decoded = decode(&bytes);
        assert_eq!(decoded.len(), MAX_SESSIONS);
        assert_eq!(decoded.first().unwrap().0, "ses_079");
        assert_eq!(decoded.last().unwrap().0, "ses_016");

        let long_segment = "a".repeat(1_800);
        let huge: Vec<SavedSession> = (0..20)
            .map(|i| SavedSession {
                session_id: format!("ses_big_{i:02}"),
                entries: (0..20)
                    .map(|j| format!("http://localhost:3000/{i}/{j}/{long_segment}"))
                    .collect(),
                index: 0,
                updated_at: i as u64,
            })
            .collect();
        let bytes = encode(&huge);
        assert!(bytes.len() <= MAX_BYTES);
        let decoded = decode(&bytes);
        assert!(!decoded.is_empty());
        assert!(decoded.len() < huge.len());
        assert_eq!(decoded[0].0, "ses_big_19");
    }

    #[test]
    fn hydrate_populates_sessions_without_overwriting_live_and_arms_native_restore() {
        let mut h = BrowserHistory::new("http://localhost:4173/one");
        h.visit("http://localhost:4173/two");
        h.visit("http://localhost:4173/three");
        assert_eq!(h.back(), Some("http://localhost:4173/two"));

        let bytes = encode(&[
            SavedSession {
                session_id: "direct-session".into(),
                entries: h.urls(),
                index: h.index(),
                updated_at: 100,
            },
            SavedSession {
                session_id: "ses_live".into(),
                entries: vec!["http://localhost:4173/stale".into()],
                index: 0,
                updated_at: 200,
            },
        ]);

        let mut host = Host::new(crate::workspace::preview_hooks());
        host.sessions.insert(
            "ses_live".into(),
            SessionPreview::new("http://localhost:9999/live".into(), false),
        );
        host.hydrate_history(&bytes);
        assert_eq!(host.history_revision(), 0);
        assert_eq!(
            host.sessions["ses_live"].target_url,
            "http://localhost:9999/live"
        );
        let restored = &host.sessions["direct-session"];
        assert_eq!(restored.target_url, "http://localhost:4173/two");
        assert_eq!(restored.resolved_url, "http://localhost:4173/two");
        assert!(!restored.restricted);
        assert!(restored.history.can_back());
        assert!(restored.history.can_forward());

        #[cfg(not(target_arch = "wasm32"))]
        {
            use crate::preview::{open_session_preview, sync};
            use rune::{Env, Runtime};

            let mut s = crate::init();
            s.screen = crate::Screen::Chat { launcher: None };
            s.preview.hydrate_history(&bytes);
            let mut rt = Runtime::new(s, |_, _| rune::el(), (800.0, 600.0), Env::new(true, 1.0));
            rt.update(|s, tx| {
                open_session_preview(s, "direct-session", "direct", None, None, tx);
                sync(s);
            });
            let entry = &rt.state.preview.sessions["direct-session"];
            assert_eq!(entry.target_url, "http://localhost:4173/two");
            assert_eq!(entry.native_restore.as_ref(), Some(&h));
        }
    }
}
