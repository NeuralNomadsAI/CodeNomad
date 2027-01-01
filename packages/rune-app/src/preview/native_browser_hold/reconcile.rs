//! Target resolution and session-hold reconciliation across connected project tabs.
use std::time::Instant;

use super::super::needs_backend_proxy;
use super::{PreviewKey, ViewHold, same_target};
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
    // A local project, or another computer's: see `needs_backend_proxy`.
    let local = launcher.local_connection() && saved.backend_id.is_none();
    if !(local || needs_backend_proxy(backend))
        || launcher.authentication_required
        || !bound.client.same_connection(&backend.client)
        || bound.base != backend.base
        || bound.workspace != project.id
        || bound.session != *session
    {
        return None;
    }
    Some(bound.clone())
}

pub(super) fn scoped_backend(project: &Backend, session: &str) -> Backend {
    Backend {
        session: session.to_owned(),
        ..project.clone()
    }
}

/// The binding of the hold serving a docked page. Rechecks the live occurrence, including
/// between hold reconciliation and command dispatch.
pub(in crate::preview) fn docked_target(
    s: &State,
    page: &PreviewKey,
    accepts: impl Fn(&Backend) -> bool,
) -> Option<Backend> {
    let session = page.session.as_str();
    if super::super::active_session_id(s).as_deref() == Some(session) && s.placement_pending() {
        return None;
    }
    s.preview
        .native_browser_hold
        .0
        .iter()
        .filter(|(tab, _)| *tab == page.tab)
        .filter_map(|(_, hold)| hold.0.as_ref())
        .map(|active| &active.backend)
        .find(|held| {
            held.session == session
                && accepts(held)
                && s.workspace
                    .iter()
                    .flat_map(|ui| ui.browser_projects(s))
                    .any(|(key, project)| {
                        key == page.tab && same_target(&scoped_backend(&project, session), held)
                    })
        })
        .cloned()
}

pub(crate) fn sync(s: &mut State) {
    #[cfg(not(mobile))]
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
    let now = Instant::now();
    s.preview
        .native_browser_hold
        .1
        .retain(|(_, _, until)| *until > now);
    let mut desired: Vec<(String, Backend, bool)> = Vec::new();
    #[cfg(not(mobile))]
    let floating = super::super::detached::hold_target(s);
    let mut admit = |tab: &str, backend: Backend, idle: bool| {
        #[cfg(not(mobile))]
        if s.preview
            .detached
            .as_ref()
            .is_some_and(|d| d.page.tab == tab && d.page.session == backend.session)
            && floating
                .as_ref()
                .is_none_or(|bound| !same_target(bound, &backend))
        {
            return;
        }
        if !backend.session.is_empty()
            && !desired
                .iter()
                .any(|(t, b, _)| t == tab && same_target(b, &backend))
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
    #[cfg(not(mobile))]
    if let Some(backend) = &floating
        && let Some(detached) = &s.preview.detached
        && super::super::native_browser_views::retains_target(s, &detached.page)
    {
        admit(&detached.page.tab, backend.clone(), false);
    }
    let projects: Vec<_> = s
        .workspace
        .iter()
        .flat_map(|ui| ui.browser_projects(s))
        .collect();
    // A tab an agent asked for, before the background work competes for the budget.
    for (tab, asked, _) in &s.preview.native_browser_hold.1 {
        if projects.iter().any(|(key, project)| {
            *key == tab && same_target(&scoped_backend(project, &asked.session), asked)
        }) {
            admit(tab, asked.clone(), false);
        }
    }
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
        let mut pages: Vec<_> = s
            .preview
            .sessions
            .iter()
            .filter(|(page, entry)| page.tab == *tab && entry.open)
            .map(|(page, _)| page)
            .collect();
        pages.sort_unstable_by(|a, b| a.session.cmp(&b.session));
        for page in pages {
            if super::super::native_browser_views::retains_target(s, page) {
                admit(tab, scoped_backend(project, &page.session), false);
            }
        }
    }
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
            .find(|(key, hold)| {
                *key == tab
                    && hold
                        .0
                        .as_ref()
                        .is_some_and(|active| same_target(&active.backend, &backend))
            })
            .map_or_else(ViewHold::default, |(_, hold)| std::mem::take(hold));
        let has_preview = super::super::native_browser_views::retains_target(
            s,
            &PreviewKey::new(tab.as_str(), backend.session.as_str()),
        );
        let served = delivery.clone().map(|delivery| (tab.clone(), delivery));
        hold.sync(Some(backend), served, (idle, has_preview));
        next.push((tab, hold));
    }
    s.preview.native_browser_hold.0 = next;
}
