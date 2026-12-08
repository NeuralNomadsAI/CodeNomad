mod time;

use super::{Target, activate_notice};
use crate::{State, settings::notification_routing::Route, strings::t};
use rune::{El, Tx};
use rune_theme_codenomad::{layout, shell::notices as theme};
use std::{collections::VecDeque, rc::Rc, time::Duration};

const HISTORY: usize = 50;
const BUBBLES: usize = 3;
const LIFETIME: Duration = Duration::from_secs(10);

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn test_update_bubbles(s: &State) -> Vec<(&str, bool)> {
    s.notifications
        .in_app
        .bubbles
        .iter()
        .map(|(record, _)| (record.body.as_str(), record.action.is_some()))
        .collect()
}

pub(super) enum BubbleOptions {
    Default,
    Toast(u32),
    Compaction,
    #[cfg(not(target_arch = "wasm32"))]
    Persistent,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum BubbleDeadline {
    Remaining(Duration),
    At(f64),
    #[cfg(not(target_arch = "wasm32"))]
    Persistent,
}

#[derive(Clone)]
pub(super) enum RecordAction {
    RetryProjectRelease {
        backend: crate::backend::Backend,
        workspace: String,
    },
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
    announced_updates: VecDeque<(String, String)>,
    #[cfg(not(target_arch = "wasm32"))]
    desktop_notice: Option<u64>,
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
    pub(super) fn replace_desktop_notice(&mut self) {
        if let Some(id) = self.desktop_notice.replace(self.next) {
            self.bubbles.retain(|(record, _)| record.id != id);
            self.dirty = true;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn clear_apk_notice(&mut self) -> bool {
        let count = self.bubbles.len();
        self.bubbles
            .retain(|(record, _)| !matches!(record.action, Some(RecordAction::DownloadApk { .. })));
        self.dirty |= count != self.bubbles.len();
        count != self.bubbles.len()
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
            let deadline = match options {
                // A supplied zero falls back to the Solid Toaster's eight-second default.
                BubbleOptions::Toast(0) => BubbleDeadline::Remaining(Duration::from_secs(8)),
                BubbleOptions::Toast(ms) => {
                    BubbleDeadline::Remaining(Duration::from_millis(u64::from(ms)))
                }
                #[cfg(not(target_arch = "wasm32"))]
                BubbleOptions::Persistent => BubbleDeadline::Persistent,
                _ => BubbleDeadline::Remaining(LIFETIME),
            };
            self.bubbles.push_front((record, deadline));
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
                _ => None,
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

    pub(super) fn unread(&self) -> usize {
        self.history.iter().filter(|(_, read)| !read).count()
    }

    /// Marks every unread notification about `session` read; returns whether one was unread.
    pub(super) fn read_session(&mut self, session: &str) -> bool {
        let mut changed = false;
        for (record, read) in &mut self.history {
            if !*read
                && record
                    .target
                    .as_ref()
                    .is_some_and(|target| target.session == session)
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
            _ => true,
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
    if seeded {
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
        s.notifications
            .in_app
            .bubbles
            .retain(|(record, _)| record.id != id);
    }
    let url = match action {
        RecordAction::RetryProjectRelease { backend, workspace } => {
            if let Some(id) = id {
                s.notifications
                    .in_app
                    .history
                    .retain(|(record, _)| record.id != id);
                s.notifications.sync_badge();
            }
            super::messages::release_project(s, backend.clone(), workspace.clone());
            return;
        }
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
            if !crate::launcher::start_desktop_update_install_for_version(s, version, tx) {
                crate::launcher::desktop_updates::trigger_check(s, tx);
            }
            return;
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
    let fallback = url.clone();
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
        RecordAction::RetryProjectRelease { .. } => t("loadingScreen.remoteUnavailable.retry"),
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

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn failed_tab_close_offers_retry_of_the_original_project_connection() {
    crate::platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let (wake, ready) = codenomad_client::bounded(8);
        let mut s = crate::init();
        s.wake = std::sync::Arc::new(move || {
            let _ = wake.try_send(());
        });
        let project = crate::catalog::Project {
            id: "owned".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let mut launcher = crate::launcher::Launcher::fixture();
        launcher.connection = Some(http.backend.clone());
        crate::launcher::set_project(&mut launcher, Some(project.clone()));
        s.screen = crate::Screen::Launcher(Box::new(launcher));
        let mut ui = crate::workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        crate::workspace::opened(&mut s, &project);
        let key = s.workspace.as_ref().unwrap().active_key().to_owned();
        let mut rt = rune::Runtime::new(
            s,
            |_, _| rune::el(),
            (800.0, 600.0),
            rune::Env::new(false, 1.0),
        );
        rt.update(|s, tx| crate::workspace::close_ordinary(s, &key, tx));
        assert_ne!(rt.state.workspace.as_ref().unwrap().active_key(), key);
        let req = http.accept().await;
        assert!(req.header.starts_with("DELETE /api/workspaces/owned HTTP/"));
        req.reply(503, serde_json::Value::Null).await;
        let (id, action) = crate::files::test_http::wait(async {
            loop {
                ready.recv().await.unwrap();
                super::messages::poll(&mut rt.state);
                if let Some((record, _)) = rt.state.notifications.in_app.history.back()
                    && let Some(action) = &record.action
                {
                    break (record.id, action.clone());
                }
            }
        })
        .await;
        rt.update(|s, tx| invoke_update(s, Some(id), &action, tx));
        let req = http.accept().await;
        assert!(req.header.starts_with("DELETE /api/workspaces/owned HTTP/"));
        req.reply(204, serde_json::Value::Null).await;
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
    let title = theme::title(&record.title);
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
            layout::button_tx(t(label), false, move |s: &mut State, _| {
                s.notifications.in_app.read(id);
                s.notifications.sync_badge();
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
