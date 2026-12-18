use super::in_app::{BubbleOptions, RecordAction};
use super::{Category, RETAINED, Target};
use crate::{
    State,
    backend::Backend,
    settings::{self, ConfirmedRoute},
};
use codenomad_client::transport::WorkspaceEvent;
use rune_theme_codenomad::{catalogue, shell::notices::Variant};

pub(super) fn variant_for(error: bool) -> Variant {
    if error { Variant::Error } else { Variant::Info }
}

pub(super) struct Message {
    source: Backend,
    category: Category,
    title: String,
    body: String,
    target: Option<Target>,
    event: Option<String>,
    error: bool,
    bubble: BubbleOptions,
}

#[cfg(test)]
impl Message {
    pub(super) fn summary(&self) -> (Category, String) {
        (self.category, self.body.clone())
    }
}

pub(crate) fn emit(
    s: &mut State,
    category: Category,
    title: Option<String>,
    body: impl Into<String>,
) {
    emit_outcome(s, category, title, body, false);
}

pub(crate) fn emit_outcome(
    s: &mut State,
    category: Category,
    title: Option<String>,
    body: impl Into<String>,
    error: bool,
) {
    if let Some(source) = settings::notification_source(s) {
        s.notifications
            .enqueue_outcome(source, category, title, body, error);
    }
}

pub(crate) fn emit_from(
    s: &mut State,
    backend: Backend,
    category: Category,
    body: String,
    error: bool,
) {
    enqueue(
        s,
        backend,
        category,
        None,
        body,
        None,
        None,
        error,
        BubbleOptions::Default,
    );
}

// An expired connection can no longer resolve notification preferences.
pub(crate) fn local_error(s: &mut State, title: &str, body: &str) {
    publish_with_variant(
        s,
        title,
        body,
        Variant::Error,
        None,
        crate::settings::notification_routing::Route {
            screen: true,
            history: true,
            system: false,
        },
        false,
        BubbleOptions::Default,
    );
}

#[cfg(mobile)]
pub(super) fn deliver_error_now_into(
    host: &mut super::Host,
    title: &str,
    body: &str,
    route: crate::settings::notification_routing::Route,
    allow_focused: bool,
    wake: &rune::Waker,
) {
    publish_into_host(
        host,
        wake,
        title,
        body,
        Variant::Error,
        None,
        false,
        None,
        route,
        allow_focused,
        BubbleOptions::Default,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn enqueue(
    s: &mut State,
    source: Backend,
    category: Category,
    title: Option<String>,
    body: String,
    target: Option<Target>,
    event: Option<String>,
    error: bool,
    bubble: BubbleOptions,
) {
    enqueue_into(
        &mut s.notifications,
        source,
        category,
        title,
        body,
        target,
        event,
        error,
        bubble,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn enqueue_into(
    host: &mut super::Host,
    source: Backend,
    category: Category,
    title: Option<String>,
    body: String,
    target: Option<Target>,
    event: Option<String>,
    error: bool,
    bubble: BubbleOptions,
) {
    let body: String = body.trim().chars().take(4096).collect();
    if body.is_empty() {
        return;
    }
    let queue = &mut host.messages;
    if queue.len() >= RETAINED {
        queue.pop_front();
    }
    queue.push_back(Message {
        source,
        category,
        title: title
            .unwrap_or_else(|| crate::strings::t("window.title.main").into())
            .trim()
            .chars()
            .take(256)
            .collect(),
        body,
        target,
        event,
        error,
        bubble,
    });
}

pub(crate) fn native(s: &mut State, source: Backend, target: Target, event: WorkspaceEvent) {
    match event {
        WorkspaceEvent::OpenCodeNotice {
            id,
            title,
            body,
            error,
            duration_ms,
        } => {
            let mut target = target;
            if target.tab.is_some() {
                target.session.clear();
            }
            enqueue(
                s,
                source,
                Category::Opencode,
                title,
                body,
                Some(target),
                Some(id),
                error,
                duration_ms.map_or(BubbleOptions::Default, BubbleOptions::Toast),
            );
        }
        _ => {}
    }
}

pub(super) fn compaction(label: &str) -> String {
    crate::strings::t("sessionEvents.sessionCompactedToast")
        .replace("{label}", &format!("\"{label}\""))
}

fn claim(
    queue: &mut std::collections::VecDeque<(Target, Category, String)>,
    target: &Target,
    category: Category,
    id: &str,
) -> bool {
    if queue.iter().any(|(owner, event, seen)| {
        owner.same_event_scope(target) && *event == category && seen == id
    }) {
        return false;
    }
    if queue.len() >= RETAINED * 2 {
        queue.pop_front();
    }
    queue.push_back((target.clone(), category, id.into()));
    true
}

pub(super) fn claim_routes(
    host: &mut super::Host,
    target: &Target,
    category: Category,
    id: &str,
    route: &mut crate::settings::notification_routing::Route,
    allow_focused: bool,
) {
    route.system = route.system
        && (allow_focused || !host.focused())
        && claim(&mut host.delivered, target, category, id);
    if (route.screen || route.history) && !claim(&mut host.app_delivered, target, category, id) {
        route.screen = false;
        route.history = false;
    }
}

fn poll_app_update(s: &mut State) {
    if cfg!(mobile) {
        return;
    }
    let Some(offer) = crate::launcher::server_update_offer(s) else {
        return;
    };
    let Some(source) = crate::launcher::update_backend(s) else {
        return;
    };
    let server_key = release_source_key(Some(&source));
    if s.notifications
        .in_app
        .update_announced(server_key, &offer.version)
    {
        return;
    }
    let ConfirmedRoute::Ready(route, allow_focused) =
        settings::notification_route(s, &source, Category::Updates)
    else {
        return;
    };
    s.notifications
        .in_app
        .mark_update_announced(server_key.into(), offer.version.clone());
    if !route.screen
        && !route.history
        && (!route.system || !allow_focused && s.notifications.focused())
    {
        return;
    }
    let loc = settings::app_locale(s);
    let (title, body) = crate::strings::with_locale(loc, || {
        (
            crate::strings::t("releases.devUpdateAvailable.title").to_owned(),
            catalogue::format(
                loc,
                "releases.devUpdateAvailable.message",
                &[("version", &offer.version)],
            ),
        )
    });
    publish_with_action(
        s,
        &title,
        &body,
        Variant::Info,
        None,
        Some(RecordAction::OpenUpdate { url: offer.url }),
        route,
        allow_focused,
        BubbleOptions::Toast(12_000),
    );
}

fn release_source_key(source: Option<&Backend>) -> &str {
    if cfg!(not(target_arch = "wasm32")) {
        return "desktop";
    }
    source.map_or("desktop", |source| {
        source.client.server_identity().unwrap_or(&source.base)
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) enum DesktopNotice<'a> {
    Checking,
    Current,
    Busy,
    Available {
        offer: &'a crate::platform::updater::VerifiedOffer,
        keep_visible: bool,
    },
    Failed(String),
    Downloading,
    Restarting,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn desktop_notice(s: &mut State, notice: DesktopNotice<'_>) {
    use crate::settings::notification_routing::Route;

    let locale = settings::app_locale(s);
    let source = crate::launcher::update_backend(s);
    let keep_visible = matches!(
        notice,
        DesktopNotice::Available {
            keep_visible: true,
            ..
        }
    );
    let (key, variant, persistent, action, version) = match notice {
        DesktopNotice::Checking => ("checking", Variant::Info, true, None, None),
        DesktopNotice::Current => ("current", Variant::Success, false, None, None),
        DesktopNotice::Busy => ("busy", Variant::Info, false, None, None),
        DesktopNotice::Downloading => ("downloading", Variant::Info, true, None, None),
        DesktopNotice::Restarting => ("restarting", Variant::Info, true, None, None),
        DesktopNotice::Available { offer, .. } => {
            let server = release_source_key(source.as_ref());
            s.notifications
                .in_app
                .mark_update_announced(server.into(), offer.version.clone());
            (
                "available",
                Variant::Info,
                true,
                Some(
                    if s.desktop_updates
                        .installable_offer(&offer.version)
                        .is_some()
                    {
                        RecordAction::InstallUpdate {
                            version: offer.version.clone(),
                        }
                    } else if offer.apk_url.is_some() {
                        RecordAction::DownloadApk {
                            version: offer.version.clone(),
                        }
                    } else {
                        RecordAction::ReleasePage {
                            url: offer.release_url.clone(),
                        }
                    },
                ),
                Some(offer.version.as_str()),
            )
        }
        DesktopNotice::Failed(url) => (
            "failed",
            Variant::Error,
            true,
            Some(RecordAction::ReleasePage { url }),
            None,
        ),
    };
    let retain = action.is_some();
    let (mut route, allow_focused) = match source
        .as_ref()
        .filter(|_| retain)
        .map(|source| settings::notification_route(s, source, Category::Updates))
    {
        Some(ConfirmedRoute::Ready(route, allow_focused)) => (route, allow_focused),
        _ => (
            Route {
                screen: true,
                history: retain,
                system: false,
            },
            false,
        ),
    };
    if keep_visible {
        route.screen = true;
    }
    if variant == Variant::Error {
        route.screen = true;
        route.history = true;
    }
    let message_key = if key == "available" && cfg!(mobile) {
        "releases.devUpdateAvailable.message".to_owned()
    } else {
        format!("releases.desktop.{key}")
    };
    let body = catalogue::format(
        locale,
        &message_key,
        &[("version", version.unwrap_or_default())],
    );
    s.notifications.in_app.replace_desktop_notice(route.screen);
    publish_with_action(
        s,
        crate::strings::with_locale(locale, || crate::strings::t("window.title.main")),
        &body,
        variant,
        None,
        action,
        route,
        allow_focused,
        if persistent {
            BubbleOptions::Persistent
        } else {
            BubbleOptions::Default
        },
    );
}

pub(super) fn poll(s: &mut State) {
    poll_app_update(s);
    for mut message in std::mem::take(&mut s.notifications.messages) {
        if message
            .target
            .as_ref()
            .is_some_and(|target| !crate::workspace::owns_notification(s, target))
        {
            continue;
        }
        let (mut route, allow_focused) =
            match settings::notification_route(s, &message.source, message.category) {
                ConfirmedRoute::Refreshing => {
                    s.notifications.messages.push_back(message);
                    continue;
                }
                ConfirmedRoute::Missing if message.error => (
                    crate::settings::notification_routing::Route {
                        screen: true,
                        history: true,
                        system: false,
                    },
                    false,
                ),
                ConfirmedRoute::Ready(route, allow_focused) => (route, allow_focused),
                _ => continue,
            };
        route.screen |= message.error;
        route.history |= message.error;
        if !route.screen
            && !route.history
            && (!route.system || !allow_focused && s.notifications.focused())
        {
            continue;
        }
        if let Some(target) = &message.target
            && let Some(host) = super::relay_host(s, target)
        {
            let Some(name) = s
                .workspace
                .as_ref()
                .and_then(|ui| ui.notification_relay_name(s, target, host))
            else {
                continue;
            };
            message.title = format!("{name} · {}", message.title);
        }
        if let (Some(target), Some(id)) = (&message.target, &message.event) {
            claim_routes(
                &mut s.notifications,
                target,
                message.category,
                id,
                &mut route,
                allow_focused,
            );
        }
        publish_with_variant(
            s,
            &message.title,
            &message.body,
            variant_for(message.error),
            message
                .target
                .filter(|target| message.category != Category::Opencode || target.tab.is_some()),
            route,
            allow_focused,
            message.bubble,
        );
    }
}

pub(super) fn publish(
    s: &mut State,
    title: &str,
    body: &str,
    target: Option<Target>,
    route: crate::settings::notification_routing::Route,
    allow_focused: bool,
    bubble: BubbleOptions,
) {
    publish_with_variant(
        s,
        title,
        body,
        Variant::Info,
        target,
        route,
        allow_focused,
        bubble,
    );
}

#[allow(clippy::too_many_arguments)]
fn publish_with_variant(
    s: &mut State,
    title: &str,
    body: &str,
    variant: Variant,
    target: Option<Target>,
    route: crate::settings::notification_routing::Route,
    allow_focused: bool,
    bubble: BubbleOptions,
) {
    publish_with_action(
        s,
        title,
        body,
        variant,
        target,
        None,
        route,
        allow_focused,
        bubble,
    );
}

#[allow(clippy::too_many_arguments)]
fn publish_with_action(
    s: &mut State,
    title: &str,
    body: &str,
    variant: Variant,
    target: Option<Target>,
    action: Option<RecordAction>,
    route: crate::settings::notification_routing::Route,
    allow_focused: bool,
    bubble: BubbleOptions,
) {
    let relayed = target
        .as_ref()
        .is_some_and(|t| super::relay_host(s, t).is_some());
    publish_into_host(
        &mut s.notifications,
        &s.wake,
        title,
        body,
        variant,
        target,
        relayed,
        action,
        route,
        allow_focused,
        bubble,
    );
}

#[allow(clippy::too_many_arguments)]
fn publish_into_host(
    host: &mut super::Host,
    wake: &rune::Waker,
    title: &str,
    body: &str,
    variant: Variant,
    target: Option<Target>,
    relayed: bool,
    action: Option<RecordAction>,
    route: crate::settings::notification_routing::Route,
    allow_focused: bool,
    bubble: BubbleOptions,
) {
    if route.history || route.screen {
        host.in_app.push_variant_with_action(
            title,
            body,
            variant,
            target.clone(),
            relayed,
            action.clone(),
            &route,
            bubble,
        );
    }
    if !route.system || !allow_focused && host.focused() {
        return;
    }
    if let Some(target) = target {
        host.present(title, body, target, wake.clone());
    } else {
        let id = host.next_id;
        host.next_id += 1;
        let actionable = action.is_some() && cfg!(not(target_arch = "wasm32"));
        let clicks = host.send_click.clone();
        let wake = wake.clone();
        let activate = move |token| {
            if actionable
                && clicks
                    .try_send(super::SystemClick {
                        id,
                        ticket: 0,
                        token,
                    })
                    .is_ok()
            {
                wake();
            }
        };
        if let Some(presented) = host.show_system(id, title, body, activate) {
            if host.system_messages.len() >= RETAINED {
                host.system_messages.pop_front();
            }
            host.system_messages.push_back((id, presented, action));
        }
    }
}
