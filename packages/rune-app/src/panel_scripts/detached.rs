//! Floating secondary native windows for detached right-panel extensions.
//! Any PsychoScript right-panel extension can detach from the narrow right-panel column into its
//! own resizable OS window (e.g. on a second monitor) and reattach back to the right panel in one
//! click while sharing the active session, locale, appearance, and composer/navigation actions.

#[cfg(not(test))]
use std::cell::RefCell;
use std::{
    rc::Rc,
    sync::{Arc, Mutex},
};

use codenomad_client::panel_scripts::Package;
#[cfg(not(test))]
use codenomad_panel_script::{Context, Panel};
use rune::Tx;
#[cfg(not(test))]
use rune::{Cx, El};
use rune_theme_codenomad::layout;
#[cfg(not(test))]
use rune_theme_codenomad::{layout::Layout, settings, status_panel};

#[cfg(not(test))]
use super::runtime::{Lent, Request, build_panel};
#[cfg(not(test))]
use crate::strings;
use crate::{State, backend::Backend};

#[derive(Default)]
struct Bridge {
    session: Option<String>,
    locale: &'static str,
    dark: bool,
    reattach: bool,
    closed: bool,
    prefills: Vec<String>,
    shows: Vec<String>,
    worktrees_changed: bool,
    notes_changed: bool,
    window_wake: Option<codenomad_client::Wake>,
}

pub(super) struct DetachedWindow {
    digest: String,
    window: Option<rune::WindowHandle>,
    lifetime: Rc<()>,
    bridge: Arc<Mutex<Bridge>>,
}

impl DetachedWindow {
    pub(super) fn worktrees_changed(&self) {
        let mut bridge = self.bridge.lock().unwrap();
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
        let mut bridge = self.bridge.lock().unwrap();
        bridge.notes_changed = true;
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
        self.bridge.lock().unwrap().closed = true;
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

#[cfg(not(test))]
struct FloatingState {
    title: String,
    pending: Option<(Backend, Package, Vec<(String, String)>)>,
    panel: Option<Panel>,
    lent: Option<Rc<Lent>>,
    session_cell: Rc<RefCell<Option<String>>>,
    fields: codenomad_panel_script::Fields,
    bridge: Arc<Mutex<Bridge>>,
    _lifetime: Rc<()>,
    main_wake: Option<codenomad_client::Wake>,
    confirmation: Option<super::confirmation::Pending>,
}

#[cfg(not(test))]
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
            _lifetime: Rc::new(()),
            main_wake: None,
            confirmation: None,
        }
    }
}

#[cfg(not(test))]
fn setup_floating(state: &mut FloatingState, wake: rune::Waker) {
    let floating_wake: codenomad_client::Wake = Arc::new(move || wake());
    state.bridge.lock().unwrap().window_wake = Some(floating_wake.clone());
    if let Some((backend, package, modules)) = state.pending.take() {
        let (panel, lent) = build_panel::<FloatingState>(
            backend,
            &package,
            modules,
            state.session_cell.clone(),
            &floating_wake,
            |s: &mut FloatingState| &mut s.fields,
        );
        state.panel = Some(panel);
        state.lent = Some(lent);
    }
}

#[cfg(not(test))]
fn render_floating(state: &FloatingState, cx: &mut Cx<FloatingState>) -> El {
    let locale = {
        let b = state.bridge.lock().unwrap();
        if b.locale.is_empty() { "en" } else { b.locale }
    };
    let title = state.title.clone();
    layout::render(cx, |_| {
        let dark = layout::dark();
        let reattach_label =
            strings::with_locale(locale, || strings::t("panelExtensions.reattach"));
        let reattach =
            status_panel::reattach_trigger(reattach_label, |s: &mut FloatingState, _| {
                s.bridge.lock().unwrap().reattach = true;
                if let Some(wake) = &s.main_wake {
                    wake();
                }
            });
        let body = state.panel.as_ref().map_or_else(rune::el, |panel| {
            panel
                .script()
                .render_uncached::<FloatingState>("render", dark)
        });
        let body = status_panel::detached_panel_window(&title, reattach, body);
        let overlay = state.confirmation.as_ref().map(|pending| {
            strings::with_locale(locale, || {
                super::confirmation::dialog(
                    pending,
                    |s: &mut FloatingState, _| {
                        if let Some(pending) = s.confirmation.take() {
                            let b = s.bridge.lock().unwrap();
                            if b.session.as_deref() != Some(pending.session.as_str()) || b.reattach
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
    })
    .locale_direction(locale)
}

#[cfg(not(test))]
fn poll_floating(state: &mut FloatingState, now: f64, tx: &mut Tx) -> bool {
    let (session, locale, dark, worktrees_changed, notes_changed) = {
        let mut b = state.bridge.lock().unwrap();
        (
            b.session.clone(),
            if b.locale.is_empty() { "en" } else { b.locale },
            b.dark,
            std::mem::take(&mut b.worktrees_changed),
            std::mem::take(&mut b.notes_changed),
        )
    };
    if notes_changed && let Some(panel) = &state.panel {
        panel.notes_changed();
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
        if worktrees_changed {
            panel.worktrees_changed();
        }
        panel.set_context(Context {
            session_id: session,
            locale: locale.to_owned(),
            dark,
            floating: true,
            wide: true,
        });
        if let Some(lent) = &state.lent {
            for (integration, pushed) in lent.drain_pushed_states() {
                panel.viewport_state_pushed(&integration, codenomad_panel_script::data(&pushed));
                changed = true;
            }
            if lent.changed() {
                panel.redraw();
                changed = true;
            }
            let requests = lent.drain_requests();
            if !requests.is_empty() {
                let mut b = state.bridge.lock().unwrap();
                for req in requests {
                    match req {
                        Request::Prefill(text, done) => {
                            b.prefills.push(text);
                            done.complete("added");
                        }
                        Request::Show(session_id) => {
                            b.shows.push(session_id);
                        }
                        Request::OpenWorkItem(url, done) => {
                            super::runtime::open_work_item(&url, done, tx)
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
        changed |= panel.script().poll(now, tx);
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
    if let Some(running) = s.panel_scripts.panels.get(&id) {
        running.suspend();
    }
    let locale = crate::settings::app_locale(s);
    let dark = layout::dark();
    let session = s.panel_scripts.session.borrow().clone();
    let wake = s.wake.clone();
    let detached = open_detached_window(backend, package, modules, session, locale, dark, wake);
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

fn open_detached_window(
    backend: Backend,
    package: Package,
    modules: Vec<(String, String)>,
    session: Option<String>,
    locale: &'static str,
    dark: bool,
    main_wake: codenomad_client::Wake,
) -> DetachedWindow {
    let lifetime = Rc::new(());
    let bridge = Arc::new(Mutex::new(Bridge {
        session: session.clone(),
        locale,
        dark,
        reattach: false,
        closed: false,
        prefills: Vec::new(),
        shows: Vec::new(),
        notes_changed: false,
        window_wake: None,
        worktrees_changed: false,
    }));

    let digest = package.digest.clone();
    #[cfg(test)]
    let window = {
        let _ = (backend, package, modules, main_wake);
        // Keep one synthetic strong reference in tests so lifecycle tests exercise detach/reattach
        // without opening a real OS window.
        None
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
            _lifetime: lifetime.clone(),
            main_wake: Some(main_wake),
            confirmation: None,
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
        let mut b = entry.bridge.lock().unwrap();
        if b.session != session || b.locale != locale || b.dark != dark {
            b.session = session.clone();
            b.locale = locale;
            b.dark = dark;
            if let Some(wake) = &b.window_wake {
                wake();
            }
            changed = true;
        }
        prefills.append(&mut b.prefills);
        shows.append(&mut b.shows);
        if b.reattach {
            reattach_ids.push(id.clone());
        } else if !alive && entry.window.is_some() {
            dead_ids.push(id.clone());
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
            running.resume();
        }
        changed = true;
    }
    for id in reattach_ids {
        if let Some(mut entry) = s.panel_scripts.detached.remove(&id) {
            entry.close();
        }
        if let Some(running) = s.panel_scripts.panels.get(&id) {
            running.resume();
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
    changed
}

#[cfg(test)]
pub(super) fn request_reattach_for_test(entry: &DetachedWindow) {
    entry.bridge.lock().unwrap().reattach = true;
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
            "integration.viewport".into(),
            "panel.notes".into(),
            "repository.worktrees.read".into(),
        ];
        let script = r#"
            const ui = require('@rune/ui');
            const cn = require('@codenomad');
            let ticks = 0;
            let notes = 0;
            let worktrees = 0;
            setInterval(() => { ticks += 1; }, 10);
            cn.notes.changed.Connect(() => { notes += 1; });
            cn.worktrees.changed.Connect(() => { worktrees += 1; });
            module.exports = {
                status() {
                    return `ticks:${ticks} notes:${notes} worktrees:${worktrees}`;
                },
                render() {
                    return ui.text(`ticks:${ticks} notes:${notes} worktrees:${worktrees}`);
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
        super::super::runtime::poll_panels(&mut s, Some("ses-1".into()), false, 0.0, &mut tx);
        super::super::runtime::poll_panels(&mut s, Some("ses-1".into()), false, 0.05, &mut tx);
        let before_detach = read_status(&s);
        assert!(
            before_detach.contains("ticks:1"),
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

        // While detached, polling main window and firing signals must not run the docked copy.
        super::super::runtime::poll_panels(&mut s, Some("ses-1".into()), false, 0.15, &mut tx);
        super::super::runtime::poll_panels(&mut s, Some("ses-1".into()), false, 0.25, &mut tx);
        s.panel_scripts.notes_changed("neuralnomads.usd");
        s.panel_scripts.worktrees_changed("ws-1");
        super::super::runtime::poll_panels(&mut s, Some("ses-1".into()), false, 0.35, &mut tx);
        let while_detached = read_status(&s);
        assert_eq!(
            while_detached, "ticks:1 notes:0 worktrees:0",
            "docked copy must stay suspended while detached"
        );
        {
            let b = s
                .panel_scripts
                .detached
                .get("neuralnomads.usd")
                .unwrap()
                .bridge
                .lock()
                .unwrap();
            assert!(b.notes_changed && b.worktrees_changed);
        }

        // Reattaching resumes docked polling and replays missed signals.
        request_reattach_for_test(s.panel_scripts.detached.get("neuralnomads.usd").unwrap());
        poll_detached(&mut s, Some("ses-1".into()), "en", true, &mut tx);
        super::super::runtime::poll_panels(&mut s, Some("ses-1".into()), false, 0.45, &mut tx);
        let after_reattach = read_status(&s);
        assert!(
            after_reattach.contains("notes:1") && after_reattach.contains("worktrees:1"),
            "reattaching must replay missed notes/worktrees signals, got {after_reattach}"
        );
        assert!(
            !after_reattach.contains("ticks:1 "),
            "docked timer must resume after reattach, got {after_reattach}"
        );
    }
}
