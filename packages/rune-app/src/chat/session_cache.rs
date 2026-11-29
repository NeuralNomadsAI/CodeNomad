//! Bounded per-session display snapshot cache for instant session switching (TR27).
//! Snapshots are display-only while authoritative `ReaderSync` reconciles in the background.
use crate::history::Row;
use std::collections::VecDeque;

const MAX_SESSIONS: usize = 12;
const MAX_ROWS_PER_SESSION: usize = 80;
const MAX_TOTAL_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Snapshot {
    pub(crate) messages: Vec<Row>,
    pub(crate) can_older: bool,
    pub(crate) avail_tokens: Option<u64>,
}

#[derive(Default)]
pub(crate) struct Cache {
    entries: VecDeque<((String, String, String), Snapshot, usize)>,
    total_bytes: usize,
}

fn estimate_row_bytes(row: &Row) -> usize {
    row.id
        .len()
        .saturating_add(row.role.len())
        .saturating_add(row.body.len())
        .saturating_add(crate::content::bytes(&row.parts))
        .saturating_add(64)
}

impl Cache {
    pub(crate) fn save(
        &mut self,
        base: &str,
        workspace: &str,
        session: &str,
        rows: &[Row],
        mut can_older: bool,
        avail_tokens: Option<u64>,
    ) {
        if base.is_empty() || workspace.is_empty() || session.is_empty() || rows.is_empty() {
            return;
        }
        self.remove_exact(base, workspace, session);
        let start = rows.len().saturating_sub(MAX_ROWS_PER_SESSION);
        if start > 0 {
            can_older = true;
        }
        let mut kept: Vec<Row> = rows[start..].to_vec();
        let mut row_bytes: Vec<usize> = kept.iter().map(estimate_row_bytes).collect();
        let mut bytes: usize = row_bytes.iter().copied().sum();
        let mut drop_prefix = 0usize;
        while drop_prefix < kept.len() && bytes > MAX_TOTAL_BYTES {
            bytes = bytes.saturating_sub(row_bytes[drop_prefix]);
            drop_prefix += 1;
        }
        if drop_prefix > 0 {
            kept.drain(..drop_prefix);
            row_bytes.drain(..drop_prefix);
            can_older = true;
        }
        if kept.is_empty() {
            return;
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= MAX_SESSIONS
                || self.total_bytes.saturating_add(bytes) > MAX_TOTAL_BYTES)
        {
            if let Some((_, _, evicted_bytes)) = self.entries.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(evicted_bytes);
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.entries.push_back((
            (base.to_owned(), workspace.to_owned(), session.to_owned()),
            Snapshot {
                messages: kept,
                can_older,
                avail_tokens,
            },
            bytes,
        ));
    }

    pub(crate) fn get(&mut self, base: &str, workspace: &str, session: &str) -> Option<Snapshot> {
        let pos = self
            .entries
            .iter()
            .position(|((b, w, s), _, _)| b == base && w == workspace && s == session)?;
        let entry = self.entries.remove(pos)?;
        let snapshot = entry.1.clone();
        self.entries.push_back(entry);
        Some(snapshot)
    }

    fn remove_exact(&mut self, base: &str, workspace: &str, session: &str) {
        if let Some(pos) = self
            .entries
            .iter()
            .position(|((b, w, s), _, _)| b == base && w == workspace && s == session)
            && let Some((_, _, bytes)) = self.entries.remove(pos)
        {
            self.total_bytes = self.total_bytes.saturating_sub(bytes);
        }
    }

    pub(crate) fn remove_session(&mut self, workspace: &str, session: &str) {
        let mut kept = VecDeque::with_capacity(self.entries.len());
        let mut total = 0usize;
        for entry in self.entries.drain(..) {
            if entry.0.1 == workspace && entry.0.2 == session {
                continue;
            }
            total = total.saturating_add(entry.2);
            kept.push_back(entry);
        }
        self.entries = kept;
        self.total_bytes = total;
    }

    pub(crate) fn remove_workspace(&mut self, workspace: &str) {
        let mut kept = VecDeque::with_capacity(self.entries.len());
        let mut total = 0usize;
        for entry in self.entries.drain(..) {
            if entry.0.1 == workspace {
                continue;
            }
            total = total.saturating_add(entry.2);
            kept.push_back(entry);
        }
        self.entries = kept;
        self.total_bytes = total;
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Message;

    fn row(id: &str, body: &str) -> Row {
        Message {
            id: id.into(),
            role: "assistant".into(),
            body: body.into(),
            parts: vec![],
            usage: None,
            completed: true,
        }
        .into()
    }

    #[test]
    fn lru_bounds_sessions_rows_and_invalidation() {
        let mut cache = Cache::default();
        let many: Vec<Row> = (0..100).map(|i| row(&format!("m-{i}"), "hello")).collect();
        cache.save(
            "http://srv/",
            "ws",
            "ses_long",
            &many,
            false,
            Some(1_000_000),
        );
        let restored = cache.get("http://srv/", "ws", "ses_long").unwrap();
        assert_eq!(restored.messages.len(), MAX_ROWS_PER_SESSION);
        assert_eq!(restored.messages[0].id, "m-20");
        assert!(restored.can_older, "trimmed prefix must set can_older=true");
        assert_eq!(restored.avail_tokens, Some(1_000_000));

        for i in 0..MAX_SESSIONS {
            cache.save(
                "http://srv/",
                "ws",
                &format!("s-{i}"),
                &[row("m", "ok")],
                false,
                None,
            );
        }
        assert!(cache.get("http://srv/", "ws", "ses_long").is_none());
        cache.remove_session("ws", "s-0");
        assert!(cache.get("http://srv/", "ws", "s-0").is_none());
        cache.remove_workspace("ws");
        assert!(cache.get("http://srv/", "ws", "s-1").is_none());
    }
}
