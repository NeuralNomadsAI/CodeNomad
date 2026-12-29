//! Short RAM-only summary of the last live voice call, scoped to one server and session (or Direct).
//! Never written to disk.
#[cfg(not(target_arch = "wasm32"))]
use std::time::{SystemTime, UNIX_EPOCH};

use codenomad_client::live_voice::LIVE_VOICE_MEMORY_BYTES;

use super::{Owner, TranscriptRole, TranscriptRow};
use crate::backend::Backend;

pub(super) const MEMORY_BYTES: usize = LIVE_VOICE_MEMORY_BYTES;
pub(super) const MEMORY_TTL_MS: u64 = 45 * 60_000;

pub(super) fn now_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now().clamp(0.0, 9_007_199_254_740_991.0) as u64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis().min(u64::MAX as u128) as u64)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MemoryScope {
    server: String,
    server_identity: Option<String>,
    /// `Some((workspace, session))` for a session call; `None` for Direct.
    session: Option<(String, String)>,
}

impl MemoryScope {
    pub(super) fn for_call(owner: Owner, backend: &Backend) -> Option<Self> {
        let server = backend.base.trim().trim_end_matches('/').to_owned();
        if server.is_empty() {
            return None;
        }
        let session = match owner {
            Owner::Session => {
                if backend.session.is_empty() {
                    return None;
                }
                Some((backend.workspace.clone(), backend.session.clone()))
            }
            Owner::Direct => None,
        };
        Some(Self {
            server,
            server_identity: backend.client.server_identity().map(str::to_owned),
            session,
        })
    }
}

pub(super) struct CallMemory {
    scope: MemoryScope,
    summary: String,
    saved_at_ms: u64,
}

impl CallMemory {
    pub(super) fn capture(scope: MemoryScope, rows: &[TranscriptRow], now_ms: u64) -> Option<Self> {
        let summary = summarize(rows);
        (!summary.is_empty()).then_some(Self {
            scope,
            summary,
            saved_at_ms: now_ms,
        })
    }

    pub(super) fn recall(&self, scope: &MemoryScope, now_ms: u64) -> Option<&str> {
        (&self.scope == scope && now_ms.saturating_sub(self.saved_at_ms) <= MEMORY_TTL_MS)
            .then_some(self.summary.as_str())
    }
}

fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    if s.len() <= max_bytes {
        return s.len();
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    end
}

fn summarize(rows: &[TranscriptRow]) -> String {
    let mut lines = Vec::new();
    let mut size = 0usize;
    for row in rows.iter().rev() {
        let who = match row.role {
            TranscriptRole::User => "User",
            TranscriptRole::Assistant => "Assistant",
            TranscriptRole::Sent => "Sent to the agent",
            TranscriptRole::Interrupted => continue,
        };
        let body = row.text.trim();
        if body.is_empty() {
            continue;
        }
        let line = format!("{who}: {body}");
        let needed = line.len() + usize::from(!lines.is_empty());
        if size + needed > MEMORY_BYTES {
            if lines.is_empty() {
                let end = floor_char_boundary(&line, MEMORY_BYTES);
                lines.push(line[..end].to_owned());
            }
            break;
        }
        size += needed;
        lines.push(line);
    }
    lines.reverse();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: u64, role: TranscriptRole, text: &str) -> TranscriptRow {
        TranscriptRow {
            id,
            role,
            text: text.into(),
            finalized: true,
            item_id: None,
        }
    }

    fn scope(server: &str, identity: Option<&str>, session: Option<(&str, &str)>) -> MemoryScope {
        MemoryScope {
            server: server.into(),
            server_identity: identity.map(str::to_owned),
            session: session.map(|(w, s)| (w.into(), s.into())),
        }
    }

    #[test]
    fn memory_is_scoped_bounded_and_expires_after_ttl() {
        let s1 = scope("http://a", Some("id-1"), Some(("ws", "ses-1")));
        let rows = [
            row(1, TranscriptRole::User, &"x".repeat(3000)),
            row(2, TranscriptRole::Interrupted, "ignored"),
            row(3, TranscriptRole::User, "   "),
            row(4, TranscriptRole::Assistant, "Short reply."),
            row(5, TranscriptRole::User, "Follow up."),
        ];
        let mem = CallMemory::capture(s1.clone(), &rows, 1_000).unwrap();
        let text = mem.recall(&s1, 1_000 + MEMORY_TTL_MS).unwrap();
        assert!(text.len() <= MEMORY_BYTES);
        assert!(text.contains("Assistant: Short reply."));
        assert!(text.ends_with("\nUser: Follow up."));
        assert!(!text.contains('x') && !text.contains("ignored"));

        // Expires once past TTL.
        assert!(mem.recall(&s1, 1_000 + MEMORY_TTL_MS + 1).is_none());
        // Strict isolation across server, identity, session, and Direct scope.
        let different = [
            scope("http://b", Some("id-1"), Some(("ws", "ses-1"))),
            scope("http://a", Some("id-2"), Some(("ws", "ses-1"))),
            scope("http://a", None, Some(("ws", "ses-1"))),
            scope("http://a", Some("id-1"), Some(("ws", "ses-2"))),
            scope("http://a", Some("id-1"), None),
        ];
        for other in different {
            assert!(mem.recall(&other, 1_500).is_none());
        }
    }

    #[test]
    fn single_long_multibyte_row_is_truncated_safely_within_budget() {
        let s = scope("http://a", None, None);
        let mem = CallMemory::capture(
            s.clone(),
            &[row(1, TranscriptRole::User, &"é".repeat(MEMORY_BYTES))],
            0,
        )
        .unwrap();
        let text = mem.recall(&s, 0).unwrap();
        assert!(text.len() <= MEMORY_BYTES);
        assert!(text.starts_with("User: é"));
    }
}
