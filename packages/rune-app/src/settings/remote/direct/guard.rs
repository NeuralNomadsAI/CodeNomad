use super::{FlightStamp, Preferences};
use crate::backend::Backend;

pub(super) struct DirectFlightGuard {
    pub(super) backend: Backend,
    expected_server: Option<String>,
    prepared_gen: u64,
    prepared_stream_epoch: u64,
    prefs_auth: std::sync::Arc<std::sync::atomic::AtomicU64>,
    prefs_gen: u64,
    #[cfg(mobile)]
    marker_gen: u64,
}

impl DirectFlightGuard {
    pub(super) fn new(prefs: &Preferences, backend: &Backend, flight_stamp: &FlightStamp) -> Self {
        Self {
            backend: backend.clone(),
            expected_server: flight_stamp.1.clone(),
            prepared_gen: flight_stamp.2,
            prepared_stream_epoch: flight_stamp.3,
            prefs_auth: prefs.authority_handle(),
            prefs_gen: flight_stamp.4,
            #[cfg(mobile)]
            marker_gen: crate::platform::storage::android_startup_generation(),
        }
    }

    pub(super) fn still_ok(&self) -> bool {
        self.prefs_auth.load(std::sync::atomic::Ordering::SeqCst) == self.prefs_gen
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

    pub(super) async fn prepare(&self) -> bool {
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
