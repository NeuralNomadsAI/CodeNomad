#[cfg(test)]
use super::Cache;
use super::{Entry, MAX_BYTES_PER_SESSION, MAX_DISK_SESSIONS, MAX_ROWS, Scope, weight};
use crate::{Message, State, chat::reading::Bookmark, platform};
use codenomad_client::{Receiver, bounded};
use serde_json::{Value, json};

pub(crate) const FILE: &str = crate::platform::storage::TRANSCRIPTS_CACHE_FILE;
const FILE_BYTES: usize = 1024 * 1024;

#[derive(Default)]
pub(super) struct Disk {
    started: bool,
    dirty: bool,
    loading: Option<Receiver<Vec<Entry>>>,
    saving: Option<Receiver<()>>,
    /// How many times the file was marked for writing.
    #[cfg(test)]
    pub(super) changes: usize,
}

impl Disk {
    pub(super) fn changed(&mut self) {
        self.dirty = true;
        #[cfg(test)]
        {
            self.changes += 1;
        }
    }

    pub(super) fn invalidated(&mut self) {
        // A pre-invalidation disk read can't restore erased rows.
        self.started = true;
        self.loading = None;
        self.changed();
    }
}

pub(super) struct DiskPayload {
    scope: Scope,
    fence: Option<codenomad_client::backend::HistoryFence>,
    disk: super::Snapshot,
}

impl DiskPayload {
    pub(super) fn from_entries(entries: &std::collections::VecDeque<Entry>) -> Vec<Self> {
        let mut payloads: Vec<Self> = entries
            .iter()
            .rev()
            .filter_map(|entry| {
                if entry
                    .fence
                    .as_ref()
                    .is_some_and(|fence| !fence.is_current())
                {
                    return None;
                }
                let disk = entry.disk.as_ref()?;
                if disk.messages.is_empty() && disk.holds_place() {
                    return None;
                }
                Some(Self {
                    scope: entry.scope.clone(),
                    fence: entry.fence.clone(),
                    disk: disk.clone(),
                })
            })
            .take(MAX_DISK_SESSIONS)
            .collect();
        payloads.reverse();
        payloads
    }
}

pub(super) fn encode(entries: Vec<DiskPayload>) -> Vec<u8> {
    let rows: Vec<_> = entries
        .iter()
        .filter_map(|entry| {
            if entry
                .fence
                .as_ref()
                .is_some_and(|fence| !fence.is_current())
            {
                return None;
            }
            if entry.disk.messages.is_empty() && entry.disk.holds_place() {
                return None;
            }
            let place = match &entry.disk.bookmark {
                Bookmark::Latest => Value::Null,
                Bookmark::Message { id, offset } => json!([id, offset]),
            };
            let scope = &entry.scope;
            let messages: Vec<_> = entry
                .disk
                .messages
                .iter()
                .map(|row| json!([row.id, row.role, row.body]))
                .collect();
            Some(json!([
                scope.server,
                scope.root,
                scope.session,
                scope.placement,
                entry.disk.can_older,
                messages,
                entry.disk.avail_tokens,
                // Read by position: an application without these fields ignores them.
                entry.disk.cut_at,
                place
            ]))
        })
        .collect();
    for start in 0..rows.len() {
        if let Ok(bytes) = serde_json::to_vec(&rows[start..])
            && bytes.len() <= FILE_BYTES
        {
            return bytes;
        }
    }
    b"[]".to_vec()
}

pub(super) fn decode(bytes: &[u8]) -> Vec<Entry> {
    if bytes.len() > FILE_BYTES {
        return Vec::new();
    }
    let Ok(values) = serde_json::from_slice::<Vec<Value>>(bytes) else {
        return Vec::new();
    };
    values
        .iter()
        .rev()
        .take(MAX_DISK_SESSIONS)
        .rev()
        .filter_map(|value| {
            let scope = Scope {
                server: value[0].as_str()?.into(),
                root: value[1].as_str()?.into(),
                session: value[2].as_str()?.into(),
                placement: value[3].as_str()?.into(),
            };
            let can_older = value[4].as_bool()?;
            let rows = value[5].as_array()?;
            let bookmark = match (value[8][0].as_str(), value[8][1].as_f64()) {
                (Some(id), Some(offset)) if super::valid_row_id(id) => Bookmark::Message {
                    id: id.into(),
                    offset: offset as f32,
                },
                _ => Bookmark::Latest,
            };
            if !scope.valid()
                || scope.placement.is_empty() && !rows.is_empty()
                || rows.is_empty() && bookmark == Bookmark::Latest
                || rows.len() > MAX_ROWS
            {
                return None;
            }
            let mut bytes = 0;
            let mut messages = Vec::with_capacity(rows.len());
            for value in rows {
                let (id, role, body) = (value[0].as_str()?, value[1].as_str()?, value[2].as_str()?);
                if !super::valid_row_id(id)
                    || !matches!(role, "user" | "assistant")
                    || body.is_empty()
                    || bytes + body.len() > MAX_BYTES_PER_SESSION
                    || messages
                        .iter()
                        .any(|row: &crate::history::Row| row.id == id)
                {
                    return None;
                }
                let row = Message {
                    id: id.into(),
                    role: role.into(),
                    body: body.into(),
                    completed: true,
                    parts: Vec::new(),
                    usage: None,
                }
                .into();
                bytes += weight(&row);
                if bytes > MAX_BYTES_PER_SESSION {
                    return None;
                }
                messages.push(row);
            }
            Some(Entry {
                scope,
                workspace: None,
                fence: None,
                warm: None,
                disk: Some(super::Snapshot {
                    messages,
                    can_older,
                    avail_tokens: value[6].as_u64(),
                    hydrated: false,
                    ends_early: false,
                    bookmark,
                    filter_header: None,
                    cut_at: value[7]
                        .as_str()
                        .filter(|id| super::valid_row_id(id))
                        .map(str::to_owned),
                }),
                warm_bytes: 0,
                bytes,
            })
        })
        .collect()
}

pub(crate) fn poll(s: &mut State) {
    let Some(store) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.transcript_cache_store())
    else {
        return;
    };
    let cache = &mut *s.session_snapshots;
    if !std::mem::replace(&mut cache.disk.started, true) {
        let (out, incoming) = bounded(1);
        cache.disk.loading = Some(incoming);
        let store = store.clone();
        let wake = s.wake.clone();
        platform::spawn(async move {
            let bytes = store
                .load_startup_cache(FILE, FILE_BYTES)
                .await
                .ok()
                .flatten()
                .unwrap_or_default();
            let decoded = tokio::task::spawn_blocking(move || decode(&bytes))
                .await
                .unwrap_or_default();
            let _ = out.send(decoded).await;
            wake();
        });
    }
    if let Some(incoming) = &cache.disk.loading {
        let entries = match incoming.try_recv() {
            Ok(entries) => entries,
            Err(codenomad_client::TryRecvError::Closed) => Vec::new(),
            Err(codenomad_client::TryRecvError::Empty) => return,
        };
        cache.disk.loading = None;
        let live = std::mem::take(&mut cache.entries);
        for entry in entries {
            if !live.iter().any(|now| now.scope.same_session(&entry.scope))
                && !cache
                    .entries
                    .iter()
                    .any(|old| old.scope.same_session(&entry.scope))
            {
                cache.insert(entry);
            }
        }
        for entry in live {
            cache.insert(entry);
        }
    }
    if cache
        .disk
        .saving
        .as_ref()
        .is_some_and(|rx| rx.try_recv() != Err(codenomad_client::TryRecvError::Empty))
    {
        cache.disk.saving = None;
    }
    if cache.disk.saving.is_none() && std::mem::take(&mut cache.disk.dirty) {
        let payloads = DiskPayload::from_entries(&cache.entries);
        let write = store.start_save_startup_cache(FILE, FILE_BYTES, move || encode(payloads));
        let (out, incoming) = bounded(1);
        cache.disk.saving = Some(incoming);
        let wake = s.wake.clone();
        platform::spawn(async move {
            let _ = write.await;
            let _ = out.send(()).await;
            wake();
        });
    }
}

#[cfg(test)]
#[test]
fn disk_keeps_only_bounded_scoped_prose() {
    let mut cache = Cache::default();
    let scope = Scope {
        server: "backend".into(),
        root: "/checkout".into(),
        session: "ses-known".into(),
        placement: "f".repeat(64),
    };
    let body = "authoritative settled text";
    let row = Message {
        id: "msg-1".into(),
        role: "user".into(),
        body: body.into(),
        completed: true,
        parts: vec![crate::content::Part::System(
            crate::content::SystemContext {
                description: "technical content must never be written".into(),
            },
        )],
        usage: None,
    }
    .into();
    cache.save(
        scope.clone(),
        "owned",
        None,
        &[row],
        false,
        None,
        crate::chat::reading::Bookmark::Latest,
    );
    let bytes = encode(DiskPayload::from_entries(&cache.entries));
    assert!(!String::from_utf8_lossy(&bytes).contains("technical content"));
    let mut restored = Cache::default();
    restored.insert(decode(&bytes).pop().unwrap());
    assert_eq!(restored.get(&scope).unwrap().messages[0].body, body);
    assert!(decode(&vec![0; FILE_BYTES + 1]).is_empty());
    assert!(decode(br#"[["unknown"]]"#).is_empty());
    restored.remove_session("owned", "ses-known");
    assert!(restored.get(&scope).is_none());
}
