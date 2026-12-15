mod time;
mod view;

use super::Target;
use crate::{State, settings::notification_routing::Route};
use rune::{Tx, WakeKey};
#[cfg(target_arch = "wasm32")]
use rune_theme_codenomad::layout;
use rune_theme_codenomad::shell::notices as theme;
use std::{collections::VecDeque, rc::Rc, time::Duration};
#[cfg(not(target_arch = "wasm32"))]
pub(super) use view::invoke_update;
pub(crate) use view::{direct_entry, entry, layers, open_history};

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

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_toasts;
