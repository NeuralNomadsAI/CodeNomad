//! Bounded JSON persistence for per-session web preview navigation history.
use codenomad_client::{http::ServerSource, previews::BrowserHistory};
use serde_json::Value;
use std::{cmp::Reverse, collections::HashSet};

pub(crate) const MAX_BYTES: usize = crate::platform::storage::PREVIEW_HISTORY_BYTES;
pub(super) const MAX_SESSIONS: usize = 64;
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

/// Scoped keys fit the v1 map and cannot collide with an OpenCode session ID.
pub(crate) fn history_key(session: &str, source: Option<&ServerSource>) -> Option<String> {
    if !codenomad_client::history::valid_id(session) {
        return None;
    }
    let Some(source) = source else {
        return Some(session.to_owned());
    };
    let (server, route) = source.storage_identity()?;
    let id = serde_json::json!([server, route, session]).to_string();
    Some(format!(
        "server:{}",
        codenomad_client::speech::sha256_bytes_hex(id.as_bytes())
    ))
}

pub(crate) fn snapshot_entries(host: &super::Host) -> Vec<SavedSession> {
    let mut candidates: Vec<(String, u64, &BrowserHistory)> =
        Vec::with_capacity(host.sessions.len() + host.saved_histories.len());
    for (page, preview) in &host.sessions {
        if !preview.history.is_empty()
            && let Some(key) = history_key(&page.session, preview.source.as_ref())
        {
            let updated_at = host.history_touched.get(page).copied().unwrap_or(0);
            candidates.push((key, updated_at, &preview.history));
        }
    }
    for (key, (history, updated_at)) in &host.saved_histories {
        if valid_session_id(key) && !history.is_empty() {
            candidates.push((key.clone(), *updated_at, history));
        }
    }
    candidates.sort_by(|a, b| Reverse(a.1).cmp(&Reverse(b.1)).then_with(|| a.0.cmp(&b.0)));
    // Tabs showing one conversation share its entry: the last to navigate writes it.
    let mut seen = HashSet::new();
    candidates.retain(|(key, ..)| seen.insert(key.clone()));
    candidates.truncate(MAX_SESSIONS);
    candidates
        .into_iter()
        .map(|(session_id, updated_at, history)| SavedSession {
            session_id,
            entries: history.urls(),
            index: history.index(),
            updated_at,
        })
        .collect()
}

fn write_session_entry(buf: &mut Vec<u8>, entry: &SavedSession) -> bool {
    if serde_json::to_writer(&mut *buf, &entry.session_id).is_err() {
        return false;
    }
    buf.extend_from_slice(b":{\"entries\":");
    if serde_json::to_writer(&mut *buf, &entry.entries).is_err() {
        return false;
    }
    buf.extend_from_slice(b",\"index\":");
    if serde_json::to_writer(&mut *buf, &entry.index).is_err() {
        return false;
    }
    buf.extend_from_slice(b",\"updatedAt\":");
    if serde_json::to_writer(&mut *buf, &entry.updated_at).is_err() {
        return false;
    }
    buf.push(b'}');
    true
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

    let mut out = Vec::with_capacity(256);
    out.extend_from_slice(b"{\"version\":1,\"sessions\":{");
    let mut entry_buf = Vec::new();
    let mut seen = HashSet::with_capacity(ordered.len());
    let mut wrote_any = false;
    for entry in ordered {
        if !seen.insert(entry.session_id.as_str()) {
            continue;
        }
        entry_buf.clear();
        if wrote_any {
            entry_buf.push(b',');
        }
        if !write_session_entry(&mut entry_buf, entry) {
            continue;
        }
        if out.len() + entry_buf.len() + 2 > MAX_BYTES {
            break;
        }
        out.extend_from_slice(&entry_buf);
        wrote_any = true;
    }
    out.extend_from_slice(b"}}");
    out
}

pub(crate) fn decode(bytes: &[u8]) -> Vec<(String, BrowserHistory, u64)> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Vec::new();
    }
    let Ok(Value::Object(mut root)) = serde_json::from_slice::<Value>(bytes) else {
        return Vec::new();
    };
    if root.get("version").and_then(Value::as_u64) != Some(1) {
        return Vec::new();
    }
    let Some(Value::Object(sessions)) = root.remove("sessions") else {
        return Vec::new();
    };
    let mut restored = Vec::with_capacity(sessions.len().min(MAX_SESSIONS));
    for (session_id, raw) in sessions {
        if !valid_session_id(&session_id) {
            continue;
        }
        let Value::Object(mut obj) = raw else {
            continue;
        };
        let Some(index) = obj
            .get("index")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
        else {
            continue;
        };
        let Some(Value::Array(raw_entries)) = obj.remove("entries") else {
            continue;
        };
        // Keep the original cursor coordinates until BrowserHistory filters invalid URLs.
        let entries: Vec<String> = raw_entries
            .into_iter()
            .map(|v| match v {
                Value::String(s) => s,
                _ => String::new(),
            })
            .collect();
        let updated_at = obj.get("updatedAt").and_then(Value::as_u64).unwrap_or(0);
        if let Some(history) = BrowserHistory::from_urls(entries, index) {
            restored.push((session_id, history, updated_at));
        }
    }
    restored.sort_by(|a, b| Reverse(a.2).cmp(&Reverse(b.2)).then_with(|| a.0.cmp(&b.0)));
    restored.truncate(MAX_SESSIONS);
    restored
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::{Host, PreviewKey, SessionPreview};
    use serde_json::json;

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
                        null,
                        "javascript:alert(1)",
                        "http://localhost:5173/next",
                        "http://localhost:5173/later",
                        "https://user:pass@example.com/nope"
                    ],
                    "index": 3,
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
            vec![
                "http://localhost:5173/start",
                "http://localhost:5173/next",
                "http://localhost:5173/later"
            ]
        );
        assert_eq!(decoded[0].1.index(), 1);
        assert_eq!(decoded[0].1.current(), Some("http://localhost:5173/next"));
        assert!(decoded[0].1.can_back() && decoded[0].1.can_forward());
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
        let live = PreviewKey::new("direct", "ses_live");
        let direct = PreviewKey::new("direct", "direct-session");
        host.sessions.insert(
            live.clone(),
            SessionPreview::new("http://localhost:9999/live".into(), false),
        );
        host.hydrate_history(&bytes);
        assert_eq!(host.history_revision(), 0);
        assert_eq!(
            host.sessions[&live].target_url,
            "http://localhost:9999/live"
        );
        // Unopened saved histories remain lightweight until a session actually opens its preview.
        assert!(!host.sessions.contains_key(&direct));
        assert!(host.saved_histories.contains_key("direct-session"));
        let saved = snapshot_entries(&host);
        assert!(
            saved
                .iter()
                .any(|entry| entry.session_id == "direct-session")
        );
        assert!(saved.iter().any(|entry| entry.session_id == "ses_live"));

        #[cfg(not(target_arch = "wasm32"))]
        {
            use crate::preview::{open_session_preview, sync};
            use rune::{Env, Runtime};

            let mut s = crate::init();
            s.screen = crate::Screen::Chat { launcher: None };
            s.preview.hydrate_history(&bytes);
            assert!(!s.preview.sessions.contains_key(&direct));
            let mut rt = Runtime::new(s, |_, _| rune::el(), (800.0, 600.0), Env::new(true, 1.0));
            rt.update(|s, tx| {
                open_session_preview(s, "direct-session", "direct", None, tx);
                sync(s);
            });
            assert!(
                !rt.state
                    .preview
                    .saved_histories
                    .contains_key("direct-session")
            );
            let entry = &rt.state.preview.sessions[&direct];
            assert_eq!(entry.target_url, "http://localhost:4173/two");
            assert_eq!(entry.resolved_url, "http://localhost:4173/two");
            assert!(!entry.restricted);
            assert!(entry.history.can_back());
            assert!(entry.history.can_forward());
            assert_eq!(entry.native_restore.as_ref(), Some(&h));
            assert_eq!(rt.state.preview.history_revision(), 0);
        }
    }
}
