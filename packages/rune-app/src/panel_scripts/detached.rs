//! Floating secondary native windows for detached right-panel extensions.
//! Any PsychoScript right-panel extension can detach from the narrow right-panel column into its
//! own resizable OS window (e.g. on a second monitor) and reattach back to the right panel in one
//! click while sharing the active session, locale, appearance, and composer/navigation actions.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex},
};

use codenomad_client::panel_scripts::Package;
use codenomad_panel_script::{Context, Panel};
use rune::{Cx, El, Tx};
use rune_theme_codenomad::{
    layout::{self, Layout},
    settings, status_panel,
};

use super::runtime::{Lent, LinkTarget, Request, build_panel};
use crate::{State, backend::Backend, strings};

#[derive(Default)]
struct Bridge {
    session: Option<String>,
    locale: &'static str,
    dark: bool,
    prefs_revision: u64,
    reattach: bool,
    closed: bool,
    badge: Option<String>,
    prefills: Vec<String>,
    shows: Vec<String>,
    links: Vec<(LinkTarget, codenomad_panel_script::Completer)>,
    worktrees_changed: bool,
    notes_changed: bool,
    plugin_global_changed: bool,
    plugin_session_changed: bool,
    window_wake: Option<codenomad_client::Wake>,
}

fn lock_bridge(bridge: &Mutex<Bridge>) -> std::sync::MutexGuard<'_, Bridge> {
    bridge
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) struct DetachedWindow {
    digest: String,
    window: Option<rune::WindowHandle>,
    lifetime: Rc<()>,
    #[cfg(test)]
    test_lifetime: Option<Rc<()>>,
    bridge: Arc<Mutex<Bridge>>,
}

impl DetachedWindow {
    pub(super) fn worktrees_changed(&self) {
        let mut bridge = lock_bridge(&self.bridge);
        bridge.worktrees_changed = true;
        if let Some(wake) = &bridge.window_wake {
            wake();
        }
    }

    pub(super) fn is_alive(&self) -> bool {
        Rc::strong_count(&self.lifetime) > 1
    }

    /// Its panel reads its notes again on the window's next poll.
    pub(super) fn notes_changed(&self) {
        let mut bridge = lock_bridge(&self.bridge);
        bridge.notes_changed = true;
        if let Some(wake) = &bridge.window_wake {
            wake();
        }
    }

    pub(super) fn plugin_data_changed(&self, is_global: bool) {
        let mut bridge = lock_bridge(&self.bridge);
        if is_global {
            bridge.plugin_global_changed = true;
        } else {
            bridge.plugin_session_changed = true;
        }
        if let Some(wake) = &bridge.window_wake {
            wake();
        }
    }

    pub(super) fn focus(&self) {
        if let Some(window) = &self.window {
            window.focus();
        }
    }

    pub(super) fn close(&mut self) {
        let mut bridge = lock_bridge(&self.bridge);
        bridge.closed = true;
        for (_, done) in bridge.links.drain(..) {
            done.complete("unavailable");
        }
        drop(bridge);
        #[cfg(test)]
        {
            self.test_lifetime = None;
        }
        if let Some(window) = self.window.take() {
            window.close();
        }
    }
}

impl Drop for DetachedWindow {
    fn drop(&mut self) {
        self.close();
    }
}

struct FloatingState {
    title: String,
    pending: Option<(Backend, Package, Vec<(String, String)>)>,
    panel: Option<Panel>,
    lent: Option<Rc<Lent>>,
    session_cell: Rc<RefCell<Option<String>>>,
    fields: codenomad_panel_script::Fields,
    bridge: Arc<Mutex<Bridge>>,
    shared: Option<Rc<RefCell<crate::settings::Preferences>>>,
    _lifetime: Option<Rc<()>>,
    main_wake: Option<codenomad_client::Wake>,
    confirmation: Option<super::confirmation::Pending>,
    window_width: Option<f32>,
}

impl Default for FloatingState {
    fn default() -> Self {
        Self {
            title: String::new(),
            pending: None,
            panel: None,
            lent: None,
            session_cell: Rc::new(RefCell::new(None)),
            fields: Default::default(),
            bridge: Arc::default(),
            shared: None,
            _lifetime: None,
            main_wake: None,
            confirmation: None,
            window_width: None,
        }
    }
}

impl Drop for FloatingState {
    fn drop(&mut self) {
        // Release lifetime, panel (which holds an `Rc<Lent>` clone), and floating streams before
        // waking the main window so `is_alive()` is false and floating streams are closed
        // immediately on the woken poll.
        self._lifetime = None;
        if let Some(pending) = self.confirmation.take() {
            pending.refuse("changed");
        }
        if let Some(lent) = &self.lent {
            lent.shared
                .closed
                .store(true, std::sync::atomic::Ordering::SeqCst);
            super::viewport_stream::reset(&lent.shared);
        }
        drop(self.panel.take());
        drop(self.lent.take());
        if let Some(wake) = self.main_wake.take() {
            wake();
        }
    }
}

fn setup_floating(state: &mut FloatingState, wake: rune::Waker) {
    let floating_wake: codenomad_client::Wake = Arc::new(move || wake());
    let (initial_dark, initial_locale) = {
        let mut b = lock_bridge(&state.bridge);
        b.window_wake = Some(floating_wake.clone());
        let locale = if b.locale.is_empty() { "en" } else { b.locale };
        (b.dark, locale)
    };
    if let Some((backend, package, modules)) = state.pending.take() {
        let (panel, lent) = strings::with_locale(initial_locale, || {
            build_panel::<FloatingState>(
                backend,
                &package,
                modules,
                state.session_cell.clone(),
                initial_dark,
                &floating_wake,
                |s: &mut FloatingState| &mut s.fields,
            )
        });
        state.panel = Some(panel);
        state.lent = Some(lent);
    }
}

fn render_floating(state: &FloatingState, cx: &mut Cx<FloatingState>) -> El {
    let fallback_locale = {
        let b = lock_bridge(&state.bridge);
        if b.locale.is_empty() { "en" } else { b.locale }
    };
    let build = |locale: &'static str| {
        let dark = layout::dark();
        {
            let mut b = lock_bridge(&state.bridge);
            if b.dark != dark {
                b.dark = dark;
                if let Some(wake) = &b.window_wake {
                    wake();
                }
            }
        }
        let title = state.title.clone();
        let reattach_label =
            strings::with_locale(locale, || strings::t("panelExtensions.reattach"));
        let reattach = status_panel::reattach_trigger(
            reattach_label,
            layout::touch_controls(),
            |s: &mut FloatingState, _| {
                lock_bridge(&s.bridge).reattach = true;
                if let Some(pending) = s.confirmation.take() {
                    pending.refuse("changed");
                }
                if let Some(lent) = &s.lent {
                    lent.shared
                        .closed
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                    super::viewport_stream::reset(&lent.shared);
                }
                if let Some(wake) = &s.main_wake {
                    wake();
                }
            },
        );
        let body = state.panel.as_ref().map_or_else(rune::el, |panel| {
            panel
                .script()
                .render_uncached::<FloatingState>("render", dark)
        });
        let body = status_panel::detached_panel_window(&title, reattach, body).on_layout_tx(
            |s: &mut FloatingState, [_, _, width, _], tx| {
                let prev = s.window_width;
                if prev.is_some_and(|w| (w - width).abs() <= 0.5) {
                    tx.live_only();
                    return;
                }
                s.window_width = Some(width);
                let prev_wide = prev.is_none_or(|w| w >= super::WIDE_THRESHOLD);
                let next_wide = width >= super::WIDE_THRESHOLD;
                if prev_wide == next_wide {
                    tx.live_only();
                } else if let Some(panel) = &s.panel {
                    panel.redraw();
                }
            },
        );
        let overlay = state.confirmation.as_ref().map(|pending| {
            strings::with_locale(locale, || {
                super::confirmation::dialog(
                    pending,
                    |s: &mut FloatingState, _| {
                        if let Some(pending) = s.confirmation.take() {
                            let b = lock_bridge(&s.bridge);
                            if b.session.as_deref() != Some(pending.session.as_str())
                                || b.reattach
                                || b.closed
                            {
                                pending.refuse("changed");
                            } else if let Some(wake) = &b.window_wake {
                                pending.approve(wake.clone());
                            }
                        }
                    },
                    |s: &mut FloatingState, _| {
                        if let Some(pending) = s.confirmation.take() {
                            pending.refuse("cancelled");
                        }
                    },
                )
            })
        });
        layout::with_overlays(body, overlay.into_iter().collect())
    };
    if let Some(shared) = &state.shared {
        let prefs = shared.borrow();
        let locale = prefs.locale().unwrap_or(fallback_locale);
        let system_more = cx.system_increased_contrast();
        crate::settings::appearance::render_with(cx, &prefs, system_more, false, |_| build(locale))
    } else {
        let system_dark = cx.system_dark();
        strings::with_locale(fallback_locale, || {
            settings::render(cx, system_dark, None, |_| build(fallback_locale))
        })
        .locale_direction(fallback_locale)
    }
}

fn poll_floating(state: &mut FloatingState, now: f64, tx: &mut Tx) -> bool {
    let (
        closed,
        session,
        locale,
        dark,
        worktrees_changed,
        notes_changed,
        plugin_global_changed,
        plugin_session_changed,
    ) = {
        let mut b = lock_bridge(&state.bridge);
        if b.closed || b.reattach {
            (true, None, "en", b.dark, false, false, false, false)
        } else {
            (
                false,
                b.session.clone(),
                if b.locale.is_empty() { "en" } else { b.locale },
                b.dark,
                std::mem::take(&mut b.worktrees_changed),
                std::mem::take(&mut b.notes_changed),
                std::mem::take(&mut b.plugin_global_changed),
                std::mem::take(&mut b.plugin_session_changed),
            )
        }
    };
    if closed {
        if let Some(pending) = state.confirmation.take() {
            pending.refuse("changed");
        }
        if let Some(lent) = &state.lent {
            lent.shared
                .closed
                .store(true, std::sync::atomic::Ordering::SeqCst);
            super::viewport_stream::reset(&lent.shared);
        }
        return false;
    }
    let mut changed = false;
    if *state.session_cell.borrow() != session {
        *state.session_cell.borrow_mut() = session.clone();
        if let Some(pending) = state.confirmation.take() {
            pending.refuse("changed");
        }
        changed = true;
    }
    if let Some(panel) = &state.panel {
        let active_session = session.clone();
        panel.set_context(Context {
            session_id: session,
            locale: locale.to_owned(),
            dark,
            floating: true,
            wide: state
                .window_width
                .is_none_or(|w| w >= super::WIDE_THRESHOLD),
        });
        if worktrees_changed {
            panel.worktrees_changed();
        }
        if notes_changed {
            panel.notes_changed();
        }
        if plugin_global_changed {
            panel.plugin_data_changed("global", None);
        }
        if plugin_session_changed && let Some(active) = active_session.as_deref() {
            panel.plugin_data_changed("session", Some(active));
        }
        if let Some(lent) = &state.lent {
            changed |= lent.deliver_viewports(panel);
            if lent.changed() {
                panel.redraw();
                changed = true;
            }
            let requests = lent.drain_requests();
            if !requests.is_empty() {
                let mut b = lock_bridge(&state.bridge);
                for req in requests {
                    match req {
                        Request::Prefill(origin, text, done) => {
                            if origin == b.session {
                                b.prefills.push(text);
                                done.complete("added");
                            } else {
                                done.complete("cancelled");
                            }
                        }
                        Request::Show(session_id) => {
                            b.shows.push(session_id);
                        }
                        Request::OpenWorkItem(url, done) => {
                            super::runtime::open_work_item::<FloatingState>(&url, done, tx)
                        }
                        Request::CopyText(text, done) => {
                            super::runtime::copy_text::<FloatingState>(text, done, tx)
                        }
                        Request::OpenLink(LinkTarget::Url(url), done) => {
                            super::runtime::open_work_item::<FloatingState>(&url, done, tx)
                        }
                        Request::OpenLink(target, done) => {
                            b.links.push((target, done));
                        }
                        Request::ConfirmWorktree(pending) => {
                            if b.session.as_deref() != Some(pending.session.as_str()) {
                                pending.refuse("changed");
                            } else if state.confirmation.is_some() {
                                pending.refuse("busy");
                            } else {
                                state.confirmation = Some(pending);
                                tx.focus_when_shown("panel-worktree-cancel", true);
                            }
                        }
                    }
                }
                if let Some(wake) = &state.main_wake {
                    wake();
                }
                changed = true;
            }
        }
        panel.sync_fields(&mut state.fields);
        let (script_changed, next_badge) = strings::with_locale(locale, || {
            let script_changed = panel.script().poll(now, tx);
            let next_badge = panel.tab_badge();
            (script_changed, next_badge)
        });
        changed |= script_changed;
        let mut b = lock_bridge(&state.bridge);
        if b.badge != next_badge {
            b.badge = next_badge;
            if let Some(wake) = &state.main_wake {
                wake();
            }
        }
    }
    changed
}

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

pub(super) fn poll_detached(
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
        super::runtime::open_panel_link(s, target, done, tx);
        changed = true;
    }
    changed
}

#[cfg(test)]
pub(super) fn request_reattach_for_test(entry: &DetachedWindow) {
    lock_bridge(&entry.bridge).reattach = true;
}

#[cfg(test)]
pub(super) fn simulate_os_close_for_test(entry: &mut DetachedWindow) {
    entry.test_lifetime = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use codenomad_client::panel_scripts::Package;

    fn sample_package(id: &str) -> Package {
        Package {
            id: id.to_owned(),
            name: "USD RTX".to_owned(),
            version: "0.1.0".to_owned(),
            api_version: 1,
            digest: "d1".to_owned(),
            author: "NeuralNomadsAI".to_owned(),
            license: "MIT".to_owned(),
            repository: "https://github.com/NeuralNomadsAI/opencode-integrations".to_owned(),
            description: "USD RTX viewport".to_owned(),
            permissions: vec!["session.context".into(), "integration.viewport".into()],
            enabled: true,
            integration_id: None,
            plugin_id: None,
        }
    }

    #[test]
    fn detach_active_frees_right_panel_and_reattach_restores_extension() {
        let mut s = crate::init();
        let backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
        let mut backend = backend;
        backend.workspace = "ws-1".into();
        backend.session = "ses-1".into();
        s.panel_scripts.attach(Some(&backend));

        let pkg = sample_package("neuralnomads.usd");
        let modules = vec![(
            "init.js".to_owned(),
            "const ui = require('@rune/ui'); module.exports = { render() { return ui.text('USD'); } };".to_owned(),
        )];
        s.panel_scripts.packages.push(pkg.clone());
        s.panel_scripts.start_for_test(&pkg, modules, &s.wake);
        s.panel_scripts.active = Some(pkg.id.clone());

        let mut tx = Tx::default();
        detach_active(&mut s, &mut tx);
        assert_eq!(s.panel_scripts.active, None);
        assert!(s.panel_scripts.is_detached("neuralnomads.usd"));

        // Request reattach from the floating window and poll
        request_reattach_for_test(s.panel_scripts.detached.get("neuralnomads.usd").unwrap());
        let changed = poll_detached(&mut s, Some("ses-1".into()), "fr", true, &mut tx);
        assert!(changed);
        assert!(!s.panel_scripts.is_detached("neuralnomads.usd"));
        assert_eq!(s.panel_scripts.active.as_deref(), Some("neuralnomads.usd"));
    }

    #[test]
    fn floating_prefill_cannot_cross_a_session_switch_while_queued() {
        let mut s = crate::init();
        let mut tx = Tx::default();
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
        backend.workspace = "ws-1".into();
        backend.session = "ses-1".into();
        s.panel_scripts.attach(Some(&backend));
        super::super::poll(&mut s, 0.0, &mut tx);
        let mut pkg = sample_package("demo.calls");
        pkg.permissions.push("composer.prefill".into());
        let script = r#"
            require("@codenomad").composer.prefill({text:"first"});
            module.exports = { render() { return null; } };
        "#;
        s.panel_scripts
            .start_for_test(&pkg, vec![("init.js".into(), script.into())], &s.wake);
        s.panel_scripts.active = Some(pkg.id.clone());
        detach_active(&mut s, &mut tx);

        let mut floating = FloatingState::default();
        floating.bridge = s.panel_scripts.detached[&pkg.id].bridge.clone();
        floating.session_cell.replace(Some(backend.session.clone()));
        floating.pending = s.panel_scripts.detach_payload(&pkg.id);
        setup_floating(&mut floating, Arc::new(|| {}));
        poll_floating(&mut floating, 0.1, &mut tx);
        let queued = lock_bridge(&floating.bridge).prefills.len();
        assert_eq!(queued, 1);

        backend.session = "ses-2".into();
        s.panel_scripts.bind(Some(&backend));
        s.draft = rune::TextEdit::new("other draft");
        super::super::poll(&mut s, 0.2, &mut tx);
        assert_eq!(s.draft.text, "other draft");
    }

    #[test]
    fn revoking_or_replacing_extension_closes_detached_window() {
        let mut s = crate::init();
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
        backend.workspace = "ws-1".into();
        backend.session = "ses-1".into();
        s.panel_scripts.attach(Some(&backend));

        let pkg = sample_package("neuralnomads.usd");
        let modules = vec![(
            "init.js".to_owned(),
            "const ui = require('@rune/ui'); module.exports = { render() { return ui.text('USD'); } };".to_owned(),
        )];
        s.panel_scripts.packages.push(pkg.clone());
        s.panel_scripts.start_for_test(&pkg, modules, &s.wake);
        s.panel_scripts.active = Some(pkg.id.clone());

        let mut tx = Tx::default();
        detach_active(&mut s, &mut tx);
        assert!(s.panel_scripts.is_detached("neuralnomads.usd"));

        // Simulates disabling/removing the extension: running panel disappears.
        s.panel_scripts.panels.remove("neuralnomads.usd");
        let changed = poll_detached(&mut s, Some("ses-1".into()), "fr", true, &mut tx);
        assert!(changed);
        assert!(!s.panel_scripts.is_detached("neuralnomads.usd"));
    }

    #[test]
    fn attaching_another_workspace_closes_detached_windows_on_drop() {
        let mut s = crate::init();
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
        backend.workspace = "ws-1".into();
        backend.session = "ses-1".into();
        s.panel_scripts.attach(Some(&backend));

        let pkg = sample_package("neuralnomads.usd");
        let modules = vec![(
            "init.js".to_owned(),
            "const ui = require('@rune/ui'); module.exports = { render() { return ui.text('USD'); } };".to_owned(),
        )];
        s.panel_scripts.packages.push(pkg.clone());
        s.panel_scripts.start_for_test(&pkg, modules, &s.wake);
        s.panel_scripts.active = Some(pkg.id.clone());

        let mut tx = Tx::default();
        detach_active(&mut s, &mut tx);
        let bridge = s
            .panel_scripts
            .detached
            .get("neuralnomads.usd")
            .unwrap()
            .bridge
            .clone();
        assert!(!bridge.lock().unwrap().closed);

        // Switching workspaces replaces Host and drops DetachedWindow; its OS window must close.
        let mut other = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
        other.workspace = "ws-2".into();
        s.panel_scripts.attach(Some(&other));
        assert!(
            bridge.lock().unwrap().closed,
            "dropping Host / DetachedWindow must close its floating window"
        );

        // Poisoning the bridge mutex must not panic during Drop::drop.
        let mut s2 = crate::init();
        s2.panel_scripts.attach(Some(&backend));
        s2.panel_scripts.packages.push(pkg.clone());
        s2.panel_scripts.start_for_test(&pkg, vec![(
            "init.js".to_owned(),
            "const ui = require('@rune/ui'); module.exports = { render() { return ui.text('USD'); } };".to_owned(),
        )], &s2.wake);
        s2.panel_scripts.active = Some(pkg.id.clone());
        detach_active(&mut s2, &mut tx);
        let poisoned_bridge = s2
            .panel_scripts
            .detached
            .get("neuralnomads.usd")
            .unwrap()
            .bridge
            .clone();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = poisoned_bridge.lock().unwrap();
            panic!("poison bridge mutex");
        }));
        assert!(poisoned_bridge.is_poisoned());
        s2.panel_scripts.attach(Some(&other));
        assert!(lock_bridge(&poisoned_bridge).closed);
    }

    #[test]
    fn detached_panel_suspends_docked_copy_until_reattach_and_replays_missed_signals() {
        let mut s = crate::init();
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
        backend.workspace = "ws-1".into();
        backend.session = "ses-1".into();
        s.panel_scripts.attach(Some(&backend));

        let mut pkg = sample_package("neuralnomads.usd");
        pkg.permissions = vec![
            "session.context".into(),
            "panel.notes".into(),
            "repository.worktrees.read".into(),
        ];
        let script = r#"
            const ui = require('@rune/ui');
            const cn = require('@codenomad');
            let ticks = 0;
            let notes = 0;
            let worktrees = 0;
            let notesSession = "";
            let worktreesSession = "";
            setInterval(() => { ticks += 1; }, 10);
            cn.notes.changed.Connect(() => {
                notes += 1;
                notesSession = cn.context().sessionId ?? "";
            });
            cn.worktrees.changed.Connect(() => {
                worktrees += 1;
                worktreesSession = cn.context().sessionId ?? "";
            });
            module.exports = {
                status() {
                    return `ticks:${ticks} notes:${notes}@${notesSession} worktrees:${worktrees}@${worktreesSession}`;
                },
                render() {
                    return ui.text(`ticks:${ticks}`);
                }
            };
        "#;
        let modules = vec![("init.js".to_owned(), script.to_owned())];
        s.panel_scripts.packages.push(pkg.clone());
        s.panel_scripts.start_for_test(&pkg, modules, &s.wake);
        s.panel_scripts.active = Some(pkg.id.clone());

        let read_status = |s: &State| -> String {
            s.panel_scripts
                .panels
                .get("neuralnomads.usd")
                .unwrap()
                .panel
                .script()
                .query("status", [])
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        };

        let mut tx = Tx::default();
        super::super::poll(&mut s, 0.0, &mut tx);
        super::super::poll(&mut s, 0.05, &mut tx);
        let before_detach = read_status(&s);
        assert!(
            before_detach.starts_with("ticks:1 "),
            "docked timer should run before detach, got {before_detach}"
        );

        // Seed docked viewport state so we can verify detach clears it.
        s.panel_scripts
            .panels
            .get("neuralnomads.usd")
            .unwrap()
            .lent
            .shared
            .viewport_states
            .lock()
            .unwrap()
            .insert("usd".into(), serde_json::json!({"status": "connected"}));

        detach_active(&mut s, &mut tx);
        assert!(
            s.panel_scripts
                .panels
                .get("neuralnomads.usd")
                .unwrap()
                .lent
                .shared
                .viewport_states
                .lock()
                .unwrap()
                .is_empty(),
            "detaching must reset docked viewport state and streams"
        );

        // While detached, switch conversation to ses-2 and fire signals; docked copy must stay suspended.
        s.panel_scripts.backend.as_mut().unwrap().session = "ses-2".into();
        super::super::poll(&mut s, 0.15, &mut tx);
        super::super::poll(&mut s, 0.25, &mut tx);
        s.panel_scripts.notes_changed("neuralnomads.usd");
        s.panel_scripts.worktrees_changed("ws-1");
        super::super::poll(&mut s, 0.35, &mut tx);
        assert_eq!(
            read_status(&s),
            "ticks:1 notes:0@ worktrees:0@",
            "docked copy must stay suspended while detached"
        );
        {
            let b = lock_bridge(
                &s.panel_scripts
                    .detached
                    .get("neuralnomads.usd")
                    .unwrap()
                    .bridge,
            );
            assert!(b.notes_changed && b.worktrees_changed);
            assert_eq!(b.session.as_deref(), Some("ses-2"));
        }

        // Single production poll() after reattach must update sessionId BEFORE replaying signals
        // AND resume docked timers in the same tick.
        request_reattach_for_test(s.panel_scripts.detached.get("neuralnomads.usd").unwrap());
        super::super::poll(&mut s, 0.45, &mut tx);
        let after_reattach = read_status(&s);
        assert!(
            after_reattach.contains("notes:1@ses-2")
                && after_reattach.contains("worktrees:1@ses-2"),
            "reattaching must update context before replaying missed signals, got {after_reattach}"
        );
        assert!(
            !after_reattach.starts_with("ticks:1 "),
            "docked timer must resume in the same poll tick on reattach, got {after_reattach}"
        );
    }

    #[test]
    fn os_close_of_detached_window_resumes_docked_copy() {
        let mut s = crate::init();
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
        backend.workspace = "ws-1".into();
        backend.session = "ses-1".into();
        s.panel_scripts.attach(Some(&backend));

        let mut pkg = sample_package("neuralnomads.usd");
        pkg.permissions = vec!["session.context".into(), "panel.notes".into()];
        let script = r#"
            const ui = require('@rune/ui');
            const cn = require('@codenomad');
            let ticks = 0;
            let notes = 0;
            setInterval(() => { ticks += 1; }, 10);
            cn.notes.changed.Connect(() => { notes += 1; });
            module.exports = {
                status() { return `ticks:${ticks} notes:${notes}`; },
                render() { return ui.text(`ticks:${ticks}`); }
            };
        "#;
        s.panel_scripts.packages.push(pkg.clone());
        s.panel_scripts.start_for_test(
            &pkg,
            vec![("init.js".to_owned(), script.to_owned())],
            &s.wake,
        );
        s.panel_scripts.active = Some(pkg.id.clone());

        let mut tx = Tx::default();
        super::super::poll(&mut s, 0.0, &mut tx);
        super::super::poll(&mut s, 0.05, &mut tx);
        detach_active(&mut s, &mut tx);
        s.panel_scripts.notes_changed("neuralnomads.usd");
        super::super::poll(&mut s, 0.15, &mut tx);

        // Simulate user closing the floating OS window via title bar X without clicking Reattach.
        simulate_os_close_for_test(
            s.panel_scripts
                .detached
                .get_mut("neuralnomads.usd")
                .unwrap(),
        );
        super::super::poll(&mut s, 0.25, &mut tx);
        assert!(!s.panel_scripts.is_detached("neuralnomads.usd"));
        assert_eq!(
            s.panel_scripts.active, None,
            "OS close resumes docked copy without forcing the right panel onto the script tab"
        );
        let status = s
            .panel_scripts
            .panels
            .get("neuralnomads.usd")
            .unwrap()
            .panel
            .script()
            .query("status", [])
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned();
        assert!(
            status.contains("notes:1") && !status.starts_with("ticks:1 "),
            "OS close must resume docked copy and replay missed signals, got {status}"
        );
    }

    #[test]
    fn viewport_stream_recovers_after_detach_and_reattach() {
        use crate::files::test_http::{Http, wait};
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        crate::platform::block_on(async {
            let http = Http::new().await;
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let stream_port = listener.local_addr().unwrap().port();
            let connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let active_conns = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let conns_clone = connections.clone();
            let active_clone = active_conns.clone();
            let tcp_server = tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let count = conns_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                    let active = active_clone.clone();
                    active.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    tokio::spawn(async move {
                        let (reader, mut writer) = stream.into_split();
                        let mut lines = BufReader::new(reader).lines();
                        let _ = lines.next_line().await;
                        let body = format!(r#"{{"status":"ok","conn":{count}}}"#);
                        let mut pkt = Vec::with_capacity(5 + body.len());
                        pkt.push(2u8); // TAG_STATE_JSON
                        pkt.extend_from_slice(&(body.len() as u32).to_le_bytes());
                        pkt.extend_from_slice(body.as_bytes());
                        let _ = writer.write_all(&pkt).await;
                        let _ = writer.flush().await;
                        // Hold connection until client closes it.
                        while let Ok(Some(_)) = lines.next_line().await {}
                        active.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                    });
                }
            });

            let mut s = crate::init();
            let mut backend = http.backend.clone();
            backend.workspace = "ws-1".into();
            backend.session = "ses-1".into();
            s.panel_scripts.attach(Some(&backend));

            // Panel only queries viewport.state once at init and listens to pushed viewport.changed events.
            let pkg = sample_package("neuralnomads.usd");
            let script = r#"
                const ui = require('@rune/ui');
                const cn = require('@codenomad');
                let lastConn = 0;
                let changedCount = 0;
                cn.viewport.changed.Connect((e) => {
                    changedCount += 1;
                    if (e && e.state && e.state.conn) {
                        lastConn = e.state.conn;
                    }
                });
                cn.viewport.state({ integration: "usd" });
                module.exports = {
                    status() { return `conn:${lastConn} events:${changedCount}`; },
                    render() { return ui.text(`conn:${lastConn}`); }
                };
            "#;
            let mut tx = Tx::default();
            // Establish the active session before loading the panel, matching production poll().
            super::super::poll(&mut s, 0.0, &mut tx);
            s.panel_scripts.packages.push(pkg.clone());
            s.panel_scripts.start_for_test(
                &pkg,
                vec![("init.js".to_owned(), script.to_owned())],
                &s.wake,
            );
            s.panel_scripts.active = Some(pkg.id.clone());

            let state_reply = serde_json::json!({
                "status": "ok",
                "direct_stream": { "port": stream_port, "token": "tok-1" }
            });
            super::super::poll(&mut s, 0.01, &mut tx);
            let req1 = http.accept().await;
            assert!(
                req1.header
                    .starts_with("POST /api/panel-scripts/neuralnomads.usd/call ")
            );
            req1.reply(200, state_reply.clone()).await;

            // Wait until initial docked TCP direct stream connects and pushes conn:1.
            wait(async {
                loop {
                    super::super::poll(&mut s, 0.05, &mut tx);
                    let status = s
                        .panel_scripts
                        .panels
                        .get("neuralnomads.usd")
                        .unwrap()
                        .panel
                        .script()
                        .query("status", [])
                        .unwrap()
                        .as_str()
                        .unwrap()
                        .to_owned();
                    if status.starts_with("conn:1 ") {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await;

            // Detaching closes the docked TCP direct stream.
            detach_active(&mut s, &mut tx);
            wait(async {
                while active_conns.load(std::sync::atomic::Ordering::SeqCst) != 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await;

            // Reattaching via production poll() automatically refreshes viewport.state and reconnects TCP.
            request_reattach_for_test(s.panel_scripts.detached.get("neuralnomads.usd").unwrap());
            super::super::poll(&mut s, 0.15, &mut tx);
            let req2 = http.accept().await;
            assert!(
                req2.header
                    .starts_with("POST /api/panel-scripts/neuralnomads.usd/call ")
            );
            req2.reply(200, state_reply).await;

            wait(async {
                loop {
                    super::super::poll(&mut s, 0.2, &mut tx);
                    let status = s
                        .panel_scripts
                        .panels
                        .get("neuralnomads.usd")
                        .unwrap()
                        .panel
                        .script()
                        .query("status", [])
                        .unwrap()
                        .as_str()
                        .unwrap()
                        .to_owned();
                    if status.starts_with("conn:2 ") {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await;
            assert!(
                s.panel_scripts
                    .panels
                    .get("neuralnomads.usd")
                    .unwrap()
                    .lent
                    .shared
                    .direct_streams
                    .lock()
                    .unwrap()
                    .contains_key("usd"),
                "docked panel must hold a live direct viewport stream after redock"
            );

            tcp_server.abort();
        });
    }

    #[test]
    fn in_flight_docked_requests_are_settled_as_cancelled_while_detached() {
        use crate::files::test_http::{Http, wait};

        crate::platform::block_on(async {
            let http = Http::new().await;
            let mut s = crate::init();
            let mut backend = http.backend.clone();
            backend.workspace = "ws-1".into();
            backend.session = "ses-1".into();
            s.panel_scripts.attach(Some(&backend));

            let mut pkg = sample_package("neuralnomads.usd");
            pkg.permissions = vec![
                "session.context".into(),
                "composer.prefill".into(),
                "repository.workItems.read".into(),
                "repository.worktrees.write".into(),
            ];
            let script = r#"
                const ui = require('@rune/ui');
                const cn = require('@codenomad');
                let prefill = "pending";
                let workItem = "pending";
                let worktree = "pending";
                module.exports = {
                    startAll() {
                        cn.composer.prefill({ text: "should-not-insert" }).then((r) => { prefill = String(r); });
                        cn.workItems.open({ kind: "issue", number: 1, repository: "org/repo" }).then((r) => { workItem = String(r); });
                        cn.worktrees.open({ kind: "issue", number: 1, repository: "org/repo" }).then((r) => { worktree = String(r); });
                    },
                    status() { return `${prefill}|${workItem}|${worktree}`; },
                    render() { return ui.text("req"); }
                };
            "#;
            s.panel_scripts.packages.push(pkg.clone());
            s.panel_scripts.start_for_test(
                &pkg,
                vec![("init.js".to_owned(), script.to_owned())],
                &s.wake,
            );
            s.panel_scripts.active = Some(pkg.id.clone());

            let mut tx = Tx::default();
            super::super::poll(&mut s, 0.0, &mut tx);
            s.panel_scripts
                .panels
                .get("neuralnomads.usd")
                .unwrap()
                .panel
                .script()
                .call("startAll", [])
                .unwrap();

            // Capture both in-flight HTTP calls before detaching; prefill is already queued synchronously.
            let r1 = http.accept().await;
            let r2 = http.accept().await;

            // Detaching cancels the already-queued Prefill request immediately.
            detach_active(&mut s, &mut tx);

            // Now complete both in-flight docked RPCs while the panel is detached.
            for req in [r1, r2] {
                if req.body["method"] == "workItems.open" {
                    req.reply(
                        200,
                        serde_json::json!({"status": "ok", "url": "https://github.com/org/repo/issues/1"}),
                    )
                    .await;
                } else {
                    req.reply(
                        200,
                        serde_json::json!({
                            "status": "confirm",
                            "target": {"kind": "issue", "number": 1, "repository": "org/repo"},
                            "plan": {"branch": "issue-1", "checkout": "/repo-wt"}
                        }),
                    )
                    .await;
                }
            }

            // Wait for the late in-flight RPCs to enqueue and be cancelled by suspended poll_panels.
            wait(async {
                for i in 0..40 {
                    super::super::poll(&mut s, 0.1 + f64::from(i) * 0.01, &mut tx);
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await;

            assert_eq!(s.draft.text, "", "cancelled prefill must not mutate draft");
            assert!(
                s.panel_scripts.worktree_confirmation.is_none(),
                "cancelled worktree request must not open docked confirmation dialog"
            );

            // Reattach so the docked script runs its microtasks and observes the settled statuses.
            request_reattach_for_test(s.panel_scripts.detached.get("neuralnomads.usd").unwrap());
            super::super::poll(&mut s, 1.0, &mut tx);
            let status = s
                .panel_scripts
                .panels
                .get("neuralnomads.usd")
                .unwrap()
                .panel
                .script()
                .query("status", [])
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned();
            assert_eq!(
                status, "cancelled|unavailable|changed",
                "suspended docked requests must resolve to documented status strings, not null"
            );
        });
    }

    #[test]
    fn cache_park_closes_detached_windows_and_resumes_docked_on_return() {
        let mut s = crate::init();
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
        backend.workspace = "ws-1".into();
        backend.session = "ses-1".into();
        s.panel_scripts.attach(Some(&backend));

        let pkg = sample_package("neuralnomads.usd");
        let script = r#"
            const ui = require('@rune/ui');
            let ticks = 0;
            setInterval(() => { ticks += 1; }, 10);
            module.exports = {
                ticks() { return ticks; },
                render() { return ui.text(`ticks:${ticks}`); }
            };
        "#;
        s.panel_scripts.packages.push(pkg.clone());
        s.panel_scripts.start_for_test(
            &pkg,
            vec![("init.js".to_owned(), script.to_owned())],
            &s.wake,
        );
        s.panel_scripts.active = Some(pkg.id.clone());

        let mut tx = Tx::default();
        super::super::poll(&mut s, 0.0, &mut tx);
        super::super::poll(&mut s, 0.05, &mut tx);
        detach_active(&mut s, &mut tx);
        let bridge = s
            .panel_scripts
            .detached
            .get("neuralnomads.usd")
            .unwrap()
            .bridge
            .clone();
        assert!(!lock_bridge(&bridge).closed);

        // Temporary observation parks (`Cache::park`) must preserve active detached windows.
        let temp_parked = crate::workspace::Cache::park_for_test(&mut s);
        assert!(
            !lock_bridge(&bridge).closed,
            "Cache::park must preserve detached panel windows during background tab observation"
        );
        assert!(temp_parked.has_detached_panel_scripts_for_test());
        temp_parked.apply(&mut s);
        assert!(s.panel_scripts.is_detached("neuralnomads.usd"));

        // Actual tab switches (`Cache::take`) must close detached windows so they never orphan across tabs.
        let parked = crate::workspace::Cache::take(&mut s);
        assert!(
            lock_bridge(&bridge).closed,
            "Cache::take must close detached panel windows"
        );
        assert!(!parked.has_detached_panel_scripts_for_test());

        // Returning to the parked tab resumes the docked panel cleanly.
        parked.apply(&mut s);
        super::super::poll(&mut s, 0.25, &mut tx);
        let ticks = s
            .panel_scripts
            .panels
            .get("neuralnomads.usd")
            .unwrap()
            .panel
            .script()
            .query("ticks", [])
            .unwrap();
        assert_ne!(ticks, codenomad_panel_script::Data::Number(1.0));
    }

    #[test]
    fn detached_floating_window_follows_user_dark_preference_and_system_dark_auto() {
        let mut s = crate::init();
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
        backend.workspace = "ws-1".into();
        backend.session = "ses-1".into();
        s.panel_scripts.attach(Some(&backend));
        crate::settings::fixture_appearance(&mut s, "light", "classic", "auto");
        crate::settings::fixture_state(
            &mut s,
            serde_json::json!({
                "appearancePreferences": {
                    "mode": "dark",
                    "light": { "scheme": { "id": "light" } },
                    "dark": { "scheme": { "id": "classic" } }
                }
            }),
        );

        let pkg = sample_package("neuralnomads.usd");
        let script = r#"
            const ui = require('@rune/ui');
            const cn = require('@codenomad');
            let lastRenderDark = null;
            module.exports = {
                status() {
                    return `render:${lastRenderDark}|ctx:${cn.context().appearance}`;
                },
                render(view) {
                    lastRenderDark = view.dark;
                    return ui.text(`render:${view.dark}`);
                }
            };
        "#;
        let modules = vec![("init.js".to_owned(), script.to_owned())];
        s.panel_scripts.packages.push(pkg.clone());
        s.panel_scripts
            .start_for_test(&pkg, modules.clone(), &s.wake);
        s.panel_scripts.active = Some(pkg.id.clone());

        let mut tx = Tx::default();
        detach_active(&mut s, &mut tx);
        let bridge = s
            .panel_scripts
            .detached
            .get("neuralnomads.usd")
            .unwrap()
            .bridge
            .clone();
        assert!(
            lock_bridge(&bridge).dark,
            "detach_active must seed bridge dark state from resolved preferences"
        );

        // Polling the main window outside view() must preserve dark user preference on bridge.
        super::super::poll(&mut s, 0.0, &mut tx);
        assert!(
            lock_bridge(&bridge).dark,
            "main-window poll must not overwrite bridge.dark with false outside view()"
        );

        let mut floating = FloatingState::default();
        floating.title = pkg.name.clone();
        floating.pending = Some((backend, pkg, modules));
        floating.session_cell = Rc::new(RefCell::new(Some("ses-1".into())));
        floating.bridge = bridge.clone();
        floating.shared = Some(s.settings.shared.clone());
        setup_floating(&mut floating, Arc::new(|| {}));

        // Explicit dark user preference wins on a light OS (`Env::new(false, 1.0)`).
        let mut rt = rune::Runtime::new(
            floating,
            render_floating,
            (480.0, 360.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        assert!(lock_bridge(&bridge).dark);
        poll_floating(&mut rt.state, 0.0, &mut tx);
        let status = rt
            .state
            .panel
            .as_ref()
            .unwrap()
            .script()
            .query("status", [])
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(status, "render:true|ctx:dark");

        // Main-window poll still keeps dark=true after floating render.
        super::super::poll(&mut s, 0.05, &mut tx);
        assert!(lock_bridge(&bridge).dark);

        // Switching user preference to `system` (auto) follows light OS first, then dark OS.
        crate::settings::fixture_state(
            &mut s,
            serde_json::json!({
                "appearancePreferences": {
                    "mode": "system",
                    "light": { "scheme": { "id": "light" } },
                    "dark": { "scheme": { "id": "classic" } }
                }
            }),
        );
        rt.invalidate();
        rt.frame(0.1);
        assert!(!lock_bridge(&bridge).dark);
        poll_floating(&mut rt.state, 0.1, &mut tx);
        let status = rt
            .state
            .panel
            .as_ref()
            .unwrap()
            .script()
            .query("status", [])
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(status, "render:false|ctx:light");

        rt.set_system_dark(true);
        rt.frame(0.2);
        assert!(lock_bridge(&bridge).dark);
        // Main-window poll outside view() must preserve OS dark mode noted during render_with.
        super::super::poll(&mut s, 0.2, &mut tx);
        assert!(lock_bridge(&bridge).dark);
        poll_floating(&mut rt.state, 0.2, &mut tx);
        let status = rt
            .state
            .panel
            .as_ref()
            .unwrap()
            .script()
            .query("status", [])
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(status, "render:true|ctx:dark");

        // Fallback without shared preferences still follows OS dark mode.
        let mut fallback = FloatingState::default();
        fallback.title = "Fallback".into();
        let fallback_bridge = fallback.bridge.clone();
        let mut fallback_rt = rune::Runtime::new(
            fallback,
            render_floating,
            (480.0, 360.0),
            rune::Env::new(true, 1.0),
        );
        fallback_rt.frame(0.0);
        assert!(lock_bridge(&fallback_bridge).dark);
    }
}
