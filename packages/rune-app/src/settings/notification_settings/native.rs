use super::Permission;

#[derive(Default)]
pub(in crate::settings) struct NativePermission {
    pub(in crate::settings) value: Permission,
    #[cfg(target_os = "macos")]
    query: Option<Query>,
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    observer: Option<tokio::sync::watch::Receiver<Permission>>,
}

impl NativePermission {
    pub(in crate::settings) fn new(_state: &crate::State) -> Self {
        #[cfg(target_os = "windows")]
        if let Some(delivery) = &_state.notifications.native {
            return Self {
                value: match delivery.enabled() {
                    Ok(true) => Permission::Granted,
                    Ok(false) => Permission::Denied,
                    Err(_) => Permission::Unsupported,
                },
            };
        }
        #[cfg(any(
            target_os = "macos",
            all(unix, not(target_os = "macos"), not(target_os = "android"))
        ))]
        if _state.notifications.native.is_some() {
            return Self {
                value: Permission::Checking,
                #[cfg(target_os = "macos")]
                query: Some(Query::default()),
                #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
                observer: None,
            };
        }
        Self::default()
    }

    pub(in crate::settings) fn poll(
        &mut self,
        _visible: bool,
        _wake: Option<&rune::Waker>,
    ) -> bool {
        #[cfg(target_os = "macos")]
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
        #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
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
        #[cfg(target_os = "macos")]
        if self.value == Permission::Ask
            && let (Some(query), Some(wake)) = (&mut self.query, _wake)
        {
            self.value = Permission::Checking;
            query.start(true, wake);
        }
    }

    pub(in crate::settings) fn invalidate(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(query) = &mut self.query {
            query.checked = false;
        }
        #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
        if self.observer.take().is_some() {
            self.value = Permission::Checking;
        }
    }
}

#[cfg(target_os = "macos")]
#[derive(Default)]
struct Query {
    pending: Option<codenomad_client::Receiver<Permission>>,
    checked: bool,
}

#[cfg(target_os = "macos")]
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
