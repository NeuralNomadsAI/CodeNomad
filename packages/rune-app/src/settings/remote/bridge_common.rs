//! Shared flight guards, display helpers, and state classifiers for Direct bridge
//! disclosures (Discord and Slack) inside Settings -> Remote Access.
use super::Preferences;
use crate::backend::Backend;
use codenomad_client::direct::DirectThreadSummary;
use rune_theme_codenomad::select::SelectOption;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

pub(super) type FlightStamp = (String, Option<String>, u64, u64, u64);

pub(super) struct BridgeFlightGuard {
    backend: Backend,
    expected_server: Option<String>,
    prepared_gen: u64,
    prepared_stream_epoch: u64,
    prefs_auth: Arc<AtomicU64>,
    prefs_gen: u64,
    #[cfg(mobile)]
    marker_gen: u64,
}

impl BridgeFlightGuard {
    pub(super) fn new(prefs: &Preferences, backend: &Backend, stamp: &FlightStamp) -> Self {
        Self {
            backend: backend.clone(),
            expected_server: stamp.1.clone(),
            prepared_gen: stamp.2,
            prepared_stream_epoch: stamp.3,
            prefs_auth: prefs.authority_handle(),
            prefs_gen: stamp.4,
            #[cfg(mobile)]
            marker_gen: crate::platform::storage::android_startup_generation(),
        }
    }

    fn still_ok(&self) -> bool {
        self.prefs_auth.load(Ordering::SeqCst) == self.prefs_gen
            && self.backend.client.drop_generation() == self.prepared_gen
            && self.backend.client.stream_drop_epoch() == self.prepared_stream_epoch
            && crate::settings::ServerOwner::backend_verified(&self.backend)
            && self
                .expected_server
                .as_deref()
                .is_none_or(|id| self.backend.client.server_identity() == Some(id))
    }

    pub(super) async fn attest(&self) -> bool {
        self.still_ok()
            && (!self.backend.client.tracks_server_attestation()
                || self.backend.attest_server().await.is_ok())
            && self.still_ok()
    }

    pub(super) async fn prepare_write(&self) -> bool {
        #[cfg(mobile)]
        let marker_ok =
            crate::platform::storage::persist_unconfirmed_preference_writes(self.marker_gen)
                .await
                .is_ok();
        #[cfg(not(mobile))]
        let marker_ok = true;
        marker_ok && self.attest().await
    }
}

pub(super) fn current_stamp(prefs: &Preferences, backend: &Backend) -> FlightStamp {
    (
        backend.client_id.clone(),
        backend.client.server_identity().map(str::to_owned),
        backend.client.drop_generation(),
        backend.client.stream_drop_epoch(),
        prefs.authority_handle().load(Ordering::SeqCst),
    )
}

/// Until then every read would come back stale: cards wait instead of asking again.
pub(super) fn can_read(prefs: &Preferences, backend: &Backend) -> bool {
    !prefs.transport_lost() && crate::settings::ServerOwner::backend_verified(backend)
}

pub(super) fn stamp_matches(prefs: &Preferences, backend: &Backend, stamp: &FlightStamp) -> bool {
    can_read(prefs, backend)
        && stamp.0 == backend.client_id
        && stamp.1.as_deref() == backend.client.server_identity()
        && stamp.2 == backend.client.drop_generation()
        && stamp.3 == backend.client.stream_drop_epoch()
        && stamp.4 == prefs.authority_handle().load(Ordering::SeqCst)
}

pub(super) fn thread_display_name(thread: &DirectThreadSummary) -> String {
    if let Some(label) = thread.label.as_deref().filter(|s| !s.trim().is_empty()) {
        return label.to_owned();
    }
    if !thread.title.trim().is_empty() {
        return thread.title.clone();
    }
    thread.id.clone()
}

pub(super) fn build_unbound_thread_options(unbound: &[&DirectThreadSummary]) -> Vec<SelectOption> {
    let raw_names: Vec<String> = unbound.iter().map(|th| thread_display_name(th)).collect();
    let mut name_counts: HashMap<&str, usize> = HashMap::with_capacity(raw_names.len());
    for name in &raw_names {
        *name_counts.entry(name.as_str()).or_insert(0) += 1;
    }
    unbound
        .iter()
        .zip(raw_names.iter())
        .map(|(th, name)| {
            let label = if name_counts.get(name.as_str()).copied().unwrap_or(0) > 1 {
                format!("{name} ({})", th.id)
            } else {
                name.clone()
            };
            SelectOption::new(&th.id, label)
        })
        .collect()
}
