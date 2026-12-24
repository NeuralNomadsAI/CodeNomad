#[cfg(any(target_os = "macos", all(unix, not(target_os = "macos"), not(mobile))))]
use crate::platform::notifications_desktop;
use crate::{State, platform::notification_badge, settings::notification_routing};
pub(crate) use notification_routing::Category;
use rune::Tx;
#[cfg(test)]
use serde_json::Value;
use std::collections::VecDeque;

const RETAINED: usize = 128;

mod attention;
mod background;
pub(crate) use attention::{Attention, collect};
mod in_app;
mod messages;
#[cfg(not(target_arch = "wasm32"))]
pub(in crate::shell::notifications) use crate::launcher::desktop_updates::DesktopNotice;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use in_app::test_update_bubbles;
pub(crate) use in_app::{
    direct_entry as direct_history_entry, entry as history_entry, layers as app_layers,
    local_civil, measure as measure_notices, open_history, sync_touch, tick as poll_app_notices,
};
#[cfg(not(target_arch = "wasm32"))]
pub(in crate::shell::notifications) use messages::desktop_notice;
pub(in crate::shell) use messages::emit_from;
pub(crate) use messages::{emit, emit_outcome, local_error};
pub(crate) fn history_open(s: &State) -> bool {
    s.notifications.in_app.is_open()
}

pub(crate) fn unread_count(s: &State) -> usize {
    s.notifications.in_app.unread()
}

fn relay_notice(s: &mut State, event: codenomad_client::transport::WorkspaceEvent) {
    if let Some((target, _)) = crate::workspace::notification_target(s)
        && let Some(source) = crate::settings::bound_backend(s)
    {
        messages::native(s, source, target, event);
    }
}
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub(crate) use web::with_background_wake;

pub(crate) use crate::workspace::NotificationTarget as Target;
pub(crate) use crate::workspace::SessionStatus;

/// Publishes the app icon's conversation status, or unread notifications when the option is
/// off. Runs after Settings polling so a changed preference applies in the same turn.
pub(crate) fn publish_icon_status(s: &mut State) {
    let status =
        crate::settings::icon_session_status(s).then(|| crate::workspace::icon_session_status(s));
    s.notifications.set_session_status(status);
}

pub(crate) struct Host {
    focused: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) preferences_focused: std::rc::Rc<std::cell::Cell<bool>>,
    routes: VecDeque<(u64, Target, Presented)>,
    delivered: VecDeque<(Target, Category, String)>,
    app_delivered: VecDeque<(Target, Category, String)>,
    deferred: VecDeque<Notice>,
    background_attention: background::Background,
    messages: VecDeque<messages::Message>,
    in_app: in_app::Inbox,
    system_messages: VecDeque<(u64, Presented, Option<in_app::RecordAction>)>,
    activation: Option<(Click, bool)>,
    click_check: Option<(Click, codenomad_client::Receiver<bool>)>,
    click_wait: Option<Click>,
    navigation: std::sync::Arc<std::sync::atomic::AtomicU64>,
    next_id: u64,
    clicks: codenomad_client::Receiver<SystemClick>,
    send_click: codenomad_client::Sender<SystemClick>,
    badge: notification_badge::Count,
    /// Set when the icon shows conversation status instead of unread notifications.
    session_status: Option<SessionStatus>,
    #[cfg(target_arch = "wasm32")]
    favicon: notification_badge::Favicon,
    #[cfg(not(target_arch = "wasm32"))]
    window: Option<rune::WindowHandle>,
    #[cfg(target_os = "windows")]
    pub(crate) native: Option<crate::platform::notifications::Delivery>,
    #[cfg(any(target_os = "macos", all(unix, not(target_os = "macos"), not(mobile))))]
    pub(crate) native: Option<notifications_desktop::Delivery>,
    #[cfg(target_arch = "wasm32")]
    pub(crate) background: Option<rune_theme_codenomad::shell::WindowFeed<State>>,
    #[cfg(test)]
    recorded: Option<Vec<(u64, String, String)>>,
}

#[cfg(test)]
impl Host {
    pub(crate) fn queued_messages(&self) -> Vec<(Category, String)> {
        self.messages
            .iter()
            .map(messages::Message::summary)
            .collect()
    }
}

struct Click {
    target: Target,
    ticket: u64,
}

struct SystemClick {
    id: u64,
    ticket: u64,
    token: Option<String>,
}

struct Notice {
    target: Target,
    category: Category,
    id: String,
    project: String,
    label: String,
}

enum Presented {
    #[cfg(any(target_os = "windows", target_arch = "wasm32"))]
    Native {
        _presented: crate::platform::notifications::Presented,
    },
    #[cfg(any(target_os = "macos", all(unix, not(target_os = "macos"), not(mobile))))]
    Desktop {
        _presented: notifications_desktop::Presented,
    },
    #[cfg(test)]
    Recorded(Option<Box<dyn FnOnce(Option<String>) + Send>>),
}

impl Default for Host {
    fn default() -> Self {
        let (send_click, clicks) = codenomad_client::bounded(RETAINED);
        Self {
            focused: true,
            #[cfg(not(target_arch = "wasm32"))]
            preferences_focused: Default::default(),
            routes: VecDeque::new(),
            delivered: VecDeque::new(),
            app_delivered: VecDeque::new(),
            deferred: VecDeque::new(),
            background_attention: Default::default(),
            messages: VecDeque::new(),
            in_app: Default::default(),
            system_messages: VecDeque::new(),
            activation: None,
            click_check: None,
            click_wait: None,
            navigation: Default::default(),
            next_id: 0,
            clicks,
            send_click,
            badge: Default::default(),
            session_status: None,
            #[cfg(target_arch = "wasm32")]
            favicon: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            window: None,
            #[cfg(any(
                target_os = "windows",
                target_os = "macos",
                all(unix, not(target_os = "macos"), not(mobile))
            ))]
            native: None,
            #[cfg(target_arch = "wasm32")]
            background: None,
            #[cfg(test)]
            recorded: None,
        }
    }
}

impl Host {
    pub(crate) const fn relay_notice_fn(
        &self,
    ) -> fn(&mut State, codenomad_client::transport::WorkspaceEvent) {
        relay_notice
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) const fn desktop_notice_fn(
        &self,
    ) -> for<'a> fn(&mut State, crate::launcher::desktop_updates::DesktopNotice<'a>) {
        messages::desktop_notice
    }

    pub(crate) fn has_visible_bubbles(&self) -> bool {
        self.in_app.has_visible_bubbles()
    }

    pub(crate) fn enqueue_outcome(
        &mut self,
        source: crate::backend::Backend,
        category: Category,
        title: Option<String>,
        body: impl Into<String>,
        error: bool,
    ) {
        messages::enqueue_into(
            self,
            source,
            category,
            title,
            body.into(),
            None,
            None,
            error,
            in_app::BubbleOptions::Default,
        );
    }

    pub(crate) fn enqueue_files_outcome(
        &mut self,
        source: crate::backend::Backend,
        body: impl Into<String>,
        error: bool,
    ) {
        self.enqueue_outcome(source, Category::Files, None, body, error);
    }

    #[cfg(mobile)]
    pub(crate) fn deliver_error_now(
        &mut self,
        title: &str,
        body: &str,
        route: crate::settings::notification_routing::Route,
        allow_focused: bool,
        wake: &rune::Waker,
    ) {
        messages::deliver_error_now_into(self, title, body, route, allow_focused, wake);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn clear_apk_notice(&mut self) -> bool {
        self.in_app.clear_apk_notice()
    }

    /// Records the main window's focus alone, for the app's focus hook; `focus_changed` follows on
    /// the next frame with the side effects.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn record_focus(&mut self, focused: bool) {
        self.focused = focused;
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn attach_window(&mut self, window: rune::WindowHandle) {
        #[cfg(any(target_os = "macos", all(unix, not(target_os = "macos"), not(mobile))))]
        if !rune_theme_codenomad::shell::is_headless() && !cfg!(any(test, feature = "test-support"))
        {
            #[cfg(target_os = "linux")]
            rune::taskbar::set_linux_multiprocess_aggregation(true);
            self.native = notifications_desktop::Delivery::new();
        }
        self.window = Some(window);
        if self.badge != notification_badge::Count::default() || self.session_status.is_some() {
            self.publish_badge();
        }
    }

    fn badge_count(&self) -> usize {
        self.session_status.map_or_else(
            || self.in_app.unread(),
            |status| status.waiting.saturating_add(status.finished) as usize,
        )
    }

    fn sync_badge(&mut self) {
        if self.badge.update(self.badge_count()) {
            self.publish_badge();
        }
    }

    /// Switches the icon to conversation status (`Some`) or back to unread notifications.
    pub(crate) fn set_session_status(&mut self, status: Option<SessionStatus>) {
        if self.session_status != status {
            self.session_status = status;
            self.badge.update(self.badge_count());
            // The taskbar bar can change with the same count.
            self.publish_badge();
        }
    }

    pub(crate) fn clear_badge(&mut self) {
        let cleared_status = self.session_status.take().is_some();
        if self.badge.update(0) || cleared_status {
            self.publish_badge();
        }
    }

    fn publish_badge(&mut self) {
        #[cfg(target_arch = "wasm32")]
        self.favicon.set(self.badge.get() > 0);
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        if let Some(window) = &self.window
            && (!cfg!(target_os = "linux")
                || (!rune_theme_codenomad::shell::is_headless()
                    && !cfg!(any(test, feature = "test-support"))))
        {
            let progress = match self.session_status {
                Some(status) if status.waiting > 0 => rune::TaskbarProgress::Paused,
                Some(status) if status.busy => rune::TaskbarProgress::Busy,
                _ => rune::TaskbarProgress::None,
            };
            window.set_taskbar(
                self.badge
                    .taskbar(self.session_status.is_some())
                    .progress(progress),
            );
        }
        #[cfg(target_os = "macos")]
        if self.window.is_some() && !rune_theme_codenomad::shell::is_headless() {
            notifications_desktop::set_badge(self.badge.label().as_deref());
        }
    }

    /// Starts a navigation and returns its ticket, the one this call assigned even if a click
    /// on another thread advances the counter right after.
    pub(crate) fn supersede_navigation(&mut self) -> u64 {
        let ticket = self
            .navigation
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1;
        self.activation = None;
        self.click_check = None;
        self.click_wait = None;
        ticket
    }

    pub(crate) fn navigation_ticket(&self) -> u64 {
        self.navigation.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn already_delivered(&self, target: &Target, category: Category, id: &str) -> bool {
        self.delivered.iter().any(|(owner, event, seen)| {
            owner.same_event_scope(target) && *event == category && seen == id
        })
    }
    pub(crate) fn forget_tab(&mut self, tab: &str) {
        self.in_app.forget_tab(tab);
        self.sync_badge();
        let keeps = |target: &Target| target.tab.as_deref() != Some(tab);
        self.routes.retain(|(_, target, _)| keeps(target));
        self.deferred.retain(|notice| keeps(&notice.target));
    }

    pub(crate) fn main_window_focused(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        return web::focused();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.focused
        }
    }

    fn focused(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        return web::focused();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.focused || self.preferences_focused.get()
        }
    }

    pub(crate) fn present(&mut self, title: &str, body: &str, target: Target, wake: rune::Waker) {
        let id = self.next_id;
        self.next_id += 1;
        let clicks = self.send_click.clone();
        let navigation = self.navigation.clone();
        let action = move |token| {
            let ticket = navigation
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                .wrapping_add(1);
            if clicks.try_send(SystemClick { id, ticket, token }).is_ok() {
                wake();
            }
        };
        if let Some(presented) = self.show_system(id, title, body, action) {
            self.routes.push_back((id, target, presented));
            if self.routes.len() > RETAINED {
                self.routes.pop_front();
            }
        }
    }

    fn show_system(
        &mut self,
        id: u64,
        title: &str,
        body: &str,
        action: impl FnOnce(Option<String>) + Clone + Send + 'static,
    ) -> Option<Presented> {
        #[cfg(not(test))]
        let _ = id;
        #[cfg(test)]
        let fake = self.recorded.as_mut().map(|recorded| {
            recorded.push((id, title.into(), body.into()));
            Presented::Recorded(Some(Box::new(action.clone())))
        });
        #[cfg(not(test))]
        let fake = None;
        fake.or_else(|| {
            #[cfg(target_os = "windows")]
            return self
                .native
                .as_ref()?
                .show(title, body, move || action(None))
                .ok()
                .flatten()
                .map(|_presented| Presented::Native { _presented });
            #[cfg(target_arch = "wasm32")]
            return web::present(title, body, move || action(None));
            #[cfg(any(target_os = "macos", all(unix, not(target_os = "macos"), not(mobile))))]
            return self
                .native
                .as_ref()?
                .show(title, body, action)
                .map(|_presented| Presented::Desktop { _presented });
            #[cfg(not(any(
                target_os = "windows",
                target_os = "macos",
                all(unix, not(target_os = "macos"), not(mobile)),
                target_arch = "wasm32"
            )))]
            {
                let _ = (title, body, action);
                None
            }
        })
    }

    fn focus(&self, token: Option<String>) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(window) = &self.window {
            if let Some(token) = token {
                window.activate(token);
            } else {
                window.open();
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = token;
    }

    #[cfg(test)]
    pub(crate) fn record(&mut self) {
        self.recorded = Some(Vec::new());
    }

    #[cfg(test)]
    pub(crate) fn recorded(&self) -> &[(u64, String, String)] {
        self.recorded.as_deref().unwrap()
    }

    #[cfg(test)]
    pub(crate) fn simulate_click(&mut self, id: u64) {
        if let Some((_, _, Presented::Recorded(action))) =
            self.routes.iter_mut().find(|(entry, _, _)| *entry == id)
            && let Some(action) = action.take()
        {
            action(None);
        } else if let Some((_, Presented::Recorded(action), _)) = self
            .system_messages
            .iter_mut()
            .find(|(entry, _, _)| *entry == id)
            && let Some(action) = action.take()
        {
            action(None);
        }
    }
}

fn activate_notice(s: &mut State, target: Target) {
    s.notifications.supersede_navigation();
    let ticket = s.notifications.navigation_ticket();
    s.notifications.click_check = crate::workspace::check_notification(s, &target)
        .map(|check| (Click { target, ticket }, check));
    (s.wake)();
}

#[cfg(test)]
pub(crate) fn set_focus_for_test(s: &mut State, focused: bool) {
    s.notifications.focused = focused;
}

pub(crate) fn focus_changed(s: &mut State, focused: bool, _: &mut Tx) {
    s.notifications.focused = focused;
    if !focused {
        s.transcript_display.reading_mut().end_wheel_gesture();
        // Rune dismisses an in-window menu when the window loses focus.
        s.popup_fallback = None;
        if s.composer.voice.is_recording() {
            s.composer.voice.cancel_dictation();
        }
    } else {
        codenomad_client::stream::probe_stale();
        // OpenCode may have been updated or restarted meanwhile.
        crate::launcher::opencode_update::reread(s);
    }
}

fn relay_host<'a>(s: &'a State, target: &Target) -> Option<&'a crate::backend::Backend> {
    s.screen
        .launcher()
        .and_then(crate::launcher::saved_server::host)
        .filter(|host| target.tab.is_some() && host.base != target.backend_url)
}

fn delivery(
    s: &State,
    target: &Target,
    category: Category,
    label: &str,
) -> crate::settings::Delivery {
    use crate::settings::{Delivery, system_notification};
    let focused = s.notifications.focused();
    let Some(host) = relay_host(s, target) else {
        return system_notification(s, target, category, focused, label);
    };
    // Cached observers run while the workspace is taken. Recheck ownership once it is back.
    let Some(ui) = &s.workspace else {
        return Delivery::WaitingForSettings;
    };
    let Some(name) = ui.notification_relay_name(s, target, host) else {
        return Delivery::Suppressed;
    };
    if !crate::settings::bound_backend(s).is_some_and(|b| b.client.same_connection(&host.client)) {
        return Delivery::Suppressed;
    }
    // Only the route belongs to the host. Dedupe and activation keep the remote target.
    let owner = Target {
        backend_url: host.base.clone(),
        server: host.client.server_identity().map(str::to_owned),
        ..target.clone()
    };
    system_notification(s, &owner, category, focused, &format!("{name} · {label}"))
}

fn deliver(s: &mut State, notice: Notice) {
    use crate::settings::Delivery;
    let Notice {
        target,
        category,
        id,
        project,
        label,
    } = &notice;
    let shelf = &s.notifications;
    if shelf.already_delivered(target, *category, id) {
        return;
    }
    let (body, mut route, allow_focused) = match delivery(s, target, *category, label) {
        Delivery::Body(body, route, allow_focused) => (body, route, allow_focused),
        Delivery::Suppressed => return,
        Delivery::WaitingForSettings => {
            let queue = &mut s.notifications.deferred;
            if !queue.iter().any(|entry| {
                entry.target == *target && entry.category == *category && entry.id == *id
            }) {
                if queue.len() >= RETAINED {
                    queue.pop_front();
                }
                queue.push_back(notice);
            }
            return;
        }
    };
    messages::claim_routes(
        &mut s.notifications,
        target,
        *category,
        id,
        &mut route,
        allow_focused,
    );
    messages::publish(
        s,
        project,
        &body,
        Some(target.clone()),
        route,
        allow_focused,
        in_app::BubbleOptions::Default,
    );
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    use crate::workspace::Activation;
    background::poll(s);
    messages::poll(s);
    let notices = std::mem::take(&mut s.notifications.deferred);
    for notice in notices {
        if crate::workspace::observes_notification(
            s,
            &notice.target,
            notice.category == Category::NeedsInput,
        ) {
            deliver(s, notice);
        }
    }
    // Notifications about the conversation on screen are read on arrival, from live state.
    let read = s.notifications.in_app.unread() > 0
        && crate::workspace::viewed_session(s).is_some()
        && crate::workspace::notification_target(s)
            .is_some_and(|(target, _)| s.notifications.in_app.read_session(&target));
    let mut app_changed = s.notifications.in_app.take_change() || read;
    s.notifications.sync_badge();
    if s.notifications.routes.is_empty()
        && s.notifications.activation.is_none()
        && s.notifications.click_check.is_none()
        && s.notifications.click_wait.is_none()
        && s.notifications.clicks.is_empty()
    {
        return app_changed;
    }
    let mut routes = std::mem::take(&mut s.notifications.routes);
    routes.retain(|(_, target, _)| crate::workspace::owns_notification(s, target));
    s.notifications.routes = routes;
    let mut target = s.notifications.activation.take();
    while let Ok(SystemClick { id, ticket, token }) = s.notifications.clicks.try_recv() {
        if let Some(index) = s
            .notifications
            .system_messages
            .iter()
            .position(|(entry, _, _)| *entry == id)
        {
            if let Some((_, _, Some(action))) = s.notifications.system_messages.remove(index) {
                s.notifications.focus(token);
                in_app::invoke_update(s, None, &action, tx);
                app_changed = true;
            }
            continue;
        }
        #[cfg(mobile)]
        let _ = ticket;
        #[cfg(not(mobile))]
        {
            let Some(index) = s
                .notifications
                .routes
                .iter()
                .position(|(entry, _, _)| *entry == id)
            else {
                continue;
            };
            let (_, clicked, _) = s.notifications.routes.remove(index).unwrap();
            if ticket != s.notifications.navigation_ticket() {
                continue;
            }
            // The click can restore its locally owned window while the conversation is revalidated.
            // Doing so immediately also preserves short-lived compositor tokens.
            s.notifications.focus(token);
            target = None;
            s.notifications.click_wait = None;
            s.notifications.click_check =
                crate::workspace::check_notification(s, &clicked).map(|check| {
                    (
                        Click {
                            target: clicked,
                            ticket,
                        },
                        check,
                    )
                });
        }
    }
    if let Some(waiting) = s.notifications.click_wait.take()
        && waiting.ticket == s.notifications.navigation_ticket()
        && crate::workspace::owns_notification(s, &waiting.target)
    {
        if crate::workspace::can_switch_for_notification(s, &waiting.target) {
            s.notifications.click_check = crate::workspace::check_notification(s, &waiting.target)
                .map(|check| (waiting, check));
        } else {
            s.notifications.click_wait = Some(waiting);
        }
    }
    if let Some((clicked, check)) = s.notifications.click_check.take()
        && clicked.ticket == s.notifications.navigation_ticket()
        && crate::workspace::owns_notification(s, &clicked.target)
    {
        match check.try_recv() {
            Ok(true) if crate::workspace::can_switch_for_notification(s, &clicked.target) => {
                target = Some((clicked, false));
            }
            Ok(true) => s.notifications.click_wait = Some(clicked),
            Err(codenomad_client::TryRecvError::Empty) => {
                s.notifications.click_check = Some((clicked, check))
            }
            _ => {}
        }
    }
    let Some((click, mut started)) =
        target.filter(|(click, _)| click.ticket == s.notifications.navigation_ticket())
    else {
        return app_changed;
    };
    let before = s.workspace.as_ref().map(|ui| ui.active_key().to_owned());
    match crate::workspace::open_notification(s, &click.target, click.ticket, &mut started, tx) {
        Activation::Wait => {
            s.notifications.activation = Some((click, started));
            app_changed || before.as_deref() != s.workspace.as_ref().map(|ui| ui.active_key())
        }
        Activation::Opened => true,
        Activation::Gone => app_changed,
    }
}

#[cfg(test)]
pub(crate) fn system_allowed(config: Option<&Value>, category: Category, focused: bool) -> bool {
    notification_routing::route(config, category).is_some_and(|route| route.system)
        && (!focused || notification_routing::allow_focused(config))
}

#[cfg(test)]
mod tests;
