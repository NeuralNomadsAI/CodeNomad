//! Target resolution and session-hold reconciliation across connected project tabs.
use std::time::Instant;

use codenomad_client::{
    http::is_loopback_http_url,
    native_browser::{HoldState, Page},
};

use super::{ViewHold, same_target};
use crate::{State, backend::Backend};

// Match the backend's native_browser::MAX_SESSIONS attachment budget.
const SESSION_LIMIT: usize = 16;

pub(crate) fn target(s: &State) -> Option<Backend> {
    if s.screen.is_launcher()
        || s.stream_offline
        || s.phase.reconnecting()
        || s.phase == crate::Phase::Failed
        || s.placement_pending()
    {
        return None;
    }
    let launcher = s.screen.launcher()?;
    let project = launcher.project.as_ref()?;
    let backend = launcher.connection.as_ref()?;
    let (_, saved) = s.workspace.as_ref().and_then(|ui| ui.active_workspace())?;
    let session = saved
        .active_session_id
        .as_ref()
        .filter(|id| !id.is_empty())?;
    let bound = s.composer.picker.backend()?;
    // A local project, or a saved server's reached through the local host's relay.
    let local = launcher.local_connection() && saved.backend_id.is_none();
    if !(local || backend.client.relayed())
        || launcher.authentication_required
        || !is_loopback_http_url(&backend.base)
        || !bound.client.same_connection(&backend.client)
        || bound.base != backend.base
        || bound.workspace != project.id
        || bound.session != *session
    {
        return None;
    }
    Some(bound.clone())
}

fn scoped_backend(project: &Backend, session: &str) -> Backend {
    Backend {
        session: session.to_owned(),
        ..project.clone()
    }
}

/// Recheck the live occurrence, including between hold reconciliation and command dispatch.
pub(in crate::preview) fn docked_target(
    s: &State,
    session: &str,
    accepts: impl Fn(&Backend) -> bool,
) -> Option<(Backend, String)> {
    if super::super::detached::is_detached(s, session)
        || (super::super::active_session_id(s).as_deref() == Some(session) && s.placement_pending())
    {
        return None;
    }
    let owner = s.preview.owners.get(session);
    if owner.is_some_and(|owner| owner.window != super::super::MAIN_WINDOW_ID) {
        return None;
    }
    for (tab, hold) in &s.preview.native_browser_hold.0 {
        let Some(active) = &hold.0 else { continue };
        if active.backend.session != session || !accepts(&active.backend) {
            continue;
        }
        let chosen = owner.map_or(tab.as_str(), |owner| owner.instance_id.as_str());
        if s.workspace
            .iter()
            .flat_map(|ui| ui.browser_projects(s))
            .any(|(key, backend)| {
                key == chosen && same_target(&scoped_backend(&backend, session), &active.backend)
            })
        {
            return Some((active.backend.clone(), chosen.to_owned()));
        }
    }
    None
}

/// What the server learns of this window's hold on `session`. Its page counts once it can show:
/// until then, another computer keeps the one it has.
pub(super) fn state(s: &State, session: &str, idle: bool, has_preview: bool) -> HoldState {
    use super::super::{detached, native_browser_views};
    let shown = super::super::active_session_id(s).as_deref() == Some(session);
    let preview = s
        .preview
        .owners
        .get(session)
        .zip(s.preview.sessions.get(session))
        .filter(|(_, entry)| has_preview && entry.error.is_none() && entry.can_navigate_resolved());
    HoldState {
        idle,
        has_preview,
        watched: shown.then(rune::last_input).flatten(),
        page: preview.map(|(owner, entry)| Page {
            url: entry.target_url.clone(),
            title: if detached::is_detached(s, session) {
                s.preview.detached.as_ref().map(|d| &d.platform)
            } else {
                native_browser_views::platform(s, session)
            }
            .and_then(|host| host.webview()?.title())
            .unwrap_or_default(),
            opened: owner.opened,
        }),
    }
}

pub(crate) fn sync(s: &mut State) {
    super::super::session::follow_other_computer(s);
    super::super::detached::sync_authority(s);
    let delivery = s
        .preview
        .native_browser_bridge
        .as_ref()
        .map(|bridge| bridge.delivery());
    if delivery.is_none() && !cfg!(test) {
        return;
    }
    let mut previous = std::mem::take(&mut s.preview.native_browser_hold.0);
    let mut desired: Vec<(String, Backend, bool)> = Vec::new();
    let floating = super::super::detached::hold_target(s);
    let mut admit = |tab: &str, backend: Backend, idle: bool| {
        if let Some(detached) = s
            .preview
            .detached
            .as_ref()
            .filter(|d| d.session_id == backend.session)
            && (detached.tab_key != tab
                || floating
                    .as_ref()
                    .is_none_or(|bound| !same_target(bound, &backend)))
        {
            return;
        }
        if !backend.session.is_empty()
            && !desired.iter().any(|(_, b, _)| same_target(b, &backend))
            && desired
                .iter()
                .filter(|(_, b, _)| b.base == backend.base)
                .take(SESSION_LIMIT)
                .count()
                < SESSION_LIMIT
        {
            desired.push((tab.to_owned(), backend, idle));
        }
    };
    if let Some(backend) = &floating
        && let Some(detached) = &s.preview.detached
        && super::super::native_browser_views::retains_target(s, &backend.session)
    {
        admit(&detached.tab_key, backend.clone(), false);
    }
    let projects: Vec<_> = s
        .workspace
        .iter()
        .flat_map(|ui| ui.browser_projects(s))
        .collect();
    for (tab, project) in &projects {
        let mut sessions: Vec<_> = s
            .workspace
            .iter()
            .flat_map(|ui| ui.browser_sessions(tab))
            .collect();
        sessions.sort_unstable();
        sessions.dedup();
        for session in sessions {
            admit(tab, scoped_backend(project, session), false);
        }
    }
    for (tab, project) in &projects {
        let mut sessions: Vec<_> = s.preview.owners.sessions_in(tab).collect();
        sessions.sort_unstable();
        for session in sessions {
            if super::super::native_browser_views::retains_target(s, session) {
                admit(tab, scoped_backend(project, session), false);
            }
        }
    }
    let now = Instant::now();
    for (tab, hold) in &previous {
        let Some(active) = &hold.0 else { continue };
        let b = &active.backend;
        if active.recent_until.is_some_and(|until| until > now)
            && projects.iter().any(|(key, project)| {
                *key == tab && same_target(&scoped_backend(project, &b.session), b)
            })
        {
            admit(tab, b.clone(), false);
        }
    }
    if let Some(backend) = target(s) {
        admit(&super::super::active_tab_key(s), backend, true);
    }
    let mut next: Vec<(String, ViewHold)> = Vec::new();
    for (tab, backend, idle) in desired {
        let mut hold = previous
            .iter_mut()
            .find(|(_, hold)| {
                hold.0
                    .as_ref()
                    .is_some_and(|active| same_target(&active.backend, &backend))
            })
            .map_or_else(ViewHold::default, |(_, hold)| std::mem::take(hold));
        let has_preview = super::super::native_browser_views::retains_target(s, &backend.session)
            && s.preview.owners.get(&backend.session).is_some_and(|owner| {
                owner.instance_id == tab
                    || projects.iter().any(|(key, project)| {
                        *key == owner.instance_id
                            && same_target(&scoped_backend(project, &backend.session), &backend)
                    })
            });
        let state = state(s, &backend.session, idle, has_preview);
        hold.sync(Some(backend), delivery.clone(), state, &s.wake);
        next.push((tab, hold));
    }
    s.preview.native_browser_hold.0 = next;
}
