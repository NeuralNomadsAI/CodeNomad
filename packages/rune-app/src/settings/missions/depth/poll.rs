#[cfg(test)]
use super::super::shared::PostAttestGate;
use super::{
    Phase, QueuedTarget, State, confirmed_depth_value, snapshot_display_value, valid_depth_choice,
};
use crate::{
    platform,
    settings::{ServerOwner, providers::Target},
};
#[cfg(test)]
use codenomad_client::Receiver;
use codenomad_client::{
    bounded, same_server_path,
    settings::missions::{SubagentDepthError, read_subagent_depth},
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

impl State {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::settings::missions) fn poll(
        &mut self,
        target: Option<&Target>,
        pinned_directory: Option<&str>,
        location_failed: bool,
        open_epoch: u64,
        transport_lost: bool,
        active: bool,
        prefs_authority: &Arc<AtomicU64>,
        location_token: &Arc<AtomicU64>,
        #[cfg(test)] pre_put_gate: &mut Option<Receiver<()>>,
        #[cfg(test)] post_attest_gate: &mut Option<PostAttestGate>,
        wake: &rune::Waker,
    ) -> bool {
        let mut changed = false;
        let Some(target) = target else {
            let (save_changed, _) = self.poll_save_only(transport_lost);
            changed |= save_changed;
            // Preserve scope, snapshot, and Uncertain state when the panel closes with no target.
            if self.read_flight.is_some() || self.seen_revision.is_some() {
                self.suspend();
                changed = true;
            }
            return changed;
        };

        let (backend, workspace, authority, _) = target.stats_source();
        let (_, session) = target.location();
        let scope = (workspace.to_owned(), open_epoch);
        let Some(directory) = pinned_directory else {
            if self.scope.as_ref().is_some_and(|(w, _)| w == workspace)
                && self.authority != authority
            {
                self.authority = authority;
                changed |= self.invalidate_location();
            }
            let (save_changed, _) = self.poll_save_only(transport_lost || !target.online());
            changed |= save_changed;
            if location_failed && self.phase != Phase::Uncertain {
                if self.snapshot.take().is_some() {
                    self.opener_directory = None;
                    self.resolved_authority = None;
                    self.draft.clear();
                    changed = true;
                }
                if !self.error {
                    self.error = true;
                    changed = true;
                }
            }
            return changed;
        };

        // Check scope and authority BEFORE consuming any in-flight PUT receipt.
        if self.scope.as_ref() != Some(&scope) {
            let same_checkout = self.scope.as_ref().is_some_and(|(w, _)| w == workspace)
                && self.snapshot.as_ref().is_some_and(|s| {
                    same_server_path(directory, &s.directory)
                        || self
                            .opener_directory
                            .as_deref()
                            .is_some_and(|od| same_server_path(directory, od))
                });
            let keep_same_checkout = same_checkout
                && (self.phase == Phase::Uncertain
                    || self.save_flight.is_some()
                    || self.queued.is_some());
            if keep_same_checkout {
                self.scope = Some(scope);
                self.authority = authority;
                self.resolved_authority = None;
                self.read_location_revision = None;
                self.ready_target = None;
                self.suspend();
            } else {
                self.reset_scope();
                self.scope = Some(scope);
                self.authority = authority;
            }
            changed = true;
        } else if self.authority != authority {
            self.authority = authority;
            changed |= self.invalidate_location();
        }
        if self
            .opener_directory
            .as_deref()
            .is_some_and(|od| !same_server_path(od, directory))
        {
            if self.phase == Phase::Uncertain {
                self.enter_uncertain();
            }
            self.suspend();
            self.queued = None;
            self.pending_save = false;
            self.dirty = false;
            self.saved = false;
            self.error = false;
            self.resolved_authority = None;
            self.read_location_revision = None;
            self.ready_target = None;
            self.opener_directory = None;
            self.recovering_uncertain = None;
            self.snapshot = None;
            self.draft.clear();
            self.phase = Phase::Idle;
            changed = true;
        }
        let recovering_here = self
            .recovering_uncertain
            .as_ref()
            .is_some_and(|(w, d)| w == workspace && same_server_path(d, directory));
        if !recovering_here
            && self.phase != Phase::Uncertain
            && self.save_flight.is_none()
            && self.read_flight.is_none()
            && self.is_uncertain_location(workspace, directory)
        {
            self.phase = Phase::Uncertain;
            self.opener_directory = Some(directory.to_owned());
            changed = true;
        }

        if transport_lost || !target.online() {
            if self.phase == Phase::Saving || self.save_flight.is_some() {
                self.enter_uncertain();
                self.save_flight = None;
                self.pending_save = false;
                self.queued = None;
                changed = true;
            }
            if self.read_flight.is_some() || self.seen_revision.is_some() {
                self.suspend();
                changed = true;
            }
            return changed;
        }

        let (save_changed, _) = self.poll_save_only(false);
        changed |= save_changed;

        let revision = target.revision().wrapping_add(self.manual_epoch);
        let current_location_revision = backend.client.location_revision(workspace, session);
        if !self.background_read
            && let Some(result) = self
                .read_flight
                .as_ref()
                .and_then(|(_, inbox)| inbox.try_recv().ok())
        {
            self.read_flight = None;
            let finished_target = self.read_target.take();
            let started = self.read_started_revision.take();
            let started_loc_rev = self.read_started_location_revision.take();
            if started != Some(revision) || started_loc_rev != Some(current_location_revision) {
                self.phase = if self.snapshot.is_some() {
                    Phase::Ready
                } else {
                    Phase::Idle
                };
                self.seen_revision = None;
            } else {
                match result {
                    Ok(snapshot) if same_server_path(&snapshot.directory, directory) => {
                        let fresh = confirmed_depth_value(Some(&snapshot));
                        let display = snapshot_display_value(Some(&snapshot));
                        self.saved &= display == self.saved_value();
                        let queued = self.queued.take().filter(|queued| {
                            queued.authority == self.authority
                                && same_server_path(&queued.directory, &snapshot.directory)
                                && queued.base == display
                                && valid_depth_choice(&snapshot, &queued.value)
                        });
                        self.clear_uncertain_location(workspace, &snapshot.directory);
                        self.clear_uncertain_location(workspace, directory);
                        self.recovering_uncertain = None;
                        self.opener_directory = Some(directory.to_owned());
                        self.resolved_authority = Some(authority);
                        self.read_location_revision = Some(current_location_revision);
                        self.ready_target = finished_target;
                        self.snapshot = Some(snapshot);
                        self.draft = fresh;
                        self.dirty = false;
                        self.error = false;
                        self.phase = Phase::Ready;
                        if let Some(queued) = queued
                            && queued.value != self.saved_value()
                        {
                            self.draft = queued.value;
                            self.dirty = true;
                            self.saved = false;
                            self.save_target = self.ready_target.clone();
                            self.pending_save = true;
                        }
                    }
                    Ok(_) => {
                        self.recovering_uncertain = None;
                        self.queued = None;
                        self.error = true;
                        self.phase = if self.is_uncertain_location(workspace, directory) {
                            Phase::Uncertain
                        } else {
                            Phase::Ready
                        };
                    }
                    Err(SubagentDepthError::Unsupported) => {
                        self.clear_uncertain_location(workspace, directory);
                        self.recovering_uncertain = None;
                        self.queued = None;
                        self.error = false;
                        self.phase = Phase::Unsupported;
                    }
                    Err(SubagentDepthError::Conflict | SubagentDepthError::Failed) => {
                        self.recovering_uncertain = None;
                        self.queued = None;
                        self.error = true;
                        self.phase = if self.is_uncertain_location(workspace, directory) {
                            Phase::Uncertain
                        } else {
                            Phase::Ready
                        };
                    }
                }
            }
            changed = true;
        }

        if self.pending_save && self.save_flight.is_none() && self.read_flight.is_none() {
            self.pending_save = false;
            if self.resolved_authority != Some(authority)
                || self.read_location_revision != Some(current_location_revision)
                || self
                    .opener_directory
                    .as_deref()
                    .is_none_or(|od| !same_server_path(od, directory))
                || !ServerOwner::backend_verified(backend)
            {
                let stale_location = self.read_location_revision != Some(current_location_revision);
                self.dirty = false;
                self.queued = None;
                self.draft = confirmed_depth_value(self.snapshot.as_ref());
                if stale_location {
                    let _ = self.invalidate_location();
                }
                changed = true;
            } else if let Some(snapshot) = &self.snapshot
                && let (Some(capability), Some(project)) = (&snapshot.capability, &snapshot.project)
            {
                let parsed = if self.draft.is_empty() {
                    Some(None)
                } else {
                    self.draft
                        .parse::<u64>()
                        .ok()
                        .filter(|&d| {
                            d >= capability.minimum && capability.maximum.is_none_or(|max| d <= max)
                        })
                        .map(Some)
                };
                if let Some(depth) = parsed {
                    let snap_dir = snapshot.directory.clone();
                    let expectation = project.expectation.clone();
                    self.spawn_save(
                        backend,
                        workspace,
                        session,
                        &snap_dir,
                        depth,
                        &expectation,
                        authority,
                        revision,
                        prefs_authority,
                        location_token,
                        #[cfg(test)]
                        pre_put_gate,
                        #[cfg(test)]
                        post_attest_gate,
                        wake,
                    );
                    changed = true;
                }
            }
        }

        if !active {
            if self.read_flight.is_some() {
                self.suspend();
                changed = true;
            }
            return changed;
        }

        if self.read_flight.is_none()
            && self.save_flight.is_none()
            && self.seen_revision != Some(revision)
            && !self.dirty
            && !matches!(self.phase, Phase::Uncertain | Phase::Unsupported)
        {
            let (cancel, cancelled) = bounded(1);
            let (out, inbox) = bounded(1);
            let backend = backend.clone();
            let workspace = workspace.to_owned();
            let pinned = directory.to_owned();
            let wake = wake.clone();
            self.seen_revision = Some(revision);
            self.read_started_revision = Some(revision);
            self.read_started_location_revision = Some(current_location_revision);
            self.read_target = Some(QueuedTarget {
                backend: backend.clone(),
                workspace: workspace.clone(),
                session: session.map(str::to_owned),
                directory: pinned.clone(),
                authority,
                revision,
                location_revision: Some(current_location_revision),
                expected_location_token: location_token.load(Ordering::SeqCst),
                expected_prefs_authority: prefs_authority.load(Ordering::SeqCst),
            });
            self.phase = Phase::Reading;
            self.error = false;
            self.read_flight = Some((cancel, inbox));
            platform::spawn(async move {
                let task = read_subagent_depth(&backend, &workspace, &pinned);
                if let Some(result) = platform::reads::cancellable(&cancelled, task).await
                    && out.send(result).await.is_ok()
                {
                    wake();
                }
            });
            changed = true;
        }
        changed
    }
}
