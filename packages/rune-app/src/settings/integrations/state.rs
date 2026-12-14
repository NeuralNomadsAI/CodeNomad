use super::{Install, InstallReply, ScopeChoices, format_template};
use crate::{
    backend::Backend,
    platform,
    settings::{ExternalLink, providers::Target, stats::dates::Visibility},
    strings::t,
};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded,
    settings::integrations::{
        self as api, AttachOutcome, BindingState, DetachOutcome, HostOffer, HostState,
        IntegrationError, IntegrationFamily, IntegrationScope, IntegrationView,
        IntegrationsSnapshot, RuntimeState,
    },
};
use std::{collections::BTreeMap, time::Duration};

mod conversation;
pub(crate) use conversation::Conversation;

pub(super) const EVENT_COALESCE_SECS: f64 = 0.3;

pub(super) enum LoadState {
    Idle,
    Loading,
    Ready(IntegrationsSnapshot),
    Unsupported,
    Error,
}

impl Default for LoadState {
    fn default() -> Self {
        Self::Idle
    }
}

pub(super) struct Notice {
    pub text: String,
    pub error: bool,
}

pub(super) struct PendingConfirm {
    pub(super) install: Install,
    authority: u64,
    epoch: u64,
    directory: String,
}

pub(super) struct OfferChooser {
    pub id: String,
    pub offers: Vec<HostOffer>,
    authority: u64,
    epoch: u64,
    session_epoch: u64,
    directory: String,
    session_id: String,
}

struct ReadFlight {
    cancel: Sender<()>,
    rx: Receiver<ReadReply>,
    epoch: u64,
    session_epoch: u64,
}

enum ReadReply {
    Loaded(String, IntegrationsSnapshot),
    Unsupported,
    Failed,
}

struct DetailFlight {
    cancel: Sender<()>,
    rx: Receiver<DetailReply>,
    epoch: u64,
    session_epoch: u64,
}

enum DetailReply {
    Binding(String, BindingState),
    Offers(String, Result<Vec<HostOffer>, IntegrationError>),
}

struct AttachProbe {
    id: String,
    app_name: String,
    expected_offer: Option<String>,
    authority: u64,
    epoch: u64,
    session_epoch: u64,
    directory: String,
    session_id: String,
    cancel: Sender<()>,
    rx: Receiver<Result<Vec<HostOffer>, IntegrationError>>,
}

struct MutationFlight {
    rx: Receiver<MutationReply>,
    scope: (String, String),
    backend: Backend,
}

fn same_mutation_server(a: &Backend, b: &Backend) -> bool {
    a.base == b.base
        && (a.client.same_connection(&b.client)
            || (a.client.server_identity().is_some()
                && a.client.server_identity() == b.client.server_identity()))
}

enum MutationReply {
    Install(InstallReply),
    Attach(Result<AttachOutcome, IntegrationError>),
    Detach(Result<DetachOutcome, IntegrationError>),
}

type TransportKey = (String, u64, bool, Option<(bool, Option<u64>)>);

#[derive(Default)]
pub(in crate::settings) struct Panel {
    scope: Option<(String, String, Option<String>)>,
    transport: Option<TransportKey>,
    backend: Option<Backend>,
    workspace: Option<String>,
    session: Option<String>,
    directory: Option<String>,
    authority: u64,
    online: bool,
    last_hint: u64,
    last_session_hint: u64,
    epoch: u64,
    session_epoch: u64,
    due: Option<f64>,
    dirty_while_reading: bool,
    visible: bool,
    visibility: Visibility,
    wake: Option<rune::Waker>,
    reads: platform::reads::Reads,
    pub(super) load: LoadState,
    pub(super) stale: bool,
    pub(super) refresh_error: bool,
    read_flight: Option<ReadFlight>,
    pub(super) bindings: BTreeMap<String, BindingState>,
    pub(super) offers: BTreeMap<String, Vec<HostOffer>>,
    // Missing attachment routes affect their own operation, not the catalogue or its installer.
    attach_unsupported: bool,
    detach_unsupported: bool,
    detail_flights: Vec<DetailFlight>,
    attach_probe: Option<AttachProbe>,
    pub(super) chooser: Option<OfferChooser>,
    pub(super) confirm: Option<PendingConfirm>,
    mutation: Option<MutationFlight>,
    pub(super) notice: Option<Notice>,
    pub(super) scopes: ScopeChoices,
    pub(super) open_picker: Option<String>,
    pub(super) open_info: Option<String>,
    pub(super) docs_link: ExternalLink,
}

impl Panel {
    pub(super) fn available(&self) -> bool {
        self.scope.is_some() && self.online
    }

    pub(super) fn fresh(&self) -> bool {
        self.available()
            && !self.stale
            && self.read_flight.is_none()
            && self.due.is_none()
            && matches!(self.load, LoadState::Ready(_))
    }

    pub(super) fn reading(&self) -> bool {
        self.read_flight.is_some()
    }

    pub(super) fn busy(&self) -> bool {
        self.mutation.is_some() || self.attach_probe.is_some()
    }

    pub(super) fn has_session(&self) -> bool {
        self.session.is_some()
    }

    pub(super) fn selected_scope(&self, entry: &IntegrationView) -> IntegrationScope {
        self.scopes.get(entry, true)
    }

    pub(super) fn set_scope(&mut self, id: &str, scope: IntegrationScope) {
        if let Some(entry) = self.entry(id)
            && entry.family == IntegrationFamily::Native
        {
            return;
        }
        self.scopes.set(id, scope);
    }

    pub(super) fn toggle_info(&mut self, id: &str) {
        if self.open_info.as_deref() == Some(id) {
            self.open_info = None;
        } else {
            self.open_info = Some(id.to_owned());
        }
    }

    pub(in crate::settings) fn dismiss_overlay(&mut self) -> bool {
        if self.confirm.take().is_some() {
            return true;
        }
        if self.chooser.take().is_some() {
            return true;
        }
        if let Some(probe) = self.attach_probe.take() {
            probe.cancel.close();
            return true;
        }
        self.open_info.take().is_some()
    }

    pub(in crate::settings) fn suspend(&mut self) {
        self.cancel_reads();
        self.revoke_intents();
        let in_flight = self.mutation.take();
        *self = Self {
            mutation: in_flight,
            ..Self::default()
        };
    }

    pub(super) fn refresh(&mut self) {
        if !self.available() {
            return;
        }
        self.revoke_intents();
        self.notice = None;
        self.docs_link.clear();
        self.refresh_error = false;
        self.directory = None;
        self.bindings.clear();
        self.offers.clear();
        if matches!(self.load, LoadState::Ready(_)) {
            self.stale = true;
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.cancel_reads();
        self.dirty_while_reading = false;
        self.due = Some(0.0);
        if let Some(wake) = &self.wake {
            wake();
        }
    }

    pub(super) fn request_catalog_install(&mut self, id: &str) {
        if let Some(install) = self
            .entry(id)
            .and_then(|entry| Install::catalog(entry, self.selected_scope(entry)))
        {
            self.request_install(install);
        }
    }

    pub(super) fn request_host_install(&mut self, id: &str) {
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

    pub(super) fn decide_confirm(&mut self, accept: bool) {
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

    pub(super) fn request_attach(&mut self, id: &str, expected_offer: Option<String>) {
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

    pub(super) fn choose_offer(&mut self, offer_id: &str) {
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

    pub(super) fn request_detach(&mut self, id: &str) {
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

    pub(in crate::settings) fn poll(
        &mut self,
        target: Option<&Target>,
        active: bool,
        wake: &rune::Waker,
        now: f64,
        tx: &mut rune::Tx,
    ) -> bool {
        let Some(target) = target.filter(|_| active) else {
            let changed = self.scope.is_some() || !matches!(self.load, LoadState::Idle);
            if changed {
                self.suspend();
            }
            return changed;
        };
        self.wake = Some(wake.clone());
        let (backend, workspace, session, authority, hint, session_hint, target_online) =
            target.integrations_source();
        let native = target.stats_status();
        let online = target_online && native.is_none_or(|(connected, _)| connected);
        let scope = (
            backend.base.clone(),
            workspace.to_owned(),
            session.map(str::to_owned),
        );
        let new_scope = self.scope.as_ref() != Some(&scope);
        let ws_scope = (backend.base.clone(), workspace.to_owned());
        if new_scope {
            self.suspend();
            self.mutation = self
                .mutation
                .take()
                .filter(|m| m.scope == ws_scope && same_mutation_server(&m.backend, backend));
            self.wake = Some(wake.clone());
            self.scope = Some(scope);
            self.backend = Some(backend.clone());
            self.workspace = Some(workspace.to_owned());
            self.session = session.map(str::to_owned);
            self.authority = authority;
            self.last_hint = hint;
            self.last_session_hint = session_hint;
        }
        let transport = (backend.client_id.clone(), authority, online, native);
        let transport_changed = self.transport.as_ref() != Some(&transport);
        if transport_changed {
            self.transport = Some(transport);
            self.backend = Some(backend.clone());
            self.authority = authority;
            self.online = online;
            self.directory = None;
            self.bindings.clear();
            self.offers.clear();
            self.cancel_reads();
            self.revoke_intents();
            if self
                .mutation
                .as_ref()
                .is_some_and(|m| m.scope != ws_scope || !same_mutation_server(&m.backend, backend))
            {
                self.mutation = None;
            }
            self.epoch = self.epoch.wrapping_add(1);
            if online {
                if matches!(self.load, LoadState::Ready(_)) {
                    self.stale = true;
                }
                self.schedule_read(0.0);
            } else {
                self.due = None;
                self.dirty_while_reading = false;
                if matches!(self.load, LoadState::Ready(_)) {
                    self.stale = true;
                }
            }
        }

        let visible = self.visibility.visible(wake);
        if !visible || !online {
            let lost =
                self.visible || self.read_flight.is_some() || !self.detail_flights.is_empty();
            self.visible = false;
            self.cancel_reads();
            self.revoke_intents();
            self.bindings.clear();
            self.offers.clear();
            self.due = None;
            self.dirty_while_reading = false;
            if matches!(self.load, LoadState::Ready(_)) {
                self.stale = true;
            }
            return new_scope || transport_changed || lost;
        }
        let became_visible = !self.visible;
        if became_visible {
            self.visible = true;
            if matches!(self.load, LoadState::Idle | LoadState::Error) || self.stale {
                self.schedule_read(0.0);
            }
        }

        let mut paint = new_scope || transport_changed || became_visible;
        let ws_changed = self.last_hint != hint;
        let ses_changed = self.last_session_hint != session_hint;
        if ws_changed || ses_changed {
            self.last_hint = hint;
            self.last_session_hint = session_hint;
            if ws_changed {
                self.epoch = self.epoch.wrapping_add(1);
            }
            if ses_changed {
                self.session_epoch = self.session_epoch.wrapping_add(1);
                self.directory = None;
            }
            self.bindings.clear();
            self.offers.clear();
            self.revoke_intents();
            if matches!(self.load, LoadState::Ready(_)) {
                self.stale = true;
            }
            self.schedule_coalesced(now);
            paint = true;
        }

        paint |= self.poll_read(now);
        paint |= self.poll_details();
        paint |= self.poll_attach_probe();
        paint |= self.poll_mutation();

        if let Some(due) = self.due.filter(|_| self.read_flight.is_none()) {
            if due <= now {
                self.due = None;
                self.start_read();
                paint = true;
            } else {
                tx.wake_after(Duration::from_secs_f64(due - now));
            }
        }
        paint
    }

    fn entry(&self, id: &str) -> Option<&IntegrationView> {
        let LoadState::Ready(snapshot) = &self.load else {
            return None;
        };
        snapshot.integrations.iter().find(|item| item.id == id)
    }

    fn cancel_reads(&mut self) {
        if let Some(flight) = self.read_flight.take() {
            flight.cancel.close();
        }
        for flight in self.detail_flights.drain(..) {
            flight.cancel.close();
        }
    }

    fn revoke_intents(&mut self) {
        self.confirm = None;
        self.chooser = None;
        if let Some(probe) = self.attach_probe.take() {
            probe.cancel.close();
        }
    }

    fn schedule_read(&mut self, due: f64) {
        if self.read_flight.is_some() {
            self.dirty_while_reading = true;
        } else {
            self.due = Some(self.due.map_or(due, |old| old.min(due)));
        }
    }

    fn schedule_coalesced(&mut self, now: f64) {
        if matches!(self.load, LoadState::Unsupported) {
            return;
        }
        self.schedule_read(now + EVENT_COALESCE_SECS);
    }

    fn start_read(&mut self) {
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

    fn poll_read(&mut self, now: f64) -> bool {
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

    fn start_detail_reads(&mut self, directory: &str) {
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

    fn poll_details(&mut self) -> bool {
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

    fn poll_attach_probe(&mut self) -> bool {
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

    fn mark_unsupported(&mut self) {
        self.cancel_reads();
        self.revoke_intents();
        self.bindings.clear();
        self.offers.clear();
        self.stale = false;
        self.refresh_error = false;
        self.dirty_while_reading = false;
        self.due = None;
        self.load = LoadState::Unsupported;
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

    fn poll_mutation(&mut self) -> bool {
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

fn native_binding(entry: &IntegrationView) -> bool {
    entry.family == IntegrationFamily::Native && entry.state == RuntimeState::Ok && !entry.ambiguous
}

fn native_attachable(entry: &IntegrationView) -> bool {
    native_binding(entry)
        && entry
            .status
            .as_ref()
            .and_then(|s| s.host.as_ref())
            .is_none_or(|h| h.state == HostState::Ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_read_clears_flight_and_marks_error_when_channel_closes() {
        let (cancel, _cancelled) = bounded(1);
        let (out, rx) = bounded(1);
        let mut panel = Panel {
            load: LoadState::Loading,
            read_flight: Some(ReadFlight {
                cancel,
                rx,
                epoch: 0,
                session_epoch: 0,
            }),
            ..Panel::default()
        };
        assert!(!panel.poll_read(1.0));
        assert!(panel.reading());
        assert!(matches!(panel.load, LoadState::Loading));

        drop(out);
        assert!(panel.poll_read(2.0));
        assert!(!panel.reading());
        assert!(matches!(panel.load, LoadState::Error));
    }

    #[test]
    fn poll_attach_probe_clears_flight_and_sets_retry_notice_when_channel_closes() {
        crate::strings::with_locale("en", || {
            let (cancel, _cancelled) = bounded(1);
            let (out, rx) = bounded(1);
            let mut panel = Panel {
                scope: Some((
                    "http://127.0.0.1:9".into(),
                    "ws_1".into(),
                    Some("ses_1".into()),
                )),
                online: true,
                directory: Some("/repo".into()),
                session: Some("ses_1".into()),
                load: LoadState::Ready(IntegrationsSnapshot {
                    directory: "/repo".into(),
                    catalog_state: api::CatalogState::Fresh,
                    fetched_at: None,
                    integrations: vec![],
                    ambiguous_sources: vec![],
                }),
                attach_probe: Some(AttachProbe {
                    id: "blender".into(),
                    app_name: "Blender".into(),
                    expected_offer: None,
                    authority: 0,
                    epoch: 0,
                    session_epoch: 0,
                    directory: "/repo".into(),
                    session_id: "ses_1".into(),
                    cancel,
                    rx,
                }),
                ..Panel::default()
            };
            assert!(!panel.poll_attach_probe());
            assert!(panel.busy());
            assert!(panel.notice.is_none());

            drop(out);
            assert!(panel.poll_attach_probe());
            assert!(!panel.busy());
            assert!(panel.notice.as_ref().is_some_and(|n| n.error));
        });
    }
}
