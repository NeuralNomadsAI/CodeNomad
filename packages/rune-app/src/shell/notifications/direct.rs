//! Direct alerts: one per thread, replaced in place and removed once read.
use super::Host;
use crate::platform::notification_permission::DirectTap;

/// A shown Direct alert, for `Host::dismiss_direct`.
pub(crate) struct DirectPresented(Kind);

enum Kind {
    /// The system knows it by this identifier. Dropping keeps it, so an unread alert
    /// outlives the app.
    #[cfg(any(target_os = "macos", mobile))]
    Tagged(String),
    /// Dropping revokes its click; Windows, Linux and Web also close it.
    #[cfg(not(any(target_os = "macos", mobile)))]
    Shown(super::Presented),
    #[cfg(test)]
    Recorded(String),
}

#[cfg(not(any(target_os = "macos", mobile)))]
type Tap = (DirectTap, Option<String>);

/// The clicks of backends which call back rather than carry their target.
#[cfg(not(any(target_os = "macos", mobile)))]
struct Taps {
    send: codenomad_client::Sender<Tap>,
    receive: codenomad_client::Receiver<Tap>,
}

#[cfg(not(any(target_os = "macos", mobile)))]
impl Default for Taps {
    fn default() -> Self {
        let (send, receive) = codenomad_client::bounded(super::RETAINED);
        Self { send, receive }
    }
}

#[cfg(test)]
type Recorded = (String, String, String, DirectTap);

#[derive(Default)]
pub(super) struct State {
    #[cfg(not(any(target_os = "macos", mobile)))]
    taps: Taps,
    #[cfg(test)]
    recorded: Option<Vec<Recorded>>,
    #[cfg(test)]
    removed: Vec<String>,
    #[cfg(test)]
    tapped: Vec<DirectTap>,
}

impl Host {
    pub(crate) fn set_direct_wake(&self, wake: &rune::Waker) {
        #[cfg(any(target_os = "macos", mobile))]
        if self.native.is_some() {
            crate::platform::notifications_desktop::set_direct_wake(wake.clone());
        }
        #[cfg(not(any(target_os = "macos", mobile)))]
        let _ = wake;
    }

    pub(crate) fn present_direct(
        &mut self,
        id: &str,
        title: &str,
        body: &str,
        tap: DirectTap,
        wake: rune::Waker,
    ) -> Option<DirectPresented> {
        #[cfg(test)]
        if let Some(recorded) = self.direct.recorded.as_mut() {
            recorded.push((id.into(), title.into(), body.into(), tap));
            return Some(DirectPresented(Kind::Recorded(id.into())));
        }
        #[cfg(any(target_os = "macos", mobile))]
        {
            let _ = wake;
            self.native
                .as_ref()?
                .show_direct(id, title, body, &tap)
                .then(|| DirectPresented(Kind::Tagged(id.into())))
        }
        #[cfg(not(any(target_os = "macos", mobile)))]
        {
            let _ = id;
            let number = self.next_id;
            self.next_id += 1;
            let taps = self.direct.taps.send.clone();
            let click = move |token| {
                if taps.try_send((tap, token)).is_ok() {
                    wake();
                }
            };
            self.show_system(number, title, body, click)
                .map(|shown| DirectPresented(Kind::Shown(shown)))
        }
    }

    pub(crate) fn dismiss_direct(&mut self, presented: DirectPresented) {
        match presented.0 {
            #[cfg(any(target_os = "macos", mobile))]
            Kind::Tagged(id) => {
                if let Some(native) = &self.native {
                    native.remove(&id);
                }
            }
            #[cfg(not(any(target_os = "macos", mobile)))]
            Kind::Shown(shown) => drop(shown),
            #[cfg(test)]
            Kind::Recorded(id) => self.direct.removed.push(id),
        }
    }

    pub(crate) fn take_direct_taps(&mut self) -> Vec<DirectTap> {
        #[allow(unused_mut)]
        let mut taps: Vec<DirectTap> = Vec::new();
        #[cfg(any(target_os = "macos", mobile))]
        if self.native.is_some() {
            taps = crate::platform::notifications_desktop::take_direct_taps();
        }
        #[cfg(not(any(target_os = "macos", mobile)))]
        while let Ok((tap, token)) = self.direct.taps.receive.try_recv() {
            // Wayland's activation token expires: raise the window before any server switch.
            if token.is_some() {
                self.focus(token);
            }
            taps.push(tap);
        }
        #[cfg(test)]
        taps.append(&mut self.direct.tapped);
        taps
    }

    pub(crate) fn focus_for_direct(&self) {
        self.focus(None);
    }

    #[cfg(test)]
    pub(crate) fn record_direct(&mut self) {
        self.direct.recorded = Some(Vec::new());
    }

    #[cfg(test)]
    pub(crate) fn recorded_direct(&self) -> &[Recorded] {
        self.direct.recorded.as_deref().unwrap()
    }

    #[cfg(test)]
    pub(crate) fn removed_direct(&self) -> &[String] {
        &self.direct.removed
    }

    #[cfg(test)]
    pub(crate) fn tap_direct(&mut self, tap: DirectTap) {
        self.direct.tapped.push(tap);
    }
}
