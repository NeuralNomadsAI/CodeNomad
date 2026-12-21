use super::super::{Cache, Entry, State, Tab, event_workspace_id};
use super::invalidate_owned_directories;
use codenomad_client::transport::WorkspaceEvent;

fn catalogue_scope(s: &State) -> Option<(String, Option<String>)> {
    let launcher = s.screen.launcher()?;
    let selected = launcher.saved_server.as_ref()?;
    Some((selected.profile.id.clone(), launcher.server_id.clone()))
}

fn same_catalogue(entry: &Entry, scope: &Option<(String, Option<String>)>) -> bool {
    match (entry.selected_server.as_ref(), scope) {
        (None, None) => true,
        (Some(selected), Some((id, server))) => {
            &selected.profile.id == id
                && matches!(&entry.saved, Tab::Workspace(saved) if &saved.server_id == server)
        }
        _ => false,
    }
}

fn unbind_stopped_pictures(
    pictures: &mut crate::chat::Pictures,
    workspace_id: &str,
    connection: Option<&codenomad_client::http::Http>,
) -> bool {
    pictures.unbind_if(|bound| {
        bound.workspace == workspace_id
            && connection.is_none_or(|conn| bound.client.same_connection(conn))
    })
}

pub(crate) fn deliver_detached_events(s: &mut State, events: &[WorkspaceEvent]) -> bool {
    if events.is_empty() {
        return false;
    }
    let mut delivered = false;
    let active_detached = s.screen.is_launcher() && s.incoming.is_none();
    for event in events {
        if matches!(event, WorkspaceEvent::IntegrationCatalogChanged { .. }) {
            if active_detached {
                s.status_services.event(event);
                delivered = true;
            }
            continue;
        }
        if matches!(event, WorkspaceEvent::UiPreferencesChanged) {
            if active_detached
                && let Some(source) = s.screen.launcher().and_then(|l| l.connection.as_ref())
            {
                delivered |= crate::settings::invalidate_project_visibility(s, source);
            }
            if active_detached && s.git.owner.is_some() {
                crate::git::event(s, event);
                delivered = true;
            }
            if active_detached && let Some(files) = &mut s.files {
                files.event(event.clone());
                delivered = true;
            }
            continue;
        }
        let Some(target) = event_workspace_id(event) else {
            continue;
        };
        if matches!(
            event,
            WorkspaceEvent::WorktreesChanged { .. }
                | WorkspaceEvent::NativeStreamStatus {
                    connected: true,
                    ..
                }
        ) {
            delivered |= invalidate_owned_directories(s, target);
        }
        if active_detached || matches!(event, WorkspaceEvent::Stopped { .. }) {
            if s.git
                .owner
                .as_ref()
                .is_some_and(|git| git.workspace_id() == target)
            {
                if let WorkspaceEvent::NativeStreamStatus {
                    workspace_id,
                    connected: true,
                } = event
                {
                    crate::git::event(
                        s,
                        &WorkspaceEvent::WorktreesChanged {
                            workspace_id: workspace_id.clone(),
                        },
                    );
                    crate::workspace::hooks::on_worktrees_changed(s, workspace_id);
                    delivered = true;
                } else if !matches!(event, WorkspaceEvent::NativeStreamStatus { .. }) {
                    crate::git::event(s, event);
                    if let WorkspaceEvent::WorktreesChanged { workspace_id } = event {
                        crate::workspace::hooks::on_worktrees_changed(s, workspace_id);
                    }
                    delivered = true;
                }
            }
            if let Some(files) = &mut s.files
                && files.workspace_id() == target
            {
                files.event(event.clone());
                delivered = true;
            }
            if s.status_services.workspace_id() == Some(target) {
                s.status_services.event(event);
                delivered = true;
            }
            if let WorkspaceEvent::SessionGoalChanged {
                workspace_id,
                session_id,
                snapshot,
            } = event
                && let Some(ui) = &mut s.workspace
                && ui.entries[ui.active]
                    .project
                    .as_ref()
                    .is_some_and(|project| project.id == *workspace_id)
                && let Some(panel) = &mut ui.entries[ui.active].missions
            {
                panel.on_goal_changed(workspace_id, session_id, snapshot);
                delivered = true;
            }
            if matches!(event, WorkspaceEvent::Stopped { .. }) {
                let connection = s
                    .screen
                    .launcher()
                    .and_then(|l| l.connection.as_ref())
                    .map(|b| &b.client);
                delivered |=
                    unbind_stopped_pictures(&mut s.transcript_display.pictures, target, connection);
                if let Some(agent) = &mut s.agent {
                    delivered |= agent.workspace_stopped(target);
                }
            }
        }
    }
    let scope = catalogue_scope(s);
    let catalogue_connection = s
        .screen
        .launcher()
        .and_then(|l| l.connection.as_ref())
        .map(|b| &b.client);
    if let Some(ui) = &mut s.workspace {
        for (index, entry) in ui.entries.iter_mut().enumerate() {
            if index == ui.active || !same_catalogue(entry, &scope) {
                continue;
            }
            if let Some(cache) = entry.cache.as_mut() {
                for event in events {
                    if let WorkspaceEvent::Stopped { workspace_id, .. } = event {
                        delivered |= unbind_stopped_pictures(
                            cache.pictures_mut(),
                            workspace_id,
                            catalogue_connection,
                        );
                    }
                    delivered |= cache.deliver_detached_event(event);
                }
            } else if entry.background_only {
                let stopped_here = events.iter().any(|event| {
                    matches!(
                        event,
                        WorkspaceEvent::Stopped { workspace_id, .. }
                            if entry.project.as_ref().is_some_and(|p| p.id == *workspace_id)
                    )
                });
                if stopped_here {
                    entry.project = None;
                    entry.binding = None;
                    entry.background_only = false;
                    entry.idle_markers.clear();
                    delivered = true;
                }
            }
        }
    }
    if let Some(stashed) = s.temporary.stashed_for_snapshot_mut()
        && same_catalogue(&stashed.entry, &scope)
        && let Some(cache) = stashed.entry.cache.as_mut()
    {
        for event in events {
            if let WorkspaceEvent::Stopped { workspace_id, .. } = event {
                delivered |= unbind_stopped_pictures(
                    cache.pictures_mut(),
                    workspace_id,
                    catalogue_connection,
                );
            }
        }
    }
    delivered
}

pub(crate) fn has_detached_panels(s: &State) -> bool {
    let active = s.screen.is_launcher()
        && s.incoming.is_none()
        && (s.git.owner.is_some()
            || s.files.is_some()
            || s.status_services.workspace_id().is_some());
    let scope = catalogue_scope(s);
    active
        || s.workspace.as_ref().is_some_and(|ui| {
            ui.entries.iter().enumerate().any(|(index, entry)| {
                index != ui.active
                    && same_catalogue(entry, &scope)
                    && entry.cache.as_ref().is_some_and(Cache::has_detached_panels)
            })
        })
}

pub(crate) fn detached_workspace_ids(s: &State) -> std::collections::HashSet<String> {
    let mut ids = std::collections::HashSet::new();
    if s.screen.is_launcher() && s.incoming.is_none() {
        if let Some(git) = &s.git.owner {
            ids.insert(git.workspace_id().to_owned());
        }
        if let Some(files) = &s.files {
            ids.insert(files.workspace_id().to_owned());
        }
        if let Some(id) = s.status_services.workspace_id() {
            ids.insert(id.to_owned());
        }
    }
    let scope = catalogue_scope(s);
    if let Some(ui) = &s.workspace {
        for (index, entry) in ui.entries.iter().enumerate() {
            if index == ui.active || !same_catalogue(entry, &scope) {
                continue;
            }
            if let Some(cache) = entry.cache.as_ref() {
                cache.collect_detached_workspace_ids(&mut ids);
            }
        }
    }
    ids
}

pub(crate) fn has_unopened_detached_panels(
    s: &State,
    opened_after: &std::collections::HashSet<String>,
) -> bool {
    detached_workspace_ids(s)
        .iter()
        .any(|id| !opened_after.contains(id))
}

pub(crate) fn stop_unlisted_detached(
    s: &mut State,
    live: &std::collections::HashSet<&str>,
) -> bool {
    let mut changed = false;
    if s.screen.is_launcher() && s.incoming.is_none() {
        if let Some(workspace_id) = s
            .git
            .owner
            .as_ref()
            .map(|git| git.workspace_id().to_owned())
            .filter(|id| !live.contains(id.as_str()))
        {
            crate::git::event(
                s,
                &WorkspaceEvent::Stopped {
                    workspace_id,
                    deleted: false,
                    temporary_retained: false,
                },
            );
            changed = true;
        }
        if let Some(files) = &mut s.files {
            let workspace_id = files.workspace_id().to_owned();
            if !live.contains(workspace_id.as_str()) {
                files.event(WorkspaceEvent::Stopped {
                    workspace_id,
                    deleted: false,
                    temporary_retained: false,
                });
                changed = true;
            }
        }
        if let Some(workspace_id) = s.status_services.workspace_id().map(str::to_owned)
            && !live.contains(workspace_id.as_str())
        {
            s.status_services.event(&WorkspaceEvent::Stopped {
                workspace_id,
                deleted: false,
                temporary_retained: false,
            });
            changed = true;
        }
    }
    let scope = catalogue_scope(s);
    if let Some(ui) = &mut s.workspace {
        for (index, entry) in ui.entries.iter_mut().enumerate() {
            if index == ui.active || !same_catalogue(entry, &scope) {
                continue;
            }
            if let Some(cache) = entry.cache.as_mut() {
                changed |= cache.stop_unlisted_detached(live);
            } else if entry.background_only
                && entry
                    .project
                    .as_ref()
                    .is_some_and(|project| !live.contains(project.id.as_str()))
            {
                entry.project = None;
                entry.binding = None;
                entry.background_only = false;
                entry.background_restore_attempted = None;
                entry.idle_markers.clear();
                changed = true;
            }
        }
    }
    changed
}

pub(crate) fn reconcile_detached_online(
    s: &mut State,
    opened_after: &std::collections::HashSet<String>,
    live: Option<&std::collections::HashSet<&str>>,
) -> bool {
    let mut changed = false;
    if s.screen.is_launcher() && s.incoming.is_none() {
        if let Some(workspace_id) = s
            .git
            .owner
            .as_ref()
            .map(|git| git.workspace_id().to_owned())
        {
            match live {
                Some(live)
                    if !opened_after.contains(workspace_id.as_str())
                        && !live.contains(workspace_id.as_str()) =>
                {
                    crate::git::event(
                        s,
                        &WorkspaceEvent::Stopped {
                            workspace_id,
                            deleted: false,
                            temporary_retained: false,
                        },
                    );
                    changed = true;
                }
                Some(_) => {
                    crate::git::online(s, true);
                    changed = true;
                }
                None if opened_after.contains(workspace_id.as_str()) => {
                    crate::git::online(s, true);
                    changed = true;
                }
                None => {}
            }
        }
        if let Some(files) = &mut s.files {
            let workspace_id = files.workspace_id().to_owned();
            match live {
                Some(live)
                    if !opened_after.contains(workspace_id.as_str())
                        && !live.contains(workspace_id.as_str()) =>
                {
                    files.event(WorkspaceEvent::Stopped {
                        workspace_id,
                        deleted: false,
                        temporary_retained: false,
                    });
                    changed = true;
                }
                Some(_) => {
                    files.online(true);
                    changed = true;
                }
                None if opened_after.contains(workspace_id.as_str()) => {
                    files.online(true);
                    changed = true;
                }
                None => {}
            }
        }
        if let Some(workspace_id) = s.status_services.workspace_id().map(str::to_owned) {
            match live {
                Some(live)
                    if !opened_after.contains(workspace_id.as_str())
                        && !live.contains(workspace_id.as_str()) =>
                {
                    s.status_services.event(&WorkspaceEvent::Stopped {
                        workspace_id,
                        deleted: false,
                        temporary_retained: false,
                    });
                    changed = true;
                }
                Some(_) => {
                    s.status_services.online(true);
                    changed = true;
                }
                None if opened_after.contains(workspace_id.as_str()) => {
                    s.status_services.online(true);
                    changed = true;
                }
                None => {}
            }
        }
    }
    let scope = catalogue_scope(s);
    if let Some(ui) = &mut s.workspace {
        for (index, entry) in ui.entries.iter_mut().enumerate() {
            if index == ui.active || !same_catalogue(entry, &scope) {
                continue;
            }
            if let Some(cache) = entry.cache.as_mut() {
                changed |= cache.reconcile_detached_online(opened_after, live);
            }
        }
    }
    changed
}

pub(crate) fn set_detached_online(s: &mut State, online: bool) -> bool {
    let mut changed = false;
    let active_detached = s.screen.is_launcher() && s.incoming.is_none();
    if active_detached {
        if s.git.owner.is_some() {
            crate::git::online(s, online);
            changed = true;
        }
        if let Some(files) = &mut s.files {
            files.online(online);
            changed = true;
        }
        if s.status_services.workspace_id().is_some() {
            s.status_services.online(online);
            changed = true;
        }
    }
    let scope = catalogue_scope(s);
    if let Some(ui) = &mut s.workspace {
        for (index, entry) in ui.entries.iter_mut().enumerate() {
            if index == ui.active || !same_catalogue(entry, &scope) {
                continue;
            }
            if let Some(cache) = entry.cache.as_mut() {
                changed |= cache.set_detached_online(online);
            }
        }
    }
    changed
}
