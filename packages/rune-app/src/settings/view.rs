mod close;
mod general;
mod lifecycle;
mod navigation;
mod render;
mod sections;
#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
pub(super) use lifecycle::gallery_spec;
#[cfg(any(windows, target_os = "linux"))]
pub(super) use lifecycle::quit_blocked;
pub(super) use lifecycle::{closed, focus, save_warning, spec};
pub(super) use render::view;
#[cfg(test)]
mod tests;

use super::{
    info, notification_settings,
    opencode::{self, remote::ServerPicker},
    preferences::{Owner, Preferences},
    providers, remote, render_with,
    responsive::{NarrowState, Section},
};
use crate::strings::t;
use rune::{Cx, El, col};
use rune_theme_codenomad::{
    layout::{self, Layout},
    settings as chrome,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum CloseConfirm {
    ConfigFiles,
    Palette,
    Memory,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterPaletteSave {
    Close,
    Section(Section),
}

#[derive(Default)]
pub(crate) struct Window {
    shared: Rc<RefCell<Preferences>>,
    token: Option<Rc<Cell<bool>>>,
    close_request: Option<Rc<CloseRequest>>,
    confirm_close: Option<CloseConfirm>,
    after_palette_save: Option<(u64, AfterPaletteSave)>,
    closing: bool,
    narrow: NarrowState,
    general: Box<super::general::Controls>,
    behavior: super::behavior::General,
    memory_help: super::ExternalLink,
    memory_editor: Box<super::memory::editor::Editor>,
    seen_revision: u64,
    seen_ui_zoom: Option<f32>,
    seen_fonts: Option<(String, String)>,
    section: Section,
    deferred_open: Option<super::host_support::DeferredOpen>,
    memory_deferred: bool,
    pending_section: Option<Section>,
    recording_shortcut: bool,
    shortcut_capture: super::shortcuts::editor::Capture,
    shortcut_filter: Box<rune::TextEdit>,
    pub(super) opencode: Box<opencode::Status>,
    logging: Box<opencode::logging::Logging>,
    pub(super) providers: Box<providers::Catalog>,
    missions: Box<super::missions::Missions>,
    speech: Box<super::speech::Speech>,
    /// The picker of the pages without a server of their own.
    server_settings: Box<super::tab_server::ServerSettings>,
    servers: Box<super::servers::Servers>,
    sidecars: Box<super::sidecars::SideCarsSection>,
    data_profiles: Box<super::data_profiles::DataProfiles>,
    stats: Box<super::stats::Dashboard>,
    remote: Box<remote::Remote>,
    info: Box<info::Info>,
    host_support: super::host_support::HostSupport,
    config_files: Box<super::config_files::Editor>,
    environment: Box<super::advanced::environment::Editor>,
    advanced_help: Option<super::advanced::Toggle>,
    notification_info: Option<super::notification_routing::Destination>,
    notification_sweep: notification_settings::RoutingSweep,
    notification_permission: notification_settings::NativePermission,
    pub(super) focused: Rc<Cell<bool>>,
    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    gallery_mode: bool,
    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    gallery_connect: Option<codenomad_client::Receiver<Option<crate::backend::Backend>>>,
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn automation_window_fixture() -> rune::Runtime<Window> {
    let window = Window::default();
    window.shared.borrow_mut().fixture();
    window.shared.borrow_mut().fixture_locale("en");
    let mut runtime =
        rune::Runtime::new(window, view, chrome::WINDOW_SIZE, rune::Env::new(true, 1.5));
    runtime.on_key = spec().on_key;
    runtime
}

#[derive(Default)]
pub(super) struct CloseRequest {
    #[cfg(any(windows, target_os = "linux"))]
    pub preferences_guard: RefCell<Option<std::fs::File>>,
    pub requested: Cell<bool>,
    pub guard_close: Cell<bool>,
    pub close_main_after: Cell<Option<MainExit>>,
    pub close_main_now: Cell<Option<MainExit>>,
    pub reopen: RefCell<Option<super::memory::editor::Editor>>,
    pub config_reopen: RefCell<Option<super::config_files::Editor>>,
    pub palette_reopen: RefCell<Option<super::general::Controls>>,
    visibility_reopen: RefCell<Option<Box<providers::Catalog>>>,
    sidecars_reopen: RefCell<Option<Box<super::sidecars::SideCarsSection>>>,
}

impl CloseRequest {
    pub(super) fn has_reopen(&self) -> bool {
        self.reopen.borrow().is_some()
            || self.config_reopen.borrow().is_some()
            || self.palette_reopen.borrow().is_some()
            || self.sidecars_reopen.borrow().is_some()
    }
}

#[derive(Clone, Copy)]
pub(super) enum MainExit {
    Close,
    #[cfg(any(windows, target_os = "linux"))]
    Quit,
    QuitCompletely,
}

impl Window {
    pub(super) fn with_notification_permission(
        mut self,
        permission: notification_settings::NativePermission,
    ) -> Self {
        self.notification_permission = permission;
        self
    }

    pub(super) fn check_opencode(&mut self, refresh: Option<bool>) {
        let mut prefs = self.shared.borrow_mut();
        let wake = prefs.window_wake.clone();
        self.opencode.read(&mut prefs, wake.as_ref(), refresh);
    }

    fn start_opencode_install(&mut self) {
        if self.section == Section::OpenCode && self.confirm_close.is_none() && !self.closing {
            let mut prefs = self.shared.borrow_mut();
            let wake = prefs.window_wake.clone();
            self.opencode.start(&mut prefs, wake);
        }
    }

    #[cfg(test)]
    pub(super) fn missions_catalog_loaded(&self) -> bool {
        self.missions.catalog_loaded()
    }

    pub(super) fn new(shared: Rc<RefCell<Preferences>>, token: Rc<Cell<bool>>) -> Self {
        Self {
            shared,
            token: Some(token),
            ..Self::default()
        }
    }

    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    pub(super) fn gallery_init() -> Self {
        Self {
            gallery_mode: true,
            ..Self::default()
        }
    }

    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    pub(super) fn start_gallery_backend(&mut self, wake: &rune::Waker) {
        if !self.gallery_mode || self.shared.borrow().backend.is_some() {
            return;
        }
        let Some(base) = crate::platform::setting("RUNE_BACKEND") else {
            return;
        };
        let password = crate::platform::setting("RUNE_PASSWORD").unwrap_or_default();
        let (out, rx) = codenomad_client::bounded(1);
        self.gallery_connect = Some(rx);
        let wake = wake.clone();
        crate::platform::spawn(async move {
            let connected = async {
                let backend = crate::backend::Backend::unauthenticated(&base).ok()?;
                backend.authenticate(&password, None).await.ok()?;
                backend.attest_server().await.ok()?;
                Some(backend)
            }
            .await;
            let _ = out.send(connected).await;
            wake();
        });
    }

    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    pub(super) fn poll_gallery_backend(&mut self) -> bool {
        let Some(rx) = &self.gallery_connect else {
            return false;
        };
        let connected = match rx.try_recv() {
            Ok(connected) => connected,
            Err(codenomad_client::TryRecvError::Closed) => None,
            Err(codenomad_client::TryRecvError::Empty) => return false,
        };
        self.gallery_connect = None;
        if let Some(backend) = connected {
            let mut prefs = self.shared.borrow_mut();
            prefs.bind(Some(backend));
            prefs.refresh();
        }
        true
    }

    fn is_narrow(&self) -> bool {
        self.narrow.is_narrow()
    }

    /// True while an initial connection attempt is still in flight so the UI shows a quiet
    /// loading status instead of a false "Connection failed" alert before any real failure.
    fn is_initial_connecting(&self, prefs: &Preferences) -> bool {
        #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
        if self.gallery_connect.is_some() {
            return true;
        }
        prefs
            .backend
            .as_ref()
            .is_some_and(super::ServerOwner::backend_verified)
            && !prefs.transport_lost()
            && prefs.saved(Owner::Config).is_none()
            && prefs.general_error().is_none()
            && prefs.transcript_error().is_none()
    }

    fn measure_viewport(&mut self, width: f32, tx: &mut rune::Tx) {
        self.narrow.measure(width, tx);
    }
}
