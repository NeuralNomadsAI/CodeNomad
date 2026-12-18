use super::super::SendAuthority;
#[cfg(test)]
use super::super::shared::PostAttestGate;
use super::{
    Phase, QueuedTarget, State, confirmed_depth_value, snapshot_display_value, valid_depth_choice,
};
use crate::{backend::Backend, platform, settings::ServerOwner};
#[cfg(test)]
use codenomad_client::Receiver;
use codenomad_client::{
    bounded, same_server_path,
    settings::missions::{SubagentDepthError, read_subagent_depth, set_subagent_depth_checked},
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

impl State {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_save(
        &mut self,
        backend: &Backend,
        workspace: &str,
        session: Option<&str>,
        directory: &str,
        depth: Option<u64>,
        expectation: &str,
        authority: u64,
        revision: u64,
        prefs_authority: &Arc<AtomicU64>,
        location_token: &Arc<AtomicU64>,
        #[cfg(test)] pre_put_gate: &mut Option<Receiver<()>>,
        #[cfg(test)] post_attest_gate: &mut Option<PostAttestGate>,
        wake: &rune::Waker,
    ) {
        let expected_location = self
            .read_location_revision
            .map(|rev| (workspace.to_owned(), session.map(str::to_owned), rev));
        let send_authority = SendAuthority::capture(
            prefs_authority.clone(),
            None,
            Some(location_token),
            expected_location,
            backend,
            #[cfg(test)]
            pre_put_gate.take(),
            #[cfg(test)]
            post_attest_gate.take(),
        );
        self.save_target = Some(QueuedTarget {
            backend: backend.clone(),
            workspace: workspace.to_owned(),
            session: session.map(str::to_owned),
            directory: directory.to_owned(),
            authority,
            revision,
            location_revision: self.read_location_revision,
            expected_location_token: location_token.load(Ordering::SeqCst),
            expected_prefs_authority: prefs_authority.load(Ordering::SeqCst),
        });
        let (out, inbox) = bounded(1);
        let backend = backend.clone();
        let workspace = workspace.to_owned();
        let directory = directory.to_owned();
        let expectation = expectation.to_owned();
        let wake = wake.clone();
        self.phase = Phase::Saving;
        self.error = false;
        self.saved = false;
        self.save_flight = Some(inbox);
        #[cfg(mobile)]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            #[cfg(mobile)]
            let marker_ok =
                crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                    .await
                    .is_ok();
            #[cfg(not(mobile))]
            let marker_ok = true;
            let result = if !marker_ok || !send_authority.authorize_send(&backend).await {
                Err(SubagentDepthError::Failed)
            } else {
                #[cfg(test)]
                send_authority.wait_post_attest().await;
                set_subagent_depth_checked(
                    &backend,
                    &workspace,
                    &directory,
                    depth,
                    &expectation,
                    || send_authority.still_ok(&backend),
                )
                .await
            };
            if out.send(result).await.is_ok() {
                wake();
            }
        });
    }

    pub(in crate::settings::missions) fn poll_save_only(
        &mut self,
        transport_lost: bool,
    ) -> (bool, bool) {
        let mut changed = false;
        let mut settled = false;
        if transport_lost && (self.phase == Phase::Saving || self.save_flight.is_some()) {
            self.enter_uncertain();
            self.save_flight = None;
            self.pending_save = false;
            self.queued = None;
            self.save_target = None;
            self.background_read = false;
            return (true, true);
        }
        if let Some(result) = self
            .save_flight
            .as_ref()
            .and_then(|inbox| inbox.try_recv().ok())
        {
            self.save_flight = None;
            self.pending_save = false;
            match result {
                Ok(()) => {
                    if let Some(project) = self
                        .snapshot
                        .as_mut()
                        .and_then(|snapshot| snapshot.project.as_mut())
                    {
                        project.depth = self.draft.parse::<u64>().ok();
                        project.empty_experimental = false;
                    }
                    self.dirty = false;
                    self.error = false;
                    self.saved = self.queued.is_none();
                    self.phase = Phase::Ready;
                    self.seen_revision = None;
                    if self.queued.is_none() {
                        self.save_target = None;
                    }
                }
                Err(SubagentDepthError::Unsupported) => {
                    self.draft = confirmed_depth_value(self.snapshot.as_ref());
                    self.dirty = false;
                    self.queued = None;
                    self.save_target = None;
                    self.phase = Phase::Unsupported;
                }
                Err(SubagentDepthError::Conflict | SubagentDepthError::Failed) => {
                    self.enter_uncertain();
                    self.queued = None;
                    self.save_target = None;
                }
            }
            changed = true;
            settled = true;
        }
        (changed, settled)
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::settings::missions) fn poll_background_writes(
        &mut self,
        transport_lost: bool,
        launch_pending: bool,
        prefs_authority: &Arc<AtomicU64>,
        location_token: &Arc<AtomicU64>,
        #[cfg(test)] pre_put_gate: &mut Option<Receiver<()>>,
        #[cfg(test)] post_attest_gate: &mut Option<PostAttestGate>,
        wake: &rune::Waker,
    ) -> (bool, bool) {
        let (mut changed, mut settled) = self.poll_save_only(transport_lost);
        if transport_lost {
            if self.background_read || (launch_pending && self.pending_save) {
                self.enter_uncertain();
                self.background_read = false;
                self.pending_save = false;
                self.dirty = false;
                self.read_flight = None;
                self.read_started_revision = None;
                self.read_started_location_revision = None;
                self.queued = None;
                self.save_target = None;
                changed = true;
                settled = true;
            }
            return (changed, settled);
        }
        if self.background_read
            && let Some(result) = self
                .read_flight
                .as_ref()
                .and_then(|(_, inbox)| inbox.try_recv().ok())
        {
            self.read_flight = None;
            self.read_target = None;
            self.background_read = false;
            let started_rev = self.read_started_revision.take();
            let started_loc_rev = self.read_started_location_revision.take();
            let Some(target) = self.save_target.clone() else {
                self.enter_uncertain();
                self.queued = None;
                return (true, true);
            };
            let (current_loc_rev, upstream_healthy) = target
                .backend
                .client
                .location_state(&target.workspace, target.session.as_deref());
            match result {
                Ok(snapshot)
                    if same_server_path(&snapshot.directory, &target.directory)
                        && started_loc_rev == Some(current_loc_rev)
                        && target.location_revision == Some(current_loc_rev)
                        && upstream_healthy
                        && location_token.load(Ordering::SeqCst)
                            == target.expected_location_token
                        && prefs_authority.load(Ordering::SeqCst)
                            == target.expected_prefs_authority
                        && ServerOwner::backend_verified(&target.backend) =>
                {
                    let fresh = confirmed_depth_value(Some(&snapshot));
                    let display = snapshot_display_value(Some(&snapshot));
                    let queued = self.queued.take().filter(|queued| {
                        queued.authority == target.authority
                            && same_server_path(&queued.directory, &snapshot.directory)
                            && queued.base == display
                            && valid_depth_choice(&snapshot, &queued.value)
                    });
                    self.opener_directory = Some(target.directory.clone());
                    self.resolved_authority = Some(target.authority);
                    self.read_location_revision = Some(current_loc_rev);
                    self.ready_target = Some(target.clone());
                    let next_save = queued.and_then(|q| {
                        if q.value == display {
                            return None;
                        }
                        let (Some(capability), Some(project)) =
                            (&snapshot.capability, &snapshot.project)
                        else {
                            return None;
                        };
                        let parsed = if q.value.is_empty() {
                            Some(None)
                        } else {
                            q.value
                                .parse::<u64>()
                                .ok()
                                .filter(|&d| {
                                    d >= capability.minimum
                                        && capability.maximum.is_none_or(|max| d <= max)
                                })
                                .map(Some)
                        }?;
                        Some((
                            q.value,
                            parsed,
                            snapshot.directory.clone(),
                            project.expectation.clone(),
                        ))
                    });
                    self.snapshot = Some(snapshot);
                    self.draft = fresh;
                    self.dirty = false;
                    self.error = false;
                    if let Some((draft, parsed, directory, expectation)) = next_save {
                        self.draft = draft;
                        self.dirty = true;
                        self.saved = false;
                        self.spawn_save(
                            &target.backend,
                            &target.workspace,
                            target.session.as_deref(),
                            &directory,
                            parsed,
                            &expectation,
                            target.authority,
                            target.revision,
                            prefs_authority,
                            location_token,
                            #[cfg(test)]
                            pre_put_gate,
                            #[cfg(test)]
                            post_attest_gate,
                            wake,
                        );
                    } else {
                        self.save_target = None;
                        self.phase = Phase::Ready;
                        if let Some(rev) = started_rev {
                            self.seen_revision = Some(rev);
                        }
                    }
                }
                _ => {
                    self.enter_uncertain();
                    self.queued = None;
                    self.save_target = None;
                }
            }
            changed = true;
            settled = true;
        }
        if launch_pending
            && self.pending_save
            && self.save_flight.is_none()
            && self.read_flight.is_none()
            && let Some(target) = self.save_target.clone()
        {
            self.pending_save = false;
            let (current_loc_rev, upstream_healthy) = target
                .backend
                .client
                .location_state(&target.workspace, target.session.as_deref());
            if self.resolved_authority != Some(target.authority)
                || self.read_location_revision != Some(current_loc_rev)
                || target.location_revision != Some(current_loc_rev)
                || !upstream_healthy
                || location_token.load(Ordering::SeqCst) != target.expected_location_token
                || prefs_authority.load(Ordering::SeqCst) != target.expected_prefs_authority
                || self
                    .opener_directory
                    .as_deref()
                    .is_none_or(|od| !same_server_path(od, &target.directory))
                || !ServerOwner::backend_verified(&target.backend)
            {
                self.enter_uncertain();
                self.dirty = false;
                self.queued = None;
                self.save_target = None;
                changed = true;
                settled = true;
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
                        &target.backend,
                        &target.workspace,
                        target.session.as_deref(),
                        &snap_dir,
                        depth,
                        &expectation,
                        target.authority,
                        target.revision,
                        prefs_authority,
                        location_token,
                        #[cfg(test)]
                        pre_put_gate,
                        #[cfg(test)]
                        post_attest_gate,
                        wake,
                    );
                    changed = true;
                } else {
                    self.enter_uncertain();
                    self.dirty = false;
                    self.queued = None;
                    self.save_target = None;
                    changed = true;
                    settled = true;
                }
            } else {
                self.enter_uncertain();
                self.dirty = false;
                self.queued = None;
                self.save_target = None;
                changed = true;
                settled = true;
            }
        }
        if self.save_flight.is_none()
            && self.read_flight.is_none()
            && self.phase == Phase::Ready
            && self.queued.is_some()
            && let Some(target) = self.save_target.clone()
        {
            let (loc_rev, upstream_healthy) = target
                .backend
                .client
                .location_state(&target.workspace, target.session.as_deref());
            if !ServerOwner::backend_verified(&target.backend)
                || target.location_revision != Some(loc_rev)
                || !upstream_healthy
                || location_token.load(Ordering::SeqCst) != target.expected_location_token
                || prefs_authority.load(Ordering::SeqCst) != target.expected_prefs_authority
            {
                self.enter_uncertain();
                self.queued = None;
                self.save_target = None;
                changed = true;
                settled = true;
            } else {
                let (cancel, cancelled) = bounded(1);
                let (out, inbox) = bounded(1);
                let backend = target.backend.clone();
                let workspace = target.workspace.clone();
                let pinned = target.directory.clone();
                let wake = wake.clone();
                self.background_read = true;
                self.read_started_revision = Some(target.revision);
                self.read_started_location_revision = Some(loc_rev);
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
        }
        if self.save_flight.is_none()
            && !self.background_read
            && self.queued.is_none()
            && !self.pending_save
        {
            self.save_target = None;
        }
        (changed, settled)
    }
}
