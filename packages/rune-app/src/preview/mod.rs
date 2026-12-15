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
pub(crate) mod owners;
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
#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android"
))]
use codenomad_desktop_webview::{ViewKind, WebViewEvent};
use host_common::event_init_error_key;
#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android"
)))]
use host_common::{ViewKind, WebViewEvent};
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

use crate::{State, backend::Backend, platform, strings, workspace};
use codenomad_client::{
    Receiver, bounded,
    previews::{self, DEFAULT_PREVIEW_URL, PreviewError, PreviewSession},
    sidecars::SideCar,
};
use owners::{BrowserPreviewOwners, PreviewOwner};
use rune::{Tx, WindowHandle, edit::TextEdit};
pub(crate) use state::{SessionPreview, SideCarPreview};
use std::collections::{HashMap, HashSet};

const MAIN_WINDOW_ID: &str = "main";

struct ProxyFlight {
    request_id: u64,
    backend: Backend,
    rx: Receiver<Result<PreviewSession, PreviewError>>,
}

#[derive(Default)]
pub(crate) struct Host {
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
    pub(crate) fn is_native_active(&self) -> bool {
        self.platform.is_native_active()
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
    workspace::active_session(s).map(str::to_owned).or_else(|| {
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
    s.preview.active_sidecar.is_some() && crate::workspace::allows_active_sidecar(s)
}

pub(crate) fn sidecar_preview_owner(s: &State) -> Option<&str> {
    s.preview
        .active_sidecar
        .as_ref()
        .map(|sc| sc.backend.client_id.as_str())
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
        .contains(&(tab_key.to_owned(), session_id.to_owned()))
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
    crate::shell::occludes_preview(s)
        || crate::composer::menu::more_open(s)
        || (!is_active_sidecar(s)
            && is_showing_for_active_session(s)
            && crate::timeline::search::is_open(s))
        || s.shell.has_floating()
        || s.shell.header_menu_open
        || crate::shell::notifications::has_visible_bubbles(s)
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

pub(crate) fn toggle_active_session(s: &mut State, tx: &mut Tx) {
    if s.preview.active_sidecar.is_some() {
        close_active(s, tx);
        return;
    }
    let Some(session_id) = active_session_id(s) else {
        return;
    };
    let tab_key = active_tab_key(s);
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if detached::is_detached_from(s, &session_id, &tab_key) {
        detached::redock(s, tx);
        return;
    }
    if s.preview
        .shown
        .contains(&(tab_key.clone(), session_id.clone()))
    {
        close_active(s, tx);
        return;
    }
    open_session_preview(s, &session_id, &tab_key, None, None, tx);
}

pub(crate) fn open_session_preview(
    s: &mut State,
    session_id: &str,
    tab_key: &str,
    url: Option<&str>,
    transfer_revision: Option<u64>,
    tx: &mut Tx,
) {
    // The owning tab's floating preview keeps its session: navigate it there instead of opening
    // a second view. Another tab goes through the revision-checked transfer below.
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if detached::is_detached_from(s, session_id, tab_key) {
        match url.map(previews::normalize_url) {
            Some(Ok(url)) => detached::navigate(s, &url, tx),
            Some(Err(key)) => {
                let message = strings::with_locale(crate::settings::app_locale(s), || {
                    strings::t(key).to_owned()
                });
                if let Some(entry) = s.preview.sessions.get_mut(session_id) {
                    entry.error = Some(message);
                }
            }
            None => {}
        }
        return;
    }
    if let Some(closed) = s.preview.active_sidecar.take() {
        release_sidecar(Some(closed));
        s.preview.viewport_bounds = None;
        close_sidecar_platform(s);
    }
    let backend = active_backend(s);
    open_docked_preview(s, session_id, tab_key, url, transfer_revision, backend, tx);
}

fn open_docked_preview(
    s: &mut State,
    session_id: &str,
    tab_key: &str,
    url: Option<&str>,
    transfer_revision: Option<u64>,
    backend: Option<Backend>,
    tx: &mut Tx,
) {
    let (owner, _previous) =
        s.preview
            .owners
            .request(session_id, MAIN_WINDOW_ID, tab_key, transfer_revision);
    s.preview
        .owners
        .used(session_id.to_owned(), MAIN_WINDOW_ID, tab_key.to_owned());
    s.preview
        .shown
        .insert((tab_key.to_owned(), session_id.to_owned()));

    if owner.window == MAIN_WINDOW_ID && owner.instance_id == tab_key {
        // A transfer to this tab retires the previous owner's floating window.
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if detached::is_detached(s, session_id) {
            detached::take(s);
        }
        let target = url.map(previews::normalize_url).transpose().map_err(|key| {
            strings::with_locale(crate::settings::app_locale(s), || {
                strings::t(key).to_owned()
            })
        });
        let entry = s
            .preview
            .sessions
            .entry(session_id.to_owned())
            .or_insert_with(|| {
                let initial = match &target {
                    Ok(Some(url)) => url.as_str(),
                    _ => DEFAULT_PREVIEW_URL,
                };
                SessionPreview::new(
                    initial.to_owned(),
                    backend.as_ref().is_some_and(needs_backend_proxy),
                )
            });
        match target {
            Ok(url) => navigate_session(s, session_id, url.as_deref(), backend),
            Err(error) => entry.error = Some(error),
        }
    }
    sync(s);
    tx.instant();
}

/// A missing URL reveals the existing document. History steps have already moved the journal.
fn navigate_session(s: &mut State, session_id: &str, url: Option<&str>, backend: Option<Backend>) {
    let Some(entry) = s.preview.sessions.get_mut(session_id) else {
        return;
    };
    entry.error = None;
    let remote = backend.as_ref().filter(|b| needs_backend_proxy(b));
    let target = url.unwrap_or(&entry.target_url);
    let resolved = remote.and_then(|b| entry.proxy_url_for(b, target));
    if url.is_none()
        && entry.restricted == remote.is_some()
        && (!entry.restricted || resolved.is_some())
    {
        return;
    }
    if let Some(url) = url {
        entry.address = TextEdit::new(url);
        entry.target_url = url.to_owned();
        entry.visit(url.to_owned());
    }
    entry.restricted = remote.is_some();
    if let Some(resolved) = resolved {
        entry.resolved_url = resolved;
        #[cfg(target_arch = "wasm32")]
        entry.history.await_frame();
    } else {
        if let Some((token, issuer)) = take_entry_proxy_token(entry) {
            cleanup_proxy_token(issuer, token);
        }
        if entry.restricted {
            let target = entry.target_url.clone();
            start_proxy_preview_on(s, session_id, &target, backend);
            return;
        }
        entry.resolved_url.clone_from(&entry.target_url);
    }
    entry.loading = false;
    let resolved = entry.resolved_url.clone();
    cancel_session_proxy_flight(s, session_id);
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    let host = if detached::is_detached(s, session_id) {
        s.preview.detached.as_mut().map(|d| &mut d.platform)
    } else {
        native_browser_views::platform_mut(s, session_id)
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let host = s
        .preview
        .is_target(ViewKind::WebPreview, session_id)
        .then_some(&mut s.preview.platform);
    if let Some(host) = host
        && let Err(key) = host.navigate(&resolved)
    {
        let error = strings::with_locale(crate::settings::app_locale(s), || {
            strings::t(key).to_owned()
        });
        if let Some(entry) = s.preview.sessions.get_mut(session_id) {
            entry.error = Some(error);
        }
    }
}

pub(crate) fn transfer_active_ownership(s: &mut State, revision: u64, tx: &mut Tx) {
    let Some(session_id) = active_session_id(s) else {
        return;
    };
    let tab_key = active_tab_key(s);
    open_session_preview(s, &session_id, &tab_key, None, Some(revision), tx);
}

pub(crate) fn focus_active_owner(s: &mut State, tx: &mut Tx) {
    let (Some(session_id), Some(owner)) = (active_session_id(s), conflict_for_active(s)) else {
        return;
    };
    // The owner shows the preview in its floating window.
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if detached::focus(s, &session_id) {
        return;
    }
    if owner.window == MAIN_WINDOW_ID {
        workspace::select(s, &owner.instance_id, tx);
        if active_tab_key(s) == owner.instance_id {
            if active_session_id(s).as_ref() == Some(&session_id) {
                open_session_preview(s, &session_id, &owner.instance_id, None, None, tx);
            } else {
                s.preview
                    .shown
                    .insert((owner.instance_id, session_id.clone()));
                crate::launcher::choose(s, session_id, tx);
                sync(s);
            }
        }
    }
}

pub(crate) fn open_sidecar(s: &mut State, sidecar: SideCar, tx: &mut Tx) -> bool {
    let Some(backend) = active_backend(s) else {
        return false;
    };
    open_sidecar_with_backend(s, sidecar, backend, tx);
    true
}

pub(crate) fn open_sidecar_with_backend(
    s: &mut State,
    sidecar: SideCar,
    backend: Backend,
    tx: &mut Tx,
) {
    crate::timeline::search::close(s);
    let preview = SideCarPreview::new(sidecar, backend);
    // Only the initial mount gets a layout report at unchanged dimensions.
    s.preview.viewport_bounds = None;
    show_sidecar(s, preview, tx);
    poll_remote_registration(s, tx);
}

fn show_sidecar(s: &mut State, preview: SideCarPreview, tx: &mut Tx) {
    install_sidecar(s, preview);
    tx.instant();
}

fn install_sidecar(s: &mut State, preview: SideCarPreview) {
    let url = preview.current_url.clone();
    let key = preview.platform_key();
    if let Some((_, backend, stale)) = s.preview.sidecar_flight.take() {
        s.preview.draining_proxy_flights.push((backend, stale));
    }
    release_sidecar(s.preview.active_sidecar.replace(preview));
    request_sidecar_content(s);
    if s.preview.platform.active_key() == Some(&(ViewKind::SideCar, key)) {
        if url.is_empty() {
            // Same SideCar, new capability: ensure must not reuse the revoked page.
            s.preview.platform.close();
        } else if let Err(key) = s.preview.platform.navigate(&url)
            && let Some(active) = &mut s.preview.active_sidecar
        {
            active.error = Some(strings::t(key).to_owned());
        }
    }
    sync(s);
}

fn same_sidecar_target(a: &SideCar, b: &SideCar) -> bool {
    a.port == b.port
        && a.insecure == b.insecure
        && a.prefix_mode == b.prefix_mode
        && a.status == b.status
}

fn replace_changed_endpoint(s: &mut State, saved: &SideCar) -> bool {
    if let Some(active) = &s.preview.active_sidecar
        && !same_sidecar_target(&active.sidecar, saved)
    {
        // Retire the old capability and any late creation before revalidating the new target.
        let next = SideCarPreview::new(saved.clone(), active.backend.clone());
        install_sidecar(s, next);
        return true;
    }
    false
}

pub(crate) fn saved_remote_sidecar(s: &mut State, saved: &SideCar, tx: &mut Tx) {
    if replace_changed_endpoint(s, saved) {
        tx.instant();
    }
    refresh_remote_sidecar(s, tx);
}

pub(crate) fn refresh_remote_sidecar(s: &mut State, tx: &mut Tx) {
    if let Some(active) = &mut s.preview.active_sidecar
        && let Some(remote) = &mut active.remote
    {
        remote.registrations = Default::default();
        if remote.release.is_none() && s.preview.sidecar_flight.is_none() {
            remote.verified = false;
        }
        poll_remote_registration(s, tx);
    }
}

// A tab remembers the registration's ID and connection. Only a fresh list can authorize
// its initial endpoint; later reads replace the capability when that endpoint changes.
fn poll_remote_registration(s: &mut State, tx: &mut Tx) -> bool {
    let Some(active) = &mut s.preview.active_sidecar else {
        return false;
    };
    let Some(remote) = &mut active.remote else {
        return false;
    };
    let Some(result) = remote.registrations.poll(&active.backend, &s.wake, tx) else {
        return false;
    };
    let catalog = result.ok();
    let complete = catalog.as_ref().is_some_and(|c| c.complete);
    let Some(item) = catalog.and_then(|c| {
        c.items
            .into_iter()
            .find(|item| item.id == active.sidecar.id)
    }) else {
        if complete {
            close_active(s, tx);
            return true;
        }
        if !remote.verified {
            active.error = Some(strings::t("rune.connect_error").to_owned());
        }
        return !remote.verified;
    };
    if remote.verified && active.sidecar == item {
        return false;
    }
    if let Some(ui) = &mut s.workspace {
        ui.update_remote_sidecar(&active.backend, &item.id, Some(&item));
    }
    if remote.verified && same_sidecar_target(&active.sidecar, &item) {
        active.sidecar = item;
        return true;
    }
    let running = item.status.is_running();
    let mut next = SideCarPreview::new(item, active.backend.clone());
    if let Some(state) = &mut next.remote {
        state.registrations = std::mem::take(&mut remote.registrations);
        state.verified = true;
    }
    if !running {
        next.error = Some(strings::t("sidecars.open.notRunning").to_owned());
    }
    show_sidecar(s, next, tx);
    true
}

/// Asks the local host for a content capability standing for a saved server's SideCar. The
/// remote server proxies it like any of its previews: an isolated origin, no cookies and none of
/// the application privileges a host SideCar has.
fn request_sidecar_content(s: &mut State) {
    let Some(preview) = s.preview.active_sidecar.as_mut().filter(|sc| {
        sc.remote.as_ref().is_some_and(|remote| remote.verified) && sc.sidecar.status.is_running()
    }) else {
        return;
    };
    preview.error = None;
    let (out, rx) = bounded(1);
    let backend = preview.backend.clone();
    let session = format!("sidecar:{}", preview.sidecar.id);
    let target = preview.remote_target();
    s.preview.sidecar_flight = Some((preview.platform_key(), backend.clone(), rx));
    let wake = s.wake.clone();
    platform::spawn(async move {
        let _ = out
            .send(previews::create(&backend, &session, &target).await)
            .await;
        wake();
    });
}

fn poll_sidecar_content(s: &mut State) -> bool {
    let result = match s
        .preview
        .sidecar_flight
        .as_ref()
        .map(|(_, _, rx)| rx.try_recv())
    {
        Some(Ok(result)) => result,
        Some(Err(codenomad_client::TryRecvError::Closed)) => Err(PreviewError::RequestFailed(None)),
        _ => return false,
    };
    let Some((key, backend, _)) = s.preview.sidecar_flight.take() else {
        return false;
    };
    let active = s
        .preview
        .active_sidecar
        .as_mut()
        .filter(|active| active.platform_key() == key && active.remote_release().is_none());
    match (result, active) {
        (Ok(content), Some(active)) => {
            let url = content.resolved_proxy_url(&backend.base);
            active.set_remote_content(&url, content.release_key().to_owned());
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(remote) = active.remote.as_mut() {
                remote.bridge = content.bridge;
            }
        }
        (Ok(content), None) => cleanup_proxy_token(backend, content.release_key().to_owned()),
        (Err(error), Some(active)) => active.error = Some(strings::t(error.i18n_key()).to_owned()),
        (Err(_), None) => {}
    }
    sync(s);
    true
}

/// Releases a saved server's SideCar capability once it stops showing.
fn release_sidecar(preview: Option<SideCarPreview>) {
    if let Some(preview) = preview
        && let Some(key) = preview.remote_release()
    {
        cleanup_proxy_token(preview.backend.clone(), key.to_owned());
    }
}

pub(crate) fn close_sidecar_preview(s: &mut State, tx: &mut Tx) {
    if let Some(closed) = s.preview.active_sidecar.take() {
        release_sidecar(Some(closed));
        s.preview.viewport_bounds = None;
        close_sidecar_platform(s);
        sync(s);
        tx.instant();
    }
}

fn close_sidecar_platform(s: &mut State) {
    if s.preview
        .platform
        .active_key()
        .is_some_and(|(kind, _)| *kind == ViewKind::SideCar)
    {
        s.preview.platform.close();
    }
}

pub(crate) fn close_active(s: &mut State, tx: &mut Tx) {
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
    if s.preview.active_sidecar.is_some() {
        if let Some(tab_key) = crate::workspace::active_sidecar_tab_key(s) {
            crate::workspace::close(s, &tab_key, tx);
            return;
        }
        close_sidecar_preview(s, tx);
        return;
    }
    if let Some(session_id) = active_session_id(s) {
        let tab_key = active_tab_key(s);
        s.preview
            .shown
            .remove(&(tab_key.clone(), session_id.clone()));
        release_session_owner(s, &session_id, &tab_key);
        s.preview.viewport_bounds = None;
        sync(s);
        tx.instant();
    }
}

fn release_session_owner(s: &mut State, session_id: &str, tab_key: &str) {
    if s.preview
        .owners
        .release_session_owner(session_id, MAIN_WINDOW_ID, tab_key)
    {
        close_session_content(s, session_id);
    }
}

fn close_session_content(s: &mut State, session_id: &str) {
    // Other tabs showing the conflict prompt lose that surface with its owner.
    s.preview.shown.retain(|(_, sid)| sid != session_id);
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    s.preview.parked.close_and_remove(session_id);
    cancel_session_proxy_flight(s, session_id);
    if let Some(entry) = s.preview.sessions.get_mut(session_id) {
        entry.loading = false;
        entry.native_history_known = false;
        entry.native_restore = None;
        entry.address = TextEdit::new(&entry.target_url);
        if let Some((token, backend)) = take_entry_proxy_token(entry) {
            cleanup_proxy_token(backend, token);
        }
        if entry.restricted {
            entry.resolved_url.clear();
        }
    }
    if s.preview.is_target(ViewKind::WebPreview, session_id) {
        s.preview.viewport_bounds = None;
        s.preview.platform.close();
    }
}

pub(crate) fn submit_address(s: &mut State, tx: &mut Tx) {
    if let Some(sidecar) = &mut s.preview.active_sidecar {
        // A saved server's SideCar navigates once its content capability is issued.
        if sidecar
            .remote
            .as_ref()
            .is_some_and(|remote| remote.base.is_none())
        {
            return;
        }
        let next_url = sidecar.resolve_relative_path(&sidecar.path_edit.text);
        sidecar.pending_event = None;
        sidecar.current_url = next_url.clone();
        sidecar.path_edit = TextEdit::new(sidecar.display_path_from_url(&next_url));
        sidecar.history.visit(next_url.clone());
        sidecar.error = None;
        if let Err(key) = s.preview.platform.navigate(&next_url) {
            sidecar.error = Some(strings::t(key).to_owned());
        }
        sync(s);
        tx.instant();
        return;
    }
    let Some(session_id) = active_session_id(s) else {
        return;
    };
    let raw = s
        .preview
        .sessions
        .get(&session_id)
        .map(|p| p.address.text.clone())
        .unwrap_or_default();
    let normalized = match previews::normalize_url(&raw) {
        Ok(url) => url,
        Err(key) => {
            if let Some(entry) = s.preview.sessions.get_mut(&session_id) {
                entry.error = Some(strings::t(key).to_owned());
            }
            tx.instant();
            return;
        }
    };
    let tab_key = active_tab_key(s);
    open_session_preview(s, &session_id, &tab_key, Some(&normalized), None, tx);
}

pub(crate) fn go_back(s: &mut State, tx: &mut Tx) {
    if let Some(sidecar) = &mut s.preview.active_sidecar {
        sidecar.pending_event = None;
        if s.preview.platform.is_native_active() && sidecar.native_can_back {
            s.preview.platform.go_back();
        } else if let Some(prev) = sidecar.history.back().map(str::to_owned) {
            sidecar.current_url = prev.clone();
            sidecar.path_edit = TextEdit::new(sidecar.display_path_from_url(&prev));
            let _ = s.preview.platform.navigate(&prev);
        }
        tx.instant();
        return;
    }
    let Some(session_id) = active_session_id(s) else {
        return;
    };
    let active_view = s.preview.is_target(ViewKind::WebPreview, &session_id);
    let native = active_view && s.preview.platform.is_native_active();
    let target = {
        let Some(entry) = s.preview.sessions.get_mut(&session_id) else {
            return;
        };
        #[cfg(target_arch = "wasm32")]
        if !entry.loading
            && active_view
            && let Some(key) = entry.history.frame_step(false)
            && s.preview.platform.step(key, false)
        {
            return;
        }
        if native && entry.native_history_known {
            if entry.native_can_back {
                entry.error = None;
                entry.history.back();
                s.preview.platform.go_back();
                tx.instant();
                return;
            }
            if let Some(url) = entry.restore_native_step(false) {
                s.preview.platform.close();
                navigate_session_history_url(s, &session_id, &url, tx);
            }
            return;
        }
        entry.history.back().map(str::to_owned)
    };
    if let Some(url) = target {
        navigate_session_history_url(s, &session_id, &url, tx);
    }
}

pub(crate) fn go_forward(s: &mut State, tx: &mut Tx) {
    if let Some(sidecar) = &mut s.preview.active_sidecar {
        sidecar.pending_event = None;
        if s.preview.platform.is_native_active() && sidecar.native_can_forward {
            s.preview.platform.go_forward();
        } else if let Some(next) = sidecar.history.forward().map(str::to_owned) {
            sidecar.current_url = next.clone();
            sidecar.path_edit = TextEdit::new(sidecar.display_path_from_url(&next));
            let _ = s.preview.platform.navigate(&next);
        }
        tx.instant();
        return;
    }
    let Some(session_id) = active_session_id(s) else {
        return;
    };
    let active_view = s.preview.is_target(ViewKind::WebPreview, &session_id);
    let native = active_view && s.preview.platform.is_native_active();
    let target = {
        let Some(entry) = s.preview.sessions.get_mut(&session_id) else {
            return;
        };
        #[cfg(target_arch = "wasm32")]
        if !entry.loading
            && active_view
            && let Some(key) = entry.history.frame_step(true)
            && s.preview.platform.step(key, true)
        {
            return;
        }
        if native && entry.native_history_known {
            if entry.native_can_forward {
                entry.error = None;
                entry.history.forward();
                s.preview.platform.go_forward();
                tx.instant();
                return;
            }
            if let Some(url) = entry.restore_native_step(true) {
                s.preview.platform.close();
                navigate_session_history_url(s, &session_id, &url, tx);
            }
            return;
        }
        entry.history.forward().map(str::to_owned)
    };
    if let Some(url) = target {
        navigate_session_history_url(s, &session_id, &url, tx);
    }
}

fn navigate_session_history_url(s: &mut State, session_id: &str, url: &str, tx: &mut Tx) {
    navigate_session(s, session_id, Some(url), active_backend(s));
    sync(s);
    tx.instant();
}

pub(crate) fn reload(s: &mut State, tx: &mut Tx) {
    if let Some(sidecar) = &s.preview.active_sidecar {
        if sidecar.remote.is_some() && sidecar.remote_release().is_none() {
            refresh_remote_sidecar(s, tx);
        } else if s
            .preview
            .is_target(ViewKind::SideCar, &sidecar.platform_key())
        {
            s.preview.platform.reload();
        }
    } else if let Some(session_id) = active_session_id(s)
        && let Some(entry) = s.preview.sessions.get_mut(&session_id)
        && !entry.loading
    {
        if entry.restricted && !entry.can_navigate_resolved() {
            let target = entry.target_url.clone();
            entry.error = None;
            start_proxy_preview(s, &session_id, &target);
            sync(s);
        } else if s.preview.is_target(ViewKind::WebPreview, &session_id) {
            if let Some(entry) = s.preview.sessions.get_mut(&session_id) {
                entry.error = None;
                #[cfg(target_arch = "wasm32")]
                entry.history.await_frame();
            }
            s.preview.platform.reload();
        }
    }
    tx.instant();
}

pub(crate) fn open_external(s: &mut State, tx: &mut Tx) {
    // A saved server's SideCar content address stays confined to the embedded view.
    if let Some(sidecar) = &s.preview.active_sidecar {
        if sidecar.remote.is_none() && previews::is_allowed_url(&sidecar.current_url) {
            let _ = tx.open_url(&sidecar.current_url);
        }
        return;
    }
    if let Some(session_id) = active_session_id(s)
        && let Some(entry) = s.preview.sessions.get(&session_id)
        && !entry.restricted
        && previews::is_allowed_url(&entry.target_url)
    {
        let _ = tx.open_url(&entry.target_url);
    }
}

pub(crate) fn measure_viewport(s: &mut State, rect: [f32; 4], tx: &mut Tx) {
    let changed = s.preview.viewport_bounds != Some(rect);
    if changed {
        s.preview.viewport_bounds = Some(rect);
    }
    sync(s);
    if !changed {
        tx.live_only();
    }
}

pub(crate) fn measure_session_stack(s: &mut State, bounds: [f32; 4]) -> bool {
    if s.preview.session_stack_bounds != Some(bounds) {
        let old = s.preview.session_stack_bounds.replace(bounds);
        if is_showing_for_active_session(s) {
            sync(s);
            let compact = rune_theme_codenomad::web_preview::compact_toolbar;
            return old.is_none_or(|old| compact(old[2]) != compact(bounds[2]));
        }
    }
    false
}

#[cfg(not(target_arch = "wasm32"))]
fn clip_to_stack(
    [x, y, w, h]: [f32; 4],
    [stack_x, stack_y, stack_w, stack_h]: [f32; 4],
) -> Option<[f32; 4]> {
    let left = x.max(stack_x);
    let top = y.max(stack_y);
    let width = (x + w).min(stack_x + stack_w) - left;
    let height = (y + h).min(stack_y + stack_h) - top;
    (width > 0.0 && height > 0.0).then_some([left, top, width, height])
}

/// Takes the entry's live preview as the key `cleanup_proxy_token` releases.
fn take_entry_proxy_token(entry: &mut SessionPreview) -> Option<(String, Backend)> {
    #[cfg(not(target_arch = "wasm32"))]
    drop(entry.bridge.take());
    let token = entry.proxy_token.take();
    let key = entry.proxy_capability.take().or(token);
    let backend = entry.proxy_backend.take();
    key.zip(backend)
}

fn cancel_session_proxy_flight(s: &mut State, session_id: &str) {
    if let Some(flight) = s.preview.proxy_flights.remove(session_id) {
        s.preview
            .draining_proxy_flights
            .push((flight.backend, flight.rx));
    }
}

pub(crate) fn on_tab_closed(s: &mut State, tab_key: &str) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if s.preview
        .detached
        .as_ref()
        .is_some_and(|d| d.tab_key == tab_key)
    {
        detached::take(s);
    }
    let released = s.preview.owners.release(MAIN_WINDOW_ID, Some(tab_key));
    s.preview.shown.retain(|(tab, _)| tab != tab_key);
    for (session_id, _, _) in released {
        // A duplicate tab can explicitly reopen the session at its saved location.
        if s.preview.shown.iter().any(|(_, sid)| sid == &session_id) {
            close_session_content(s, &session_id);
        } else {
            remove_session_preview(s, &session_id);
        }
    }
    sync(s);
}

pub(crate) fn on_session_deleted(s: &mut State, session_id: &str) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    s.preview
        .native_browser_hold
        .forget_session(session_id, None);
    remove_session_preview(s, session_id);
    sync(s);
}

pub(crate) fn on_catalogue_session_deleted(
    s: &mut State,
    session_id: &str,
    tab: &str,
    backend: &Backend,
) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    s.preview
        .native_browser_hold
        .forget_session(session_id, Some(backend));
    let _ = backend;
    if owns_session_preview(s, session_id, tab) {
        remove_session_preview(s, session_id);
    }
}

fn remove_session_preview(s: &mut State, session_id: &str) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if detached::is_detached(s, session_id) {
        detached::take(s);
    }
    s.preview.owners.release_session(session_id);
    close_session_content(s, session_id);
    s.preview.sessions.remove(session_id);
}

pub(crate) fn on_sidecar_updated(s: &mut State, owner: Option<&str>, updated: &SideCar) {
    let Some(owner) = owner else {
        return;
    };
    if let Some(active) = &mut s.preview.active_sidecar
        && active.backend.client_id == owner
        && active.sidecar.id == updated.id
    {
        if let Some(remote) = &mut active.remote {
            if &active.sidecar != updated {
                remote.registrations = Default::default();
                replace_changed_endpoint(s, updated);
            }
        } else {
            active.sidecar = updated.clone();
        }
    }
}

pub(crate) fn on_sidecar_removed(s: &mut State, owner: Option<&str>, id: &str) {
    let Some(owner) = owner else {
        return;
    };
    if s.preview
        .active_sidecar
        .as_ref()
        .is_some_and(|active| active.backend.client_id == owner && active.sidecar.id == id)
    {
        release_sidecar(s.preview.active_sidecar.take());
        s.preview.viewport_bounds = None;
        close_sidecar_platform(s);
    }
}

pub(crate) fn close_sidecar_for_owner(s: &mut State, owner: &str) {
    if s.preview
        .active_sidecar
        .as_ref()
        .is_some_and(|active| active.backend.client_id == owner)
    {
        release_sidecar(s.preview.active_sidecar.take());
        s.preview.viewport_bounds = None;
        close_sidecar_platform(s);
    }
}

pub(crate) fn close_all(s: &mut State) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    {
        s.preview.native_browser_bridge = None;
        s.preview.parked.clear();
        detached::take(s);
    }
    s.preview.platform.close();
    s.preview.viewport_bounds = None;
    s.preview.owners.release(MAIN_WINDOW_ID, None);
    s.preview.shown.clear();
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
    release_sidecar(s.preview.active_sidecar.take());
    if let Some((_, backend, rx)) = s.preview.sidecar_flight.take() {
        s.preview.draining_proxy_flights.push((backend, rx));
    }
    for (_, flight) in s.preview.proxy_flights.drain() {
        s.preview
            .draining_proxy_flights
            .push((flight.backend, flight.rx));
    }
    let tokens: Vec<(String, Backend)> = s
        .preview
        .sessions
        .values_mut()
        .filter_map(take_entry_proxy_token)
        .collect();
    for (token, backend) in tokens {
        cleanup_proxy_token(backend, token);
    }
}

fn start_proxy_preview(s: &mut State, session_id: &str, url: &str) {
    let backend = active_backend(s);
    start_proxy_preview_on(s, session_id, url, backend);
}

/// Issues a proxy preview through `backend`, the connection owning the session's preview.
fn start_proxy_preview_on(s: &mut State, session_id: &str, url: &str, backend: Option<Backend>) {
    let Some(backend) = backend else {
        if let Some(entry) = s.preview.sessions.get_mut(session_id) {
            entry.loading = false;
            entry.resolved_url.clear();
            entry.error = Some(strings::t("rune.connect_error").to_owned());
        }
        return;
    };
    cancel_session_proxy_flight(s, session_id);
    s.preview.proxy_seq += 1;
    let request_id = s.preview.proxy_seq;
    if let Some(entry) = s.preview.sessions.get_mut(session_id) {
        entry.loading = true;
        #[cfg(target_arch = "wasm32")]
        entry.history.await_frame();
        entry.proxy_request_id = request_id;
        entry.resolved_url.clear();
    }
    let (out, rx) = bounded(1);
    let sid = session_id.to_owned();
    let target = url.to_owned();
    let wake = s.wake.clone();
    let flight_backend = backend.clone();
    s.preview.proxy_flights.insert(
        sid.clone(),
        ProxyFlight {
            request_id,
            backend: flight_backend,
            rx,
        },
    );
    platform::spawn(async move {
        let result = previews::create(&backend, &sid, &target).await;
        let _ = out.send(result).await;
        wake();
    });
}

fn cleanup_proxy_token(backend: Backend, key: String) {
    platform::spawn(async move {
        let _ = previews::delete(&backend, &key).await;
    });
}

/// Synchronize the native child WebView2 (or WASM iframe) with current ownership, bounds, and occlusion.
pub(crate) fn sync(s: &mut State) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    detached::sync(s);
    let occluded = is_occluded(s);
    if occluded {
        s.preview.viewport_picker_scope = None;
    }
    let desired = if is_active_sidecar(s)
        && let Some(sidecar) = &s.preview.active_sidecar
    {
        // A saved server's SideCar is that server's preview content: restricted, without
        // cookies, and only once its capability is issued.
        let remote = sidecar.remote.is_some();
        (!sidecar.current_url.is_empty()).then(|| {
            (
                ViewKind::SideCar,
                sidecar.platform_key(),
                sidecar.current_url.clone(),
                remote,
                (!remote).then(|| (sidecar.backend.clone(), sidecar.sidecar.proxy_base_path())),
            )
        })
    } else if !crate::shell::launcher_replaces_project(s)
        && crate::launcher::pending_selection(s).is_none()
        && is_showing_for_active_session(s)
        && let Some(session_id) = active_session_id(s)
        && owns_session_preview(s, &session_id, &active_tab_key(s))
        && let Some(entry) = s.preview.sessions.get(&session_id)
    {
        if !entry.can_navigate_resolved() {
            None
        } else {
            Some((
                ViewKind::WebPreview,
                session_id,
                entry.resolved_url.clone(),
                entry.restricted,
                None,
            ))
        }
    } else {
        None
    };

    let Some((kind, id, url, restricted, sidecar_auth)) = desired else {
        #[cfg(target_arch = "wasm32")]
        s.preview.platform.set_comment_mode(false);
        s.preview.platform.hide();
        #[cfg(test)]
        {
            s.preview.last_visible_for_test = false;
        }
        return;
    };

    let clip = if kind == ViewKind::WebPreview {
        s.preview.session_stack_bounds
    } else {
        None
    };
    let (preset, picker_open) = if kind == ViewKind::WebPreview {
        let preset = s.preview.sessions.get(&id).map(|entry| entry.viewport);
        (preset.unwrap_or_default(), viewport_picker_open(s))
    } else {
        (viewport_picker::Preset::default(), false)
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let _ = preset;
    let session_error = kind == ViewKind::WebPreview
        && s.preview
            .sessions
            .get(&id)
            .is_some_and(|entry| entry.error.is_some());
    if !occluded {
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        native_browser_views::select(s, kind, &id);
        let auth_ref = sidecar_auth
            .as_ref()
            .map(|(backend, prefix)| (backend, prefix.as_str()));
        if kind == ViewKind::WebPreview
            && !s.preview.is_target(kind, &id)
            && let Some(entry) = s.preview.sessions.get_mut(&id)
        {
            entry.native_history_known = false;
            #[cfg(target_arch = "wasm32")]
            entry.history.await_frame();
            #[cfg(not(target_arch = "wasm32"))]
            {
                entry.native_restore = Some(entry.history.clone());
            }
        }
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        let site = s.preview.sessions.get(&id).and_then(SessionPreview::site);
        s.preview.platform.ensure(
            s.preview.window.as_ref(),
            (kind, id),
            &url,
            restricted,
            auth_ref,
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            preset,
            s.wake.clone(),
        );
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        s.preview
            .platform
            .set_site(site.filter(|_| kind == ViewKind::WebPreview));
    }

    let bounds = s.preview.viewport_bounds;
    #[cfg(not(target_arch = "wasm32"))]
    let bounds = match clip {
        Some(clip) => bounds.and_then(|rect| clip_to_stack(rect, clip)),
        None => bounds,
    };
    let visible = !occluded && !session_error && !picker_open && bounds.is_some();
    let zoom = rune_theme_codenomad::shell::clamp_zoom(s.ui_zoom);
    let bounds = bounds.map(|rect| rect.map(|value| value * zoom));
    #[cfg(target_arch = "wasm32")]
    let clip = clip.map(|rect| rect.map(|value| value * zoom));
    #[cfg(any(
        target_arch = "wasm32",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    ))]
    let visible = visible && !comment::is_open(s);
    #[cfg(any(
        target_arch = "wasm32",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    ))]
    {
        let enabled = visible && kind == ViewKind::WebPreview && comment::enabled(s);
        s.preview.platform.set_comment_mode(enabled);
    }
    s.preview.platform.sync_geometry(
        s.preview.window.as_ref(),
        bounds,
        visible,
        #[cfg(any(
            target_arch = "wasm32",
            target_os = "windows",
            target_os = "macos",
            target_os = "linux"
        ))]
        preset,
        #[cfg(target_arch = "wasm32")]
        clip,
    );
    #[cfg(test)]
    {
        s.preview.last_visible_for_test = visible;
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;

    // 1a. Drain cancelled/obsolete proxy flights so newly issued server tokens are always deleted.
    s.preview
        .draining_proxy_flights
        .retain(|(backend, rx)| match rx.try_recv() {
            Ok(Ok(created)) => {
                cleanup_proxy_token(backend.clone(), created.release_key().to_owned());
                false
            }
            Ok(Err(_)) | Err(codenomad_client::TryRecvError::Closed) => false,
            Err(codenomad_client::TryRecvError::Empty) => true,
        });
    changed |= poll_remote_registration(s, tx);
    changed |= poll_sidecar_content(s);

    // 1b. Drain active per-session backend proxy preview creations (remote & wasm32).
    let flight_keys: Vec<String> = s.preview.proxy_flights.keys().cloned().collect();
    for session_id in flight_keys {
        let outcome = s
            .preview
            .proxy_flights
            .get(&session_id)
            .map(|flight| flight.rx.try_recv());
        match outcome {
            Some(Ok(Ok(created))) => {
                let flight = s.preview.proxy_flights.remove(&session_id).unwrap();
                let resolved = created.resolved_proxy_url(&flight.backend.base);
                let accepted = if let Some(entry) = s.preview.sessions.get_mut(&session_id)
                    && entry.proxy_request_id == flight.request_id
                    && created.session_id == session_id
                {
                    entry.loading = false;
                    entry.error = None;
                    entry.resolved_url = resolved.clone();
                    if let Some((old_token, old_backend)) = take_entry_proxy_token(entry) {
                        cleanup_proxy_token(old_backend, old_token);
                    }
                    entry.proxy_token = Some(created.token.clone());
                    entry.proxy_capability = created.capability.clone();
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        entry.bridge = created.bridge.clone();
                    }
                    entry.proxy_backend = Some(flight.backend.clone());
                    true
                } else {
                    false
                };
                if !accepted {
                    if let Some(entry) = s.preview.sessions.get_mut(&session_id)
                        && entry.proxy_request_id == flight.request_id
                    {
                        entry.loading = false;
                        entry.error = Some(strings::t("rune.connect_error").to_owned());
                    }
                    cleanup_proxy_token(flight.backend, created.release_key().to_owned());
                } else {
                    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
                    {
                        if let Some(detached) = &mut s.preview.detached
                            && detached.platform.active_key()
                                == Some(&(ViewKind::WebPreview, session_id.clone()))
                        {
                            detached
                                .platform
                                .set_site(s.preview.sessions[&session_id].site());
                            let _ = detached.platform.navigate(&resolved);
                        } else {
                            native_browser_views::proxy_ready(s, &session_id, &resolved);
                        }
                    }
                    #[cfg(not(any(
                        target_os = "windows",
                        target_os = "macos",
                        target_os = "linux"
                    )))]
                    if s.preview.is_target(ViewKind::WebPreview, &session_id) {
                        let _ = s.preview.platform.navigate(&resolved);
                    }
                }
                changed = true;
            }
            Some(Ok(Err(err))) => {
                let flight = s.preview.proxy_flights.remove(&session_id).unwrap();
                if let Some(entry) = s.preview.sessions.get_mut(&session_id)
                    && entry.proxy_request_id == flight.request_id
                {
                    entry.loading = false;
                    entry.resolved_url.clear();
                    entry.error = Some(strings::t(err.i18n_key()).to_owned());
                }
                changed = true;
            }
            Some(Err(codenomad_client::TryRecvError::Closed)) => {
                let flight = s.preview.proxy_flights.remove(&session_id).unwrap();
                if let Some(entry) = s.preview.sessions.get_mut(&session_id)
                    && entry.proxy_request_id == flight.request_id
                {
                    entry.loading = false;
                    entry.resolved_url.clear();
                    entry.error = Some(strings::t("rune.connect_error").to_owned());
                }
                changed = true;
            }
            Some(Err(codenomad_client::TryRecvError::Empty)) | None => {}
        }
    }

    #[cfg(target_arch = "wasm32")]
    {
        changed |= comment::poll_frame(s, tx);
    }

    // 2. Drain native events routed strictly to the platform's active key.
    let active_platform_key = s.preview.platform.active_key().cloned();
    let events = s.preview.platform.poll_events();
    changed |= !events.is_empty();
    match active_platform_key {
        Some((ViewKind::SideCar, key)) => apply_sidecar_events(s, &key, events, tx),
        Some((ViewKind::WebPreview, id)) => apply_session_events(s, &id, events, tx),
        Some((ViewKind::OfflineHtml, _)) | None => {}
    }
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    {
        changed |= detached::poll(s, tx);
        changed |= native_browser_views::poll(s, tx);
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if let Some(id) = active_session_id(s)
        && s.preview.is_target(ViewKind::WebPreview, &id)
        && is_showing_for_active_session(s)
        && conflict_for_active(s).is_none()
        && let Some(entry) = s.preview.sessions.get(&id)
        && let Some(mut target) = s.preview.platform.poll_comment(&entry.resolved_url, tx)
    {
        let valid = !entry.restricted
            || entry.proxy_token.as_ref().is_some_and(|token| {
                let prefix = format!("/previews/{token}");
                if let Some(path) = target
                    .path
                    .strip_prefix(&prefix)
                    .filter(|path| path.starts_with('/'))
                {
                    target.path = path.to_owned();
                    true
                } else {
                    false
                }
            });
        if valid {
            changed |= comment::select(s, &id, target, tx);
        }
    }

    // 3. Always re-sync bounds and occlusion so modals/menus hide the child view immediately.
    sync(s);
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    {
        changed |= native_browser_bridge::poll(s, tx);
        changed |= native_browser_views::reap(s);
    }
    // Keep native views and related GTK windows responsive while visible.
    #[cfg(target_os = "linux")]
    if needs_native_wake(s)
        || s.preview
            .native_browser_bridge
            .as_ref()
            .is_some_and(|bridge| bridge.busy())
    {
        tx.wake_after(std::time::Duration::from_millis(16));
    }
    #[cfg(target_os = "macos")]
    if needs_native_wake(s)
        || s.preview
            .native_browser_bridge
            .as_ref()
            .is_some_and(|bridge| bridge.busy())
    {
        tx.wake_after(std::time::Duration::from_millis(250));
    }
    changed
}

#[cfg(any(
    all(
        test,
        any(target_os = "windows", target_os = "macos", target_os = "linux")
    ),
    target_os = "macos",
    target_os = "linux"
))]
fn should_wake_native(
    docked_active: bool,
    docked_has_preview: bool,
    docked_occluded: bool,
    docked_visible: bool,
    detached_visible: bool,
) -> bool {
    (docked_active && docked_has_preview && !docked_occluded && docked_visible) || detached_visible
}

#[cfg(any(
    all(
        test,
        any(target_os = "windows", target_os = "macos", target_os = "linux")
    ),
    target_os = "macos",
    target_os = "linux"
))]
fn needs_native_wake(s: &State) -> bool {
    #[cfg(target_os = "linux")]
    {
        let preview = &s.preview;
        let parked = &preview.parked;
        if std::iter::once(&preview.platform)
            .chain(preview.detached.iter().map(|d| &d.platform))
            .chain(parked.keys().filter_map(|id| parked.get(id)))
            .filter_map(PlatformHost::webview)
            .any(|view| view.needs_popup_pump())
        {
            return true;
        }
    }
    should_wake_native(
        s.preview.is_native_active(),
        has_active_preview(s),
        is_occluded(s),
        s.preview.platform.document().visible,
        detached::is_native_visible(s),
    )
}

fn apply_sidecar_events(s: &mut State, key: &str, events: Vec<WebViewEvent>, tx: &mut Tx) {
    use state::PendingSideCarEvent::{History, Source};

    let Some(sidecar) = &mut s.preview.active_sidecar else {
        return;
    };
    if events.is_empty() || sidecar.platform_key() != key {
        return;
    }
    let previously_could_back = sidecar.native_can_back;
    let previously_could_forward = sidecar.native_can_forward;
    let mut committed_url = None;
    let mut reported_history = false;
    for event in events {
        match event {
            WebViewEvent::Ready | WebViewEvent::NavigationBlocked => {}
            WebViewEvent::NavigationStarting(_) => sidecar.pending_event = None,
            WebViewEvent::InitFailed(err) => {
                sidecar.error = Some(strings::t(event_init_error_key(err)).to_owned());
            }
            WebViewEvent::SourceChanged(url) => committed_url = Some(url),
            WebViewEvent::NavigationCompleted {
                can_go_back,
                can_go_forward,
                ..
            }
            | WebViewEvent::HistoryChanged {
                can_go_back,
                can_go_forward,
            } => {
                reported_history = true;
                sidecar.native_can_back = can_go_back;
                sidecar.native_can_forward = can_go_forward;
            }
            WebViewEvent::NewWindowRequested(url) => {
                if previews::is_allowed_url(&url) {
                    let _ = tx.open_url(&url);
                }
            }
        }
    }
    if reported_history {
        let changed = previously_could_back != sidecar.native_can_back
            || previously_could_forward != sidecar.native_can_forward;
        match (sidecar.pending_event.take(), committed_url.as_deref()) {
            (Some(History(previous)), url) if url.is_none_or(|url| url == sidecar.current_url) => {
                sidecar.history = previous;
                committed_url = Some(sidecar.current_url.clone());
            }
            // A repeated status (such as NavigationCompleted) cannot start a pair.
            (Some(Source), None) => sidecar.pending_event = Some(Source),
            (None, None) if changed => sidecar.pending_event = Some(Source),
            _ => {}
        }
    } else if let Some(url) = &committed_url {
        if matches!(sidecar.pending_event, Some(Source)) {
            sidecar.pending_event = None;
        } else if url != &sidecar.current_url {
            sidecar.pending_event = Some(History(sidecar.history.clone()));
        }
    }
    if let Some(url) = committed_url {
        if !sidecar.path_edit.focused {
            sidecar.path_edit = TextEdit::new(sidecar.display_path_from_url(&url));
        }
        if !sidecar.history.reconcile_native_traversal(
            &url,
            sidecar.native_can_forward,
            previously_could_forward,
        ) {
            sidecar.history.visit(url.clone());
        }
        sidecar.current_url = url;
    }
    // HistoryChanged can arrive on its own for a same-URL push. Reconcile a real
    // Forward step first, then drop any branch the live engine has discarded.
    if previously_could_forward && !sidecar.native_can_forward {
        sidecar.history.discard_forward();
    }
}

/// Applies a session view's native events, from the main window or the floating window.
fn apply_session_events(s: &mut State, session_id: &str, events: Vec<WebViewEvent>, tx: &mut Tx) {
    let previously_could_forward = s
        .preview
        .sessions
        .get(session_id)
        .is_some_and(|entry| entry.native_history_known && entry.native_can_forward);
    let mut gained_back = false;
    let mut committed_url = None;
    for event in events {
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if matches!(event, WebViewEvent::NavigationStarting(_)) {
            comment::navigated(s, session_id);
        }
        match event {
            WebViewEvent::Ready
            | WebViewEvent::NavigationStarting(_)
            | WebViewEvent::NavigationBlocked => {}
            WebViewEvent::InitFailed(err) => {
                if let Some(entry) = s.preview.sessions.get_mut(session_id) {
                    entry.error = Some(strings::t(event_init_error_key(err)).to_owned());
                }
            }
            WebViewEvent::SourceChanged(url) => {
                if previews::is_allowed_url(&url) {
                    committed_url = Some(url);
                }
            }
            WebViewEvent::NavigationCompleted {
                can_go_back,
                can_go_forward,
                ..
            }
            | WebViewEvent::HistoryChanged {
                can_go_back,
                can_go_forward,
            } => {
                if let Some(entry) = s.preview.sessions.get_mut(session_id) {
                    gained_back |=
                        entry.native_history_known && !entry.native_can_back && can_go_back;
                    entry.native_can_back = can_go_back;
                    entry.native_can_forward = can_go_forward;
                    entry.native_history_known = true;
                }
            }
            // The view never names a content address here: a proxied page opens its outside
            // links like any other.
            WebViewEvent::NewWindowRequested(url) => {
                #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
                let shown = if detached::is_detached(s, session_id) {
                    detached::showing(s, session_id)
                } else {
                    active_session_id(s).as_deref() == Some(session_id)
                        && is_showing_for_active_session(s)
                        && s.preview.is_target(ViewKind::WebPreview, session_id)
                        && s.preview.platform.document().visible
                };
                #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
                let shown = true;
                if shown && previews::is_allowed_url(&url) {
                    let _ = tx.open_url(&url);
                }
            }
        }
    }

    let Some(entry) = s.preview.sessions.get_mut(session_id) else {
        return;
    };
    if let Some(url) = committed_url {
        if !entry.restricted {
            entry.resolved_url = url.clone();
            entry.record_native_location(url, previously_could_forward);
        } else {
            #[cfg(any(
                target_os = "android",
                target_os = "windows",
                target_os = "macos",
                target_os = "linux"
            ))]
            if let Some(path) = entry
                .proxy_token
                .as_deref()
                .and_then(|token| bridge::logical_path(&entry.resolved_url, &url, token))
                && let Some(logical) = bridge::path_url(&entry.target_url, &path)
            {
                entry.resolved_url = url;
                entry.record_native_location(logical.into(), previously_could_forward);
            }
        }
    }
    // A fresh view starts with no native steps. Its first push can branch at
    // the restored URL without changing the address or the native Forward flag.
    if (previously_could_forward || gained_back)
        && !entry.native_can_forward
        && entry.history.can_forward()
    {
        entry.history.discard_forward();
        if let Some(restored) = &mut entry.native_restore {
            restored.discard_forward();
        }
    }
}
