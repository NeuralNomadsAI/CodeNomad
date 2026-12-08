//! Docked guests keep their renderer when another conversation occupies the preview slot.
use super::{PlatformHost, SessionPreview, ViewKind};
use crate::State;
use rune::Tx;

/// A claim can outlive a renderer error so the UI can still show it.
pub(super) fn retains_target(s: &State, session: &str) -> bool {
    if s.preview.proxy_flights.contains_key(session) {
        return true;
    }
    if let Some(detached) = s
        .preview
        .detached
        .as_ref()
        .filter(|d| d.session_id == session)
    {
        return detached.platform.is_native_active()
            || detached.waiting_for_window()
                && s.preview
                    .sessions
                    .get(session)
                    .is_some_and(SessionPreview::can_navigate_resolved);
    }
    platform(s, session).is_some_and(PlatformHost::is_native_active)
}

pub(super) fn platform<'a>(s: &'a State, session: &str) -> Option<&'a PlatformHost> {
    if s.preview.is_target(ViewKind::WebPreview, session) {
        Some(&s.preview.platform)
    } else {
        s.preview.parked.get(session)
    }
}

pub(super) fn platform_mut<'a>(s: &'a mut State, session: &str) -> Option<&'a mut PlatformHost> {
    if s.preview.is_target(ViewKind::WebPreview, session) {
        Some(&mut s.preview.platform)
    } else {
        s.preview.parked.get_mut(session)
    }
}

/// Move the host, not the page, between the visible slot and its session's parked slot.
pub(super) fn select(s: &mut State, kind: ViewKind, id: &str) {
    if s.preview.is_target(kind, id) {
        return;
    }
    if let Some((ViewKind::WebPreview, session)) = s.preview.platform.active_key().cloned() {
        s.preview.platform.hide();
        s.preview
            .parked
            .insert(session, std::mem::take(&mut s.preview.platform));
    }
    if kind == ViewKind::WebPreview
        && let Some(host) = s.preview.parked.remove(id)
    {
        s.preview.platform = host;
    }
}

pub(super) fn prepare(s: &mut State, session: &str) {
    if s.preview.is_target(ViewKind::WebPreview, session) {
        let preset = s
            .preview
            .sessions
            .get(session)
            .map(|entry| entry.viewport)
            .unwrap_or_default();
        s.preview.platform.ensure_hidden_bounds(preset);
    } else {
        s.preview.parked.entry(session.to_owned()).or_default();
        sync(s, session);
    }
}

pub(super) fn sync(s: &mut State, session: &str) {
    if super::pinned_session(s, session) {
        s.preview.parked.remove(session);
        return;
    }
    let Some(host) = s.preview.parked.get_mut(session) else {
        return;
    };
    let Some(entry) = s
        .preview
        .sessions
        .get_mut(session)
        .filter(|entry| entry.can_navigate_resolved())
    else {
        return;
    };
    let key = (ViewKind::WebPreview, session.to_owned());
    if host.active_key() != Some(&key) {
        entry.native_history_known = false;
        entry.native_restore = Some(entry.history.clone());
    }
    host.ensure(
        s.preview.window.as_ref(),
        key,
        &entry.resolved_url,
        entry.restricted,
        None,
        entry.viewport,
        s.wake.clone(),
    );
    host.set_site(entry.site());
    host.ensure_hidden_bounds(entry.viewport);
}

pub(super) fn proxy_ready(s: &mut State, session: &str, url: &str) {
    let site = s
        .preview
        .sessions
        .get(session)
        .and_then(SessionPreview::site);
    if let Some(host) = platform_mut(s, session).filter(|host| host.is_native_active()) {
        host.set_site(site);
        let _ = host.navigate(url);
    } else {
        sync(s, session);
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let events: Vec<_> = s
        .preview
        .parked
        .iter_mut()
        .filter_map(|(id, host)| {
            let events = host.poll_events();
            (!events.is_empty()).then(|| (id.clone(), events))
        })
        .collect();
    let changed = !events.is_empty();
    for (id, events) in events {
        super::apply_session_events(s, &id, events, tx);
    }
    changed
}
