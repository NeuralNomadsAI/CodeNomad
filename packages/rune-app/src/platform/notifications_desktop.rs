use std::sync::{Arc, Mutex, Weak};

/// The `rune-notify` backend: macOS, Android and iOS.
#[cfg(any(target_os = "macos", mobile))]
mod macos;
#[cfg(mobile)]
pub(crate) use macos::prepare_mobile;
#[cfg(any(target_os = "macos", mobile))]
pub(crate) use macos::{Delivery, set_direct_wake, take_direct_taps};

#[cfg(all(unix, not(target_os = "macos"), not(mobile)))]
mod linux;
#[cfg(all(unix, not(target_os = "macos"), not(mobile)))]
pub(crate) use linux::{Delivery, desktop_id};

#[cfg(unix)]
const RETAINED: usize = 128;
type Action = Box<dyn FnOnce(Option<String>) + Send>;
type WeakAction = Weak<Mutex<Option<Action>>>;

pub(crate) struct Presented {
    action: Option<Arc<Mutex<Option<Action>>>>,
    #[cfg(all(unix, not(target_os = "macos"), not(mobile)))]
    close: Option<(u64, tokio::sync::mpsc::UnboundedSender<u64>)>,
}

impl Presented {
    fn new(action: impl FnOnce(Option<String>) + Send + 'static) -> Self {
        Self {
            action: Some(Arc::new(Mutex::new(Some(Box::new(action))))),
            #[cfg(all(unix, not(target_os = "macos"), not(mobile)))]
            close: None,
        }
    }

    #[cfg(all(unix, not(target_os = "macos"), not(mobile)))]
    fn close_on_drop(&mut self, key: u64, close: tokio::sync::mpsc::UnboundedSender<u64>) {
        self.close = Some((key, close));
    }

    fn route(&self) -> WeakAction {
        self.action.as_ref().map_or_else(Weak::new, Arc::downgrade)
    }
}

#[cfg(all(unix, not(target_os = "macos"), not(mobile)))]
impl Drop for Presented {
    fn drop(&mut self) {
        // Release the strong action before signaling close so an in-flight Notify sees the drop
        // even if it finishes before Close is dequeued.
        drop(self.action.take());
        if let Some((key, close)) = self.close.take() {
            let _ = close.send(key);
        }
    }
}

fn activate(route: WeakAction, token: Option<String>) {
    let action = route
        .upgrade()
        .and_then(|action| action.lock().ok()?.take());
    if let Some(action) = action {
        action(token);
    }
}

#[cfg(test)]
#[test]
fn clicks_are_one_shot_and_a_dropped_notice_revokes_its_action() {
    let (send, received) = std::sync::mpsc::channel();
    let first = Presented::new({
        let send = send.clone();
        move |token| send.send(("first", token)).unwrap()
    });
    let second = Presented::new({
        let send = send.clone();
        move |token| send.send(("second", token)).unwrap()
    });
    let revoked = Presented::new(move |token| send.send(("revoked", token)).unwrap());
    let stale = revoked.route();
    drop(revoked);
    activate(stale, None);
    activate(second.route(), Some("activation-token".into()));
    activate(second.route(), None);
    activate(first.route(), None);
    assert_eq!(
        received.try_iter().collect::<Vec<_>>(),
        [("second", Some("activation-token".into())), ("first", None),]
    );
}
