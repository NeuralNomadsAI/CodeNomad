//! Preferences -> SideCars: list, live status via SSE, add/edit/delete, open in preview or external.
use super::preferences::Preferences;
use crate::{platform, strings::t};
use codenomad_client::{
    Receiver, bounded,
    sidecars::{self, PrefixMode, SideCar, SideCarInput},
    transport::WorkspaceEvent,
};
use rune::{El, TextEdit, col};
use rune_theme_codenomad::{
    Space,
    layout::{self, Layout},
    settings as chrome, web_preview as theme,
};
use std::{cell::RefCell, rc::Rc};

enum LoadOutcome {
    Loaded(Result<Vec<SideCar>, String>),
}

/// SideCar open intent bound to the exact verified backend, server owner, transport generation,
/// and preferences binding epoch that listed it.
pub(crate) struct PendingSideCarOpen {
    pub sidecar: SideCar,
    pub backend: crate::backend::Backend,
    pub owner: super::ServerOwner,
    pub binding_epoch: u64,
    pub drop_generation: u64,
    pub stream_drop_epoch: u64,
}

/// Snapshot of the backend connection, verified server identity, and transport generation when a SideCars list load started.
#[derive(Clone, PartialEq, Eq)]
struct LoadStamp {
    owner: String,
    expected_server: Option<String>,
    drop_generation: u64,
    stream_drop_epoch: u64,
    seq: u64,
}

impl LoadStamp {
    fn for_backend(backend: &crate::backend::Backend, seq: u64) -> Self {
        Self {
            owner: backend.client_id.clone(),
            expected_server: backend.client.server_identity().map(str::to_owned),
            drop_generation: backend.client.drop_generation(),
            stream_drop_epoch: backend.client.stream_drop_epoch(),
            seq,
        }
    }

    fn matches(&self, backend: &crate::backend::Backend) -> bool {
        self.owner == backend.client_id
            && self.drop_generation == backend.client.drop_generation()
            && self.stream_drop_epoch == backend.client.stream_drop_epoch()
            && self
                .expected_server
                .as_deref()
                .is_none_or(|id| backend.client.server_identity() == Some(id))
    }
}

/// Shared live SideCars cache owned by `Preferences` so main window & Preferences window stay in sync.
#[derive(Default)]
pub(crate) struct SharedSideCars {
    owner: Option<String>,
    items: Vec<SideCar>,
    loading: bool,
    loaded: bool,
    parked: bool,
    error: Option<String>,
    next_load_seq: u64,
    last_ok_load: Option<LoadStamp>,
    last_failed_load: Option<LoadStamp>,
    flight: Option<(LoadStamp, Receiver<LoadOutcome>)>,
    pending_open: Option<PendingSideCarOpen>,
    uncertain: Option<UncertainSideCarWrite>,
}

impl SharedSideCars {
    #[cfg(any(target_arch = "wasm32", target_os = "android", test))]
    pub(super) fn has_unconfirmed(&self) -> bool {
        self.uncertain.is_some()
    }

    #[cfg(any(target_os = "android", test))]
    pub(super) fn has_unacknowledged_unconfirmed(&self) -> bool {
        self.uncertain
            .as_ref()
            .is_some_and(|u| !u.close_warning_acknowledged)
    }

    #[cfg(any(target_os = "android", test))]
    pub(super) fn acknowledge_close_warning(&mut self) {
        if let Some(uncertain) = &mut self.uncertain {
            uncertain.close_warning_acknowledged = true;
        }
    }

    pub(super) fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }

    pub(crate) fn items(&self) -> &[SideCar] {
        &self.items
    }

    pub(crate) fn loading(&self) -> bool {
        self.loading
    }

    pub(crate) fn loaded(&self) -> bool {
        self.loaded
    }

    pub(crate) fn parked(&self) -> bool {
        self.parked
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn request_open(
        &mut self,
        pending: PendingSideCarOpen,
        main_wake: Option<&rune::Waker>,
    ) {
        self.pending_open = Some(pending);
        if let Some(wake) = main_wake {
            wake();
        }
    }

    pub(crate) fn take_pending_open(&mut self) -> Option<PendingSideCarOpen> {
        self.pending_open.take()
    }

    pub(crate) fn reset_for_owner(&mut self, owner: Option<&str>) {
        if self.owner.as_deref() != owner
            || (owner.is_none()
                && (!self.items.is_empty()
                    || self.loaded
                    || self.parked
                    || self.error.is_some()
                    || self.flight.is_some()
                    || self.pending_open.is_some()))
        {
            self.owner = owner.map(str::to_owned);
            self.items.clear();
            self.loading = false;
            self.loaded = false;
            self.parked = false;
            self.error = None;
            self.last_ok_load = None;
            self.last_failed_load = None;
            self.flight = None;
            self.pending_open = None;
        }
    }

    pub(crate) fn upsert(&mut self, sidecar: SideCar) {
        if let Some(slot) = self.items.iter_mut().find(|item| item.id == sidecar.id) {
            *slot = sidecar;
        } else {
            self.items.push(sidecar);
        }
        self.items
            .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    }

    pub(crate) fn remove(&mut self, id: &str) {
        self.items.retain(|item| item.id != id);
    }

    pub(crate) fn apply_event(&mut self, event: WorkspaceEvent) -> bool {
        if !self.loaded {
            return false;
        }
        match event {
            WorkspaceEvent::SidecarUpdated(sidecar) => {
                self.upsert(sidecar);
                true
            }
            WorkspaceEvent::SidecarRemoved { id } => {
                let before = self.items.len();
                self.remove(&id);
                self.items.len() != before
            }
            _ => false,
        }
    }

    pub(crate) fn ok_load_seq_for(&self, backend: &crate::backend::Backend) -> Option<u64> {
        self.last_ok_load
            .as_ref()
            .filter(|stamp| stamp.matches(backend))
            .map(|stamp| stamp.seq)
    }

    pub(crate) fn failed_load_seq_for(&self, backend: &crate::backend::Backend) -> Option<u64> {
        self.last_failed_load
            .as_ref()
            .filter(|stamp| stamp.matches(backend))
            .map(|stamp| stamp.seq)
    }

    fn drop_stale_flight(&mut self, backend: &crate::backend::Backend) {
        if self
            .flight
            .as_ref()
            .is_some_and(|(stamp, _)| !stamp.matches(backend))
        {
            self.flight = None;
            self.loading = false;
        }
    }

    pub(crate) fn ensure_loaded(
        &mut self,
        backend: Option<&crate::backend::Backend>,
        wake: Option<&rune::Waker>,
        force: bool,
    ) -> bool {
        let Some(backend) = backend else {
            self.reset_for_owner(None);
            return false;
        };
        self.reset_for_owner(Some(&backend.client_id));
        self.drop_stale_flight(backend);
        if self.flight.is_some() || ((self.loaded || self.parked) && !force) {
            return false;
        }
        self.start_load(backend, wake);
        true
    }

    /// Starts a fresh post-mutation `GET /api/sidecars` only when no older load is in flight,
    /// returning its monotonic sequence number so callers never settle against an older read.
    pub(crate) fn request_fresh_load(
        &mut self,
        backend: Option<&crate::backend::Backend>,
        wake: Option<&rune::Waker>,
    ) -> Option<u64> {
        let backend = backend?;
        self.reset_for_owner(Some(&backend.client_id));
        self.drop_stale_flight(backend);
        if self.flight.is_some() {
            return None;
        }
        Some(self.start_load(backend, wake))
    }

    fn start_load(&mut self, backend: &crate::backend::Backend, wake: Option<&rune::Waker>) -> u64 {
        self.loading = true;
        self.parked = false;
        self.error = None;
        self.next_load_seq = self.next_load_seq.wrapping_add(1).max(1);
        let seq = self.next_load_seq;
        let (out, rx) = bounded(1);
        let stamp = LoadStamp::for_backend(backend, seq);
        let stamp_check = stamp.clone();
        self.flight = Some((stamp, rx));
        let backend = backend.clone();
        let wake = wake.cloned();
        let connect_error = t("rune.connect_error").to_owned();
        platform::spawn(async move {
            let attested_ok =
                || stamp_check.matches(&backend) && super::ServerOwner::backend_verified(&backend);
            // Re-attest live HTTP routing before and after listing when server attestation is
            // tracked so a replacement server on the same URL cannot falsely confirm a mutation.
            let result = if !attested_ok() {
                Err(connect_error)
            } else if backend.client.tracks_server_attestation()
                && (backend.attest_server().await.is_err() || !attested_ok())
            {
                Err(connect_error)
            } else {
                match sidecars::list(&backend).await {
                    Ok(items) => {
                        let post_ok = attested_ok()
                            && (!backend.client.tracks_server_attestation()
                                || backend.attest_server().await.is_ok())
                            && attested_ok();
                        if post_ok {
                            Ok(items)
                        } else {
                            Err(connect_error)
                        }
                    }
                    Err(e) => Err(e.to_string()),
                }
            };
            let _ = out.send(LoadOutcome::Loaded(result)).await;
            if let Some(wake) = wake {
                wake();
            }
        });
        seq
    }

    pub(crate) fn poll(&mut self, current_backend: Option<&crate::backend::Backend>) -> bool {
        let Some((stamp, rx)) = &self.flight else {
            return false;
        };
        let stale = current_backend.is_none_or(|backend| {
            !stamp.matches(backend) || !super::ServerOwner::backend_verified(backend)
        });
        if stale {
            self.flight = None;
            self.loading = false;
            return true;
        }
        let stamp = stamp.clone();
        match rx.try_recv() {
            Ok(LoadOutcome::Loaded(result)) => {
                self.flight = None;
                self.loading = false;
                match result {
                    Ok(items) => {
                        self.items = items;
                        self.loaded = true;
                        self.parked = false;
                        self.error = None;
                        self.last_ok_load = Some(stamp);
                    }
                    Err(err) => {
                        self.parked = true;
                        self.error = Some(err);
                        self.last_failed_load = Some(stamp);
                    }
                }
                true
            }
            Err(codenomad_client::TryRecvError::Closed) => {
                self.flight = None;
                self.loading = false;
                self.parked = true;
                self.last_failed_load = Some(stamp);
                true
            }
            Err(codenomad_client::TryRecvError::Empty) => false,
        }
    }

    #[cfg(test)]
    pub(crate) fn seed_for_test(&mut self, items: Vec<SideCar>) {
        self.items = items;
        self.loaded = true;
        self.loading = false;
        self.error = None;
    }

    #[cfg(test)]
    pub(crate) fn seed_for_test_with_owner(&mut self, owner: &str, items: Vec<SideCar>) {
        self.owner = Some(owner.to_owned());
        self.seed_for_test(items);
    }
}

enum MutationOutcome {
    Saved(SideCar),
    Deleted(String),
    Refused { is_form: bool, message: String },
    Uncertain { is_form: bool, message: String },
}

enum ExpectedSideCarOp {
    Saved {
        id: Option<String>,
        input: SideCarInput,
    },
    Deleted {
        id: String,
    },
}

enum ReconcileState {
    PendingStart,
    Waiting {
        seq: u64,
        drop_generation: u64,
        stream_drop_epoch: u64,
    },
    Failed {
        after_seq: u64,
        drop_generation: u64,
        stream_drop_epoch: u64,
    },
}

struct MutationFlight {
    owner: super::ServerOwner,
    binding_epoch: u64,
    prefs_gen: u64,
    drop_generation: u64,
    stream_drop_epoch: u64,
    is_form: bool,
    draft_rev: Option<u64>,
    expected_op: ExpectedSideCarOp,
    rx: Receiver<MutationOutcome>,
}

struct UncertainSideCarWrite {
    owner: super::ServerOwner,
    binding_epoch: u64,
    is_form: bool,
    draft_rev: Option<u64>,
    expected_op: ExpectedSideCarOp,
    reconcile: ReconcileState,
    #[cfg(any(target_os = "android", test))]
    close_warning_acknowledged: bool,
}

#[derive(PartialEq, Eq)]
struct FormFingerprint {
    editing_id: Option<String>,
    name: String,
    port: String,
    insecure: bool,
    prefix_mode: PrefixMode,
}

pub(super) struct SideCarsSection {
    name: TextEdit,
    port: TextEdit,
    insecure: bool,
    prefix_mode: PrefixMode,
    editing_id: Option<String>,
    form_binding: Option<(super::ServerOwner, u64)>,
    form_draft_rev: u64,
    last_draft_fingerprint: Option<FormFingerprint>,
    clean_edit_fingerprint: Option<FormFingerprint>,
    prefix_help_open: bool,
    direct_https_help_open: bool,
    form_error: Option<String>,
    action_error: Option<String>,
    #[cfg(any(target_arch = "wasm32", target_os = "android", test))]
    pending_hidden_failure: Option<String>,
    busy_id: Option<String>,
    submitting: bool,
    flight: Option<MutationFlight>,
}

impl Default for SideCarsSection {
    fn default() -> Self {
        Self {
            name: TextEdit::new(""),
            port: TextEdit::new("3000"),
            insecure: false,
            prefix_mode: PrefixMode::Strip,
            editing_id: None,
            form_binding: None,
            form_draft_rev: 0,
            last_draft_fingerprint: None,
            clean_edit_fingerprint: None,
            prefix_help_open: false,
            direct_https_help_open: false,
            form_error: None,
            action_error: None,
            #[cfg(any(target_arch = "wasm32", target_os = "android", test))]
            pending_hidden_failure: None,
            busy_id: None,
            submitting: false,
            flight: None,
        }
    }
}

impl SideCarsSection {
    pub(super) fn busy(&self) -> bool {
        self.submitting || self.flight.is_some()
    }

    #[cfg(any(target_arch = "wasm32", target_os = "android", test))]
    pub(super) fn take_hidden_failure(&mut self) -> Option<String> {
        self.pending_hidden_failure.take()
    }

    pub(super) fn close(&mut self) {
        self.prefix_help_open = false;
        self.direct_https_help_open = false;
        self.action_error = None;
    }

    fn form_fingerprint(&self) -> FormFingerprint {
        FormFingerprint {
            editing_id: self.editing_id.clone(),
            name: self.name.text.clone(),
            port: self.port.text.clone(),
            insecure: self.insecure,
            prefix_mode: self.prefix_mode,
        }
    }

    fn sync_form_draft_rev(&mut self) {
        let current = self.form_fingerprint();
        if self.last_draft_fingerprint.as_ref() != Some(&current) {
            if self.last_draft_fingerprint.is_some() {
                self.form_draft_rev = self.form_draft_rev.wrapping_add(1);
            }
            self.last_draft_fingerprint = Some(current);
        }
    }

    fn bump_form_draft_rev(&mut self) {
        self.form_draft_rev = self.form_draft_rev.wrapping_add(1);
        self.last_draft_fingerprint = Some(self.form_fingerprint());
    }

    fn reset_form(&mut self) {
        self.name = TextEdit::new("");
        self.port = TextEdit::new("3000");
        self.insecure = false;
        self.prefix_mode = PrefixMode::Strip;
        self.editing_id = None;
        self.form_binding = None;
        self.clean_edit_fingerprint = None;
        self.form_error = None;
        self.bump_form_draft_rev();
    }

    fn begin_edit(&mut self, sidecar: &SideCar, binding: (super::ServerOwner, u64)) {
        self.editing_id = Some(sidecar.id.clone());
        self.form_binding = Some(binding);
        self.name = TextEdit::new(&sidecar.name);
        self.port = TextEdit::new(&sidecar.port.to_string());
        self.insecure = sidecar.insecure;
        self.prefix_mode = sidecar.prefix_mode;
        self.form_error = None;
        self.action_error = None;
        self.bump_form_draft_rev();
        self.clean_edit_fingerprint = Some(self.form_fingerprint());
    }

    fn has_dirty_edit_draft(&self) -> bool {
        self.editing_id.is_some()
            && self.clean_edit_fingerprint.as_ref() != Some(&self.form_fingerprint())
    }

    fn record_form_binding(&mut self, binding: Option<(super::ServerOwner, u64)>) {
        if self.form_binding.is_none() {
            self.form_binding = binding;
        }
    }

    fn same_server_session(prefs: &Preferences, owner: &super::ServerOwner, epoch: u64) -> bool {
        prefs.binding_epoch() == epoch
            && prefs
                .backend
                .as_ref()
                .is_none_or(|backend| owner.same_backend_server(backend))
    }

    fn matches_owner(prefs: &Preferences, owner: &super::ServerOwner, epoch: u64) -> bool {
        !prefs.authentication_required()
            && prefs.can_retry()
            && !prefs.transport_lost()
            && prefs.binding_epoch() == epoch
            && prefs.sidecars_backend().is_some_and(|backend| {
                owner.verified_for_write(backend)
                    && prefs.sidecars.owner.as_deref() == Some(backend.client_id.as_str())
            })
    }

    fn matches_expected_op(items: &[SideCar], op: &ExpectedSideCarOp) -> bool {
        match op {
            ExpectedSideCarOp::Saved { id, input } => {
                let target_id = id.clone().or_else(|| sidecars::derive_id(&input.name));
                items.iter().any(|item| {
                    target_id.as_deref().is_none_or(|tid| item.id == tid)
                        && item.name == input.name
                        && item.port == input.port
                        && item.insecure == input.insecure
                        && item.prefix_mode == input.prefix_mode
                })
            }
            ExpectedSideCarOp::Deleted { id } => !items.iter().any(|item| item.id == *id),
        }
    }

    fn on_deleted_confirmed(&mut self, id: &str, draft_rev: Option<u64>) {
        self.sync_form_draft_rev();
        if self.editing_id.as_deref() == Some(id) {
            if draft_rev == Some(self.form_draft_rev) && !self.has_dirty_edit_draft() {
                self.reset_form();
            } else {
                self.editing_id = None;
                self.clean_edit_fingerprint = None;
                self.form_error = Some(t("sidecars.open.notFound").to_owned());
                self.bump_form_draft_rev();
            }
        }
        self.action_error = None;
    }

    fn record_mutation_error(&mut self, is_form: bool, message: String, active: bool) {
        #[cfg(any(target_arch = "wasm32", target_os = "android", test))]
        if !active {
            self.pending_hidden_failure = Some(message.clone());
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", test)))]
        let _ = active;
        if is_form {
            self.form_error = Some(message);
        } else {
            self.action_error = Some(message);
        }
    }

    pub(super) fn poll(&mut self, prefs: &mut Preferences, active: bool) -> bool {
        use std::sync::atomic::Ordering;
        let mut changed = false;
        self.sync_form_draft_rev();
        if let Some((owner, epoch)) = &mut self.form_binding {
            if !Self::same_server_session(prefs, owner, *epoch) {
                self.reset_form();
                changed = true;
            } else if let Some(backend) = prefs.sidecars_backend()
                && owner.verified_for_write(backend)
            {
                owner.adopt_same_server(backend);
            }
        }
        if active {
            let wake = prefs
                .window_wake
                .clone()
                .or_else(|| prefs.main_wake.clone());
            let backend = prefs.sidecars_backend().cloned();
            changed |= prefs
                .sidecars
                .ensure_loaded(backend.as_ref(), wake.as_ref(), false);
        }
        let settled = match &self.flight {
            Some(flight) => match flight.rx.try_recv() {
                Ok(outcome) => Some(Ok(outcome)),
                Err(codenomad_client::TryRecvError::Closed) => Some(Err(())),
                Err(codenomad_client::TryRecvError::Empty) => None,
            },
            None => None,
        };
        if let Some(received) = settled {
            let flight = self.flight.take().unwrap();
            self.submitting = false;
            self.busy_id = None;
            let same_dispatch = Self::matches_owner(prefs, &flight.owner, flight.binding_epoch)
                && prefs.authority_handle().load(Ordering::SeqCst) == flight.prefs_gen
                && prefs.sidecars_backend().is_some_and(|backend| {
                    backend.client.drop_generation() == flight.drop_generation
                        && backend.client.stream_drop_epoch() == flight.stream_drop_epoch
                });
            if same_dispatch {
                match received {
                    Ok(MutationOutcome::Saved(sidecar)) => {
                        prefs.sidecars.upsert(sidecar);
                        prefs.sidecars.uncertain = None;
                        if flight.draft_rev == Some(self.form_draft_rev) {
                            self.reset_form();
                        }
                    }
                    Ok(MutationOutcome::Deleted(id)) => {
                        prefs.sidecars.remove(&id);
                        prefs.sidecars.uncertain = None;
                        self.on_deleted_confirmed(&id, flight.draft_rev);
                    }
                    Ok(MutationOutcome::Refused { is_form, message }) => {
                        self.record_mutation_error(is_form, message, active);
                    }
                    Ok(MutationOutcome::Uncertain { is_form, message }) => {
                        prefs.sidecars.uncertain = Some(UncertainSideCarWrite {
                            owner: flight.owner,
                            binding_epoch: flight.binding_epoch,
                            is_form,
                            draft_rev: flight.draft_rev,
                            expected_op: flight.expected_op,
                            reconcile: ReconcileState::PendingStart,
                            #[cfg(any(target_os = "android", test))]
                            close_warning_acknowledged: false,
                        });
                        self.record_mutation_error(is_form, message, active);
                    }
                    Err(()) => {
                        prefs.sidecars.uncertain = Some(UncertainSideCarWrite {
                            owner: flight.owner,
                            binding_epoch: flight.binding_epoch,
                            is_form: flight.is_form,
                            draft_rev: flight.draft_rev,
                            expected_op: flight.expected_op,
                            reconcile: ReconcileState::PendingStart,
                            #[cfg(any(target_os = "android", test))]
                            close_warning_acknowledged: false,
                        });
                        self.record_mutation_error(
                            flight.is_form,
                            t("rune.connect_error").to_owned(),
                            active,
                        );
                    }
                }
            } else if Self::same_server_session(prefs, &flight.owner, flight.binding_epoch) {
                // Auth or transport dropped after dispatch (or reconnected before poll): do not
                // publish a pre-drop response over a newer list; reconcile against a fresh list.
                prefs.sidecars.uncertain = Some(UncertainSideCarWrite {
                    owner: flight.owner,
                    binding_epoch: flight.binding_epoch,
                    is_form: flight.is_form,
                    draft_rev: flight.draft_rev,
                    expected_op: flight.expected_op,
                    reconcile: ReconcileState::PendingStart,
                    #[cfg(any(target_os = "android", test))]
                    close_warning_acknowledged: false,
                });
                self.record_mutation_error(
                    flight.is_form,
                    t("rune.connect_error").to_owned(),
                    active,
                );
            } else {
                prefs.sidecars.uncertain = None;
                self.record_mutation_error(
                    flight.is_form,
                    t("rune.connect_error").to_owned(),
                    active,
                );
            }
            changed = true;
        }
        if let Some(mut uncertain) = prefs.sidecars.uncertain.take() {
            if !Self::same_server_session(prefs, &uncertain.owner, uncertain.binding_epoch) {
                changed = true;
            } else if Self::matches_owner(prefs, &uncertain.owner, uncertain.binding_epoch)
                && let Some(backend) = prefs.sidecars_backend().cloned()
            {
                let cur_gen = backend.client.drop_generation();
                let cur_stream = backend.client.stream_drop_epoch();
                match uncertain.reconcile {
                    ReconcileState::Waiting {
                        drop_generation,
                        stream_drop_epoch,
                        ..
                    }
                    | ReconcileState::Failed {
                        drop_generation,
                        stream_drop_epoch,
                        ..
                    } if drop_generation != cur_gen || stream_drop_epoch != cur_stream => {
                        uncertain.reconcile = ReconcileState::PendingStart;
                        changed = true;
                    }
                    _ => {}
                }
                match uncertain.reconcile {
                    ReconcileState::PendingStart => {
                        let wake = prefs
                            .window_wake
                            .clone()
                            .or_else(|| prefs.main_wake.clone());
                        if let Some(seq) = prefs
                            .sidecars
                            .request_fresh_load(Some(&backend), wake.as_ref())
                        {
                            uncertain.reconcile = ReconcileState::Waiting {
                                seq,
                                drop_generation: cur_gen,
                                stream_drop_epoch: cur_stream,
                            };
                            changed = true;
                        }
                        prefs.sidecars.uncertain = Some(uncertain);
                    }
                    ReconcileState::Waiting { seq, .. } => {
                        if let Some(ok) = prefs
                            .sidecars
                            .ok_load_seq_for(&backend)
                            .filter(|ok| *ok >= seq)
                        {
                            if !self.settle_reconciled(prefs, &uncertain, active) {
                                uncertain.reconcile = ReconcileState::Failed {
                                    after_seq: ok,
                                    drop_generation: cur_gen,
                                    stream_drop_epoch: cur_stream,
                                };
                                prefs.sidecars.uncertain = Some(uncertain);
                            }
                            changed = true;
                        } else if prefs
                            .sidecars
                            .failed_load_seq_for(&backend)
                            .is_some_and(|failed| failed >= seq)
                        {
                            uncertain.reconcile = ReconcileState::Failed {
                                after_seq: seq,
                                drop_generation: cur_gen,
                                stream_drop_epoch: cur_stream,
                            };
                            prefs.sidecars.uncertain = Some(uncertain);
                            changed = true;
                        } else if prefs.sidecars.flight.is_none() {
                            let wake = prefs
                                .window_wake
                                .clone()
                                .or_else(|| prefs.main_wake.clone());
                            if let Some(next_seq) = prefs
                                .sidecars
                                .request_fresh_load(Some(&backend), wake.as_ref())
                            {
                                uncertain.reconcile = ReconcileState::Waiting {
                                    seq: next_seq,
                                    drop_generation: cur_gen,
                                    stream_drop_epoch: cur_stream,
                                };
                            } else {
                                uncertain.reconcile = ReconcileState::PendingStart;
                            }
                            prefs.sidecars.uncertain = Some(uncertain);
                            changed = true;
                        } else {
                            prefs.sidecars.uncertain = Some(uncertain);
                        }
                    }
                    ReconcileState::Failed { after_seq, .. } => {
                        if let Some(ok) = prefs
                            .sidecars
                            .ok_load_seq_for(&backend)
                            .filter(|ok| *ok > after_seq)
                        {
                            if !self.settle_reconciled(prefs, &uncertain, active) {
                                uncertain.reconcile = ReconcileState::Failed {
                                    after_seq: ok,
                                    drop_generation: cur_gen,
                                    stream_drop_epoch: cur_stream,
                                };
                                prefs.sidecars.uncertain = Some(uncertain);
                            }
                            changed = true;
                        } else {
                            prefs.sidecars.uncertain = Some(uncertain);
                        }
                    }
                }
            } else {
                prefs.sidecars.uncertain = Some(uncertain);
            }
        }
        changed
    }

    fn settle_reconciled(
        &mut self,
        prefs: &Preferences,
        uncertain: &UncertainSideCarWrite,
        active: bool,
    ) -> bool {
        if Self::matches_expected_op(prefs.sidecars.items(), &uncertain.expected_op) {
            match &uncertain.expected_op {
                ExpectedSideCarOp::Saved { .. } => {
                    if uncertain.draft_rev == Some(self.form_draft_rev) {
                        self.reset_form();
                    }
                }
                ExpectedSideCarOp::Deleted { id } => {
                    self.on_deleted_confirmed(id, uncertain.draft_rev);
                }
            }
            true
        } else {
            self.record_mutation_error(
                uncertain.is_form,
                t("rune.connect_error").to_owned(),
                active,
            );
            false
        }
    }

    fn submit(&mut self, prefs: &Preferences, expected: Option<(super::ServerOwner, u64)>) {
        use std::sync::atomic::Ordering;
        if self.submitting || self.flight.is_some() || prefs.sidecars.uncertain.is_some() {
            return;
        }
        let name = self.name.text.trim().to_owned();
        let port = self.port.text.trim().parse::<u16>().ok().filter(|p| *p > 0);
        if name.is_empty()
            || port.is_none()
            || (self.editing_id.is_none() && sidecars::derive_id(&name).is_none())
        {
            self.form_error = Some(t("sidecars.form.validation").to_owned());
            return;
        }
        let Some((draft_owner, draft_epoch)) = self.form_binding.clone() else {
            self.form_error = Some(t("rune.connect_error").to_owned());
            return;
        };
        if !Self::same_server_session(prefs, &draft_owner, draft_epoch) {
            self.reset_form();
            self.form_error = Some(t("rune.connect_error").to_owned());
            return;
        }
        let Some((expected_owner, expected_epoch)) = expected else {
            self.form_error = Some(t("rune.connect_error").to_owned());
            return;
        };
        if expected_epoch != draft_epoch || !draft_owner.same_server(&expected_owner) {
            self.form_error = Some(t("rune.connect_error").to_owned());
            return;
        }
        if !Self::matches_owner(prefs, &draft_owner, draft_epoch) {
            self.form_error = Some(t("rune.connect_error").to_owned());
            return;
        }
        let Some(backend) = prefs.sidecars_backend().cloned() else {
            self.form_error = Some(t("rune.connect_error").to_owned());
            return;
        };
        let input = SideCarInput {
            name,
            port: port.unwrap(),
            insecure: self.insecure,
            prefix_mode: self.prefix_mode,
        };
        let edit_id = self.editing_id.clone();
        let prepared_gen = backend.client.drop_generation();
        let prepared_stream_epoch = backend.client.stream_drop_epoch();
        let expected_server = draft_owner
            .server()
            .map(str::to_owned)
            .or_else(|| backend.client.server_identity().map(str::to_owned));
        let prefs_auth = prefs.authority_handle();
        let prefs_gen = prefs_auth.load(Ordering::SeqCst);
        self.sync_form_draft_rev();
        let draft_rev = self.form_draft_rev;
        self.submitting = true;
        self.form_error = None;
        let (out, rx) = bounded(1);
        self.flight = Some(MutationFlight {
            owner: draft_owner.clone(),
            binding_epoch: draft_epoch,
            prefs_gen,
            drop_generation: prepared_gen,
            stream_drop_epoch: prepared_stream_epoch,
            is_form: true,
            draft_rev: Some(draft_rev),
            expected_op: ExpectedSideCarOp::Saved {
                id: edit_id.clone(),
                input: input.clone(),
            },
            rx,
        });
        let wake = prefs
            .window_wake
            .clone()
            .or_else(|| prefs.main_wake.clone());
        let connect_error = t("rune.connect_error").to_owned();
        #[cfg(target_os = "android")]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            let still_authorized = || {
                prefs_auth.load(Ordering::SeqCst) == prefs_gen
                    && backend.client.drop_generation() == prepared_gen
                    && backend.client.stream_drop_epoch() == prepared_stream_epoch
                    && draft_owner.verified_for_write(&backend)
                    && expected_server
                        .as_deref()
                        .is_none_or(|id| backend.client.server_identity() == Some(id))
            };
            #[cfg(target_os = "android")]
            let marker_ok = if still_authorized() {
                crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                    .await
                    .is_ok()
            } else {
                false
            };
            #[cfg(not(target_os = "android"))]
            let marker_ok = true;
            let verified = if !marker_ok || !still_authorized() {
                false
            } else if backend.client.tracks_server_attestation() {
                backend.attest_server().await.is_ok() && still_authorized()
            } else {
                true
            };
            let outcome = if !verified || !still_authorized() {
                MutationOutcome::Refused {
                    is_form: true,
                    message: connect_error,
                }
            } else {
                let result = match edit_id {
                    Some(id) => sidecars::update(&backend, &id, &input).await,
                    None => sidecars::create(&backend, &input).await,
                };
                match result {
                    Ok(sidecar) => MutationOutcome::Saved(sidecar),
                    Err(err) if err.is_definitive_refusal() => MutationOutcome::Refused {
                        is_form: true,
                        message: err.to_string(),
                    },
                    Err(err) => MutationOutcome::Uncertain {
                        is_form: true,
                        message: err.to_string(),
                    },
                }
            };
            let _ = out.send(outcome).await;
            if let Some(wake) = wake {
                wake();
            }
        });
    }

    fn delete(&mut self, prefs: &Preferences, id: String, expected: (super::ServerOwner, u64)) {
        use std::sync::atomic::Ordering;
        if self.flight.is_some() || prefs.sidecars.uncertain.is_some() {
            return;
        }
        if !Self::matches_owner(prefs, &expected.0, expected.1) {
            return;
        }
        let Some(backend) = prefs.sidecars_backend().cloned() else {
            self.action_error = Some(t("rune.connect_error").to_owned());
            return;
        };
        let prepared_gen = backend.client.drop_generation();
        let prepared_stream_epoch = backend.client.stream_drop_epoch();
        let expected_server = expected
            .0
            .server()
            .map(str::to_owned)
            .or_else(|| backend.client.server_identity().map(str::to_owned));
        let prefs_auth = prefs.authority_handle();
        let prefs_gen = prefs_auth.load(Ordering::SeqCst);
        self.sync_form_draft_rev();
        let draft_rev =
            (self.editing_id.as_deref() == Some(id.as_str())).then_some(self.form_draft_rev);
        self.busy_id = Some(id.clone());
        self.action_error = None;
        let (out, rx) = bounded(1);
        let expected_owner = expected.0;
        self.flight = Some(MutationFlight {
            owner: expected_owner.clone(),
            binding_epoch: expected.1,
            prefs_gen,
            drop_generation: prepared_gen,
            stream_drop_epoch: prepared_stream_epoch,
            is_form: false,
            draft_rev,
            expected_op: ExpectedSideCarOp::Deleted { id: id.clone() },
            rx,
        });
        let wake = prefs
            .window_wake
            .clone()
            .or_else(|| prefs.main_wake.clone());
        let connect_error = t("rune.connect_error").to_owned();
        #[cfg(target_os = "android")]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            let still_authorized = || {
                prefs_auth.load(Ordering::SeqCst) == prefs_gen
                    && backend.client.drop_generation() == prepared_gen
                    && backend.client.stream_drop_epoch() == prepared_stream_epoch
                    && expected_owner.verified_for_write(&backend)
                    && expected_server
                        .as_deref()
                        .is_none_or(|id| backend.client.server_identity() == Some(id))
            };
            #[cfg(target_os = "android")]
            let marker_ok = if still_authorized() {
                crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                    .await
                    .is_ok()
            } else {
                false
            };
            #[cfg(not(target_os = "android"))]
            let marker_ok = true;
            let verified = if !marker_ok || !still_authorized() {
                false
            } else if backend.client.tracks_server_attestation() {
                backend.attest_server().await.is_ok() && still_authorized()
            } else {
                true
            };
            let outcome = if !verified || !still_authorized() {
                MutationOutcome::Refused {
                    is_form: false,
                    message: connect_error,
                }
            } else {
                match sidecars::delete(&backend, &id).await {
                    Ok(()) => MutationOutcome::Deleted(id),
                    Err(err) if err.is_definitive_refusal() => MutationOutcome::Refused {
                        is_form: false,
                        message: err.to_string(),
                    },
                    Err(err) => MutationOutcome::Uncertain {
                        is_form: false,
                        message: err.to_string(),
                    },
                }
            };
            let _ = out.send(outcome).await;
            if let Some(wake) = wake {
                wake();
            }
        });
    }

    pub(super) fn view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        local_request: bool,
        sidecars_allowed: bool,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let prefs = shared.borrow();
        let derived = self
            .editing_id
            .clone()
            .or_else(|| sidecars::derive_id(&self.name.text))
            .unwrap_or_else(|| "your-sidecar".to_owned());
        let base_caption = format!("{}: /sidecars/{derived}", t("sidecars.basePath"));
        let current_binding = prefs
            .sidecars_backend()
            .filter(|backend| {
                !prefs.authentication_required()
                    && prefs.can_retry()
                    && !prefs.transport_lost()
                    && super::ServerOwner::backend_verified(backend)
                    && prefs.sidecars.owner.as_deref() == Some(backend.client_id.as_str())
            })
            .map(|backend| {
                (
                    backend.clone(),
                    super::ServerOwner::from_backend(backend),
                    prefs.binding_epoch(),
                )
            });
        let form_writable = match (&self.form_binding, &current_binding) {
            (Some((draft_owner, draft_epoch)), Some((backend, _, cur_epoch))) => {
                *cur_epoch == *draft_epoch && draft_owner.verified_for_write(backend)
            }
            (None, Some(_)) => true,
            _ => false,
        };
        let busy = self.submitting || self.flight.is_some();
        let form_disabled = busy || !form_writable;
        let current_owner = current_binding
            .as_ref()
            .map(|(_, owner, epoch)| (owner.clone(), *epoch));

        let name_binding = current_owner.clone();
        let name_field = chrome::text_field(
            &self.name,
            "sidecars-form-name",
            t("sidecars.form.name"),
            "",
            false,
            form_disabled,
            move |s: &mut S| {
                let state = access(s);
                state.record_form_binding(name_binding.clone());
                state.form_error = None;
                &mut state.name
            },
        );
        let port_binding = current_owner.clone();
        let port_field = chrome::text_field(
            &self.port,
            "sidecars-form-port",
            t("sidecars.form.port"),
            "3000",
            true,
            form_disabled,
            move |s: &mut S| {
                let state = access(s);
                state.record_form_binding(port_binding.clone());
                state.form_error = None;
                &mut state.port
            },
        );
        let protocol_options = [
            t("sidecars.form.protocol.https"),
            t("sidecars.form.protocol.http"),
        ];
        let protocol_shared = shared.clone();
        let protocol_binding = current_owner.clone();
        let protocol_control = chrome::segments(
            t("sidecars.form.protocol"),
            &protocol_options,
            Some(usize::from(self.insecure)),
            form_disabled,
            move |s: &mut S, idx| {
                let Some((owner, epoch)) = &protocol_binding else {
                    return;
                };
                if !Self::matches_owner(&protocol_shared.borrow(), owner, *epoch) {
                    return;
                }
                let state = access(s);
                if let Some((draft_owner, draft_epoch)) = &state.form_binding
                    && (*draft_epoch != *epoch || !draft_owner.same_server(owner))
                {
                    return;
                }
                state.record_form_binding(protocol_binding.clone());
                state.insecure = idx == 1;
            },
        )
        .key("sidecars-form-protocol");

        let prefix_options = [
            t("sidecars.form.prefixMode.strip"),
            t("sidecars.form.prefixMode.preserve"),
        ];
        let prefix_info = chrome::info_tip(
            t("sidecars.form.prefixMode"),
            t("sidecars.form.prefixMode.help"),
            self.prefix_help_open,
            move |s: &mut S| {
                let state = access(s);
                state.prefix_help_open = !state.prefix_help_open;
            },
        )
        .key("sidecars-prefix-help");
        let prefix_shared = shared.clone();
        let prefix_binding = current_owner.clone();
        let prefix_control = chrome::segments(
            t("sidecars.form.prefixMode"),
            &prefix_options,
            Some(usize::from(self.prefix_mode == PrefixMode::Preserve)),
            form_disabled,
            move |s: &mut S, idx| {
                let Some((owner, epoch)) = &prefix_binding else {
                    return;
                };
                if !Self::matches_owner(&prefix_shared.borrow(), owner, *epoch) {
                    return;
                }
                let state = access(s);
                if let Some((draft_owner, draft_epoch)) = &state.form_binding
                    && (*draft_epoch != *epoch || !draft_owner.same_server(owner))
                {
                    return;
                }
                state.record_form_binding(prefix_binding.clone());
                state.prefix_mode = if idx == 1 {
                    PrefixMode::Preserve
                } else {
                    PrefixMode::Strip
                };
            },
        )
        .key("sidecars-form-prefix-mode");

        let submit_shared = shared.clone();
        let submit_binding = current_owner;
        let submit_label = if self.editing_id.is_some() {
            t("folderSelection.servers.dialog.save")
        } else {
            t("sidecars.form.add")
        };
        let mut form_actions = layout::action_row().child(
            chrome::primary_action(
                submit_label,
                form_disabled || prefs.sidecars.uncertain.is_some(),
                move |s: &mut S| {
                    let prefs = submit_shared.borrow();
                    access(s).submit(&prefs, submit_binding.clone());
                },
            )
            .key("sidecars-form-submit"),
        );
        if self.editing_id.is_some() {
            form_actions = form_actions.child(
                layout::button(
                    t("folderSelection.servers.dialog.cancel"),
                    busy,
                    move |s: &mut S| {
                        access(s).reset_form();
                    },
                )
                .key("sidecars-form-cancel"),
            );
        }

        let mut form_body = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::card_header(
                t("settings.section.sidecars.title"),
                Some(t("settings.scope.server")),
            ))
            .child(chrome::field_row(t("sidecars.form.name"), None, name_field))
            .child(theme::sidecar_caption(&base_caption))
            .child(chrome::field_row(t("sidecars.form.port"), None, port_field))
            .child(theme::sidecar_caption("127.0.0.1"))
            .child(chrome::setting_row(
                t("sidecars.form.protocol"),
                protocol_control,
            ))
            .child(chrome::setting_row_with_info(
                t("sidecars.form.prefixMode"),
                Some(prefix_info),
                prefix_control,
            ));
        if let Some(error) = self.form_error.as_deref() {
            form_body = form_body.child(theme::sidecar_error(error));
        }
        form_body = form_body.child(form_actions);

        // Configured SideCars list card
        let refresh_shared = shared.clone();
        let list_header = chrome::card_header_control(
            t("sidecars.settings.listTitle"),
            layout::button(
                t("sidecars.refresh"),
                prefs.sidecars.loading(),
                move |_: &mut S| {
                    let mut prefs = refresh_shared.borrow_mut();
                    let backend = prefs.sidecars_backend().cloned();
                    let wake = prefs
                        .window_wake
                        .clone()
                        .or_else(|| prefs.main_wake.clone());
                    prefs
                        .sidecars
                        .ensure_loaded(backend.as_ref(), wake.as_ref(), true);
                },
            )
            .key("sidecars-refresh"),
        );
        let mut list_body = col().full_width().separate(Space::Sm).child(list_header);
        if let Some(error) = self
            .action_error
            .as_deref()
            .or_else(|| prefs.sidecars.error())
        {
            list_body = list_body.child(theme::sidecar_error(error));
        }

        let items = prefs.sidecars.items();
        if prefs.sidecars.loading() && items.is_empty() {
            list_body = list_body.child(chrome::empty_box(t("sidecars.picker.loading")));
        } else if items.is_empty() {
            list_body = list_body.child(chrome::empty_box(t("sidecars.settings.empty")));
        } else {
            let backend_base = prefs
                .backend
                .as_ref()
                .map(|b| b.base.clone())
                .unwrap_or_default();
            let row_binding = current_binding.clone();
            for sidecar in items {
                let scheme = if sidecar.insecure { "http" } else { "https" };
                let endpoint = format!("{scheme}://127.0.0.1:{}", sidecar.port);
                let prefix_label = t(if sidecar.prefix_mode == PrefixMode::Preserve {
                    "sidecars.form.prefixMode.preserve"
                } else {
                    "sidecars.form.prefixMode.strip"
                });
                let base_detail = format!(
                    "{}: /sidecars/{} · {prefix_label}",
                    t("sidecars.basePath"),
                    sidecar.id
                );
                let running = sidecar.status.is_running();
                let status_label = t(if running {
                    "sidecars.status.running"
                } else {
                    "sidecars.status.stopped"
                });
                let row_busy = self.busy_id.as_deref() == Some(sidecar.id.as_str());

                let open_sidecar = sidecar.clone();
                let open_shared = shared.clone();
                let open_binding = row_binding.clone();
                let open_preview_btn = layout::button(
                    t("sessionPreview.open.confirm"),
                    !sidecars_allowed || !running || row_busy || open_binding.is_none(),
                    move |_: &mut S| {
                        if !sidecars_allowed {
                            return;
                        }
                        let Some((row_backend, row_owner, row_epoch)) = &open_binding else {
                            return;
                        };
                        let mut prefs = open_shared.borrow_mut();
                        if !Self::matches_owner(&prefs, row_owner, *row_epoch)
                            || !row_owner.verified_for_write(row_backend)
                        {
                            return;
                        }
                        let main_wake = prefs.main_wake.clone();
                        prefs.sidecars.request_open(
                            PendingSideCarOpen {
                                sidecar: open_sidecar.clone(),
                                backend: row_backend.clone(),
                                owner: row_owner.clone(),
                                binding_epoch: *row_epoch,
                                drop_generation: row_backend.client.drop_generation(),
                                stream_drop_epoch: row_backend.client.stream_drop_epoch(),
                            },
                            main_wake.as_ref(),
                        );
                    },
                )
                .key(format!("sidecar-open-preview-{}", sidecar.id));

                let external_url = if !backend_base.is_empty() {
                    sidecar.shell_url(&backend_base)
                } else {
                    sidecar.direct_url()
                };
                let open_ext_shared = shared.clone();
                let open_ext_binding = row_binding.clone();
                let open_ext_btn = layout::button_tx(
                    t("remoteAccess.address.open"),
                    !sidecars_allowed || !running || row_busy || open_ext_binding.is_none(),
                    move |_: &mut S, tx| {
                        if !sidecars_allowed {
                            return;
                        }
                        let Some((_, row_owner, row_epoch)) = &open_ext_binding else {
                            return;
                        };
                        let prefs = open_ext_shared.borrow();
                        if !Self::matches_owner(&prefs, row_owner, *row_epoch) {
                            return;
                        }
                        if !super::refuse_external_activation() {
                            let _ = tx.open_url(&external_url);
                        }
                    },
                )
                .key(format!("sidecar-open-external-{}", sidecar.id));

                let edit_item = sidecar.clone();
                let edit_shared = shared.clone();
                let edit_binding = row_binding
                    .as_ref()
                    .map(|(_, owner, epoch)| (owner.clone(), *epoch));
                let edit_btn = layout::button(
                    t("hotkeys.edit"),
                    row_busy || busy || edit_binding.is_none(),
                    move |s: &mut S| {
                        let Some((owner, epoch)) = &edit_binding else {
                            return;
                        };
                        let prefs = edit_shared.borrow();
                        if !Self::matches_owner(&prefs, owner, *epoch) {
                            return;
                        }
                        access(s).begin_edit(&edit_item, (owner.clone(), *epoch));
                    },
                )
                .key(format!("sidecar-edit-{}", sidecar.id));

                let delete_id = sidecar.id.clone();
                let delete_shared = shared.clone();
                let delete_binding = row_binding
                    .as_ref()
                    .map(|(_, owner, epoch)| (owner.clone(), *epoch));
                let delete_btn = layout::button(
                    t("settings.appearance.colorScheme.custom.delete"),
                    row_busy
                        || busy
                        || prefs.sidecars.uncertain.is_some()
                        || delete_binding.is_none(),
                    move |s: &mut S| {
                        let Some(expected) = delete_binding.clone() else {
                            return;
                        };
                        let prefs = delete_shared.borrow();
                        access(s).delete(&prefs, delete_id.clone(), expected);
                    },
                )
                .key(format!("sidecar-delete-{}", sidecar.id));

                list_body = list_body.child(theme::sidecar_list_row(
                    format!("sidecar-row-{}", sidecar.id),
                    &sidecar.name,
                    &endpoint,
                    &base_detail,
                    status_label,
                    running,
                    vec![open_preview_btn, open_ext_btn, edit_btn, delete_btn],
                ));
            }
        }

        let mut stack = col()
            .full_width()
            .separate(Space::Md)
            .child(chrome::card(form_body))
            .child(chrome::card(list_body));

        if local_request {
            let checked = prefs.sidecars_over_direct_https();
            let pending = prefs.sidecars_over_direct_https_pending();
            let toggle_shared = shared.clone();
            let info = chrome::info_tip(
                t("sidecars.directHttps.title"),
                t("sidecars.directHttps.info"),
                self.direct_https_help_open,
                move |s: &mut S| {
                    let state = access(s);
                    state.direct_https_help_open = !state.direct_https_help_open;
                },
            )
            .key("sidecars-direct-https-help");
            let switch = chrome::setting_switch(
                t("sidecars.directHttps.title"),
                checked,
                pending || !prefs.can_retry(),
                move |_: &mut S| {
                    toggle_shared
                        .borrow_mut()
                        .set_sidecars_over_direct_https(!checked);
                },
            )
            .key("sidecars-direct-https-switch");
            stack = stack.child(chrome::card(chrome::setting_row_with_info(
                t("sidecars.directHttps.title"),
                Some(info),
                switch,
            )));
        }

        stack
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::with_locale;
    use codenomad_client::sidecars::SideCarStatus;
    use rune::{Env, Runtime};

    struct Harness {
        section: SideCarsSection,
        shared: Rc<RefCell<Preferences>>,
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn sidecars_section_renders_list_edit_mode_and_sse_updates() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let meta = r#"{"serverId":"srv-docs","apiContract":1,"serverVersion":"1.2.0-dev","capabilities":["sidecars"],"localRequest":true}"#;
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    meta.len(),
                    meta
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        crate::platform::block_on(backend.attest_server()).unwrap();
        let prefs = Rc::new(RefCell::new(Preferences::default()));
        {
            let mut locked = prefs.borrow_mut();
            locked.bind(Some(backend.clone()));
            locked.sidecars.owner = Some(backend.client_id.clone());
            locked.sidecars.seed_for_test(vec![SideCar {
                id: "docs".into(),
                name: "Docs".into(),
                port: 4000,
                insecure: true,
                prefix_mode: PrefixMode::Preserve,
                status: SideCarStatus::Running,
                created_at: "t".into(),
                updated_at: "t".into(),
            }]);
        }
        let mut rt = Runtime::new(
            Harness {
                section: SideCarsSection::default(),
                shared: prefs.clone(),
            },
            |harness, cx| {
                layout::render(cx, |_| {
                    with_locale("en", || {
                        harness
                            .section
                            .view(&harness.shared, true, true, |h: &mut Harness| {
                                &mut h.section
                            })
                    })
                })
            },
            (920.0, 720.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Docs"), "{tree}");
        assert!(tree.contains("Running"), "{tree}");
        assert!(rt.find("sidecar-open-preview-docs").is_some());
        assert!(rt.find("sidecar-edit-docs").is_some());
        assert!(rt.find("sidecar-delete-docs").is_some());
        assert!(rt.find("sidecars-direct-https-switch").is_some());

        // Clicking Edit populates the form with existing values.
        let edit_btn = rt.find("sidecar-edit-docs").unwrap();
        rt.pointer_down(edit_btn.0, edit_btn.1);
        rt.pointer_up(edit_btn.0, edit_btn.1);
        rt.frame(0.02);
        assert_eq!(rt.state.section.editing_id.as_deref(), Some("docs"));
        assert_eq!(rt.state.section.name.text, "Docs");
        assert_eq!(rt.state.section.port.text, "4000");
        assert!(rt.state.section.insecure);
        assert_eq!(rt.state.section.prefix_mode, PrefixMode::Preserve);

        // Transient outage on the same server preserves the edit draft (read-only), while
        // switching to a different server resets it.
        rt.update(|harness, _| {
            let mut prefs = harness.shared.borrow_mut();
            prefs.require_authentication();
            harness.section.poll(&mut prefs, false);
        });
        rt.frame(0.03);
        assert_eq!(
            rt.state.section.editing_id.as_deref(),
            Some("docs"),
            "transient auth outage on same server must preserve SideCar edit draft"
        );
        assert_eq!(rt.state.section.name.text, "Docs");

        let other = crate::backend::Backend::unauthenticated("http://127.0.0.1:10/").unwrap();
        rt.update(|harness, _| {
            let mut prefs = harness.shared.borrow_mut();
            prefs.bind(Some(other));
            harness.section.poll(&mut prefs, false);
        });
        assert!(
            rt.state.section.editing_id.is_none(),
            "switching to a different server must clear the SideCar edit draft"
        );
        assert!(rt.state.section.name.text.is_empty());

        // SSE SidecarRemoved cleans up the list immediately.
        rt.update(|harness, tx| {
            harness
                .shared
                .borrow_mut()
                .sidecars
                .apply_event(WorkspaceEvent::SidecarRemoved { id: "docs".into() });
            tx.instant();
        });
        rt.frame(0.04);
        assert!(rt.find("sidecar-row-docs").is_none());
    }

    #[test]
    fn sse_event_before_initial_load_never_marks_sidecars_loaded() {
        let mut cache = SharedSideCars::default();
        assert!(!cache.loaded());
        let changed = cache.apply_event(WorkspaceEvent::SidecarUpdated(SideCar {
            id: "docs".into(),
            name: "Docs".into(),
            port: 4000,
            insecure: false,
            prefix_mode: PrefixMode::Strip,
            status: SideCarStatus::Running,
            created_at: "t".into(),
            updated_at: "t".into(),
        }));
        assert!(!changed);
        assert!(!cache.loaded());
        assert!(cache.items().is_empty());
    }

    #[test]
    fn ensure_loaded_parks_after_error_until_forced_or_reset() {
        let mut cache = SharedSideCars::default();
        let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        // Simulate a completed failed fetch for this owner.
        cache.owner = Some(backend.client_id.clone());
        cache.parked = true;
        cache.error = Some("HTTP 500".into());

        assert!(
            !cache.ensure_loaded(Some(&backend), None, false),
            "non-forced ensure_loaded must park after a failed load instead of spinning"
        );
        assert!(cache.flight.is_none());
        assert_eq!(cache.error(), Some("HTTP 500"));

        // Dropping the backend (e.g. auth loss or disconnect) resets cached error and items.
        cache.items.push(SideCar {
            id: "docs".into(),
            name: "Docs".into(),
            port: 4000,
            insecure: false,
            prefix_mode: PrefixMode::Strip,
            status: SideCarStatus::Running,
            created_at: "t".into(),
            updated_at: "t".into(),
        });
        assert!(!cache.ensure_loaded(None, None, false));
        assert!(cache.items().is_empty());
        assert!(cache.error().is_none());
        assert!(!cache.loaded());
        assert!(!cache.parked());

        // Preferences::poll with authentication_required or unattested backend never starts a fetch
        // or ping-pongs with Home's ensure_sidecars_loaded.
        let mut prefs = Preferences::default();
        prefs.backend = Some(backend);
        prefs.require_authentication();
        assert!(prefs.sidecars_backend().is_none());
        let mut section = SideCarsSection::default();
        assert!(
            !section.poll(&mut prefs, true),
            "Preferences SideCarsSection::poll must not fetch while authentication_required is true"
        );
        assert!(prefs.sidecars.flight.is_none());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn uncertain_sidecar_write_waits_for_post_mutation_read_and_preserves_newer_draft() {
        use std::io::{Read, Write};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let list_calls = Arc::new(AtomicUsize::new(0));
        let list_calls_bg = list_calls.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(16) {
                let Ok(mut stream) = stream else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let (status, body) = if first_line.starts_with("GET /api/meta") {
                    (
                        "200 OK",
                        r#"{"serverId":"srv-sc","apiContract":1,"serverVersion":"1.2.0-dev","capabilities":["sidecars"],"localRequest":true}"#.to_owned(),
                    )
                } else {
                    let call = list_calls_bg.fetch_add(1, Ordering::SeqCst);
                    if call == 0 {
                        ("200 OK", r#"{"sidecars":[]}"#.to_owned())
                    } else {
                        (
                            "200 OK",
                            r#"{"sidecars":[{"id":"docs","name":"Docs","port":4000,"insecure":false,"prefixMode":"strip","status":"running","createdAt":"t","updatedAt":"t"}]}"#.to_owned(),
                        )
                    }
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });

        let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        crate::platform::block_on(backend.attest_server()).unwrap();
        let mut prefs = Preferences::default();
        prefs.bind(Some(backend.clone()));
        prefs.sidecars.owner = Some(backend.client_id.clone());
        let owner = super::super::ServerOwner::from_backend(&backend);
        let epoch = prefs.binding_epoch();

        // Simulate an older GET already in flight before the uncertain mutation settles.
        let (old_tx, old_rx) = bounded(1);
        prefs.sidecars.next_load_seq = 1;
        prefs.sidecars.loading = true;
        prefs.sidecars.flight = Some((LoadStamp::for_backend(&backend, 1), old_rx));

        // Simulate an uncertain mutation whose HTTP reply dropped while SSE stayed healthy.
        let mut section = SideCarsSection::default();
        section.name = TextEdit::new("Docs");
        section.port = TextEdit::new("4000");
        section.form_binding = Some((owner.clone(), epoch));
        section.sync_form_draft_rev();
        let submitted_rev = section.form_draft_rev;
        let (mut_tx, mut_rx) = bounded(1);
        section.submitting = true;
        section.flight = Some(MutationFlight {
            owner: owner.clone(),
            binding_epoch: epoch,
            prefs_gen: prefs.authority_handle().load(Ordering::SeqCst),
            drop_generation: backend.client.drop_generation(),
            stream_drop_epoch: backend.client.stream_drop_epoch(),
            is_form: true,
            draft_rev: Some(submitted_rev),
            expected_op: ExpectedSideCarOp::Saved {
                id: None,
                input: SideCarInput {
                    name: "Docs".into(),
                    port: 4000,
                    insecure: false,
                    prefix_mode: PrefixMode::Strip,
                },
            },
            rx: mut_rx,
        });
        let _ = mut_tx.try_send(MutationOutcome::Uncertain {
            is_form: true,
            message: "connection reset".into(),
        });

        // Poll settles the uncertain flight: because older GET #1 is still in flight,
        // reconciliation must stay PendingStart and NOT settle against GET #1.
        section.poll(&mut prefs, false);
        assert!(prefs.sidecars.has_unconfirmed());
        assert!(matches!(
            prefs.sidecars.uncertain.as_ref().map(|u| &u.reconcile),
            Some(ReconcileState::PendingStart)
        ));

        // While uncertain reconciliation is pending, a second submit or delete must be refused
        // without clobbering the unresolved first mutation.
        section.submit(&prefs, Some((owner.clone(), epoch)));
        assert!(
            section.flight.is_none(),
            "second SideCar submit must be gated while an unconfirmed write is reconciling"
        );
        section.delete(&prefs, "docs".into(), (owner.clone(), epoch));
        assert!(
            section.flight.is_none(),
            "second SideCar delete must be gated while an unconfirmed write is reconciling"
        );
        assert!(prefs.sidecars.has_unconfirmed());
        assert!(prefs.sidecars.has_unacknowledged_unconfirmed());
        // Closing Settings and confirming the warning only dismisses the close prompt;
        // uncertain reconciliation and mutation gating must remain armed across reopen
        // (including a freshly constructed desktop Preferences SideCarsSection).
        prefs.sidecars.acknowledge_close_warning();
        assert!(!prefs.sidecars.has_unacknowledged_unconfirmed());
        assert!(prefs.sidecars.has_unconfirmed());
        let mut reopened_section = SideCarsSection {
            name: TextEdit::new("Reopen Attempt"),
            port: TextEdit::new("4500"),
            form_binding: Some((owner.clone(), epoch)),
            ..SideCarsSection::default()
        };
        reopened_section.submit(&prefs, Some((owner.clone(), epoch)));
        assert!(
            reopened_section.flight.is_none(),
            "reopening Preferences must not unlock SideCar mutations before readback"
        );

        // Complete the older pre-mutation GET #1 with an empty list: uncertain write MUST NOT
        // settle against that older list.
        let _ = old_tx.try_send(LoadOutcome::Loaded(Ok(Vec::new())));
        prefs.sidecars.poll(Some(&backend));
        assert_eq!(prefs.sidecars.ok_load_seq_for(&backend), Some(1));

        // User edits the form to a newer draft while readback is pending.
        section.name = TextEdit::new("Newer Draft");
        section.port = TextEdit::new("5000");

        // Next poll starts fresh post-mutation GET #2.
        section.poll(&mut prefs, false);
        assert!(matches!(
            prefs.sidecars.uncertain.as_ref().map(|u| &u.reconcile),
            Some(ReconcileState::Waiting { seq: 2, .. })
        ));
        crate::platform::block_on(async {
            for _ in 0..40 {
                prefs.sidecars.poll(Some(&backend));
                if prefs.sidecars.ok_load_seq_for(&backend) == Some(2) {
                    break;
                }
                crate::platform::sleep(std::time::Duration::from_millis(10)).await;
            }
        });
        assert_eq!(prefs.sidecars.ok_load_seq_for(&backend), Some(2));
        // Poll after GET #2 (empty list): because the server has NOT confirmed Docs yet,
        // uncertain must remain armed and mutations must stay gated.
        section.poll(&mut prefs, false);
        assert!(
            prefs.sidecars.has_unconfirmed(),
            "disagreeing readback must keep uncertain armed instead of unlocking mutations"
        );
        section.submit(&prefs, Some((owner.clone(), epoch)));
        assert!(
            section.flight.is_none(),
            "mutations must stay gated after a disagreeing readback"
        );
        // Now trigger fresh GET #3 which returns Docs and verify confirmation preserves the newer draft.
        let seq3 = prefs
            .sidecars
            .request_fresh_load(Some(&backend), None)
            .expect("fresh GET #3 must start");
        assert_eq!(seq3, 3);
        crate::platform::block_on(async {
            for _ in 0..40 {
                prefs.sidecars.poll(Some(&backend));
                if prefs.sidecars.ok_load_seq_for(&backend) == Some(3) {
                    break;
                }
                crate::platform::sleep(std::time::Duration::from_millis(10)).await;
            }
        });
        assert_eq!(prefs.sidecars.ok_load_seq_for(&backend), Some(3));
        section.poll(&mut prefs, false);
        assert!(!prefs.sidecars.has_unconfirmed());
        assert_eq!(
            section.name.text, "Newer Draft",
            "delayed readback confirmation must never erase a newer draft edited during reconciliation"
        );
        assert_eq!(section.port.text, "5000");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn sidecar_reconcile_fences_transport_drop_and_delete_preserves_newer_draft() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::Ordering;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let meta = r#"{"serverId":"srv-del","apiContract":1,"serverVersion":"1.2.0-dev","capabilities":["sidecars"],"localRequest":true}"#;
            for _ in 0..16 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let body = if req.starts_with("GET /api/meta") {
                    meta
                } else {
                    r#"{"sidecars":[]}"#
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });

        let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        crate::platform::block_on(backend.attest_server()).unwrap();
        let mut prefs = Preferences::default();
        prefs.bind(Some(backend.clone()));
        prefs.sidecars.owner = Some(backend.client_id.clone());
        let owner = super::super::ServerOwner::from_backend(&backend);
        let epoch = prefs.binding_epoch();

        // Start editing "docs", then simulate a delete flight that turns uncertain.
        let mut section = SideCarsSection::default();
        section.begin_edit(
            &SideCar {
                id: "docs".into(),
                name: "Docs".into(),
                port: 4000,
                insecure: false,
                prefix_mode: PrefixMode::Strip,
                status: SideCarStatus::Stopped,
                created_at: "t".into(),
                updated_at: "t".into(),
            },
            (owner.clone(), epoch),
        );
        let delete_draft_rev = section.form_draft_rev;
        let (mut_tx, mut_rx) = bounded(1);
        section.busy_id = Some("docs".into());
        section.flight = Some(MutationFlight {
            owner: owner.clone(),
            binding_epoch: epoch,
            prefs_gen: prefs.authority_handle().load(Ordering::SeqCst),
            drop_generation: backend.client.drop_generation(),
            stream_drop_epoch: backend.client.stream_drop_epoch(),
            is_form: false,
            draft_rev: Some(delete_draft_rev),
            expected_op: ExpectedSideCarOp::Deleted { id: "docs".into() },
            rx: mut_rx,
        });
        let _ = mut_tx.try_send(MutationOutcome::Uncertain {
            is_form: false,
            message: "connection reset".into(),
        });

        // Settle uncertain delete -> enters Waiting on pre-drop transport generation.
        section.poll(&mut prefs, false);
        assert!(prefs.sidecars.has_unconfirmed());
        // Simulate an in-flight GET stamped from an earlier transport generation (pre-drop).
        let pre_drop_stamp = LoadStamp {
            owner: backend.client_id.clone(),
            expected_server: backend.client.server_identity().map(str::to_owned),
            drop_generation: backend.client.drop_generation().wrapping_sub(1),
            stream_drop_epoch: backend.client.stream_drop_epoch(),
            seq: 99,
        };
        let (pre_tx, pre_rx) = bounded(1);
        prefs.sidecars.flight = Some((pre_drop_stamp.clone(), pre_rx));
        prefs.sidecars.uncertain.as_mut().unwrap().reconcile = ReconcileState::Waiting {
            seq: 99,
            drop_generation: pre_drop_stamp.drop_generation,
            stream_drop_epoch: pre_drop_stamp.stream_drop_epoch,
        };
        let _ = pre_tx.try_send(LoadOutcome::Loaded(Ok(Vec::new())));
        // Polling SharedSideCars must discard the pre-drop GET response completely.
        prefs.sidecars.poll(Some(&backend));
        assert_eq!(
            prefs.sidecars.ok_load_seq_for(&backend),
            None,
            "pre-drop GET response must not be accepted as a post-drop authoritative list"
        );

        // User edits the form for "docs" while reconciliation is still pending.
        section.name = TextEdit::new("Docs Revised");
        section.port = TextEdit::new("4100");

        // Poll detects transport generation drift and starts a fresh post-drop GET.
        section.poll(&mut prefs, false);
        assert!(prefs.sidecars.has_unconfirmed());
        assert!(matches!(
            prefs.sidecars.uncertain.as_ref().map(|u| &u.reconcile),
            Some(ReconcileState::Waiting { drop_generation, .. })
                if *drop_generation == backend.client.drop_generation()
        ));

        crate::platform::block_on(async {
            for _ in 0..40 {
                prefs.sidecars.poll(Some(&backend));
                if prefs.sidecars.ok_load_seq_for(&backend).is_some() {
                    break;
                }
                crate::platform::sleep(std::time::Duration::from_millis(10)).await;
            }
        });
        assert!(prefs.sidecars.ok_load_seq_for(&backend).is_some());

        // Post-drop empty list confirms the delete: newer draft must be preserved, editing_id cleared,
        // and form_error set to not-found.
        section.poll(&mut prefs, false);
        assert!(!prefs.sidecars.has_unconfirmed());
        assert_eq!(section.editing_id, None);
        assert_eq!(section.name.text, "Docs Revised");
        assert_eq!(section.port.text, "4100");
        assert_eq!(
            section.form_error.as_deref(),
            Some(t("sidecars.open.notFound"))
        );

        // Editing a SideCar BEFORE clicking Delete must also preserve the dirty edit draft
        // even when no additional edits happen after Delete is dispatched.
        section.begin_edit(
            &SideCar {
                id: "docs".into(),
                name: "Docs".into(),
                port: 4000,
                insecure: false,
                prefix_mode: PrefixMode::Strip,
                status: SideCarStatus::Stopped,
                created_at: "t".into(),
                updated_at: "t".into(),
            },
            (owner, epoch),
        );
        section.name = TextEdit::new("Edited Before Delete");
        section.sync_form_draft_rev();
        let pre_delete_rev = section.form_draft_rev;
        section.on_deleted_confirmed("docs", Some(pre_delete_rev));
        assert_eq!(section.editing_id, None);
        assert_eq!(
            section.name.text, "Edited Before Delete",
            "deleting a SideCar must not discard a dirty edit draft entered before clicking Delete"
        );
        assert_eq!(
            section.form_error.as_deref(),
            Some(t("sidecars.open.notFound"))
        );
    }
}
