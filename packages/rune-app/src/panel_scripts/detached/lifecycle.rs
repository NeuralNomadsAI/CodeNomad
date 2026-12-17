//! Main-window lifecycle, opening, focusing, and bridge polling for detached right-panel extensions.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex},
};

use codenomad_client::panel_scripts::Package;
use rune::Tx;
#[cfg(not(test))]
use rune_theme_codenomad::settings;

#[cfg(not(test))]
use super::floating::{FloatingState, poll_floating, render_floating, setup_floating};
use super::{Bridge, DetachedWindow, lock_bridge};
#[cfg(not(test))]
use crate::strings;
use crate::{State, backend::Backend};

/// Detaches the currently active right-panel extension into a floating OS window and returns the
/// main window's right panel to its core tabs (e.g. Files / Status).
pub(crate) fn detach_active(s: &mut State, _tx: &mut Tx) {
    let Some(id) = s.panel_scripts.active.take() else {
        return;
    };
    if let Some(existing) = s.panel_scripts.detached.get(&id)
        && existing.is_alive()
    {
        existing.focus();
        return;
    }
    let Some((backend, package, modules)) = s.panel_scripts.detach_payload(&id) else {
        return;
    };
    if s.panel_scripts
        .worktree_confirmation
        .as_ref()
        .is_some_and(|pending| pending.package == id)
        && let Some(pending) = s.panel_scripts.worktree_confirmation.take()
    {
        pending.refuse("changed");
    }
    let initial_badge = s
        .panel_scripts
        .panels
        .get(&id)
        .and_then(|running| running.badge.borrow().clone());
    if let Some(running) = s.panel_scripts.panels.get(&id) {
        running.suspend();
    }
    let locale = crate::settings::app_locale(s);
    let dark = crate::settings::app_dark(s);
    let session = s.panel_scripts.session.borrow().clone();
    let shared = s.settings.shared.clone();
    let wake = s.wake.clone();
    let detached = open_detached_window(
        backend,
        package,
        modules,
        session,
        locale,
        dark,
        initial_badge,
        shared,
        wake,
    );
    s.panel_scripts.detached.insert(id, detached);
}

/// Focuses a detached extension window if it is still alive; returns true when focused.
pub(crate) fn focus_if_detached(s: &mut State, id: &str) -> bool {
    if let Some(existing) = s.panel_scripts.detached.get(id)
        && existing.is_alive()
    {
        existing.focus();
        return true;
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn open_detached_window(
    backend: Backend,
    package: Package,
    modules: Vec<(String, String)>,
    session: Option<String>,
    locale: &'static str,
    dark: bool,
    initial_badge: Option<String>,
    shared: Rc<RefCell<crate::settings::Preferences>>,
    main_wake: codenomad_client::Wake,
) -> DetachedWindow {
    let lifetime = Rc::new(());
    let prefs_revision = shared.borrow().revision();
    let bridge = Arc::new(Mutex::new(Bridge {
        session: session.clone(),
        locale,
        dark,
        prefs_revision,
        reattach: false,
        closed: false,
        badge: initial_badge,
        prefills: Vec::new(),
        shows: Vec::new(),
        links: Vec::new(),
        notes_changed: false,
        plugin_global_changed: false,
        plugin_session_changed: false,
        window_wake: None,
        worktrees_changed: false,
    }));

    let digest = package.digest.clone();
    #[cfg(test)]
    let (window, test_lifetime) = {
        let _ = (backend, package, modules, shared, main_wake);
        // Keep one synthetic strong reference in tests so lifecycle tests exercise detach/reattach
        // and OS close (`is_alive() == false`) without opening a real OS window.
        (None, Some(lifetime.clone()))
    };

    #[cfg(not(test))]
    let window = {
        let session_cell = Rc::new(RefCell::new(session));
        let window_id = format!("panel-extension-{}", package.id);
        let state = FloatingState {
            title: package.name.clone(),
            pending: Some((backend, package, modules)),
            panel: None,
            lent: None,
            session_cell,
            fields: Default::default(),
            bridge: bridge.clone(),
            shared: Some(shared),
            _lifetime: Some(lifetime.clone()),
            main_wake: Some(main_wake),
            confirmation: None,
            window_width: None,
        };
        let win_title = strings::with_locale(locale, || strings::t("panelExtensions.title"));
        let mut spec = settings::spec(win_title, FloatingState::default, render_floating);
        spec.setup = Some(setup_floating);
        spec.poll = Some(poll_floating);
        Some(rune::open_window(
            rune_theme_codenomad::shell::window(rune::WindowSpec::new(&window_id, spec))
                .state(state),
        ))
    };

    DetachedWindow {
        digest,
        window,
        lifetime,
        #[cfg(test)]
        test_lifetime,
        bridge,
    }
}

pub(in crate::panel_scripts) fn poll_detached(
    s: &mut State,
    session: Option<String>,
    locale: &'static str,
    dark: bool,
    tx: &mut Tx,
) -> bool {
    let mut changed = false;
    let mut reattach_ids = Vec::new();
    let mut revoked_ids = Vec::new();
    let mut dead_ids = Vec::new();
    let mut prefills = Vec::new();
    let mut shows = Vec::new();
    let mut links = Vec::new();
    let mut badges: Vec<(String, Option<String>)> = Vec::new();
    let prefs_revision = s.settings.shared.borrow().revision();

    for (id, entry) in &s.panel_scripts.detached {
        let still_granted = s
            .panel_scripts
            .panels
            .get(id)
            .is_some_and(|running| running.digest == entry.digest);
        if !still_granted {
            revoked_ids.push(id.clone());
            continue;
        }
        let alive = entry.is_alive();
        let mut b = lock_bridge(&entry.bridge);
        let switched = b.session != session;
        if switched {
            b.prefills.clear();
        }
        if switched || b.locale != locale || b.dark != dark || b.prefs_revision != prefs_revision {
            b.session = session.clone();
            b.locale = locale;
            b.dark = dark;
            b.prefs_revision = prefs_revision;
            if let Some(wake) = &b.window_wake {
                wake();
            }
            changed = true;
        }
        badges.push((id.clone(), b.badge.clone()));
        prefills.append(&mut b.prefills);
        shows.append(&mut b.shows);
        links.append(&mut b.links);
        if b.reattach {
            reattach_ids.push(id.clone());
        } else if !alive {
            dead_ids.push(id.clone());
        }
    }

    for (id, badge) in badges {
        if let Some(running) = s.panel_scripts.panels.get(&id)
            && *running.badge.borrow() != badge
        {
            *running.badge.borrow_mut() = badge;
            changed = true;
        }
    }

    for id in revoked_ids {
        if let Some(mut entry) = s.panel_scripts.detached.remove(&id) {
            entry.close();
        }
        changed = true;
    }

    for id in dead_ids {
        s.panel_scripts.detached.remove(&id);
        if let Some(running) = s.panel_scripts.panels.get(&id) {
            running.mark_resumed();
        }
        changed = true;
    }
    for id in reattach_ids {
        if let Some(mut entry) = s.panel_scripts.detached.remove(&id) {
            entry.close();
        }
        if let Some(running) = s.panel_scripts.panels.get(&id) {
            running.mark_resumed();
            s.panel_scripts.active = Some(id);
        }
        changed = true;
    }
    for text in prefills {
        s.draft.insert(&text);
        changed = true;
    }
    for session_id in shows {
        crate::launcher::choose_mission_conversation(s, session_id, None, None, tx);
        changed = true;
    }
    for (target, done) in links {
        super::super::runtime::open_panel_link(s, target, done, tx);
        changed = true;
    }
    changed
}
