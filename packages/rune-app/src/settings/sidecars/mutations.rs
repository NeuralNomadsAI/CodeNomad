use super::{
    ActiveMutationGuard, ExpectedSideCarOp, MutationFlight, MutationOutcome, ReconcileState,
    SideCarsSection, UncertainSideCarWrite,
};
use crate::{
    backend::Backend,
    platform,
    settings::{ServerOwner, preferences::Preferences},
    strings::t,
};
use codenomad_client::{
    Sender, bounded,
    sidecars::{self, SideCarInput},
    transport::WorkspaceEvent,
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

struct VerifiedMutationTask {
    backend: Backend,
    expected_owner: ServerOwner,
    prefs_auth: Arc<AtomicU64>,
    prefs_gen: u64,
    prepared_gen: u64,
    prepared_stream_epoch: u64,
    expected_server: Option<String>,
    op: ExpectedSideCarOp,
    is_form: bool,
    out: Sender<MutationOutcome>,
    wake: Option<rune::Waker>,
    connect_error: String,
}

fn spawn_verified_mutation(task: VerifiedMutationTask) {
    let VerifiedMutationTask {
        backend,
        expected_owner,
        prefs_auth,
        prefs_gen,
        prepared_gen,
        prepared_stream_epoch,
        expected_server,
        op,
        is_form,
        out,
        wake,
        connect_error,
    } = task;
    #[cfg(mobile)]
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
        #[cfg(mobile)]
        let marker_ok = if still_authorized() {
            crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                .await
                .is_ok()
        } else {
            false
        };
        #[cfg(not(mobile))]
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
                is_form,
                message: connect_error,
                #[cfg(target_arch = "wasm32")]
                unauthorized: false,
            }
        } else {
            match op {
                ExpectedSideCarOp::Saved { id, input } => {
                    let result = match id {
                        Some(id) => sidecars::update(&backend, &id, &input).await,
                        None => sidecars::create(&backend, &input).await,
                    };
                    match result {
                        Ok(sidecar) => MutationOutcome::Saved(sidecar),
                        Err(err) => {
                            #[cfg(target_arch = "wasm32")]
                            let unauthorized =
                                matches!(err, sidecars::MutationError::Refused { status: 401, .. });
                            if err.is_definitive_refusal() {
                                MutationOutcome::Refused {
                                    is_form,
                                    message: err.to_string(),
                                    #[cfg(target_arch = "wasm32")]
                                    unauthorized,
                                }
                            } else {
                                MutationOutcome::Uncertain {
                                    is_form,
                                    message: err.to_string(),
                                    #[cfg(target_arch = "wasm32")]
                                    unauthorized,
                                }
                            }
                        }
                    }
                }
                ExpectedSideCarOp::Deleted { id, .. } => {
                    match sidecars::delete(&backend, &id).await {
                        Ok(()) => MutationOutcome::Deleted(id),
                        Err(err) => {
                            #[cfg(target_arch = "wasm32")]
                            let unauthorized =
                                matches!(err, sidecars::MutationError::Refused { status: 401, .. });
                            if err.is_definitive_refusal() {
                                MutationOutcome::Refused {
                                    is_form,
                                    message: err.to_string(),
                                    #[cfg(target_arch = "wasm32")]
                                    unauthorized,
                                }
                            } else {
                                MutationOutcome::Uncertain {
                                    is_form,
                                    message: err.to_string(),
                                    #[cfg(target_arch = "wasm32")]
                                    unauthorized,
                                }
                            }
                        }
                    }
                }
            }
        };
        let _ = out.send(outcome).await;
        if let Some(wake) = wake {
            wake();
        }
    });
}

impl MutationFlight {
    fn into_uncertain(self, section: &SideCarsSection) -> UncertainSideCarWrite {
        UncertainSideCarWrite {
            section: std::rc::Rc::downgrade(&section.instance),
            owner: self.owner,
            binding_epoch: self.binding_epoch,
            is_form: self.is_form,
            draft_rev: self.draft_rev,
            expected_op: self.expected_op,
            reconcile: ReconcileState::PendingStart,
            #[cfg(any(mobile, test))]
            close_warning_acknowledged: false,
        }
    }
}

impl Preferences {
    // A readback may finish in either window, including after Preferences has closed.
    fn sidecar_read_wake(&self) -> Option<rune::Waker> {
        match (self.main_wake.clone(), self.window_wake.clone()) {
            (Some(main), Some(window)) => Some(Arc::new(move || {
                main();
                window();
            })),
            (main, window) => main.or(window),
        }
    }

    fn publish_sidecar_change(&mut self, backend: Backend, event: WorkspaceEvent) {
        self.sidecar_preview_events.push((backend, event));
        if let Some(wake) = &self.main_wake {
            wake();
        }
    }

    pub(in crate::settings) fn poll_detached_sidecar_write(&mut self) -> bool {
        if self
            .managed_sidecars()
            .uncertain
            .as_ref()
            .is_none_or(|write| write.section.strong_count() != 0)
        {
            return false;
        }
        let remote_changed = self.sidecar_destination.is_some() && {
            let backend = self.managed_backend().cloned();
            self.managed_sidecars_mut().poll(backend.as_ref())
        };
        remote_changed | reconcile_uncertain(self, None)
    }
}

fn reconcile_uncertain(
    prefs: &mut Preferences,
    section: Option<(&mut SideCarsSection, bool)>,
) -> bool {
    let Some(mut uncertain) = prefs.managed_sidecars_mut().uncertain.take() else {
        return false;
    };
    // A replacement Preferences window can have the same draft revision.
    let section = section.filter(|(s, _)| {
        uncertain
            .section
            .ptr_eq(&std::rc::Rc::downgrade(&s.instance))
    });
    if section.is_none() && uncertain.section.strong_count() != 0 {
        prefs.managed_sidecars_mut().uncertain = Some(uncertain);
        return false;
    }
    if !SideCarsSection::same_server_session(prefs, &uncertain.owner, uncertain.binding_epoch) {
        return true;
    }
    if !SideCarsSection::matches_owner(prefs, &uncertain.owner, uncertain.binding_epoch) {
        prefs.managed_sidecars_mut().uncertain = Some(uncertain);
        return false;
    }
    let Some(backend) = prefs.managed_backend().cloned() else {
        prefs.managed_sidecars_mut().uncertain = Some(uncertain);
        return false;
    };
    let mut changed = false;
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
    let cache = prefs.managed_sidecars();
    let ok = cache.ok_load_seq_for(&backend);
    let read = match uncertain.reconcile {
        ReconcileState::Waiting { seq, .. } => ok.filter(|ok| *ok >= seq),
        ReconcileState::Failed { after_seq, .. } => ok.filter(|ok| *ok > after_seq),
        ReconcileState::PendingStart => None,
    };
    if let Some(seq) = read {
        let event = SideCarsSection::confirmed_event(cache.items(), &uncertain.expected_op);
        if let Some((section, active)) = section {
            if let Some(event) = &event {
                section.on_confirmed(event, uncertain.draft_rev);
            } else {
                section.record_mutation_error(
                    uncertain.is_form,
                    t("rune.connect_error").to_owned(),
                    active,
                );
            }
        }
        if let Some(event) = event {
            prefs.publish_sidecar_change(backend, event);
            return true;
        }
        // A later read can still race a delayed commit. Keep the write barrier.
        uncertain.reconcile = ReconcileState::Failed {
            after_seq: seq,
            drop_generation: cur_gen,
            stream_drop_epoch: cur_stream,
        };
        changed = true;
    } else if let ReconcileState::Waiting { seq, .. } = uncertain.reconcile
        && let Some(failed) = cache.failed_load_seq_for(&backend).filter(|n| *n >= seq)
    {
        uncertain.reconcile = ReconcileState::Failed {
            after_seq: failed,
            drop_generation: cur_gen,
            stream_drop_epoch: cur_stream,
        };
        changed = true;
    } else if !matches!(uncertain.reconcile, ReconcileState::Failed { .. })
        && cache.flight.is_none()
    {
        let wake = prefs.sidecar_read_wake();
        if let Some(seq) = prefs
            .managed_sidecars_mut()
            .request_fresh_load(Some(&backend), wake.as_ref())
        {
            uncertain.reconcile = ReconcileState::Waiting {
                seq,
                drop_generation: cur_gen,
                stream_drop_epoch: cur_stream,
            };
            changed = true;
        }
    }
    prefs.managed_sidecars_mut().uncertain = Some(uncertain);
    changed
}

impl SideCarsSection {
    fn on_confirmed(&mut self, event: &WorkspaceEvent, draft_rev: Option<u64>) {
        match event {
            WorkspaceEvent::SidecarUpdated(_) if draft_rev == Some(self.form_draft_rev) => {
                self.reset_form()
            }
            WorkspaceEvent::SidecarRemoved { id } => self.on_deleted_confirmed(id, draft_rev),
            _ => {}
        }
    }

    pub(in crate::settings) fn poll(&mut self, prefs: &mut Preferences, active: bool) -> bool {
        let mut changed = false;
        self.sync_form_draft_rev();
        if let Some((owner, epoch)) = &mut self.form_binding {
            if !Self::same_server_session(prefs, owner, *epoch) {
                self.reset_form();
                changed = true;
            } else if let Some(backend) = prefs.managed_backend()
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
            let backend = prefs.managed_backend().cloned();
            changed |=
                prefs
                    .managed_sidecars_mut()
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
            // A refusal (including cancellation before dispatch) never needs readback.
            if let Ok(MutationOutcome::Refused {
                is_form, message, ..
            }) = received
            {
                self.record_mutation_error(is_form, message, active);
                return true;
            }
            let same_target = flight.remote == prefs.sidecar_destination.is_some();
            let backend = prefs
                .managed_backend()
                .filter(|backend| {
                    same_target
                        && Self::matches_owner(prefs, &flight.owner, flight.binding_epoch)
                        && prefs.authority_handle().load(Ordering::SeqCst) == flight.prefs_gen
                        && backend.client.drop_generation() == flight.drop_generation
                        && backend.client.stream_drop_epoch() == flight.stream_drop_epoch
                })
                .cloned();
            let confirmed = match (backend, &received) {
                (Some(backend), Ok(MutationOutcome::Saved(item))) => {
                    prefs.managed_sidecars_mut().upsert(item.clone());
                    Some((backend, WorkspaceEvent::SidecarUpdated(item.clone())))
                }
                (Some(backend), Ok(MutationOutcome::Deleted(id))) => {
                    prefs.managed_sidecars_mut().remove(id);
                    Some((backend, WorkspaceEvent::SidecarRemoved { id: id.clone() }))
                }
                _ => None,
            };
            if let Some((backend, event)) = confirmed {
                if prefs.managed_sidecars().loading() {
                    let wake = prefs.sidecar_read_wake();
                    prefs
                        .managed_sidecars_mut()
                        .ensure_loaded(Some(&backend), wake.as_ref(), true);
                }
                self.on_confirmed(&event, flight.draft_rev);
                prefs.publish_sidecar_change(backend, event);
            } else {
                let (is_form, message) = match received {
                    Ok(MutationOutcome::Uncertain {
                        is_form, message, ..
                    }) => (is_form, message),
                    _ => (flight.is_form, t("rune.connect_error").to_owned()),
                };
                self.record_mutation_error(is_form, message, active);
                if same_target
                    && Self::same_server_session(prefs, &flight.owner, flight.binding_epoch)
                {
                    prefs.managed_sidecars_mut().uncertain = Some(flight.into_uncertain(self));
                } else if flight.remote && flight.binding_epoch == prefs.binding_epoch() {
                    // Host authentication can detach a remote cache before its request settles.
                    prefs
                        .parked_sidecar_writes
                        .push(flight.into_uncertain(self));
                }
            }
            changed = true;
        }
        changed | reconcile_uncertain(prefs, Some((self, active)))
    }

    pub(super) fn submit(&mut self, prefs: &Preferences, expected: Option<(ServerOwner, u64)>) {
        if self.submitting || self.flight.is_some() || prefs.managed_sidecars().mutation_blocked() {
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
        let Some(backend) = prefs.managed_backend().cloned() else {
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
        prefs.managed_sidecars().settings_mutation_active.set(true);
        let (out, rx) = bounded(1);
        self.flight = Some(MutationFlight {
            owner: draft_owner.clone(),
            remote: prefs.sidecar_destination.is_some(),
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
            _guard: Some(ActiveMutationGuard(
                prefs.managed_sidecars().settings_mutation_active.clone(),
            )),
        });
        let wake = prefs
            .window_wake
            .clone()
            .or_else(|| prefs.main_wake.clone());
        spawn_verified_mutation(VerifiedMutationTask {
            backend,
            expected_owner: draft_owner,
            prefs_auth,
            prefs_gen,
            prepared_gen,
            prepared_stream_epoch,
            expected_server,
            op: ExpectedSideCarOp::Saved { id: edit_id, input },
            is_form: true,
            out,
            wake,
            connect_error: t("rune.connect_error").to_owned(),
        });
    }

    pub(super) fn delete(&mut self, prefs: &Preferences, id: String, expected: (ServerOwner, u64)) {
        if self.flight.is_some() || prefs.managed_sidecars().mutation_blocked() {
            return;
        }
        if !Self::matches_owner(prefs, &expected.0, expected.1) {
            return;
        }
        let Some(backend) = prefs.managed_backend().cloned() else {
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
        prefs.managed_sidecars().settings_mutation_active.set(true);
        let (out, rx) = bounded(1);
        let expected_owner = expected.0;
        self.flight = Some(MutationFlight {
            owner: expected_owner.clone(),
            remote: prefs.sidecar_destination.is_some(),
            binding_epoch: expected.1,
            prefs_gen,
            drop_generation: prepared_gen,
            stream_drop_epoch: prepared_stream_epoch,
            is_form: false,
            draft_rev,
            expected_op: ExpectedSideCarOp::Deleted { id: id.clone() },
            rx,
            _guard: Some(ActiveMutationGuard(
                prefs.managed_sidecars().settings_mutation_active.clone(),
            )),
        });
        let wake = prefs
            .window_wake
            .clone()
            .or_else(|| prefs.main_wake.clone());
        spawn_verified_mutation(VerifiedMutationTask {
            backend,
            expected_owner,
            prefs_auth,
            prefs_gen,
            prepared_gen,
            prepared_stream_epoch,
            expected_server,
            op: ExpectedSideCarOp::Deleted { id },
            is_form: false,
            out,
            wake,
            connect_error: t("rune.connect_error").to_owned(),
        });
    }
}
