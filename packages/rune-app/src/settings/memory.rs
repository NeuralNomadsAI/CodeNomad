use super::Preferences;
use crate::{
    platform,
    strings::{locale, t},
};
use codenomad_client::{Receiver, TryRecvError, backend::Backend, bounded, settings::memory};
use rune::{El, col};
use rune_theme_codenomad::{
    Space, info_trigger,
    layout::{self, Layout},
    settings as chrome,
};
pub(super) mod cleanup;
pub(super) mod editor;
pub(super) mod review;
mod seen;

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

/// A saved server's preferences, `None` for this computer's.
pub(in crate::settings) type ServerPrefs = Option<Rc<RefCell<Preferences>>>;

#[derive(Default)]
pub(super) struct Setting {
    pub visible: bool,
    /// General shows another server's memory.
    parked: bool,
    online: bool,
    current: Option<bool>,
    refresh: bool,
    failed: bool,
    unconfirmed_desired: Option<bool>,
    hidden_write_failure: bool,
    pending: Option<(bool, u64)>,
    flight: Option<(u64, Option<bool>, Receiver<(Option<bool>, bool)>)>,
    review: review::Review,
    owner_gen: u64,
    prompt_token: Arc<AtomicU64>,
    #[cfg(any(test, feature = "test-support"))]
    fixture: bool,
}

impl Setting {
    pub fn shown(&self) -> bool {
        self.visible && !self.parked
    }

    /// Both say whether the card just appeared, and so has to be read.
    pub fn show(&mut self, visible: bool) -> bool {
        let was = self.shown();
        self.visible = visible;
        if !visible {
            self.hide();
        }
        self.appeared(was)
    }

    pub fn park(&mut self, parked: bool) -> bool {
        let was = self.shown();
        self.parked = parked;
        if parked && was {
            self.hide();
        }
        self.appeared(was)
    }

    fn hide(&mut self) {
        self.prompt_token.fetch_add(1, Ordering::SeqCst);
        self.review.suspend();
    }

    fn appeared(&mut self, was: bool) -> bool {
        let appeared = !was && self.shown();
        if appeared {
            self.review.begin_visit();
            self.invalidate();
        }
        appeared
    }

    /// An older saved server refuses the route and never gets here.
    pub fn answered(&self) -> bool {
        self.current.is_some()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn seen_store(&self) -> Option<crate::platform::storage::Store> {
        self.review.seen_store()
    }

    pub fn prompt_token(&self) -> (Arc<AtomicU64>, u64) {
        (
            self.prompt_token.clone(),
            self.prompt_token.load(Ordering::SeqCst),
        )
    }

    pub fn active_scope(&self, project: Option<&super::providers::Target>) -> memory::Scope {
        self.review.active_scope(project)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn bind_seen(&mut self, store: Option<crate::platform::storage::Store>) {
        self.review.bind_seen(store);
    }

    #[cfg(mobile)]
    pub fn has_seen_store(&self) -> bool {
        self.review.has_seen_store()
    }

    pub fn bind(&mut self, same: bool) {
        if same {
            if self.pending.take().is_some() {
                self.failed = true;
            }
            self.invalidate();
        } else {
            self.prompt_token.fetch_add(1, Ordering::SeqCst);
            self.review.revoke_authority();
            #[cfg(not(target_arch = "wasm32"))]
            let seen_store = self.review.take_seen_store();
            let owner_gen = self.owner_gen.wrapping_add(1);
            *self = Self {
                visible: self.visible,
                parked: self.parked,
                refresh: self.shown(),
                owner_gen,
                ..Self::default()
            };
            #[cfg(not(target_arch = "wasm32"))]
            self.review.bind_seen(seen_store);
        }
    }

    pub fn invalidate(&mut self) {
        self.refresh = true;
        self.review.invalidate();
    }

    pub fn poll_pending_writes(&mut self, current_auth: u64, verified: bool) -> bool {
        let mut changed = self.review.poll_write();
        if let Some((flight_gen, write_desired, flight)) = &self.flight {
            let (flight_gen, write_desired) = (*flight_gen, *write_desired);
            match flight.try_recv() {
                Ok((current, failed)) => {
                    self.flight = None;
                    if flight_gen == current_auth && verified {
                        self.failed = failed;
                        if let Some(current) = current {
                            self.current = Some(current);
                            if !current {
                                self.review.revoke_cleanup_disable();
                            }
                        }
                        if let Some(desired) = write_desired {
                            if !failed || current == Some(desired) {
                                self.failed = false;
                                self.unconfirmed_desired = None;
                            } else {
                                self.unconfirmed_desired = Some(desired);
                                if !self.shown() {
                                    self.hidden_write_failure = true;
                                }
                            }
                        } else if !failed
                            && let Some(actual) = current
                            && self.unconfirmed_desired == Some(actual)
                        {
                            self.unconfirmed_desired = None;
                        }
                    } else {
                        if let Some(desired) = write_desired {
                            self.failed = true;
                            self.unconfirmed_desired = Some(desired);
                            if !self.shown() {
                                self.hidden_write_failure = true;
                            }
                        }
                        self.refresh = true;
                    }
                    changed = true;
                }
                Err(TryRecvError::Closed) => {
                    self.flight = None;
                    self.failed = true;
                    if let Some(desired) = write_desired {
                        self.unconfirmed_desired = Some(desired);
                        if !self.shown() {
                            self.hidden_write_failure = true;
                        }
                    }
                    self.refresh = true;
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        changed
    }

    #[cfg(any(not(target_arch = "wasm32"), test))]
    pub fn has_pending_write(&self) -> bool {
        self.pending.is_some() || matches!(self.flight, Some((_, Some(_), _)))
    }

    pub fn has_pending_entry_write(&self) -> bool {
        self.review.writing()
    }

    #[cfg(any(not(target_arch = "wasm32"), test))]
    pub fn has_unconfirmed_entry_write(&self) -> bool {
        self.review.has_unconfirmed_write()
    }

    #[cfg(any(not(target_arch = "wasm32"), test))]
    pub fn has_unconfirmed_write(&self) -> bool {
        self.has_pending_write()
            || self.unconfirmed_desired.is_some()
            || self.has_unconfirmed_entry_write()
    }

    #[cfg(any(mobile, test))]
    pub fn acknowledge_write_failure(&mut self) {
        if self.current.is_some() {
            self.unconfirmed_desired = None;
        }
        self.review.acknowledge_unconfirmed_write();
    }

    pub fn take_hidden_write_failure(&mut self) -> bool {
        std::mem::take(&mut self.hidden_write_failure)
    }

    pub fn on_authentication_required(&mut self) {
        if let Some((desired, _)) = self.pending.take() {
            self.failed = true;
            self.unconfirmed_desired = Some(desired);
            if !self.shown() {
                self.hidden_write_failure = true;
            }
        }
        self.review.on_authentication_required();
    }

    pub fn poll_review(
        &mut self,
        backend: &Backend,
        project: Option<&super::providers::Target>,
        transport_lost: bool,
        prefs_authority: &std::sync::Arc<std::sync::atomic::AtomicU64>,
        main: &Option<rune::Waker>,
        window: &Option<rune::Waker>,
    ) -> bool {
        self.review.poll(
            (self.shown() && self.current == Some(true)).then_some(backend),
            project,
            transport_lost,
            prefs_authority,
            main,
            window,
        )
    }

    pub fn transport(&mut self, online: bool) {
        let previous = std::mem::replace(&mut self.online, online);
        if online && !previous {
            self.invalidate();
        }
    }

    #[cfg(test)]
    pub(super) fn review_first_edit(&self) -> Option<review::Edit> {
        self.review.first_edit()
    }

    #[cfg(test)]
    pub(super) fn review_is_current(&self, edit: &review::Edit) -> bool {
        self.review.is_current(edit)
    }

    #[cfg(test)]
    pub(super) fn review_writable(&self, edit: &review::Edit) -> bool {
        self.review.writable(edit)
    }

    #[cfg(test)]
    pub(super) fn review_write_result(
        &self,
        edit: &review::Edit,
    ) -> Option<Result<(), &'static str>> {
        self.review.write_result(edit)
    }

    pub fn poll_editor(&self, backend: Option<&Backend>, editor: &mut editor::Editor) -> bool {
        editor.poll(&self.review, backend, self.owner_gen)
    }

    pub fn cleanup_current(&self, intent: &cleanup::Intent) -> bool {
        self.shown()
            && self.current == Some(true)
            && !self.busy()
            && !self.failed
            && self.review.cleanup_current(intent)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fixture_project_badges(&mut self) {
        self.visible = true;
        self.online = true;
        self.current = Some(true);
        self.refresh = false;
        self.failed = false;
        self.fixture = true;
        self.review.fixture_project_badges();
    }

    fn fixture_enabled(&self) -> bool {
        #[cfg(any(test, feature = "test-support"))]
        {
            self.fixture
        }
        #[cfg(not(any(test, feature = "test-support")))]
        {
            false
        }
    }

    pub fn dismiss_overlay(&mut self) -> bool {
        self.review.dismiss_overlay()
    }

    pub fn cancel_cleanup_confirmation(&mut self) -> bool {
        self.review.cancel_cleanup_confirmation()
    }

    pub fn take_cleanup(&mut self) -> Option<cleanup::Intent> {
        if self.busy() {
            if let Some(intent) = self.review.take_cleanup() {
                self.review.cleanup_failed(&intent);
            }
            return None;
        }
        self.review.take_cleanup()
    }

    pub fn cleanup_prompting(&mut self, intent: &cleanup::Intent) {
        self.review.cleanup_prompting(intent);
    }

    pub fn cleanup_failed(&mut self, intent: &cleanup::Intent) {
        self.review.cleanup_failed(intent);
    }

    pub fn cleanup_succeeded(&mut self, intent: &cleanup::Intent) {
        self.review.cleanup_succeeded(intent);
    }

    pub fn editor_view<S: 'static>(
        &self,
        editor: &editor::Editor,
        access: fn(&mut S) -> &mut editor::Editor,
        action: impl Fn(&mut S, review::Action) -> bool + Clone + 'static,
    ) -> Option<El> {
        editor
            .view(&self.review, access, action.clone())
            .or_else(|| self.review.cleanup_confirmation(action))
    }

    fn set(&mut self, next: bool, auth_gen: u64) {
        if self.shown() && !self.busy() && self.current.is_some_and(|current| current != next) {
            if !next {
                self.review.revoke_cleanup_disable();
            }
            self.pending = Some((next, auth_gen));
            self.failed = false;
            self.unconfirmed_desired = None;
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.pending.is_some() || self.flight.is_some()
    }

    pub fn poll(
        &mut self,
        backend: &Backend,
        transport_lost: bool,
        prefs_authority: &Arc<AtomicU64>,
        main: &Option<rune::Waker>,
        window: &Option<rune::Waker>,
    ) -> bool {
        let current_auth = prefs_authority.load(Ordering::SeqCst);
        let verified = !transport_lost && super::ServerOwner::backend_verified(backend);
        let mut changed = self.poll_pending_writes(current_auth, verified);
        if self.flight.is_some() {
            return changed;
        }
        if let Some((desired, admitted_gen)) = self.pending
            && (admitted_gen != current_auth || !verified)
        {
            self.pending = None;
            self.failed = true;
            self.unconfirmed_desired = Some(desired);
            if !self.shown() {
                self.hidden_write_failure = true;
            }
            changed = true;
        }
        if !verified {
            if self.shown() {
                self.refresh = true;
            }
            return changed;
        }
        if self.pending.is_none() && (!self.shown() || !self.refresh) {
            return changed;
        }
        let desired = self.pending.take();
        let write_desired = desired.map(|(value, _)| value);
        self.refresh = false;
        let (out, input) = bounded(1);
        self.flight = Some((current_auth, write_desired, input));
        let (backend, main, window) = (backend.clone(), main.clone(), window.clone());
        let auth = prefs_authority.clone();
        let prepared_gen = backend.client.drop_generation();
        #[cfg(mobile)]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            let still_ok = |expected_auth: u64| {
                auth.load(Ordering::SeqCst) == expected_auth
                    && backend.client.drop_generation() == prepared_gen
                    && super::ServerOwner::backend_verified(&backend)
            };
            let result = if let Some((desired, admitted_gen)) = desired {
                #[cfg(mobile)]
                let marker_ok = if still_ok(admitted_gen) {
                    crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                        .await
                        .is_ok()
                } else {
                    false
                };
                #[cfg(not(mobile))]
                let marker_ok = true;
                let attested = marker_ok
                    && still_ok(admitted_gen)
                    && (!backend.client.tracks_server_attestation()
                        || backend.attest_server().await.is_ok())
                    && still_ok(admitted_gen);
                if !attested {
                    (None, true)
                } else {
                    match memory::set_enabled(&backend, desired).await {
                        Ok(actual) if actual == desired => {
                            let post_ok = still_ok(admitted_gen)
                                && (!backend.client.tracks_server_attestation()
                                    || backend.attest_server().await.is_ok())
                                && still_ok(admitted_gen);
                            if post_ok {
                                (Some(actual), false)
                            } else {
                                (None, true)
                            }
                        }
                        _ => {
                            let readback = if still_ok(admitted_gen)
                                && (!backend.client.tracks_server_attestation()
                                    || backend.attest_server().await.is_ok())
                                && still_ok(admitted_gen)
                            {
                                let actual = memory::enabled(&backend).await.ok();
                                let post_ok = still_ok(admitted_gen)
                                    && (!backend.client.tracks_server_attestation()
                                        || backend.attest_server().await.is_ok())
                                    && still_ok(admitted_gen);
                                actual.filter(|_| post_ok)
                            } else {
                                None
                            };
                            let confirmed = readback == Some(desired);
                            (readback, !confirmed)
                        }
                    }
                }
            } else if !still_ok(current_auth)
                || (backend.client.tracks_server_attestation()
                    && backend.attest_server().await.is_err())
                || !still_ok(current_auth)
            {
                (None, true)
            } else {
                let actual = memory::enabled(&backend).await.ok();
                let post_ok = still_ok(current_auth)
                    && (!backend.client.tracks_server_attestation()
                        || backend.attest_server().await.is_ok())
                    && still_ok(current_auth);
                let actual = actual.filter(|_| post_ok);
                (actual, actual.is_none())
            };
            let _ = out.send(result).await;
            for wake in [main, window].into_iter().flatten() {
                wake();
            }
        });
        true
    }
}

/// General's memory card, on the server shown there; `None` while there is no card.
pub(super) fn card<S: 'static>(
    shared: &Rc<RefCell<Preferences>>,
    server: Option<ServerPrefs>,
    help: &super::ExternalLink,
    layers: &mut Vec<El>,
    help_link: fn(&mut S) -> Option<&mut super::ExternalLink>,
    editor: fn(&mut S) -> &mut editor::Editor,
) -> Option<El> {
    let server = server?;
    let owner = server.as_ref().unwrap_or(shared).clone();
    let prefs = owner.borrow();
    if !prefs.memory.shown() || (server.is_some() && !prefs.memory.answered()) {
        return None;
    }
    let apply = {
        let owner = owner.clone();
        move |_: &mut S, desired: Option<bool>| action(&mut owner.borrow_mut(), desired)
    };
    let act = {
        let owner = owner.clone();
        move |_: &mut S, action: review::Action| {
            review_action(&mut owner.borrow_mut(), action);
        }
    };
    let open = move |s: &mut S, edit| editor(s).open_on(server.clone(), edit);
    Some(view(&prefs, help, layers, apply, help_link, open, act))
}

/// This computer's preferences and every picked server's.
pub(super) fn owners(shared: &Rc<RefCell<Preferences>>) -> Vec<Rc<RefCell<Preferences>>> {
    std::iter::once(shared.clone())
        .chain(shared.borrow().destinations().cloned())
        .collect()
}

/// The open entry editor, or the tidy confirmation, of the server that asked for it.
pub(super) fn dialog<S: 'static>(
    shared: &Rc<RefCell<Preferences>>,
    editor: &editor::Editor,
    access: fn(&mut S) -> &mut editor::Editor,
) -> Option<El> {
    let asking = if editor.shown() {
        vec![editor.server().unwrap_or(shared).clone()]
    } else {
        owners(shared)
    };
    asking.into_iter().find_map(|owner| {
        let apply = {
            let owner = owner.clone();
            move |_: &mut S, action: review::Action| review_action(&mut owner.borrow_mut(), action)
        };
        let dialog = owner.borrow().memory.editor_view(editor, access, apply);
        dialog
    })
}

/// What reaches every server's memory: only the one on screen has anything open.
impl Preferences {
    pub(super) fn memory_entry_writing(&self) -> bool {
        self.memory.has_pending_entry_write()
            || self
                .destinations()
                .any(|server| server.borrow().memory.has_pending_entry_write())
    }

    pub(super) fn dismiss_memory_overlay(&mut self) -> bool {
        let here = self.memory.dismiss_overlay();
        self.destinations().fold(here, |any, server| {
            server.borrow_mut().memory.dismiss_overlay() | any
        })
    }

    pub(super) fn cancel_memory_cleanup_confirmation(&mut self) -> bool {
        let here = self.memory.cancel_cleanup_confirmation();
        self.destinations().fold(here, |any, server| {
            server.borrow_mut().memory.cancel_cleanup_confirmation() | any
        })
    }

    pub(super) fn invalidate_memory(&mut self) {
        self.memory.invalidate();
        for server in self.destinations() {
            server.borrow_mut().memory.invalidate();
        }
    }

    #[cfg(any(mobile, test))]
    pub(super) fn acknowledge_memory_write_failure(&mut self) {
        self.memory.acknowledge_write_failure();
        for server in self.destinations() {
            server.borrow_mut().memory.acknowledge_write_failure();
        }
    }

    pub(super) fn poll_memory_editor(&self, editor: &mut editor::Editor) -> bool {
        let server = editor.server().cloned();
        let server = server.as_ref().map(|server| server.borrow());
        let prefs = server.as_deref().unwrap_or(self);
        prefs.memory.poll_editor(prefs.backend.as_ref(), editor)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn view<S: 'static>(
    prefs: &Preferences,
    help: &super::ExternalLink,
    layers: &mut Vec<El>,
    apply: impl Fn(&mut S, Option<bool>) + Clone + 'static,
    help_link: fn(&mut S) -> Option<&mut super::ExternalLink>,
    open: impl Fn(&mut S, review::Edit) + Clone + 'static,
    review_action: impl Fn(&mut S, review::Action) + Clone + 'static,
) -> El {
    let setting = &prefs.memory;
    let title = t("settings.memory.title");
    let hint = t("settings.memory.info");
    let url = format!(
        "https://codenomad.neuralnomadsai.org/{}/settings.html#agent-memory",
        locale()
    );
    let info = info_trigger::link(title, hint, move |s, tx| {
        if let Some(link) = help_link(s) {
            link.open(&url, tx, help_link);
        }
    })
    .key("memory-info");
    let next = !setting.current.unwrap_or(false);
    let set = apply.clone();
    let verified = prefs.can_retry()
        && !prefs.transport_lost()
        && prefs
            .backend
            .as_ref()
            .is_some_and(super::ServerOwner::backend_verified);
    let enabled = verified && !setting.busy() && setting.current.is_some();
    chrome::card(
        col()
            .full_width()
            .separate(Space::Sm)
            .child(
                chrome::setting_row_with_info(
                    title,
                    Some(info),
                    rune_theme_codenomad::selection_controls::Switch::new(title, !next)
                        .disabled(!enabled)
                        .on_toggle(move |s| set(s, Some(next)))
                        .build(),
                )
                .key("memory-toggle-row"),
            )
            .children(setting.failed.then(|| {
                layout::action_row()
                    .key("memory-error-actions")
                    .child(rune_theme_codenomad::feedback::inline_error(t(
                        "settings.memory.error.unavailable",
                    )))
                    .child(chrome::secondary_action(
                        t("settings.memory.retry"),
                        !verified || setting.busy(),
                        move |s| apply(s, None),
                    ))
            }))
            .children(help.failed().then(|| {
                rune_theme_codenomad::feedback::inline_error(t("commands.openHelp.failed"))
            }))
            .children(
                (setting.current == Some(true) && (prefs.can_retry() || setting.fixture_enabled()))
                    .then(|| {
                        setting.review.view(
                            prefs.server_choices.project(&prefs.provider_target),
                            setting.busy(),
                            layers,
                            open,
                            review_action,
                        )
                    }),
            ),
    )
    .key("general-memory")
}

pub(super) fn review_action(prefs: &mut Preferences, action: review::Action) -> bool {
    if (prefs.can_retry() || prefs.memory.fixture_enabled())
        && prefs.memory.shown()
        && prefs.memory.current == Some(true)
    {
        if matches!(
            action,
            review::Action::Tidy | review::Action::ConfirmTidy(..)
        ) && prefs.memory.busy()
        {
            return false;
        }
        let write = matches!(action, review::Action::Write(..));
        let was_writing = prefs.memory.review.writing();
        let authority = prefs.authority_handle();
        let project = prefs.server_choices.project(&prefs.provider_target);
        let scope_before = prefs.memory.active_scope(project);
        prefs.memory.review.action(action, project, &authority);
        if prefs.memory.active_scope(project) != scope_before {
            prefs.memory.prompt_token.fetch_add(1, Ordering::SeqCst);
        }
        let started_write = write && !was_writing && prefs.memory.review.writing();
        for wake in [&prefs.main_wake, &prefs.window_wake].into_iter().flatten() {
            wake();
        }
        return !write || started_write;
    }
    false
}

pub(super) fn action(prefs: &mut Preferences, desired: Option<bool>) {
    let verified = prefs.can_retry()
        && !prefs.transport_lost()
        && prefs
            .backend
            .as_ref()
            .is_some_and(super::ServerOwner::backend_verified);
    if verified && prefs.memory.shown() {
        let auth_gen = prefs.authority_handle().load(Ordering::SeqCst);
        match desired {
            Some(desired) => prefs.memory.set(desired, auth_gen),
            None => prefs.memory.invalidate(),
        }
        for wake in [&prefs.main_wake, &prefs.window_wake].into_iter().flatten() {
            wake();
        }
    }
}
