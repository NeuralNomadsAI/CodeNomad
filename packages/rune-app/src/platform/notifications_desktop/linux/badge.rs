use super::{TIMEOUT, connect, desktop_id};
use enumflags2::BitFlags;
use futures_util::{StreamExt, future::Either};
use std::collections::HashMap;
use tokio::sync::watch;
use zbus::{
    Connection, MatchRule, Message, MessageStream,
    fdo::DBusProxy,
    message::Type,
    names::{BusName, WellKnownName},
    zvariant::Value,
};

const INTERFACE: &str = "ai.neuralnomads.codenomad.rune.Badge";
const PEER_PATH: &str = "/ai/neuralnomads/codenomad/rune/Badge";
const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const UNITY: &str = "com.canonical.Unity";
const MAX_PEERS: usize = 128;
const MAX_COUNT: u32 = 100;

pub(super) async fn run(mut counts: watch::Receiver<u32>) {
    while counts.changed().await.is_ok() {
        if let Ok(connection) = connect().await {
            let _ = share(&connection, &mut counts).await;
            let _ = tokio::time::timeout(TIMEOUT, connection.close()).await;
        }
    }
}

async fn share(connection: &Connection, counts: &mut watch::Receiver<u32>) -> zbus::Result<()> {
    let service = format!("{INTERFACE}.d{}", desktop_id());
    let service = WellKnownName::try_from(service.as_str())?;
    let daemon = DBusProxy::new(connection).await?;
    let owners = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(DBUS)?
        .interface(DBUS)?
        .path(DBUS_PATH)?
        .member("NameOwnerChanged")?
        .build();
    let reports = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(INTERFACE)?
        .path(PEER_PATH)?
        .member("Count")?
        .build();
    let owners = MessageStream::for_match_rule(owners, connection, Some(MAX_PEERS)).await?;
    let reports = MessageStream::for_match_rule(reports, connection, Some(MAX_PEERS)).await?;
    let mut signals = futures_util::stream::select(owners, reports);
    // Queue behind the publisher without replacing it. The bus promotes the next owner on
    // close or crash, and the other windows then send their live counts to that successor.
    daemon
        .request_name(service.clone(), BitFlags::empty())
        .await?;
    let owner = BusName::from(service.clone());
    let me = connection
        .unique_name()
        .map(|name| name.as_str())
        .unwrap_or_default();
    let mut active = daemon.get_name_owner(owner.clone()).await?.to_string();
    let mut peers = Peers::default();
    let mut published = None;
    let mut local = *counts.borrow_and_update();
    let mut local_changed = true;
    loop {
        if active == me {
            let total = peers.total(local);
            if published != Some(total) {
                publish(connection, total).await?;
                published = Some(total);
            }
        } else if local_changed {
            connection
                .emit_signal(
                    Some(service.as_str()),
                    PEER_PATH,
                    INTERFACE,
                    "Count",
                    &local,
                )
                .await?;
        }
        local_changed = false;
        let event = {
            let messages = std::pin::pin!(signals.next());
            let changed = std::pin::pin!(counts.changed());
            match futures_util::future::select(messages, changed).await {
                Either::Left((message, _)) => Either::Left(message),
                Either::Right((result, _)) => Either::Right(result),
            }
        };
        match event {
            Either::Right(Ok(())) => {
                local = *counts.borrow_and_update();
                local_changed = true;
            }
            Either::Right(Err(_)) | Either::Left(None) => return Ok(()),
            Either::Left(Some(Err(error))) => return Err(error),
            Either::Left(Some(Ok(message))) => match event_from(&message, service.as_str()) {
                Some(Event::Publisher) => {
                    if let Ok(next) = daemon.get_name_owner(owner.clone()).await
                        && next.as_str() != active
                    {
                        active = next.to_string();
                        peers = Peers::default();
                        published = None;
                        local_changed = true;
                    }
                }
                Some(Event::Count(peer, count)) if peer != me => {
                    // A directed report can arrive before the separate election stream wakes.
                    if active != me && daemon.get_name_owner(owner.clone()).await?.as_str() == me {
                        active = me.to_owned();
                        peers = Peers::default();
                        published = None;
                    }
                    if active == me
                        && daemon
                            .name_has_owner(BusName::try_from(peer.as_str())?)
                            .await?
                    {
                        peers.set(peer, count);
                    }
                }
                Some(Event::Gone(peer)) => {
                    peers.0.remove(peer.as_str());
                }
                Some(Event::DockStarted) => published = None,
                _ => {}
            },
        }
    }
}

async fn publish(connection: &Connection, count: u32) -> zbus::Result<()> {
    let properties = HashMap::from([
        ("count", Value::from(i64::from(count))),
        ("count-visible", Value::from(count > 0)),
    ]);
    connection
        .emit_signal(
            None::<&str>,
            "/com/canonical/Unity/LauncherEntry",
            "com.canonical.Unity.LauncherEntry",
            "Update",
            &(
                format!("application://{}.desktop", desktop_id()),
                properties,
            ),
        )
        .await
}

enum Event {
    Publisher,
    DockStarted,
    Count(String, u32),
    Gone(String),
}

fn event_from(message: &Message, service: &str) -> Option<Event> {
    let header = message.header();
    let body = message.body();
    match (header.interface()?.as_str(), header.member()?.as_str()) {
        (DBUS, "NameOwnerChanged") => {
            let (name, old, new) = body.deserialize::<(String, String, String)>().ok()?;
            if name == service {
                Some(Event::Publisher)
            } else if name == UNITY && !new.is_empty() {
                Some(Event::DockStarted)
            } else if name.starts_with(':') && name == old && new.is_empty() {
                Some(Event::Gone(name))
            } else {
                None
            }
        }
        (INTERFACE, "Count") if header.destination()?.as_str() == service => Some(Event::Count(
            header.sender()?.to_string(),
            body.deserialize::<u32>().ok()?,
        )),
        _ => None,
    }
}

#[derive(Default)]
struct Peers(HashMap<String, u32>);

impl Peers {
    fn set(&mut self, peer: String, count: u32) {
        if count == 0 {
            self.0.remove(&peer);
        } else if self.0.len() < MAX_PEERS || self.0.contains_key(&peer) {
            self.0.insert(peer, count.min(MAX_COUNT));
        }
    }

    fn total(&self, local: u32) -> u32 {
        (local + self.0.values().sum::<u32>()).min(MAX_COUNT)
    }
}

#[cfg(test)]
#[test]
fn reading_or_closing_one_window_preserves_the_other_windows_unread_count() {
    let mut peers = Peers::default();
    peers.set(":1.2".into(), 5);
    peers.set(":1.3".into(), 1);
    assert_eq!(peers.total(3), 9);
    peers.set(":1.3".into(), 0);
    assert_eq!(peers.total(3), 8);
    peers.0.remove(":1.2");
    assert_eq!(peers.total(3), 3);
    assert_eq!(peers.total(0), 0);
    peers.set(":1.4".into(), u32::MAX);
    assert_eq!(peers.total(3), 100);
}

#[cfg(test)]
#[test]
fn acquiring_the_unity_name_asks_the_publisher_to_repeat_the_current_badge() {
    let change = |old: &str, new: &str| {
        Message::signal(DBUS_PATH, DBUS, "NameOwnerChanged")
            .unwrap()
            .build(&(UNITY, old, new))
            .unwrap()
    };
    assert!(matches!(
        event_from(&change("", ":1.2"), "test.publisher"),
        Some(Event::DockStarted)
    ));
    assert!(event_from(&change(":1.2", ""), "test.publisher").is_none());
}
