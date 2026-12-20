//! Session Web Preview and integrated SideCar host using Tauri's native child-webview technique.
#[cfg(target_os = "android")]
mod android;
#[cfg(any(
    test,
    target_arch = "wasm32",
    target_os = "android",
    target_os = "windows",
    target_os = "macos",
    target_os = "linux"
))]
mod bridge;
#[cfg(any(
    test,
    target_arch = "wasm32",
    target_os = "windows",
    target_os = "macos",
    target_os = "linux"
))]
pub(crate) mod comment;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) mod detached;
mod host_common;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) mod native;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) mod native_browser_bridge;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) mod native_browser_hold;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod native_browser_keys;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod native_browser_page;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod native_browser_snapshot;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod native_browser_upload;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod native_browser_views;
mod navigation;
pub(crate) mod owners;
pub(crate) mod persistence;
mod poll;
mod session;
mod sidecar;
pub(crate) mod state;
#[cfg(all(
    not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "android"
    )),
    not(target_arch = "wasm32")
))]
mod stub;
mod sync;
#[cfg(test)]
mod tests;
pub(crate) mod view;
// Viewport presets are desktop-only; Preset::default remains shared with preview state.
#[allow(dead_code)]
pub(crate) mod viewport_picker;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(target_os = "android")]
use android::PlatformHost;
use host_common::{PreviewHost, ViewKind, WebViewEvent};
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use native::PlatformHost;
#[cfg(all(
    not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "android"
    )),
    not(target_arch = "wasm32")
))]
use stub::PlatformHost;
#[cfg(target_arch = "wasm32")]
use web::PlatformHost;

use crate::{State, backend::Backend};
#[cfg(all(
    test,
    any(target_os = "windows", target_os = "macos", target_os = "linux")
))]
use crate::{platform, strings};
#[cfg(all(
    test,
    any(target_os = "windows", target_os = "macos", target_os = "linux")
))]
use codenomad_client::bounded;
use codenomad_client::{
    Receiver,
    previews::{PreviewError, PreviewSession},
};
#[cfg(test)]
use codenomad_client::{previews::DEFAULT_PREVIEW_URL, sidecars::SideCar};
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) use detached::TabHoldState;
pub(crate) use navigation::{go_back, go_forward, open_external, reload, submit_address};
use owners::{BrowserPreviewOwners, PreviewOwner};
#[cfg(any(test, target_os = "windows", target_os = "macos", target_os = "linux"))]
use poll::apply_session_events;
#[cfg(test)]
use poll::apply_sidecar_events;
pub(crate) use poll::poll;
#[cfg(all(
    test,
    any(target_os = "windows", target_os = "macos", target_os = "linux")
))]
use poll::{needs_native_wake, should_wake_native};
use rune::{Tx, WindowHandle};
use session::navigate_session;
pub(crate) use session::{
    close_active, close_all, focus_active_owner, on_catalogue_session_deleted, on_session_deleted,
    on_tab_closed, open_session_preview, toggle_active_session, transfer_active_ownership,
};
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use session::{open_docked_preview, release_session_owner, start_proxy_preview_on};
pub(crate) use sidecar::{
    close_sidecar_for_owner, close_sidecar_preview, on_sidecar_removed, on_sidecar_updated,
    open_sidecar, open_sidecar_with_backend, refresh_remote_sidecar, saved_remote_sidecar,
};
#[cfg(all(
    test,
    any(target_os = "windows", target_os = "macos", target_os = "linux")
))]
use sidecar::{poll_remote_registration, poll_sidecar_content};
pub(crate) use state::{SessionPreview, SideCarPreview, apply_remote_sidecar_change};
use std::collections::{HashMap, HashSet};
#[cfg(all(test, not(target_arch = "wasm32")))]
use sync::clip_to_stack;
pub(crate) use sync::{measure_session_stack, measure_viewport, sync};

const MAIN_WINDOW_ID: &str = "main";

struct ProxyFlight {
    request_id: u64,
    backend: Backend,
    rx: Receiver<Result<PreviewSession, PreviewError>>,
}

#[derive(Clone, Copy)]
pub(crate) struct WorkspaceHooks {
    #[cfg(any(
        test,
        target_arch = "wasm32",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    ))]
    pub(crate) draft_changed: fn(&mut State, &mut Tx),
    pub(crate) select_tab: fn(&mut State, &str, &mut Tx),
    pub(crate) close_tab: fn(&mut State, &str, &mut Tx),
}

pub(crate) struct Host {
    pub(super) hooks: WorkspaceHooks,
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub(crate) native_browser_hold: native_browser_hold::SessionHolds,
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    native_browser_bridge: Option<native_browser_bridge::Bridge>,
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    parked: native_browser_views::ParkedViews,
    /// The session preview shown in its own window, if any.
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub(crate) detached: Option<detached::Detached>,
    /// The floating preview's window, created once and hidden while unused.
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    detached_window: Option<WindowHandle>,
    /// Rune reports changes only. A second guest can inherit the same window layout.
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    detached_bounds: Option<[f32; 4]>,
    pub(crate) owners: BrowserPreviewOwners,
    pub(crate) window: Option<WindowHandle>,
    pub(crate) sessions: HashMap<String, SessionPreview>,
    pub(super) saved_histories: HashMap<String, (codenomad_client::previews::BrowserHistory, u64)>,
    history_revision: u64,
    history_touched: HashMap<String, u64>,
    /// Tabs currently displaying the web preview surface for their session: `(tab_key, session_id)`.
    pub(crate) shown: HashSet<(String, String)>,
    pub(crate) active_sidecar: Option<SideCarPreview>,
    /// The content capability requested for a saved server's SideCar, by its platform key.
    sidecar_flight: Option<(
        String,
        Backend,
        Receiver<Result<PreviewSession, PreviewError>>,
    )>,
    pub(crate) viewport_bounds: Option<[f32; 4]>,
    session_stack_bounds: Option<[f32; 4]>,
    viewport_picker_scope: Option<std::rc::Rc<()>>,
    #[cfg(any(
        test,
        target_arch = "wasm32",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    ))]
    comment: comment::State,
    proxy_seq: u64,
    proxy_flights: HashMap<String, ProxyFlight>,
    draining_proxy_flights: Vec<(Backend, Receiver<Result<PreviewSession, PreviewError>>)>,
    platform: PlatformHost,
    #[cfg(test)]
    pub(crate) last_visible_for_test: bool,
}

impl Host {
    pub(crate) fn new(hooks: WorkspaceHooks) -> Self {
        Self {
            hooks,
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            native_browser_hold: Default::default(),
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            native_browser_bridge: None,
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            parked: Default::default(),
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            detached: None,
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            detached_window: None,
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            detached_bounds: None,
            owners: Default::default(),
            window: None,
            sessions: HashMap::new(),
            saved_histories: HashMap::new(),
            history_revision: 0,
            history_touched: HashMap::new(),
            shown: HashSet::new(),
            active_sidecar: None,
            sidecar_flight: None,
            viewport_bounds: None,
            session_stack_bounds: None,
            viewport_picker_scope: None,
            #[cfg(any(
                test,
                target_arch = "wasm32",
                target_os = "windows",
                target_os = "macos",
                target_os = "linux"
            ))]
            comment: Default::default(),
            proxy_seq: 0,
            proxy_flights: HashMap::new(),
            draining_proxy_flights: Vec::new(),
            platform: Default::default(),
            #[cfg(test)]
            last_visible_for_test: false,
        }
    }

    pub(crate) fn is_native_active(&self) -> bool {
        self.platform.is_native_active()
    }

    pub(crate) fn history_revision(&self) -> u64 {
        self.history_revision
    }

    pub(crate) fn hydrate_decoded_history(
        &mut self,
        entries: Vec<(String, codenomad_client::previews::BrowserHistory, u64)>,
    ) {
        for (session_id, history, updated_at) in entries {
            if !self.sessions.contains_key(&session_id)
                && !self.saved_histories.contains_key(&session_id)
            {
                self.saved_histories
                    .insert(session_id, (history, updated_at));
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn hydrate_history(&mut self, bytes: &[u8]) {
        self.hydrate_decoded_history(persistence::decode(bytes));
    }

    pub(crate) fn discard_saved_histories(&mut self) {
        self.saved_histories.clear();
    }

    pub(crate) fn mark_history_dirty_if_nonempty(&mut self) {
        if !self.sessions.is_empty() || !self.saved_histories.is_empty() {
            self.history_revision = self.history_revision.saturating_add(1);
        }
    }

    pub(super) fn note_history_changed(&mut self, session_id: &str) {
        self.saved_histories.remove(session_id);
        self.history_revision = self.history_revision.saturating_add(1);
        self.history_touched.insert(
            session_id.to_owned(),
            crate::platform::storage::unix_millis(),
        );
    }

    pub(super) fn note_history_removed(&mut self, session_id: &str) {
        self.saved_histories.remove(session_id);
        self.history_touched.remove(session_id);
        self.history_revision = self.history_revision.saturating_add(1);
    }

    pub(crate) fn unavailable_key(&self) -> Option<&'static str> {
        self.platform.unavailable_key()
    }

    fn is_target(&self, kind: ViewKind, id: &str) -> bool {
        self.platform
            .active_key()
            .is_some_and(|(active_kind, active_id)| *active_kind == kind && active_id == id)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn attach_window(s: &mut State, window: WindowHandle) {
    s.preview.window = Some(window);
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if s.preview.native_browser_bridge.is_none() {
        s.preview.native_browser_bridge =
            Some(native_browser_bridge::Bridge::attach(s.wake.clone()));
    }
    sync(s);
}

pub(crate) fn active_tab_key(s: &State) -> String {
    s.workspace
        .as_ref()
        .map(|ui| ui.active_key().to_owned())
        .unwrap_or_else(|| "direct".to_owned())
}

pub(crate) fn active_session_id(s: &State) -> Option<String> {
    s.workspace
        .as_ref()
        .and_then(|ui| ui.active_session())
        .map(str::to_owned)
        .or_else(|| {
            (!s.screen.is_launcher() && s.workspace.is_none()).then(|| "direct-session".to_owned())
        })
}

pub(crate) fn active_backend(s: &State) -> Option<Backend> {
    s.screen
        .launcher()
        .and_then(|l| l.connection.clone())
        .or_else(|| crate::settings::bound_backend(s))
}

/// A saved server is reached through the local host's relay, so its loopback address still
/// names another machine.
fn needs_backend_proxy(backend: &Backend) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = backend;
        true
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        backend.client.relayed()
            || backend.client.pinned_transport()
            || !codenomad_client::http::is_loopback_http_url(&backend.base)
    }
}

pub(crate) fn has_sidecar_preview(s: &State) -> bool {
    s.preview.active_sidecar.is_some()
}

pub(crate) fn is_active_sidecar(s: &State) -> bool {
    s.preview.active_sidecar.is_some()
        && s.workspace
            .as_ref()
            .is_none_or(|ui| ui.allows_active_sidecar())
}

impl Host {
    pub(crate) fn sidecar_owner(&self) -> Option<&str> {
        self.active_sidecar
            .as_ref()
            .map(|sc| sc.backend.client_id.as_str())
    }
}

#[cfg(test)]
pub(crate) fn active_sidecar_backend_and_url(s: &State) -> Option<(&str, &str)> {
    s.preview
        .active_sidecar
        .as_ref()
        .map(|sc| (sc.backend.base.as_str(), sc.current_url.as_str()))
}

pub(crate) fn is_showing_for_active_session(s: &State) -> bool {
    let Some(session_id) = active_session_id(s) else {
        return false;
    };
    let tab_key = active_tab_key(s);
    s.preview.shown.contains(&(tab_key, session_id))
}

fn owns_session_preview(s: &State, session_id: &str, tab_key: &str) -> bool {
    s.preview
        .owners
        .get(session_id)
        .is_some_and(|owner| owner.window == MAIN_WINDOW_ID && owner.instance_id == tab_key)
}

pub(crate) fn is_open_for_session(s: &State, session_id: &str, tab_key: &str) -> bool {
    if !owns_session_preview(s, session_id, tab_key) {
        return false;
    }
    if s.preview
        .shown
        .iter()
        .any(|(tab, sid)| tab == tab_key && sid == session_id)
    {
        return true;
    }
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if detached::is_detached_from(s, session_id, tab_key) {
        return true;
    }
    false
}

pub(crate) fn has_active_preview(s: &State) -> bool {
    is_active_sidecar(s) || is_showing_for_active_session(s)
}

pub(crate) fn show_chat(s: &mut State, tx: &mut Tx) {
    if let Some(session_id) = active_session_id(s) {
        let tab = active_tab_key(s);
        if s.preview.shown.remove(&(tab, session_id)) {
            s.preview.viewport_picker_scope = None;
            #[cfg(any(
                test,
                target_arch = "wasm32",
                target_os = "windows",
                target_os = "macos",
                target_os = "linux"
            ))]
            {
                s.preview.comment = Default::default();
            }
            s.preview.viewport_bounds = None;
            sync(s);
            tx.instant();
        }
    }
}

pub(crate) fn is_composing(s: &State) -> bool {
    #[cfg(any(
        target_arch = "wasm32",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    ))]
    if comment::is_open(s) {
        return comment::is_composing(s);
    }
    if let Some(sidecar) = &s.preview.active_sidecar {
        return sidecar.path_edit.is_composing();
    }
    if let Some(session_id) = active_session_id(s)
        && is_showing_for_active_session(s)
        && let Some(preview) = s.preview.sessions.get(&session_id)
    {
        return preview.address.is_composing();
    }
    false
}

pub(crate) fn conflict_for_active(s: &State) -> Option<PreviewOwner> {
    let session_id = active_session_id(s)?;
    let tab_key = active_tab_key(s);
    let owner = s.preview.owners.get(&session_id)?;
    if owner.window != MAIN_WINDOW_ID || owner.instance_id != tab_key {
        Some(owner.clone())
    } else {
        None
    }
}

/// True whenever any modal, menu, palette, drawer, popover, toast or system overlay could cover the preview.
pub(crate) fn is_occluded(s: &State) -> bool {
    s.shell_occludes_preview()
        || crate::composer::menu::more_open(s)
        || s.shell.has_floating()
        || s.shell.has_menu_open()
        || s.notifications.has_visible_bubbles()
        || crate::settings::transcript_filters::is_open(s)
        || s.popup_fallback.is_some()
        || window_minimized(s)
}

pub(crate) fn comment_dialog_open(s: &State) -> bool {
    #[cfg(any(
        target_arch = "wasm32",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    ))]
    return comment::is_open(s);
    #[cfg(not(any(
        target_arch = "wasm32",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    )))]
    {
        let _ = s;
        false
    }
}

#[cfg(test)]
pub(crate) fn fixture_open_viewport_picker(s: &mut State) {
    s.preview.viewport_picker_scope = Some(s.input_scope.clone());
}

pub(crate) fn viewport_picker_open(s: &State) -> bool {
    s.preview
        .viewport_picker_scope
        .as_ref()
        .is_some_and(|scope| s.current_scope(scope))
}

fn window_minimized(s: &State) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(window) = &s.preview.window
        && let Some(placement) = window.placement()
    {
        return placement.minimized;
    }
    let _ = s;
    false
}
