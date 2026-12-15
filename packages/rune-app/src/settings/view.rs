mod general;
mod lifecycle;
#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
pub(super) use lifecycle::gallery_spec;
#[cfg(any(windows, target_os = "linux"))]
pub(super) use lifecycle::quit_blocked;
pub(super) use lifecycle::{closed, focus, save_warning, spec};
#[cfg(test)]
mod tests;

use super::{
    info, notification_settings, opencode,
    preferences::{Owner, Preferences},
    providers, remote, render_with,
    responsive::{NarrowState, Section, resolve_requested_section},
};
use crate::strings::t;
use rune::{Cx, El, col, text};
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
    transcript_picker: Cell<Option<super::TranscriptRow>>,
    behavior: super::behavior::General,
    memory_help: super::ExternalLink,
    memory_editor: Box<super::memory::editor::Editor>,
    seen_revision: u64,
    seen_ui_zoom: Option<f32>,
    section: Section,
    pending_section: Option<Section>,
    recording_shortcut: bool,
    shortcut_capture: super::shortcuts::editor::Capture,
    shortcut_filter: Box<rune::TextEdit>,
    pub(super) opencode: Box<opencode::Status>,
    logging: Box<opencode::logging::Logging>,
    pub(super) providers: Box<providers::Catalog>,
    missions: Box<super::missions::Missions>,
    speech: Box<super::speech::Speech>,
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
    pub(in crate::settings) fn cancel_speech_drafts(&mut self) {
        let mut prefs = self.shared.borrow_mut();
        self.speech.cancel_drafts(&mut prefs);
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

    pub(super) fn with_close_request(
        mut self,
        request: Rc<CloseRequest>,
        editor: Option<super::memory::editor::Editor>,
    ) -> Self {
        if let Some(providers) = request.visibility_reopen.borrow_mut().take() {
            self.providers = providers;
        }
        if let Some(sidecars) = request.sidecars_reopen.borrow_mut().take() {
            self.sidecars = sidecars;
            self.section = Section::SideCars;
        }
        self.close_request = Some(request);
        if let Some(editor) = editor {
            self.memory_editor = Box::new(editor);
            self.narrow.close_picker();
            self.confirm_close = (self.memory_editor.has_unsaved() && !self.memory_editor.busy())
                .then_some(CloseConfirm::Memory);
        }
        if let Some(editor) = self
            .close_request
            .as_ref()
            .and_then(|request| request.config_reopen.borrow_mut().take())
        {
            self.config_files = Box::new(editor);
            self.section = Section::ConfigFiles;
            self.narrow.close_picker();
            self.confirm_close = (self.config_files.dirty() && !self.config_files.busy())
                .then_some(CloseConfirm::ConfigFiles);
        }
        if let Some(general) = self
            .close_request
            .as_ref()
            .and_then(|request| request.palette_reopen.borrow_mut().take())
        {
            self.general = Box::new(general);
            self.section = Section::General;
            self.narrow.close_picker();
            let prefs = self.shared.borrow();
            let saving = self.general.busy(&prefs);
            if saving {
                self.after_palette_save = Some((prefs.binding_epoch(), AfterPaletteSave::Close));
            } else {
                self.confirm_close = self.general.dirty().then_some(CloseConfirm::Palette);
            }
        }
        self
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

    fn apply_requested_section(&mut self, requested: Section, tx: Option<&mut rune::Tx>) -> bool {
        if self.config_files.busy()
            || self.memory_editor.busy()
            || self.shared.borrow().memory.has_pending_entry_write()
            || self.confirm_close.is_some()
            || self.closing
        {
            return false;
        }
        self.narrow.close_picker();
        let target = {
            let prefs = self.shared.borrow();
            resolve_requested_section(requested, self.can_open_section(&prefs, requested))
        };
        if target != self.section {
            if self.memory_editor.has_unsaved() {
                return false;
            }
            {
                let prefs = self.shared.borrow();
                if self.general.busy(&prefs) {
                    self.after_palette_save =
                        Some((prefs.binding_epoch(), AfterPaletteSave::Section(target)));
                    return true;
                }
            }
            if self.general.dirty() {
                self.pending_section = Some(target);
                return true;
            }
            self.switch_section(target);
        }
        let _ = tx;
        true
    }

    fn select_nav_section(&mut self, key: &'static str, tx: Option<&mut rune::Tx>) {
        let Some(candidate) = Section::from_nav_key(key) else {
            return;
        };
        if candidate == Section::ConfigFiles
            && !self.can_open_section(&self.shared.borrow(), Section::ConfigFiles)
        {
            return;
        }
        let next = if candidate == Section::Stats && !super::stats::supported(&self.shared.borrow())
        {
            Section::General
        } else {
            candidate
        };
        if let Some(tx) = tx {
            self.narrow.close_picker_focus(tx);
        } else {
            self.narrow.close_picker();
        }
        if next != self.section
            && (self.config_files.busy()
                || self.memory_editor.busy()
                || self.memory_editor.has_unsaved()
                || self.shared.borrow().memory.has_pending_entry_write())
        {
            return;
        }
        if next != self.section {
            let prefs = self.shared.borrow();
            if self.general.busy(&prefs) {
                self.after_palette_save =
                    Some((prefs.binding_epoch(), AfterPaletteSave::Section(next)));
                return;
            }
            drop(prefs);
            if self.general.dirty() {
                self.pending_section = Some(next);
                return;
            }
            self.switch_section(next);
        } else if !self.is_narrow() {
            self.switch_section(next);
        }
    }

    fn switch_section(&mut self, next: Section) {
        self.general.close();
        self.transcript_picker.set(None);
        self.advanced_help = None;
        self.notification_info = None;
        self.notification_sweep = Default::default();
        self.recording_shortcut = false;
        self.shortcut_capture = Default::default();
        self.behavior.close();
        self.section = next;
        let mut prefs = self.shared.borrow_mut();
        if self.section != Section::OpenCode {
            *self.opencode = opencode::Status::default();
            self.logging.close();
            prefs.hide_opencode();
        }
        if self.section != Section::General && !self.memory_editor.has_unsaved() {
            self.memory_editor.close();
        }
        prefs.show_memory(self.section == Section::General);
        self.memory_help.clear();
        if self.section != Section::Providers {
            self.providers.suspend();
        }
        if self.section != Section::Missions {
            self.missions.close();
        }
        if self.section != Section::Voice {
            self.speech.close();
            prefs.show_speech(false);
        }
        if self.section != Section::Servers {
            self.servers.close();
        }
        prefs.show_sidecars(self.section == Section::SideCars);
        if self.section != Section::SideCars {
            self.sidecars.close();
        }
        if self.section != Section::Remote {
            self.remote.close();
        }
        if self.section != Section::Info {
            self.info.close();
        }
    }

    fn servers_support(&self, prefs: &Preferences) -> opencode::ServersSupport {
        if !prefs.multi_backend() {
            return opencode::ServersSupport::Unsupported;
        }
        #[cfg(any(test, feature = "test-support"))]
        if self.servers.fixture_enabled() {
            return opencode::ServersSupport::Usable;
        }
        if self.host_support.servers_usable(prefs) {
            opencode::ServersSupport::Usable
        } else if self.host_support.servers_unsupported(prefs) {
            opencode::ServersSupport::Unsupported
        } else {
            opencode::ServersSupport::Pending
        }
    }

    fn servers_usable(&self, prefs: &Preferences) -> bool {
        self.servers_support(prefs) == opencode::ServersSupport::Usable
    }

    fn can_open_section(&self, prefs: &Preferences, section: Section) -> bool {
        match section {
            Section::Servers => self.servers_usable(prefs),
            Section::Stats => super::stats::supported(prefs),
            Section::ConfigFiles => {
                self.host_support.config_files(prefs)
                    || self.config_files.dirty()
                    || (self.section == Section::ConfigFiles
                        && prefs.backend.is_some()
                        && !self.host_support.config_files_unsupported(prefs))
            }
            _ => true,
        }
    }

    fn request_close(&mut self, tx: &mut rune::Tx) {
        if self.config_files.busy()
            || self.memory_editor.busy()
            || self.sidecars.busy()
            || self.shared.borrow().memory.has_pending_entry_write()
        {
            if self
                .close_request
                .as_ref()
                .is_some_and(|request| request.close_main_after.get().is_some())
            {
                self.cancel_close_main();
            }
            return;
        }
        {
            let mut prefs = self.shared.borrow_mut();
            self.general.settle_save(&mut prefs);
            if self.general.busy(&prefs) {
                self.after_palette_save = Some((prefs.binding_epoch(), AfterPaletteSave::Close));
                return;
            }
        }
        self.info.close();
        {
            let mut prefs = self.shared.borrow_mut();
            prefs.hide_opencode();
            prefs.show_environment(false);
            prefs.show_speech(false);
        }
        self.logging.close();
        self.remote.close();
        self.missions.close();
        self.speech.close();
        self.providers.suspend();
        self.servers.close();
        self.sidecars.close();
        if self.config_files.dirty() {
            self.confirm_close = Some(CloseConfirm::ConfigFiles);
        } else if self.general.dirty() {
            self.confirm_close = Some(CloseConfirm::Palette);
        } else if self.memory_editor.has_unsaved() {
            self.confirm_close = Some(CloseConfirm::Memory);
        } else {
            self.closing = true;
            self.opencode.close();
            use crate::platform::automation::{SETTINGS_WINDOW_ID, close_secondary};
            close_secondary(SETTINGS_WINDOW_ID);
            tx.close_window();
        }
    }

    pub(super) fn cancel_close_main(&self) {
        if let Some(request) = &self.close_request {
            request.close_main_after.take();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            crate::platform::close_reason::clear();
            crate::platform::updater::cancel_pending_install();
        }
    }

    pub(super) fn sync_close_guard(&self, prefs: &Preferences) {
        if let Some(request) = &self.close_request {
            let guarded = !self.closing
                && (self.memory_editor.has_unsaved()
                    || self.memory_editor.busy()
                    || prefs.memory.has_pending_entry_write()
                    || self.config_files.dirty()
                    || self.config_files.has_unconfirmed_write()
                    || self.providers.visibility_pending()
                    || self.sidecars.busy()
                    || self.general.dirty()
                    || self.general.busy(prefs));
            request.guard_close.set(guarded);
        }
    }

    fn retain_editor_on_native_close(&mut self) -> bool {
        let palette_saving = {
            let mut prefs = self.shared.borrow_mut();
            self.general.settle_save(&mut prefs);
            self.general.busy(&prefs)
        };
        if (!self.memory_editor.has_unsaved()
            && !self.memory_editor.busy()
            && !self.config_files.dirty()
            && !self.config_files.busy()
            && !self.sidecars.busy()
            && !self.general.dirty()
            && !palette_saving)
            || self.token.as_ref().is_some_and(|token| token.get())
        {
            return false;
        }
        let Some(request) = &self.close_request else {
            return false;
        };
        if self.memory_editor.has_unsaved() || self.memory_editor.busy() {
            *request.reopen.borrow_mut() = Some(std::mem::take(self.memory_editor.as_mut()));
        }
        if self.sidecars.busy() {
            *request.sidecars_reopen.borrow_mut() = Some(std::mem::take(&mut self.sidecars));
        }
        if self.providers.visibility_pending() {
            self.providers.suspend();
            *request.visibility_reopen.borrow_mut() = Some(std::mem::take(&mut self.providers));
        }
        if self.config_files.dirty() || self.config_files.has_unconfirmed_write() {
            self.config_files.suspend();
            *request.config_reopen.borrow_mut() = Some(std::mem::take(self.config_files.as_mut()));
        }
        if self.general.dirty() || palette_saving {
            *request.palette_reopen.borrow_mut() = Some(std::mem::take(self.general.as_mut()));
        }
        let mut prefs = self.shared.borrow_mut();
        prefs.window_wake = None;
        if let Some(wake) = &prefs.main_wake {
            wake();
        }
        true
    }

    pub(super) fn close(&mut self, warn: impl FnOnce(&'static str)) {
        self.missions.close();
        self.speech.close();
        self.providers.suspend();
        self.servers.close();
        self.sidecars.close();
        {
            let mut prefs = self.shared.borrow_mut();
            prefs.set_palette_preview(None);
            prefs.window_wake = None;
            prefs.hide_opencode();
            prefs.show_environment(false);
            prefs.show_speech(false);
            prefs.show_sidecars(false);
            prefs.memory.show(false);
            self.providers.prepare_visibility_close(&mut prefs);
            prefs.open_section = None;
        }
        if !self.token.take().is_some_and(|token| token.get())
            || self.shared.borrow().closing_visibility.is_some()
        {
            super::settle_close(
                &self.shared,
                self.config_files.has_unconfirmed_write(),
                warn,
            );
        }
        let mut prefs = self.shared.borrow_mut();
        prefs.closing_visibility = None;
        prefs.provider_target = None;
    }
}

#[cfg(target_os = "windows")]
fn with_native_caption(frame: El, cx: &mut Cx<Window>, prefs: &Preferences) -> El {
    let locale = prefs.locale().unwrap_or_else(crate::strings::locale);
    match chrome::caption::bar(
        cx,
        locale,
        t("settings.title"),
        [
            t("window.controls.minimize"),
            t("window.controls.maximize"),
            t("window.controls.close"),
        ],
        Window::request_close,
    ) {
        Some(caption) => chrome::with_caption(caption, frame),
        None => frame,
    }
}

pub(super) fn view(s: &Window, cx: &mut Cx<Window>) -> El {
    s.general.commit_palette(&s.shared, cx.system_dark());
    let prefs = s.shared.borrow();
    rune_theme_codenomad::shell::apply_zoom(cx, prefs.ui_zoom());
    s.sync_close_guard(&prefs);
    let system_dark = cx.system_dark();
    let system_more = cx.system_increased_contrast();
    if prefs.awaiting_appearance() {
        let frame = rune::el().key("preferences-bootstrap");
        #[cfg(target_os = "windows")]
        let frame = render_with(cx, &prefs, system_more, false, |cx| {
            with_native_caption(frame, cx, &prefs)
        });
        return frame;
    }
    s.general
        .close_palette_on_slot_change(prefs.dark(system_dark));
    render_with(cx, &prefs, system_more, true, |cx| {
        let section = s.section.label();
        let touch = cx.touch_controls();
        let narrow = s.is_narrow();
        let nav_items: Vec<_> = Section::ORDER
            .into_iter()
            .filter(|&item| match item {
                Section::Servers => s.can_open_section(&prefs, Section::Servers),
                Section::Stats => super::stats::supported(&prefs),
                Section::ConfigFiles => s.can_open_section(&prefs, Section::ConfigFiles),
                _ => true,
            })
            .map(|item| (item.nav_key(), item.label(), s.section == item))
            .collect();
        let mut layers = Vec::new();
        let initial_connecting = s.is_initial_connecting(&prefs);
        let (key, status, controls) = {
            let status = if initial_connecting {
                rune_theme_codenomad::loading::status(t("rune.loading"))
            } else if prefs.can_reopen_home_auth() {
                let mut notice = col()
                    .full_width()
                    .separate(rune_theme_codenomad::Space::Xs)
                    .child(rune_theme_codenomad::feedback::inline_error(t(
                        "authRecovery.title",
                    )));
                if let Some(origin) = prefs.backend.as_ref().map(|b| b.base.trim_end_matches('/'))
                    && !origin.is_empty()
                {
                    notice = notice.child(text(origin).wrap().key("settings-reopen-home-origin"));
                }
                layout::action_row().child(notice).child(
                    layout::button(t("authRecovery.signIn"), false, |s: &mut Window| {
                        s.shared.borrow_mut().request_home_auth_reopen();
                    })
                    .key("settings-reopen-home-auth"),
                )
            } else if let Some(error) = match s.section {
                Section::General => prefs.general_error(),
                Section::Conversation => prefs.transcript_error(),
                _ => None,
            }
            .or_else(|| {
                (prefs.backend.is_none() && prefs.saved(Owner::Config).is_none())
                    .then_some("rune.connect_error")
            }) {
                layout::action_row()
                    .child(rune_theme_codenomad::feedback::inline_error(t(error)))
                    .child(layout::button(
                        t("sessionList.loadError.retry"),
                        !prefs.can_retry(),
                        |s: &mut Window| match s.section {
                            Section::Conversation => s.shared.borrow_mut().retry_transcript(),
                            _ => s.shared.borrow_mut().retry_general(),
                        },
                    ))
            } else if prefs.saved(Owner::Config).is_none() {
                rune_theme_codenomad::loading::status(t("rune.loading"))
            } else {
                rune::el()
            };
            let stacked = if s.section == Section::SideCars {
                chrome::is_legacy_stacked(s.narrow.width())
            } else {
                chrome::is_stacked(s.narrow.width())
            };
            let (key, controls) = chrome::with_stacked(stacked, || match s.section {
                Section::Shortcuts => (
                    "hotkeys",
                    super::shortcuts::editor::view(
                        &s.shared,
                        &s.shortcut_filter,
                        |s: &mut Window| &mut *s.shortcut_filter,
                        s.recording_shortcut,
                        &s.shortcut_capture,
                        |s| {
                            (s.section == Section::Shortcuts
                                && !s.closing
                                && s.confirm_close.is_none())
                            .then_some((&mut s.recording_shortcut, &mut s.shortcut_capture))
                        },
                    ),
                ),
                Section::OpenCode => {
                    let wake = prefs.window_wake.clone();
                    let servers_support = s.servers_support(&prefs);
                    let selector = opencode::server_selector_view(
                        &s.opencode,
                        &prefs,
                        servers_support,
                        &s.shared,
                        &mut layers,
                        |s: &mut Window| &mut *s.opencode,
                    );
                    let mut body = col().full_width().children(selector);
                    if s.opencode.is_local() {
                        let logs_action = if s.host_support.is_local(&prefs) {
                            opencode::logs_action_view(
                                &s.opencode,
                                &prefs,
                                &s.shared,
                                wake.clone(),
                                &mut layers,
                                |s: &mut Window| &mut *s.opencode,
                            )
                        } else {
                            rune::el()
                        };
                        body = body
                            .child(opencode::view(
                                &s.opencode,
                                &prefs,
                                Window::start_opencode_install,
                                |s: &mut Window| s.check_opencode(Some(true)),
                                |s| &mut *s.opencode,
                            ))
                            .child(opencode::executable_view(
                                &s.opencode,
                                &prefs,
                                &s.shared,
                                wake.clone(),
                                |s: &mut Window| &mut *s.opencode,
                            ))
                            .child(opencode::login_start_view(
                                &s.opencode,
                                &prefs,
                                &s.shared,
                                wake,
                                |s: &mut Window| &mut *s.opencode,
                            ))
                            .child(s.logging.view(
                                &s.shared,
                                &mut layers,
                                logs_action,
                                |s: &mut Window| &mut *s.logging,
                            ));
                    } else if s.opencode.remote_ready() {
                        let logs_action = opencode::logs_action_view(
                            &s.opencode,
                            &prefs,
                            &s.shared,
                            wake.clone(),
                            &mut layers,
                            |s: &mut Window| &mut *s.opencode,
                        );
                        body = body
                            .child(opencode::view(
                                &s.opencode,
                                &prefs,
                                Window::start_opencode_install,
                                |s: &mut Window| s.check_opencode(Some(true)),
                                |s| &mut *s.opencode,
                            ))
                            .child(opencode::login_start_view(
                                &s.opencode,
                                &prefs,
                                &s.shared,
                                wake,
                                |s: &mut Window| &mut *s.opencode,
                            ))
                            .child(chrome::card(logs_action));
                    } else {
                        body = body.child(opencode::remote_status_view(
                            &s.opencode,
                            &prefs,
                            |s: &mut Window| &mut *s.opencode,
                        ));
                    }
                    ("opencode", body)
                }
                Section::Conversation => {
                    if !prefs.transcript_ready() {
                        s.transcript_picker.set(None);
                    }
                    (
                        "conversation",
                        super::conversation::content(
                            &prefs,
                            s.transcript_picker.get(),
                            cx.window_layout_with("transcript-presets", |rect| {
                                chrome::preset_columns(rect[2])
                            })
                            .unwrap_or_else(|| chrome::preset_columns(s.narrow.width())),
                            &mut layers,
                            |s: &mut Window, row| s.transcript_picker.set(row),
                            |s: &mut Window, row, mode| {
                                s.shared.borrow_mut().set_transcript(row, mode)
                            },
                        ),
                    )
                }
                Section::General => (
                    "general",
                    general::view(s, cx, &prefs, system_dark, system_more, &mut layers),
                ),
                Section::Notifications => (
                    "notifications",
                    notification_settings::view(
                        &s.shared,
                        s.notification_permission.value,
                        s.notification_info,
                        (!touch).then_some(&s.notification_sweep),
                        |s: &mut Window, dest| {
                            s.notification_info =
                                (s.notification_info != Some(dest)).then_some(dest);
                        },
                        |s: &mut Window| {
                            let wake = s.shared.borrow().window_wake.clone();
                            s.notification_permission.request(wake.as_ref());
                        },
                    ),
                ),
                Section::Voice => (
                    "voice",
                    s.speech.view(
                        &s.shared,
                        !s.closing && s.confirm_close.is_none(),
                        &mut layers,
                        |s: &mut Window| &mut *s.speech,
                    ),
                ),
                Section::Providers => (
                    "providers",
                    providers::view(
                        s,
                        prefs.can_retry()
                            && prefs
                                .provider_target
                                .as_ref()
                                .is_some_and(providers::Target::online),
                        &mut layers,
                    ),
                ),
                Section::Missions => (
                    "missions",
                    s.missions.view(
                        &s.shared,
                        !s.closing && s.confirm_close.is_none(),
                        &mut layers,
                        |s: &mut Window| {
                            (s.section == Section::Missions
                                && !s.closing
                                && s.confirm_close.is_none())
                            .then_some(&mut *s.missions)
                        },
                    ),
                ),
                Section::Servers => (
                    "servers",
                    s.servers.view(
                        &s.shared,
                        s.servers_usable(&prefs),
                        s.host_support.servers_manageable(&prefs),
                        s.host_support.secret_entry_allowed(&prefs),
                        s.host_support.saved_profile_open(&prefs),
                        s.section == Section::Servers && !s.closing && s.confirm_close.is_none(),
                        &mut layers,
                        |s: &mut Window| &mut *s.servers,
                    ),
                ),
                Section::Stats => (
                    "stats",
                    super::stats::view(cx, &s.stats, &mut layers, |s: &mut Window| {
                        (s.section == Section::Stats && !s.closing && s.confirm_close.is_none())
                            .then_some(&mut *s.stats)
                    }),
                ),
                Section::SideCars => (
                    "sidecars",
                    chrome::with_legacy_scale(|| {
                        s.sidecars.target_view(
                            &s.shared,
                            s.servers_support(&prefs),
                            &mut layers,
                            s.host_support.is_local(&prefs),
                            s.host_support.sidecars_allowed(&prefs),
                            |s: &mut Window| &mut *s.sidecars,
                        )
                    }),
                ),
                Section::Remote => (
                    "remote",
                    s.remote.view_with_servers(
                        &s.shared,
                        s.servers_support(&prefs),
                        &mut layers,
                        |s: &mut Window| {
                            (s.section == Section::Remote
                                && !s.closing
                                && s.confirm_close.is_none())
                            .then_some(&mut *s.remote)
                        },
                        |s: &mut Window| &mut *s.remote,
                    ),
                ),
                Section::ConfigFiles => (
                    "config-files",
                    if s.host_support.config_files(&prefs) {
                        s.config_files.view_with_servers(
                            s.servers_support(&prefs),
                            &mut layers,
                            &s.shared,
                            |s: &mut Window| &mut *s.config_files,
                        )
                    } else if initial_connecting {
                        rune_theme_codenomad::loading::status(t("rune.loading"))
                    } else if prefs.transport_lost()
                        || !prefs.can_retry()
                        || prefs
                            .backend
                            .as_ref()
                            .is_some_and(|b| !super::ServerOwner::backend_verified(b))
                    {
                        col()
                            .full_width()
                            .child(
                                layout::action_row()
                                    .child(rune_theme_codenomad::feedback::inline_error(t(
                                        "rune.connect_error",
                                    )))
                                    .child(layout::button(
                                        t("sessionList.loadError.retry"),
                                        !prefs.can_retry(),
                                        |s: &mut Window| {
                                            s.shared.borrow_mut().retry_general();
                                            s.host_support.retry();
                                        },
                                    )),
                            )
                            .children(s.config_files.has_editor().then(|| {
                                s.config_files
                                    .view(&mut layers, &s.shared, |s: &mut Window| {
                                        &mut *s.config_files
                                    })
                            }))
                    } else if s.host_support.config_files_failed(&prefs) {
                        layout::action_row()
                            .child(rune_theme_codenomad::feedback::inline_error(t(
                                "rune.connect_error",
                            )))
                            .child(layout::button(
                                t("sessionList.loadError.retry"),
                                false,
                                |s: &mut Window| s.host_support.retry(),
                            ))
                    } else if s.host_support.config_files_unsupported(&prefs) {
                        rune_theme_codenomad::feedback::inline_error(t(
                            "settings.configFiles.errors.loadList",
                        ))
                    } else {
                        rune_theme_codenomad::loading::status(t("rune.loading"))
                    },
                ),
                Section::Advanced => (
                    "advanced",
                    col()
                        .full_width()
                        .child(super::advanced::view(
                            &prefs,
                            true,
                            s.advanced_help,
                            |s: &mut Window, choice| {
                                s.advanced_help =
                                    (s.advanced_help != Some(choice)).then_some(choice);
                            },
                            |s: &mut Window, toggle, checked| {
                                s.shared.borrow_mut().set_advanced_toggle(toggle, checked);
                            },
                            |s: &mut Window| s.shared.borrow_mut().retry_advanced(),
                        ))
                        .child(
                            s.environment
                                .view(&prefs, &s.shared, |s: &mut Window| &mut *s.environment),
                        ),
                ),
                Section::Info => (
                    "info",
                    s.info.view_with_servers(
                        &s.shared,
                        s.servers_support(&prefs),
                        &mut layers,
                        |s: &mut Window| {
                            (s.section == Section::Info && s.confirm_close.is_none() && !s.closing)
                                .then_some(&mut *s.info)
                        },
                        |s: &mut Window| &mut *s.info,
                        Some(|s: &mut Window| {
                            if s.section == Section::Info && s.confirm_close.is_none() && !s.closing
                            {
                                s.info.close();
                                s.section = Section::Remote;
                            }
                        }),
                    ),
                ),
            });
            (key, status, controls)
        };
        if let Some(editor) = prefs.memory.editor_view(
            &s.memory_editor,
            |s: &mut Window| &mut *s.memory_editor,
            |s: &mut Window, action| {
                super::memory::review_action(&mut s.shared.borrow_mut(), action)
            },
        ) {
            layers.push(editor);
        }
        let palette_saving = s.general.busy(&prefs);
        let active_confirm_close = match s.confirm_close {
            Some(CloseConfirm::ConfigFiles) if s.config_files.dirty() => {
                Some(CloseConfirm::ConfigFiles)
            }
            Some(CloseConfirm::Palette) if s.general.dirty() && !palette_saving => {
                Some(CloseConfirm::Palette)
            }
            Some(CloseConfirm::Memory)
                if s.memory_editor.has_unsaved() && !s.memory_editor.busy() =>
            {
                Some(CloseConfirm::Memory)
            }
            _ => None,
        };
        if active_confirm_close == Some(CloseConfirm::ConfigFiles) {
            layers.push(super::config_files::confirm_discard(
                |s: &mut Window, accept, tx| {
                    s.confirm_close = None;
                    if accept {
                        s.config_files.discard_draft();
                        s.request_close(tx);
                    } else {
                        s.cancel_close_main();
                    }
                },
            ));
        } else if active_confirm_close == Some(CloseConfirm::Palette) {
            layers.push(super::config_files::confirm_discard(
                |s: &mut Window, accept, tx| {
                    s.confirm_close = None;
                    if accept {
                        let mut prefs = s.shared.borrow_mut();
                        s.general.discard_draft(&mut prefs);
                        drop(prefs);
                        s.request_close(tx);
                    } else {
                        s.cancel_close_main();
                    }
                },
            ));
        } else if active_confirm_close == Some(CloseConfirm::Memory) {
            layers.push(layout::confirmation_danger(
                t("settings.memory.discard"),
                t("settings.memory.cancel"),
                t("settings.memory.discardConfirm"),
                |s: &mut Window, accept, tx| {
                    s.confirm_close = None;
                    if accept {
                        s.memory_editor = Default::default();
                        s.request_close(tx);
                    } else {
                        s.cancel_close_main();
                    }
                },
            ));
        } else if let Some(next_section) = s.pending_section.filter(|&next| {
            s.general.dirty() && !palette_saving && s.can_open_section(&prefs, next)
        }) {
            layers.push(super::config_files::confirm_discard(
                move |s: &mut Window, accept, _tx| {
                    s.pending_section = None;
                    if accept && !s.config_files.busy() {
                        let mut prefs = s.shared.borrow_mut();
                        if !s.general.busy(&prefs) && s.can_open_section(&prefs, next_section) {
                            s.general.discard_draft(&mut prefs);
                            drop(prefs);
                            s.switch_section(next_section);
                        }
                    }
                },
            ));
        }
        let frame = if narrow {
            let bar = chrome::compact_bar(
                t("settings.navigationAriaLabel"),
                s.section.nav_key(),
                section,
                s.narrow.picker_open(),
                nav_items,
                t("settings.close"),
                touch,
                &mut layers,
                |s: &mut Window, tx| s.narrow.toggle_picker(tx),
                |s: &mut Window, tx| {
                    s.narrow.close_picker_focus(tx);
                },
                |s: &mut Window, key, tx| s.select_nav_section(key, Some(tx)),
                Window::request_close,
            );
            chrome::narrow_frame(chrome::narrow_pane(key, bar, [status, controls]), layers)
        } else {
            let nav = chrome::nav(
                t("settings.title"),
                t("settings.navigationAriaLabel"),
                nav_items,
                |s: &mut Window, key| s.select_nav_section(key, None),
            );
            let pane = if s.section == Section::SideCars {
                chrome::with_legacy_scale(|| chrome::pane(key, section, [status, controls]))
            } else {
                chrome::pane(key, section, [status, controls])
            };
            chrome::frame(nav, pane, layers)
        }
        .key("preferences-frame")
        .on_layout_tx(|s: &mut Window, [_, _, width, _], tx| s.measure_viewport(width, tx));
        #[cfg(target_os = "windows")]
        let frame = with_native_caption(frame, cx, &prefs);
        // On Android this window is a page of the phone's one window: clear of its bars and
        // keyboard, as the shell is.
        #[cfg(mobile)]
        let frame = layout::safe_area(cx, frame);
        frame.on_window_focus(|s: &mut Window, focused, _| {
            if !focused {
                s.recording_shortcut = false;
            } else {
                codenomad_client::stream::probe_stale();
                if s.section == Section::OpenCode {
                    s.check_opencode(Some(false));
                } else if s.section == Section::General {
                    s.shared.borrow_mut().memory.invalidate();
                }
            }
        })
    })
}
