use std::sync::{Arc, Mutex, Weak};

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::{Delivery, set_badge};

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
mod linux;
#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
pub(crate) use linux::{Delivery, desktop_id};

#[cfg(any(
    target_os = "macos",
    all(unix, not(target_os = "macos"), not(target_os = "android"))
))]
const RETAINED: usize = 128;
type Action = Box<dyn FnOnce(Option<String>) + Send>;
type WeakAction = Weak<Mutex<Option<Action>>>;

pub(crate) struct Presented(Arc<Mutex<Option<Action>>>);

impl Presented {
    fn new(action: impl FnOnce(Option<String>) + Send + 'static) -> Self {
        Self(Arc::new(Mutex::new(Some(Box::new(action)))))
    }

    fn route(&self) -> WeakAction {
        Arc::downgrade(&self.0)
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
