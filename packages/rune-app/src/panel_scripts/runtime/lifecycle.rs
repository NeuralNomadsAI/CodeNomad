use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use codenomad_client::{bounded, panel_scripts::Package};
use codenomad_panel_script::{Context, Panel, Permission, Sources};
use rune::{El, ImageCache, Tx};

use super::super::{FailedLoad, Host, RETRY_DELAY_SECS, WIDE_THRESHOLD, confirmation, settled};
use super::{
    Lent, Modules, Request, actions::cancel_requests, copy_text, open_panel_link, open_work_item,
};
use crate::{State, backend::Backend, platform, strings};

pub(in crate::panel_scripts) struct Running {
    pub(in crate::panel_scripts) digest: String,
    #[cfg(not(target_arch = "wasm32"))]
    package: Package,
    #[cfg(not(target_arch = "wasm32"))]
    modules: Vec<(String, String)>,
    pub(in crate::panel_scripts) panel: Panel,
    pub(in crate::panel_scripts) lent: Rc<Lent>,
    pub(in crate::panel_scripts) badge: RefCell<Option<String>>,
    pending_resume: Cell<bool>,
    suspended_worktrees_changed: Cell<bool>,
    suspended_notes_changed: Cell<bool>,
    suspended_plugin_global: Cell<bool>,
    suspended_plugin_session: Cell<bool>,
    suspended_viewports: RefCell<Vec<String>>,
}

impl Running {
    /// Suspends the docked copy while a detached floating window owns execution: closes any
    /// direct viewport streams, supersedes in-flight viewport RPCs, and cancels pending requests.
    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::panel_scripts) fn suspend(&self) {
        self.pending_resume.set(false);
        let mut epochs = self.lent.shared.viewport_epochs.lock().unwrap();
        let mut viewports = self.suspended_viewports.borrow_mut();
        let mut record_key = |key: &String| {
            if !viewports.iter().any(|existing| existing == key) {
                viewports.push(key.clone());
            }
        };
        for key in epochs.keys() {
            record_key(key);
        }
        for key in self.lent.shared.direct_streams.lock().unwrap().keys() {
            record_key(key);
        }
        for key in self.lent.shared.viewport_states.lock().unwrap().keys() {
            record_key(key);
        }
        for key in self.lent.shared.viewport_rgba.lock().unwrap().keys() {
            record_key(key);
        }
        for key in self.lent.shared.viewport_frames.lock().unwrap().keys() {
            record_key(key);
        }
        drop(viewports);
        for epoch in epochs.values_mut() {
            epoch.state += 1;
        }
        super::super::viewport_stream::reset(&self.lent.shared);
        drop(epochs);
        self.lent.viewport_images.borrow_mut().clear();
        self.drain_cancelled_requests();
        *self.lent.shared.arrived.lock().unwrap() = false;
    }

    pub(in crate::panel_scripts) fn drain_cancelled_requests(&self) {
        let pending = std::mem::take(&mut *self.lent.shared.requests.lock().unwrap());
        cancel_requests(pending);
    }

    pub(in crate::panel_scripts) fn note_suspended_worktrees_changed(&self) {
        self.suspended_worktrees_changed.set(true);
    }

    pub(in crate::panel_scripts) fn note_suspended_notes_changed(&self) {
        self.suspended_notes_changed.set(true);
    }

    pub(in crate::panel_scripts) fn note_suspended_plugin_data(&self, is_global: bool) {
        if is_global {
            self.suspended_plugin_global.set(true);
        } else {
            self.suspended_plugin_session.set(true);
        }
    }

    /// Marks the docked copy to resume on the next `poll_panels` pass, after `set_context` updates
    /// the displayed session.
    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::panel_scripts) fn mark_resumed(&self) {
        self.pending_resume.set(true);
    }

    /// Completes resume after `set_context` has updated the session: cancels any stale in-flight
    /// requests pushed while detached, replays missed signals, and restores suspended viewports.
    fn resume_after_context(&self) -> bool {
        if !self.pending_resume.replace(false) {
            return false;
        }
        self.drain_cancelled_requests();
        self.lent.follow_session();
        if self.suspended_worktrees_changed.replace(false) {
            self.panel.worktrees_changed();
        }
        if self.suspended_notes_changed.replace(false) {
            self.panel.notes_changed();
        }
        if self.suspended_plugin_global.replace(false) {
            self.panel.plugin_data_changed("global", None);
        }
        if self.suspended_plugin_session.replace(false)
            && let Some(active) = self.lent.session.borrow().clone()
        {
            self.panel.plugin_data_changed("session", Some(&active));
        }
        let viewports = std::mem::take(&mut *self.suspended_viewports.borrow_mut());
        for integration in viewports {
            self.lent.refresh_viewport(&integration);
            self.panel.viewport_changed(&integration);
        }
        self.panel.redraw();
        true
    }
}

pub(in crate::panel_scripts) fn build_panel<S: 'static>(
    backend: Backend,
    package: &Package,
    modules: Vec<(String, String)>,
    session: Rc<RefCell<Option<String>>>,
    dark: bool,
    wake: &codenomad_client::Wake,
    fields: fn(&mut S) -> &mut codenomad_panel_script::Fields,
) -> (Panel, Rc<Lent>) {
    let permissions: Vec<Permission> = package
        .permissions
        .iter()
        .filter_map(|name| Permission::parse(name))
        .collect();
    let mut sources = Sources::new();
    for (name, text) in modules {
        sources = sources.with(name, text);
    }
    let lent = Rc::new(Lent {
        backend,
        id: package.id.clone(),
        digest: package.digest.clone(),
        shared: Arc::default(),
        session: session.clone(),
        cache: ImageCache::new(wake.clone()),
        images: RefCell::default(),
        viewport_images: RefCell::default(),
        ready: Cell::new(0),
        wake: wake.clone(),
    });
    let context = Context {
        session_id: session.borrow().clone(),
        locale: strings::locale().to_owned(),
        dark,
        ..Context::default()
    };
    let panel = Panel::with_fields::<S>(
        &package.id,
        sources,
        &permissions,
        context,
        lent.clone(),
        fields,
    );
    panel.script().set_waker(wake.clone());
    (panel, lent)
}

impl Host {
    pub(in crate::panel_scripts) fn session_id(&self) -> Option<&str> {
        self.backend
            .as_ref()
            .map(|backend| backend.session.as_str())
            .filter(|id| !id.is_empty())
    }

    pub(in crate::panel_scripts) fn active_panel(&self) -> Option<&Running> {
        self.panels.get(self.active.as_ref()?)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::panel_scripts) fn detach_payload(
        &self,
        id: &str,
    ) -> Option<(Backend, Package, Vec<(String, String)>)> {
        let backend = self.backend.clone()?;
        let running = self.panels.get(id)?;
        Some((backend, running.package.clone(), running.modules.clone()))
    }

    /// The installed packages whose panels run.
    pub(crate) fn enabled(&self) -> impl Iterator<Item = &Package> {
        self.packages
            .iter()
            .filter(|package| package.enabled && self.panels.contains_key(&package.id))
    }

    /// Optional short badge for one panel tab, read from its optional `badge()` export.
    pub(crate) fn tab_badge(&self, id: &str) -> Option<String> {
        self.panels.get(id)?.badge.borrow().clone()
    }

    #[cfg(test)]
    pub(crate) fn start_for_test(
        &mut self,
        package: &Package,
        modules: Vec<(String, String)>,
        wake: &codenomad_client::Wake,
    ) {
        if !self.packages.iter().any(|p| p.id == package.id) {
            self.packages.push(package.clone());
        }
        self.start(package, modules, false, wake);
    }

    fn start(
        &mut self,
        package: &Package,
        modules: Vec<(String, String)>,
        dark: bool,
        wake: &codenomad_client::Wake,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        let panel_modules = modules.clone();
        #[cfg(target_arch = "wasm32")]
        let panel_modules = modules;
        let (panel, lent) = build_panel::<State>(
            backend,
            package,
            panel_modules,
            self.session.clone(),
            dark,
            wake,
            |s: &mut State| &mut s.panel_scripts.fields,
        );
        let badge = panel.tab_badge();
        self.panels.insert(
            package.id.clone(),
            Running {
                digest: package.digest.clone(),
                #[cfg(not(target_arch = "wasm32"))]
                package: package.clone(),
                #[cfg(not(target_arch = "wasm32"))]
                modules,
                panel,
                lent,
                badge: RefCell::new(badge),
                pending_resume: Cell::new(false),
                suspended_worktrees_changed: Cell::new(false),
                suspended_notes_changed: Cell::new(false),
                suspended_plugin_global: Cell::new(false),
                suspended_plugin_session: Cell::new(false),
                suspended_viewports: RefCell::new(Vec::new()),
            },
        );
    }
}

pub(in crate::panel_scripts) fn poll_panels(
    s: &mut State,
    session: Option<String>,
    followed: bool,
    locale: &'static str,
    dark: bool,
    now: f64,
    tx: &mut Tx,
) -> bool {
    let host = &mut *s.panel_scripts;
    let wake = s.wake.clone();
    let mut changed = false;
    let wanted: Vec<Package> = host
        .packages
        .iter()
        .filter(|package| {
            package.enabled
                && !host.panels.contains_key(&package.id)
                && !host.loading.contains_key(&package.id)
                && host
                    .failed_loads
                    .get(&package.id)
                    .map(|failed| failed.digest.as_str())
                    != Some(package.digest.as_str())
        })
        .cloned()
        .collect();
    for package in wanted {
        let Some(backend) = host.backend.clone() else {
            break;
        };
        let ((send, receive), wake, wanted) = (bounded(1), wake.clone(), package.clone());
        platform::spawn(async move {
            let _ = send
                .send(
                    backend
                        .panel_script_sources(&wanted.id, &wanted.digest)
                        .await
                        .map_err(|_| ()),
                )
                .await;
            wake();
        });
        host.loading
            .insert(package.id, (package.digest, host.list_generation, receive));
    }
    let arrived: Vec<(String, String, u64, Modules)> = host
        .loading
        .iter()
        .filter_map(|(id, (digest, generation, receive))| {
            Some((
                id.clone(),
                digest.clone(),
                *generation,
                settled(receive)?.unwrap_or(Err(())),
            ))
        })
        .collect();
    for (id, digest, generation, modules) in arrived {
        host.loading.remove(&id);
        let package = host
            .packages
            .iter()
            .find(|package| package.id == id && package.digest == digest && package.enabled)
            .cloned();
        match (package, modules) {
            (Some(package), Ok(modules)) => {
                strings::with_locale(locale, || host.start(&package, modules, dark, &wake));
                changed = true;
            }
            (Some(_), Err(())) => {
                let retry_once = generation != host.list_generation;
                host.failed_loads
                    .insert(id, FailedLoad { digest, retry_once });
                // A source refusal can race an enable/disable, even at the same digest.
                let due = *host.list_retry_at.get_or_insert(now + RETRY_DELAY_SECS);
                if host.list_demanded {
                    tx.wake_at(due);
                }
                changed = true;
            }
            // Sources of a digest the list no longer has (replaced, e.g. by an integration update, while they
            // loaded): poll again so the current digest, skipped while this one was loading, loads now.
            (None, _) => wake(),
        }
    }
    let _ = followed;
    let wide = s.shell.panel_width(1) >= WIDE_THRESHOLD;
    let mut requests = Vec::new();
    strings::with_locale(locale, || {
        for (id, running) in &host.panels {
            if host.is_detached_panel(id) {
                running.drain_cancelled_requests();
                continue;
            }
            running.panel.set_context(Context {
                session_id: session.clone(),
                locale: locale.to_owned(),
                dark,
                floating: false,
                wide,
            });
            changed |= running.resume_after_context();
            changed |= running.lent.deliver_viewports(&running.panel);
            if running.lent.changed() {
                running.panel.redraw();
            }
            running.panel.sync_fields(&mut host.fields);
            changed |= running.panel.script().poll(now, tx);
            let next_badge = running.panel.tab_badge();
            if *running.badge.borrow() != next_badge {
                *running.badge.borrow_mut() = next_badge;
                changed = true;
            }
            requests.append(&mut running.lent.shared.requests.lock().unwrap());
        }
    });
    for request in requests {
        match request {
            Request::Prefill(origin, text, done) => {
                if origin.as_deref() == s.panel_scripts.session_id() {
                    s.draft.insert(&text);
                    done.complete("added");
                } else {
                    done.complete("cancelled");
                }
            }
            Request::Show(session) => {
                crate::launcher::choose_mission_conversation(s, session, None, None, tx)
            }
            Request::OpenWorkItem(url, done) => open_work_item::<State>(&url, done, tx),
            Request::CopyText(text, done) => copy_text::<State>(text, done, tx),
            Request::OpenLink(target, done) => open_panel_link(s, target, done, tx),
            Request::ConfirmWorktree(pending) => confirmation::offer(s, pending, tx),
        }
        changed = true;
    }
    changed | confirmation::revoke_stale(s)
}

pub(in crate::panel_scripts) fn pause_panels(s: &mut State) -> bool {
    for running in s.panel_scripts.panels.values() {
        running.drain_cancelled_requests();
    }
    confirmation::revoke_stale(s)
}

/// The active panel, when a script covers the right panel's own tabs.
pub(crate) fn view(s: &State) -> Option<El> {
    if confirmation::blocked_by_higher_modal(s) {
        return None;
    }
    let running = s.panel_scripts.active_panel()?;
    Some(
        running
            .panel
            .script()
            .render_uncached::<State>("render", rune_theme_codenomad::layout::dark()),
    )
}
