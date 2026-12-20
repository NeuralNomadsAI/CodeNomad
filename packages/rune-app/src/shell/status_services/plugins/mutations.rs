use super::{INSTALL_PENDING_S, Kind, PendingInstall, PluginsPanel, barrier};
use crate::{backend::Backend, platform, strings::t};
use codenomad_client::{
    Receiver, bounded,
    plugins::{self, ActionError, ActivationResult, RemovalTarget, Scope, Snapshot},
};
use rune::TextEdit;

const MAX_PENDING_INSTALLS: usize = 64;

pub(super) struct PendingActivation {
    id: u64,
    location_epoch: u64,
    name: String,
    scope: Scope,
    enabled: bool,
    rx: Receiver<Result<ActivationResult, ActionError>>,
}

pub(super) struct PendingAdd {
    id: u64,
    location_epoch: u64,
    directory: String,
    scope: Scope,
    rx: Receiver<Result<String, ActionError>>,
}

pub(super) struct PendingRemove {
    base: String,
    id: u64,
    location_epoch: u64,
    directory: String,
    removal: RemovalTarget,
}

pub(super) struct PendingPackage {
    base: String,
    id: u64,
    location_epoch: u64,
    target: String,
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn settled_barrier_keeps_catalog_locked_until_local_activation_is_applied() {
    use super::super::integration_tests::{catalog, poll, setup, until};
    use crate::files::test_http::Http;

    platform::block_on(async {
        let http = Http::new().await;
        let mut rt = setup(&http).await;
        let panel = &mut rt.state.status_services.plugins;
        let guard = barrier::try_begin(
            Kind::Plugins,
            &http.backend.base,
            panel.confirmed_settled_id,
            panel.observer,
            rt.state.wake.clone(),
        )
        .unwrap();
        let (tx, rx) = bounded(1);
        panel.write_active = true;
        panel.pending_activation = Some(PendingActivation {
            id: guard.id(),
            location_epoch: panel.location_epoch,
            name: "blender-plugin".into(),
            scope: Scope::Global,
            enabled: false,
            rx,
        });
        // Model the frame where the barrier has settled but poll_writes missed the reply.
        guard.finish(Ok(()));
        poll(&mut rt, 1.1);
        let panel = &rt.state.status_services.plugins;
        assert!(panel.mutations_locked());
        assert!(!panel.catalog_reading());
        let result = ActivationResult {
            snapshot: panel.snapshot.clone().unwrap(),
            reload_pending: false,
        };
        assert!(tx.try_send(Ok(result)).is_ok());
        poll(&mut rt, 1.2);
        let panel = &rt.state.status_services.plugins;
        assert!(!panel.mutations_locked());
        assert!(panel.catalog_reading());
        let request = http.accept().await;
        assert!(request.header.contains("/integrations?"));
        request.reply(200, catalog()).await;
        until(&mut rt, 1.3, |s| {
            s.status_services.plugins.integrations_writable()
        });
    });
}

impl PluginsPanel {
    pub(in crate::shell::status_services) fn is_install_pending(
        &self,
        directory: &str,
        spec: &str,
    ) -> bool {
        self.pending_installs.iter().any(|item| {
            plugins::location_matches(&item.directory, directory)
                && item.spec == spec
                && self.clock - item.started_at <= INSTALL_PENDING_S
        })
    }

    pub(in crate::shell::status_services) fn pending_specs_for<'a>(
        &'a self,
        snap: &'a Snapshot,
    ) -> Vec<&'a str> {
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

    pub(in crate::shell::status_services) fn toggle_activation(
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

    pub(in crate::shell::status_services) fn submit_add(&mut self, wake: &rune::Waker) {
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

    pub(in crate::shell::status_services) fn confirm_and_remove(&mut self, wake: &rune::Waker) {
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

    pub(in crate::shell::status_services) fn run_package(
        &mut self,
        target: String,
        update: bool,
        wake: &rune::Waker,
    ) {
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

    pub(super) fn poll_writes(&mut self, wake: &rune::Waker) -> bool {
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

    pub(super) fn record_pending_install(&mut self, directory: String, scope: Scope, spec: String) {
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

    pub(super) fn prune_loaded_installs(&mut self, snap: &Snapshot) {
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
