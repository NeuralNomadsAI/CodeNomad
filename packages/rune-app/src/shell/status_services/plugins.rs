//! Right-panel Status: Plugins controls, source add/remove, and package actions state.
mod correlation;
mod integration_actions;
mod mutations;
mod poll;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub(super) use correlation::integration_matches_source;
pub(super) use integration_actions::{ADD_TRIGGER, CATALOG_CLOSE, CONFIRM_CANCEL};

use super::barrier::{self, Kind};
use crate::{backend::Backend, settings::integrations::Conversation};
#[cfg(test)]
use codenomad_client::bounded;
use codenomad_client::{
    Receiver, Sender,
    backend::HistoryFence,
    plugins::{self, RemovalTarget, Scope, Snapshot},
    settings::integrations::IntegrationsSnapshot,
};
use integration_actions::IntegrationActions;
use mutations::{PendingActivation, PendingAdd, PendingPackage, PendingRemove};
use poll::ReadFlight;
use rune::TextEdit;
use std::collections::{HashMap, HashSet};

pub(super) const CONSENT_DELAY_S: f64 = 0.6;
pub(super) const CONSENT_EXPIRY_S: f64 = 120.0;
pub(super) const INSTALL_PENDING_S: f64 = 120.0;
pub(super) const REVISION_RETRY_DELAYS_S: &[f64] = &[0.5, 1.0, 1.5, 2.0, 2.5, 2.5];

#[derive(Clone, Debug)]
pub(super) struct ConfirmRemove {
    pub removal: RemovalTarget,
    pub opened_at: f64,
    pub consent_epoch: u64,
    pub ready_notified: bool,
    pub return_focus: Option<String>,
}

#[derive(Clone, Debug)]
pub(super) struct PendingInstall {
    pub directory: String,
    pub scope: Scope,
    pub spec: String,
    pub started_at: f64,
    pub expired_notified: bool,
    pub seen_in_snapshot: bool,
    pub reconciled: bool,
}

pub(crate) struct PluginsPanel {
    observer: u64,
    pub(super) expanded: bool,
    pub(super) backend: Option<Backend>,
    pub(super) online: bool,
    visible: bool,
    dirty: bool,
    pub(super) clock: f64,
    consent_epoch: u64,
    location_epoch: u64,
    pub(super) write_unconfirmed: bool,
    unconfirmed_revision_scope: Option<Scope>,
    revision_retry_at: Option<f64>,
    revision_retries: u8,
    pub(super) write_active: bool,
    location_unconfirmed: bool,
    confirmed_settled_id: u64,
    attempted_settled_id: u64,
    confirmed_package_generations: HashMap<String, u64>,
    attempted_package_generations: HashMap<String, u64>,
    unconfirmed_packages: HashSet<String>,
    pub(super) runtime_unconfirmed: HashSet<String>,
    read: Option<ReadFlight>,
    controls_placement: Option<HistoryFence>,
    pending_activation: Option<PendingActivation>,
    pending_add: Option<PendingAdd>,
    pending_remove: Option<PendingRemove>,
    pending_packages: Vec<PendingPackage>,
    pub(super) pending_installs: Vec<PendingInstall>,
    pub(super) snapshot: Option<Snapshot>,
    pub(super) unsupported: bool,
    pub(super) failed: bool,
    pub(super) feedback_error: Option<String>,
    pub(super) add_open: bool,
    pub(crate) add_spec: TextEdit,
    pub(super) add_scope: Scope,
    pub(super) add_error: Option<String>,
    pub(super) add_info_open: bool,
    pub(super) open_info_key: Option<String>,
    pub(super) open_overflow_key: Option<String>,
    pub(super) integration_actions: IntegrationActions,
    pub(super) conversation: Conversation,
    pub(super) integrations: Option<IntegrationsSnapshot>,
    pub(super) integrations_failed: bool,
    integrations_dirty: bool,
    integrations_opened: bool,
    integrations_handoff: bool,
    integrations_loaded_at: Option<f64>,
    integrations_write_generation: u64,
    integrations_wait_for_catalog: bool,
    integrations_catalog_stamp: Option<String>,
    integrations_read: Option<(Sender<()>, Receiver<Option<IntegrationsSnapshot>>)>,
    pub(super) confirm_remove: Option<ConfirmRemove>,
}

impl Default for PluginsPanel {
    fn default() -> Self {
        Self {
            observer: barrier::next_observer(),
            expanded: true,
            backend: None,
            online: false,
            visible: false,
            dirty: false,
            clock: 0.0,
            consent_epoch: 1,
            location_epoch: 1,
            write_unconfirmed: false,
            unconfirmed_revision_scope: None,
            revision_retry_at: None,
            revision_retries: 0,
            write_active: false,
            location_unconfirmed: false,
            confirmed_settled_id: 0,
            attempted_settled_id: 0,
            confirmed_package_generations: HashMap::new(),
            attempted_package_generations: HashMap::new(),
            unconfirmed_packages: HashSet::new(),
            runtime_unconfirmed: HashSet::new(),
            read: None,
            controls_placement: None,
            pending_activation: None,
            pending_add: None,
            pending_remove: None,
            pending_packages: Vec::new(),
            pending_installs: Vec::new(),
            snapshot: None,
            unsupported: false,
            failed: false,
            feedback_error: None,
            add_open: false,
            add_spec: TextEdit::new(""),
            add_scope: Scope::Global,
            add_error: None,
            add_info_open: false,
            open_info_key: None,
            open_overflow_key: None,
            integration_actions: IntegrationActions::default(),
            conversation: Conversation::default(),
            integrations: None,
            integrations_failed: false,
            integrations_dirty: true,
            integrations_opened: false,
            integrations_handoff: false,
            integrations_loaded_at: None,
            integrations_write_generation: 0,
            integrations_wait_for_catalog: false,
            integrations_catalog_stamp: None,
            integrations_read: None,
            confirm_remove: None,
        }
    }
}

impl PluginsPanel {
    fn revoke_consent(&mut self) {
        self.consent_epoch = self.consent_epoch.wrapping_add(1);
        self.confirm_remove = None;
        self.integration_actions.revoke();
    }

    pub(super) fn switch_session(&mut self, backend: &Backend) {
        if self
            .backend
            .as_ref()
            .is_some_and(|old| old.same_checkout(backend))
        {
            if self
                .backend
                .as_ref()
                .is_some_and(|old| old.session != backend.session)
            {
                self.conversation.invalidate();
                let needs_integrations_refresh = self.integrations_read.is_some()
                    || self.integrations_failed
                    || self
                        .integrations
                        .as_ref()
                        .is_none_or(|snap| snap.integrations.iter().any(|entry| entry.configured));
                self.pause_integrations_read();
                self.integrations_handoff = true;
                if self
                    .controls_placement
                    .as_ref()
                    .is_some_and(HistoryFence::placement_current)
                {
                    self.controls_placement = Some(backend.history_fence());
                }
                if needs_integrations_refresh {
                    self.integrations_dirty = true;
                }
                self.integration_actions.close();
            }
            self.backend = Some(backend.clone());
            self.revoke_consent();
        } else {
            self.bind(backend);
        }
    }

    pub(super) fn attach(&mut self, backend: Option<&Backend>) {
        if backend.is_some_and(|next| self.same_scope(next)) {
            self.online(false);
            return;
        }
        let expanded = self.expanded;
        let clock = self.clock;
        *self = Self {
            expanded,
            clock,
            ..Self::default()
        };
    }

    pub(super) fn bind(&mut self, backend: &Backend) {
        if !self.same_scope(backend) {
            self.attach(Some(backend));
            self.backend = (!backend.workspace.is_empty()).then(|| backend.clone());
            self.dirty = true;
            self.write_unconfirmed = true;
        } else if self.backend.is_none() && !backend.workspace.is_empty() {
            self.backend = Some(backend.clone());
            self.dirty = true;
            self.write_unconfirmed = true;
        }
    }

    pub(super) fn same_scope(&self, next: &Backend) -> bool {
        self.backend.as_ref().is_some_and(|prev| {
            prev.same_session_scope(next)
                && (self.location_unconfirmed || prev.session_directory == next.session_directory)
        })
    }

    pub(super) fn workspace_id(&self) -> Option<&str> {
        self.backend
            .as_ref()
            .map(|b| b.workspace.as_str())
            .filter(|id| !id.is_empty())
    }

    pub(super) fn online(&mut self, online: bool) {
        if online {
            self.integrations_handoff = false;
        }
        if self.online != online {
            self.online = online;
            self.dirty = true;
            if !online {
                self.conversation.invalidate();
                self.read = None;
                self.unconfirmed_revision_scope = None;
                self.revision_retry_at = None;
                self.revision_retries = 0;
                self.integrations_read = None;
                self.integrations_dirty = true;
                self.open_overflow_key = None;
                self.write_unconfirmed = true;
                self.location_unconfirmed = true;
                self.location_epoch = self.location_epoch.wrapping_add(1);
                self.revoke_consent();
                if let Some(backend) = &mut self.backend
                    && !backend.session.is_empty()
                {
                    backend.session_directory = None;
                }
            }
        }
    }

    pub(super) fn require_revalidation(&mut self) {
        self.conversation.invalidate();
        self.online = true;
        self.write_unconfirmed = true;
        self.location_unconfirmed = true;
        self.location_epoch = self.location_epoch.wrapping_add(1);
        self.read = None;
        self.unconfirmed_revision_scope = None;
        self.revision_retry_at = None;
        self.revision_retries = 0;
        self.integrations_read = None;
        self.dirty = true;
        self.integrations_dirty = true;
        self.open_overflow_key = None;
        self.revoke_consent();
        if let Some(backend) = &mut self.backend
            && !backend.session.is_empty()
        {
            backend.session_directory = None;
        }
    }

    pub(super) fn synchronized(&mut self) {
        self.online(true);
    }

    pub(super) fn location_moved(&mut self) {
        self.conversation.invalidate();
        self.unconfirmed_revision_scope = None;
        self.revision_retry_at = None;
        self.revision_retries = 0;
        self.online = false;
        self.write_unconfirmed = true;
        self.location_unconfirmed = true;
        self.location_epoch = self.location_epoch.wrapping_add(1);
        self.read = None;
        self.integrations = None;
        self.integrations_read = None;
        self.integrations_dirty = true;
        self.dirty = true;
        self.feedback_error = None;
        self.add_open = false;
        self.add_spec = TextEdit::new("");
        self.add_error = None;
        self.add_info_open = false;
        self.open_info_key = None;
        self.open_overflow_key = None;
        self.integration_actions.close_after_move();
        self.runtime_unconfirmed.clear();
        self.revoke_consent();
        if let Some(backend) = &mut self.backend {
            backend.session_directory = None;
        }
    }

    pub(super) fn invalidate(&mut self, directory: Option<&str>) {
        let matches = directory.is_none_or(|dir| {
            self.snapshot
                .as_ref()
                .is_none_or(|snap| plugins::location_matches(&snap.directory, dir))
        });
        if matches {
            self.dirty = true;
            self.revision_retry_at = None;
            self.integrations_dirty = true;
            self.revoke_consent();
        }
    }

    pub(super) fn invalidate_integrations(&mut self, directory: Option<&str>) {
        if directory.is_none_or(|directory| {
            self.snapshot
                .as_ref()
                .is_none_or(|snapshot| plugins::location_matches(&snapshot.directory, directory))
        }) {
            self.integrations_dirty = true;
            self.integration_actions.revoke();
        }
    }

    pub(super) fn integration_catalog_changed(&mut self, fetched_at: &str) {
        if self
            .integrations
            .as_ref()
            .and_then(|snap| snap.fetched_at.as_deref())
            != Some(fetched_at)
        {
            self.integration_actions.revoke();
        }
        self.integrations_catalog_stamp = Some(fetched_at.to_owned());
    }

    fn pause_integrations_read(&mut self) {
        self.integrations_dirty |= self.integrations_read.take().is_some();
    }

    pub(super) fn show(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            if visible {
                self.dirty = true;
                self.integrations_opened = true;
            } else {
                self.read = None;
                self.revision_retry_at = None;
                self.pause_integrations_read();
                self.add_info_open = false;
                self.open_info_key = None;
                self.open_overflow_key = None;
                self.integration_actions.close();
                self.revoke_consent();
            }
        }
    }

    pub(super) fn toggle_section(&mut self) {
        self.expanded = !self.expanded;
        self.add_info_open = false;
        self.open_info_key = None;
        self.open_overflow_key = None;
        if self.expanded {
            self.dirty = true;
            self.integrations_opened = true;
        } else {
            self.read = None;
            self.revision_retry_at = None;
            self.pause_integrations_read();
            self.integration_actions.close();
            self.revoke_consent();
        }
    }

    pub(super) fn toggle_info(&mut self, key: String) {
        if self.open_info_key.as_deref() == Some(key.as_str()) {
            self.open_info_key = None;
        } else {
            self.open_info_key = Some(key);
        }
    }

    pub(in crate::shell) fn dismiss_actions(&mut self, tx: &mut rune::Tx) -> bool {
        let Some(key) = self.open_overflow_key.take() else {
            return false;
        };
        let trigger = if key == "add" {
            "plugins-add-toggle".to_owned()
        } else {
            format!("plugin-actions-{key}")
        };
        tx.return_focus(trigger, tx.focus_visible());
        true
    }

    pub(super) fn request_refresh(&mut self) {
        if !self.online || self.write_active {
            return;
        }
        self.failed = false;
        self.feedback_error = None;
        self.unconfirmed_revision_scope = None;
        self.revision_retry_at = None;
        self.revision_retries = 0;
        self.dirty = true;
        self.integrations_dirty = true;
        self.integrations_wait_for_catalog = true;
        self.revoke_consent();
    }

    pub(super) fn open_add(&mut self) {
        self.add_open = !self.add_open;
        self.add_spec = TextEdit::new("");
        self.add_scope = Scope::Global;
        self.add_error = None;
        self.add_info_open = false;
        self.revoke_consent();
    }

    pub(super) fn set_add_scope(&mut self, scope: Scope) {
        if scope == Scope::Project
            && !self
                .snapshot
                .as_ref()
                .is_some_and(Snapshot::project_available)
        {
            return;
        }
        self.add_scope = scope;
        self.add_error = None;
    }

    pub(super) fn request_remove_confirm(
        &mut self,
        removal: RemovalTarget,
        trigger_key: String,
        tx: &mut rune::Tx,
    ) {
        if self.mutations_locked() || self.integration_actions.confirm_open() {
            return;
        }
        self.add_open = false;
        self.feedback_error = None;
        let return_focus = Some(trigger_key);
        self.confirm_remove = Some(ConfirmRemove {
            removal,
            opened_at: self.clock,
            consent_epoch: self.consent_epoch,
            ready_notified: false,
            return_focus,
        });
        tx.focus("plugins-remove-cancel", true);
        tx.wake_at(self.clock + CONSENT_DELAY_S);
    }

    pub(super) fn cancel_remove_confirm(&mut self, tx: &mut rune::Tx) -> bool {
        let Some(confirm) = self.confirm_remove.take() else {
            return false;
        };
        if let Some(key) = confirm.return_focus {
            tx.return_focus(key, tx.focus_visible());
        }
        true
    }

    pub(super) fn remove_ready(&self) -> bool {
        self.confirm_remove.as_ref().is_some_and(|confirm| {
            confirm.consent_epoch == self.consent_epoch
                && !self.package_busy(&confirm.removal.target)
                && self.clock - confirm.opened_at >= CONSENT_DELAY_S
                && self.clock - confirm.opened_at <= CONSENT_EXPIRY_S
        })
    }

    pub(in crate::shell) fn reading(&self) -> bool {
        self.read.is_some()
    }

    #[cfg(test)]
    pub(super) fn dirty(&self) -> bool {
        self.dirty
    }

    #[cfg(test)]
    pub(super) fn unconfirmed_revision_scope(&self) -> Option<Scope> {
        self.unconfirmed_revision_scope
    }

    #[cfg(test)]
    pub(super) fn revision_retry_at(&self) -> Option<f64> {
        self.revision_retry_at
    }

    #[cfg(test)]
    pub(super) fn inject_stale_integrations_read(&mut self, snap: Option<IntegrationsSnapshot>) {
        let (cancel, _cancelled) = bounded(1);
        let (out, rx) = bounded(1);
        let _ = out.try_send(snap);
        self.integrations_read = Some((cancel, rx));
    }

    pub(super) fn mutations_locked(&self) -> bool {
        !self.online || self.write_active || self.write_unconfirmed || self.location_unconfirmed
    }

    pub(super) fn package_busy(&self, target: &str) -> bool {
        self.backend
            .as_ref()
            .is_some_and(|b| barrier::is_active(&Kind::PluginPackage(target.to_owned()), &b.base))
    }

    pub(super) fn package_unconfirmed(&self, target: &str) -> bool {
        self.unconfirmed_packages.contains(target)
    }

    pub(in crate::shell) fn active_target(&self) -> Option<(&Backend, Option<&str>)> {
        let backend = self.backend.as_ref()?;
        let directory = (!self.location_unconfirmed)
            .then(|| {
                self.snapshot
                    .as_ref()
                    .map(|snap| snap.directory.as_str())
                    .or(backend.session_directory.as_deref())
            })
            .flatten();
        Some((backend, directory))
    }
}
