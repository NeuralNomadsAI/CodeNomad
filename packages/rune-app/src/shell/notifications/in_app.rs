mod time;

use super::{Target, activate_notice};
use crate::{State, settings::notification_routing::Route, strings::t};
use rune::{El, Tx, WakeKey};
use rune_theme_codenomad::{layout, shell::notices as theme};
use std::{collections::VecDeque, rc::Rc, time::Duration};

const HISTORY: usize = 50;
const BUBBLES: usize = theme::VISIBLE_TOASTS;
const LIFETIME: Duration = Duration::from_secs(10);
const TOAST_WAKE_KEY: WakeKey = WakeKey::new(u64::from_be_bytes(*b"cn_toast"));

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn test_update_bubbles(s: &State) -> Vec<(&str, bool)> {
    s.notifications
        .in_app
        .toasts
        .entries()
        .iter()
        .rev()
        .map(|entry| (entry.options.body.as_str(), entry.options.action.is_some()))
        .collect()
}

pub(super) enum BubbleOptions {
    Default,
    Toast(u32),
    Compaction,
    #[cfg(not(target_arch = "wasm32"))]
    Persistent,
}

fn compaction_key(target: &Target) -> String {
    match &target.server {
        Some(server) => format!("compaction:s:{server}\0{}", target.session),
        None => format!("compaction:u:{}\0{}", target.backend_url, target.session),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RecordAction {
    OpenUpdate {
        url: String,
    },
    #[cfg(not(target_arch = "wasm32"))]
    ReleasePage {
        url: String,
    },
    #[cfg(not(target_arch = "wasm32"))]
    DownloadApk {
        version: String,
    },
    #[cfg(not(target_arch = "wasm32"))]
    InstallUpdate {
        version: String,
    },
}

struct Record {
    id: u64,
    variant: theme::Variant,
    title: String,
    body: String,
    created_at_ms: i64,
    target: Option<Target>,
    relayed: bool,
    action: Option<RecordAction>,
    replace: bool,
    #[cfg(any(test, target_arch = "wasm32"))]
    announced: std::cell::Cell<bool>,
}

#[derive(Default)]
pub(super) struct Inbox {
    next: u64,
    history: VecDeque<(Rc<Record>, bool)>,
    toasts: theme::ToastStack<Rc<Record>>,
    opened: bool,
    hovered: bool,
    focused_within: bool,
    filter: theme::Filter,
    scheduled_wake: Option<f64>,
    viewport: (f32, f32),
    touch: std::cell::Cell<bool>,
    dirty: bool,
    announced_updates: VecDeque<(String, String)>,
    #[cfg(not(target_arch = "wasm32"))]
    desktop_notice: Option<u64>,
    #[cfg(any(test, feature = "test-support"))]
    clock_override_ms: Option<i64>,
    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    fixture_loaded: bool,
}

impl Inbox {
    fn now_ms(&self) -> i64 {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(now) = self.clock_override_ms {
            return now;
        }
        time::now_epoch_ms()
    }

    #[cfg(test)]
    pub(super) fn push(
        &mut self,
        title: &str,
        body: &str,
        target: Option<Target>,
        route: &Route,
        options: BubbleOptions,
    ) {
        self.push_variant_with_action(
            title,
            body,
            theme::Variant::Info,
            target,
            false,
            None,
            route,
            options,
        );
    }

    pub(super) fn update_announced(&self, server_key: &str, version: &str) -> bool {
        self.announced_updates
            .iter()
            .any(|(srv, ver)| srv == server_key && ver == version)
    }

    pub(super) fn mark_update_announced(&mut self, server_key: String, version: String) {
        if self.update_announced(&server_key, &version) {
            return;
        }
        self.announced_updates.push_back((server_key, version));
        if self.announced_updates.len() > HISTORY {
            self.announced_updates.pop_front();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn replace_desktop_notice(&mut self, screen: bool) {
        if let Some(id) = self.desktop_notice.take()
            && self.dismiss_where(0.0, |entry| entry.options.id == id)
        {
            self.dirty = true;
        }
        self.desktop_notice = screen.then_some(self.next);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn clear_apk_notice(&mut self) -> bool {
        let removed = self.dismiss_where(0.0, |entry| {
            matches!(entry.options.action, Some(RecordAction::DownloadApk { .. }))
        });
        self.dirty |= removed;
        removed
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_variant_with_action(
        &mut self,
        title: &str,
        body: &str,
        variant: theme::Variant,
        target: Option<Target>,
        relayed: bool,
        action: Option<RecordAction>,
        route: &Route,
        options: BubbleOptions,
    ) {
        self.dirty = true;
        let record = Rc::new(Record {
            id: self.next,
            variant,
            title: title.into(),
            body: body.into(),
            created_at_ms: self.now_ms(),
            target,
            relayed,
            action,
            replace: matches!(options, BubbleOptions::Compaction),
            #[cfg(any(test, target_arch = "wasm32"))]
            announced: Default::default(),
        });
        self.next = self.next.wrapping_add(1);
        if route.history {
            self.history.push_front((record.clone(), false));
            if self.history.len() > HISTORY {
                self.history.pop_back();
            }
        }
        let compaction_scope = record
            .replace
            .then(|| record.target.as_ref().map(compaction_key))
            .flatten();
        if !route.screen
            && let Some(scope) = &compaction_scope
        {
            self.dismiss_where(0.0, |entry| entry.key == *scope);
        }
        if route.screen {
            let secs = match options {
                // A supplied zero falls back to the Solid Toaster's eight-second default.
                BubbleOptions::Toast(0) => Some(8.0),
                BubbleOptions::Toast(ms) => Some(f64::from(ms) / 1000.0),
                #[cfg(not(target_arch = "wasm32"))]
                BubbleOptions::Persistent => None,
                _ => Some(LIFETIME.as_secs_f64()),
            };
            let key = compaction_scope.unwrap_or_else(|| format!("record-{}", record.id));
            let _ = self.toasts.step(theme::ToastEvent::Shown {
                key,
                options: record,
                secs,
                now: 0.0,
            });
            if let Some(secs) = secs
                && let Some(front) = self.toasts.entries_mut().last_mut()
            {
                // Newly pushed bubbles anchor on the next tick or resume when the clock is known.
                front.timer = theme::ToastTimer::Paused { left: secs };
            }
            while self.toasts.entries().len() > BUBBLES {
                let oldest = self.toasts.entries()[0].id;
                let _ = self.toasts.step(theme::ToastEvent::Dismissed {
                    id: Some(oldest),
                    now: 0.0,
                });
            }
        }
    }

    #[cfg(any(test, all(feature = "test-support", not(target_arch = "wasm32"))))]
    fn push_history_entry(
        &mut self,
        title: &str,
        body: &str,
        variant: theme::Variant,
        created_at_ms: i64,
        read: bool,
        target: Option<Target>,
    ) {
        if self.history.len() >= HISTORY {
            return;
        }
        self.dirty = true;
        let record = Rc::new(Record {
            id: self.next,
            variant,
            title: title.into(),
            body: body.into(),
            created_at_ms,
            target,
            relayed: false,
            action: None,
            replace: false,
            #[cfg(any(test, target_arch = "wasm32"))]
            announced: Default::default(),
        });
        self.next = self.next.wrapping_add(1);
        self.history.push_back((record, read));
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    fn announcement(&self) -> Option<String> {
        if self.opened {
            return None;
        }
        let mut pending = self
            .toasts
            .entries()
            .iter()
            .filter(|entry| !entry.options.announced.replace(true))
            .map(|entry| format!("{}\n{}", entry.options.title, entry.options.body))
            .peekable();
        pending.peek()?;
        // A transaction keeps one announcement. Preserve every new bubble in that update.
        Some(pending.collect::<Vec<_>>().join("\n"))
    }

    #[cfg(test)]
    fn next_expiration(&self) -> Option<f64> {
        self.toasts.next_due()
    }

    pub(super) fn take_change(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    pub(super) fn is_open(&self) -> bool {
        self.opened
    }

    pub(super) fn has_visible_bubbles(&self) -> bool {
        !self.toasts.entries().is_empty() && !self.opened
    }

    pub(super) fn forget_tab(&mut self, tab: &str) {
        let keep = |record: &Record| {
            record
                .target
                .as_ref()
                .and_then(|target| target.tab.as_deref())
                != Some(tab)
        };
        let prior = (self.history.len(), self.toasts.entries().len());
        self.dismiss_where(0.0, |entry| !keep(&entry.options));
        self.history
            .retain(|(record, _)| !record.relayed || keep(record));
        self.dirty |= prior != (self.history.len(), self.toasts.entries().len());
    }

    pub(super) fn unread(&self) -> usize {
        self.history.iter().filter(|(_, read)| !read).count()
    }

    pub(super) fn read_session(&mut self, viewed: &Target) -> bool {
        let mut changed = false;
        for (record, read) in &mut self.history {
            if !*read
                && record
                    .target
                    .as_ref()
                    .is_some_and(|target| target.same_event_scope(viewed))
            {
                *read = true;
                changed = true;
            }
        }
        changed
    }

    fn read(&mut self, id: u64) {
        if let Some((_, read)) = self.history.iter_mut().find(|(record, _)| record.id == id) {
            *read = true;
        }
    }

    fn paused(&self) -> bool {
        self.opened || self.hovered || self.focused_within
    }

    fn reconcile_stack_pause(&mut self, now: f64) {
        if self.toasts.entries().is_empty() {
            self.hovered = false;
            self.focused_within = false;
            if self.toasts.stack().expanded() {
                let _ = self.toasts.step(theme::ToastEvent::PointerLeft { now });
            }
            return;
        }
        let interact_paused = !self.opened && (self.hovered || self.focused_within);
        if interact_paused && !self.toasts.stack().expanded() {
            let _ = self.toasts.step(theme::ToastEvent::PointerOver { now });
        } else if !interact_paused && self.toasts.stack().expanded() {
            let _ = self.toasts.step(theme::ToastEvent::PointerLeft { now });
        }
    }

    fn dismiss_where(
        &mut self,
        now: f64,
        mut predicate: impl FnMut(&theme::ToastEntry<Rc<Record>>) -> bool,
    ) -> bool {
        let ids: Vec<u64> = self
            .toasts
            .entries()
            .iter()
            .filter(|entry| predicate(entry))
            .map(|entry| entry.id)
            .collect();
        if ids.is_empty() {
            return false;
        }
        for id in ids {
            let _ = self
                .toasts
                .step(theme::ToastEvent::Dismissed { id: Some(id), now });
        }
        self.reconcile_stack_pause(now);
        true
    }

    fn sync_wake(&mut self, tx: &mut Tx) {
        if let Some(deadline) = self.toasts.next_due() {
            if self.scheduled_wake != Some(deadline) {
                self.scheduled_wake = Some(deadline);
                tx.wake_at_key(TOAST_WAKE_KEY, deadline);
            }
        } else if self.scheduled_wake.take().is_some() {
            tx.cancel_wake(TOAST_WAKE_KEY);
        }
    }

    fn set_hovered(&mut self, over: bool, now: f64, tx: &mut Tx) {
        let next = over && !self.opened && !self.toasts.entries().is_empty();
        if self.hovered == next {
            tx.live_only();
            return;
        }
        self.hovered = next;
        if !self.opened && !self.toasts.entries().is_empty() {
            self.reconcile_stack_pause(now);
            self.sync_wake(tx);
        }
        tx.live_only();
    }

    fn set_focused_within(&mut self, inside: bool, now: f64, tx: &mut Tx) {
        let next = inside && !self.opened && !self.toasts.entries().is_empty();
        if self.focused_within == next {
            tx.live_only();
            return;
        }
        self.focused_within = next;
        if !self.opened && !self.toasts.entries().is_empty() {
            self.reconcile_stack_pause(now);
            self.sync_wake(tx);
        }
        tx.live_only();
    }

    fn dismiss_record(&mut self, id: u64, now: f64, tx: &mut Tx) {
        if self.dismiss_where(now, |entry| entry.options.id == id) {
            self.sync_wake(tx);
            tx.instant();
        }
    }

    fn anchor_bubbles(&mut self, now: f64) {
        if self.paused() {
            return;
        }
        for entry in self.toasts.entries_mut() {
            if let theme::ToastTimer::Paused { left } = entry.timer {
                entry.timer = theme::ToastTimer::Running { due: now + left };
            }
        }
    }

    fn pause_bubbles(&mut self, now: f64) {
        self.opened = true;
        self.hovered = false;
        self.focused_within = false;
        self.filter = theme::Filter::All;
        let _ = self.toasts.step(theme::ToastEvent::Page {
            page: theme::ToastPage::Hidden,
            now,
        });
        if self.toasts.stack().expanded() {
            let _ = self.toasts.step(theme::ToastEvent::PointerLeft { now });
        }
    }

    fn resume_bubbles(&mut self, now: f64) {
        if self.opened {
            self.opened = false;
            let _ = self.toasts.step(theme::ToastEvent::Page {
                page: theme::ToastPage::Shown,
                now,
            });
        }
    }
}

#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
fn maybe_load_fixture(s: &State, inbox: &mut Inbox) -> bool {
    if inbox.fixture_loaded {
        return false;
    }
    let Some(path) = std::env::var_os("CODENOMAD_NOTIFICATION_FIXTURE") else {
        inbox.fixture_loaded = true;
        return false;
    };
    let Ok(raw) = std::fs::read_to_string(&path) else {
        inbox.fixture_loaded = true;
        return false;
    };
    let Ok(spec) = serde_json::from_str::<serde_json::Value>(&raw) else {
        inbox.fixture_loaded = true;
        return false;
    };
    let items = spec["items"].as_array().cloned().unwrap_or_default();
    let needs_target = items
        .iter()
        .any(|item| item["withSessionAction"].as_bool() == Some(true));
    let live_target = crate::workspace::notification_target(s).map(|(target, _)| target);
    if needs_target && live_target.is_none() {
        return false;
    }
    inbox.fixture_loaded = true;
    inbox.clock_override_ms = spec["nowMs"].as_i64();
    let fallback_now = inbox.now_ms();
    for item in items {
        let title = item["title"].as_str().unwrap_or_default();
        let body = item["body"].as_str().unwrap_or_default();
        let variant = match item["variant"].as_str().unwrap_or("info") {
            "success" => theme::Variant::Success,
            "warning" => theme::Variant::Warning,
            "error" => theme::Variant::Error,
            _ => theme::Variant::Info,
        };
        let created_at_ms = item["createdAtMs"].as_i64().unwrap_or(fallback_now);
        let read = item["read"].as_bool().unwrap_or(false);
        let target = if item["withSessionAction"].as_bool() == Some(true) {
            live_target.clone()
        } else {
            None
        };
        inbox.push_history_entry(title, body, variant, created_at_ms, read, target);
    }
    true
}

pub(crate) fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut inbox = std::mem::take(&mut s.notifications.in_app);
    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    let seeded = maybe_load_fixture(s, &mut inbox);
    #[cfg(not(all(feature = "test-support", not(target_arch = "wasm32"))))]
    let seeded = false;
    let prior = (inbox.history.len(), inbox.toasts.entries().len());
    let current = |record: &Record| {
        record
            .target
            .as_ref()
            .is_none_or(|target| crate::workspace::owns_notification(s, target))
    };
    inbox
        .history
        .retain(|(record, _)| !record.relayed || current(record));
    inbox.dismiss_where(now, |entry| !current(&entry.options));
    inbox.anchor_bubbles(now);
    let _ = inbox.toasts.step(theme::ToastEvent::Tick { now });
    if inbox.toasts.entries().is_empty() {
        inbox.reconcile_stack_pause(now);
    }
    inbox.sync_wake(tx);
    #[cfg(target_arch = "wasm32")]
    if let Some(announcement) = inbox.announcement() {
        layout::announce_polite(tx, announcement);
    }
    let changed = seeded || prior != (inbox.history.len(), inbox.toasts.entries().len());
    s.notifications.in_app = inbox;
    if changed {
        s.notifications.sync_badge();
    }
    changed
}

pub(crate) fn measure(s: &mut State, [_, _, width, height]: [f32; 4], tx: &mut Tx) -> bool {
    let viewport = &mut s.notifications.in_app.viewport;
    if *viewport != (width, height) {
        *viewport = (width, height);
        tx.instant();
        true
    } else {
        false
    }
}

pub(crate) fn entry(s: &State, touch: bool, skip_tab: bool) -> El {
    entry_with(s, touch, skip_tab, false)
}

pub(crate) fn direct_entry(s: &State, touch: bool, skip_tab: bool) -> El {
    entry_with(s, touch, skip_tab, true)
}

fn entry_with(s: &State, touch: bool, skip_tab: bool, compact: bool) -> El {
    let inbox = &s.notifications.in_app;
    inbox.touch.set(touch);
    let unread = inbox.unread();
    let count = (unread > 0).then(|| {
        (
            if unread > 9 {
                "9+".into()
            } else {
                unread.to_string()
            },
            t("toastHistory.unread").replace("{count}", &unread.to_string()),
        )
    });
    let on_press = |s: &mut State, tx: &mut Tx| {
        crate::shell::Panels::dismiss_outside(s, tx);
        if s.notifications.in_app.opened {
            close(s, tx);
        } else {
            s.notifications.in_app.pause_bubbles(tx.clock());
            s.notifications.in_app.sync_wake(tx);
            tx.focus_when_shown("notification-history-close", tx.focus_visible());
            tx.instant();
        }
    };
    if compact {
        theme::compact_bell(
            t("toastHistory.title"),
            count,
            inbox.opened,
            touch,
            skip_tab,
            on_press,
        )
    } else {
        theme::bell(
            t("toastHistory.title"),
            count,
            inbox.opened,
            touch,
            skip_tab,
            on_press,
        )
    }
}

pub(crate) fn open_history(s: &mut State, tx: &mut Tx) {
    if !s.notifications.in_app.opened {
        s.notifications.in_app.pause_bubbles(tx.clock());
        s.notifications.in_app.sync_wake(tx);
        tx.focus_when_shown("notification-history-close", tx.focus_visible());
        tx.instant();
    }
}

fn close(s: &mut State, tx: &mut Tx) {
    s.notifications.in_app.resume_bubbles(tx.clock());
    s.notifications.in_app.sync_wake(tx);
    tx.return_focus(theme::ANCHOR, tx.focus_visible());
    tx.instant();
}

pub(crate) fn layers(s: &State, output: &mut Vec<El>) {
    let inbox = &s.notifications.in_app;
    if !inbox.toasts.entries().is_empty() && !inbox.opened {
        output.push(theme::toast_region(
            "notification-bubbles",
            t("settings.nav.notifications"),
            inbox
                .toasts
                .entries()
                .iter()
                .rev()
                .map(|entry| bubble_card(s, &entry.options, inbox.viewport.1)),
            inbox.viewport.0,
            |s: &mut State, over, tx| {
                s.notifications.in_app.set_hovered(over, tx.clock(), tx);
            },
            |s: &mut State, inside, tx| {
                s.notifications
                    .in_app
                    .set_focused_within(inside, tx.clock(), tx);
            },
        ));
    }
    if inbox.opened {
        let unread = inbox.unread();
        let has_items = !inbox.history.is_empty();
        let unread_badge = (unread > 0).then(|| {
            (
                unread.to_string(),
                t("toastHistory.unread").replace("{count}", &unread.to_string()),
            )
        });
        let actions_toolbar = Some(theme::actions_toolbar(
            has_items,
            unread > 0,
            t("toastHistory.markAllRead"),
            t("toastHistory.clearAll"),
            t("toastHistory.viewSettings"),
            |s: &mut State, tx| {
                s.notifications
                    .in_app
                    .history
                    .iter_mut()
                    .for_each(|(_, read)| *read = true);
                s.notifications.sync_badge();
                tx.instant();
            },
            |s: &mut State, tx| {
                s.notifications.in_app.history.clear();
                s.notifications.sync_badge();
                s.notifications.in_app.filter = theme::Filter::All;
                tx.instant();
            },
            |s: &mut State, tx| {
                s.notifications.in_app.resume_bubbles(tx.clock());
                s.notifications.in_app.sync_wake(tx);
                tx.instant();
                crate::settings::open_notifications(s);
            },
        ));
        let filter_toolbar = has_items.then(|| {
            let labels = theme::Filter::ALL.map(|filter| (filter, t(filter.label_key())));
            theme::filter_bar(
                t("toastHistory.filter.label"),
                inbox.filter,
                labels,
                |s: &mut State, filter, tx| {
                    s.notifications.in_app.filter = filter;
                    tx.instant();
                },
            )
        });

        let body_items = if !has_items {
            vec![theme::empty_state(
                t("toastHistory.empty"),
                "notification-history-empty",
            )]
        } else {
            let now_ms = inbox.now_ms();
            let reveal_delete = inbox.touch.get() || theme::is_mobile_viewport(inbox.viewport.0);
            let mut groups: Vec<(theme::DateGroup, Vec<El>)> = Vec::new();
            for (record, read) in inbox
                .history
                .iter()
                .filter(|(record, _)| inbox.filter.matches(record.variant))
            {
                let (group, time) = time::classify_and_format(record.created_at_ms, now_ms);
                let item_el = history_card(s, record, *read, &time, reveal_delete);
                if let Some((current, items)) = groups.last_mut()
                    && *current == group
                {
                    items.push(item_el);
                } else {
                    groups.push((group, vec![item_el]));
                }
            }
            if groups.is_empty() {
                vec![theme::empty_state(
                    t("toastHistory.empty.filter"),
                    "notification-history-empty-filter",
                )]
            } else {
                let mut seen = [0usize; 3];
                groups
                    .into_iter()
                    .map(|(group, items)| {
                        let slot = match group {
                            theme::DateGroup::Today => 0,
                            theme::DateGroup::Yesterday => 1,
                            theme::DateGroup::Earlier => 2,
                        };
                        let occurrence = seen[slot];
                        seen[slot] += 1;
                        theme::group_section(group, occurrence, t(group.label_key()), items)
                    })
                    .collect()
            }
        };

        use rune_theme_codenomad::window_control::{CloseKind, close_button};
        output.push(theme::history(
            theme::HistoryChrome {
                title: t("toastHistory.title"),
                unread_badge,
                close_control: close_button(CloseKind::Window, t("toastHistory.close"), close)
                    .key("notification-history-close"),
                actions_toolbar,
                filter_toolbar,
            },
            body_items,
            inbox.viewport,
            close,
        ));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn update_action_label(s: &State, version: &str) -> &'static str {
    if s.desktop_updates.installable_offer(version).is_some() {
        t("releases.desktop.install")
    } else {
        t("releases.upgradeRequired.action.getUpdate")
    }
}

pub(super) fn invoke_update(s: &mut State, id: Option<u64>, action: &RecordAction, tx: &mut Tx) {
    if s.notifications.in_app.opened {
        close(s, tx);
    }
    if let Some(id) = id {
        s.notifications.in_app.read(id);
        s.notifications.sync_badge();
        s.notifications.in_app.dismiss_record(id, tx.clock(), tx);
    }
    let url: &str = match action {
        RecordAction::OpenUpdate { url } => {
            #[cfg(not(target_arch = "wasm32"))]
            {
                crate::launcher::desktop_updates::check_announced(s, url.clone(), tx);
                return;
            }
            #[cfg(target_arch = "wasm32")]
            url
        }
        #[cfg(not(target_arch = "wasm32"))]
        RecordAction::InstallUpdate { version } => {
            if crate::launcher::start_desktop_update_install_for_version(s, version, tx) {
                return;
            }
            let Some(url) = crate::launcher::desktop_updates::remote_release_url(s, version) else {
                crate::launcher::desktop_updates::trigger_check(s, tx);
                return;
            };
            url
        }
        #[cfg(not(target_arch = "wasm32"))]
        RecordAction::ReleasePage { url } => url,
        #[cfg(not(target_arch = "wasm32"))]
        RecordAction::DownloadApk { version } => {
            crate::launcher::desktop_updates::open_apk(s, version, tx);
            return;
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    let fallback = url.to_owned();
    let _ = tx.open_url_then(url, move |s: &mut State, result, tx| {
        if result.is_err() {
            #[cfg(not(target_arch = "wasm32"))]
            {
                super::desktop_notice(s, super::DesktopNotice::Failed(fallback));
                tx.instant();
            }
            #[cfg(target_arch = "wasm32")]
            crate::settings::open_preferences(s);
        }
        let _ = tx;
    });
}

fn release_action(
    _s: &State,
    action: &RecordAction,
    id: u64,
) -> theme::HistoryAction<'static, State> {
    let label = match action {
        RecordAction::OpenUpdate { .. } => {
            if cfg!(target_arch = "wasm32") {
                t("releases.devUpdateAvailable.action")
            } else {
                t("releases.upgradeRequired.action.getUpdate")
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        RecordAction::ReleasePage { .. } => t("releases.upgradeRequired.action.getUpdate"),
        #[cfg(not(target_arch = "wasm32"))]
        RecordAction::DownloadApk { .. } => t("settings.info.updates.downloadApk"),
        #[cfg(not(target_arch = "wasm32"))]
        RecordAction::InstallUpdate { version } => update_action_label(_s, version),
    };
    let action = action.clone();
    theme::HistoryAction {
        label,
        invoke: Box::new(move |s, tx| invoke_update(s, Some(id), &action, tx)),
    }
}

fn history_card(s: &State, record: &Record, read: bool, time: &str, reveal_delete: bool) -> El {
    let id = record.id;
    let read_label = if read {
        record.title.clone()
    } else {
        format!(
            "{} · {}",
            record.title,
            t("toastHistory.unread").replace("{count}", "1")
        )
    };
    let action = match &record.action {
        Some(action) => Some(release_action(s, action, id)),
        None => record
            .target
            .clone()
            .filter(|target| crate::workspace::owns_notification(s, target))
            .map(|target| {
                let label = if target.session.is_empty() {
                    "folderSelection.recent.switchToOpenProject"
                } else {
                    "interruption.viewConversation"
                };
                theme::HistoryAction {
                    label: t(label),
                    invoke: Box::new(move |s: &mut State, tx: &mut Tx| {
                        if s.notifications.in_app.opened {
                            close(s, tx);
                        }
                        s.notifications.in_app.read(id);
                        s.notifications.sync_badge();
                        s.notifications.in_app.dismiss_record(id, tx.clock(), tx);
                        activate_notice(s, target.clone());
                    }),
                }
            }),
    };
    theme::history_item(
        theme::HistoryItem {
            id,
            variant: record.variant,
            title: &record.title,
            body: &record.body,
            time,
            read,
            reveal_delete,
            read_label: &read_label,
            delete_label: t("toastHistory.deleteItem"),
        },
        action,
        move |s: &mut State, tx| {
            s.notifications.in_app.read(id);
            s.notifications.sync_badge();
            tx.instant();
        },
        move |s: &mut State, tx| {
            s.notifications
                .in_app
                .history
                .retain(|(record, _)| record.id != id);
            s.notifications.sync_badge();
            tx.instant();
        },
    )
}

fn bubble_card(s: &State, record: &Record, height: f32) -> El {
    let skip_tab = s.shell.has_floating();
    let id = record.id;
    let mut toolbar = layout::action_row();
    if let Some(action) = &record.action {
        let action = release_action(s, action, id);
        toolbar = toolbar.child(
            layout::button_tx(action.label, false, action.invoke).tab_index(if skip_tab {
                -1
            } else {
                0
            }),
        );
    } else if let Some(target) = record
        .target
        .clone()
        .filter(|target| crate::workspace::owns_notification(s, target))
    {
        let label = if target.session.is_empty() {
            "folderSelection.recent.switchToOpenProject"
        } else {
            "interruption.viewConversation"
        };
        toolbar = toolbar.child(
            layout::button_tx(t(label), false, move |s: &mut State, tx| {
                s.notifications.in_app.read(id);
                s.notifications.sync_badge();
                s.notifications.in_app.dismiss_record(id, tx.clock(), tx);
                activate_notice(s, target.clone());
            })
            .tab_index(if skip_tab { -1 } else { 0 }),
        );
    }
    toolbar = toolbar.child(
        layout::button_tx(t("toastHistory.close"), false, move |s: &mut State, tx| {
            s.notifications.in_app.dismiss_record(id, tx.clock(), tx);
        })
        .tab_index(if skip_tab { -1 } else { 0 })
        .key(format!("notification-dismiss-{id}")),
    );
    theme::toast(
        theme::ToastCard {
            key: format!("notification-{id}"),
            variant: record.variant,
            title: &record.title,
            body: &record.body,
            toolbar,
            bubble_height: Some(height),
            skip_tab,
        },
        move |s: &mut State, tx| {
            s.notifications.in_app.dismiss_record(id, tx.clock(), tx);
        },
    )
}

#[cfg(test)]
mod tests;
