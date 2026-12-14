//! Right-panel Status: Plugins controls, source add/remove, and package actions state.
mod integration_actions;
pub(super) use integration_actions::{ADD_TRIGGER, CATALOG_CLOSE, CONFIRM_CANCEL};

use super::barrier::{self, Kind};
use crate::{backend::Backend, platform, settings::integrations::Conversation, strings::t};
use codenomad_client::{
    Receiver, Sender,
    backend::HistoryFence,
    bounded,
    plugins::{
        self, ActionError, ActivationControl, ActivationResult, ConfigScope, RemovalTarget, Scope,
        Snapshot,
    },
    settings::integrations::{
        self, CatalogState, ConfiguredSourceRef, IntegrationFamily, IntegrationScope,
        IntegrationView, IntegrationsSnapshot,
    },
};
use integration_actions::IntegrationActions;
use rune::TextEdit;
use std::collections::{HashMap, HashSet};

pub(super) const CONSENT_DELAY_S: f64 = 0.6;
pub(super) const CONSENT_EXPIRY_S: f64 = 120.0;
pub(super) const INSTALL_PENDING_S: f64 = 120.0;
pub(super) const REVISION_RETRY_DELAYS_S: &[f64] = &[0.5, 1.0, 1.5, 2.0, 2.5, 2.5];
const MAX_PENDING_INSTALLS: usize = 64;

enum ReadOutcome {
    Snapshot(Box<Snapshot>, u64, HashMap<String, u64>),
    Unsupported,
    Failed,
}

type ReadFlight = (
    Sender<()>,
    Receiver<ReadOutcome>,
    u64,
    HashMap<String, u64>,
    HistoryFence,
);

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

struct PendingActivation {
    id: u64,
    location_epoch: u64,
    name: String,
    scope: Scope,
    enabled: bool,
    rx: Receiver<Result<ActivationResult, ActionError>>,
}

struct PendingAdd {
    id: u64,
    location_epoch: u64,
    directory: String,
    scope: Scope,
    rx: Receiver<Result<String, ActionError>>,
}

struct PendingRemove {
    base: String,
    id: u64,
    location_epoch: u64,
    directory: String,
    removal: RemovalTarget,
}

struct PendingPackage {
    base: String,
    id: u64,
    location_epoch: u64,
    target: String,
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

    pub(super) fn recognized_integration_for_control<'a>(
        &'a self,
        snap: &Snapshot,
        control: &ActivationControl,
    ) -> Option<&'a IntegrationView> {
        let integrations = self.integrations.as_ref()?;
        integrations
            .integrations
            .iter()
            .find(|entry| !entry.ambiguous && integration_matches_control(snap, entry, control))
    }

    pub(super) fn recognized_integration_for_target<'a>(
        &'a self,
        snap: &Snapshot,
        target: &str,
    ) -> Option<&'a IntegrationView> {
        let integrations = self.integrations.as_ref()?;
        integrations
            .integrations
            .iter()
            .find(|entry| !entry.ambiguous && integration_matches_target(snap, entry, target))
    }

    pub(super) fn project_locked(
        &self,
        control: &ActivationControl,
        entry: Option<&IntegrationView>,
    ) -> bool {
        if control.managed_by_codenomad {
            return false;
        }
        if entry.is_some_and(|entry| entry.family == IntegrationFamily::Native) {
            return true;
        }
        if !self.catalog_supported() {
            return false;
        }
        if self.integrations_dirty
            || self.integrations_handoff
            || self.integrations_catalog_stamp.is_some()
        {
            return true;
        }
        // A passive refresh keeps the family already identified for this control.
        if entry.is_some() {
            return false;
        }
        if self.catalog_reading() {
            return true;
        }
        if self.integrations_failed
            || self
                .integrations
                .as_ref()
                .is_some_and(|s| s.catalog_state == CatalogState::Unavailable)
        {
            // The server catalogue admits only neuralnomads.<integration-id> plugin IDs.
            // This excludes ordinary controls without assigning a family to a candidate.
            return control
                .id
                .strip_prefix("neuralnomads.")
                .is_some_and(integrations::valid_integration_id);
        }
        self.integrations.is_none()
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

    pub(super) fn is_install_pending(&self, directory: &str, spec: &str) -> bool {
        self.pending_installs.iter().any(|item| {
            plugins::location_matches(&item.directory, directory)
                && item.spec == spec
                && self.clock - item.started_at <= INSTALL_PENDING_S
        })
    }

    pub(super) fn pending_specs_for<'a>(&'a self, snap: &'a Snapshot) -> Vec<&'a str> {
        let mut out = Vec::new();
        for item in &self.pending_installs {
            if !plugins::location_matches(&item.directory, &snap.directory) {
                continue;
            }
            let managed = snap
                .configured_sources
                .iter()
                .any(|s| s.target == item.spec && s.managed_by_codenomad);
            if managed {
                continue;
            }
            let loaded = snap.runtime.iter().any(|r| match &r.source {
                plugins::RuntimeSource::Package { target, .. } => target == &item.spec,
                _ => false,
            });
            if loaded {
                continue;
            }
            let configured = snap
                .configured_sources
                .iter()
                .any(|s| s.target == item.spec);
            let pending = self.clock - item.started_at <= INSTALL_PENDING_S;
            if (!item.reconciled || configured || pending) && !out.contains(&item.spec.as_str()) {
                out.push(item.spec.as_str());
            }
        }
        out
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

    pub(super) fn toggle_activation(
        &mut self,
        plugin_id: String,
        scope: Scope,
        enabled: bool,
        managed_by_codenomad: bool,
        wake: &rune::Waker,
    ) {
        if self.mutations_locked() || !self.visible || !self.expanded {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(snap) = &self.snapshot else {
            return;
        };
        if !snap.controls_available || !snap.scope_available(scope) {
            return;
        }
        if scope == Scope::Project {
            let Some(control) = snap.controls.iter().find(|c| c.id == plugin_id) else {
                return;
            };
            let entry = self.recognized_integration_for_control(snap, control);
            if self.project_locked(control, entry) {
                return;
            }
        }
        let directory = snap.directory.clone();
        let Some(guard) = barrier::try_begin(
            Kind::Plugins,
            &backend.base,
            self.confirmed_settled_id,
            self.observer,
            wake.clone(),
        ) else {
            self.write_unconfirmed = true;
            self.dirty = true;
            return;
        };
        self.read = None;
        self.pause_integrations_read();
        self.dirty = false;
        self.feedback_error = None;
        self.revoke_consent();
        self.write_active = true;
        let (tx, rx) = bounded(1);
        let id = guard.id();
        self.pending_activation = Some(PendingActivation {
            id,
            location_epoch: self.location_epoch,
            name: plugin_id.clone(),
            scope,
            enabled,
            rx,
        });
        platform::spawn(async move {
            let outcome = plugins::set_activation(
                &backend,
                &directory,
                &plugin_id,
                scope,
                enabled,
                managed_by_codenomad,
            )
            .await;
            let status = outcome.as_ref().map(|_| ()).map_err(Clone::clone);
            let _ = tx.send(outcome).await;
            guard.finish(status);
        });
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

    pub(in crate::shell) fn apply_missions_activation(
        &mut self,
        backend: &Backend,
        enabled: bool,
        outcome: Result<ActivationResult, ActionError>,
    ) {
        let same_workspace = self.backend.as_ref().is_some_and(|cur| {
            cur.base == backend.base
                && cur.workspace == backend.workspace
                && cur.client.same_connection(&backend.client)
        });
        if !same_workspace {
            return;
        }
        match outcome {
            Ok(ActivationResult {
                snapshot: snap,
                reload_pending,
            }) if !self.write_active
                && !self.write_unconfirmed
                && !self.location_unconfirmed
                && self.snapshot.as_ref().is_some_and(|cur| {
                    plugins::location_matches(&cur.directory, &snap.directory)
                }) =>
            {
                self.read = None;
                self.pause_integrations_read();
                let missing_revisions = snap.targets.iter().any(|target| {
                    target.scope == Scope::Global
                        && (target.exists || reload_pending)
                        && target.expected_revision.is_none()
                });
                if enabled
                    && reload_pending
                    && snap
                        .controls
                        .iter()
                        .any(|c| c.id == plugins::MISSIONS_PLUGIN_ID && c.managed_by_codenomad)
                {
                    self.runtime_unconfirmed
                        .insert(plugins::MISSIONS_PLUGIN_ID.to_owned());
                } else if !enabled {
                    self.runtime_unconfirmed.remove(plugins::MISSIONS_PLUGIN_ID);
                }
                self.prune_loaded_installs(&snap);
                self.revoke_consent();
                self.snapshot = Some(snap);
                self.failed = false;
                self.integrations_dirty = true;
                self.unconfirmed_revision_scope = missing_revisions.then_some(Scope::Global);
                self.revision_retry_at = None;
                self.revision_retries = 0;
                if missing_revisions {
                    self.write_unconfirmed = true;
                    self.dirty = true;
                }
            }
            Ok(_) | Err(_) => {
                self.dirty = true;
                self.integrations_dirty = true;
            }
        }
    }

    pub(super) fn submit_add(&mut self, wake: &rune::Waker) {
        if self.mutations_locked() || !self.visible || !self.expanded {
            return;
        }
        let spec = self.add_spec.text.trim().to_owned();
        if spec.is_empty() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(snap) = &self.snapshot else {
            return;
        };
        if !snap.controls_available {
            return;
        }
        let scope = self.add_scope;
        if scope == Scope::Project && !snap.project_available() {
            return;
        }
        let directory = snap.directory.clone();
        let Some(guard) = barrier::try_begin(
            Kind::Plugins,
            &backend.base,
            self.confirmed_settled_id,
            self.observer,
            wake.clone(),
        ) else {
            self.write_unconfirmed = true;
            self.dirty = true;
            return;
        };
        self.read = None;
        self.pause_integrations_read();
        self.dirty = false;
        self.add_error = None;
        self.feedback_error = None;
        self.write_active = true;
        let (tx, rx) = bounded(1);
        let id = guard.id();
        self.pending_add = Some(PendingAdd {
            id,
            location_epoch: self.location_epoch,
            directory: directory.clone(),
            scope,
            rx,
        });
        platform::spawn(async move {
            let outcome = plugins::add_source(&backend, &directory, scope, &spec).await;
            let status = outcome.as_ref().map(|_| ()).map_err(Clone::clone);
            let _ = tx.send(outcome).await;
            guard.finish(status);
        });
    }

    pub(super) fn confirm_and_remove(&mut self, wake: &rune::Waker) {
        if self.mutations_locked() || !self.visible || !self.expanded || !self.remove_ready() {
            return;
        }
        let Some(confirm) = self.confirm_remove.take() else {
            return;
        };
        let removal = confirm.removal;
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(snap) = &self.snapshot else {
            return;
        };
        if !snap.controls_available {
            return;
        }
        let directory = snap.directory.clone();
        let Some(guard) = barrier::try_begin(
            Kind::Plugins,
            &backend.base,
            self.confirmed_settled_id,
            self.observer,
            wake.clone(),
        ) else {
            self.write_unconfirmed = true;
            self.dirty = true;
            return;
        };
        self.read = None;
        self.pause_integrations_read();
        self.dirty = false;
        self.feedback_error = None;
        self.write_active = true;
        self.pending_remove = Some(PendingRemove {
            base: backend.base.clone(),
            id: guard.id(),
            location_epoch: self.location_epoch,
            directory: directory.clone(),
            removal: removal.clone(),
        });
        platform::spawn(async move {
            let outcome = plugins::remove_source(&backend, &directory, &removal).await;
            guard.finish(outcome);
        });
    }

    pub(super) fn run_package(&mut self, target: String, update: bool, wake: &rune::Waker) {
        if self.mutations_locked()
            || !self.visible
            || !self.expanded
            || self.unconfirmed_packages.contains(&target)
        {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(snap) = &self.snapshot else {
            return;
        };
        if !snap.controls_available {
            return;
        }
        let directory = snap.directory.clone();
        let kind = Kind::PluginPackage(target.clone());
        let expected = self
            .confirmed_package_generations
            .get(&target)
            .copied()
            .unwrap_or(0);
        let Some(guard) =
            barrier::try_begin(kind, &backend.base, expected, self.observer, wake.clone())
        else {
            self.unconfirmed_packages.insert(target);
            self.dirty = true;
            return;
        };
        self.feedback_error = None;
        self.unconfirmed_packages.insert(target.clone());
        self.pending_packages.push(PendingPackage {
            base: backend.base.clone(),
            id: guard.id(),
            location_epoch: self.location_epoch,
            target: target.clone(),
        });
        platform::spawn(async move {
            let outcome = plugins::run_package_action(&backend, &directory, &target, update).await;
            guard.finish(outcome);
        });
    }

    pub(super) fn poll(
        &mut self,
        now: f64,
        reads: &platform::reads::Reads,
        wake: &rune::Waker,
        tx: &mut rune::Tx,
    ) -> bool {
        self.clock = now;
        let mut changed = self.poll_integration_actions(wake, tx);

        if let Some(confirm) = &mut self.confirm_remove {
            let elapsed = now - confirm.opened_at;
            if confirm.consent_epoch != self.consent_epoch || elapsed > CONSENT_EXPIRY_S {
                let return_focus = confirm.return_focus.clone();
                self.confirm_remove = None;
                if let Some(key) = return_focus {
                    tx.return_focus(key, tx.focus_visible());
                }
                changed = true;
            } else if elapsed < CONSENT_DELAY_S {
                tx.wake_at(confirm.opened_at + CONSENT_DELAY_S);
            } else {
                if !confirm.ready_notified {
                    confirm.ready_notified = true;
                    changed = true;
                }
                tx.wake_at(confirm.opened_at + CONSENT_EXPIRY_S + 0.01);
            }
        }

        let mut next_install_due: Option<f64> = None;
        let snapshot = self.snapshot.as_ref();
        let mut expired_pruned = false;
        self.pending_installs.retain_mut(|item| {
            let end = item.started_at + INSTALL_PENDING_S;
            if now > end {
                if item.reconciled
                    && snapshot.is_some_and(|snap| {
                        plugins::location_matches(&item.directory, &snap.directory)
                            && !snap
                                .configured_sources
                                .iter()
                                .any(|s| s.target == item.spec)
                    })
                {
                    expired_pruned = true;
                    return false;
                }
                if !item.expired_notified {
                    item.expired_notified = true;
                    changed = true;
                }
            } else {
                let due = end + 0.01;
                next_install_due = Some(next_install_due.map_or(due, |cur| cur.min(due)));
            }
            true
        });
        changed |= expired_pruned;
        if let Some(due) = next_install_due {
            tx.wake_at(due);
        }

        if let Some(due) = self.revision_retry_at {
            if now >= due {
                self.revision_retry_at = None;
                if self.unconfirmed_revision_scope.is_some() {
                    self.dirty = true;
                }
            } else if self.visible && self.expanded && self.online {
                tx.wake_at(due);
            }
        }

        let writes_settled = self.poll_writes(wake);
        changed |= writes_settled;
        self.integrations_dirty |= writes_settled;

        if let Some(base) = self.backend.as_ref().map(|b| b.base.clone()) {
            let obs = barrier::observe(&Kind::Plugins, &base, self.observer, wake);
            self.integrations_dirty |=
                std::mem::replace(&mut self.integrations_write_generation, obs.settled_id)
                    != obs.settled_id;
            if obs.active {
                self.pause_integrations_read();
                if !self.write_active {
                    self.write_active = true;
                    changed = true;
                }
                if self.read.take().is_some() {
                    changed = true;
                }
            } else {
                let was_writing = std::mem::take(&mut self.write_active);
                let foreign_settled =
                    obs.settled_id != 0 && self.confirmed_settled_id != obs.settled_id;
                let in_flight_covers = self
                    .read
                    .as_ref()
                    .is_some_and(|(_, _, read_gen, _, _)| *read_gen == obs.settled_id);
                let already_failed = (self.failed || self.unsupported)
                    && self.attempted_settled_id == obs.settled_id;
                if foreign_settled {
                    if self.pending_activation.is_none()
                        && self.pending_add.is_none()
                        && self.pending_remove.is_none()
                    {
                        if !self.write_unconfirmed {
                            self.write_unconfirmed = true;
                            self.revoke_consent();
                            changed = true;
                        }
                        if !self.dirty && !in_flight_covers && !already_failed {
                            self.dirty = true;
                            changed = true;
                        }
                    }
                } else if was_writing {
                    changed = true;
                }
            }

            if let Some(snap) = &self.snapshot {
                for target in package_targets(snap) {
                    let kind = Kind::PluginPackage(target.to_owned());
                    let obs = barrier::observe(&kind, &base, self.observer, wake);
                    let confirmed = self
                        .confirmed_package_generations
                        .get(target)
                        .copied()
                        .unwrap_or(0);
                    let in_flight_covers =
                        self.read.as_ref().is_some_and(|(_, _, _, pkg_gens, _)| {
                            pkg_gens.get(target).copied().unwrap_or(0) == obs.settled_id
                        });
                    let already_failed = self.failed
                        && self
                            .attempted_package_generations
                            .get(target)
                            .copied()
                            .unwrap_or(0)
                            == obs.settled_id;
                    if obs.active || obs.settled_id != confirmed {
                        if self.unconfirmed_packages.insert(target.to_owned()) {
                            self.integrations_dirty = true;
                            changed = true;
                        }
                        if !obs.active && !in_flight_covers && !already_failed {
                            self.dirty = true;
                        }
                    }
                }
            }
        }

        if let Some((_, rx, _, _, placement)) = &self.read {
            match rx.try_recv() {
                Ok(outcome) => {
                    let placement = placement.clone();
                    self.read = None;
                    if !self.dirty && !self.write_active {
                        match outcome {
                            ReadOutcome::Snapshot(snap, read_gen, pkg_gens) => {
                                self.controls_placement = Some(placement);
                                let snap = *snap;
                                if self.unconfirmed_revision_scope.is_some_and(|scope| {
                                    snap.targets
                                        .iter()
                                        .find(|target| target.scope == scope)
                                        .is_none_or(|target| target.expected_revision.is_none())
                                }) {
                                    if let Some(&delay) = REVISION_RETRY_DELAYS_S
                                        .get(usize::from(self.revision_retries))
                                    {
                                        self.failed = false;
                                        self.revision_retries += 1;
                                        let due = now + delay;
                                        self.revision_retry_at = Some(due);
                                        tx.wake_at(due);
                                    } else {
                                        self.failed = true;
                                        self.revision_retry_at = None;
                                    }
                                    return true;
                                }
                                if self.open_overflow_key.is_some()
                                    && self.snapshot.as_ref() != Some(&snap)
                                {
                                    self.open_overflow_key = None;
                                }
                                let moved = self.snapshot.as_ref().is_some_and(|prev| {
                                    !plugins::location_matches(&prev.directory, &snap.directory)
                                });
                                if moved {
                                    self.integrations = None;
                                    self.integrations_read = None;
                                    self.add_open = false;
                                    self.add_spec = TextEdit::new("");
                                    self.add_error = None;
                                    self.add_info_open = false;
                                    self.open_info_key = None;
                                    self.feedback_error = None;
                                    self.runtime_unconfirmed.clear();
                                } else {
                                    self.runtime_unconfirmed.retain(|plugin_id| {
                                        snap.controls.iter().any(|c| {
                                            c.id == *plugin_id
                                                && c.managed_by_codenomad
                                                && c.runtime.is_none()
                                        })
                                    });
                                }
                                if let Some(backend) = &mut self.backend
                                    && !backend.session.is_empty()
                                {
                                    backend.session_directory = Some(snap.directory.clone());
                                }
                                self.location_unconfirmed = false;
                                self.prune_loaded_installs(&snap);
                                self.revoke_consent();
                                let base = self.backend.as_ref().map(|b| b.base.as_str());
                                let live_gen =
                                    base.map_or(0, |b| barrier::settled_id(&Kind::Plugins, b));
                                let active =
                                    base.is_some_and(|b| barrier::is_active(&Kind::Plugins, b));
                                let mut need_reread = false;
                                let targets = package_targets(&snap);
                                self.unconfirmed_packages
                                    .retain(|target| targets.contains(&target.as_str()));
                                for target in targets {
                                    let at_read = pkg_gens.get(target).copied().unwrap_or(0);
                                    let live = base.map_or(0, |b| {
                                        barrier::settled_id(
                                            &Kind::PluginPackage(target.to_owned()),
                                            b,
                                        )
                                    });
                                    let pkg_active = base.is_some_and(|b| {
                                        barrier::is_active(
                                            &Kind::PluginPackage(target.to_owned()),
                                            b,
                                        )
                                    });
                                    if !pkg_active && live == at_read {
                                        self.confirmed_package_generations
                                            .insert(target.to_owned(), at_read);
                                        self.unconfirmed_packages.remove(target);
                                    } else {
                                        self.unconfirmed_packages.insert(target.to_owned());
                                        self.integrations_dirty = true;
                                        if !pkg_active {
                                            need_reread = true;
                                        }
                                    }
                                }
                                self.integrations_dirty |= self.integrations_failed
                                    || self.snapshot.as_ref().is_some_and(|old| old != &snap);
                                let controls_available = snap.controls_available;
                                self.snapshot = Some(snap);
                                if moved || !controls_available {
                                    self.close_catalog(tx);
                                }
                                self.unsupported = false;
                                self.failed = false;
                                if !active && live_gen == read_gen {
                                    self.unconfirmed_revision_scope = None;
                                    self.revision_retry_at = None;
                                    self.revision_retries = 0;
                                    self.confirmed_settled_id = read_gen;
                                    self.write_unconfirmed = false;
                                } else {
                                    self.write_unconfirmed = true;
                                    if !active {
                                        need_reread = true;
                                    }
                                }
                                if need_reread {
                                    self.dirty = true;
                                }
                            }
                            ReadOutcome::Unsupported => {
                                self.unconfirmed_revision_scope = None;
                                self.revision_retry_at = None;
                                self.revision_retries = 0;
                                self.snapshot = None;
                                self.controls_placement = None;
                                self.open_overflow_key = None;
                                self.close_catalog(tx);
                                self.unsupported = true;
                                self.failed = false;
                                self.write_unconfirmed = false;
                                self.location_unconfirmed = false;
                                self.revoke_consent();
                            }
                            ReadOutcome::Failed => self.failed = true,
                        }
                    }
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Closed) => {
                    self.read = None;
                    if !self.dirty && !self.write_active {
                        self.failed = true;
                    }
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Empty) => {}
            }
        }

        if self.dirty
            && self.visible
            && self.expanded
            && self.online
            && self.read.is_none()
            && !self.write_active
            && let Some(mut backend) = self.backend.clone()
        {
            if self.location_unconfirmed && !backend.session.is_empty() {
                backend.session_directory = None;
            }
            let (cancel, cancelled) = bounded(1);
            let (out, rx) = bounded(1);
            let read_gen = barrier::settled_id(&Kind::Plugins, &backend.base);
            let pkg_gens = barrier::package_generations(&backend.base);
            self.attempted_settled_id = read_gen;
            self.attempted_package_generations = pkg_gens.clone();
            self.dirty = false;
            let placement = backend.history_fence();
            self.read = Some((cancel, rx, read_gen, pkg_gens.clone(), placement));
            let (reads, wake) = (reads.clone(), wake.clone());
            platform::spawn(async move {
                let Some(_slot) = reads.background(&cancelled).await else {
                    return;
                };
                if let Some(result) =
                    platform::reads::cancellable(&cancelled, plugins::load(&backend, None)).await
                {
                    let outcome = match result {
                        Ok(Some(snap)) => ReadOutcome::Snapshot(Box::new(snap), read_gen, pkg_gens),
                        Ok(None) => ReadOutcome::Unsupported,
                        Err(_) => ReadOutcome::Failed,
                    };
                    if out.send(outcome).await.is_ok() {
                        wake();
                    }
                }
            });
            changed = true;
        }

        if !self.unconfirmed_packages.is_empty() {
            self.pause_integrations_read();
        }
        // Consume detail results only against an already published catalogue.
        let binding_source = self
            .backend
            .as_ref()
            .zip(self.integrations.as_ref())
            .filter(|(backend, _)| {
                !backend.session.is_empty()
                    && self.integrations_writable()
                    && !self.reading()
                    && !self.dirty
                    && self.unconfirmed_packages.is_empty()
            });
        changed |= self.conversation.poll(
            binding_source,
            reads,
            wake,
            &mut self.integrations_dirty,
            &mut self.feedback_error,
        );
        if let Some(outcome) =
            self.integrations_read
                .as_ref()
                .and_then(|(_, rx)| match rx.try_recv() {
                    Ok(outcome) => Some(outcome),
                    Err(codenomad_client::TryRecvError::Closed) => Some(None),
                    Err(codenomad_client::TryRecvError::Empty) => None,
                })
        {
            self.integrations_read = None;
            if self.write_active
                || self.write_unconfirmed
                || self.integration_actions.in_flight()
                || self.dirty
                || self.read.is_some()
            {
                self.integrations_dirty = true;
            } else if !self.integrations_dirty {
                self.integrations_failed = outcome.is_none();
                self.integrations_loaded_at = outcome.as_ref().map(|_| now);
                if let Some(snap) = outcome {
                    self.integrations = Some(snap);
                    wake();
                }
            }
            changed = true;
        }

        if std::mem::take(&mut self.integrations_opened) && self.integrations_read.is_none() {
            self.integrations_dirty |= self.integrations_loaded_at.is_none_or(|at| now - at >= 5.0);
        }
        if self
            .integrations
            .as_ref()
            .and_then(|snapshot| snapshot.fetched_at.as_ref())
            == self.integrations_catalog_stamp.as_ref()
        {
            self.integrations_catalog_stamp = None;
        }
        if (self.integrations_dirty || self.integrations_catalog_stamp.is_some())
            && self.visible
            && self.expanded
            && self.online
            && !self.location_unconfirmed
            && !self.integrations_handoff
            && !self.write_active
            && !self.write_unconfirmed
            && !self.integration_actions.in_flight()
            && !self.conversation.writing()
            && self.unconfirmed_packages.is_empty()
            && self.integrations_read.is_none()
            && self.read.is_none()
            && let Some(backend) = self.backend.clone()
            && backend.client.supports("integrations")
            && let Some(dir) = self.snapshot.as_ref().map(|s| s.directory.clone())
        {
            self.integrations_dirty = false;
            self.integrations_catalog_stamp = None;
            let wait_for_catalog = std::mem::take(&mut self.integrations_wait_for_catalog);
            let (cancel, cancelled) = bounded(1);
            let (out, rx) = bounded(1);
            self.integrations_read = Some((cancel, rx));
            let (reads, wake) = (reads.clone(), wake.clone());
            let workspace = backend.workspace.clone();
            platform::spawn(async move {
                let Some(_slot) = reads.background(&cancelled).await else {
                    return;
                };
                let Some(loaded) = platform::reads::cancellable(&cancelled, async {
                    if wait_for_catalog {
                        integrations::load(&backend, &workspace, &dir).await
                    } else {
                        integrations::load_display(&backend, &workspace, &dir).await
                    }
                })
                .await
                else {
                    return;
                };
                if cancelled.try_recv().is_err() {
                    let _ = out.send(loaded.ok()).await;
                    wake();
                }
            });
            changed = true;
        }
        changed
    }

    fn poll_writes(&mut self, wake: &rune::Waker) -> bool {
        let mut changed = false;
        if let Some(pending) = &self.pending_activation {
            let outcome = match pending.rx.try_recv() {
                Ok(res) => Some(res),
                Err(codenomad_client::TryRecvError::Closed) => Some(Err(ActionError::Failed)),
                Err(codenomad_client::TryRecvError::Empty) => None,
            };
            if let Some(outcome) = outcome {
                let pending = self.pending_activation.take().unwrap();
                let stale_location =
                    pending.location_epoch != self.location_epoch || self.location_unconfirmed;
                match outcome {
                    Ok(ActivationResult {
                        snapshot: snap,
                        reload_pending,
                    }) if !stale_location => {
                        let missing_revisions = snap.targets.iter().any(|target| {
                            target.scope == pending.scope
                                && (target.exists || reload_pending)
                                && target.expected_revision.is_none()
                        });
                        self.unconfirmed_revision_scope =
                            missing_revisions.then_some(pending.scope);
                        self.revision_retry_at = None;
                        self.revision_retries = 0;
                        if pending.enabled
                            && reload_pending
                            && snap
                                .controls
                                .iter()
                                .any(|c| c.id == pending.name && c.managed_by_codenomad)
                        {
                            self.runtime_unconfirmed.insert(pending.name.clone());
                        } else if !pending.enabled {
                            self.runtime_unconfirmed.remove(&pending.name);
                        }
                        self.prune_loaded_installs(&snap);
                        self.revoke_consent();
                        self.snapshot = Some(snap);
                        self.confirmed_settled_id = self.confirmed_settled_id.max(pending.id);
                        self.write_unconfirmed = missing_revisions;
                        self.failed = false;
                        self.feedback_error = None;
                        self.integrations_dirty = true;
                        if missing_revisions {
                            self.dirty = true;
                        }
                    }
                    Ok(_) => {
                        self.write_unconfirmed = true;
                        self.dirty = true;
                    }
                    Err(err) => {
                        if !stale_location {
                            let scope_label = t(pending.scope.i18n_key());
                            self.feedback_error = Some(
                                t(err.activation_i18n_key())
                                    .replace("{name}", &pending.name)
                                    .replace("{scope}", scope_label),
                            );
                        }
                        self.write_unconfirmed = true;
                        self.dirty = true;
                    }
                }
                changed = true;
            }
        }

        if let Some(pending) = &self.pending_add {
            let outcome = match pending.rx.try_recv() {
                Ok(res) => Some(res),
                Err(codenomad_client::TryRecvError::Closed) => Some(Err(ActionError::Failed)),
                Err(codenomad_client::TryRecvError::Empty) => None,
            };
            if let Some(outcome) = outcome {
                let pending = self.pending_add.take().unwrap();
                let stale_location =
                    pending.location_epoch != self.location_epoch || self.location_unconfirmed;
                match outcome {
                    Ok(spec) => {
                        self.record_pending_install(pending.directory, pending.scope, spec);
                        self.add_open = false;
                        self.add_spec = TextEdit::new("");
                        self.add_error = None;
                        self.write_unconfirmed = true;
                        self.dirty = true;
                    }
                    Err(err) => {
                        if !stale_location {
                            let scope_label = t(pending.scope.i18n_key());
                            let global_label = t(Scope::Global.i18n_key());
                            self.add_error = Some(
                                t(err.add_source_i18n_key())
                                    .replace("{scope}", scope_label)
                                    .replace("{global}", global_label),
                            );
                        }
                        let definite_rejection = !stale_location
                            && matches!(
                                &err,
                                ActionError::Code(code)
                                    if matches!(
                                        code.as_str(),
                                        "invalid-spec"
                                            | "local-path"
                                            | "plugin-id"
                                            | "duplicate"
                                            | "global-only"
                                    )
                            );
                        if definite_rejection {
                            self.confirmed_settled_id = self.confirmed_settled_id.max(pending.id);
                        } else {
                            self.write_unconfirmed = true;
                            self.dirty = true;
                        }
                    }
                }
                changed = true;
            }
        }

        if let Some(pending) = &self.pending_remove
            && let Some(outcome) = barrier::result(&Kind::Plugins, &pending.base, pending.id)
        {
            let pending = self.pending_remove.take().unwrap();
            let stale_location =
                pending.location_epoch != self.location_epoch || self.location_unconfirmed;
            match outcome {
                Ok(()) => {
                    self.pending_installs.retain(|item| {
                        !(plugins::location_matches(&item.directory, &pending.directory)
                            && item.scope == pending.removal.scope
                            && item.spec == pending.removal.target)
                    });
                }
                Err(err) => {
                    if !stale_location {
                        let scope_label = t(pending.removal.scope.i18n_key());
                        self.feedback_error = Some(
                            t(err.remove_source_i18n_key())
                                .replace("{name}", &pending.removal.target)
                                .replace("{scope}", scope_label),
                        );
                    }
                }
            }
            self.write_unconfirmed = true;
            self.dirty = true;
            changed = true;
        }

        let mut i = 0;
        while i < self.pending_packages.len() {
            let p = &self.pending_packages[i];
            let kind = Kind::PluginPackage(p.target.clone());
            let _ = barrier::observe(&kind, &p.base, self.observer, wake);
            if let Some(outcome) = barrier::result(&kind, &p.base, p.id) {
                let p = self.pending_packages.remove(i);
                let stale_location =
                    p.location_epoch != self.location_epoch || self.location_unconfirmed;
                if outcome.is_err() && !stale_location {
                    self.feedback_error =
                        Some(t("settings.pluginPackages.error").replace("{target}", &p.target));
                }
                self.dirty = true;
                changed = true;
            } else {
                i += 1;
            }
        }

        changed
    }

    fn record_pending_install(&mut self, directory: String, scope: Scope, spec: String) {
        self.pending_installs.retain(|item| {
            !(plugins::location_matches(&item.directory, &directory)
                && item.scope == scope
                && item.spec == spec)
        });
        if self.pending_installs.len() >= MAX_PENDING_INSTALLS {
            self.pending_installs.remove(0);
        }
        self.pending_installs.push(PendingInstall {
            directory,
            scope,
            spec,
            started_at: self.clock,
            expired_notified: false,
            seen_in_snapshot: false,
            reconciled: false,
        });
    }

    fn prune_loaded_installs(&mut self, snap: &Snapshot) {
        let clock = self.clock;
        self.pending_installs.retain_mut(|item| {
            if !plugins::location_matches(&item.directory, &snap.directory) {
                return true;
            }
            item.reconciled = true;
            let loaded = snap.runtime.iter().any(|r| match &r.source {
                plugins::RuntimeSource::Package { target, .. } => target == &item.spec,
                _ => false,
            });
            if loaded {
                return false;
            }
            let configured = snap
                .configured_sources
                .iter()
                .any(|s| s.target == item.spec);
            if configured {
                item.seen_in_snapshot = true;
                true
            } else {
                !item.seen_in_snapshot && clock - item.started_at <= INSTALL_PENDING_S
            }
        });
    }
}

fn scope_matches(config_scope: ConfigScope, int_scope: IntegrationScope) -> bool {
    matches!(
        (config_scope, int_scope),
        (ConfigScope::Global, IntegrationScope::Global)
            | (ConfigScope::Project, IntegrationScope::Project)
    )
}

fn ref_correlates(
    snap: &Snapshot,
    scope: ConfigScope,
    path: Option<&str>,
    entry_index: u64,
    refs: &[ConfiguredSourceRef],
) -> bool {
    refs.iter().any(|assoc| {
        scope_matches(scope, assoc.scope)
            && u64::try_from(assoc.entry_index).ok() == Some(entry_index)
            && assoc
                .expected_revision
                .as_deref()
                .is_some_and(|rev| !rev.is_empty())
            && snap.targets.iter().any(|target| {
                scope_matches(
                    match target.scope {
                        Scope::Global => ConfigScope::Global,
                        Scope::Project => ConfigScope::Project,
                    },
                    assoc.scope,
                ) && path.is_some_and(|p| codenomad_client::same_server_path(&target.path, p))
                    && target.expected_revision.as_deref() == assoc.expected_revision.as_deref()
            })
    })
}

fn integration_matches_control(
    snap: &Snapshot,
    entry: &IntegrationView,
    control: &ActivationControl,
) -> bool {
    let mut ids = HashSet::new();
    let mut matched_sources = false;
    for source in &snap.configured_sources {
        if integration_matches_source(snap, entry, source) {
            matched_sources = true;
            if let Some(pid) = &source.plugin_id {
                ids.insert(pid.as_str());
            }
        }
    }
    for rule in &snap.configured_rules {
        if ref_correlates(
            snap,
            rule.scope,
            rule.path.as_deref(),
            rule.entry_index,
            &entry.configured_rules,
        ) {
            ids.insert(rule.selector.as_str());
        }
    }
    if ids.len() == 1 {
        return ids.contains(control.id.as_str());
    }
    if !ids.is_empty() || matched_sources {
        return false;
    }
    if let Some(runtime_id) = entry.plugin.runtime_id.as_deref() {
        let matches: Vec<_> = snap
            .runtime
            .iter()
            .filter(|rt| rt.id.as_deref() == Some(runtime_id))
            .collect();
        if matches.len() == 1 {
            return control.id == runtime_id
                && control
                    .runtime
                    .as_ref()
                    .is_some_and(|rt| rt.key == matches[0].key);
        }
    }
    false
}

fn integration_matches_target(snap: &Snapshot, entry: &IntegrationView, target: &str) -> bool {
    snap.configured_sources
        .iter()
        .any(|source| source.target == target && integration_matches_source(snap, entry, source))
}

pub(super) fn integration_matches_source(
    snap: &Snapshot,
    entry: &IntegrationView,
    source: &plugins::ConfiguredSource,
) -> bool {
    ref_correlates(
        snap,
        source.scope,
        source.path.as_deref(),
        source.entry_index,
        &entry.configured_sources,
    )
}

fn package_targets(snap: &Snapshot) -> Vec<&str> {
    let mut out = Vec::new();
    for entry in &snap.runtime {
        if let plugins::RuntimeSource::Package { target, .. } = &entry.source
            && !out.contains(&target.as_str())
        {
            out.push(target.as_str());
        }
    }
    for control in &snap.controls {
        if let Some(rt) = &control.runtime
            && let plugins::RuntimeSource::Package { target, .. } = &rt.source
            && !out.contains(&target.as_str())
        {
            out.push(target.as_str());
        }
    }
    out
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::files::test_http::Http;
    use codenomad_client::plugins::{ActivationControl, ControlTarget, ScopeRuleState};
    use rune::Tx;
    use serde_json::json;
    use std::time::{Duration, Instant};

    const REV_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const REV_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn missions_snapshot_json(dir: &str, enabled: bool, rev: &str) -> serde_json::Value {
        let state = if enabled { "enabled" } else { "disabled" };
        json!({
            "location": { "directory": dir },
            "targets": [
                {
                    "scope": "global",
                    "path": "/home/u/.config/opencode/opencode.json",
                    "exists": true,
                    "expectedRevision": rev
                }
            ],
            "runtime": [],
            "configured": { "rules": [], "sources": [] },
            "controls": [
                {
                    "id": plugins::MISSIONS_PLUGIN_ID,
                    "builtin": false,
                    "orphan": false,
                    "managedBy": "codenomad",
                    "effective": state,
                    "global": state,
                    "project": "default"
                }
            ]
        })
    }

    fn missions_snapshot(dir: &str, enabled: bool, rev: &str) -> Snapshot {
        let state = if enabled {
            ScopeRuleState::Enabled
        } else {
            ScopeRuleState::Disabled
        };
        Snapshot {
            directory: dir.to_owned(),
            controls_available: true,
            runtime: Vec::new(),
            configured_rules: Vec::new(),
            configured_sources: Vec::new(),
            controls: vec![ActivationControl {
                id: plugins::MISSIONS_PLUGIN_ID.to_owned(),
                builtin: false,
                orphan: false,
                managed_by_codenomad: true,
                effective: state,
                global: state,
                project: ScopeRuleState::Default,
                controlling_rule: None,
                runtime: None,
            }],
            targets: vec![ControlTarget {
                scope: Scope::Global,
                path: "/home/u/.config/opencode/opencode.json".to_owned(),
                exists: true,
                expected_revision: Some(rev.to_owned()),
            }],
        }
    }

    #[test]
    fn apply_missions_activation_cancels_inflight_get_and_respects_write_unconfirmed() {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let mut backend = http.backend.clone();
            backend.session_directory = Some("/repo".into());

            let reads = platform::reads::Reads::default();
            let wake: rune::Waker = std::sync::Arc::new(|| {});
            let mut tx = Tx::default();
            let mut panel = PluginsPanel::default();
            panel.bind(&backend);
            panel.online(true);
            panel.show(true);

            // 1. Complete initial GET so snapshot holds REV_A with Missions enabled and write_unconfirmed == false.
            assert!(panel.poll(1.0, &reads, &wake, &mut tx));
            let initial_get = http.accept().await;
            assert!(
                initial_get
                    .header
                    .starts_with("GET /api/workspaces/owned/plugin-controls?directory=%2Frepo ")
            );
            initial_get
                .reply(200, missions_snapshot_json("/repo", true, REV_A))
                .await;

            let deadline = Instant::now() + Duration::from_secs(3);
            while panel.snapshot.is_none() {
                let _ = panel.poll(1.1, &reads, &wake, &mut tx);
                assert!(
                    Instant::now() < deadline,
                    "initial plugin snapshot timed out"
                );
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(!panel.write_unconfirmed);
            assert_eq!(
                panel.snapshot.as_ref().unwrap().targets[0]
                    .expected_revision
                    .as_deref(),
                Some(REV_A)
            );

            // 2. Start a concurrent GET (simulating switching back to Status while Missions PATCH is in flight).
            panel.show(false);
            panel.show(true);
            assert!(panel.poll(2.0, &reads, &wake, &mut tx));
            assert!(panel.read.is_some());
            assert!(!panel.dirty);
            let stale_get = http.accept().await;
            assert!(
                stale_get
                    .header
                    .starts_with("GET /api/workspaces/owned/plugin-controls?directory=%2Frepo ")
            );

            // 3. Missions PATCH settles before the pre-PATCH GET finishes.
            panel.apply_missions_activation(
                &backend,
                false,
                Ok(ActivationResult {
                    snapshot: missions_snapshot("/repo", false, REV_B),
                    reload_pending: false,
                }),
            );
            assert!(
                panel.read.is_none(),
                "apply_missions_activation must cancel pre-settlement in-flight read"
            );
            assert_eq!(
                panel.snapshot.as_ref().unwrap().targets[0]
                    .expected_revision
                    .as_deref(),
                Some(REV_B)
            );
            assert_eq!(
                panel.snapshot.as_ref().unwrap().controls[0].effective,
                ScopeRuleState::Disabled
            );

            // 4. Stale pre-PATCH GET now replies with REV_A / enabled -> must NOT overwrite REV_B / disabled.
            // The cancelled client socket may already be closed, so ignore write-side EOF/reset.
            let _ = stale_get
                .try_reply(200, missions_snapshot_json("/repo", true, REV_A))
                .await;
            tokio::time::sleep(Duration::from_millis(20)).await;
            let _ = panel.poll(2.1, &reads, &wake, &mut tx);
            assert_eq!(
                panel.snapshot.as_ref().unwrap().targets[0]
                    .expected_revision
                    .as_deref(),
                Some(REV_B)
            );
            assert_eq!(
                panel.snapshot.as_ref().unwrap().controls[0].effective,
                ScopeRuleState::Disabled
            );

            // 5. When write_unconfirmed is already set, apply_missions_activation must fall through to dirty=true
            //    without stranding write_unconfirmed or replacing snapshot directly.
            panel.write_unconfirmed = true;
            panel.dirty = false;
            panel.apply_missions_activation(
                &backend,
                true,
                Ok(ActivationResult {
                    snapshot: missions_snapshot("/repo", true, REV_A),
                    reload_pending: false,
                }),
            );
            assert!(panel.dirty);
            assert!(panel.write_unconfirmed);
            assert_eq!(
                panel.snapshot.as_ref().unwrap().targets[0]
                    .expected_revision
                    .as_deref(),
                Some(REV_B)
            );
        });
    }
}
