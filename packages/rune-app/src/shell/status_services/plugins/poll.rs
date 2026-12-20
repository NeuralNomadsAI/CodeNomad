use super::{
    CONSENT_DELAY_S, CONSENT_EXPIRY_S, INSTALL_PENDING_S, Kind, PluginsPanel,
    REVISION_RETRY_DELAYS_S, barrier,
};
use crate::platform;
use codenomad_client::{
    Receiver, Sender,
    backend::HistoryFence,
    bounded,
    plugins::{self, Snapshot},
    settings::integrations,
};
use rune::TextEdit;
use std::collections::HashMap;

pub(super) enum ReadOutcome {
    Snapshot(Box<Snapshot>, u64, HashMap<String, u64>),
    Unsupported,
    Failed,
}

pub(super) type ReadFlight = (
    Sender<()>,
    Receiver<ReadOutcome>,
    u64,
    HashMap<String, u64>,
    HistoryFence,
);

impl PluginsPanel {
    pub(in crate::shell::status_services) fn poll(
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
            // A worker can finish between poll_writes and observe. Keep reads and
            // edits blocked until this panel has applied its own result.
            if obs.active
                || self.pending_activation.is_some()
                || self.pending_add.is_some()
                || self.pending_remove.is_some()
            {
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
                    if !self.write_unconfirmed {
                        self.write_unconfirmed = true;
                        self.revoke_consent();
                        changed = true;
                    }
                    if !self.dirty && !in_flight_covers && !already_failed {
                        self.dirty = true;
                        changed = true;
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
