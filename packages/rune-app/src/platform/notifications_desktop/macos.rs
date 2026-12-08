use super::{Presented, RETAINED, WeakAction, activate};
use crate::platform::notification_permission::Permission;
use objc2_app_kit::NSApplication;
use objc2_foundation::{MainThreadMarker, NSString};
use std::{collections::VecDeque, sync::Mutex, time::Duration};

static ROUTES: Mutex<VecDeque<(String, WeakAction)>> = Mutex::new(VecDeque::new());
static CONSENT: async_lock::Mutex<()> = async_lock::Mutex::new(());

fn take_route(id: &str) -> Option<WeakAction> {
    let mut routes = ROUTES.lock().ok()?;
    let index = routes.iter().position(|(key, _)| key == id)?;
    routes.remove(index).map(|(_, action)| action)
}

fn handle_click(click: rune_notify::Click) {
    if click.action().is_none()
        && let Some(route) = take_route(&click.id)
    {
        activate(route, None);
    }
}

pub(crate) struct Delivery;

impl Delivery {
    pub(crate) fn new() -> Option<Self> {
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
        let notice = rune_notify::Notification::new(id.as_str(), title).body(body);
        if !rune_notify::post(&notice) {
            take_route(&id);
            return None;
        }
        Some(presented)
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

// Kept locally because `rune::WindowHandle::set_taskbar` formats counts >= 100 as "100"
// instead of "99+" on the macOS Dock icon.
#[allow(unsafe_code)]
pub(crate) fn set_badge(label: Option<&str>) {
    if let Some(main) = MainThreadMarker::new() {
        let label = label.map(NSString::from_str);
        // SAFETY: AppKit's Dock tile is accessed on the main thread; nil clears the label.
        unsafe {
            NSApplication::sharedApplication(main)
                .dockTile()
                .setBadgeLabel(label.as_deref());
        }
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
