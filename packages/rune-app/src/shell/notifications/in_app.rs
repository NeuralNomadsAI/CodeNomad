mod time;

use super::{Target, activate_notice};
use crate::{State, settings::notification_routing::Route, strings::t};
use rune::{El, Tx};
use rune_theme_codenomad::{layout, shell::notices as theme};
use std::{collections::VecDeque, rc::Rc, time::Duration};

const HISTORY: usize = 50;
const BUBBLES: usize = 3;
const LIFETIME: Duration = Duration::from_secs(10);

pub(super) enum BubbleOptions {
    Default,
    Toast(u32),
    Compaction,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum BubbleDeadline {
    Remaining(Duration),
    At(f64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RecordAction {
    OpenUpdate { version: String, url: String },
}

struct Record {
    id: u64,
    variant: theme::Variant,
    title: String,
    body: String,
    created_at_ms: i64,
    target: Option<Target>,
    action: Option<RecordAction>,
    replace: bool,
    #[cfg(any(test, target_arch = "wasm32"))]
    announced: std::cell::Cell<bool>,
}

#[derive(Default)]
pub(super) struct Inbox {
    next: u64,
    history: VecDeque<(Rc<Record>, bool)>,
    bubbles: VecDeque<(Rc<Record>, BubbleDeadline)>,
    opened: bool,
    filter: theme::Filter,
    scheduled_wake: Option<f64>,
    viewport: (f32, f32),
    touch: std::cell::Cell<bool>,
    dirty: bool,
    announced_update: Option<(String, String)>,
    close_control: crate::window_control::WindowCloseState,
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
            None,
            route,
            options,
        );
    }

    pub(super) fn update_announced(&self, server_key: &str, version: &str) -> bool {
        self.announced_update
            .as_ref()
            .is_some_and(|(srv, ver)| srv == server_key && ver == version)
    }

    pub(super) fn mark_update_announced(&mut self, server_key: String, version: String) {
        self.announced_update = Some((server_key, version));
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_variant_with_action(
        &mut self,
        title: &str,
        body: &str,
        variant: theme::Variant,
        target: Option<Target>,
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
        if record.replace
            && let Some(target) = &record.target
        {
            self.bubbles.retain(|(current, _)| {
                !current.replace
                    || current
                        .target
                        .as_ref()
                        .is_none_or(|old| !old.same_event_scope(target))
            });
        }
        if route.screen {
            let duration = match options {
                // A supplied zero falls back to the Solid Toaster's eight-second default.
                BubbleOptions::Toast(0) => Duration::from_secs(8),
                BubbleOptions::Toast(ms) => Duration::from_millis(u64::from(ms)),
                _ => LIFETIME,
            };
            self.bubbles
                .push_front((record, BubbleDeadline::Remaining(duration)));
            if self.bubbles.len() > BUBBLES {
                self.bubbles.pop_back();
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
            .bubbles
            .iter()
            .rev()
            .filter(|(record, _)| !record.announced.replace(true))
            .map(|(record, _)| format!("{}\n{}", record.title, record.body))
            .peekable();
        pending.peek()?;
        // A transaction keeps one announcement. Preserve every new bubble in that update.
        Some(pending.collect::<Vec<_>>().join("\n"))
    }

    fn next_expiration(&self) -> Option<f64> {
        self.bubbles
            .iter()
            .filter_map(|(_, deadline)| match *deadline {
                BubbleDeadline::At(at) => Some(at),
                BubbleDeadline::Remaining(_) => None,
            })
            .min_by(f64::total_cmp)
    }

    pub(super) fn take_change(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    pub(super) fn is_open(&self) -> bool {
        self.opened
    }

    pub(super) fn has_visible_bubbles(&self) -> bool {
        !self.bubbles.is_empty() && !self.opened
    }

    pub(super) fn forget_tab(&mut self, tab: &str) {
        let keep = |record: &Record| {
            record
                .target
                .as_ref()
                .and_then(|target| target.tab.as_deref())
                != Some(tab)
        };
        self.bubbles.retain(|(record, _)| keep(record));
    }

    fn unread(&self) -> usize {
        self.history.iter().filter(|(_, read)| !read).count()
    }

    fn read(&mut self, id: u64) {
        if let Some((_, read)) = self.history.iter_mut().find(|(record, _)| record.id == id) {
            *read = true;
        }
    }

    fn anchor_bubbles(&mut self, now: f64) {
        for (_, deadline) in &mut self.bubbles {
            if let BubbleDeadline::Remaining(duration) = *deadline {
                *deadline = BubbleDeadline::At(now + duration.as_secs_f64());
            }
        }
    }

    fn pause_bubbles(&mut self, now: f64) {
        self.opened = true;
        self.filter = theme::Filter::All;
        self.scheduled_wake = None;
        for (_, deadline) in &mut self.bubbles {
            if let BubbleDeadline::At(at) = *deadline {
                *deadline = BubbleDeadline::Remaining(Duration::from_secs_f64((at - now).max(0.0)));
            }
        }
    }

    fn resume_bubbles(&mut self, now: f64) {
        if self.opened {
            self.opened = false;
            self.scheduled_wake = None;
            self.anchor_bubbles(now);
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
    let prior = (inbox.history.len(), inbox.bubbles.len());
    let current = |record: &Record| {
        record
            .target
            .as_ref()
            .is_none_or(|target| crate::workspace::owns_notification(s, target))
    };
    let visible = !inbox.opened;
    if visible {
        inbox.anchor_bubbles(now);
    }
    inbox.bubbles.retain(|(record, deadline)| {
        let alive = match *deadline {
            BubbleDeadline::At(at) => !visible || at > now,
            BubbleDeadline::Remaining(_) => true,
        };
        alive && current(record)
    });
    if visible && let Some(deadline) = inbox.next_expiration() {
        if inbox.scheduled_wake != Some(deadline) {
            inbox.scheduled_wake = Some(deadline);
            tx.wake_at(deadline);
        }
    } else {
        inbox.scheduled_wake = None;
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(announcement) = inbox.announcement() {
        layout::announce_polite(tx, announcement);
    }
    let changed = seeded || prior != (inbox.history.len(), inbox.bubbles.len());
    s.notifications.in_app = inbox;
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
        tx.focus_when_shown("notification-history-close", tx.focus_visible());
        tx.instant();
    }
}

fn close(s: &mut State, tx: &mut Tx) {
    s.notifications.in_app.resume_bubbles(tx.clock());
    tx.return_focus(theme::ANCHOR, tx.focus_visible());
    tx.instant();
}

pub(crate) fn layers(s: &State, output: &mut Vec<El>) {
    let inbox = &s.notifications.in_app;
    if !inbox.bubbles.is_empty() && !inbox.opened {
        output.push(
            theme::bubbles(
                inbox
                    .bubbles
                    .iter()
                    .map(|(record, _)| bubble_card(s, record, inbox.viewport.1)),
                inbox.viewport.0,
            )
            .key("notification-bubbles"),
        );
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
                tx.instant();
            },
            |s: &mut State, tx| {
                s.notifications.in_app.history.clear();
                s.notifications.in_app.filter = theme::Filter::All;
                tx.instant();
            },
            |s: &mut State, tx| {
                s.notifications.in_app.resume_bubbles(tx.clock());
                tx.instant();
                // settings/window.rs exposes open_preferences; switch to a notifications-section opener when available.
                crate::settings::open_preferences(s);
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

        output.push(theme::history(
            theme::HistoryChrome {
                title: t("toastHistory.title"),
                unread_badge,
                close_control: crate::window_control::close_button(
                    &inbox.close_control,
                    "notification-history-close",
                    layout::dark(),
                    None,
                    |s: &mut State| &mut s.notifications.in_app.close_control,
                    close,
                ),
                actions_toolbar,
                filter_toolbar,
            },
            body_items,
            inbox.viewport,
            close,
        ));
    }
}

fn update_action_label(s: &State, version: &str) -> &'static str {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if s.screen
            .launcher()
            .and_then(|l| l.desktop_update_offer.as_ref())
            .is_some_and(|offer| offer.version == version && offer.installable.is_some())
            && crate::platform::updater::in_place_ready()
        {
            return t("releases.desktop.install");
        }
        t("releases.upgradeRequired.action.getUpdate")
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (s, version);
        t("releases.devUpdateAvailable.action")
    }
}

fn open_update_url(s: &mut State, id: u64, version: &str, url: &str, tx: &mut Tx) {
    if s.notifications.in_app.opened {
        close(s, tx);
    }
    s.notifications.in_app.read(id);
    s.notifications
        .in_app
        .bubbles
        .retain(|(record, _)| record.id != id);
    #[cfg(not(target_arch = "wasm32"))]
    if crate::launcher::start_desktop_update_install_for_version(s, Some(version)) {
        return;
    }
    #[cfg(target_arch = "wasm32")]
    let _ = version;
    let _ = tx.open_url_then(url, |s: &mut State, result, _| {
        if result.is_err() {
            crate::settings::open_preferences(s);
        }
    });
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
        Some(RecordAction::OpenUpdate { version, url }) => {
            let version = version.clone();
            let url = url.clone();
            Some(theme::HistoryAction {
                label: update_action_label(s, &version),
                invoke: Box::new(move |s: &mut State, tx: &mut Tx| {
                    open_update_url(s, id, &version, &url, tx);
                }),
            })
        }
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
                        s.notifications
                            .in_app
                            .bubbles
                            .retain(|(record, _)| record.id != id);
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
            tx.instant();
        },
        move |s: &mut State, tx| {
            s.notifications
                .in_app
                .history
                .retain(|(record, _)| record.id != id);
            tx.instant();
        },
    )
}

fn bubble_card(s: &State, record: &Record, height: f32) -> El {
    let skip_tab = s.shell.has_floating();
    let id = record.id;
    let title = theme::title(&record.title);
    let mut toolbar = layout::action_row();
    if let Some(RecordAction::OpenUpdate { version, url }) = &record.action {
        let version = version.clone();
        let url = url.clone();
        toolbar = toolbar.child(
            layout::button_tx(
                update_action_label(s, &version),
                false,
                move |s: &mut State, tx| {
                    open_update_url(s, id, &version, &url, tx);
                },
            )
            .tab_index(if skip_tab { -1 } else { 0 }),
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
            layout::button_tx(t(label), false, move |s: &mut State, _| {
                s.notifications.in_app.read(id);
                s.notifications
                    .in_app
                    .bubbles
                    .retain(|(record, _)| record.id != id);
                activate_notice(s, target.clone());
            })
            .tab_index(if skip_tab { -1 } else { 0 }),
        );
    }
    toolbar = toolbar.child(
        layout::button(t("toastHistory.close"), false, move |s: &mut State| {
            s.notifications
                .in_app
                .bubbles
                .retain(|(record, _)| record.id != id);
        })
        .tab_index(if skip_tab { -1 } else { 0 })
        .key(format!("notification-dismiss-{id}")),
    );
    theme::record(title, &record.body, toolbar, Some(height), skip_tab)
        .key(format!("notification-{id}"))
}

#[cfg(test)]
mod tests;
