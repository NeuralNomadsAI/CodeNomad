use super::{CONSENT_DELAY_S, Kind, PluginsPanel, barrier};
use crate::{
    platform,
    settings::integrations::{Install, InstallReply, ScopeChoices, host_action_key},
};
#[cfg(test)]
use codenomad_client::Sender;
use codenomad_client::{
    Receiver,
    backend::HistoryFence,
    bounded,
    plugins::{ActionError, Scope, Snapshot},
    settings::integrations::{CatalogState, IntegrationScope, IntegrationView},
};
use rune::{Tx, Waker};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(in crate::shell) const ADD_TRIGGER: &str = "plugins-add-toggle";
pub(in crate::shell) const CATALOG_CLOSE: &str = "integration-catalog-close";
pub(in crate::shell) const CONFIRM_CANCEL: &str = "integration-confirm-cancel";
const PLUGINS_HEADING: &str = "status-section-header-plugins";

#[derive(Default)]
pub(in crate::shell) struct IntegrationActions {
    pub(in crate::shell) catalog_open: bool,
    pub(in crate::shell) choices: ScopeChoices,
    pub(in crate::shell) open_info: Option<String>,
    pub(in crate::shell) open_picker: Option<String>,
    consent: Option<Consent>,
    flight: Option<Flight>,
    #[cfg(test)]
    dispatch_gate: Option<Receiver<()>>,
    feedback: Option<(&'static str, bool)>,
    return_after_move: bool,
}

struct Consent {
    install: Install,
    return_focus: String,
    opened_at: f64,
    ready: bool,
    placement: HistoryFence,
}

struct Flight {
    rx: Receiver<InstallReply>,
    location_epoch: u64,
    session: String,
    dispatch: Arc<AtomicBool>,
    directory: String,
    catalog_scope: Option<Scope>,
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.dispatch.store(false, Ordering::Release);
    }
}

impl IntegrationActions {
    pub(super) fn close(&mut self) {
        self.catalog_open = false;
        self.choices = ScopeChoices::default();
        self.open_info = None;
        self.open_picker = None;
        self.revoke();
    }

    pub(super) fn revoke(&mut self) {
        self.consent = None;
        self.open_picker = None;
        if let Some(flight) = &self.flight {
            flight.dispatch.store(false, Ordering::Release);
        }
    }

    pub(super) fn close_after_move(&mut self) {
        self.return_after_move |= self.catalog_open;
        self.close();
    }

    pub(in crate::shell) fn confirm_open(&self) -> bool {
        self.consent.is_some()
    }

    pub(super) fn in_flight(&self) -> bool {
        self.flight.is_some()
    }

    pub(in crate::shell) fn confirmation(&self) -> Option<(&Install, bool)> {
        self.consent
            .as_ref()
            .map(|consent| (&consent.install, consent.ready))
    }

    pub(in crate::shell) fn take_feedback(&mut self) -> Option<(&'static str, bool)> {
        self.feedback.take()
    }
}

impl PluginsPanel {
    #[cfg(test)]
    pub(in crate::shell::status_services) fn hold_next_integration_dispatch(
        &mut self,
    ) -> Sender<()> {
        let (tx, rx) = bounded(1);
        self.integration_actions.dispatch_gate = Some(rx);
        tx
    }

    pub(in crate::shell) fn revoke_integration_consent(&mut self) {
        self.integration_actions.revoke();
        self.conversation.invalidate();
    }

    pub(in crate::shell) fn open_catalog(&mut self, tx: &mut Tx) {
        if !self.online || !self.visible || !self.expanded || !self.catalog_supported() {
            return;
        }
        self.open_overflow_key = None;
        self.add_open = false;
        self.integration_actions.catalog_open = true;
        if self.integrations_failed
            || self
                .integrations
                .as_ref()
                .is_none_or(|s| s.catalog_state == CatalogState::Unavailable)
        {
            self.refresh_catalog();
        }
        tx.focus(CATALOG_CLOSE, tx.focus_visible());
    }

    pub(in crate::shell) fn dismiss_integration_dialog(&mut self, tx: &mut Tx) -> bool {
        if let Some(consent) = self.integration_actions.consent.take() {
            tx.return_focus(consent.return_focus, tx.focus_visible());
        } else if self.integration_actions.catalog_open {
            self.close_catalog(tx);
        } else {
            return false;
        }
        true
    }

    pub(super) fn close_catalog(&mut self, tx: &mut Tx) {
        if self.integration_actions.catalog_open {
            self.integration_actions.close();
            let trigger =
                if self.online && self.snapshot.as_ref().is_some_and(|s| s.controls_available) {
                    ADD_TRIGGER
                } else {
                    PLUGINS_HEADING
                };
            tx.return_focus(trigger, tx.focus_visible());
        }
    }

    pub(in crate::shell) fn catalog_supported(&self) -> bool {
        self.backend
            .as_ref()
            .is_some_and(|b| b.client.supports("integrations"))
    }

    pub(in crate::shell) fn catalog_reading(&self) -> bool {
        self.integrations_read.is_some()
    }

    pub(in crate::shell) fn project_available(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(Snapshot::project_available)
    }

    pub(in crate::shell) fn integrations_writable(&self) -> bool {
        self.visible
            && self.expanded
            && !self.mutations_locked()
            && !self.failed
            && self
                .controls_placement
                .as_ref()
                .is_some_and(HistoryFence::placement_current)
            && !self.integrations_handoff
            && !self.integrations_dirty
            && self.integrations_catalog_stamp.is_none()
            && !self.integrations_failed
            && !self.catalog_reading()
            && self.integration_actions.flight.is_none()
            && self.integrations.is_some()
    }

    pub(in crate::shell) fn catalog_writable(&self) -> bool {
        self.integrations_writable()
            && self.snapshot.as_ref().is_some_and(|s| s.controls_available)
            && self
                .integrations
                .as_ref()
                .is_some_and(|s| s.catalog_state != CatalogState::Unavailable)
    }

    pub(in crate::shell) fn refresh_catalog(&mut self) {
        if !self.online {
            return;
        }
        if self.reading() || (self.write_unconfirmed && !self.failed) {
            self.integrations_dirty = true;
            self.integrations_wait_for_catalog = true;
            self.integration_actions.revoke();
            return;
        }
        if self.failed || self.snapshot.is_none() || self.location_unconfirmed {
            self.request_refresh();
            return;
        }
        if !self.catalog_reading() {
            self.integrations_dirty = true;
            self.integrations_wait_for_catalog = true;
            self.integration_actions.revoke();
        }
    }

    pub(in crate::shell) fn host_action(&self, entry: &IntegrationView) -> Option<&'static str> {
        self.integrations_writable()
            .then(|| host_action_key(entry))
            .flatten()
    }

    pub(in crate::shell) fn request_catalog_install(&mut self, id: &str, tx: &mut Tx) {
        if !self.integration_actions.catalog_open || !self.catalog_writable() {
            return;
        }
        let Some(entry) = self
            .integrations
            .as_ref()
            .and_then(|s| s.integrations.iter().find(|e| e.id == id))
        else {
            return;
        };
        let scope = self
            .integration_actions
            .choices
            .get(entry, self.project_available());
        if let Some(install) = Install::catalog(entry, scope) {
            self.request_integration_install(install, format!("integration-install-{id}"), tx);
        }
    }

    pub(in crate::shell) fn request_host_install(
        &mut self,
        entry: &IntegrationView,
        trigger: String,
        tx: &mut Tx,
    ) {
        if self.integrations_writable()
            && let Some(install) = Install::host(entry)
        {
            self.request_integration_install(install, trigger, tx);
        }
    }

    fn request_integration_install(&mut self, install: Install, trigger: String, tx: &mut Tx) {
        let Some(placement) = self
            .controls_placement
            .clone()
            .filter(HistoryFence::placement_current)
        else {
            tx.return_focus(trigger, tx.focus_visible());
            return;
        };
        if self.confirm_remove.is_some()
            || self.integration_actions.confirm_open()
            || !self
                .integrations
                .as_ref()
                .is_some_and(|s| install.applies(&s.integrations, self.project_available()))
        {
            return;
        }
        self.integration_actions.consent = Some(Consent {
            install,
            return_focus: trigger,
            opened_at: self.clock,
            ready: false,
            placement,
        });
        tx.focus(CONFIRM_CANCEL, true);
        tx.wake_at(self.clock + CONSENT_DELAY_S);
    }

    pub(in crate::shell) fn confirm_integration_install(&mut self, wake: &Waker, tx: &mut Tx) {
        if !self.integrations_writable()
            || !self
                .integration_actions
                .confirmation()
                .is_some_and(|(_, ready)| ready)
        {
            return;
        }
        let Some(consent) = self.integration_actions.consent.take() else {
            return;
        };
        if !consent.placement.placement_current() {
            tx.return_focus(consent.return_focus, tx.focus_visible());
            return;
        }
        let Some((backend, snap, integrations)) = self
            .backend
            .clone()
            .zip(self.snapshot.as_ref())
            .zip(self.integrations.as_ref())
            .map(|((b, s), i)| (b, s, i))
        else {
            return;
        };
        let install = consent.install;
        if !install.applies(&integrations.integrations, snap.project_available()) {
            return;
        }
        let directory = snap.directory.clone();
        let guard = if install.is_catalog() {
            let Some(guard) = barrier::try_begin(
                Kind::Plugins,
                &backend.base,
                self.confirmed_settled_id,
                self.observer,
                wake.clone(),
            ) else {
                self.write_unconfirmed = true;
                self.dirty = true;
                self.integrations_dirty = true;
                tx.return_focus(consent.return_focus, tx.focus_visible());
                return;
            };
            self.integration_actions.close();
            self.write_active = true;
            self.read = None;
            self.dirty = false;
            self.pause_integrations_read();
            tx.return_focus(ADD_TRIGGER, tx.focus_visible());
            Some(guard)
        } else {
            self.pause_integrations_read();
            tx.return_focus(consent.return_focus, tx.focus_visible());
            None
        };
        let (out, rx) = bounded(1);
        let dispatch = Arc::new(AtomicBool::new(true));
        let catalog_scope = match &install {
            Install::Catalog { scope, .. } => Some(match scope {
                IntegrationScope::Global => Scope::Global,
                IntegrationScope::Project => Scope::Project,
            }),
            Install::Host { .. } => None,
        };
        let fence = consent.placement;
        self.integration_actions.flight = Some(Flight {
            rx,
            location_epoch: self.location_epoch,
            session: backend.session.clone(),
            dispatch: dispatch.clone(),
            directory: directory.clone(),
            catalog_scope,
        });
        #[cfg(test)]
        let dispatch_gate = self.integration_actions.dispatch_gate.take();
        let wake = wake.clone();
        platform::spawn(async move {
            #[cfg(test)]
            if let Some(gate) = dispatch_gate {
                let _ = gate.recv().await;
            }
            // The UI can revoke an intent before its task claims the one allowed dispatch.
            if dispatch.swap(false, Ordering::AcqRel) && fence.placement_current() {
                let reply = install.send(&backend, &backend.workspace, &directory).await;
                let result = if reply.notice().1 {
                    Err(ActionError::Failed)
                } else {
                    Ok(())
                };
                let _ = out.send(reply).await;
                if let Some(guard) = guard {
                    guard.finish(result);
                }
            }
            drop(out);
            wake();
        });
    }

    pub(super) fn poll_integration_actions(&mut self, wake: &Waker, tx: &mut Tx) -> bool {
        let closed = std::mem::take(&mut self.integration_actions.return_after_move);
        if closed && self.visible && self.expanded {
            tx.return_focus(PLUGINS_HEADING, tx.focus_visible());
        }
        let consent_changed = if let Some(consent) = &mut self.integration_actions.consent {
            let due = consent.opened_at + CONSENT_DELAY_S;
            let ready = self.clock >= due;
            if !ready {
                tx.wake_at(due);
            }
            std::mem::replace(&mut consent.ready, ready) != ready
        } else {
            false
        };
        let Some(flight) = &self.integration_actions.flight else {
            return closed || consent_changed;
        };
        let reply = match flight.rx.try_recv() {
            Ok(reply) => Some(reply),
            Err(codenomad_client::TryRecvError::Closed) => None,
            Err(codenomad_client::TryRecvError::Empty) => return closed || consent_changed,
        };
        let current = flight.location_epoch == self.location_epoch
            && self
                .backend
                .as_ref()
                .is_some_and(|b| b.session == flight.session);
        let pending = match (&reply, flight.catalog_scope) {
            (Some(InstallReply::Catalog(Ok(spec))), Some(scope)) => {
                Some((flight.directory.clone(), scope, spec.clone()))
            }
            _ => None,
        };
        self.integration_actions.flight = None;
        if let Some((directory, scope, spec)) = pending {
            self.record_pending_install(directory, scope, spec);
        }
        self.integrations_dirty = true;
        if current {
            self.integration_actions.feedback = reply.map(|r| r.notice());
        }
        wake();
        true
    }
}
