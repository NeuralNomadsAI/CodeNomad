//! Browser/PWA Web Push (VAPID) subscription settings in Settings -> Notifications.
use super::super::{Preferences, notification_settings::Permission};
use crate::{State, backend::Backend, strings::t};
#[cfg(any(target_arch = "wasm32", test))]
use codenomad_client::push::PushPreferences;
use codenomad_client::{Receiver, TryRecvError, bounded, push::PushStatus};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, TextRole,
    layout::{self, Layout},
    selection_controls::Checkbox,
    settings as chrome,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PushCapability {
    Supported,
    #[cfg(any(target_arch = "wasm32", test))]
    IosHomeScreen,
    #[cfg(any(target_arch = "wasm32", test))]
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PrefField {
    DirectMessages,
    NeedsInput,
    SessionDone,
}

pub(super) struct StatusOutcome {
    pub(super) result: Result<(PushStatus, bool), &'static str>,
}

pub(super) struct ActionOutcome {
    pub(super) result: Result<(PushStatus, bool), &'static str>,
}

#[derive(Default)]
pub(super) struct WebPushState {
    bound: Option<Backend>,
    generation: u64,
    pub(super) status: Option<PushStatus>,
    pub(super) browser_subscribed: bool,
    pub(super) dirty: bool,
    pub(super) busy: bool,
    pub(super) pending_resync: bool,
    pub(super) error: Option<&'static str>,
    status_rx: Option<(u64, Receiver<StatusOutcome>)>,
    action_rx: Option<(u64, Receiver<ActionOutcome>)>,
    #[cfg(test)]
    pub(super) test_capability: Option<PushCapability>,
}

impl WebPushState {
    fn capability(&self) -> Option<PushCapability> {
        #[cfg(test)]
        if let Some(cap) = self.test_capability {
            return Some(cap);
        }
        #[cfg(target_arch = "wasm32")]
        {
            use crate::platform::push_web::Capability;
            Some(match crate::platform::push_web::capability() {
                Capability::Supported => PushCapability::Supported,
                Capability::IosHomeScreen => PushCapability::IosHomeScreen,
                Capability::Unsupported => PushCapability::Unsupported,
            })
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            None
        }
    }

    fn reset(&mut self, next: Option<Backend>) {
        self.generation = self.generation.wrapping_add(1);
        self.bound = next;
        self.status = None;
        self.browser_subscribed = false;
        self.dirty = self.bound.is_some();
        self.busy = false;
        self.pending_resync = false;
        self.error = None;
        self.status_rx = None;
        self.action_rx = None;
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(super) fn on_disconnect(&mut self) {
        let bound = self.bound.clone();
        self.reset(bound);
        #[cfg(target_arch = "wasm32")]
        {
            crate::platform::push_web::clear_subscription_changed();
            wasm_bindgen_futures::spawn_local(async {
                let _ = crate::platform::push_web::unsubscribe().await;
            });
        }
    }

    #[cfg(any(target_arch = "wasm32", test))]
    fn begin_mutation(&mut self, rx: Receiver<ActionOutcome>) {
        // Fence any pre-mutation passive status read so it cannot overwrite the mutation outcome.
        self.status_rx = None;
        self.dirty = false;
        self.busy = true;
        self.error = None;
        self.action_rx = Some((self.generation, rx));
    }

    /// Whether the server already pushes Direct alerts to this browser.
    /// Returns `None` while the browser's initial Web Push status is still loading.
    pub(super) fn direct_push_status(&self, backend: &Backend) -> Option<bool> {
        if self.capability() != Some(PushCapability::Supported) {
            return Some(false);
        }
        if self
            .bound
            .as_ref()
            .is_none_or(|bound| !bound.client.same_connection(&backend.client))
        {
            return None;
        }
        if let Some(status) = self.status.as_ref() {
            return Some(
                self.browser_subscribed
                    && status.enabled
                    && status.subscribed
                    && status.preferences.direct_messages,
            );
        }
        if self.error.is_some() {
            return Some(false);
        }
        if self.status_rx.is_some() || self.action_rx.is_some() || self.dirty {
            return None;
        }
        Some(false)
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) fn set_test_direct_probe(
        &mut self,
        bound: Option<Backend>,
        status: Option<PushStatus>,
        browser_subscribed: bool,
        dirty: bool,
        error: Option<&'static str>,
    ) {
        self.test_capability = Some(PushCapability::Supported);
        self.bound = bound;
        self.status = status;
        self.browser_subscribed = browser_subscribed;
        self.dirty = dirty;
        self.error = error;
    }

    pub(super) fn mark_dirty(&mut self) {
        if self.bound.is_some() {
            self.dirty = true;
            self.error = None;
        }
    }

    pub(super) fn poll(
        &mut self,
        prefs: &Preferences,
        wake: &rune::Waker,
        paired: bool,
        active: bool,
    ) -> bool {
        let mut changed = false;
        let current = prefs.backend.clone();
        let same = match (&self.bound, &current) {
            (None, None) => true,
            (Some(a), Some(b)) => a.client.same_connection(&b.client),
            _ => false,
        };
        if !same {
            self.reset(current.clone());
            changed = true;
        }

        let generation = self.generation;

        if let Some((req_gen, rx)) = self.status_rx.take() {
            match rx.try_recv() {
                Ok(outcome) if req_gen == generation => {
                    match outcome.result {
                        Ok((status, browser_sub)) => {
                            self.status = Some(status);
                            self.browser_subscribed = browser_sub;
                            self.error = None;
                        }
                        Err(err) => {
                            self.error = Some(err);
                        }
                    }
                    changed = true;
                }
                Ok(_) => {}
                Err(TryRecvError::Empty) => self.status_rx = Some((req_gen, rx)),
                Err(TryRecvError::Closed) if req_gen == generation => {
                    self.error = Some("settings.notifications.push.error");
                    changed = true;
                }
                Err(TryRecvError::Closed) => {}
            }
        }

        if let Some((req_gen, rx)) = self.action_rx.take() {
            match rx.try_recv() {
                Ok(outcome) if req_gen == generation => {
                    self.busy = false;
                    match outcome.result {
                        Ok((status, browser_sub)) => {
                            self.status = Some(status);
                            self.browser_subscribed = browser_sub;
                            self.error = None;
                        }
                        Err(err) => {
                            self.error = Some(err);
                        }
                    }
                    changed = true;
                }
                Ok(_) => {}
                Err(TryRecvError::Empty) => self.action_rx = Some((req_gen, rx)),
                Err(TryRecvError::Closed) if req_gen == generation => {
                    self.busy = false;
                    self.error = Some("settings.notifications.push.error");
                    changed = true;
                }
                Err(TryRecvError::Closed) => {}
            }
        }

        let auth_ready = paired && !prefs.authentication_required();
        if !auth_ready {
            self.pending_resync = false;
            #[cfg(target_arch = "wasm32")]
            crate::platform::push_web::clear_subscription_changed();
        }
        #[cfg(target_arch = "wasm32")]
        if auth_ready && current.is_some() && crate::platform::push_web::take_subscription_changed()
        {
            self.pending_resync = true;
        }
        #[cfg(target_arch = "wasm32")]
        if auth_ready
            && self.pending_resync
            && !self.busy
            && self.action_rx.is_none()
            && self.capability() == Some(PushCapability::Supported)
            && let Some(backend) = current.clone()
        {
            self.pending_resync = false;
            let (tx, rx) = bounded(1);
            self.begin_mutation(rx);
            let wake = wake.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let outcome = resync_after_subscription_change(&backend).await;
                let _ = tx.send(ActionOutcome { result: outcome }).await;
                wake();
            });
            changed = true;
        }

        // The first status is read unseen: in-app Direct alerts must not double pushed ones.
        if (active || self.status.is_none())
            && auth_ready
            && self.dirty
            && !self.busy
            && self.action_rx.is_none()
            && self.status_rx.is_none()
            && self.capability() == Some(PushCapability::Supported)
            && let Some(backend) = current
        {
            self.dirty = false;
            let (tx, rx) = bounded(1);
            self.status_rx = Some((generation, rx));
            let wake = wake.clone();
            #[cfg(target_arch = "wasm32")]
            wasm_bindgen_futures::spawn_local(async move {
                let res = fetch_status(&backend).await;
                let _ = tx.send(StatusOutcome { result: res }).await;
                wake();
            });
            #[cfg(not(target_arch = "wasm32"))]
            {
                let _ = (backend, tx, wake);
            }
        }

        changed
    }

    pub(super) fn view(&self, permission: Permission) -> Option<El> {
        let cap = self.capability()?;
        let heading = chrome::card_title(t("settings.notifications.push.title"));
        let mut content = col().full_width().separate(Space::Sm).child(heading);

        match cap {
            #[cfg(any(target_arch = "wasm32", test))]
            PushCapability::IosHomeScreen => {
                content = content.child(
                    text(t("settings.notifications.push.iosHomeScreen"))
                        .text_role(TextRole::Small)
                        .role("status")
                        .wrap(),
                );
            }
            #[cfg(any(target_arch = "wasm32", test))]
            PushCapability::Unsupported => {
                content = content.child(
                    text(t("settings.notifications.push.unavailable"))
                        .text_role(TextRole::Small)
                        .role("status")
                        .wrap(),
                );
            }
            PushCapability::Supported => {
                let server_disabled = self.status.as_ref().is_some_and(|s| !s.enabled);
                let server_enabled = self.status.as_ref().is_some_and(|s| s.enabled);
                let subscribed = server_enabled
                    && self.browser_subscribed
                    && self.status.as_ref().is_some_and(|s| s.subscribed);
                if server_disabled {
                    content = content.child(
                        text(t("settings.notifications.push.unavailable"))
                            .text_role(TextRole::Small)
                            .role("status")
                            .wrap(),
                    );
                } else if subscribed {
                    let prefs = self
                        .status
                        .as_ref()
                        .map(|s| s.preferences.clone())
                        .unwrap_or_default();
                    content = content
                        .child(chrome::setting_row(
                            t("settings.notifications.push.enabled"),
                            chrome::secondary_action(
                                t("settings.notifications.push.disable"),
                                self.busy,
                                disable,
                            )
                            .key("web-push-disable"),
                        ))
                        .child(pref_row(
                            "web-push-pref-direct",
                            t("settings.notifications.push.directMessages"),
                            prefs.direct_messages,
                            self.busy,
                            PrefField::DirectMessages,
                        ))
                        .child(pref_row(
                            "web-push-pref-input",
                            t("settings.notifications.push.needsInput"),
                            prefs.needs_input,
                            self.busy,
                            PrefField::NeedsInput,
                        ))
                        .child(pref_row(
                            "web-push-pref-done",
                            t("settings.notifications.push.sessionDone"),
                            prefs.session_done,
                            self.busy,
                            PrefField::SessionDone,
                        ));
                } else {
                    let disabled = self.busy
                        || !server_enabled
                        || permission == Permission::Denied
                        || permission == Permission::Unsupported;
                    content = content.child(
                        layout::action_row().child(
                            chrome::secondary_action(
                                t("settings.notifications.push.enable"),
                                disabled,
                                enable,
                            )
                            .key("web-push-enable"),
                        ),
                    );
                }
                if let Some(err) = self.error {
                    content = content.child(rune_theme_codenomad::feedback::inline_error(t(err)));
                }
            }
        }

        Some(chrome::card(content))
    }
}

fn pref_row(
    key: &'static str,
    label: &'static str,
    checked: bool,
    disabled: bool,
    field: PrefField,
) -> El {
    chrome::setting_row(
        label,
        Checkbox::cell(label, checked)
            .disabled(disabled)
            .on_toggle(move |s: &mut State| toggle_pref(s, field))
            .build()
            .key(key),
    )
}

fn enable(s: &mut State) {
    #[cfg(target_arch = "wasm32")]
    {
        use super::super::notification_settings::web_permission;
        let push = &mut s.settings.web.push;
        if push.busy {
            return;
        }
        let Some(backend) = push.bound.clone() else {
            return;
        };
        let Some(status) = push.status.clone() else {
            return;
        };
        if !status.enabled || status.vapid_public_key.is_empty() {
            return;
        }
        // Trigger browser permission synchronously within this trusted click for Safari/iOS.
        let perm_promise = if web_permission() == Permission::Ask {
            crate::platform::notifications::request_permission()
        } else {
            None
        };
        let (tx, rx) = bounded(1);
        push.begin_mutation(rx);
        let wake = s.wake.clone();
        wasm_bindgen_futures::spawn_local(async move {
            if let Some(promise) = perm_promise {
                let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
            }
            if web_permission() != Permission::Granted {
                let _ = tx
                    .send(ActionOutcome {
                        result: Err("settings.notifications.messages.permissionNotGranted"),
                    })
                    .await;
                wake();
                return;
            }
            let outcome = resync_browser_subscription(
                &backend,
                &status.vapid_public_key,
                status.preferences,
                true,
            )
            .await;
            let _ = tx.send(ActionOutcome { result: outcome }).await;
            wake();
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = s;
}

fn disable(s: &mut State) {
    #[cfg(target_arch = "wasm32")]
    {
        let push = &mut s.settings.web.push;
        if push.busy {
            return;
        }
        let Some(backend) = push.bound.clone() else {
            return;
        };
        let prev = push.status.clone();
        let (tx, rx) = bounded(1);
        push.begin_mutation(rx);
        let wake = s.wake.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let result = match codenomad_client::push::unsubscribe(&backend).await {
                Ok(()) => {
                    let _ = crate::platform::push_web::unsubscribe().await;
                    let mut next = prev.unwrap_or(PushStatus {
                        enabled: true,
                        vapid_public_key: String::new(),
                        subscribed: false,
                        preferences: PushPreferences::default(),
                    });
                    next.subscribed = false;
                    Ok((next, false))
                }
                Err(_) => Err("settings.notifications.push.error"),
            };
            let _ = tx.send(ActionOutcome { result }).await;
            wake();
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = s;
}

fn toggle_pref(s: &mut State, field: PrefField) {
    #[cfg(target_arch = "wasm32")]
    {
        let push = &mut s.settings.web.push;
        if push.busy {
            return;
        }
        let Some(backend) = push.bound.clone() else {
            return;
        };
        let Some(status) = push.status.clone() else {
            return;
        };
        let mut next = status.preferences.clone();
        match field {
            PrefField::DirectMessages => next.direct_messages = !next.direct_messages,
            PrefField::NeedsInput => next.needs_input = !next.needs_input,
            PrefField::SessionDone => next.session_done = !next.session_done,
        }
        let (tx, rx) = bounded(1);
        push.begin_mutation(rx);
        let wake = s.wake.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let outcome =
                resync_browser_subscription(&backend, &status.vapid_public_key, next, false).await;
            let _ = tx.send(ActionOutcome { result: outcome }).await;
            wake();
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (s, field);
}

#[cfg(target_arch = "wasm32")]
async fn fetch_status(backend: &Backend) -> Result<(PushStatus, bool), &'static str> {
    let status = match codenomad_client::push::status(backend).await {
        Ok(status) => status,
        Err(codenomad_client::push::Error::Forbidden | codenomad_client::push::Error::NotFound) => {
            return Ok((
                PushStatus {
                    enabled: false,
                    vapid_public_key: String::new(),
                    subscribed: false,
                    preferences: PushPreferences::default(),
                },
                false,
            ));
        }
        Err(_) => return Err("settings.notifications.push.error"),
    };
    let browser_sub = crate::platform::push_web::current_subscription()
        .await
        .is_some();
    Ok((status, browser_sub))
}

#[cfg(target_arch = "wasm32")]
async fn resync_after_subscription_change(
    backend: &Backend,
) -> Result<(PushStatus, bool), &'static str> {
    let (status, browser_sub) = fetch_status(backend).await?;
    if !status.enabled || !status.subscribed || status.vapid_public_key.is_empty() {
        return Ok((status, browser_sub));
    }
    resync_browser_subscription(backend, &status.vapid_public_key, status.preferences, false).await
}

#[cfg(target_arch = "wasm32")]
async fn resync_browser_subscription(
    backend: &Backend,
    vapid_public_key: &str,
    preferences: PushPreferences,
    rollback_on_server_error: bool,
) -> Result<(PushStatus, bool), &'static str> {
    let subscription = crate::platform::push_web::subscribe(vapid_public_key)
        .await
        .map_err(|_| "settings.notifications.push.error")?;
    let req = codenomad_client::push::PushSubscribeRequest {
        subscription,
        preferences,
    };
    match codenomad_client::push::subscribe(backend, &req).await {
        Ok(status) => Ok((status, true)),
        Err(_) => {
            if rollback_on_server_error {
                let _ = crate::platform::push_web::unsubscribe().await;
            }
            Err("settings.notifications.push.error")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn web_push_state_handles_status_action_and_backend_switch() {
        let mut state = WebPushState {
            test_capability: Some(PushCapability::Supported),
            ..Default::default()
        };
        let wake: rune::Waker = Arc::new(|| {});
        let backend_a = Backend::unauthenticated("http://127.0.0.1:4201/").unwrap();
        let backend_b = Backend::unauthenticated("http://127.0.0.1:4202/").unwrap();
        let mut prefs = Preferences::default();
        prefs.backend = Some(backend_a);

        // First poll binds backend A and starts a status fetch slot.
        assert!(state.poll(&prefs, &wake, true, true));
        assert!(state.status_rx.is_some());

        // Deliver a loaded subscribed status.
        let generation = state.generation;
        let (tx, rx) = bounded(1);
        tx.try_send(StatusOutcome {
            result: Ok((
                PushStatus {
                    enabled: true,
                    vapid_public_key: "BTestKey".into(),
                    subscribed: true,
                    preferences: PushPreferences::default(),
                },
                true,
            )),
        })
        .unwrap();
        state.status_rx = Some((generation, rx));
        assert!(state.poll(&prefs, &wake, true, true));
        assert!(state.browser_subscribed);
        assert!(state.status.as_ref().unwrap().subscribed);
        assert!(state.view(Permission::Granted).is_some());

        // Unpaired poll clears pending_resync without dispatching unauthenticated status/resync.
        state.pending_resync = true;
        state.dirty = true;
        state.poll(&prefs, &wake, false, true);
        assert!(!state.pending_resync);
        assert!(state.status_rx.is_none());
        assert!(state.action_rx.is_none());

        // Stale response from an older generation is ignored after backend switch.
        prefs.backend = Some(backend_b);
        assert!(state.poll(&prefs, &wake, true, false));
        assert!(state.status.is_none());
        assert!(!state.browser_subscribed);
        let (stale_tx, stale_rx) = bounded(1);
        stale_tx
            .try_send(ActionOutcome {
                result: Ok((
                    PushStatus {
                        enabled: true,
                        vapid_public_key: "BOld".into(),
                        subscribed: true,
                        preferences: PushPreferences::default(),
                    },
                    true,
                )),
            })
            .unwrap();
        state.action_rx = Some((generation, stale_rx));
        state.poll(&prefs, &wake, true, false);
        assert!(state.status.is_none());
        assert!(!state.browser_subscribed);
    }

    #[test]
    fn web_push_view_renders_for_ios_home_screen_and_unsupported() {
        crate::strings::with_locale("en", || {
            let ios = WebPushState {
                test_capability: Some(PushCapability::IosHomeScreen),
                ..Default::default()
            };
            assert!(ios.view(Permission::Ask).is_some());
            let unsupported = WebPushState {
                test_capability: Some(PushCapability::Unsupported),
                ..Default::default()
            };
            assert!(unsupported.view(Permission::Unsupported).is_some());
            let native = WebPushState::default();
            assert!(native.view(Permission::Granted).is_none());

            let server_disabled = WebPushState {
                test_capability: Some(PushCapability::Supported),
                status: Some(PushStatus {
                    enabled: false,
                    vapid_public_key: String::new(),
                    subscribed: false,
                    preferences: PushPreferences::default(),
                }),
                ..Default::default()
            };
            assert!(server_disabled.view(Permission::Granted).is_some());
        });
    }

    #[test]
    fn on_disconnect_clears_subscription_state_and_fences_in_flight_responses() {
        let mut state = WebPushState {
            test_capability: Some(PushCapability::Supported),
            ..Default::default()
        };
        let wake: rune::Waker = Arc::new(|| {});
        let backend = Backend::unauthenticated("http://127.0.0.1:4201/").unwrap();
        let mut prefs = Preferences::default();
        prefs.backend = Some(backend);
        state.poll(&prefs, &wake, true, true);
        let old_gen = state.generation;
        state.status = Some(PushStatus {
            enabled: true,
            vapid_public_key: "BKey".into(),
            subscribed: true,
            preferences: PushPreferences::default(),
        });
        state.browser_subscribed = true;
        state.pending_resync = true;

        state.on_disconnect();
        assert_ne!(state.generation, old_gen);
        assert!(state.status.is_none());
        assert!(!state.browser_subscribed);
        assert!(!state.pending_resync);
        assert!(state.dirty);
    }

    #[test]
    fn mutation_fences_in_flight_status_read_and_blocks_concurrent_status_poll() {
        let mut state = WebPushState {
            test_capability: Some(PushCapability::Supported),
            ..Default::default()
        };
        let wake: rune::Waker = Arc::new(|| {});
        let backend = Backend::unauthenticated("http://127.0.0.1:4201/").unwrap();
        let mut prefs = Preferences::default();
        prefs.backend = Some(backend);

        // Passive status read is in flight.
        state.poll(&prefs, &wake, true, true);
        let (stale_status_tx, stale_status_rx) = bounded(1);
        state.status_rx = Some((state.generation, stale_status_rx));

        // Starting a mutation cancels the passive status read and clears dirty.
        let (action_tx, action_rx) = bounded(1);
        state.begin_mutation(action_rx);
        assert!(state.status_rx.is_none());
        assert!(state.busy);

        // Sending on the cancelled status channel fails because receiver was dropped.
        assert!(
            stale_status_tx
                .try_send(StatusOutcome {
                    result: Ok((
                        PushStatus {
                            enabled: true,
                            vapid_public_key: "BKey".into(),
                            subscribed: true,
                            preferences: PushPreferences::default(),
                        },
                        true,
                    )),
                })
                .is_err()
        );

        // Even if mark_dirty() runs while busy, poll() must not launch a concurrent status_rx.
        state.mark_dirty();
        state.poll(&prefs, &wake, true, true);
        assert!(state.status_rx.is_none());
        assert!(state.action_rx.is_some());

        // Delivering the mutation settles cleanly without being overwritten.
        action_tx
            .try_send(ActionOutcome {
                result: Ok((
                    PushStatus {
                        enabled: true,
                        vapid_public_key: "BKey".into(),
                        subscribed: false,
                        preferences: PushPreferences::default(),
                    },
                    false,
                )),
            })
            .unwrap();
        assert!(state.poll(&prefs, &wake, true, true));
        assert!(!state.busy);
        assert!(!state.browser_subscribed);
        assert!(!state.status.as_ref().unwrap().subscribed);
    }
}
