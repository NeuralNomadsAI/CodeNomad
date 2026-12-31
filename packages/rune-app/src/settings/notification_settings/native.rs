use super::Permission;

#[derive(Default)]
pub(in crate::settings) struct NativePermission {
    pub(in crate::settings) value: Permission,
    #[cfg(target_os = "windows")]
    windows: Option<WindowsProbe>,
    #[cfg(any(target_os = "macos", mobile))]
    query: Option<Query>,
    #[cfg(all(unix, not(target_os = "macos"), not(mobile)))]
    observer: Option<tokio::sync::watch::Receiver<Permission>>,
}

#[cfg(target_os = "windows")]
struct WindowsProbe {
    query: Box<dyn Fn() -> Permission>,
    dirty: bool,
}

#[cfg(target_os = "windows")]
impl WindowsProbe {
    fn from_delivery(delivery: crate::platform::notifications::Delivery) -> Self {
        Self::new(move || match delivery.enabled() {
            Ok(true) => Permission::Granted,
            Ok(false) => Permission::Denied,
            Err(_) => Permission::Unsupported,
        })
    }

    fn new(query: impl Fn() -> Permission + 'static) -> Self {
        Self {
            query: Box::new(query),
            dirty: false,
        }
    }
}

impl NativePermission {
    #[cfg(not(mobile))]
    pub(in crate::settings) fn new(_state: &crate::State) -> Self {
        #[cfg(target_os = "windows")]
        if let Some(delivery) = _state.notifications.native.clone() {
            let probe = WindowsProbe::from_delivery(delivery);
            let value = (probe.query)();
            return Self {
                value,
                windows: Some(probe),
            };
        }
        #[cfg(any(target_os = "macos", all(unix, not(target_os = "macos"), not(mobile))))]
        if _state.notifications.native.is_some() {
            return Self {
                value: Permission::Checking,
                #[cfg(target_os = "macos")]
                query: Some(Query::default()),
                #[cfg(all(unix, not(target_os = "macos"), not(mobile)))]
                observer: None,
            };
        }
        Self::default()
    }

    /// Follows the delivery the shell attaches once the window exists.
    #[cfg(mobile)]
    pub(in crate::settings) fn sync_available(&mut self, available: bool) {
        if available != self.query.is_some() {
            *self = Self {
                value: if available {
                    Permission::Checking
                } else {
                    Permission::Unsupported
                },
                query: available.then(Query::default),
            };
        }
    }

    pub(in crate::settings) fn poll(
        &mut self,
        _visible: bool,
        _wake: Option<&rune::Waker>,
    ) -> bool {
        #[cfg(target_os = "windows")]
        if let Some(probe) = &mut self.windows {
            if !_visible {
                probe.dirty = true;
                return false;
            }
            if probe.dirty {
                probe.dirty = false;
                let value = (probe.query)();
                return std::mem::replace(&mut self.value, value) != value;
            }
        }
        #[cfg(any(target_os = "macos", mobile))]
        if let Some(query) = &mut self.query {
            if !_visible {
                query.checked = false;
                return false;
            }
            let value = query.result();
            if !query.checked
                && query.pending.is_none()
                && let Some(wake) = _wake
            {
                query.start(false, wake);
            }
            return value.is_some_and(|value| std::mem::replace(&mut self.value, value) != value);
        }
        #[cfg(all(unix, not(target_os = "macos"), not(mobile)))]
        if self.value != Permission::Unsupported || self.observer.is_some() {
            if !_visible {
                self.observer = None;
                self.value = Permission::Checking;
            } else if let Some(wake) = _wake {
                let observer = self.observer.get_or_insert_with(|| {
                    crate::platform::notifications_desktop::Delivery::observe_permission(
                        wake.clone(),
                    )
                });
                let value = *observer.borrow_and_update();
                return std::mem::replace(&mut self.value, value) != value;
            }
        }
        false
    }

    pub(in crate::settings) fn request(&mut self, _wake: Option<&rune::Waker>) {
        #[cfg(any(target_os = "macos", mobile))]
        if self.value == Permission::Ask
            && let (Some(query), Some(wake)) = (&mut self.query, _wake)
        {
            self.value = Permission::Checking;
            query.start(true, wake);
        }
    }

    pub(in crate::settings) fn invalidate(&mut self) {
        #[cfg(target_os = "windows")]
        if let Some(probe) = &mut self.windows {
            probe.dirty = true;
        }
        #[cfg(any(target_os = "macos", mobile))]
        if let Some(query) = &mut self.query {
            query.checked = false;
        }
        #[cfg(all(unix, not(target_os = "macos"), not(mobile)))]
        if self.observer.take().is_some() {
            self.value = Permission::Checking;
        }
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    #[test]
    fn windows_permission_refreshes_on_focus_invalidation_and_section_reentry() {
        let current = Rc::new(Cell::new(Permission::Denied));
        let calls = Rc::new(Cell::new(0usize));
        let probe = WindowsProbe::new({
            let current = current.clone();
            let calls = calls.clone();
            move || {
                calls.set(calls.get() + 1);
                current.get()
            }
        });
        let value = (probe.query)();
        let mut permission = NativePermission {
            value,
            windows: Some(probe),
        };
        assert_eq!(permission.value, Permission::Denied);
        assert_eq!(calls.get(), 1);

        // Steady visible polls do not re-query until invalidated.
        assert!(!permission.poll(true, None));
        assert_eq!(calls.get(), 1);

        // Returning focus to Preferences invalidates and picks up the Windows setting change.
        current.set(Permission::Granted);
        permission.invalidate();
        assert!(permission.poll(true, None));
        assert_eq!(permission.value, Permission::Granted);
        assert_eq!(calls.get(), 2);

        // Leaving the Notifications section and returning re-queries once.
        assert!(!permission.poll(false, None));
        assert_eq!(calls.get(), 2);
        current.set(Permission::Denied);
        assert!(permission.poll(true, None));
        assert_eq!(permission.value, Permission::Denied);
        assert_eq!(calls.get(), 3);
    }
}

#[cfg(any(target_os = "macos", mobile))]
#[derive(Default)]
struct Query {
    pending: Option<codenomad_client::Receiver<Permission>>,
    checked: bool,
}

#[cfg(any(target_os = "macos", mobile))]
impl Query {
    fn start(&mut self, request: bool, wake: &rune::Waker) {
        let (send, receive) = codenomad_client::bounded(1);
        let wake = wake.clone();
        self.pending = Some(receive);
        self.checked = true;
        crate::platform::spawn(async move {
            let permission =
                crate::platform::notifications_desktop::Delivery::permission(request).await;
            if send.try_send(permission).is_ok() {
                wake();
            }
        });
    }

    fn result(&mut self) -> Option<Permission> {
        let result = match self.pending.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(codenomad_client::TryRecvError::Empty) => return None,
            Err(codenomad_client::TryRecvError::Closed) => Permission::Unsupported,
        };
        self.pending = None;
        Some(result)
    }
}
