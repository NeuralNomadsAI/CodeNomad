use super::{
    ActiveWindow, AutomationBridge, HostIdentity, MAIN_WINDOW_ID, actions, attach_compositor,
    lock_recover, new_instance_token,
};
use rune::{AppSpec, WindowSpec};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Instant,
};

pub(super) static SECONDARY: SecondaryWindows = SecondaryWindows(Mutex::new(BTreeMap::new()));

pub(crate) const SETTINGS_WINDOW_ID: &str = "settings";

pub(crate) fn close_secondary(id: &str) {
    SECONDARY.close(id);
}

#[derive(Default)]
pub(super) struct SecondaryWindows(Mutex<BTreeMap<String, Arc<AutomationBridge>>>);

/// Give a dynamic window its own wake, compositor, refs and native lifetime.
pub(crate) fn secondary<S: 'static>(id: &str, spec: AppSpec<S>) -> WindowSpec<S> {
    let bridge = Arc::new(AutomationBridge::new(id.to_owned(), spec.title.clone()));
    let focus = bridge.clone();
    let mut registration = None;
    rune_theme_codenomad::shell::window(WindowSpec::new(id, spec))
        .map_app(|app| attach_compositor(app, &bridge))
        .on_window_focus(move |event| focus.set_focused(event.focused()))
        .on_ready(move |handle| {
            // Rune retains this callback until the host is dropped. A hidden window
            // can become ready again without replacing its runtime or document.
            registration.get_or_insert_with(|| {
                lock_recover(&bridge.window).native_handle = Some(handle.clone());
                SECONDARY.register(bridge.clone())
            });
        })
}

impl SecondaryWindows {
    pub(super) fn register(&self, bridge: Arc<AutomationBridge>) -> Registration<'_> {
        bridge.mark_ready(new_instance_token("win"), new_instance_token("doc"));
        lock_recover(&self.0).insert(bridge.window_id.clone(), bridge.clone());
        Registration {
            windows: self,
            bridge,
        }
    }

    pub(super) fn close(&self, id: &str) {
        let mut windows = lock_recover(&self.0);
        if let Some(window) = windows.get(id) {
            window.mark_closed();
            windows.remove(id);
        }
    }

    pub(super) fn handle(
        &self,
        main: &AutomationBridge,
        method: &str,
        params: &Value,
        identity: &HostIdentity,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Value, String> {
        match method {
            "developer.targets" => return Ok(self.inventory(main, identity)),
            // A relaunch restores the main window. Secondary windows are opened on demand.
            "developer.restartScope" | "developer.reconnect" => {
                return main.handle_protocol_request(method, params, identity, expires, cancelled);
            }
            _ => {}
        }
        match params.get("windowId") {
            None => main.handle_protocol_request(method, params, identity, expires, cancelled),
            Some(id) if id == MAIN_WINDOW_ID => {
                main.handle_protocol_request(method, params, identity, expires, cancelled)
            }
            Some(id) => {
                let window = id
                    .as_str()
                    .and_then(|id| lock_recover(&self.0).get(id).cloned());
                if let Some(window) = window {
                    window.handle_protocol_request(method, params, identity, expires, cancelled)
                } else if method == "developer.status" {
                    Ok(main.handle_status(identity, params))
                } else {
                    Ok(actions::target_error(
                        "The selected window is unavailable; choose a window in inspect({targets:true})",
                    ))
                }
            }
        }
    }

    fn inventory(&self, main: &AutomationBridge, identity: &HostIdentity) -> Value {
        let secondary: Vec<_> = lock_recover(&self.0).values().cloned().collect();
        let ready: Vec<_> = std::iter::once(main)
            .chain(secondary.iter().map(Arc::as_ref))
            .filter_map(|bridge| {
                bridge
                    .active_window()
                    .map(|active| (active, bridge.title.as_ref()))
            })
            .collect();
        let (status, windows) = (
            window_status(identity, ready.first().map(|(window, _)| window)),
            ready
                .into_iter()
                .map(|(window, title)| {
                    json!({
                        "target": format!("{}/{}/{}/{}", identity.native_identity, identity.run_id,
                            window.window_id, window.window_instance),
                        "windowId": window.window_id,
                        "windowInstance": window.window_instance,
                        "focused": window.focused,
                        "title": title,
                        "state": "open",
                    })
                })
                .collect::<Vec<_>>(),
        );
        json!({ "status": status, "windows": windows, "logs": main.diagnostics_logs() })
    }
}

pub(super) struct Registration<'a> {
    windows: &'a SecondaryWindows,
    bridge: Arc<AutomationBridge>,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        let mut windows = lock_recover(&self.windows.0);
        if windows
            .get(&self.bridge.window_id)
            .is_some_and(|bridge| Arc::ptr_eq(bridge, &self.bridge))
        {
            self.bridge.mark_closed();
            windows.remove(&self.bridge.window_id);
        }
    }
}

pub(super) fn window_status(identity: &HostIdentity, active: Option<&ActiveWindow>) -> Value {
    let mut status = json!({
        "state": if active.is_some() { "ready" } else { "starting" },
        "nativeIdentity": identity.native_identity,
        "runId": identity.run_id,
    });
    if let Some(window) = active {
        status["windowId"] = json!(window.window_id);
        status["windowInstance"] = json!(window.window_instance);
    }
    status
}

pub(super) fn handle_native_request(
    main: &AutomationBridge,
    method: &str,
    params: &Value,
    identity: &HostIdentity,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Value, String> {
    SECONDARY.handle(main, method, params, identity, expires, cancelled)
}
