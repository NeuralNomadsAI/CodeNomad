use crate::{State, strings};

pub(super) enum UnconfirmedStartupCheck {
    Idle {
        generation: u64,
    },
    Pending {
        generation: u64,
        rx: codenomad_client::Receiver<bool>,
    },
    WaitingForNotificationSource {
        generation: u64,
    },
    Done,
}

impl Default for UnconfirmedStartupCheck {
    fn default() -> Self {
        Self::Idle {
            generation: crate::platform::storage::begin_android_startup_check(),
        }
    }
}

fn deliver_android_startup_unconfirmed_warning(s: &mut State, locale: &'static str) -> bool {
    let Some(source) = s.settings.shared.borrow().backend.clone() else {
        return false;
    };
    let (mut route, allow_focused) = match super::notification_route(
        s,
        &source,
        super::notification_routing::Category::Settings,
    ) {
        super::ConfirmedRoute::Missing => (
            super::notification_routing::Route {
                screen: true,
                history: true,
                system: false,
            },
            false,
        ),
        super::ConfirmedRoute::Ready(route, allow_focused) => (route, allow_focused),
        super::ConfirmedRoute::Unavailable | super::ConfirmedRoute::Refreshing => return false,
    };
    route.screen = true;
    route.history = true;
    strings::with_locale(locale, || {
        let title = strings::t("window.title.main");
        let body = strings::t("settings.preferenceSaveFailed");
        s.notifications
            .deliver_error_now(title, body, route, allow_focused, &s.wake);
    });
    true
}

pub(super) fn sync_android_unconfirmed(s: &State) {
    let prefs = s.settings.shared.borrow();
    let unresolved = prefs.has_unconfirmed_writes()
        || prefs.memory.has_pending_entry_write()
        || s.settings.web.has_unresolved_writes(&prefs);
    drop(prefs);
    if !unresolved {
        crate::platform::storage::clear_unconfirmed_preference_writes();
    }
}

pub(super) fn poll_android_unconfirmed_startup(s: &mut State, locale: &'static str) -> bool {
    if !s.settings.shared.borrow().memory.has_seen_store()
        && let Some(store) = s.workspace.as_ref().and_then(|ui| ui.native_window_store())
    {
        s.settings.shared.borrow_mut().memory.bind_seen(Some(store));
    }
    match &s.settings.unconfirmed_startup {
        UnconfirmedStartupCheck::Done => {
            sync_android_unconfirmed(s);
            false
        }
        UnconfirmedStartupCheck::WaitingForNotificationSource { generation } => {
            let generation = *generation;
            if deliver_android_startup_unconfirmed_warning(s, locale) {
                s.settings.unconfirmed_startup = UnconfirmedStartupCheck::Done;
                crate::platform::storage::acknowledge_startup_unconfirmed_warning(generation);
                sync_android_unconfirmed(s);
                true
            } else {
                false
            }
        }
        UnconfirmedStartupCheck::Idle { generation } => {
            let generation = *generation;
            let (out, rx) = codenomad_client::bounded(1);
            let wake = s.wake.clone();
            s.settings.unconfirmed_startup = UnconfirmedStartupCheck::Pending { generation, rx };
            crate::platform::spawn(async move {
                let unconfirmed =
                    crate::platform::storage::peek_unconfirmed_preference_writes_async(generation)
                        .await;
                let _ = out.send(unconfirmed).await;
                wake();
            });
            false
        }
        UnconfirmedStartupCheck::Pending { generation, rx } => {
            let generation = *generation;
            match rx.try_recv() {
                Ok(true) => {
                    if deliver_android_startup_unconfirmed_warning(s, locale) {
                        s.settings.unconfirmed_startup = UnconfirmedStartupCheck::Done;
                        crate::platform::storage::acknowledge_startup_unconfirmed_warning(
                            generation,
                        );
                        sync_android_unconfirmed(s);
                        true
                    } else {
                        s.settings.unconfirmed_startup =
                            UnconfirmedStartupCheck::WaitingForNotificationSource { generation };
                        false
                    }
                }
                Ok(false) | Err(codenomad_client::TryRecvError::Closed) => {
                    s.settings.unconfirmed_startup = UnconfirmedStartupCheck::Done;
                    crate::platform::storage::acknowledge_startup_unconfirmed_warning(generation);
                    sync_android_unconfirmed(s);
                    false
                }
                Err(codenomad_client::TryRecvError::Empty) => false,
            }
        }
    }
}
