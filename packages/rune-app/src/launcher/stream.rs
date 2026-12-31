use super::{Launcher, disconnected};
use crate::State;
use codenomad_client::bounded;
use rune::Tx;
use std::collections::HashSet;

const MAX_RECONCILE_ATTEMPTS: usize = 5;

pub(super) fn spawn_detached_reconcile(l: &mut Launcher, generation: u64) {
    spawn_detached_reconcile_with(l, generation, HashSet::new());
}

pub(super) fn spawn_detached_reconcile_with(
    l: &mut Launcher,
    generation: u64,
    opened_after: HashSet<String>,
) {
    let Some(backend) = l.connection.clone() else {
        return;
    };
    let (out, input) = bounded(1);
    l.detached_reconcile = Some((generation, opened_after, input));
    l.detached_reconcile_trailing = false;
    l.failed_detached_workspaces.clear();
    let wake = l.wake.clone();
    crate::platform::spawn(async move {
        let mut delay_ms = 1_000u64;
        for attempt in 0..MAX_RECONCILE_ATTEMPTS {
            match codenomad_client::runtime::until_closed(&out, backend.projects()).await {
                None => return,
                Some(Ok(projects)) => {
                    let _ = out.send(Some(projects)).await;
                    wake();
                    return;
                }
                Some(Err(_)) => {
                    if attempt + 1 == MAX_RECONCILE_ATTEMPTS {
                        let _ = out.send(None).await;
                        wake();
                        return;
                    }
                    if codenomad_client::runtime::until_closed(
                        &out,
                        crate::platform::sleep(std::time::Duration::from_millis(delay_ms)),
                    )
                    .await
                    .is_none()
                    {
                        return;
                    }
                    delay_ms = (delay_ms * 2).min(8_000);
                }
            }
        }
    });
}

impl Launcher {
    #[cfg(test)]
    pub(crate) fn workspace_stream_online(&self) -> bool {
        self.detached_reconcile.is_none()
            && self.failed_detached_workspaces.is_empty()
            && (self.catalogue_watch.is_none()
                || self.workspace_stream_generation == 0
                || self.workspace_stream_generation % 2 == 1)
    }
    pub(crate) fn workspace_stream_online_for(&self, workspace_id: &str) -> bool {
        self.detached_reconcile.is_none()
            && !self.failed_detached_workspaces.contains(workspace_id)
            && (self.catalogue_watch.is_none()
                || self.workspace_stream_generation == 0
                || self.workspace_stream_generation % 2 == 1)
    }

    pub(crate) fn can_retry_detached_workspace(&self, s: &State, workspace_id: &str) -> bool {
        crate::workspace::has_detached_panels(s)
            && self.failed_detached_workspaces.contains(workspace_id)
            && self.detached_reconcile.is_none()
            && !self.authentication_required
            && self.workspace_stream_generation % 2 == 1
    }

    pub(crate) fn retry_detached_reconcile_when(&mut self, has_detached_panels: bool) {
        if has_detached_panels
            && !self.failed_detached_workspaces.is_empty()
            && self.detached_reconcile.is_none()
            && !self.authentication_required
            && self.workspace_stream_generation % 2 == 1
        {
            let generation = self.workspace_stream_generation;
            spawn_detached_reconcile(self, generation);
        }
    }
}

pub(crate) fn retry_detached_reconcile(s: &mut State) {
    let has_detached = crate::workspace::has_detached_panels(s);
    if let Some(l) = s.screen.launcher_mut() {
        l.retry_detached_reconcile_when(has_detached);
    }
}

pub(super) fn poll_catalogue_stream(s: &mut State, tx: &mut Tx) -> bool {
    let stream_update = s.screen.launcher_mut().and_then(|l| {
        let watch = l.catalogue_watch.as_ref()?;
        let unauthorized = watch.take_authentication_required();
        let disconnected = watch.take_disconnect();
        let (generation, overflow, events) = watch.take_workspace_events();
        let temporary_folders = watch.take_temporary_folders();
        let previous = l.workspace_stream_generation;
        l.workspace_stream_generation = generation;
        let expired = unauthorized.then(|| l.connection.clone()).flatten();
        Some((
            previous,
            generation,
            overflow,
            disconnected,
            events,
            temporary_folders,
            expired,
        ))
    });
    let mut relayed = false;
    if let Some((
        previous,
        generation,
        overflow,
        disconnected,
        events,
        temporary_folders,
        expired,
    )) = stream_update
    {
        let mut stopped = Vec::new();
        let mut stopped_ids = HashSet::new();
        let mut other = Vec::new();
        for event in events {
            if let codenomad_client::transport::WorkspaceEvent::Stopped { workspace_id, .. } =
                &event
            {
                stopped_ids.insert(workspace_id.clone());
                stopped.push(event);
            } else {
                other.push(event);
            }
        }
        if !stopped_ids.is_empty() {
            other.retain(|event| {
                crate::workspace::event_workspace_id(event)
                    .is_none_or(|id| !stopped_ids.contains(id))
            });
        }
        if (s.incoming.is_none() && generation % 2 == 1 && (generation != previous || overflow)
            || other.contains(&codenomad_client::transport::WorkspaceEvent::PanelScriptsChanged))
            && let Some(connection) = s.screen.launcher().and_then(|l| l.connection.as_ref())
        {
            s.panel_scripts.revalidate_from(connection);
        }
        if s.incoming.is_none()
            && let Some(connection) = s.screen.launcher().and_then(|l| l.connection.as_ref())
        {
            for event in &other {
                if let codenomad_client::transport::WorkspaceEvent::PanelPluginDataChanged {
                    id,
                    plugin_id,
                    scope,
                    session_id,
                } = event
                {
                    s.panel_scripts.plugin_data_changed_from(
                        connection,
                        id.as_deref(),
                        plugin_id,
                        scope,
                        session_id.as_deref(),
                    );
                    relayed = true;
                } else if let codenomad_client::transport::WorkspaceEvent::PanelNotesChanged { id } =
                    event
                    && let crate::Screen::Launcher(launcher) = &s.screen
                    && let Some(project) = launcher.project_backend()
                {
                    s.panel_scripts.attach(Some(&project));
                    s.panel_scripts.notes_changed(id);
                    relayed = true;
                } else if matches!(
                    event,
                    codenomad_client::transport::WorkspaceEvent::AgentsChanged
                ) && s.no_session_composer_active()
                {
                    s.composer.agents_refresh.changed();
                } else if matches!(
                    event,
                    codenomad_client::transport::WorkspaceEvent::ProvidersChanged { .. }
                ) && s.no_session_composer_active()
                {
                    s.composer.agents_refresh.models_changed();
                }
            }
        }
        if overflow
            && let Some(l) = s.screen.launcher_mut()
            && l.pending
        {
            l.stopped_during_pending_overflow = true;
        }
        if !stopped.is_empty() {
            if let Some(l) = s.screen.launcher_mut() {
                for event in &stopped {
                    if let codenomad_client::transport::WorkspaceEvent::Stopped {
                        workspace_id,
                        deleted,
                        temporary_retained,
                    } = event
                    {
                        l.closed_projects.insert(workspace_id.clone());
                        if l.pending {
                            if l.stopped_during_pending.len() < 128
                                || l.stopped_during_pending.contains_key(workspace_id)
                            {
                                l.stopped_during_pending
                                    .insert(workspace_id.clone(), (*deleted, *temporary_retained));
                            } else {
                                l.stopped_during_pending_overflow = true;
                            }
                        }
                        if let Some((_, opened_after, _)) = &mut l.detached_reconcile {
                            opened_after.remove(workspace_id);
                        }
                    }
                }
            }
            for event in &stopped {
                if let codenomad_client::transport::WorkspaceEvent::Stopped {
                    workspace_id,
                    deleted,
                    temporary_retained,
                } = event
                {
                    let active_non_temp = if !s.launcher_replaces_project() {
                        s.screen
                            .launcher()
                            .and_then(|l| l.project.as_ref())
                            .filter(|p| p.id == *workspace_id && !p.temporary)
                            .map(|p| {
                                (
                                    p.path.clone(),
                                    crate::workspace::open_tab_for_workspace_or_unbound_folder(
                                        s,
                                        workspace_id,
                                        Some(&p.path),
                                    ),
                                )
                            })
                    } else {
                        None
                    };
                    relayed |= crate::workspace::detach_stopped_temporary(
                        s,
                        workspace_id,
                        *deleted,
                        *temporary_retained,
                        tx,
                    );
                    if let Some((folder, tab_key)) = active_non_temp {
                        disconnected::show(
                            s,
                            workspace_id.clone(),
                            tab_key,
                            Some(folder),
                            None,
                            tx,
                        );
                        relayed = true;
                    }
                }
            }
            relayed |= crate::workspace::deliver_detached_events(s, &stopped);
        }
        #[cfg(target_arch = "wasm32")]
        let relayed_server = s
            .screen
            .launcher()
            .is_some_and(|l| l.saved_server.is_some());
        let reconnected_or_overflow = generation % 2 == 1 && (generation != previous || overflow);
        if reconnected_or_overflow && s.agent.is_none() && s.no_session_composer_active() {
            let wake = s.wake.clone();
            s.composer.pre_session.on_reconnect(wake);
        }
        if (reconnected_or_overflow
            || other.contains(&codenomad_client::transport::WorkspaceEvent::DeviceRequestsChanged))
            && let Some(backend) = s.screen.launcher().and_then(|l| l.connection.as_ref())
        {
            crate::settings::invalidate_device_requests(s, backend);
        }
        if (reconnected_or_overflow
            || other.contains(&codenomad_client::transport::WorkspaceEvent::TelegramStatusUpdated))
            && let Some(backend) = s.screen.launcher().and_then(|l| l.connection.as_ref())
        {
            crate::settings::invalidate_telegram_status(s, backend);
        }
        if (reconnected_or_overflow
            || other.contains(&codenomad_client::transport::WorkspaceEvent::DiscordStatusUpdated))
            && let Some(backend) = s.screen.launcher().and_then(|l| l.connection.as_ref())
        {
            crate::settings::invalidate_discord_status(s, backend);
        }
        if (reconnected_or_overflow
            || other.contains(&codenomad_client::transport::WorkspaceEvent::SlackStatusUpdated))
            && let Some(backend) = s.screen.launcher().and_then(|l| l.connection.as_ref())
        {
            crate::settings::invalidate_slack_status(s, backend);
        }
        if let Some(backend) = s.screen.launcher().and_then(|l| l.connection.as_ref()) {
            if reconnected_or_overflow {
                crate::settings::invalidate_direct_all(s, backend);
            } else {
                for ev in &other {
                    if let codenomad_client::transport::WorkspaceEvent::DirectThreadUpdated {
                        thread_id,
                        ..
                    } = ev
                    {
                        crate::settings::invalidate_direct_thread(s, backend, thread_id);
                    }
                }
            }
        }
        if let Some(folders) = temporary_folders {
            s.temporary.bump_reconcile_epoch();
            relayed |= crate::workspace::reconcile_temporary_folders(s, &folders);
        }
        #[cfg(target_arch = "wasm32")]
        if disconnected && !relayed_server && !crate::platform::pairing::required(s) {
            crate::platform::pairing::observe(s);
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = disconnected;
        let mut start_reconcile = None;
        let mut overflow_reconcile = false;
        let mut reconcile_temporary = false;
        if generation != previous {
            if generation > 0 && generation % 2 == 0 {
                if let Some(l) = s.screen.launcher_mut() {
                    l.detached_reconcile = None;
                    l.detached_reconcile_trailing = false;
                    l.failed_detached_workspaces.clear();
                }
                relayed |= crate::workspace::set_detached_online(s, false);
            } else if generation % 2 == 1 {
                reconcile_temporary = true;
                #[cfg(target_arch = "wasm32")]
                crate::platform::pairing::observe_launcher_authenticated(s, generation);
                relayed |= crate::workspace::set_detached_online(s, false);
                if crate::workspace::has_detached_panels(s) {
                    start_reconcile = Some(generation);
                }
            }
        } else if overflow && generation % 2 == 1 {
            reconcile_temporary = true;
            relayed |= crate::workspace::set_detached_online(s, false);
            if crate::workspace::has_detached_panels(s) {
                start_reconcile = Some(generation);
                overflow_reconcile = true;
            }
        }
        // A saved server may have restarted while its stream was away or another server was shown.
        #[cfg(not(target_arch = "wasm32"))]
        if generation != previous && generation % 2 == 1 {
            let server = s.screen.launcher().and_then(|l| l.saved_server.as_ref());
            if let Some(id) = server.map(|server| server.profile.id.clone()) {
                let ids = crate::workspace::server_project_ids(s, Some(&id));
                if !ids.is_empty()
                    && let Some(l) = s.screen.launcher_mut()
                {
                    l.unconfirmed_projects = ids;
                    l.projects_refresh = None;
                    super::connection::refresh_with_attempts(l, 5);
                }
            }
        }
        if reconcile_temporary {
            let reconcile = s.temporary.trigger_reconnect_reconcile_fn();
            reconcile(s);
        }
        if let Some(reconcile_generation) = start_reconcile
            && crate::workspace::has_detached_panels(s)
            && let Some(l) = s.screen.launcher_mut()
            && !l.authentication_required
        {
            if overflow_reconcile
                && l.detached_reconcile
                    .as_ref()
                    .is_some_and(|(active_gen, _, _)| *active_gen == reconcile_generation)
            {
                l.detached_reconcile_trailing = true;
            } else {
                spawn_detached_reconcile(l, reconcile_generation);
            }
        }
        if !other.is_empty() {
            relayed |= crate::workspace::deliver_detached_events(s, &other);
        }
        if let Some(expired) = expired {
            relayed |= crate::settings::authentication_required(s, &expired);
        }
    }
    let cancel_reconcile = s.screen.launcher().and_then(|l| {
        let (_, opened_after, _) = l.detached_reconcile.as_ref()?;
        if l.authentication_required {
            Some(false)
        } else if !l.detached_reconcile_trailing
            && !crate::workspace::has_unopened_detached_panels(s, opened_after)
        {
            Some(!opened_after.is_empty())
        } else {
            None
        }
    });
    if let Some(bring_opened_online) = cancel_reconcile {
        if let Some(l) = s.screen.launcher_mut() {
            l.detached_reconcile = None;
            l.detached_reconcile_trailing = false;
        }
        if bring_opened_online {
            relayed |= crate::workspace::set_detached_online(s, true);
        }
    }
    let reconciled = s.screen.launcher_mut().and_then(|l| {
        let (reconcile_generation, _, rx) = l.detached_reconcile.as_ref()?;
        let result = rx.try_recv().ok()?;
        let current = l.workspace_stream_generation;
        let reconcile_generation = *reconcile_generation;
        let trailing = std::mem::take(&mut l.detached_reconcile_trailing);
        let opened_after = l
            .detached_reconcile
            .take()
            .map(|(_, opened_after, _)| opened_after)?;
        (reconcile_generation == current).then_some((current, trailing, opened_after, result))
    });
    if let Some((current, trailing, opened_after, result)) = reconciled {
        if trailing {
            if let Some(projects) = &result {
                let mut live: HashSet<&str> = projects.iter().map(|p| p.id.as_str()).collect();
                for id in &opened_after {
                    live.insert(id.as_str());
                }
                relayed |= crate::workspace::stop_unlisted_detached(s, &live);
            }
            if crate::workspace::has_detached_panels(s)
                && let Some(l) = s.screen.launcher_mut()
                && !l.authentication_required
            {
                spawn_detached_reconcile(l, current);
            }
        } else {
            match result {
                Some(projects) => {
                    let live: HashSet<&str> = projects.iter().map(|p| p.id.as_str()).collect();
                    relayed |=
                        crate::workspace::reconcile_detached_online(s, &opened_after, Some(&live));
                }
                None => {
                    let failed: HashSet<String> = crate::workspace::detached_workspace_ids(s)
                        .into_iter()
                        .filter(|id| !opened_after.contains(id))
                        .collect();
                    if let Some(l) = s.screen.launcher_mut() {
                        l.failed_detached_workspaces.extend(failed);
                    }
                    if !opened_after.is_empty() {
                        relayed |=
                            crate::workspace::reconcile_detached_online(s, &opened_after, None);
                    }
                }
            }
        }
    }
    if s.screen
        .launcher()
        .is_some_and(|l| !l.failed_detached_workspaces.is_empty())
    {
        let active_detached = crate::workspace::detached_workspace_ids(s);
        if let Some(l) = s.screen.launcher_mut() {
            l.failed_detached_workspaces
                .retain(|id| active_detached.contains(id));
        }
    }
    relayed
}
