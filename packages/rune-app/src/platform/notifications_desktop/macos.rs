use super::{Presented, RETAINED, WeakAction, activate};
use crate::platform::notification_permission::{DirectTap, Permission};
#[cfg(target_os = "macos")]
use objc2::MainThreadMarker;
use std::{collections::VecDeque, sync::Mutex, time::Duration};

static ROUTES: Mutex<VecDeque<(String, WeakAction)>> = Mutex::new(VecDeque::new());
static CONSENT: async_lock::Mutex<()> = async_lock::Mutex::new(());
/// Direct taps carry their target, so one which launched the app still finds its thread.
static DIRECT_TAPS: Mutex<VecDeque<DirectTap>> = Mutex::new(VecDeque::new());
static DIRECT_WAKE: Mutex<Option<rune::Waker>> = Mutex::new(None);

pub(crate) fn set_direct_wake(wake: rune::Waker) {
    if let Ok(mut slot) = DIRECT_WAKE.lock() {
        *slot = Some(wake);
    }
}

pub(crate) fn take_direct_taps() -> Vec<DirectTap> {
    DIRECT_TAPS
        .lock()
        .map(|mut taps| taps.drain(..).collect())
        .unwrap_or_default()
}

/// Installs the delegate and channel names before the launch tap is delivered.
#[cfg(mobile)]
pub(crate) fn prepare_mobile() {
    if rune_theme_codenomad::shell::is_headless() || cfg!(any(test, feature = "test-support")) {
        return;
    }
    let _ = rune_notify::register(&rune_notify::Identity::new(
        "ai.neuralnomads.codenomad",
        "CodeNomad",
    ));
    rune_notify::prepare();
}

fn direct_tap(click: &rune_notify::Click) -> Option<DirectTap> {
    let get = |key| {
        click
            .get(key)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    if click.get("kind") != Some("direct") {
        return None;
    }
    Some(DirectTap {
        thread_id: get("thread_id")?,
        server_id: get("server_id"),
        server_url: get("server_url"),
        profile_id: get("profile_id"),
        is_home: click.get("is_home") == Some("1"),
    })
}

fn take_route(id: &str) -> Option<WeakAction> {
    let mut routes = ROUTES.lock().ok()?;
    let index = routes.iter().position(|(key, _)| key == id)?;
    routes.remove(index).map(|(_, action)| action)
}

fn handle_click(click: rune_notify::Click) {
    if click.action().is_some() {
        return;
    }
    if let Some(tap) = direct_tap(&click) {
        if let Ok(mut taps) = DIRECT_TAPS.lock() {
            if taps.len() == RETAINED {
                taps.pop_front();
            }
            taps.push_back(tap);
        }
        let wake = DIRECT_WAKE.lock().ok().and_then(|wake| wake.clone());
        if let Some(wake) = wake {
            wake();
        }
    } else if let Some(route) = take_route(&click.id) {
        activate(route, None);
    }
}

pub(crate) struct Delivery;

impl Delivery {
    pub(crate) fn new() -> Option<Self> {
        #[cfg(target_os = "macos")]
        MainThreadMarker::new()?;
        if !rune_notify::available() {
            return None;
        }
        rune_notify::on_click(handle_click);
        Some(Self)
    }

    pub(crate) async fn permission(request: bool) -> Permission {
        if !request {
            return status().await;
        }
        let _consent = CONSENT.lock().await;
        let permission = status().await;
        if permission != Permission::Ask {
            return permission;
        }
        let (send, receive) = codenomad_client::bounded(1);
        rune_notify::request_permission(move |permission| {
            let _ = send.try_send(map_permission(permission));
        });
        receive.recv().await.unwrap_or_default()
    }

    pub(crate) fn show(
        &self,
        title: &str,
        body: &str,
        action: impl FnOnce(Option<String>) + Send + 'static,
    ) -> Option<Presented> {
        let presented = Presented::new(action);
        let id = codenomad_client::http::random_uuid_v4().ok()?;
        if let Ok(mut routes) = ROUTES.lock() {
            routes.retain(|(_, action)| action.strong_count() > 0);
            if routes.len() == RETAINED {
                routes.pop_front();
            }
            routes.push_back((id.clone(), presented.route()));
        }
        let notice = rune_notify::Notification::new(id.as_str(), title)
            .body(body)
            .sound(cfg!(mobile));
        if !rune_notify::post(&notice) {
            take_route(&id);
            return None;
        }
        Some(presented)
    }

    /// A Direct alert: a later one with the same `id` replaces it, also after a restart.
    pub(crate) fn show_direct(&self, id: &str, title: &str, body: &str, tap: &DirectTap) -> bool {
        let mut notice = rune_notify::Notification::new(id, title)
            .body(body)
            .sound(cfg!(mobile))
            .info("kind", "direct")
            .info("thread_id", &tap.thread_id)
            .info("is_home", if tap.is_home { "1" } else { "0" });
        for (key, value) in [
            ("server_id", &tap.server_id),
            ("server_url", &tap.server_url),
            ("profile_id", &tap.profile_id),
        ] {
            if let Some(value) = value.as_deref().filter(|value| !value.is_empty()) {
                notice = notice.info(key, value);
            }
        }
        rune_notify::post(&notice)
    }

    pub(crate) fn remove(&self, id: &str) {
        rune_notify::remove(&[id]);
    }
}

async fn status() -> Permission {
    let (send, receive) = codenomad_client::bounded(1);
    rune_notify::permission(move |permission| {
        let _ = send.try_send(map_permission(permission));
    });
    tokio::time::timeout(Duration::from_secs(3), receive.recv())
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
}

fn map_permission(permission: rune_notify::Permission) -> Permission {
    match permission {
        rune_notify::Permission::NotDetermined => Permission::Ask,
        rune_notify::Permission::Allowed | rune_notify::Permission::Provisional => {
            Permission::Granted
        }
        rune_notify::Permission::Denied => Permission::Denied,
        _ => Permission::Unsupported,
    }
}

#[cfg(test)]
#[test]
fn authorization_controls_the_system_settings_state() {
    assert_eq!(
        map_permission(rune_notify::Permission::NotDetermined),
        Permission::Ask
    );
    assert_eq!(
        map_permission(rune_notify::Permission::Denied),
        Permission::Denied
    );
    for status in [
        rune_notify::Permission::Allowed,
        rune_notify::Permission::Provisional,
    ] {
        assert_eq!(map_permission(status), Permission::Granted);
    }
    assert_eq!(
        map_permission(rune_notify::Permission::Unavailable),
        Permission::Unsupported
    );
}

#[cfg(test)]
#[test]
fn a_direct_click_carries_its_target_without_any_live_route() {
    let click = |info: &[(&str, &str)]| rune_notify::Click {
        id: "direct-cold".into(),
        info: info
            .iter()
            .map(|(key, value)| ((*key).into(), (*value).into()))
            .collect(),
    };
    let (send, received) = std::sync::mpsc::channel();
    set_direct_wake(std::sync::Arc::new(move || {
        let _ = send.send("wake");
    }));
    let route = Presented::new(|_| panic!("a Direct click runs no session route"));
    ROUTES
        .lock()
        .unwrap()
        .push_back(("direct-cold".into(), route.route()));

    handle_click(click(&[
        ("kind", "direct"),
        ("thread_id", "dth_a"),
        ("rune.action", "button"),
    ]));
    assert!(take_direct_taps().is_empty());

    handle_click(click(&[
        ("kind", "direct"),
        ("thread_id", "dth_a"),
        ("server_id", "srv_a"),
        ("server_url", ""),
        ("is_home", "1"),
    ]));
    assert_eq!(
        take_direct_taps(),
        [DirectTap {
            thread_id: "dth_a".into(),
            server_id: Some("srv_a".into()),
            server_url: None,
            profile_id: None,
            is_home: true,
        }]
    );
    assert_eq!(received.try_iter().count(), 1);
    assert!(take_route("direct-cold").is_some());
}

#[cfg(test)]
#[test]
fn a_notification_center_response_takes_only_its_exact_identifier() {
    let (send, received) = std::sync::mpsc::channel();
    let first = Presented::new({
        let send = send.clone();
        move |_| send.send("first").unwrap()
    });
    let second = Presented::new(move |_| send.send("second").unwrap());
    ROUTES
        .lock()
        .unwrap()
        .extend([("a".into(), first.route()), ("b".into(), second.route())]);

    handle_click(rune_notify::Click {
        id: "unknown".into(),
        info: Vec::new(),
    });
    handle_click(rune_notify::Click {
        id: "b".into(),
        info: vec![("rune.action".into(), "button".into())],
    });
    handle_click(rune_notify::Click {
        id: "b".into(),
        info: Vec::new(),
    });
    handle_click(rune_notify::Click {
        id: "b".into(),
        info: Vec::new(),
    });
    handle_click(rune_notify::Click {
        id: "a".into(),
        info: Vec::new(),
    });
    assert_eq!(received.try_iter().collect::<Vec<_>>(), ["second", "first"]);
}
