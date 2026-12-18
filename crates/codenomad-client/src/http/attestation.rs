use super::{DropTable, Http, MAX_TRACKED_DROPS};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, AtomicUsize, Ordering},
};

#[derive(Default)]
pub(super) struct ObservedCapabilities {
    generation: u64,
    seq: u64,
    atomic_settings: bool,
    names: Vec<String>,
    // Settings-only observations can advance generation without reading /api/meta.
    platform: Option<(u64, String)>,
}

struct GuardState {
    opened: bool,
    closed: bool,
    recorded: bool,
    counted: bool,
}

pub(crate) struct StreamDropGuard {
    drops: DropTable,
    client_id: String,
    open_streams: Arc<AtomicUsize>,
    drop_generation: Arc<AtomicU64>,
    state: Mutex<GuardState>,
}

impl StreamDropGuard {
    pub(crate) fn try_mark_open(&self, client: &Http, count_open_stream: bool) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.closed || state.opened {
            return false;
        }
        state.opened = true;
        state.counted = count_open_stream;
        if count_open_stream {
            self.open_streams.fetch_add(1, Ordering::SeqCst);
        }
        client.mark_stream_opened(&self.client_id);
        true
    }

    pub(crate) fn close_and_revoke(
        &self,
        client: &Http,
        _count_open_stream: bool,
        record_drop: bool,
    ) {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        let was_open = std::mem::replace(&mut state.opened, false);
        if std::mem::replace(&mut state.counted, false)
            && self.open_streams.fetch_sub(1, Ordering::SeqCst) == 1
        {
            self.drop_generation.fetch_add(1, Ordering::SeqCst);
        }
        if record_drop && !state.recorded {
            state.recorded = true;
            client.record_transport_drop(&self.client_id, was_open);
        }
    }
}

impl Drop for StreamDropGuard {
    fn drop(&mut self) {
        {
            let mut state = self.state.lock().unwrap();
            state.closed = true;
            state.opened = false;
            if std::mem::replace(&mut state.counted, false)
                && self.open_streams.fetch_sub(1, Ordering::SeqCst) == 1
            {
                self.drop_generation.fetch_add(1, Ordering::SeqCst);
            }
        }
        let mut drops = self.drops.lock().unwrap();
        if let Some((_, _, active, _, _)) = drops
            .iter_mut()
            .find(|(id, _, _, _, _)| id == &self.client_id)
        {
            *active = active.saturating_sub(1);
        }
    }
}

pub struct ClientDropWatch {
    drops: DropTable,
    client_ids: Vec<String>,
}

impl Drop for ClientDropWatch {
    fn drop(&mut self) {
        let mut drops = self.drops.lock().unwrap();
        for client_id in &self.client_ids {
            if let Some((_, _, active, _, _)) =
                drops.iter_mut().find(|(id, _, _, _, _)| id == client_id)
            {
                *active = active.saturating_sub(1);
            }
        }
    }
}

impl Http {
    pub(crate) fn sse_hub(&self) -> &Arc<crate::stream::Hub> {
        &self.7
    }
    pub fn location_revision(&self, workspace: &str, session: Option<&str>) -> u64 {
        self.7.location_revision(workspace, session)
    }
    pub fn workspace_upstream_healthy(&self, workspace: &str) -> bool {
        self.7.workspace_upstream_healthy(workspace)
    }
    pub fn location_state(&self, workspace: &str, session: Option<&str>) -> (u64, bool) {
        self.7.location_state(workspace, session)
    }
    pub(crate) fn preferences_notices(&self) -> Arc<[AtomicU64; 3]> {
        self.4.clone()
    }
    pub fn preferences_revision(&self, owner: crate::settings::Owner) -> u64 {
        self.4[owner.index()].load(Ordering::SeqCst)
    }
    #[cfg(test)]
    pub(crate) fn open_streams_counter(&self) -> Arc<AtomicUsize> {
        self.6.open_streams.clone()
    }
    fn evict_inactive(drops: &mut Vec<(String, u64, usize, bool, bool)>) {
        while drops.len() >= MAX_TRACKED_DROPS {
            if let Some(index) = drops
                .iter()
                .position(|(_, count, active, _, _)| *active == 0 && *count == 0)
                .or_else(|| drops.iter().position(|(_, _, active, _, _)| *active == 0))
            {
                drops.remove(index);
            } else {
                break;
            }
        }
    }
    pub(crate) fn track_stream(&self, client_id: &str) -> StreamDropGuard {
        let mut drops = self.5.lock().unwrap();
        if let Some((_, _, active, _, _)) =
            drops.iter_mut().find(|(id, _, _, _, _)| id == client_id)
        {
            *active += 1;
        } else {
            Self::evict_inactive(&mut drops);
            drops.push((client_id.to_owned(), 0, 1, false, false));
        }
        StreamDropGuard {
            drops: self.5.clone(),
            client_id: client_id.to_owned(),
            open_streams: self.6.open_streams.clone(),
            drop_generation: self.6.drop_generation.clone(),
            state: Mutex::new(GuardState {
                opened: false,
                closed: false,
                recorded: false,
                counted: false,
            }),
        }
    }
    pub fn watch_drops(&self, client_ids: &[String]) -> ClientDropWatch {
        let mut pinned = Vec::new();
        let mut drops = self.5.lock().unwrap();
        for client_id in client_ids {
            if pinned.iter().any(|existing| existing == client_id) {
                continue;
            }
            if let Some((_, _, active, _, _)) =
                drops.iter_mut().find(|(id, _, _, _, _)| id == client_id)
            {
                *active += 1;
            } else {
                Self::evict_inactive(&mut drops);
                drops.push((client_id.clone(), 0, 1, false, false));
            }
            pinned.push(client_id.clone());
        }
        ClientDropWatch {
            drops: self.5.clone(),
            client_ids: pinned,
        }
    }
    pub(crate) fn mark_stream_opened(&self, client_id: &str) {
        let mut drops = self.5.lock().unwrap();
        if let Some((_, _, _, in_outage, reconnect_noted)) =
            drops.iter_mut().find(|(id, _, _, _, _)| id == client_id)
        {
            *in_outage = false;
            *reconnect_noted = false;
        }
        drop(drops);
        self.clear_etag_cache();
    }
    pub(crate) fn record_transport_drop(&self, client_id: &str, was_open: bool) {
        let mut drops = self.5.lock().unwrap();
        let physical_outage = self.6.open_streams.load(Ordering::SeqCst) == 0;
        let mut bumped_epoch = false;
        if let Some((_, count, _, in_outage, reconnect_noted)) =
            drops.iter_mut().find(|(id, _, _, _, _)| id == client_id)
        {
            if was_open || !*in_outage {
                if physical_outage {
                    self.6.stream_drop_epoch.fetch_add(1, Ordering::SeqCst);
                    bumped_epoch = true;
                }
                *count += 1;
                *in_outage = true;
                *reconnect_noted = false;
            }
        } else {
            if physical_outage {
                self.6.stream_drop_epoch.fetch_add(1, Ordering::SeqCst);
                bumped_epoch = true;
            }
            Self::evict_inactive(&mut drops);
            drops.push((client_id.to_owned(), 1, 0, true, false));
        }
        drop(drops);
        self.clear_etag_cache();
        if bumped_epoch {
            self.7.notify_fence();
        }
    }
    pub(crate) fn note_reconnect_attempt(&self, client_id: &str) {
        let mut drops = self.5.lock().unwrap();
        let physical_outage = self.6.open_streams.load(Ordering::SeqCst) == 0;
        let mut bumped_epoch = false;
        if let Some((_, _, _, _, reconnect_noted)) =
            drops.iter_mut().find(|(id, _, _, _, _)| id == client_id)
        {
            if !*reconnect_noted {
                *reconnect_noted = true;
                if physical_outage {
                    self.6.stream_drop_epoch.fetch_add(1, Ordering::SeqCst);
                    bumped_epoch = true;
                }
            }
        } else {
            Self::evict_inactive(&mut drops);
            drops.push((client_id.to_owned(), 0, 0, false, true));
            if physical_outage {
                self.6.stream_drop_epoch.fetch_add(1, Ordering::SeqCst);
                bumped_epoch = true;
            }
        }
        drop(drops);
        self.clear_etag_cache();
        if bumped_epoch {
            self.7.notify_fence();
        }
    }
    pub(crate) fn observed_capability_stamp(&self) -> (u64, u64) {
        let state = self.6.observed.lock().unwrap();
        (state.generation, state.seq)
    }
    pub fn stream_drop_epoch(&self) -> u64 {
        self.6.stream_drop_epoch.load(Ordering::SeqCst)
    }
    pub fn has_unattested_stream_drop(&self) -> bool {
        self.6.attested_drop_epoch.load(Ordering::SeqCst)
            < self.6.stream_drop_epoch.load(Ordering::SeqCst)
    }
    pub(crate) fn mark_drop_epoch_attested(&self, drop_epoch: u64) {
        self.6
            .attested_drop_epoch
            .fetch_max(drop_epoch, Ordering::SeqCst);
    }
    pub fn transport_drops(&self, client_id: &str) -> u64 {
        self.5
            .lock()
            .unwrap()
            .iter()
            .find(|(id, _, _, _, _)| id == client_id)
            .map_or(0, |(_, count, _, _, _)| *count)
    }
    pub fn is_in_outage(&self, client_id: &str) -> bool {
        self.5
            .lock()
            .unwrap()
            .iter()
            .find(|(id, _, _, _, _)| id == client_id)
            .is_some_and(|(_, _, _, in_outage, _)| *in_outage)
    }
    pub fn transport_drops_sum(&self, client_ids: &[String]) -> u64 {
        let drops = self.5.lock().unwrap();
        client_ids
            .iter()
            .map(|client_id| {
                drops
                    .iter()
                    .find(|(id, _, _, _, _)| id == client_id)
                    .map_or(0, |(_, count, _, _, _)| *count)
            })
            .sum()
    }
    pub(crate) fn children(&self) -> &crate::stream::Children {
        &self.2
    }
    pub fn server_identity(&self) -> Option<&str> {
        self.1.get().map(String::as_str)
    }
    pub fn server_platform(&self) -> Option<String> {
        let state = self.6.observed.lock().unwrap();
        let (generation, platform) = state.platform.as_ref()?;
        (*generation == self.drop_generation() && !self.server_identity_mismatch())
            .then(|| platform.clone())
    }
    pub fn supports(&self, capability: &str) -> bool {
        let state = self.6.observed.lock().unwrap();
        !self.server_identity_mismatch() && state.names.iter().any(|item| item == capability)
    }
    pub fn require_attestation(&self) {
        self.6.required.store(true, Ordering::SeqCst);
    }
    pub(crate) fn revoke_server_attestation_at(&self, generation: u64, seq: u64) -> bool {
        let state = self.6.observed.lock().unwrap();
        let revoked = seq >= state.seq
            && self
                .6
                .drop_generation
                .compare_exchange(
                    generation,
                    generation + 1,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
                .is_ok();
        drop(state);
        if revoked {
            self.clear_etag_cache();
        }
        revoked
    }
    #[cfg(test)]
    pub(crate) fn attest(&self, id: &str, capabilities: Vec<String>) -> bool {
        let (generation, seq, _) = self.begin_meta_probe();
        self.observe_server_meta_at(id, capabilities, None, generation, seq, true)
    }
    pub(crate) fn record_server_identity_mismatch(&self, generation: u64, seq: u64) -> bool {
        let state = self.6.observed.lock().unwrap();
        if seq >= state.seq
            && self
                .6
                .drop_generation
                .compare_exchange(
                    generation,
                    generation + 1,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
                .is_ok()
        {
            self.6.identity_mismatch.store(true, Ordering::SeqCst);
            drop(state);
            self.clear_etag_cache();
            self.7.notify_fence();
            true
        } else {
            false
        }
    }
    pub(crate) fn observe_server_meta_at(
        &self,
        id: &str,
        capabilities: Vec<String>,
        platform: Option<&str>,
        generation: u64,
        seq: u64,
        attest: bool,
    ) -> bool {
        let mut state = self.6.observed.lock().unwrap();
        if generation != self.drop_generation() || self.server_identity_mismatch() {
            return false;
        }
        if seq < state.seq {
            return self.server_identity() == Some(id);
        }
        if self.server_identity().is_some_and(|current| current != id) {
            drop(state);
            self.record_server_identity_mismatch(generation, seq);
            return false;
        }
        if attest {
            self.1.get_or_init(|| id.to_owned());
        }
        let supports = |name: &str| capabilities.iter().any(|cap| cap == name);
        self.3.store(supports("service-usage"), Ordering::Relaxed);
        state.generation = generation;
        state.seq = seq;
        state.atomic_settings = supports("settings-atomic-patches");
        if self.server_identity().is_some() {
            state.names = capabilities;
            state.platform = platform
                .filter(|os| {
                    !os.is_empty() && os.len() <= 64 && os.bytes().all(|b| b.is_ascii_graphic())
                })
                .map(|os| (generation, os.to_owned()));
        }
        drop(state);
        self.clear_etag_cache();
        true
    }
    pub fn server_identity_mismatch(&self) -> bool {
        self.6.identity_mismatch.load(Ordering::SeqCst)
    }
    pub fn supports_service_usage(&self) -> bool {
        self.3.load(Ordering::Relaxed)
    }
    pub fn drop_generation(&self) -> u64 {
        self.6.drop_generation.load(Ordering::SeqCst)
    }
    pub(crate) fn begin_meta_probe(&self) -> (u64, u64, u64) {
        let generation = self.6.drop_generation.load(Ordering::SeqCst);
        let seq = self.6.probe_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let drop_epoch = self.6.stream_drop_epoch.load(Ordering::SeqCst);
        (generation, seq, drop_epoch)
    }
    pub fn supports_atomic_settings_patches(&self) -> bool {
        let current = self.6.drop_generation.load(Ordering::SeqCst);
        let state = self.6.observed.lock().unwrap();
        state.atomic_settings && state.generation == current
    }
    pub fn needs_capability_recheck(&self) -> bool {
        let current = self.6.drop_generation.load(Ordering::SeqCst);
        let state = self.6.observed.lock().unwrap();
        let required = self.6.required.load(Ordering::SeqCst);
        (required && self.server_identity().is_none())
            || ((required || state.seq != 0) && state.generation < current)
    }
    pub fn attestation_revoked(&self) -> bool {
        let current = self.6.drop_generation.load(Ordering::SeqCst);
        let state = self.6.observed.lock().unwrap();
        let required = self.6.required.load(Ordering::SeqCst);
        (required || state.seq != 0) && state.generation < current
    }
    pub fn tracks_server_attestation(&self) -> bool {
        self.6.required.load(Ordering::SeqCst)
            || self.server_identity().is_some()
            || self.6.observed.lock().unwrap().seq != 0
    }
    #[cfg(test)]
    pub(crate) fn observe_capabilities_at(
        &self,
        generation: u64,
        seq: u64,
        service_usage: bool,
        atomic_settings: bool,
    ) -> bool {
        let mut state = self.6.observed.lock().unwrap();
        if generation == self.drop_generation() && seq >= state.seq {
            self.3.store(service_usage, Ordering::Relaxed);
            state.generation = generation;
            state.seq = seq;
            state.atomic_settings = atomic_settings;
            true
        } else {
            false
        }
    }
    pub fn observe_atomic_settings_patches(&self, advertised: bool) {
        let mut state = self.6.observed.lock().unwrap();
        let current = self.6.drop_generation.load(Ordering::SeqCst);
        let seq = self.6.probe_seq.fetch_add(1, Ordering::SeqCst) + 1;
        state.generation = current;
        state.seq = seq;
        state.atomic_settings = advertised;
    }
}
