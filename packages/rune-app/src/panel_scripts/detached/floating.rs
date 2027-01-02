//! Floating window state, setup, rendering, and polling for detached right-panel extensions.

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

use super::super::runtime::{Lent, LinkTarget, Request, build_panel};
use super::{Bridge, lock_bridge};
use crate::{backend::Backend, strings};

pub(super) struct FloatingState {
    pub(super) title: String,
    pub(super) pending: Option<(Backend, Package, Vec<(String, String)>)>,
    pub(super) panel: Option<Panel>,
    pub(super) lent: Option<Rc<Lent>>,
    pub(super) session_cell: Rc<RefCell<Option<String>>>,
    pub(super) fields: codenomad_panel_script::Fields,
    pub(super) bridge: Arc<Mutex<Bridge>>,
    pub(super) shared: Option<Rc<RefCell<crate::settings::Preferences>>>,
    pub(super) _lifetime: Option<Rc<()>>,
    pub(super) main_wake: Option<codenomad_client::Wake>,
    pub(super) confirmation: Option<super::super::confirmation::Pending>,
    pub(super) window_width: Option<f32>,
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
            super::super::viewport_stream::reset(&lent.shared);
        }
        drop(self.panel.take());
        drop(self.lent.take());
        if let Some(wake) = self.main_wake.take() {
            wake();
        }
    }
}

pub(super) fn setup_floating(state: &mut FloatingState, wake: rune::Waker) {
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

pub(super) fn render_floating(state: &FloatingState, cx: &mut Cx<FloatingState>) -> El {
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
                    super::super::viewport_stream::reset(&lent.shared);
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
                let prev_wide = prev.is_none_or(|w| w >= super::super::WIDE_THRESHOLD);
                let next_wide = width >= super::super::WIDE_THRESHOLD;
                if prev_wide == next_wide {
                    tx.live_only();
                } else if let Some(panel) = &s.panel {
                    panel.redraw();
                }
            },
        );
        let overlay = state.confirmation.as_ref().map(|pending| {
            strings::with_locale(locale, || {
                super::super::confirmation::dialog(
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

pub(super) fn poll_floating(state: &mut FloatingState, now: f64, tx: &mut Tx) -> bool {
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
            super::super::viewport_stream::reset(&lent.shared);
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
                .is_none_or(|w| w >= super::super::WIDE_THRESHOLD),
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
                            super::super::runtime::open_work_item::<FloatingState>(&url, done, tx)
                        }
                        Request::CopyText(text, done) => {
                            super::super::runtime::copy_text::<FloatingState>(text, done, tx)
                        }
                        Request::OpenLink(LinkTarget::Url(url), done) => {
                            super::super::runtime::open_work_item::<FloatingState>(&url, done, tx)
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
        let format_override = state
            .shared
            .as_ref()
            .and_then(|shared| shared.borrow().format_locale_override());
        let (script_changed, next_badge) = strings::with_locales(locale, format_override, || {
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
