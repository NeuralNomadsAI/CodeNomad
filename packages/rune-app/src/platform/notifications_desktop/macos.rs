use super::{Presented, RETAINED, WeakAction, activate};
use crate::platform::notification_permission::Permission;
use block2::{Block, RcBlock};
use objc2::{
    ClassType, DeclaredClass, mutability,
    rc::{Retained, autoreleasepool},
    runtime::{Bool, ProtocolObject},
};
use objc2_app_kit::NSApplication;
use objc2_foundation::{MainThreadMarker, NSBundle, NSError, NSObject, NSObjectProtocol, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationDefaultActionIdentifier, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSettings,
    UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use std::{cell::OnceCell, collections::VecDeque, ptr::NonNull, sync::Mutex, time::Duration};

static ROUTES: Mutex<VecDeque<(String, WeakAction)>> = Mutex::new(VecDeque::new());
static CONSENT: async_lock::Mutex<()> = async_lock::Mutex::new(());

objc2::declare_class!(
    struct RuneNotificationDelegate;

    // SAFETY: NSObject permits subclassing and the stateless delegate can be called concurrently.
    unsafe impl ClassType for RuneNotificationDelegate {
        type Super = NSObject;
        type Mutability = mutability::InteriorMutable;
        const NAME: &'static str = "CodeNomadRuneNotificationDelegate";
    }

    impl DeclaredClass for RuneNotificationDelegate {
        type Ivars = ();
    }

    unsafe impl NSObjectProtocol for RuneNotificationDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for RuneNotificationDelegate {
        #[method(userNotificationCenter:willPresentNotification:withCompletionHandler:)]
        fn present(
            &self,
            _: &UNUserNotificationCenter,
            _: &UNNotification,
            complete: &Block<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            complete.call((
                UNNotificationPresentationOptions::UNNotificationPresentationOptionBanner
                    | UNNotificationPresentationOptions::UNNotificationPresentationOptionList,
            ));
        }

        #[method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:)]
        fn respond(
            &self,
            _: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            complete: &Block<dyn Fn()>,
        ) {
            // SAFETY: use the live response and completion only within this delegate callback.
            unsafe {
                if &*response.actionIdentifier() == UNNotificationDefaultActionIdentifier
                    && let Some(route) =
                        take_route(&response.notification().request().identifier().to_string())
                {
                    activate(route, None);
                }
                complete.call(());
            }
        }
    }
);

std::thread_local! {
    // Notification Center holds its delegate weakly.
    static DELEGATE: OnceCell<Retained<RuneNotificationDelegate>> = const { OnceCell::new() };
}

fn take_route(id: &str) -> Option<WeakAction> {
    let mut routes = ROUTES.lock().ok()?;
    let index = routes.iter().position(|(key, _)| key == id)?;
    routes.remove(index).map(|(_, action)| action)
}

struct Notice {
    title: String,
    body: String,
    route: WeakAction,
}

pub(crate) struct Delivery(codenomad_client::Sender<Notice>);

impl Delivery {
    pub(crate) fn new() -> Option<Self> {
        MainThreadMarker::new()?;
        // UNUserNotificationCenter needs an application bundle identity.
        // SAFETY: read the live main bundle's identifier; no Notification Center call yet.
        unsafe { NSBundle::mainBundle().bundleIdentifier() }?;
        DELEGATE.with(|slot| {
            let delegate = slot.get_or_init(|| {
                let delegate = RuneNotificationDelegate::alloc().set_ivars(());
                // SAFETY: initialize the allocated NSObject subclass once.
                unsafe { objc2::msg_send_id![super(delegate), init] }
            });
            // SAFETY: the bundle identity exists, and the delegate is retained on the main thread.
            unsafe {
                center().setDelegate(Some(ProtocolObject::from_ref(&**delegate)));
            }
        });
        let (send, receive) = codenomad_client::bounded::<Notice>(RETAINED);
        crate::platform::spawn(async move {
            while let Ok(notice) = receive.recv().await {
                if notice.route.strong_count() > 0
                    && Self::permission(true).await == Permission::Granted
                {
                    send_notice(notice);
                }
            }
        });
        Some(Self(send))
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
        {
            let handler = RcBlock::new(move |allowed: Bool, error: *mut NSError| {
                let permission = if error.is_null() {
                    if allowed.as_bool() {
                        Permission::Granted
                    } else {
                        Permission::Denied
                    }
                } else {
                    Permission::Unsupported
                };
                let _ = send.try_send(permission);
            });
            // SAFETY: Notification Center copies the block, which only holds a thread-safe sender.
            autoreleasepool(|_| unsafe {
                center().requestAuthorizationWithOptions_completionHandler(
                    UNAuthorizationOptions::UNAuthorizationOptionAlert,
                    &handler,
                );
            });
        }
        receive.recv().await.unwrap_or_default()
    }

    pub(crate) fn show(
        &self,
        title: &str,
        body: &str,
        action: impl FnOnce(Option<String>) + Send + 'static,
    ) -> Option<Presented> {
        let presented = Presented::new(action);
        self.0
            .try_send(Notice {
                title: title.into(),
                body: body.into(),
                route: presented.route(),
            })
            .ok()?;
        Some(presented)
    }
}

fn center() -> Retained<UNUserNotificationCenter> {
    // SAFETY: callers are admitted only after the bundle identity check in Delivery::new.
    unsafe { UNUserNotificationCenter::currentNotificationCenter() }
}

async fn status() -> Permission {
    let (send, receive) = codenomad_client::bounded(1);
    {
        let handler = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
            // SAFETY: Notification Center supplies a nonnull settings object for this callback.
            let status = unsafe { settings.as_ref().authorizationStatus() };
            let _ = send.try_send(map_status(status));
        });
        // SAFETY: the copied callback only captures a thread-safe sender.
        autoreleasepool(|_| unsafe {
            center().getNotificationSettingsWithCompletionHandler(&handler)
        });
    }
    tokio::time::timeout(Duration::from_secs(3), receive.recv())
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
}

fn map_status(status: UNAuthorizationStatus) -> Permission {
    match status {
        UNAuthorizationStatus::NotDetermined => Permission::Ask,
        UNAuthorizationStatus::Authorized
        | UNAuthorizationStatus::Provisional
        | UNAuthorizationStatus::Ephemeral => Permission::Granted,
        _ => Permission::Denied,
    }
}

fn send_notice(notice: Notice) {
    if notice.route.strong_count() == 0 {
        return;
    }
    let Ok(id) = codenomad_client::http::random_uuid_v4() else {
        return;
    };
    if let Ok(mut routes) = ROUTES.lock() {
        routes.retain(|(_, action)| action.strong_count() > 0);
        if routes.len() == RETAINED {
            routes.pop_front();
        }
        routes.push_back((id.clone(), notice.route));
    }
    // SAFETY: configure fresh content; the center retains the request and copies the block.
    autoreleasepool(|_| unsafe {
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&notice.title));
        content.setBody(&NSString::from_str(&notice.body));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&id),
            &content,
            None,
        );
        let delivered = RcBlock::new(move |error: *mut NSError| {
            if !error.is_null() {
                take_route(&id);
            }
        });
        center().addNotificationRequest_withCompletionHandler(&request, Some(&delivered));
    });
}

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
        map_status(UNAuthorizationStatus::NotDetermined),
        Permission::Ask
    );
    assert_eq!(
        map_status(UNAuthorizationStatus::Denied),
        Permission::Denied
    );
    for status in [
        UNAuthorizationStatus::Authorized,
        UNAuthorizationStatus::Provisional,
        UNAuthorizationStatus::Ephemeral,
    ] {
        assert_eq!(map_status(status), Permission::Granted);
    }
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

    assert!(take_route("unknown").is_none());
    activate(take_route("b").unwrap(), None);
    assert!(take_route("b").is_none());
    activate(take_route("a").unwrap(), None);
    assert_eq!(received.try_iter().collect::<Vec<_>>(), ["second", "first"]);
}
