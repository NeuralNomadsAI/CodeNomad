use super::{Preferences, ReconcileState, SharedSideCars, SideCarsSection};
use crate::{
    backend::Backend,
    settings::opencode::remote::{ServerPicker, ServersSupport, State, Target},
    strings::t,
};
use codenomad_client::settings::PreferencesWatch;
use codenomad_client::settings::servers::{RemoteServerProfile, same_destination};
use rune::{El, col};
use rune_theme_codenomad::{Space, layout::Layout};
use std::{cell::RefCell, rc::Rc};

/// Keep the host's catalogue live for its own tabs while Settings manages another server.
pub(in crate::settings) struct Destination {
    profile: RemoteServerProfile,
    backend: Backend,
    cache: SharedSideCars,
}

impl Preferences {
    // Keep only the write receipt, never the old connection or its list. Sequence numbers
    // belong to the old cache, so the next admission must start a fresh read.
    pub(in crate::settings) fn park_sidecar_destination(&mut self) {
        if let Some(mut destination) = self.sidecar_destination.take()
            && let Some(mut write) = destination.cache.uncertain.take()
        {
            write.reconcile = ReconcileState::PendingStart;
            self.parked_sidecar_writes.push(write);
        }
    }

    fn admit_sidecars(&mut self, backend: &Backend, profile: &RemoteServerProfile) {
        let mut cache = SharedSideCars::default();
        if let Some(index) = self.parked_sidecar_writes.iter().position(|write| {
            write.binding_epoch == self.binding_epoch() && write.owner.same_backend_server(backend)
        }) {
            cache.uncertain = Some(self.parked_sidecar_writes.swap_remove(index));
        }
        self.sidecar_destination = Some(Box::new(Destination {
            backend: backend.clone(),
            profile: profile.clone(),
            cache,
        }));
    }

    #[cfg(any(mobile, test))]
    pub(in crate::settings) fn sidecar_warning_pending(&self) -> bool {
        self.sidecars.has_unacknowledged_unconfirmed()
            || self
                .sidecar_destination
                .as_ref()
                .is_some_and(|d| d.cache.has_unacknowledged_unconfirmed())
            || self
                .parked_sidecar_writes
                .iter()
                .any(|write| !write.close_warning_acknowledged)
    }

    #[cfg(any(mobile, test))]
    pub(in crate::settings) fn acknowledge_sidecar_writes(&mut self) {
        self.sidecars.acknowledge_close_warning();
        if let Some(remote) = &mut self.sidecar_destination {
            remote.cache.acknowledge_close_warning();
        }
        for write in &mut self.parked_sidecar_writes {
            write.close_warning_acknowledged = true;
        }
    }

    pub(in crate::settings) fn managed_backend(&self) -> Option<&Backend> {
        let Some(remote) = &self.sidecar_destination else {
            return self.sidecars_backend();
        };
        (self.multi_backend()
            && !self.authentication_required()
            && remote.backend.client.supports("sidecars")
            && self
                .remote_servers()
                .iter()
                .any(|p| same_destination(p, &remote.profile)))
        .then_some(&remote.backend)
    }

    pub(in crate::settings) fn managed_sidecars(&self) -> &SharedSideCars {
        self.sidecar_destination
            .as_ref()
            .map_or(&self.sidecars, |d| &d.cache)
    }

    pub(in crate::settings) fn managed_sidecars_mut(&mut self) -> &mut SharedSideCars {
        self.sidecar_destination
            .as_mut()
            .map_or(&mut self.sidecars, |d| &mut d.cache)
    }
}

impl ServerPicker for SideCarsSection {
    const KEY: &'static str = "sidecars-server";

    fn picker(&mut self) -> &mut State {
        &mut self.server
    }

    fn choose(&mut self, prefs: &mut Preferences, target: Target) {
        if self.busy() || prefs.managed_sidecars().settings_mutation_active.get() {
            self.server.dismiss_picker();
            return;
        }
        if self.server.preselect(prefs, target) {
            prefs.managed_sidecars_mut().take_pending_open();
            self.reset_form();
            self.close();
            prefs.park_sidecar_destination();
        }
    }

    fn retry(&mut self) {
        self.watch = None;
        self.server.retry();
    }
}

impl SideCarsSection {
    pub(in crate::settings) fn dismiss_picker(&mut self) -> bool {
        self.server.dismiss_picker()
    }

    pub(in crate::settings) fn poll_target(
        &mut self,
        prefs: &mut Preferences,
        support: ServersSupport,
        active: bool,
    ) -> bool {
        let mut changed = false;
        if self
            .watch
            .as_ref()
            .is_some_and(|watch| watch.take_authentication_required())
        {
            self.watch = None;
            changed |= self.server.note_failure(
                codenomad_client::settings::servers::RemoteAdmissionError::Unauthorized,
            );
        }
        if active
            && !self.busy()
            && !prefs.managed_sidecars().settings_mutation_active.get()
            && let Some(target) = prefs.sidecar_request.take()
        {
            self.choose(prefs, target);
            changed = true;
        }
        let wake = prefs
            .window_wake
            .clone()
            .or_else(|| prefs.main_wake.clone());
        if !self.busy() && (active || prefs.managed_sidecars().mutation_blocked()) {
            if let Some(wake) = &wake {
                changed |= self.server.sync(prefs, support, wake);
            }
            let backend = self.server.backend();
            if backend.map(|b| &b.client_id)
                != prefs
                    .sidecar_destination
                    .as_ref()
                    .map(|d| &d.backend.client_id)
            {
                self.watch = None;
                prefs.park_sidecar_destination();
                if let Some((backend, profile)) = backend.zip(self.server.profile()) {
                    prefs.admit_sidecars(backend, profile);
                }
                self.reset_form();
                self.action_error = None;
                changed = true;
            }
        }
        if let Some(remote) = &mut prefs.sidecar_destination {
            let mut refresh = false;
            if active
                && remote.backend.client.supports("sidecars")
                && let Some(wake) = &wake
            {
                if self.watch.is_none() {
                    let (watch, task) =
                        PreferencesWatch::task(remote.backend.clone(), None, wake.clone());
                    self.watch = Some(watch);
                    crate::platform::spawn(task);
                    // The catalogue can outlive its subscription while Settings is closed.
                    refresh = true;
                }
                if let Some(watch) = &self.watch {
                    let (reconnected, events) = watch.take_sidecars();
                    for event in events {
                        changed |= remote.cache.apply_event(event);
                    }
                    refresh |= reconnected | watch.take_server_changed();
                }
            }
            changed |= remote.cache.poll(Some(&remote.backend));
            // The previous stream can finish closing after the replacement read started.
            if active && (refresh || remote.cache.stale_for(&remote.backend)) {
                changed |= remote
                    .cache
                    .ensure_loaded(Some(&remote.backend), wake.as_ref(), true);
            }
        }
        let host_visible = active && self.server.is_local() && prefs.sidecar_destination.is_none();
        if host_visible && !self.host_visible {
            let backend = prefs.sidecars_backend().cloned();
            changed |= prefs
                .sidecars
                .ensure_loaded(backend.as_ref(), wake.as_ref(), true);
        }
        self.host_visible = host_visible;
        if !self.server.is_local() && prefs.sidecar_destination.is_none() {
            return changed | (self.busy() && self.poll(prefs, false));
        }
        changed | self.poll(prefs, active)
    }

    pub(in crate::settings) fn target_view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        support: ServersSupport,
        layers: &mut Vec<El>,
        local_request: bool,
        sidecars_allowed: bool,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        let prefs = shared.borrow();
        let picker = self
            .server
            .selector_view(&prefs, support, shared, layers, access);
        let local = self.server.is_local();
        let content = if self.server.backend().map(|b| &b.client_id)
            != prefs
                .sidecar_destination
                .as_ref()
                .map(|d| &d.backend.client_id)
        {
            rune_theme_codenomad::loading::card(t("sidecars.picker.loading"))
        } else if !local && self.server.backend().is_none() {
            self.server.status_card_view(&prefs, access)
        } else if !local && prefs.managed_backend().is_none() {
            rune_theme_codenomad::feedback::inline_error(t("remoteRestore.refused"))
        } else {
            self.view(
                shared,
                local && local_request,
                local && sidecars_allowed,
                access,
            )
        };
        col()
            .full_width()
            .separate(Space::Md)
            .children(picker)
            .child(content)
    }
}
