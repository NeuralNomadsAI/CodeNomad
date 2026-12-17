use super::{EVENT_COALESCE_SECS, LoadState, Panel, native_attachable, native_binding};
use crate::platform;
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded,
    settings::integrations::{
        self as api, BindingState, HostOffer, IntegrationError, IntegrationsSnapshot,
    },
};

pub(super) struct ReadFlight {
    pub(super) cancel: Sender<()>,
    pub(super) rx: Receiver<ReadReply>,
    pub(super) epoch: u64,
    pub(super) session_epoch: u64,
}

pub(super) enum ReadReply {
    Loaded(String, IntegrationsSnapshot),
    Unsupported,
    Failed,
}

pub(super) struct DetailFlight {
    cancel: Sender<()>,
    rx: Receiver<DetailReply>,
    epoch: u64,
    session_epoch: u64,
}

enum DetailReply {
    Binding(String, BindingState),
    Offers(String, Result<Vec<HostOffer>, IntegrationError>),
}

impl Panel {
    pub(super) fn cancel_reads(&mut self) {
        if let Some(flight) = self.read_flight.take() {
            flight.cancel.close();
        }
        for flight in self.detail_flights.drain(..) {
            flight.cancel.close();
        }
    }

    pub(super) fn schedule_read(&mut self, due: f64) {
        if self.read_flight.is_some() {
            self.dirty_while_reading = true;
        } else {
            self.due = Some(self.due.map_or(due, |old| old.min(due)));
        }
    }

    pub(super) fn schedule_coalesced(&mut self, now: f64) {
        if matches!(self.load, LoadState::Unsupported) {
            return;
        }
        self.schedule_read(now + EVENT_COALESCE_SECS);
    }

    pub(super) fn start_read(&mut self) {
        let Some((backend, workspace, wake)) = self
            .backend
            .clone()
            .zip(self.workspace.clone())
            .zip(self.wake.clone())
            .map(|((b, w), k)| (b, w, k))
        else {
            return;
        };
        let session = self.session.clone();
        let cached_dir = self.directory.clone();
        let (cancel, cancelled) = bounded(1);
        let (out, rx) = bounded(1);
        if matches!(self.load, LoadState::Idle) {
            self.load = LoadState::Loading;
        }
        self.read_flight = Some(ReadFlight {
            cancel,
            rx,
            epoch: self.epoch,
            session_epoch: self.session_epoch,
        });
        platform::spawn(async move {
            let work = async {
                let directory = match cached_dir {
                    Some(dir) => dir,
                    None => match api::resolve_directory(&backend, &workspace, session.as_deref())
                        .await
                    {
                        Ok(dir) => dir,
                        Err(_) => return ReadReply::Failed,
                    },
                };
                match api::load(&backend, &workspace, &directory).await {
                    Ok(snapshot) => ReadReply::Loaded(directory, snapshot),
                    Err(IntegrationError::RouteUnsupported) => ReadReply::Unsupported,
                    Err(_) => ReadReply::Failed,
                }
            };
            if let Some(reply) = platform::reads::cancellable(&cancelled, work).await
                && out.send(reply).await.is_ok()
            {
                wake();
            }
        });
    }

    pub(super) fn poll_read(&mut self, now: f64) -> bool {
        let (epoch, session_epoch, reply) = match self
            .read_flight
            .as_ref()
            .map(|flight| (flight.epoch, flight.session_epoch, flight.rx.try_recv()))
        {
            Some((epoch, session_epoch, Ok(reply))) => (epoch, session_epoch, reply),
            Some((epoch, session_epoch, Err(TryRecvError::Closed))) => {
                (epoch, session_epoch, ReadReply::Failed)
            }
            Some((_, _, Err(TryRecvError::Empty))) | None => return false,
        };
        self.read_flight = None;
        if epoch == self.epoch && session_epoch == self.session_epoch {
            match reply {
                ReadReply::Loaded(directory, snapshot) => {
                    self.directory = Some(directory.clone());
                    self.stale = false;
                    self.refresh_error = false;
                    self.reconcile_intents(&snapshot);
                    self.load = LoadState::Ready(snapshot);
                    self.start_detail_reads(&directory);
                }
                ReadReply::Unsupported => {
                    self.mark_unsupported();
                }
                ReadReply::Failed => {
                    self.directory = None;
                    if matches!(self.load, LoadState::Ready(_)) {
                        self.stale = true;
                        self.refresh_error = true;
                    } else {
                        self.load = LoadState::Error;
                    }
                }
            }
        }
        if std::mem::take(&mut self.dirty_while_reading)
            && !matches!(self.load, LoadState::Unsupported)
        {
            self.schedule_coalesced(now);
        }
        true
    }

    fn reconcile_intents(&mut self, snapshot: &IntegrationsSnapshot) {
        if self
            .confirm
            .as_ref()
            .is_some_and(|pending| !pending.install.applies(&snapshot.integrations, true))
        {
            self.confirm = None;
        }
    }

    pub(super) fn start_detail_reads(&mut self, directory: &str) {
        for flight in self.detail_flights.drain(..) {
            flight.cancel.close();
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
        let valid_ids: Vec<_> = snapshot
            .integrations
            .iter()
            .filter(|e| native_binding(e))
            .map(|e| {
                (
                    e.id.clone(),
                    native_attachable(e)
                        && e.status
                            .as_ref()
                            .and_then(|s| s.connection.as_ref())
                            .and_then(|c| c.offers)
                            .is_some_and(|offers| offers > 0),
                )
            })
            .collect();
        self.bindings.clear();
        self.offers.clear();
        self.attach_unsupported = false;
        self.detach_unsupported = false;
        let Some(session_id) = self.session.clone() else {
            return;
        };
        for (id, has_offers) in valid_ids {
            {
                let (cancel, cancelled) = bounded(1);
                let (out, rx) = bounded(1);
                let (backend, workspace, dir, id_clone, session, wake) = (
                    backend.clone(),
                    workspace.clone(),
                    directory.to_owned(),
                    id.clone(),
                    session_id.clone(),
                    wake.clone(),
                );
                self.detail_flights.push(DetailFlight {
                    cancel,
                    rx,
                    epoch: self.epoch,
                    session_epoch: self.session_epoch,
                });
                let reads = self.reads.clone();
                platform::spawn(async move {
                    let Some(_slot) = reads.background(&cancelled).await else {
                        return;
                    };
                    if let Some(binding) = platform::reads::cancellable(
                        &cancelled,
                        api::read_binding(&backend, &workspace, &dir, &id_clone, &session),
                    )
                    .await
                        && out
                            .send(DetailReply::Binding(id_clone, binding))
                            .await
                            .is_ok()
                    {
                        wake();
                    }
                });
            }
            if has_offers {
                let (cancel, cancelled) = bounded(1);
                let (out, rx) = bounded(1);
                let (backend, workspace, dir, id_clone, wake) = (
                    backend.clone(),
                    workspace.clone(),
                    directory.to_owned(),
                    id,
                    wake.clone(),
                );
                self.detail_flights.push(DetailFlight {
                    cancel,
                    rx,
                    epoch: self.epoch,
                    session_epoch: self.session_epoch,
                });
                let reads = self.reads.clone();
                platform::spawn(async move {
                    let Some(_slot) = reads.background(&cancelled).await else {
                        return;
                    };
                    if let Some(result) = platform::reads::cancellable(
                        &cancelled,
                        api::list_hosts(&backend, &workspace, &dir, &id_clone),
                    )
                    .await
                        && out
                            .send(DetailReply::Offers(id_clone, result))
                            .await
                            .is_ok()
                    {
                        wake();
                    }
                });
            }
        }
    }

    pub(super) fn poll_details(&mut self) -> bool {
        let mut changed = false;
        let mut remaining = Vec::with_capacity(self.detail_flights.len());
        for flight in self.detail_flights.drain(..) {
            match flight.rx.try_recv() {
                Ok(reply) => {
                    if flight.epoch == self.epoch && flight.session_epoch == self.session_epoch {
                        match reply {
                            DetailReply::Binding(id, state) => {
                                self.bindings.insert(id, state);
                            }
                            DetailReply::Offers(id, Ok(list)) => {
                                self.offers.insert(id, list);
                            }
                            DetailReply::Offers(id, Err(err)) => {
                                self.attach_unsupported |=
                                    matches!(err, IntegrationError::RouteUnsupported);
                                self.offers.remove(&id);
                            }
                        }
                        changed = true;
                    }
                }
                Err(TryRecvError::Empty) => remaining.push(flight),
                Err(TryRecvError::Closed) => {}
            }
        }
        self.detail_flights = remaining;
        changed
    }
}
