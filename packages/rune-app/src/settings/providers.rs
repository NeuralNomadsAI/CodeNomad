mod accounts;
mod form;
mod images;
mod manager;
mod modal;
pub(super) use manager::connect_row;
pub(super) use modal::api_key_field;
mod polled_section;
#[cfg(test)]
mod tests;
mod visibility;
pub(super) use visibility::Visibility;
mod websearch;
pub(super) mod write_barrier;

#[cfg(not(any(target_arch = "wasm32", mobile)))]
use super::view::Window;
use crate::{State, backend::Backend};
use codenomad_client::stream::{CatalogueChanges, ProviderMoves, SessionCatalogueChanges};
use rune::{El, TextEdit, col};
use rune_theme_codenomad::{Space, layout::Layout};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone)]
pub(super) struct Target {
    backend: Backend,
    workspace: String,
    session: Option<String>,
    owned_tab: bool,
    revision: u64,
    mission_catalog: u64,
    location_epoch: u64,
    observed: Option<u64>,
    observed_location_revision: u64,
    observed_upstream_healthy: bool,
    authority: u64,
    native_authority: u64,
    online: bool,
    native_online: bool,
    stats: [u64; 2],
    stats_status: Option<(bool, Option<u64>)>,
    integrations: u64,
    integrations_session: u64,
}

impl Target {
    #[cfg(any(test, feature = "test-support"))]
    pub fn fixture_online() -> Self {
        Self {
            backend: Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
            workspace: "ws-bench".into(),
            session: None,
            owned_tab: true,
            revision: 0,
            mission_catalog: 0,
            location_epoch: 0,
            observed: None,
            observed_location_revision: 0,
            observed_upstream_healthy: true,
            authority: 0,
            native_authority: 0,
            online: true,
            native_online: true,
            stats: [0, 0],
            stats_status: None,
            integrations: 0,
            integrations_session: 0,
        }
    }

    pub(super) fn capture_backend<'a>(
        s: &'a State,
        prefs: &'a super::Preferences,
    ) -> Option<&'a Backend> {
        if let Some(l) = s.screen.launcher() {
            l.project.as_ref()?;
            l.connection.as_ref()
        } else {
            prefs.backend.as_ref()
        }
    }

    pub fn capture(s: &State) -> Option<Self> {
        let backend = {
            let prefs = s.settings.shared.borrow();
            Self::capture_backend(s, &prefs)?.clone()
        };
        let (workspace, session, owned_tab, observed, host_online, native_online) =
            if let Some(l) = s.screen.launcher() {
                let workspace = l.project.as_ref()?.id.clone();
                let session = s
                    .workspace
                    .as_ref()
                    .and_then(|ui| ui.active_session())
                    .map(str::to_owned);
                let (observed, host_online) = match l.catalogue_watch.as_ref() {
                    Some(watch) => {
                        let generation = watch.generation();
                        (Some(generation), generation % 2 == 1)
                    }
                    None => (None, true),
                };
                let native_online = l
                    .catalogue_watch
                    .as_ref()
                    .and_then(|watch| watch.native_connected(&workspace))
                    .unwrap_or(true);
                (
                    workspace,
                    session,
                    true,
                    observed,
                    host_online,
                    native_online,
                )
            } else {
                let (workspace, session) = (backend.workspace.clone(), backend.session.clone());
                let prefs = s.settings.shared.borrow();
                let transport_lost = prefs.is_transport_lost();
                let host_online = if s.incoming.is_some()
                    || s.conversation_client_id.is_some()
                    || s.stream_offline
                    || s.phase.reconnecting()
                    || s.phase == crate::Phase::Failed
                {
                    s.conversation_stream_connected
                        && !s.stream_offline
                        && !s.phase.reconnecting()
                        && s.phase != crate::Phase::Failed
                        && !transport_lost
                } else {
                    !transport_lost
                };
                let native_online = prefs.is_native_stream_online(&workspace);
                (
                    workspace,
                    (!session.is_empty()).then_some(session),
                    false,
                    None,
                    host_online,
                    native_online,
                )
            };
        let (observed_location_revision, observed_upstream_healthy) = backend
            .client
            .location_state(&workspace, session.as_deref());
        Some(Self {
            backend,
            workspace,
            session,
            owned_tab,
            revision: 0,
            mission_catalog: 0,
            location_epoch: 0,
            observed,
            observed_location_revision,
            observed_upstream_healthy,
            authority: 0,
            native_authority: 0,
            online: host_online,
            native_online,
            stats: [0; 2],
            stats_status: None,
            integrations: 0,
            integrations_session: 0,
        })
    }

    pub fn validate(
        &mut self,
        s: &State,
        current: Option<&Backend>,
        changes: &CatalogueChanges,
        moves: &ProviderMoves,
        stopped: &CatalogueChanges,
        generation: Option<u64>,
    ) -> bool {
        let exists = (!self.owned_tab
            || s.workspace
                .as_ref()
                .is_some_and(|ui| ui.contains_project(&self.workspace)))
            && !self.matches(stopped);
        let current = current.filter(|current| {
            current.base == self.backend.base
                && (current.client.same_connection(&self.backend.client)
                    || current.client.server_identity().is_some()
                        && current.client.server_identity()
                            == self.backend.client.server_identity())
        });
        let Some(current) = current.filter(|_| exists) else {
            return false;
        };
        if !self.backend.client.same_connection(&current.client) {
            self.backend = current.clone();
            self.observed = None;
            let (rev, healthy) = self
                .backend
                .client
                .location_state(&self.workspace, self.session.as_deref());
            self.observed_location_revision = rev;
            self.observed_upstream_healthy = healthy;
            self.native_online = true;
            self.authority = self.authority.wrapping_add(1);
        } else if self.matches(changes) {
            self.invalidate();
        }
        match moves {
            ProviderMoves::None => {}
            ProviderMoves::All => {
                self.authority = self.authority.wrapping_add(1);
                self.invalidate_location();
            }
            ProviderMoves::Sessions(entries) => {
                for (workspace, session) in entries {
                    if self.session_moved(workspace, session) {
                        break;
                    }
                }
            }
        }
        if let Some(generation) = generation
            && self.observed != Some(generation)
        {
            self.observed = Some(generation);
            self.transport(generation % 2 == 1);
            self.authority = self.authority.wrapping_add(1);
        }
        true
    }

    pub fn transport(&mut self, online: bool) {
        if self.online != online {
            self.online = online;
            if online {
                self.native_online = true;
            }
            self.authority = self.authority.wrapping_add(1);
            self.invalidate_location();
        }
    }

    pub fn native_transport(&mut self, connected: bool) -> bool {
        if self.native_online != connected {
            self.native_online = connected;
            self.native_authority = self.native_authority.wrapping_add(1);
            self.invalidate_location();
            true
        } else {
            false
        }
    }

    pub(super) fn authority(&self) -> u64 {
        self.authority
    }

    pub(super) fn provider_authority(&self) -> u64 {
        self.authority.wrapping_add(self.native_authority)
    }

    pub(super) fn observe_native_status(&mut self, status: Option<(bool, Option<u64>)>) -> bool {
        status.is_some_and(|(connected, _)| self.native_transport(connected))
    }

    pub fn online(&self) -> bool {
        self.online && self.native_online
    }

    pub(super) fn host_online(&self) -> bool {
        self.online
    }

    pub(super) fn stats_source(&self) -> (&Backend, &str, u64, [u64; 2]) {
        (&self.backend, &self.workspace, self.authority, self.stats)
    }

    pub(super) fn stats_status(&self) -> Option<(bool, Option<u64>)> {
        self.stats_status
    }

    pub(super) fn stats_catalogue(
        &mut self,
        changes: &[CatalogueChanges; 2],
        status: Option<(bool, Option<u64>)>,
    ) -> bool {
        let mut changed = std::mem::replace(&mut self.stats_status, status) != status;
        for (index, lane) in changes.iter().enumerate() {
            // Usage totals cover every workspace on this service.
            if !matches!(lane, CatalogueChanges::None) {
                self.stats[index] = self.stats[index].wrapping_add(1);
                changed = true;
            }
        }
        changed
    }

    pub(super) fn stats_hint(&mut self, _workspace: &str, urgent: bool) {
        let counter = &mut self.stats[usize::from(!urgent)];
        *counter = counter.wrapping_add(1);
    }

    pub(super) fn backend(&self) -> &Backend {
        &self.backend
    }

    pub(super) fn integrations_source(
        &self,
    ) -> (&Backend, &str, Option<&str>, u64, u64, u64, bool) {
        (
            &self.backend,
            &self.workspace,
            self.session.as_deref(),
            self.authority,
            self.integrations,
            self.integrations_session,
            self.online,
        )
    }

    pub(super) fn integrations_catalogue(
        &mut self,
        changes: &CatalogueChanges,
        session_changes: &SessionCatalogueChanges,
    ) -> bool {
        let mut changed = false;
        if self.matches(changes) {
            self.integrations = self.integrations.wrapping_add(1);
            changed = true;
        }
        let session_matched = match session_changes {
            SessionCatalogueChanges::None => false,
            SessionCatalogueChanges::All => true,
            SessionCatalogueChanges::Sessions(pairs) => self
                .session
                .as_ref()
                .is_some_and(|ses| pairs.contains(&(self.workspace.clone(), ses.clone()))),
        };
        if session_matched {
            self.integrations_session = self.integrations_session.wrapping_add(1);
            changed = true;
        }
        changed
    }

    pub(super) fn integrations_hint(&mut self, workspace: &str, session: Option<&str>) -> bool {
        if !self.is_workspace(workspace) {
            return false;
        }
        match session {
            None => {
                self.integrations = self.integrations.wrapping_add(1);
                true
            }
            Some(ses) if self.session.as_deref() == Some(ses) => {
                self.integrations_session = self.integrations_session.wrapping_add(1);
                true
            }
            Some(_) => false,
        }
    }

    pub(super) fn location(&self) -> (&str, Option<&str>) {
        (&self.workspace, self.session.as_deref())
    }

    pub fn revision(&self) -> u64 {
        self.provider_authority().wrapping_add(self.revision)
    }

    pub(super) fn sync_location_state(&mut self) -> bool {
        let (rev, healthy) = self
            .backend
            .client
            .location_state(&self.workspace, self.session.as_deref());
        let changed =
            self.observed_location_revision != rev || self.observed_upstream_healthy != healthy;
        self.observed_location_revision = rev;
        self.observed_upstream_healthy = healthy;
        changed
    }

    pub(super) fn mission_catalog_revision(&self) -> u64 {
        self.revision().wrapping_add(self.mission_catalog)
    }

    pub(super) fn mission_catalog_catalogue(&mut self, changes: &CatalogueChanges) -> bool {
        if !self.matches(changes) {
            return false;
        }
        self.mission_catalog = self.mission_catalog.wrapping_add(1);
        true
    }

    pub(super) fn mission_catalog_hint(&mut self, workspace: &str) -> bool {
        if !self.is_workspace(workspace) {
            return false;
        }
        self.mission_catalog = self.mission_catalog.wrapping_add(1);
        true
    }

    pub fn location_epoch(&self) -> u64 {
        self.location_epoch
    }

    pub(super) fn matches(&self, changes: &CatalogueChanges) -> bool {
        match changes {
            CatalogueChanges::None => false,
            CatalogueChanges::All => true,
            CatalogueChanges::Workspaces(ids) => ids.contains(&self.workspace),
        }
    }

    pub fn is_workspace(&self, workspace: &str) -> bool {
        self.workspace == workspace
    }

    pub fn hint(&mut self, workspace: &str) -> bool {
        if !self.is_workspace(workspace) {
            return false;
        }
        self.invalidate();
        true
    }

    pub(super) fn invalidate_location(&mut self) {
        self.location_epoch = self.location_epoch.wrapping_add(1);
        self.invalidate();
    }

    pub fn session_moved(&mut self, workspace: &str, session: &str) -> bool {
        if !self.is_workspace(workspace) {
            return false;
        }
        if !session.is_empty() && self.session.as_deref() != Some(session) {
            return false;
        }
        self.authority = self.authority.wrapping_add(1);
        self.invalidate_location();
        true
    }
    fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    #[cfg(test)]
    pub(super) fn fixture(backend: Backend, workspace: &str, session: Option<&str>) -> Self {
        let observed_location_revision = backend.client.location_revision(workspace, session);
        let observed_upstream_healthy = backend.client.workspace_upstream_healthy(workspace);
        Self {
            backend,
            workspace: workspace.to_owned(),
            session: session.map(str::to_owned),
            owned_tab: false,
            revision: 0,
            mission_catalog: 0,
            location_epoch: 0,
            observed: None,
            observed_location_revision,
            observed_upstream_healthy,
            authority: 0,
            native_authority: 0,
            online: true,
            native_online: true,
            stats: [0; 2],
            stats_status: None,
            integrations: 0,
            integrations_session: 0,
        }
    }
}

pub(super) struct Catalog {
    manager: manager::Manager,
    visibility: visibility::Visibility,
    websearch: Rc<RefCell<websearch::WebSearch>>,
    images: Rc<RefCell<images::Images>>,
    websearch_key: TextEdit,
}

impl Default for Catalog {
    fn default() -> Self {
        Self {
            manager: manager::Manager::default(),
            visibility: visibility::Visibility::default(),
            websearch: Rc::new(RefCell::new(websearch::WebSearch::default())),
            images: Rc::new(RefCell::new(images::Images::default())),
            websearch_key: TextEdit::new(""),
        }
    }
}

impl Catalog {
    pub(super) fn prepare_visibility_close(&mut self, prefs: &mut super::Preferences) {
        if self.visibility.has_unresolved_write() {
            self.visibility.suspend();
            prefs.closing_visibility = Some(Box::new(std::mem::take(&mut self.visibility)));
        }
    }

    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    pub(super) fn visibility_pending(&self) -> bool {
        self.visibility.has_unresolved_write()
    }

    pub(super) fn observe_visibility(&mut self, prefs: &mut super::Preferences) {
        if let Some(owner) = prefs.visibility_invalidated.take()
            && let Some(target) = &prefs.provider_target
            && owner == target.backend().client_id
        {
            self.visibility.invalidate();
        }
    }

    #[cfg(mobile)]
    pub(super) fn has_unresolved_writes(&self) -> bool {
        self.manager.has_unresolved_write()
            || self.visibility.has_unresolved_write()
            || write_barrier::has_unresolved_writes()
    }
    pub fn poll<S: 'static>(
        &mut self,
        target: Option<&Target>,
        now: f64,
        wake: Option<&rune::Waker>,
        tx: &mut rune::Tx,
        visible: bool,
        access: fn(&mut S) -> &mut Catalog,
    ) -> bool {
        let mut changed = self.manager.poll(target, now, wake, tx, visible, access);
        changed |= self.visibility.poll(target, wake);
        changed |= self.websearch.borrow_mut().poll(target, wake);
        if self.websearch.borrow_mut().take_wipe_key() {
            self.websearch_key = TextEdit::new("");
        }
        changed |= self.images.borrow_mut().poll(target, wake);
        changed
    }

    pub fn toggle(&mut self) {
        self.manager.toggle();
    }

    pub fn suspend(&mut self) {
        self.manager.suspend();
        self.visibility.suspend();
        let _ = self.websearch.borrow_mut().suspend();
        let _ = self.images.borrow_mut().suspend();
        self.cancel_websearch_key();
    }

    pub(super) fn poll_hidden(
        &mut self,
        target: Option<&Target>,
        wake: Option<&rune::Waker>,
    ) -> bool {
        let mut changed = self.manager.cancel_on_hide();
        if self.visibility.is_open() {
            self.visibility.close();
            changed = true;
        }
        changed |= self.websearch.borrow_mut().suspend();
        changed |= self.images.borrow_mut().suspend();
        changed |= self.cancel_websearch_key();
        changed |= self.visibility.poll(target, wake);
        changed
    }

    pub fn cancel_websearch_key(&mut self) -> bool {
        let changed = self.websearch.borrow_mut().cancel_key_entry();
        let had_key = !self.websearch_key.text.is_empty();
        if changed || had_key {
            self.websearch_key = TextEdit::new("");
        }
        changed || had_key
    }

    #[cfg(any(target_arch = "wasm32", mobile, test))]
    pub fn websearch_target_current(&self, target: &Target) -> bool {
        self.websearch.borrow().matches_scope(target)
    }

    pub fn dismiss_modal(&mut self, tx: &mut rune::Tx) -> bool {
        if self.manager.dismiss_modal(tx) {
            return true;
        }
        if self.visibility.is_open() {
            self.visibility.close();
            return true;
        }
        false
    }

    #[cfg(test)]
    pub(super) fn models_expanded(&self) -> bool {
        self.manager.expanded
    }

    #[cfg(test)]
    pub(super) fn models_settled(&self) -> bool {
        self.manager.settled()
    }
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(super) fn view(s: &Window, available: bool, layers: &mut Vec<El>) -> El {
    content(
        &s.providers,
        available,
        layers,
        |s: &mut Window| &mut *s.providers,
        Some(|_| true),
    )
}

pub(super) fn content<S: 'static>(
    catalog: &Catalog,
    available: bool,
    layers: &mut Vec<El>,
    access: fn(&mut S) -> &mut Catalog,
    permit_key: Option<fn(&S) -> bool>,
) -> El {
    col()
        .full_width()
        .separate(Space::Md)
        .child(manager::Manager::view(catalog, available, layers, access))
        .child(websearch::view::<S>(
            &catalog.websearch,
            available,
            permit_key.map(|permit| websearch::KeyField {
                value: &catalog.websearch_key,
                access,
                permit,
            }),
            layers,
        ))
        .child(images::view::<S>(&catalog.images, available, layers))
}
