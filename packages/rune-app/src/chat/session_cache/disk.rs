#[cfg(test)]
use super::Cache;
use super::store::position_only;
use super::{Entry, MAX_BYTES_PER_SESSION, MAX_DISK_SESSIONS, MAX_ROWS, Scope, weight};
use crate::chat::media::MAX_SAVED;
#[cfg(not(target_arch = "wasm32"))]
use crate::platform::{self, storage::Store};
use crate::{Message, State, chat::reading::Bookmark};
#[cfg(not(target_arch = "wasm32"))]
use codenomad_client::{Receiver, bounded};
use serde_json::{Value, json};

#[cfg(not(target_arch = "wasm32"))]
pub(crate) const FILE: &str = crate::platform::storage::TRANSCRIPTS_CACHE_FILE;
const FILE_BYTES: usize = 1024 * 1024;
/// Further from the top of its message than any layout reaches.
const MAX_OFFSET: f64 = 1e7;

#[derive(Default)]
pub(super) struct Disk {
    started: bool,
    dirty: bool,
    /// Text left the cache: the file is written without waiting for the view to stop.
    #[cfg(not(target_arch = "wasm32"))]
    removed: bool,
    #[cfg(not(target_arch = "wasm32"))]
    loading: Option<Receiver<Vec<Entry>>>,
    #[cfg(not(target_arch = "wasm32"))]
    saving: Option<Receiver<()>>,
    /// How many times the file was marked for writing.
    #[cfg(test)]
    pub(super) changes: usize,
    /// How many times it was written.
    #[cfg(test)]
    pub(super) writes: usize,
}

#[cfg(not(target_arch = "wasm32"))]
impl super::Cache {
    pub(crate) fn awaiting_saved_places(&self) -> bool {
        !self.disk.started || self.disk.loading.is_some()
    }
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
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.loading = None;
            self.removed = true;
        }
        self.changed();
    }
}

pub(super) struct DiskPayload {
    scope: Scope,
    fence: Option<codenomad_client::backend::HistoryFence>,
    disk: super::Snapshot,
    sizes: Vec<(u64, [u32; 2])>,
}

impl DiskPayload {
    pub(super) fn from_entries(
        entries: &std::collections::VecDeque<Entry>,
        positions_only: bool,
    ) -> Vec<Self> {
        let mut payloads: Vec<Self> = entries
            .iter()
            .rev()
            .filter_map(|entry| {
                let mut scope = entry.scope.clone();
                // A tab keeps positions and picture dimensions, never the prose.
                let disk = if positions_only {
                    let copy = entry.disk.as_ref().or(entry.warm.as_ref())?;
                    scope.placement.clear();
                    position_only(copy.bookmark.clone())
                } else {
                    entry.disk.clone()?
                };
                Self {
                    scope,
                    fence: entry.fence.clone(),
                    disk,
                    sizes: entry.sizes.clone(),
                }
                .writable()
            })
            .take(MAX_DISK_SESSIONS)
            .collect();
        payloads.reverse();
        payloads
    }

    /// Rows whose history changed since they were read are not written; where it was read is.
    /// Asked again as the file is encoded, off the thread which hears of changes.
    fn writable(mut self) -> Option<Self> {
        if let Some(fence) = self.fence.as_ref().filter(|fence| !fence.is_current()) {
            // A lost stream leaves the history as it was; after a change only the position stays.
            if !fence.history_current() {
                self.sizes.clear();
            }
            self.fence = None;
            self.scope.placement.clear();
            self.disk = position_only(self.disk.bookmark);
        }
        (!self.disk.messages.is_empty() || !self.disk.holds_place()).then_some(self)
    }
}

pub(super) fn encode(entries: Vec<DiskPayload>) -> Vec<u8> {
    let rows: Vec<_> = entries
        .into_iter()
        .filter_map(DiskPayload::writable)
        .map(|entry| {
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
            let mut saved = json!([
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
            ]);
            if let Some(fields) = saved.as_array_mut()
                && !entry.sizes.is_empty()
            {
                fields.push(json!(entry.sizes));
            }
            saved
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

/// Absent from a file written without them.
fn decode_sizes(value: &Value) -> Vec<(u64, [u32; 2])> {
    let sizes: Vec<(u64, [u32; 2])> = serde_json::from_value(value.clone()).unwrap_or_default();
    sizes
        .into_iter()
        .filter(|(_, [width, height])| {
            codenomad_client::files::images::transcript_dimensions(
                *width as usize,
                *height as usize,
            )
        })
        .take(MAX_SAVED)
        .collect()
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
                (Some(id), Some(offset))
                    if super::valid_row_id(id) && offset.abs() <= MAX_OFFSET =>
                {
                    Bookmark::Message {
                        id: id.into(),
                        offset: offset as f32,
                    }
                }
                _ => Bookmark::Latest,
            };
            if !scope.valid()
                || (scope.placement.is_empty() || cfg!(target_arch = "wasm32")) && !rows.is_empty()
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
                sizes: decode_sizes(&value[9]),
            })
        })
        .collect()
}

fn install(cache: &mut super::Cache, entries: Vec<Entry>) {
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

#[cfg(target_arch = "wasm32")]
fn checkpoint_tab(s: &mut State) {
    let Some(store) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.transcript_cache_store())
    else {
        return;
    };
    let cache = &mut *s.session_snapshots;
    if !std::mem::replace(&mut cache.disk.started, true)
        && let Some(bytes) = store.reading_places()
    {
        install(cache, decode(bytes.as_bytes()));
    }
    cache.drop_outdated_rows();
    if std::mem::take(&mut cache.disk.dirty) {
        store.save_reading_places(&encode(DiskPayload::from_entries(&cache.entries, true)));
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn poll(s: &mut State, _: f64, _: &mut rune::Tx) {
    checkpoint_tab(s);
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn flush(s: &mut State) {
    if let Some(mut place) = super::recordable(s)
        && s.session_snapshots.moved(&place.scope, &place.bookmark)
    {
        place.with_rows = false;
        super::record(s, place);
    }
    checkpoint_tab(s);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn poll(s: &mut State, now: f64, tx: &mut rune::Tx) {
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
        install(cache, entries);
    }
    if cache
        .disk
        .saving
        .as_ref()
        .is_some_and(|rx| rx.try_recv() != Err(codenomad_client::TryRecvError::Empty))
    {
        cache.disk.saving = None;
    }
    cache.drop_outdated_rows();
    let moving = cache.still_at - now;
    if moving > 0.0 && !cache.disk.removed {
        if cache.disk.dirty {
            tx.wake_after(std::time::Duration::from_secs_f64(moving));
        }
    } else if cache.disk.saving.is_none() && std::mem::take(&mut cache.disk.dirty) {
        let write = save(cache, store);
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

#[cfg(not(target_arch = "wasm32"))]
fn save(cache: &mut super::Cache, store: &Store) -> impl Future<Output = ()> + Send + 'static {
    #[cfg(test)]
    {
        cache.disk.writes += 1;
    }
    cache.disk.removed = false;
    let payloads = DiskPayload::from_entries(&cache.entries, false);
    let write = store.start_save_startup_cache(FILE, FILE_BYTES, move || encode(payloads));
    async move {
        let _ = write.await;
    }
}

/// Closing leaves no frame to write from: the place on screen and what is owed go out before.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn flush(s: &mut State) {
    super::remember(s);
    let Some(store) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.transcript_cache_store())
    else {
        return;
    };
    let cache = &mut *s.session_snapshots;
    // One budget for both waits: closing is held no longer.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    // Writes are not ordered: one started beside an earlier one could be replaced by it.
    if let Some(saving) = cache.disk.saving.take()
        && platform::block_on(async { tokio::time::timeout_at(deadline, saving.recv()).await })
            .is_err()
    {
        return;
    }
    // Before the file was read, what is held would replace the other conversations in it.
    if !cache.awaiting_saved_places() && std::mem::take(&mut cache.disk.dirty) {
        let write = save(cache, store);
        let _ = platform::block_on(async { tokio::time::timeout_at(deadline, write).await });
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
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
    let bytes = encode(DiskPayload::from_entries(&cache.entries, false));
    assert!(!String::from_utf8_lossy(&bytes).contains("technical content"));
    let mut restored = Cache::default();
    restored.insert(decode(&bytes).pop().unwrap());
    assert_eq!(restored.get(&scope).unwrap().messages[0].body, body);
    assert!(decode(&vec![0; FILE_BYTES + 1]).is_empty());
    assert!(decode(br#"[["unknown"]]"#).is_empty());
    // A place further than any layout reaches is not one.
    let place = |offset| {
        format!(r#"[["b","/c","ses-a","",false,[],null,null,["msg-1",{offset}]]]"#).into_bytes()
    };
    assert_eq!(decode(&place("-100")).len(), 1);
    assert!(decode(&place("-1e300")).is_empty());
    restored.remove_session("owned", "ses-known");
    assert!(restored.get(&scope).is_none());
}
