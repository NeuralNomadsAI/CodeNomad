use super::{LoadState, Notice, OfferChooser, Panel, PendingConfirm, native_attachable};
use crate::{
    backend::Backend,
    platform,
    settings::integrations::{Install, InstallReply, format_template},
    strings::t,
};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded,
    settings::integrations::{
        self as api, AttachOutcome, BindingState, DetachOutcome, HostOffer, IntegrationError,
    },
};

pub(super) struct AttachProbe {
    pub(super) id: String,
    pub(super) app_name: String,
    pub(super) expected_offer: Option<String>,
    pub(super) authority: u64,
    pub(super) epoch: u64,
    pub(super) session_epoch: u64,
    pub(super) directory: String,
    pub(super) session_id: String,
    pub(super) cancel: Sender<()>,
    pub(super) rx: Receiver<Result<Vec<HostOffer>, IntegrationError>>,
}

pub(super) struct MutationFlight {
    rx: Receiver<MutationReply>,
    pub(super) scope: (String, String),
    pub(super) backend: Backend,
}

enum MutationReply {
    Install(InstallReply),
    Attach(Result<AttachOutcome, IntegrationError>),
    Detach(Result<DetachOutcome, IntegrationError>),
}

impl Panel {
    pub(in crate::settings::integrations) fn request_catalog_install(&mut self, id: &str) {
        if let Some(install) = self
            .entry(id)
            .and_then(|entry| Install::catalog(entry, self.selected_scope(entry)))
        {
            self.request_install(install);
        }
    }

    pub(in crate::settings::integrations) fn request_host_install(&mut self, id: &str) {
        if let Some(install) = self.entry(id).and_then(Install::host) {
            self.request_install(install);
        }
    }

    fn request_install(&mut self, install: Install) {
        if !self.fresh() || self.busy() || self.confirm.is_some() {
            return;
        }
        let Some(directory) = self.directory.clone() else {
            return;
        };
        self.chooser = None;
        self.notice = None;
        self.confirm = Some(PendingConfirm {
            install,
            authority: self.authority,
            epoch: self.epoch,
            directory,
        });
    }

    pub(in crate::settings::integrations) fn decide_confirm(&mut self, accept: bool) {
        let Some(pending) = self.confirm.take() else {
            return;
        };
        if !accept || !self.fresh() || self.busy() {
            return;
        }
        let Some((backend, workspace, wake)) = self
            .backend
            .clone()
            .zip(self.workspace.clone())
            .zip(self.wake.clone())
            .map(|((b, w), k)| (b, w, k))
        else {
            return;
        };
        let LoadState::Ready(snapshot) = &self.load else {
            return;
        };
        if pending.authority != self.authority
            || pending.epoch != self.epoch
            || self.directory.as_deref() != Some(pending.directory.as_str())
            || !pending.install.applies(&snapshot.integrations, true)
        {
            return;
        }
        let (out, rx) = bounded(1);
        self.mutation = Some(MutationFlight {
            rx,
            scope: (backend.base.clone(), workspace.clone()),
            backend: backend.clone(),
        });
        platform::spawn(async move {
            let result = pending
                .install
                .send(&backend, &workspace, &pending.directory)
                .await;
            if out.send(MutationReply::Install(result)).await.is_ok() {
                wake();
            }
        });
    }

    pub(in crate::settings::integrations) fn request_attach(
        &mut self,
        id: &str,
        expected_offer: Option<String>,
    ) {
        if self.attach_unsupported || !self.fresh() || self.busy() || self.confirm.is_some() {
            return;
        }
        let Some(binding) = self.bindings.get(id) else {
            return;
        };
        if matches!(binding, BindingState::Attached(_)) {
            return;
        }
        let Some(entry) = self.entry(id) else {
            return;
        };
        if !native_attachable(entry) {
            return;
        }
        let app_name = entry.app.name.clone();
        let Some(directory) = self.directory.clone() else {
            return;
        };
        let Some(session_id) = self.session.clone() else {
            return;
        };
        let Some((backend, workspace, wake)) = self
            .backend
            .clone()
            .zip(self.workspace.clone())
            .zip(self.wake.clone())
            .map(|((b, w), k)| (b, w, k))
        else {
            return;
        };
        self.chooser = None;
        self.notice = None;
        let (cancel, cancelled) = bounded(1);
        let (out, rx) = bounded(1);
        let probe_dir = directory.clone();
        let probe_id = id.to_owned();
        self.attach_probe = Some(AttachProbe {
            id: id.to_owned(),
            app_name,
            expected_offer,
            authority: self.authority,
            epoch: self.epoch,
            session_epoch: self.session_epoch,
            directory,
            session_id,
            cancel,
            rx,
        });
        let reads = self.reads.clone();
        platform::spawn(async move {
            let Some(_slot) = reads.visible(&cancelled).await else {
                return;
            };
            if let Some(result) = platform::reads::cancellable(
                &cancelled,
                api::list_hosts(&backend, &workspace, &probe_dir, &probe_id),
            )
            .await
                && out.send(result).await.is_ok()
            {
                wake();
            }
        });
    }

    pub(in crate::settings::integrations) fn choose_offer(&mut self, offer_id: &str) {
        let Some(chooser) = self.chooser.take() else {
            return;
        };
        if self.attach_unsupported
            || !self.fresh()
            || self.busy()
            || chooser.authority != self.authority
            || chooser.epoch != self.epoch
            || chooser.session_epoch != self.session_epoch
            || self.directory.as_deref() != Some(chooser.directory.as_str())
            || self.session.as_deref() != Some(chooser.session_id.as_str())
            || !self.bindings.contains_key(&chooser.id)
            || matches!(
                self.bindings.get(&chooser.id),
                Some(BindingState::Attached(_))
            )
            || !chooser
                .offers
                .iter()
                .any(|offer| offer.protocol_ok && offer.offer_id == offer_id)
        {
            return;
        }
        self.dispatch_attach(chooser.id, chooser.directory, chooser.session_id, offer_id);
    }

    pub(in crate::settings::integrations) fn request_detach(&mut self, id: &str) {
        if self.detach_unsupported || !self.fresh() || self.busy() || self.confirm.is_some() {
            return;
        }
        if !matches!(self.bindings.get(id), Some(BindingState::Attached(_))) {
            return;
        }
        let Some(directory) = self.directory.clone() else {
            return;
        };
        let Some(session_id) = self.session.clone() else {
            return;
        };
        let Some((backend, workspace, wake)) = self
            .backend
            .clone()
            .zip(self.workspace.clone())
            .zip(self.wake.clone())
            .map(|((b, w), k)| (b, w, k))
        else {
            return;
        };
        self.chooser = None;
        self.notice = None;
        let (out, rx) = bounded(1);
        let id = id.to_owned();
        self.mutation = Some(MutationFlight {
            rx,
            scope: (backend.base.clone(), workspace.clone()),
            backend: backend.clone(),
        });
        platform::spawn(async move {
            let result = api::detach_host(&backend, &workspace, &directory, &id, &session_id).await;
            if out.send(MutationReply::Detach(result)).await.is_ok() {
                wake();
            }
        });
    }

    pub(super) fn poll_attach_probe(&mut self) -> bool {
        let result = match self.attach_probe.as_ref().map(|probe| probe.rx.try_recv()) {
            Some(Ok(result)) => Some(result),
            Some(Err(TryRecvError::Closed)) => None,
            Some(Err(TryRecvError::Empty)) | None => return false,
        };
        let Some(probe) = self.attach_probe.take() else {
            return false;
        };
        if self.attach_unsupported
            || !self.fresh()
            || probe.authority != self.authority
            || probe.epoch != self.epoch
            || probe.session_epoch != self.session_epoch
            || self.directory.as_deref() != Some(probe.directory.as_str())
            || self.session.as_deref() != Some(probe.session_id.as_str())
            || matches!(
                self.bindings.get(&probe.id),
                Some(BindingState::Attached(_))
            )
        {
            return true;
        }
        match result {
            Some(Ok(offers)) => {
                let compatible: Vec<_> = offers.into_iter().filter(|o| o.protocol_ok).collect();
                if compatible.is_empty() {
                    self.notice = Some(Notice {
                        text: format_template(
                            "integrations.connection.noOffer",
                            &[("app", &probe.app_name)],
                        ),
                        error: true,
                    });
                    self.schedule_read(0.0);
                } else if compatible.len() == 1
                    && probe
                        .expected_offer
                        .as_deref()
                        .is_none_or(|exp| exp == compatible[0].offer_id)
                {
                    let offer_id = compatible[0].offer_id.clone();
                    self.dispatch_attach(probe.id, probe.directory, probe.session_id, &offer_id);
                } else {
                    self.chooser = Some(OfferChooser {
                        id: probe.id,
                        offers: compatible,
                        authority: probe.authority,
                        epoch: probe.epoch,
                        session_epoch: probe.session_epoch,
                        directory: probe.directory,
                        session_id: probe.session_id,
                    });
                }
            }
            Some(Err(IntegrationError::RouteUnsupported)) => {
                self.attach_unsupported = true;
            }
            Some(Err(_)) | None => {
                self.notice = Some(Notice {
                    text: t("integrations.error.retry").to_owned(),
                    error: true,
                });
            }
        }
        true
    }

    fn dispatch_attach(
        &mut self,
        id: String,
        directory: String,
        session_id: String,
        offer_id: &str,
    ) {
        let Some((backend, workspace, wake)) = self
            .backend
            .clone()
            .zip(self.workspace.clone())
            .zip(self.wake.clone())
            .map(|((b, w), k)| (b, w, k))
        else {
            return;
        };
        let offer_id = offer_id.to_owned();
        let (out, rx) = bounded(1);
        self.mutation = Some(MutationFlight {
            rx,
            scope: (backend.base.clone(), workspace.clone()),
            backend: backend.clone(),
        });
        platform::spawn(async move {
            let result = api::attach_host(
                &backend,
                &workspace,
                &directory,
                &id,
                &session_id,
                &offer_id,
            )
            .await;
            if out.send(MutationReply::Attach(result)).await.is_ok() {
                wake();
            }
        });
    }

    fn reconcile_after_mutation(&mut self) {
        self.cancel_reads();
        self.revoke_intents();
        self.bindings.clear();
        self.offers.clear();
        self.epoch = self.epoch.wrapping_add(1);
        if matches!(self.load, LoadState::Ready(_)) {
            self.stale = true;
        }
        self.dirty_while_reading = false;
        self.due = Some(0.0);
    }

    pub(super) fn poll_mutation(&mut self) -> bool {
        let reply = match self.mutation.as_ref().map(|flight| flight.rx.try_recv()) {
            Some(Ok(reply)) => reply,
            Some(Err(TryRecvError::Closed)) => {
                self.mutation = None;
                self.reconcile_after_mutation();
                return true;
            }
            Some(Err(TryRecvError::Empty)) | None => return false,
        };
        self.mutation = None;
        match reply {
            MutationReply::Install(
                InstallReply::Catalog(Err(IntegrationError::RouteUnsupported))
                | InstallReply::Host(Err(IntegrationError::RouteUnsupported)),
            ) => self.mark_unsupported(),
            MutationReply::Install(reply) => {
                let (key, error) = reply.notice();
                self.notice = Some(Notice {
                    text: t(key).to_owned(),
                    error,
                });
                self.reconcile_after_mutation();
            }
            MutationReply::Attach(Ok(outcome)) => {
                match outcome {
                    AttachOutcome::Attached => {
                        self.notice = None;
                    }
                    AttachOutcome::Busy => {
                        self.notice = Some(Notice {
                            text: t("integrations.outcome.busy").to_owned(),
                            error: true,
                        });
                    }
                    AttachOutcome::Gone => {
                        self.notice = Some(Notice {
                            text: t("integrations.outcome.gone").to_owned(),
                            error: true,
                        });
                    }
                    AttachOutcome::Refused => {
                        self.notice = Some(Notice {
                            text: t("integrations.outcome.refused").to_owned(),
                            error: true,
                        });
                    }
                }
                self.reconcile_after_mutation();
            }
            MutationReply::Attach(Err(IntegrationError::RouteUnsupported)) => {
                self.attach_unsupported = true;
            }
            MutationReply::Attach(Err(_)) => {
                self.notice = Some(Notice {
                    text: t("integrations.error.retry").to_owned(),
                    error: true,
                });
                self.reconcile_after_mutation();
            }
            MutationReply::Detach(Ok(DetachOutcome::Detached | DetachOutcome::None)) => {
                self.notice = None;
                self.reconcile_after_mutation();
            }
            MutationReply::Detach(Err(IntegrationError::RouteUnsupported)) => {
                self.detach_unsupported = true;
            }
            MutationReply::Detach(Err(_)) => {
                self.notice = Some(Notice {
                    text: t("integrations.error.retry").to_owned(),
                    error: true,
                });
                self.reconcile_after_mutation();
            }
        }
        true
    }
}
