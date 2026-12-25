use crate::State;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostKind {
    Paired,
    Remote,
    Local,
}

impl HostKind {
    pub(crate) fn classify(
        host: Option<&crate::backend::Backend>,
        local_request: Option<bool>,
    ) -> Self {
        if host.is_some_and(|backend| backend.client.is_paired_device()) {
            Self::Paired
        } else if match local_request {
            Some(local) => !local,
            None => host.is_some_and(|backend| {
                !codenomad_client::http::is_loopback_http_url(&backend.base)
            }),
        } {
            Self::Remote
        } else {
            Self::Local
        }
    }

    pub(crate) fn label(self) -> &'static str {
        crate::strings::t(match self {
            Self::Paired => "folderSelection.browseMenu.pairedComputer",
            Self::Remote => "folderSelection.browseMenu.remoteComputer",
            Self::Local => "folderSelection.browseMenu.thisComputer",
        })
    }
}

impl super::Preferences {
    fn provider_relayed(&self) -> bool {
        self.provider_target
            .as_ref()
            .is_some_and(|target| target.backend().client.relayed())
    }

    pub(super) fn show_memory(&mut self, general: bool) {
        self.memory.show(general && !self.provider_relayed());
    }

    pub(super) fn restore_general_memory(&mut self) -> bool {
        if self.provider_relayed() || self.memory.visible {
            return false;
        }
        self.memory.show(true);
        true
    }
}

fn active_stream_matches_backend(s: &State, backend: &crate::backend::Backend) -> bool {
    let active_binding = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.active_binding())
        .or_else(|| s.screen.launcher().and_then(|l| l.connection.as_ref()));
    match active_binding {
        Some(binding) => binding.client.same_connection(&backend.client),
        None => s.screen.launcher().is_none(),
    }
}

pub(in crate::settings) fn has_conversation_stream_for(
    s: &State,
    backend: &crate::backend::Backend,
) -> bool {
    (s.incoming
        .as_ref()
        .is_some_and(|incoming| !incoming.is_closed())
        && active_stream_matches_backend(s, backend))
        || s.workspace
            .as_ref()
            .is_some_and(|ui| ui.has_cached_conversation_stream_for(backend))
}

pub(in crate::settings) fn conversation_stream_clients_for(
    s: &State,
    backend: &crate::backend::Backend,
) -> Vec<(String, bool)> {
    let mut clients = Vec::new();
    if s.incoming
        .as_ref()
        .is_some_and(|incoming| !incoming.is_closed())
        && active_stream_matches_backend(s, backend)
        && let Some(id) = &s.conversation_client_id
    {
        clients.push((id.clone(), s.conversation_stream_connected));
    }
    if let Some(ui) = &s.workspace {
        ui.collect_cached_conversation_stream_clients_for(backend, &mut clients);
    }
    clients
}

pub(crate) fn connected(s: &mut State, backend: &crate::backend::Backend) {
    let mut prefs = s.settings.shared.borrow_mut();
    if s.screen.launcher().is_none() {
        prefs.bind(Some(backend.clone()));
    }
    let clients = prefs
        .backend
        .as_ref()
        .map(|b| conversation_stream_clients_for(s, b))
        .unwrap_or_default();
    prefs.observe_conversation_clients(&clients);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn rebind_home_server(s: &mut State, backend: &crate::backend::Backend) {
    let clients = conversation_stream_clients_for(s, backend);
    let mut prefs = s.settings.shared.borrow_mut();
    prefs.own_server = true;
    prefs.bind(Some(backend.clone()));
    prefs.observe_conversation_clients(&clients);
}

pub(crate) fn tab_activated(s: &State) {
    let mut prefs = s.settings.shared.borrow_mut();
    let clients = prefs
        .backend
        .as_ref()
        .map(|b| conversation_stream_clients_for(s, b))
        .unwrap_or_default();
    prefs.observe_conversation_clients(&clients);
    prefs.revalidate_transport();
}

pub(crate) fn bound_backend(s: &State) -> Option<crate::backend::Backend> {
    s.settings.shared.borrow().backend.clone()
}

pub(crate) fn notification_source(s: &State) -> Option<crate::backend::Backend> {
    s.screen
        .launcher()
        .and_then(|launcher| launcher.connection.clone())
        .or_else(|| bound_backend(s))
}

pub(crate) fn stop_before_conversation(
    s: &State,
    target: Option<&crate::backend::Backend>,
) -> Option<codenomad_client::Receiver<()>> {
    let mut prefs = s.settings.shared.borrow_mut();
    if target.is_none_or(|backend| {
        prefs
            .backend
            .as_ref()
            .is_some_and(|bound| bound.client.same_connection(&backend.client))
    }) {
        prefs.stop_before_conversation()
    } else {
        None
    }
}

pub(crate) fn conversation_authentication(
    s: &mut State,
    auth: codenomad_client::transport::Authentication,
) -> bool {
    if !authentication_required(s, &auth.backend) {
        return false;
    }
    s.commands = None;
    s.paging = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let expire = s.settings.hooks.expire_direct_authentication;
        expire(s, auth);
    }
    true
}

pub(crate) fn authentication_required(s: &mut State, expired: &crate::backend::Backend) -> bool {
    super::revoke_pictures_for_connection(s, &expired.client);
    let pin_mismatch = expired.client.tls_pin_mismatch();
    let mut prefs = s.settings.shared.borrow_mut();
    let current = match s.screen.launcher() {
        Some(launcher) => launcher.connection.as_ref(),
        None => prefs.backend.as_ref(),
    };
    if let Some(current) = current {
        if !current.client.same_connection(&expired.client) {
            return false;
        }
        if expired.client.relayed() {
            drop(prefs);
            s.session_snapshots.clear();
            if let Some(launcher) = s.screen.launcher_mut() {
                launcher.clear_pending_warm_preview(None);
                launcher.authentication_required = true;
                launcher.password_required = true;
                launcher.error = Some(if pin_mismatch {
                    "remoteBrowse.tlsPinMismatch"
                } else {
                    "remoteBrowse.connectionRequired"
                });
            }
            s.workspace_open.cancel();
            s.show_launcher();
            if let Some(ui) = &mut s.workspace {
                ui.suspend_missions();
            }
            return true;
        }
        if prefs
            .backend
            .as_ref()
            .is_some_and(|bound| bound.client.same_connection(&expired.client))
        {
            prefs.require_authentication();
        }
        let renewing = s.screen.launcher_mut().is_some_and(|launcher| {
            launcher.authentication_required = true;
            #[cfg(not(target_arch = "wasm32"))]
            if launcher.is_paired_session() {
                launcher.error = Some(launcher.paired_authentication_error(pin_mismatch));
            }
            !pin_mismatch && launcher.start_managed_renewal(expired)
        });
        drop(prefs);
        s.session_snapshots.clear();
        if let Some(launcher) = s.screen.launcher_mut() {
            launcher.clear_pending_warm_preview(None);
        }
        if renewing {
            // The same server's conversation stays on screen: so does what is open over it.
            s.phase = crate::Phase::Reconnecting;
            s.temporary.cancel_for_auth();
            s.blank_cleanup.cancel();
            s.workspace_open.cancel();
        } else {
            s.temporary.cancel_for_auth();
            s.blank_cleanup.cancel();
            s.workspace_open.cancel();
            s.show_launcher();
        }
        if let Some(ui) = &mut s.workspace {
            ui.suspend_missions();
        }
    }
    true
}

pub(crate) fn invalidate(s: &State, owner: codenomad_client::settings::Owner) {
    s.settings.shared.borrow_mut().invalidate_from_sse(owner);
}

pub(super) fn provider_stopped(s: &State, workspace: &str) {
    {
        let mut prefs = s.settings.shared.borrow_mut();
        prefs.set_native_stream_online(workspace, true);
        if prefs
            .provider_target
            .as_ref()
            .is_some_and(|target| target.is_workspace(workspace))
        {
            prefs.provider_target = None;
            prefs.missions.revoke_location();
            if let Some(wake) = &prefs.window_wake {
                wake();
            }
        }
    }
}

pub(super) fn provider_changed(s: &State, workspace: &str) {
    {
        if s.screen
            .launcher()
            .is_some_and(|l| l.catalogue_watch.is_some())
        {
            return;
        }
        let mut prefs = s.settings.shared.borrow_mut();
        if prefs
            .provider_target
            .as_mut()
            .is_some_and(|target| target.hint(workspace))
            && let Some(wake) = &prefs.window_wake
        {
            wake();
        }
    }
}

fn provider_session_moved(s: &State, workspace: &str, session: &str) {
    if s.screen
        .launcher()
        .is_some_and(|l| l.catalogue_watch.is_some())
    {
        return;
    }
    let mut prefs = s.settings.shared.borrow_mut();
    let mut moved = false;
    let changed = prefs.provider_target.as_mut().is_some_and(|target| {
        moved = target.session_moved(workspace, session);
        moved | target.integrations_hint(workspace, Some(session))
    });
    if moved {
        prefs.missions.revoke_location();
    }
    if changed && let Some(wake) = &prefs.window_wake {
        wake();
    }
}

fn direct_event_backend(s: &State, affects_preferences: bool) -> Option<crate::backend::Backend> {
    s.transcript_display
        .messages
        .backend()
        .cloned()
        .or_else(|| {
            affects_preferences
                .then(|| s.settings.shared.borrow().backend.clone())
                .flatten()
        })
}

#[cfg(test)]
pub(crate) fn connection_event(
    s: &State,
    event: &crate::transport::Event,
    affects_preferences: bool,
) {
    connection_event_with_peer(s, event, affects_preferences, false);
}

pub(crate) fn connection_event_with_peer(
    s: &State,
    event: &crate::transport::Event,
    affects_preferences: bool,
    other_same_backend_healthy: bool,
) {
    use codenomad_client::transport::{Event, WorkspaceEvent};
    match event {
        Event::Workspace(WorkspaceEvent::DeviceRequestsChanged) if affects_preferences => {
            s.settings.shared.borrow_mut().device_approval.invalidate();
        }
        Event::Workspace(WorkspaceEvent::TelegramStatusUpdated) if affects_preferences => {
            s.settings.shared.borrow_mut().invalidate_telegram();
        }
        Event::Workspace(WorkspaceEvent::DiscordStatusUpdated) if affects_preferences => {
            s.settings.shared.borrow_mut().invalidate_discord();
        }
        Event::Workspace(WorkspaceEvent::SlackStatusUpdated) if affects_preferences => {
            s.settings.shared.borrow_mut().invalidate_slack();
        }
        Event::Workspace(WorkspaceEvent::StatsChanged {
            workspace_id,
            urgent,
        }) => {
            if s.screen
                .launcher()
                .is_some_and(|l| l.catalogue_watch.is_some())
            {
                return;
            }
            let mut prefs = s.settings.shared.borrow_mut();
            if let Some(target) = prefs.provider_target.as_mut() {
                target.stats_hint(workspace_id, *urgent);
                if let Some(wake) = &prefs.window_wake {
                    wake();
                }
            }
        }
        Event::Workspace(WorkspaceEvent::MemoryChanged) => {
            s.settings.shared.borrow_mut().memory.invalidate();
        }
        Event::Workspace(WorkspaceEvent::DirectThreadUpdated { thread_id, .. }) => {
            if let Some(source) = direct_event_backend(s, affects_preferences) {
                s.settings
                    .shared
                    .borrow_mut()
                    .invalidate_direct_thread(&source, thread_id);
            }
        }
        Event::Workspace(WorkspaceEvent::ProvidersChanged { workspace_id }) => {
            provider_changed(s, workspace_id)
        }
        Event::Workspace(WorkspaceEvent::MissionCatalogChanged { workspace_id }) => {
            if s.screen
                .launcher()
                .is_some_and(|l| l.catalogue_watch.is_some())
            {
                return;
            }
            let mut prefs = s.settings.shared.borrow_mut();
            if prefs
                .provider_target
                .as_mut()
                .is_some_and(|target| target.mission_catalog_hint(workspace_id))
                && let Some(wake) = &prefs.window_wake
            {
                wake();
            }
        }
        Event::Workspace(WorkspaceEvent::NativeStreamStatus {
            workspace_id,
            connected,
        }) => {
            if s.screen
                .launcher()
                .is_some_and(|l| l.catalogue_watch.is_some())
            {
                let prefs = s.settings.shared.borrow();
                if prefs
                    .provider_target
                    .as_ref()
                    .is_some_and(|target| target.is_workspace(workspace_id))
                {
                    if !*connected {
                        prefs.missions.revoke_location();
                    }
                    if let Some(wake) = &prefs.window_wake {
                        wake();
                    }
                }
                return;
            }
            let mut prefs = s.settings.shared.borrow_mut();
            prefs.set_native_stream_online(workspace_id, *connected);
            if *connected {
                prefs.set_pending_native_outage(false);
                if affects_preferences {
                    prefs.revalidate_transport();
                    prefs.memory.transport(true);
                }
            } else if prefs
                .backend
                .as_ref()
                .is_some_and(|b| b.workspace == *workspace_id)
            {
                prefs.set_pending_native_outage(true);
            }
            let matched = prefs.provider_target.as_mut().is_some_and(|target| {
                if !target.is_workspace(workspace_id) {
                    return false;
                }
                if *connected && !target.host_online() {
                    target.transport(true);
                } else if !target.native_transport(*connected) {
                    target.invalidate_location();
                }
                true
            });
            if matched {
                if !*connected {
                    prefs.missions.revoke_location();
                }
                if let Some(wake) = &prefs.window_wake {
                    wake();
                }
            }
        }
        Event::Workspace(WorkspaceEvent::IntegrationsChanged {
            workspace_id,
            session_id,
            ..
        }) => {
            if s.screen
                .launcher()
                .is_some_and(|l| l.catalogue_watch.is_some())
            {
                return;
            }
            let mut prefs = s.settings.shared.borrow_mut();
            if prefs
                .provider_target
                .as_mut()
                .is_some_and(|target| target.integrations_hint(workspace_id, session_id.as_deref()))
                && let Some(wake) = &prefs.window_wake
            {
                wake();
            }
        }
        Event::Workspace(WorkspaceEvent::WorktreesChanged { workspace_id }) => {
            let prefs = s.settings.shared.borrow();
            if prefs
                .provider_target
                .as_ref()
                .is_some_and(|target| target.is_workspace(workspace_id))
                && let Some(wake) = &prefs.window_wake
            {
                wake();
            }
        }
        Event::Workspace(WorkspaceEvent::SessionMoved {
            workspace_id,
            session_id,
        }) => provider_session_moved(s, workspace_id, session_id),
        Event::Workspace(WorkspaceEvent::Stopped { workspace_id, .. }) => {
            provider_stopped(s, workspace_id)
        }
        Event::Reconnecting => {
            s.settings
                .shared
                .borrow_mut()
                .set_pending_native_outage(false);
        }
        Event::AgentHint(true) => {
            let direct_source = direct_event_backend(s, affects_preferences);
            let other_conv_healthy = other_same_backend_healthy
                || direct_source.as_ref().is_some_and(|source| {
                    conversation_stream_clients_for(s, source)
                        .iter()
                        .any(|(id, healthy)| {
                            *healthy && s.conversation_client_id.as_deref() != Some(id.as_str())
                        })
                });
            let catalogue_healthy = direct_source.as_ref().is_some_and(|source| {
                s.screen.launcher().is_some_and(|l| {
                    l.connection
                        .as_ref()
                        .is_some_and(|conn| conn.client.same_connection(&source.client))
                        && l.workspace_stream_generation % 2 == 1
                        && l.catalogue_watch.as_ref().is_some_and(|w| !w.is_offline())
                })
            });
            if affects_preferences {
                let mut prefs = s.settings.shared.borrow_mut();
                prefs.device_approval.invalidate();
                prefs.invalidate_telegram();
                prefs.invalidate_discord();
                prefs.invalidate_slack();
                if let Some(source) = direct_source.as_ref() {
                    let watch_healthy = prefs
                        .backend
                        .as_ref()
                        .is_some_and(|bound| bound.client.same_connection(&source.client))
                        && prefs.has_healthy_watch_stream();
                    if !other_conv_healthy && !watch_healthy && !catalogue_healthy {
                        prefs.invalidate_direct_all(source);
                    }
                }
                prefs.revalidate_transport();
                prefs.clear_native_stream_state();
                prefs.memory.transport(true);
                drop(prefs);
                provider_transport(s, true);
            } else if let Some(source) = direct_source.as_ref()
                && !other_conv_healthy
                && !catalogue_healthy
            {
                let mut prefs = s.settings.shared.borrow_mut();
                let watch_healthy = prefs
                    .backend
                    .as_ref()
                    .is_some_and(|bound| bound.client.same_connection(&source.client))
                    && prefs.has_healthy_watch_stream();
                if !watch_healthy {
                    prefs.invalidate_direct_all(source);
                }
            }
        }
        Event::Sync(_) | Event::ReaderSync { .. } | Event::GuardedReaderSync { .. }
            if affects_preferences && !s.conversation_stream_connected =>
        {
            s.settings.shared.borrow_mut().revalidate_transport();
        }
        Event::ConnectionLost => {
            if affects_preferences {
                s.settings.transcript_filters.close_preset_menu();
                if s.settings.shared.borrow_mut().take_pending_native_outage() {
                    return;
                }
                let other_healthy =
                    s.settings
                        .shared
                        .borrow()
                        .backend
                        .as_ref()
                        .is_some_and(|bound| {
                            conversation_stream_clients_for(s, bound)
                                .iter()
                                .any(|(id, healthy)| {
                                    *healthy
                                        && s.conversation_client_id.as_deref() != Some(id.as_str())
                                })
                        });
                let mut prefs = s.settings.shared.borrow_mut();
                let other_healthy = other_healthy || prefs.has_healthy_watch_stream();
                let repeated_outage = s
                    .conversation_client_id
                    .as_deref()
                    .is_some_and(|id| prefs.is_repeated_outage(id));
                if let Some(id) = s.conversation_client_id.as_deref() {
                    prefs.note_client_outage(id);
                }
                if !repeated_outage && !prefs.is_transport_lost() {
                    prefs.mark_transport_lost();
                }
                if other_healthy && prefs.is_transport_lost() {
                    prefs.revalidate_transport();
                }
                prefs.memory.transport(false);
                drop(prefs);
                provider_transport(s, false);
            }
        }
        _ => {}
    }
}

fn provider_transport(s: &State, online: bool) {
    if s.screen.launcher().is_some() {
        return;
    }
    let mut prefs = s.settings.shared.borrow_mut();
    if let Some(target) = &mut prefs.provider_target {
        target.transport(online);
        if online {
            target.native_transport(true);
        } else {
            prefs.missions.revoke_location();
        }
        if let Some(wake) = &prefs.window_wake {
            wake();
        }
    }
}
