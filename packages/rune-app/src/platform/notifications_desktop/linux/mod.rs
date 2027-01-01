use super::{Presented, RETAINED, WeakAction, activate};
use crate::platform::notification_permission::Permission;
use futures_util::{
    StreamExt,
    future::{Either, select},
};
use std::{
    borrow::Cow,
    collections::{HashMap, VecDeque},
    num::NonZeroUsize,
    path::Path,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};
use zbus::{
    Connection, MatchRule, Message, MessageStream, Variant, connection::Builder, fdo, message::Type,
};

const DESKTOP_ID: &str = "codenomad";
const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) fn desktop_id() -> &'static str {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| {
        std::env::var_os("GIO_LAUNCHED_DESKTOP_FILE")
            .as_deref()
            .and_then(launcher_desktop_id)
            .unwrap_or(DESKTOP_ID)
            .to_owned()
    })
}

fn launcher_desktop_id(path: &std::ffi::OsStr) -> Option<&str> {
    // AppImage integration may prefix the desktop filename. Ignore unrelated inherited entries.
    let name = Path::new(path)
        .file_name()?
        .to_str()?
        .strip_suffix(".desktop")?;
    (name.len() <= 180
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        && (name == DESKTOP_ID
            || name.ends_with("-codenomad")
            || name.ends_with("_codenomad")
            || name == "codenomad-rune"
            || name.ends_with("-codenomad-rune")
            || name == "codenomad_rune"
            || name.ends_with("_codenomad_rune")))
    .then_some(name)
}

struct Notice {
    key: u64,
    app_name: &'static str,
    title: String,
    body: String,
    route: WeakAction,
}

pub(crate) struct Delivery {
    notices: mpsc::Sender<Notice>,
    closes: mpsc::UnboundedSender<u64>,
    next_key: AtomicU64,
}

impl Delivery {
    pub(crate) fn new() -> Option<Self> {
        let (notices, receive) = mpsc::channel(RETAINED);
        let (closes, close_receive) = mpsc::unbounded_channel();
        crate::platform::spawn(run(receive, close_receive));
        Some(Self {
            notices,
            closes,
            next_key: AtomicU64::new(1),
        })
    }

    pub(crate) fn observe_permission(wake: rune::Waker) -> watch::Receiver<Permission> {
        let (send, receive) = watch::channel(Permission::Checking);
        crate::platform::spawn(async move {
            let observation = std::pin::pin!(observe_permission(&send, &wake));
            let closed = std::pin::pin!(send.closed());
            if matches!(select(observation, closed).await, Either::Left(_)) {
                let _ = send.send(Permission::Unsupported);
                wake();
            }
        });
        receive
    }

    pub(crate) fn show(
        &self,
        title: &str,
        body: &str,
        action: impl FnOnce(Option<String>) + Send + 'static,
    ) -> Option<Presented> {
        let key = self.next_key.fetch_add(1, Ordering::Relaxed);
        let mut presented = Presented::new(action);
        self.notices
            .try_send(Notice {
                key,
                app_name: crate::strings::t("window.title.main"),
                title: title.into(),
                body: body.into(),
                route: presented.route(),
            })
            .ok()?;
        presented.close_on_drop(key, self.closes.clone());
        Some(presented)
    }
}

fn bus_permission(result: zbus::Result<Vec<String>>) -> Permission {
    match result {
        Ok(_) => Permission::Granted,
        Err(zbus::Error::FDO(error)) if matches!(*error, fdo::Error::AccessDenied(_)) => {
            Permission::Denied
        }
        Err(_) => Permission::Unsupported,
    }
}

async fn connect() -> zbus::Result<Connection> {
    tokio::time::timeout(TIMEOUT, Builder::session().method_timeout(TIMEOUT).build())
        .await
        .unwrap_or_else(|_| Err(zbus::Error::Failure("D-Bus connection timed out".into())))
}

async fn capabilities(connection: &Connection) -> zbus::Result<Vec<String>> {
    connection
        .call_method(
            Some(NOTIFICATIONS),
            PATH,
            Some(NOTIFICATIONS),
            "GetCapabilities",
            &(),
        )
        .await?
        .body()
        .deserialize()
}

async fn observe_permission(
    send: &watch::Sender<Permission>,
    wake: &rune::Waker,
) -> zbus::Result<()> {
    let connection = connect().await?;
    let daemon = fdo::DBusProxy::new(&connection).await?;
    let mut changes = daemon
        .receive_name_owner_changed_with_args(&[(0, NOTIFICATIONS)])
        .await?;
    let mut permission = bus_permission(capabilities(&connection).await);
    while send.send(permission).is_ok() {
        wake();
        let Some(change) = changes.next().await else {
            break;
        };
        // The initial capability query can itself activate the service. Only a new
        // owner requires re-reading capabilities; disappearance clears the state.
        permission = if change.args()?.new_owner().is_some() {
            bus_permission(capabilities(&connection).await)
        } else {
            Permission::Unsupported
        };
    }
    Ok(())
}

struct Route {
    key: u64,
    owner: String,
    id: u32,
    action: Option<WeakAction>,
    token: Option<String>,
}

fn take_route(routes: &mut VecDeque<Route>, key: u64) -> Option<Route> {
    let index = routes.iter().position(|route| route.key == key)?;
    routes.remove(index)
}

struct Bus {
    connection: Connection,
    signals: Option<MessageStream>,
    routes: VecDeque<Route>,
    capabilities: Option<(Instant, Vec<String>)>,
}

impl Bus {
    async fn connect() -> zbus::Result<Self> {
        let connection = connect().await?;
        // The sender is verified against the Notify reply (which names the current daemon).
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(NOTIFICATIONS)
            .path(PATH)
            .build()?;
        let signals = MessageStream::for_match_rule(rule, &connection, NonZeroUsize::new(RETAINED))
            .await
            .ok();
        Ok(Self {
            connection,
            signals,
            routes: VecDeque::new(),
            capabilities: None,
        })
    }

    async fn show(&mut self, notice: Notice) -> zbus::Result<()> {
        if self
            .capabilities
            .as_ref()
            .is_none_or(|(checked, _)| checked.elapsed() >= Duration::from_secs(30))
        {
            self.capabilities = Some((Instant::now(), capabilities(&self.connection).await?));
        }
        if notice.route.upgrade().is_none() {
            return Ok(());
        }
        let (_, supported) = self.capabilities.as_ref().unwrap();
        let clickable = self.signals.is_some() && supported.iter().any(|value| value == "actions");
        let actions: &[&str] = if clickable { &["default", ""] } else { &[] };
        let body = if supported.iter().any(|value| value == "body-markup") {
            Cow::Owned(
                notice
                    .body
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;"),
            )
        } else {
            Cow::Borrowed(notice.body.as_str())
        };
        let hints = HashMap::from([("desktop-entry", Variant::from(desktop_id()))]);
        let reply = self
            .connection
            .call_method(
                Some(NOTIFICATIONS),
                PATH,
                Some(NOTIFICATIONS),
                "Notify",
                &(
                    notice.app_name,
                    0u32,
                    DESKTOP_ID,
                    &notice.title,
                    body.as_ref(),
                    actions,
                    hints,
                    -1i32,
                ),
            )
            .await?;
        let id = reply.body().deserialize::<u32>()?;
        let owner = reply.header().sender().map(ToString::to_string);
        let Some(owner) = owner.filter(|_| id != 0) else {
            return Ok(());
        };
        if notice.route.upgrade().is_none() {
            self.close_id(&owner, id).await;
            return Ok(());
        }
        self.routes
            .retain(|route| route.owner != owner || route.id != id);
        if self.routes.len() == RETAINED {
            self.routes.pop_front();
        }
        self.routes.push_back(Route {
            key: notice.key,
            owner,
            id,
            action: clickable.then_some(notice.route),
            token: None,
        });
        Ok(())
    }

    async fn close(&mut self, key: u64) {
        let Some(route) = take_route(&mut self.routes, key) else {
            return;
        };
        self.close_id(&route.owner, route.id).await;
    }

    async fn close_id(&self, owner: &str, id: u32) {
        // Address the unique bus name that issued `id` so a restarted daemon's IDs are never closed.
        let _ = self
            .connection
            .call_method(
                Some(owner),
                PATH,
                Some(NOTIFICATIONS),
                "CloseNotification",
                &(id,),
            )
            .await;
    }
}

fn consume_signal(routes: &mut VecDeque<Route>, message: &Message) {
    let header = message.header();
    let (Some(owner), Some(member)) = (header.sender(), header.member()) else {
        return;
    };
    let body = message.body();
    let (id, token) = match member.as_str() {
        "ActivationToken" => {
            let Ok((id, token)) = body.deserialize::<(u32, String)>() else {
                return;
            };
            if token.is_empty() || token.len() > 4096 {
                return;
            }
            (id, Some(token))
        }
        "ActionInvoked" => {
            let Ok((id, "default")) = body.deserialize::<(u32, &str)>() else {
                return;
            };
            (id, None)
        }
        "NotificationClosed" => {
            let Ok((id, _)) = body.deserialize::<(u32, u32)>() else {
                return;
            };
            (id, None)
        }
        _ => return,
    };
    let Some(index) = routes
        .iter()
        .position(|route| route.id == id && route.owner == owner.as_str())
    else {
        return;
    };
    match member.as_str() {
        "ActivationToken" => {
            if routes[index].action.is_some() {
                routes[index].token = token;
            }
        }
        "NotificationClosed" => {
            routes.remove(index);
        }
        "ActionInvoked" => {
            if let Some(action) = routes[index].action.take() {
                let token = routes[index].token.take();
                activate(action, token);
            }
        }
        _ => {}
    }
}

async fn next_signal(bus: &mut Option<Bus>) -> Option<zbus::Result<Message>> {
    match bus.as_mut().and_then(|bus| bus.signals.as_mut()) {
        Some(stream) => stream.next().await,
        None => std::future::pending().await,
    }
}

async fn next_notice(notices: &mut Option<mpsc::Receiver<Notice>>) -> Option<Notice> {
    match notices.as_mut() {
        Some(receive) => receive.recv().await,
        None => std::future::pending().await,
    }
}

enum WorkerEvent {
    Signal(Option<zbus::Result<Message>>),
    Show(Option<Notice>),
    Close(Option<u64>),
}

async fn next_event(
    bus: &mut Option<Bus>,
    notices: &mut Option<mpsc::Receiver<Notice>>,
    closes: &mut mpsc::UnboundedReceiver<u64>,
) -> WorkerEvent {
    let signals = std::pin::pin!(next_signal(bus));
    let incoming = std::pin::pin!(next_notice(notices));
    let closing = std::pin::pin!(closes.recv());
    let commands = std::pin::pin!(select(closing, incoming));
    match select(signals, commands).await {
        Either::Left((signal, _)) => WorkerEvent::Signal(signal),
        Either::Right((Either::Left((key, _)), _)) => WorkerEvent::Close(key),
        Either::Right((Either::Right((notice, _)), _)) => WorkerEvent::Show(notice),
    }
}

async fn run(notices: mpsc::Receiver<Notice>, mut closes: mpsc::UnboundedReceiver<u64>) {
    let mut notices = Some(notices);
    let mut bus = None;
    // Keep signals and closes on the same worker as Notify so clicks and closes follow its ID.
    loop {
        match next_event(&mut bus, &mut notices, &mut closes).await {
            WorkerEvent::Close(Some(key)) => {
                if let Some(active) = &mut bus {
                    active.close(key).await;
                }
            }
            WorkerEvent::Close(None) => break,
            WorkerEvent::Show(Some(notice)) => {
                if bus.is_none() {
                    bus = Bus::connect().await.ok();
                }
                if let Some(active) = &mut bus
                    && active.show(notice).await.is_err()
                {
                    active.capabilities = None;
                }
            }
            WorkerEvent::Show(None) => notices = None,
            WorkerEvent::Signal(signal) => match signal {
                Some(Ok(signal)) => {
                    if let Some(active) = &mut bus {
                        consume_signal(&mut active.routes, &signal);
                    }
                }
                _ => bus = None,
            },
        }
    }
}

#[cfg(test)]
#[test]
fn daemon_capabilities_enable_settings_even_without_optional_actions() {
    assert_eq!(bus_permission(Ok(vec![])), Permission::Granted);
    assert_eq!(
        bus_permission(Err(zbus::Error::Failure("unavailable".into()))),
        Permission::Unsupported
    );
    assert_eq!(
        bus_permission(Err(fdo::Error::AccessDenied("blocked".into()).into())),
        Permission::Denied
    );
}

#[cfg(test)]
#[test]
fn desktop_entries_follow_the_launchers_known_appimage_identity() {
    use std::ffi::OsStr;
    assert_eq!(
        launcher_desktop_id(OsStr::new("codenomad.desktop")),
        Some("codenomad")
    );
    assert_eq!(
        launcher_desktop_id(OsStr::new("appimagekit-hash-codenomad.desktop")),
        Some("appimagekit-hash-codenomad")
    );
    assert_eq!(
        launcher_desktop_id(OsStr::new("appimagekit-hash-codenomad-rune.desktop")),
        Some("appimagekit-hash-codenomad-rune")
    );
    assert_eq!(launcher_desktop_id(OsStr::new("other.desktop")), None);
    assert_eq!(
        launcher_desktop_id(OsStr::new("codenomad_rune.desktop")),
        Some("codenomad_rune")
    );
}

#[cfg(test)]
#[test]
fn only_the_matching_daemons_default_action_can_activate_the_retained_notice() {
    let (clicked, got) = std::sync::mpsc::channel();
    let notice = Presented::new(move |token| clicked.send(token).unwrap());
    let mut routes = VecDeque::from([Route {
        key: 1,
        owner: ":1.1".into(),
        id: 7,
        action: Some(notice.route()),
        token: None,
    }]);
    for (member, sender, id, action) in [
        ("ActionInvoked", ":1.2", 7u32, "default"),
        ("ActionInvoked", ":1.1", 6, "default"),
        ("ActionInvoked", ":1.1", 7, "other"),
        ("ActivationToken", ":1.1", 7, "token"),
        ("ActionInvoked", ":1.1", 7, "default"),
        ("ActionInvoked", ":1.1", 7, "default"),
    ] {
        let signal = Message::signal(PATH, NOTIFICATIONS, member)
            .sender(sender)
            .build(&(id, action))
            .unwrap();
        consume_signal(&mut routes, &signal);
    }
    assert_eq!(got.try_iter().collect::<Vec<_>>(), [Some("token".into())]);
    assert_eq!(routes.len(), 1);
    let closed = Message::signal(PATH, NOTIFICATIONS, "NotificationClosed")
        .sender(":1.1")
        .build(&(7u32, 2u32))
        .unwrap();
    consume_signal(&mut routes, &closed);
    assert!(routes.is_empty());
}

#[cfg(test)]
#[test]
fn dropping_a_presented_notice_releases_its_route_before_signaling_close() {
    let (close_tx, mut close_rx) = mpsc::unbounded_channel();
    let mut notice = Presented::new(|_| {});
    notice.close_on_drop(42, close_tx);
    let weak = notice.route();
    assert!(weak.upgrade().is_some());
    assert!(close_rx.try_recv().is_err());
    drop(notice);
    assert!(weak.upgrade().is_none());
    assert_eq!(close_rx.try_recv(), Ok(42));

    let mut routes = VecDeque::from([
        Route {
            key: 42,
            owner: ":1.1".into(),
            id: 7,
            action: None,
            token: None,
        },
        Route {
            key: 43,
            owner: ":1.1".into(),
            id: 8,
            action: None,
            token: None,
        },
    ]);
    for (member, arg) in [("ActivationToken", "tok"), ("ActionInvoked", "default")] {
        let signal = Message::signal(PATH, NOTIFICATIONS, member)
            .sender(":1.1")
            .build(&(7u32, arg))
            .unwrap();
        consume_signal(&mut routes, &signal);
    }
    assert!(routes[0].token.is_none());
    assert_eq!(routes.len(), 2);
    let removed = take_route(&mut routes, 42).map(|route| (route.owner, route.id));
    assert_eq!(
        removed.as_ref().map(|(owner, id)| (owner.as_str(), *id)),
        Some((":1.1", 7))
    );
    assert_eq!(routes.len(), 1);
    assert_eq!(routes[0].key, 43);
}
