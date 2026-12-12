use super::{Preferences, SharedSideCars, SideCarsSection};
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
        if self.busy() || prefs.managed_sidecars().mutation_blocked() {
            self.server.dismiss_picker();
            return;
        }
        if self.server.preselect(prefs, target) {
            prefs.managed_sidecars_mut().take_pending_open();
            self.reset_form();
            self.close();
            prefs.sidecar_destination = None;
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
            && !prefs.managed_sidecars().mutation_blocked()
            && let Some(target) = prefs.sidecar_request.take()
        {
            self.choose(prefs, target);
            changed = true;
        }
        let wake = prefs
            .window_wake
            .clone()
            .or_else(|| prefs.main_wake.clone());
        if active || self.busy() || prefs.managed_sidecars().mutation_blocked() {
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
                prefs.sidecar_destination =
                    backend
                        .zip(self.server.profile())
                        .map(|(backend, profile)| {
                            Box::new(Destination {
                                backend: backend.clone(),
                                profile: profile.clone(),
                                cache: Default::default(),
                            })
                        });
                self.reset_form();
                self.action_error = None;
                changed = true;
            }
        }
        if let Some(remote) = &mut prefs.sidecar_destination {
            if active
                && remote.backend.client.supports("sidecars")
                && let Some(wake) = wake
            {
                if self.watch.is_none() {
                    let (watch, task) =
                        PreferencesWatch::task(remote.backend.clone(), None, wake.clone());
                    self.watch = Some(watch);
                    crate::platform::spawn(task);
                    // The catalogue can outlive its subscription while Settings is closed.
                    changed |= remote
                        .cache
                        .ensure_loaded(Some(&remote.backend), Some(&wake), true);
                }
                if let Some(watch) = &self.watch {
                    let (reconnected, events) = watch.take_sidecars();
                    for event in events {
                        changed |= remote.cache.apply_event(event);
                    }
                    if reconnected | watch.take_server_changed() {
                        changed |=
                            remote
                                .cache
                                .ensure_loaded(Some(&remote.backend), Some(&wake), true);
                    }
                }
            }
            changed |= remote.cache.poll(Some(&remote.backend));
        }
        let ready = self.server.is_local() || prefs.sidecar_destination.is_some();
        changed | self.poll(prefs, active && ready)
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
        let content = if local && prefs.sidecar_destination.is_some() {
            rune_theme_codenomad::loading::card(t("sidecars.picker.loading"))
        } else if !local && self.server.backend().is_none() {
            self.server.status_card_view(&prefs, access)
        } else if !local && prefs.managed_backend().is_none() {
            rune_theme_codenomad::feedback::inline_error(t("remoteRestore.refused"))
        } else {
            self.view(
                shared,
                local && local_request,
                !local || sidecars_allowed,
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
