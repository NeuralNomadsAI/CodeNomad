//! Preferences -> SideCars: list, live status via SSE, add/edit/delete, open in preview or external.
mod cache;
mod mutations;
mod target;
pub(super) use target::Destination;
#[cfg(test)]
mod tests;
mod view;

use super::preferences::Preferences;
use crate::strings::t;
use codenomad_client::{
    Receiver,
    sidecars::{self, PrefixMode, SideCar, SideCarInput},
};
use rune::TextEdit;
use std::{cell::Cell, collections::HashMap, rc::Rc};

struct ActiveMutationGuard(Rc<Cell<bool>>);

impl Drop for ActiveMutationGuard {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

type LoadOutcome = Result<sidecars::Catalog, String>;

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
    /// Coalesced forced refresh requested while `flight` is already running for the same owner.
    trailing_refresh: bool,
    trailing_wake: Option<rune::Waker>,
    /// Last event per ID during the read. A removal can be followed by a recreation.
    flight_events: HashMap<String, Option<SideCar>>,
    pending_open: Option<PendingSideCarOpen>,
    uncertain: Option<UncertainSideCarWrite>,
    settings_mutation_active: Rc<Cell<bool>>,
}

enum MutationOutcome {
    Saved(SideCar),
    Deleted(String),
    Refused {
        is_form: bool,
        message: String,
        #[cfg(target_arch = "wasm32")]
        unauthorized: bool,
    },
    Uncertain {
        is_form: bool,
        message: String,
        #[cfg(target_arch = "wasm32")]
        unauthorized: bool,
    },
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
    remote: bool,
    binding_epoch: u64,
    prefs_gen: u64,
    drop_generation: u64,
    stream_drop_epoch: u64,
    is_form: bool,
    draft_rev: Option<u64>,
    expected_op: ExpectedSideCarOp,
    rx: Receiver<MutationOutcome>,
    _guard: Option<ActiveMutationGuard>,
}

pub(super) struct UncertainSideCarWrite {
    section: std::rc::Weak<()>,
    owner: super::ServerOwner,
    binding_epoch: u64,
    is_form: bool,
    draft_rev: Option<u64>,
    expected_op: ExpectedSideCarOp,
    reconcile: ReconcileState,
    #[cfg(any(mobile, test))]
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
    instance: Rc<()>,
    server: super::opencode::remote::State,
    host_visible: bool,
    watch: Option<codenomad_client::settings::PreferencesWatch>,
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
    #[cfg(any(target_arch = "wasm32", mobile, test))]
    pending_hidden_failure: Option<String>,
    busy_id: Option<String>,
    submitting: bool,
    flight: Option<MutationFlight>,
}

impl Default for SideCarsSection {
    fn default() -> Self {
        Self {
            instance: Rc::new(()),
            server: Default::default(),
            host_visible: false,
            watch: None,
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
            #[cfg(any(target_arch = "wasm32", mobile, test))]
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

    #[cfg(any(target_arch = "wasm32", mobile, test))]
    pub(super) fn take_hidden_failure(&mut self) -> Option<String> {
        self.pending_hidden_failure.take()
    }

    pub(super) fn close(&mut self) {
        self.host_visible = false;
        self.watch = None;
        self.server.dismiss_picker();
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
                .managed_backend()
                .is_none_or(|backend| owner.same_backend_server(backend))
    }

    fn matches_owner(prefs: &Preferences, owner: &super::ServerOwner, epoch: u64) -> bool {
        !prefs.authentication_required()
            && prefs.can_retry()
            && !prefs.transport_lost()
            && prefs.binding_epoch() == epoch
            && prefs.managed_backend().is_some_and(|backend| {
                owner.verified_for_write(backend)
                    && prefs.managed_sidecars().owner.as_deref() == Some(backend.client_id.as_str())
            })
    }

    fn confirmed_event(
        items: &[SideCar],
        op: &ExpectedSideCarOp,
    ) -> Option<codenomad_client::transport::WorkspaceEvent> {
        use codenomad_client::transport::WorkspaceEvent;
        match op {
            ExpectedSideCarOp::Saved { id, input } => {
                let target_id = id.clone().or_else(|| sidecars::derive_id(&input.name))?;
                items
                    .iter()
                    .find(|item| {
                        item.id == target_id
                            && item.name == input.name
                            && item.port == input.port
                            && item.insecure == input.insecure
                            && item.prefix_mode == input.prefix_mode
                    })
                    .cloned()
                    .map(WorkspaceEvent::SidecarUpdated)
            }
            ExpectedSideCarOp::Deleted { id } => (!items.iter().any(|item| item.id == *id))
                .then(|| WorkspaceEvent::SidecarRemoved { id: id.clone() }),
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
        #[cfg(any(target_arch = "wasm32", mobile, test))]
        if !active {
            self.pending_hidden_failure = Some(message.clone());
        }
        #[cfg(not(any(target_arch = "wasm32", mobile, test)))]
        let _ = active;
        if is_form {
            self.form_error = Some(message);
        } else {
            self.action_error = Some(message);
        }
    }
}
