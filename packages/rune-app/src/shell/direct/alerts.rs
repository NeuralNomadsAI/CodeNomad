//! System alerts for new Direct messages, and the thread a tapped one opens.
use super::{View, open_from_push, window};
use crate::{
    State,
    backend::Backend,
    launcher::{saved_server, server_add},
    platform::notification_permission::DirectTap,
    settings::{self, ConfirmedRoute},
    shell::notifications::DirectPresented,
    strings::{self, t},
};
use codenomad_client::{
    direct::{DirectThreadSummary, Sender},
    push::{PushAlertKind, PushRouteTarget},
    runtime::Instant,
};
use rune::Tx;
use std::{collections::HashMap, time::Duration};

/// How long after the tap the app may still move by itself.
const WAIT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Alerts {
    /// By server, kept across reconnects and server switches.
    servers: HashMap<String, ServerAlerts>,
    /// The connection generation whose whole thread list has been read.
    pub(super) listed: Option<u64>,
    /// A new message waits for the confirmed notification settings.
    pub(super) pending_reconcile: bool,
    pub(super) pending_route: Option<PendingRoute>,
    /// Window focus, Direct open and its thread at the last reconciliation.
    watched: (bool, bool, Option<String>),
}

#[derive(Default)]
struct ServerAlerts {
    /// What was already there when first listed is never announced.
    seeded: bool,
    seen: HashMap<String, String>,
    active: HashMap<String, DirectPresented>,
}

pub(super) struct PendingRoute {
    tap: DirectTap,
    /// Set once the app is settled: going elsewhere afterwards gives the tap up.
    ticket: Option<u64>,
    until: Instant,
    server_switched: bool,
}

/// The server a backend reaches, in the terms a tap names it.
struct Server {
    id: Option<String>,
    url: String,
    /// Its saved profile, when it is not the home server.
    profile: Option<String>,
}

enum Step {
    Wait,
    Switched,
    Done,
    Gone,
}

fn normalize_url(raw: &str) -> String {
    let trimmed = raw.trim();
    match url::Url::parse(trimmed) {
        Ok(parsed) => parsed.as_str().trim_end_matches('/').to_owned(),
        Err(_) => trimmed.trim_end_matches('/').to_owned(),
    }
}

fn server_of(s: &State, backend: &Backend) -> Server {
    let saved = s
        .screen
        .launcher()
        .filter(|l| {
            l.connection
                .as_ref()
                .is_some_and(|c| c.client.same_connection(&backend.client))
        })
        .and_then(|l| l.saved_server.as_ref());
    Server {
        id: backend.client.server_identity().map(str::to_owned),
        url: normalize_url(saved.map_or(&backend.base, |saved| &saved.profile.base_url)),
        profile: saved.map(|saved| saved.profile.id.clone()),
    }
}

/// Stable across restarts, so a newer alert replaces the older one of its thread.
fn notification_id(server: &str, thread: &str) -> String {
    // FNV-1a.
    let hash = server
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    let thread: String = thread
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .collect();
    format!("direct-{hash:016x}-{thread}")
}

fn title(thread: &DirectThreadSummary) -> String {
    [thread.label.as_deref(), Some(thread.title.as_str())]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| t("direct.title"))
        .chars()
        .take(80)
        .collect()
}

/// Reconciles after anything changed: threads, settings, focus or the open thread.
pub(super) fn follow(s: &mut State, changed: bool) {
    let direct = &s.shell.direct;
    let watched = (
        s.notifications.focused() || window::is_focused(s),
        direct.opened,
        match &direct.view {
            View::Thread(id) => Some(id.clone()),
            View::Inbox => None,
        },
    );
    if changed || direct.alerts.pending_reconcile || direct.alerts.watched != watched {
        s.shell.direct.alerts.watched = watched;
        reconcile(s);
    }
}

/// Posts what arrived and removes what was read.
pub(super) fn reconcile(s: &mut State) {
    let Some(bound) = s.shell.direct.bound.clone() else {
        return;
    };
    let server = server_of(s, &bound);
    let key = server.id.clone().unwrap_or_else(|| server.url.clone());
    let mut alerts = s
        .shell
        .direct
        .alerts
        .servers
        .remove(&key)
        .unwrap_or_default();
    let locale = settings::app_locale(s);
    s.shell.direct.alerts.pending_reconcile =
        strings::with_locale(locale, || alerts.update(s, &bound, &server, &key));
    s.shell.direct.alerts.servers.insert(key, alerts);
}

impl ServerAlerts {
    /// Returns whether a message still waits for the settings.
    fn update(&mut self, s: &mut State, bound: &Backend, server: &Server, key: &str) -> bool {
        let direct = &s.shell.direct;
        let listed = direct.alerts.listed == Some(direct.generation);
        if !self.seeded {
            if listed {
                self.seeded = true;
                self.seen.extend(direct.threads.iter().filter_map(|thread| {
                    Some((thread.id.clone(), thread.last_message.as_ref()?.id.clone()))
                }));
            }
            return false;
        }
        let focused = s.notifications.focused() || window::is_focused(s);
        let reading = direct.opened
            && if window::is_hosting(s) {
                window::is_focused(s)
            } else {
                s.notifications.main_window_focused()
            };
        let route = settings::direct_notification_route(s);
        let pushed = settings::web_push_direct_status(s, bound);
        let mut pending = false;
        for thread in &direct.threads {
            let last = thread.last_message.as_ref();
            let reading_now =
                reading && matches!(&direct.view, View::Thread(id) if *id == thread.id);
            if reading_now
                || thread.unread_count == 0
                || last.is_some_and(|message| message.sender != Sender::Agent)
            {
                if let Some(message) = last {
                    self.seen.insert(thread.id.clone(), message.id.clone());
                }
                if let Some(shown) = self.active.remove(&thread.id) {
                    s.notifications.dismiss_direct(shown);
                }
                continue;
            }
            let Some(message) = last.filter(|m| self.seen.get(&thread.id) != Some(&m.id)) else {
                continue;
            };
            let (route, allow_focused) = match &route {
                ConfirmedRoute::Ready(route, allow_focused) => (route, *allow_focused),
                ConfirmedRoute::Refreshing | ConfirmedRoute::Missing => {
                    pending = true;
                    continue;
                }
                ConfirmedRoute::Unavailable => continue,
            };
            if !route.system || focused && !allow_focused {
                self.seen.insert(thread.id.clone(), message.id.clone());
                continue;
            }
            let Some(pushed) = pushed else {
                pending = true;
                continue;
            };
            self.seen.insert(thread.id.clone(), message.id.clone());
            if pushed {
                continue;
            }
            let tap = DirectTap {
                thread_id: thread.id.clone(),
                server_id: server.id.clone(),
                server_url: Some(server.url.clone()),
                profile_id: server.profile.clone(),
                is_home: server.profile.is_none(),
            };
            // The message text stays off the lock screen.
            if let Some(shown) = s.notifications.present_direct(
                &notification_id(key, &thread.id),
                &title(thread),
                t("push.alert.directMessage"),
                tap,
                s.wake.clone(),
            ) {
                // Not dismissed: the system replaces it in place.
                self.active.insert(thread.id.clone(), shown);
            }
        }
        if listed {
            let gone: Vec<String> = self
                .active
                .keys()
                .filter(|id| !direct.threads.iter().any(|thread| thread.id == **id))
                .cloned()
                .collect();
            for id in gone {
                if let Some(shown) = self.active.remove(&id) {
                    s.notifications.dismiss_direct(shown);
                }
            }
        }
        pending
    }
}

/// Takes tapped alerts and leads to the latest one's thread, on its own server only.
pub(super) fn poll_taps(s: &mut State, current: Option<&Backend>, tx: &mut Tx) -> bool {
    s.notifications.set_direct_wake(&s.wake);
    if let Some(tap) = s.notifications.take_direct_taps().pop() {
        // A starting app still restores by itself: that is not going elsewhere.
        let settled = current.is_some_and(|b| b.client.server_identity().is_some())
            && !crate::workspace::busy(s);
        let ticket = s.notifications.supersede_navigation();
        s.shell.direct.alerts.pending_route = Some(PendingRoute {
            tap,
            ticket: settled.then_some(ticket),
            until: Instant::now() + WAIT,
            server_switched: false,
        });
    }
    let Some(mut route) = s.shell.direct.alerts.pending_route.take() else {
        return false;
    };
    if Instant::now() >= route.until
        || route
            .ticket
            .is_some_and(|ticket| ticket != s.notifications.navigation_ticket())
    {
        return false;
    }
    match step(s, &route, current, tx) {
        Step::Wait => {
            s.shell.direct.alerts.pending_route = Some(route);
            false
        }
        Step::Switched => {
            route.server_switched = true;
            route.ticket = Some(s.notifications.navigation_ticket());
            s.shell.direct.alerts.pending_route = Some(route);
            (s.wake)();
            true
        }
        Step::Done => true,
        Step::Gone => false,
    }
}

fn step(s: &mut State, route: &PendingRoute, current: Option<&Backend>, tx: &mut Tx) -> Step {
    let tap = &route.tap;
    let Some(backend) = current.filter(|_| !crate::workspace::busy(s)) else {
        return Step::Wait;
    };
    // A server which has not said who it is yet cannot be compared.
    if tap.server_id.is_some() && backend.client.server_identity().is_none() {
        return Step::Wait;
    }
    let here = server_of(s, backend);
    let reached = match (&tap.server_id, &tap.server_url) {
        (Some(id), _) => here.id.as_ref() == Some(id),
        (None, Some(url)) => normalize_url(url) == here.url,
        (None, None) => true,
    };
    if reached {
        s.notifications.focus_for_direct();
        let target = PushRouteTarget {
            kind: PushAlertKind::DirectMessage,
            thread_id: Some(tap.thread_id.clone()),
            workspace_id: None,
            session_id: None,
            directory: None,
        };
        open_from_push(s, target, tx);
        return Step::Done;
    }
    if route.server_switched {
        return Step::Wait;
    }
    let Some(l) = s.screen.launcher() else {
        return Step::Gone;
    };
    let home = l.saved_server.is_some()
        && match &tap.server_id {
            Some(id) => saved_server::host_server_id(l) == Some(id.as_str()),
            None => {
                tap.is_home
                    || saved_server::host(l).is_some_and(|host| {
                        tap.server_url
                            .as_deref()
                            .is_some_and(|url| normalize_url(url) == normalize_url(&host.base))
                    })
            }
        };
    if home {
        if l.project.is_some() && !crate::workspace::server_browse_slot(s, tx) {
            return Step::Wait;
        }
        saved_server::use_home(s, tx);
        let left = s
            .screen
            .launcher()
            .is_some_and(|l| l.saved_server.is_none());
        return if left { Step::Switched } else { Step::Wait };
    }
    let allow_secrets = server_add::secret_entry_allowed(l);
    let mut profiles = settings::remote_servers_snapshot(s);
    let found = profiles
        .iter()
        .position(|p| tap.profile_id.as_ref() == Some(&p.id))
        .or_else(|| {
            let target = tap.server_url.as_deref().map(normalize_url)?;
            profiles
                .iter()
                .position(|p| normalize_url(&p.base_url) == target)
        });
    let Some(profile) = found.map(|index| profiles.swap_remove(index)) else {
        // A forgotten server, once the saved ones are known.
        return if settings::state_loaded(s) {
            Step::Gone
        } else {
            Step::Wait
        };
    };
    if saved_server::select(s, profile, allow_secrets, tx) {
        Step::Switched
    } else {
        Step::Wait
    }
}
