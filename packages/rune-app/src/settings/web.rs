use super::{
    Preferences, info, notification_settings, opencode,
    providers::{self, Catalog, Target},
    remote,
    responsive::{NarrowState, Section, resolve_requested_section},
};
#[cfg(target_arch = "wasm32")]
use crate::platform;
use crate::{State, screen, strings::t};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space,
    layout::{self, Layout},
    settings as chrome,
    window_control::{CloseKind, close_button},
};
use std::cell::RefCell;
#[cfg(target_arch = "wasm32")]
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterPaletteSave {
    Close,
    Section(Section),
}

#[derive(Default)]
pub(super) struct Panel {
    pub(super) shown: bool,
    pub(super) section: Section,
    pub(super) narrow: NarrowState,
    pub(super) deferred_open: Option<Section>,
    pub(super) pending_section: Option<Section>,
    after_palette_save: Option<(u64, AfterPaletteSave)>,
    pub(super) general: super::general::Controls,
    behavior: super::behavior::General,
    memory_help: super::ExternalLink,
    memory_editor: super::memory::editor::Editor,
    transcript_picker: Option<super::TranscriptRow>,
    announced_transcript_error: Option<&'static str>,
    catalog: Catalog,
    missions: super::missions::Missions,
    pub(super) speech: super::speech::Speech,
    servers: super::servers::Servers,
    sidecars: super::sidecars::SideCarsSection,
    scope: super::host_support::HostSupport,
    pub(super) config_files: super::config_files::Editor,
    environment: super::advanced::environment::Editor,
    advanced_help: Option<super::advanced::Toggle>,
    notification_info: Option<super::notification_routing::Destination>,
    notification_sweep: notification_settings::RoutingSweep,
    pub(super) confirm_config_close: bool,
    pub(super) confirm_palette_close: bool,
    confirm_memory_close: bool,
    pub(super) save_warning: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) closing_drain: Option<super::preferences::CloseDrain>,
    #[cfg(target_arch = "wasm32")]
    closing_visibility: bool,
    stats: super::stats::Dashboard,
    opencode: opencode::Status,
    logging: opencode::logging::Logging,
    remote: remote::Remote,
    #[cfg(test)]
    pub(super) browser_host_gate: bool,
    info: info::Info,
    recording_shortcut: bool,
    shortcut_capture: super::shortcuts::editor::Capture,
    shortcut_filter: rune::TextEdit,
    #[cfg(target_arch = "wasm32")]
    notification_permission: Rc<Cell<PermissionRequest>>,
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum PermissionRequest {
    Idle,
    Pending,
    Finished(bool),
    Refused,
}

#[cfg(target_arch = "wasm32")]
impl Default for PermissionRequest {
    fn default() -> Self {
        Self::Idle
    }
}

pub(super) fn pairing_required(s: &State) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        platform::pairing::required(s)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        s.screen
            .launcher()
            .is_some_and(|launcher| launcher.authentication_required)
    }
}

impl Panel {
    pub(super) fn commit_palette(
        &self,
        shared: &RefCell<Preferences>,
        system_dark: bool,
        paired: bool,
    ) {
        if self.shown && self.section == Section::General && paired {
            self.general.commit_palette(shared, system_dark);
        } else {
            self.general.discard_palette();
            if !self.shown || !paired {
                shared.borrow_mut().set_palette_preview(None);
            }
        }
    }

    pub(super) fn poll_window_actions(
        &mut self,
        prefs: &Preferences,
        filters_open: bool,
        paired: bool,
        tx: &mut rune::Tx,
    ) -> bool {
        #[cfg(mobile)]
        let apk_changed = paired
            && self.shown
            && !self.is_closing()
            && !self.save_warning
            && self.section == Section::Info
            && self.info.poll_apk_open(prefs, tx, |s: &mut State| {
                let panel = &mut s.settings.web;
                (panel.shown
                    && !panel.is_closing()
                    && !panel.save_warning
                    && panel.section == Section::Info)
                    .then_some(&mut panel.info)
            });
        #[cfg(not(mobile))]
        let apk_changed = false;
        if paired && self.shown && self.section == Section::Info {
            self.info.announce(prefs, tx);
        }
        let transcript_error = ((self.shown && self.section == Section::Conversation)
            || filters_open)
            .then(|| prefs.transcript_connection_error())
            .flatten();
        if transcript_error != self.announced_transcript_error {
            self.announced_transcript_error = transcript_error;
            if let Some(error) = transcript_error {
                let locale = prefs.locale().unwrap_or_else(crate::strings::locale);
                crate::strings::with_locale(locale, || layout::announce_alert(tx, t(error)));
            }
        }
        apk_changed
            | (self.shown
                && self.section == Section::Shortcuts
                && self
                    .shortcut_capture
                    .poll(&mut self.recording_shortcut, prefs, tx))
    }

    pub fn poll_stats(
        &mut self,
        prefs: &mut Preferences,
        wake: &rune::Waker,
        paired: bool,
        now: f64,
        tx: &mut rune::Tx,
    ) -> bool {
        let leave = self.section == Section::Stats && !super::stats::supported(prefs);
        if leave {
            self.section = Section::General;
            prefs.show_memory(self.shown && paired);
        }
        self.catalog.observe_visibility(prefs);
        let target = prefs.provider_target.as_ref().filter(|_| prefs.can_retry());
        let stats_changed = self.stats.poll(
            target,
            self.shown && paired && self.section == Section::Stats,
            wake,
            now,
            tx,
        );
        let active = self.shown && paired && !self.is_closing();
        let providers_changed = if active && self.section == Section::Providers {
            let changed = self.catalog.poll(
                target,
                now,
                Some(wake),
                tx,
                document_visible(),
                |s: &mut State| &mut s.settings.web.catalog,
            );
            changed | (!self.websearch_key_allowed(prefs) && self.catalog.cancel_websearch_key())
        } else {
            self.catalog
                .poll_hidden(target.filter(|_| active), Some(wake))
        };
        let leave_servers = self.section == Section::Servers
            && (!prefs.multi_backend() || self.scope.servers_unsupported(prefs));
        if leave_servers {
            self.servers.close();
            self.section = Section::General;
            prefs.show_memory(self.shown && paired);
        }
        let servers_changed = self.servers.poll(
            prefs,
            self.shown && paired && self.section == Section::Servers,
        ) | leave_servers;
        let support = self.servers_support(prefs);
        let sidecars_changed = self.sidecars.poll_target(
            prefs,
            support,
            self.shown && paired && self.section == Section::SideCars,
        );
        stats_changed | providers_changed | servers_changed | sidecars_changed | leave
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    pub(super) fn sidecars_allowed(&self, prefs: &Preferences) -> bool {
        self.scope.sidecars_allowed(prefs)
    }

    pub(super) fn take_sidecar_hidden_failure(&mut self) -> Option<String> {
        self.sidecars.take_hidden_failure()
    }

    pub(super) fn is_closing(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.closing_drain.is_some()
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.closing_visibility
        }
    }

    #[cfg(mobile)]
    pub(super) fn has_unresolved_writes(&self, prefs: &Preferences) -> bool {
        self.sidecars.busy()
            || prefs.sidecars.has_unconfirmed()
            || prefs.managed_sidecars().has_unconfirmed()
            || !prefs.parked_sidecar_writes.is_empty()
            || self.memory_editor.busy()
            || self.config_files.busy()
            || self.config_files.has_unconfirmed_write()
            || self.general.busy(prefs)
            || self.catalog.has_unresolved_writes()
            || self.servers.has_unresolved_write()
            || self.opencode.has_unresolved_writes()
            || self.speech.has_unresolved_write()
            || self.remote.has_unresolved_write()
    }

    pub fn poll(&mut self, prefs: &mut Preferences, wake: &rune::Waker, paired: bool) -> bool {
        let mut picker_closed = false;
        #[cfg(not(target_arch = "wasm32"))]
        let mut drain_settled = false;
        #[cfg(target_arch = "wasm32")]
        let drain_settled = if self.closing_visibility {
            let changed = prefs.poll_closing_visibility();
            if !prefs.visibility_draining() {
                self.closing_visibility = false;
                request_close_panel(self, prefs);
                true
            } else {
                changed
            }
        } else {
            false
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(mut drain) = self.closing_drain.take() {
            let (still_draining, drain_changed) = prefs.step_close_drain(&mut drain);
            drain_settled |= drain_changed;
            if still_draining {
                self.closing_drain = Some(drain);
            } else if self.config_files.busy()
                || self.memory_editor.busy()
                || self.sidecars.busy()
                || self.general.busy(prefs)
                || prefs.memory.has_pending_entry_write()
                || self.config_files.dirty()
                || self.general.dirty()
                || self.memory_editor.has_unsaved()
            {
                // Recheck dirty/busy guards before clearing drafts.
                request_close_panel(self, prefs);
            } else if prefs.has_unconfirmed_writes()
                || prefs.sidecar_warning_pending()
                || self.config_files.has_unconfirmed_write()
            {
                self.save_warning = true;
            } else {
                close_panel(self, prefs);
            }
        }
        if !paired {
            self.general.close();
            self.behavior.close();
            if self.section == Section::OpenCode {
                prefs.hide_opencode();
                self.opencode.suspend();
            }
            picker_closed = self.transcript_picker.take().is_some();
        } else if !prefs.transcript_ready() {
            picker_closed = self.transcript_picker.take().is_some();
        }
        let scope_changed = self.poll_scope(prefs, wake, paired);
        let environment = self.environment.poll(
            prefs,
            self.shown && paired && self.section == Section::Advanced,
        );
        let opencode = if self.shown && paired && self.section == Section::OpenCode {
            if self.opencode_ready(prefs) {
                let servers_support = self.servers_support(prefs);
                prefs.show_opencode()
                    | self
                        .opencode
                        .step_with_servers(prefs, servers_support, wake)
            } else {
                #[cfg(target_arch = "wasm32")]
                {
                    self.opencode.suspend_in_flight(prefs)
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    false
                }
            }
        } else {
            false
        };
        let editor = prefs
            .memory
            .poll_editor(prefs.backend.as_ref(), &mut self.memory_editor);
        let missions = self.missions.poll(
            prefs,
            wake,
            self.shown && paired && self.section == Section::Missions,
        );
        let speech = if paired {
            self.speech
                .poll(prefs, wake, self.shown && self.section == Section::Voice)
        } else {
            self.speech.suspend_for_auth();
            false
        };
        let mut palette_settled = self.general.settle_save(prefs);
        if !self.general.dirty() {
            if self.confirm_palette_close || self.pending_section.is_some() {
                self.confirm_palette_close = false;
                self.pending_section = None;
                palette_settled = true;
            }
        } else if self
            .pending_section
            .is_some_and(|next| !self.can_open_section(prefs, next))
        {
            self.pending_section = None;
            palette_settled = true;
        }
        if self.confirm_config_close && !self.config_files.dirty() {
            self.confirm_config_close = false;
            palette_settled = true;
        }
        if self.confirm_memory_close && !self.memory_editor.has_unsaved() {
            self.confirm_memory_close = false;
            palette_settled = true;
        }
        if let Some((epoch, _)) = self.after_palette_save
            && epoch != prefs.binding_epoch()
        {
            self.after_palette_save = None;
            palette_settled = true;
        }
        if !self.general.busy(prefs)
            && let Some((epoch, after)) = self.after_palette_save.take()
            && epoch == prefs.binding_epoch()
            && !self.general.dirty()
            && !prefs.palette_save_failed()
        {
            match after {
                AfterPaletteSave::Close => {
                    request_close_panel(self, prefs);
                    palette_settled = true;
                }
                AfterPaletteSave::Section(section) => {
                    if self.can_open_section(prefs, section) {
                        apply_web_section(self, prefs, section);
                        self.narrow.close_picker();
                        palette_settled = true;
                    }
                }
            }
        }
        picker_closed
            | drain_settled
            | editor
            | palette_settled
            | scope_changed
            | environment
            | opencode
            | missions
            | speech
            | self.poll_notification_permission()
            | (self.shown && paired && self.section == Section::Info && self.info.poll(prefs, wake))
            | (self.shown
                && paired
                && self.section == Section::Remote
                && self.remote_ready(prefs)
                && self.remote.poll(prefs, wake))
    }

    fn poll_notification_permission(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            let PermissionRequest::Finished(granted) = self.notification_permission.get() else {
                return false;
            };
            self.notification_permission.set(if granted {
                PermissionRequest::Idle
            } else {
                PermissionRequest::Refused
            });
            self.shown && self.section == Section::Notifications
        }
        #[cfg(not(target_arch = "wasm32"))]
        false
    }

    fn poll_scope(&mut self, prefs: &mut Preferences, wake: &rune::Waker, paired: bool) -> bool {
        let shown = self.shown && paired;
        let mut changed = self.scope.poll(prefs, wake, shown);
        if shown && let Some(requested) = self.deferred_open {
            if self.can_open_section(prefs, requested) {
                if !self.config_files.busy() && !self.memory_editor.busy() {
                    self.deferred_open = None;
                    if requested != self.section {
                        if self.general.busy(prefs) {
                            self.after_palette_save =
                                Some((prefs.binding_epoch(), AfterPaletteSave::Section(requested)));
                        } else if self.general.dirty() {
                            self.pending_section = Some(requested);
                        } else {
                            apply_web_section(self, prefs, requested);
                        }
                    }
                    self.narrow.close_picker();
                    changed = true;
                }
            } else if self.scope.local_unsupported(prefs)
                || self.scope.local_failed(prefs)
                || prefs.backend.is_none()
            {
                self.deferred_open = None;
            }
        }
        #[cfg(target_arch = "wasm32")]
        if (self.section == Section::OpenCode
            && (self.scope.local_unsupported(prefs) || prefs.backend.is_none()))
            || (self.section == Section::Remote && !self.can_open_section(prefs, Section::Remote))
        {
            prefs.hide_opencode();
            self.logging.close();
            self.remote.close();
            self.opencode = opencode::Status::default();
            self.section = Section::General;
            prefs.show_memory(true);
            changed = true;
        }
        let capable = self.scope.config_files(prefs);
        changed |= self.config_files.poll(
            prefs,
            wake,
            shown && capable && self.section == Section::ConfigFiles,
        );
        if self.section == Section::ConfigFiles
            && (self.scope.config_files_unsupported(prefs) || prefs.backend.is_none())
            && !self.config_files.dirty()
        {
            self.section = Section::General;
            prefs.show_memory(true);
            changed = true;
        }
        changed
    }

    fn local(&self, prefs: &Preferences) -> bool {
        self.scope.local(prefs)
    }

    fn servers_support(&self, prefs: &Preferences) -> opencode::ServersSupport {
        if !prefs.multi_backend() {
            opencode::ServersSupport::Unsupported
        } else if self.scope.servers_usable(prefs) {
            opencode::ServersSupport::Usable
        } else if self.scope.servers_unsupported(prefs) {
            opencode::ServersSupport::Unsupported
        } else {
            opencode::ServersSupport::Pending
        }
    }

    fn opencode_ready(&self, prefs: &Preferences) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            self.local(prefs)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = prefs;
            true
        }
    }

    fn remote_ready(&self, prefs: &Preferences) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            self.local(prefs)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            #[cfg(test)]
            if self.browser_host_gate {
                return self.local(prefs);
            }
            let _ = prefs;
            true
        }
    }

    fn websearch_key_allowed(&self, prefs: &Preferences) -> bool {
        self.shown
            && self.section == Section::Providers
            && self.scope.secret_entry_allowed(prefs)
            && prefs.provider_target.as_ref().is_some_and(|target| {
                target.online() && self.catalog.websearch_target_current(target)
            })
    }

    fn can_open_section(&self, prefs: &Preferences, section: Section) -> bool {
        match section {
            Section::Servers => prefs.multi_backend() && self.scope.servers_usable(prefs),
            Section::Stats => super::stats::supported(prefs),
            Section::OpenCode => {
                self.opencode_ready(prefs)
                    || (self.section == section
                        && prefs.backend.is_some()
                        && !self.scope.local_unsupported(prefs))
            }
            Section::Remote => {
                self.remote_ready(prefs)
                    || prefs.backend.as_ref().is_some_and(|backend| {
                        backend.client.supports("remote-control")
                            || (self.section == section && !self.scope.local_unsupported(prefs))
                    })
            }
            Section::ConfigFiles => {
                self.scope.config_files(prefs)
                    || self.config_files.dirty()
                    || (self.section == Section::ConfigFiles
                        && prefs.backend.is_some()
                        && !self.scope.config_files_unsupported(prefs))
            }
            _ => true,
        }
    }
}

fn document_visible() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .and_then(|window| window.document())
            .is_none_or(|doc| doc.visibility_state() == web_sys::VisibilityState::Visible)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        true
    }
}

pub(super) fn entry(s: &State, touch: bool, skip_tab: bool) -> El {
    rune_theme_codenomad::tabs::BarAction::Settings
        .disclosure(touch, t("settings.title"), s.settings.web.shown(), toggle)
        .tab_index(if skip_tab { -1 } else { 0 })
        .key("open-preferences")
}

fn toggle(s: &mut State) {
    if s.settings.web.shown() {
        let mut prefs = s.settings.shared.borrow_mut();
        request_close_panel(&mut s.settings.web, &mut prefs);
    } else {
        open_panel(s);
    }
}

pub(super) fn open(s: &mut State) {
    open_panel(s);
}

fn open_panel(s: &mut State) {
    s.shell.leave_project();
    let target = Target::capture(s);
    let opener = super::missions::opener_directory(s);
    #[cfg(mobile)]
    let seen_store = crate::workspace::native_window_store(s);
    let mut prefs = s.settings.shared.borrow_mut();
    prefs.missions.capture_opener(opener, target.as_ref());
    prefs.provider_target = target;
    #[cfg(mobile)]
    {
        prefs.memory.bind_seen(seen_store);
        if !s.settings.web.shown && prefs.backend.is_some() {
            prefs.refresh();
        }
    }
    s.settings.web.narrow.seed_width(s.window_size[0]);
    s.settings
        .web
        .narrow
        .seed_touch(compact_touch(s.shell.touch()));
    s.settings.web.narrow.close_picker();
    s.settings.web.save_warning = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        s.settings.web.closing_drain = None;
    }
    prefs.show_memory(s.settings.web.section == Section::General);
    prefs.show_sidecars(s.settings.web.section == Section::SideCars);
    s.settings.web.shown = true;
    (s.wake)();
}

fn compact_touch(touch: bool) -> bool {
    touch && cfg!(any(mobile, test))
}

fn may_enter_websearch_key(s: &State) -> bool {
    !pairing_required(s)
        && s.settings
            .web
            .websearch_key_allowed(&s.settings.shared.borrow())
}

pub(super) fn open_providers(s: &mut State) {
    open_section(s, Section::Providers);
}

pub(super) fn open_remote(s: &mut State) {
    open_section(s, Section::Remote);
}

fn approval_access(s: &mut State) -> Option<&mut super::remote::Remote> {
    if pairing_required(s) {
        return None;
    }
    let panel = &mut s.settings.web;
    (panel.shown && panel.section == Section::Remote).then_some(&mut panel.remote)
}

pub(super) fn open_sidecars(s: &mut State) {
    open_section(s, Section::SideCars);
}

pub(super) fn open_opencode(s: &mut State) {
    open_section(s, Section::OpenCode);
}

pub(super) fn open_info(s: &mut State) {
    open_section(s, Section::Info);
}

pub(super) fn open_notifications(s: &mut State) {
    open_section(s, Section::Notifications);
}

#[cfg(any(target_arch = "wasm32", mobile))]
pub(super) fn open_voice(s: &mut State) {
    open_section(s, Section::Voice);
}

fn open_section(s: &mut State, requested: Section) {
    let panel = &mut s.settings.web;
    if panel.is_closing() {
        return;
    }
    panel.deferred_open = None;
    let (allowed, defer_local) = {
        let prefs = s.settings.shared.borrow();
        let allowed = panel.can_open_section(&prefs, requested);
        let defer = !allowed
            && matches!(requested, Section::Remote | Section::OpenCode)
            && prefs.backend.is_some()
            && !panel.scope.local_unsupported(&prefs)
            && !panel.scope.local_failed(&prefs);
        (allowed, defer)
    };
    let target = resolve_requested_section(requested, allowed);
    if target != panel.section
        && (panel.config_files.busy()
            || panel.memory_editor.busy()
            || panel.memory_editor.has_unsaved()
            || s.settings.shared.borrow().memory.has_pending_entry_write())
    {
        open_panel(s);
        return;
    }
    if defer_local {
        panel.deferred_open = Some(requested);
    }
    if target != panel.section {
        let prefs = s.settings.shared.borrow();
        if panel.general.busy(&prefs) {
            panel.after_palette_save =
                Some((prefs.binding_epoch(), AfterPaletteSave::Section(target)));
            drop(prefs);
            open_panel(s);
            return;
        }
        drop(prefs);
        if panel.general.dirty() {
            panel.pending_section = Some(target);
            open_panel(s);
            return;
        }
        let mut prefs = s.settings.shared.borrow_mut();
        apply_web_section(panel, &mut prefs, target);
    }
    open_panel(s);
}

fn close(s: &mut State) {
    let panel = &mut s.settings.web;
    if panel.config_files.busy() || panel.memory_editor.busy() {
        return;
    }
    if panel.general.dismiss_overlay() {
        return;
    }
    let mut prefs = s.settings.shared.borrow_mut();
    request_close_panel(panel, &mut prefs);
}

pub(super) fn finish_server_open(s: &mut State) {
    close(s);
}

fn request_close_panel(panel: &mut Panel, prefs: &mut Preferences) {
    if panel.config_files.busy()
        || panel.memory_editor.busy()
        || panel.sidecars.busy()
        || prefs.memory.has_pending_entry_write()
    {
        return;
    }
    panel.general.settle_save(prefs);
    if panel.general.busy(prefs) {
        panel.after_palette_save = Some((prefs.binding_epoch(), AfterPaletteSave::Close));
        return;
    }
    if panel.config_files.dirty() {
        panel.confirm_config_close = true;
        return;
    }
    if panel.general.dirty() {
        panel.confirm_palette_close = true;
        return;
    }
    if panel.memory_editor.has_unsaved() {
        panel.confirm_memory_close = true;
        return;
    }
    panel.catalog.prepare_visibility_close(prefs);
    #[cfg(target_arch = "wasm32")]
    if prefs
        .closing_visibility
        .as_ref()
        .is_some_and(|vis| vis.has_unresolved_write())
    {
        panel.closing_visibility = prefs.visibility_draining();
        panel.save_warning = !panel.closing_visibility;
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if panel.save_warning {
        panel.save_warning = false;
        prefs.memory.acknowledge_write_failure();
        panel.config_files.acknowledge_unconfirmed_write();
        prefs.acknowledge_sidecar_writes();
        close_panel(panel, prefs);
        return;
    } else if panel.closing_drain.is_some() {
        // Repeated Close/Back while settling is idempotent; wait for the bounded drain.
        return;
    } else if let Some(drain) = prefs.begin_close_drain(prefs.main_wake.clone()) {
        panel.info.close();
        panel.narrow.close_picker();
        panel.closing_drain = Some(drain);
        return;
    } else if prefs.has_unconfirmed_writes()
        || prefs.sidecar_warning_pending()
        || panel.config_files.has_unconfirmed_write()
    {
        panel.info.close();
        panel.save_warning = true;
        return;
    }
    close_panel(panel, prefs);
}

#[cfg(target_arch = "wasm32")]
fn can_retry_visibility(prefs: &Preferences) -> bool {
    prefs.can_retry()
        && prefs
            .closing_visibility
            .as_ref()
            .is_some_and(|vis| vis.can_retry_close(prefs.provider_target.as_ref()))
}

#[cfg(target_arch = "wasm32")]
fn retry_visibility_close(s: &mut State) {
    let mut prefs = s.settings.shared.borrow_mut();
    if can_retry_visibility(&prefs)
        && let Some(vis) = prefs.closing_visibility.as_mut()
    {
        vis.retry_close();
        request_close_panel(&mut s.settings.web, &mut prefs);
    }
}

#[cfg(target_arch = "wasm32")]
fn acknowledge_save_warning(s: &mut State) {
    close_panel(&mut s.settings.web, &mut s.settings.shared.borrow_mut());
}

#[cfg(not(target_arch = "wasm32"))]
fn acknowledge_save_warning(s: &mut State) {
    let panel = &mut s.settings.web;
    panel.save_warning = false;
    panel.closing_drain = None;
    let mut prefs = s.settings.shared.borrow_mut();
    prefs.memory.acknowledge_write_failure();
    panel.config_files.acknowledge_unconfirmed_write();
    prefs.acknowledge_sidecar_writes();
    close_panel(panel, &mut prefs);
}

fn close_panel(panel: &mut Panel, prefs: &mut Preferences) {
    panel.shown = false;
    panel.narrow.close_picker();
    panel.deferred_open = None;
    panel.confirm_config_close = false;
    panel.confirm_palette_close = false;
    panel.confirm_memory_close = false;
    panel.save_warning = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        panel.closing_drain = None;
    }
    panel.pending_section = None;
    panel.after_palette_save = None;
    prefs.set_palette_preview(None);
    panel.general.close();
    panel.advanced_help = None;
    panel.notification_info = None;
    panel.notification_sweep = Default::default();
    panel.behavior.close();
    panel.catalog.suspend();
    prefs.closing_visibility = None;
    #[cfg(target_arch = "wasm32")]
    {
        panel.closing_visibility = false;
    }
    panel.servers.close();
    panel.sidecars.close();
    prefs.show_sidecars(false);
    panel.stats.suspend();
    prefs.hide_opencode();
    prefs.show_environment(false);
    prefs.show_speech(false);
    panel.environment = Default::default();
    panel.logging.close();
    panel.remote.close();
    panel.info.close();
    panel.missions.close();
    panel.speech.close();
    panel.recording_shortcut = false;
    panel.shortcut_capture = Default::default();
    #[cfg(target_arch = "wasm32")]
    if panel.notification_permission.get() != PermissionRequest::Pending {
        panel.notification_permission.set(PermissionRequest::Idle);
    }
    panel.opencode.suspend();
    panel.scope = Default::default();
    panel.config_files = Default::default();
    if matches!(
        panel.section,
        Section::OpenCode | Section::Remote | Section::ConfigFiles
    ) {
        panel.section = Section::General;
    }
    prefs.provider_target = None;
    prefs.memory.show(false);
    panel.memory_editor.close();
    panel.memory_help.clear();
    panel.transcript_picker = None;
}

fn notification_permission() -> notification_settings::Permission {
    #[cfg(target_arch = "wasm32")]
    {
        notification_settings::web_permission()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        notification_settings::Permission::Unsupported
    }
}

fn notification_permission_refused(panel: &Panel) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        panel.notification_permission.get() == PermissionRequest::Refused
            && notification_settings::web_permission() == notification_settings::Permission::Ask
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = panel;
        false
    }
}

fn request_notification_permission(s: &mut State) {
    #[cfg(target_arch = "wasm32")]
    {
        let panel = &s.settings.web;
        if !panel.shown
            || panel.section != Section::Notifications
            || panel.notification_permission.get() == PermissionRequest::Pending
        {
            return;
        }
        let Some(request) = platform::notifications::request_permission() else {
            return;
        };
        let state = panel.notification_permission.clone();
        state.set(PermissionRequest::Pending);
        let wake = s.wake.clone();
        wasm_bindgen_futures::spawn_local(async move {
            use notification_settings::Permission;
            let _ = wasm_bindgen_futures::JsFuture::from(request).await;
            state.set(PermissionRequest::Finished(
                notification_settings::web_permission() == Permission::Granted,
            ));
            wake();
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = s;
}

fn touch_controls(s: &State, cx: &rune::Cx<State>) -> bool {
    let _ = s;
    #[cfg(test)]
    if s.shell.touch_override {
        return true;
    }
    cx.touch_controls()
}

pub(super) fn view(
    s: &State,
    prefs: &Preferences,
    system_more: bool,
    cx: &rune::Cx<State>,
) -> Option<El> {
    let panel = &s.settings.web;
    if !panel.shown || pairing_required(s) {
        return None;
    }
    let local = panel.local(prefs);
    let opencode_ready = panel.opencode_ready(prefs);
    let remote_ready = panel.remote_ready(prefs);
    let touch = touch_controls(s, cx);
    let compact_on_touch = compact_touch(touch);
    let width = panel.narrow.effective_width(s.window_size[0]);
    let narrow = compact_on_touch || chrome::is_narrow(width);
    let sections: Vec<_> = Section::ORDER
        .into_iter()
        .filter(|section| match section {
            Section::OpenCode | Section::Remote | Section::Servers => {
                panel.can_open_section(prefs, *section)
            }
            Section::ConfigFiles => panel.can_open_section(prefs, Section::ConfigFiles),
            Section::Stats => super::stats::supported(prefs),
            _ => true,
        })
        .collect();
    let mut layers = Vec::new();
    let stacked = if panel.section == Section::SideCars {
        chrome::is_legacy_stacked(width)
    } else {
        chrome::is_stacked(width)
    };
    let body = chrome::with_stacked(stacked, || match panel.section {
        Section::General => {
            let system_dark = cx.system_dark();
            let workbench_width = cx
                .window_layout_with("palette-workbench", |rect| rect[2])
                .unwrap_or(0.0);
            let actions_width = cx
                .window_layout_with("palette-actions", |rect| rect[2])
                .unwrap_or(0.0);
            let coarse = cx.touch_controls();
            panel
                .general
                .close_palette_on_slot_change(prefs.dark(system_dark));
            col()
                .full_width()
                .children(prefs.general_error().map(|error| {
                    layout::action_row()
                        .child(rune_theme_codenomad::feedback::inline_error(t(error)))
                        .child(layout::button(
                            t("sessionList.loadError.retry"),
                            !prefs.can_retry(),
                            |s: &mut State| {
                                s.settings.shared.borrow_mut().retry_general();
                            },
                        ))
                }))
                .child(panel.general.view_in(
                    &s.settings.shared,
                    system_dark,
                    system_more,
                    workbench_width,
                    actions_width,
                    coarse,
                    &mut layers,
                    Some("embedded-preferences"),
                    |s: &mut State| &mut s.settings.web.general,
                ))
                .children(prefs.memory.visible.then(|| {
                    super::memory::view(
                        prefs,
                        &panel.memory_help,
                        &mut layers,
                        |s: &mut State, desired| {
                            super::memory::action(&mut s.settings.shared.borrow_mut(), desired)
                        },
                        |s: &mut State| {
                            let paired = !pairing_required(s);
                            let panel = &mut s.settings.web;
                            (paired && panel.shown && panel.section == Section::General)
                                .then_some(&mut panel.memory_help)
                        },
                        |s: &mut State, edit| s.settings.web.memory_editor.open(edit),
                        |s: &mut State, action| {
                            super::memory::review_action(
                                &mut s.settings.shared.borrow_mut(),
                                action,
                            );
                        },
                    )
                }))
                .child(super::startup_state::view(
                    &s.settings.shared,
                    panel.general.startup_help,
                    |s: &mut State| {
                        s.settings.web.general.startup_help = !s.settings.web.general.startup_help;
                    },
                    None,
                ))
                .child(
                    panel
                        .behavior
                        .view(&s.settings.shared, false, |s: &mut State| {
                            &mut s.settings.web.behavior
                        }),
                )
        }
        Section::Providers => {
            let available =
                prefs.can_retry() && prefs.provider_target.as_ref().is_some_and(Target::online);
            providers::content(
                &panel.catalog,
                available,
                &mut layers,
                |s: &mut State| &mut s.settings.web.catalog,
                may_enter_websearch_key(s).then_some(may_enter_websearch_key),
            )
        }
        Section::Servers => panel.servers.view(
            &s.settings.shared,
            prefs.multi_backend() && panel.scope.servers_usable(prefs),
            panel.scope.servers_manageable(prefs),
            panel.scope.secret_entry_allowed(prefs),
            panel.scope.saved_profile_open(prefs),
            !pairing_required(s) && panel.shown && panel.section == Section::Servers,
            &mut layers,
            |s: &mut State| &mut s.settings.web.servers,
        ),
        Section::Conversation => col()
            .full_width()
            .separate(Space::Sm)
            .children(prefs.transcript_error().map(|error| {
                layout::action_row()
                    .child(rune_theme_codenomad::feedback::inline_error(t(error)))
                    .child(layout::button(
                        t("sessionList.loadError.retry"),
                        !prefs.can_retry(),
                        |s: &mut State| {
                            s.settings.shared.borrow_mut().retry_transcript();
                        },
                    ))
            }))
            .child(super::conversation::content(
                prefs,
                panel.transcript_picker,
                cx.window_layout_with("transcript-presets", |rect| chrome::preset_columns(rect[2]))
                    .unwrap_or_else(|| chrome::preset_columns(width)),
                &mut layers,
                |s: &mut State, row| s.settings.web.transcript_picker = row,
                |s: &mut State, row, mode| s.settings.shared.borrow_mut().set_transcript(row, mode),
            )),
        Section::Shortcuts => super::shortcuts::editor::view(
            &s.settings.shared,
            &panel.shortcut_filter,
            |s: &mut State| &mut s.settings.web.shortcut_filter,
            panel.recording_shortcut,
            &panel.shortcut_capture,
            |s| {
                let panel = &mut s.settings.web;
                (panel.shown && panel.section == Section::Shortcuts)
                    .then_some((&mut panel.recording_shortcut, &mut panel.shortcut_capture))
            },
        )
        .on_window_focus(|s: &mut State, focused, _| {
            if !focused {
                s.settings.web.recording_shortcut = false;
            }
        }),
        Section::Stats => super::stats::view(cx, &panel.stats, &mut layers, |s: &mut State| {
            let panel = &mut s.settings.web;
            (panel.shown && panel.section == Section::Stats).then_some(&mut panel.stats)
        }),
        Section::SideCars => chrome::with_legacy_scale(|| {
            panel.sidecars.target_view(
                &s.settings.shared,
                panel.servers_support(prefs),
                &mut layers,
                local,
                panel.scope.sidecars_allowed(prefs),
                |s: &mut State| &mut s.settings.web.sidecars,
            )
        }),
        Section::Missions => panel.missions.view(
            &s.settings.shared,
            panel.shown && panel.section == Section::Missions,
            &mut layers,
            |s: &mut State| {
                let paired = !pairing_required(s);
                let panel = &mut s.settings.web;
                (paired && panel.shown && panel.section == Section::Missions)
                    .then_some(&mut panel.missions)
            },
        ),
        Section::Voice => panel.speech.view(
            &s.settings.shared,
            panel.shown && panel.section == Section::Voice,
            &mut layers,
            |s: &mut State| &mut s.settings.web.speech,
        ),
        Section::Notifications => col()
            .full_width()
            .child(notification_settings::view(
                &s.settings.shared,
                notification_permission(),
                panel.notification_info,
                (!touch).then_some(&panel.notification_sweep),
                |s: &mut State, dest| {
                    let open = &mut s.settings.web.notification_info;
                    *open = (*open != Some(dest)).then_some(dest);
                },
                request_notification_permission,
            ))
            .children(notification_permission_refused(panel).then(|| {
                rune_theme_codenomad::feedback::inline_error(t(
                    "settings.notifications.messages.permissionNotGranted",
                ))
            })),
        Section::OpenCode
            if opencode_ready
                || (prefs.backend.is_some() && !panel.scope.local_unsupported(prefs)) =>
        {
            let transport_issue = prefs.transport_lost()
                || !prefs.can_retry()
                || prefs
                    .backend
                    .as_ref()
                    .is_some_and(|b| !super::ServerOwner::backend_verified(b));
            let wake = Some(s.wake.clone());
            let servers_support = panel.servers_support(prefs);
            let selector = opencode::server_selector_view(
                &panel.opencode,
                prefs,
                servers_support,
                &s.settings.shared,
                &mut layers,
                |s: &mut State| &mut s.settings.web.opencode,
            );
            let mut body = col()
                .full_width()
                .children(
                    (!opencode_ready && (transport_issue || panel.scope.local_failed(prefs))).then(
                        || {
                            layout::action_row()
                                .child(rune_theme_codenomad::feedback::inline_error(t(
                                    "rune.connect_error",
                                )))
                                .child(layout::button(
                                    t("sessionList.loadError.retry"),
                                    !prefs.can_retry(),
                                    |s: &mut State| {
                                        s.settings.shared.borrow_mut().retry_general();
                                        s.settings.web.scope.retry();
                                        (s.wake)();
                                    },
                                ))
                        },
                    ),
                )
                .children(selector);
            if panel.opencode.is_local() || panel.opencode.remote_ready() {
                body = body.child(opencode::view(
                    &panel.opencode,
                    prefs,
                    |s: &mut State| {
                        let panel = &mut s.settings.web;
                        let mut prefs = s.settings.shared.borrow_mut();
                        if panel.shown
                            && panel.section == Section::OpenCode
                            && panel.opencode_ready(&prefs)
                        {
                            panel.opencode.start(&mut prefs, Some(s.wake.clone()));
                        }
                    },
                    |s: &mut State| {
                        let panel = &mut s.settings.web;
                        let mut prefs = s.settings.shared.borrow_mut();
                        if panel.shown
                            && panel.section == Section::OpenCode
                            && panel.opencode_ready(&prefs)
                        {
                            panel.opencode.read(&mut prefs, Some(&s.wake), Some(true));
                        }
                    },
                    |s| &mut s.settings.web.opencode,
                ));
            } else {
                body = body.child(opencode::remote_status_view(
                    &panel.opencode,
                    prefs,
                    |s: &mut State| &mut s.settings.web.opencode,
                ));
            }
            if opencode_ready && panel.opencode.is_local() {
                let logs_action = if local {
                    opencode::logs_action_view(
                        &panel.opencode,
                        prefs,
                        &s.settings.shared,
                        wake.clone(),
                        &mut layers,
                        |s: &mut State| &mut s.settings.web.opencode,
                    )
                } else {
                    rune::el()
                };
                body = body
                    .child(opencode::executable_view(
                        &panel.opencode,
                        prefs,
                        &s.settings.shared,
                        wake.clone(),
                        |s: &mut State| &mut s.settings.web.opencode,
                    ))
                    .child(opencode::login_start_view(
                        &panel.opencode,
                        prefs,
                        &s.settings.shared,
                        wake,
                        |s: &mut State| &mut s.settings.web.opencode,
                    ))
                    .child(panel.logging.view(
                        &s.settings.shared,
                        &mut layers,
                        logs_action,
                        |s: &mut State| &mut s.settings.web.logging,
                    ));
            } else if opencode_ready && panel.opencode.remote_ready() {
                body = body.child(opencode::login_start_view(
                    &panel.opencode,
                    prefs,
                    &s.settings.shared,
                    wake,
                    |s: &mut State| &mut s.settings.web.opencode,
                ));
            }
            body
        }
        Section::Remote if panel.can_open_section(prefs, Section::Remote) => {
            let transport_issue = prefs.transport_lost()
                || !prefs.can_retry()
                || prefs
                    .backend
                    .as_ref()
                    .is_some_and(|b| !super::ServerOwner::backend_verified(b));
            col()
                .full_width()
                .separate(Space::Sm)
                .children(
                    (!remote_ready && (transport_issue || panel.scope.local_failed(prefs))).then(
                        || {
                            layout::action_row()
                                .child(rune_theme_codenomad::feedback::inline_error(t(
                                    "rune.connect_error",
                                )))
                                .child(layout::button(
                                    t("sessionList.loadError.retry"),
                                    !prefs.can_retry(),
                                    |s: &mut State| {
                                        s.settings.shared.borrow_mut().retry_general();
                                        s.settings.web.scope.retry();
                                        (s.wake)();
                                    },
                                ))
                        },
                    ),
                )
                .child(panel.remote.view_gated(
                    &s.settings.shared,
                    remote_ready,
                    &mut layers,
                    |s: &mut State| {
                        let paired = !pairing_required(s);
                        let panel = &mut s.settings.web;
                        (paired
                            && panel.shown
                            && panel.section == Section::Remote
                            && panel.remote_ready(&s.settings.shared.borrow()))
                        .then_some(&mut panel.remote)
                    },
                    approval_access,
                    |s: &mut State| &mut s.settings.web.remote,
                ))
        }
        Section::ConfigFiles => {
            if panel.scope.config_files(prefs) {
                panel
                    .config_files
                    .view(&mut layers, &s.settings.shared, |s: &mut State| {
                        &mut s.settings.web.config_files
                    })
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
                                |s: &mut State| {
                                    s.settings.shared.borrow_mut().retry_general();
                                    s.settings.web.scope.retry();
                                    (s.wake)();
                                },
                            )),
                    )
                    .children(panel.config_files.has_editor().then(|| {
                        panel
                            .config_files
                            .view(&mut layers, &s.settings.shared, |s: &mut State| {
                                &mut s.settings.web.config_files
                            })
                    }))
            } else if panel.scope.config_files_failed(prefs) {
                layout::action_row()
                    .child(rune_theme_codenomad::feedback::inline_error(t(
                        "rune.connect_error",
                    )))
                    .child(layout::button(
                        t("sessionList.loadError.retry"),
                        false,
                        |s: &mut State| {
                            s.settings.web.scope.retry();
                            (s.wake)();
                        },
                    ))
            } else if panel.scope.config_files_unsupported(prefs) {
                rune_theme_codenomad::feedback::inline_error(t(
                    "settings.configFiles.errors.loadList",
                ))
            } else {
                rune_theme_codenomad::loading::status(t("rune.loading"))
            }
        }
        Section::Advanced => col()
            .full_width()
            .child(super::advanced::view(
                prefs,
                false,
                panel.advanced_help,
                |s: &mut State, choice| {
                    let help = &mut s.settings.web.advanced_help;
                    *help = (*help != Some(choice)).then_some(choice);
                },
                |s: &mut State, toggle, checked| {
                    s.settings
                        .shared
                        .borrow_mut()
                        .set_advanced_toggle(toggle, checked);
                },
                |s: &mut State| s.settings.shared.borrow_mut().retry_advanced(),
            ))
            .child(
                panel
                    .environment
                    .view(prefs, &s.settings.shared, |s: &mut State| {
                        &mut s.settings.web.environment
                    }),
            ),
        Section::Info => panel.info.view(
            &s.settings.shared,
            &mut layers,
            |s: &mut State| {
                let paired = !pairing_required(s);
                let panel = &mut s.settings.web;
                (paired && panel.shown && panel.section == Section::Info).then_some(&mut panel.info)
            },
            remote_ready.then_some(open_remote_from_info),
        ),
        Section::OpenCode | Section::Remote => rune::el(),
    });
    let body = if prefs.can_reopen_home_auth() {
        let mut notice = col().full_width().separate(Space::Xs).child(
            rune_theme_codenomad::feedback::inline_error(t("authRecovery.title")),
        );
        if let Some(origin) = prefs.backend.as_ref().map(|b| b.base.trim_end_matches('/'))
            && !origin.is_empty()
        {
            notice = notice.child(text(origin).wrap().key("settings-reopen-home-origin"));
        }
        col()
            .full_width()
            .separate(Space::Sm)
            .child(
                layout::action_row().child(notice).child(
                    layout::button(t("authRecovery.signIn"), false, |s: &mut State| {
                        s.settings.shared.borrow_mut().request_home_auth_reopen();
                    })
                    .key("settings-reopen-home-auth"),
                ),
            )
            .child(body)
    } else {
        body
    };
    if let Some(editor) = prefs.memory.editor_view(
        &panel.memory_editor,
        |s: &mut State| &mut s.settings.web.memory_editor,
        |s: &mut State, action| {
            super::memory::review_action(&mut s.settings.shared.borrow_mut(), action)
        },
    ) {
        layers.push(editor);
    }
    let palette_dirty = panel.general.dirty() && !panel.general.busy(prefs);
    if panel.is_closing() {
        #[cfg(not(target_arch = "wasm32"))]
        let waiting = layout::waiting_dialog("settings-closing-drain", t("settings.title"));
        #[cfg(target_arch = "wasm32")]
        let waiting = layout::dialog(
            "settings-closing-drain",
            t("settings.title"),
            t("alertDialog.actions.cancel"),
            |s: &mut State| {
                s.settings.web.closing_visibility = false;
                s.settings.web.save_warning = true;
            },
        )
        .click_outside(false);
        layout::mount_dialog(
            waiting.open(true).fit().child(
                col().full_width().pad(Space::Md).child(
                    rune_theme_codenomad::loading::status(t("rune.loading"))
                        .key("settings-closing-drain-status"),
                ),
            ),
            &mut layers,
        );
    } else if panel.confirm_config_close {
        layers.push(super::config_files::confirm_discard(
            |s: &mut State, accept, _| {
                s.settings.web.confirm_config_close = false;
                if accept {
                    s.settings.web.config_files.discard_draft();
                    let mut prefs = s.settings.shared.borrow_mut();
                    request_close_panel(&mut s.settings.web, &mut prefs);
                }
            },
        ));
    } else if panel.confirm_palette_close && palette_dirty {
        layers.push(super::config_files::confirm_discard(
            |s: &mut State, accept, _| {
                s.settings.web.confirm_palette_close = false;
                if accept {
                    let mut prefs = s.settings.shared.borrow_mut();
                    s.settings.web.general.discard_draft(&mut prefs);
                    request_close_panel(&mut s.settings.web, &mut prefs);
                }
            },
        ));
    } else if panel.confirm_memory_close && panel.memory_editor.has_unsaved() {
        layers.push(super::config_files::confirm_discard(
            |s: &mut State, accept, _| {
                s.settings.web.confirm_memory_close = false;
                if accept {
                    s.settings.web.memory_editor.close();
                    let mut prefs = s.settings.shared.borrow_mut();
                    request_close_panel(&mut s.settings.web, &mut prefs);
                }
            },
        ));
    } else if panel.save_warning {
        layout::mount_dialog(
            layout::dialog(
                "settings-save-warning",
                t("settings.title"),
                t("settings.close"),
                acknowledge_save_warning,
            )
            .open(true)
            .fit()
            .click_outside(false)
            .child(
                col()
                    .full_width()
                    .pad(Space::Md)
                    .separate(Space::Md)
                    .child(rune_theme_codenomad::feedback::inline_error(t(
                        "settings.preferenceSaveFailed",
                    )))
                    .child(rune_theme_codenomad::button::modal_footer([
                        #[cfg(target_arch = "wasm32")]
                        layout::button(
                            t("settings.memory.discardConfirm"),
                            false,
                            acknowledge_save_warning,
                        )
                        .key("settings-save-warning-discard"),
                        #[cfg(target_arch = "wasm32")]
                        layout::primary_button(
                            t("sessionList.loadError.retry"),
                            !can_retry_visibility(prefs),
                            retry_visibility_close,
                        )
                        .key("settings-save-warning-retry")
                        .autofocus(),
                        #[cfg(not(target_arch = "wasm32"))]
                        layout::primary_button(
                            t("alertDialog.actions.ok"),
                            false,
                            acknowledge_save_warning,
                        )
                        .key("settings-save-warning-ok")
                        .autofocus(),
                    ])),
            ),
            &mut layers,
        );
    } else if let Some(next_section) = panel
        .pending_section
        .filter(|&next| palette_dirty && panel.can_open_section(prefs, next))
    {
        layers.push(super::config_files::confirm_discard(
            move |s: &mut State, accept, tx| {
                s.settings.web.pending_section = None;
                if accept && !s.settings.web.config_files.busy() {
                    let mut prefs = s.settings.shared.borrow_mut();
                    if !s.settings.web.general.busy(&prefs)
                        && s.settings.web.can_open_section(&prefs, next_section)
                    {
                        s.settings.web.general.discard_draft(&mut prefs);
                        apply_web_section(&mut s.settings.web, &mut prefs, next_section);
                        drop(prefs);
                        s.settings.web.narrow.close_picker_focus(tx);
                    }
                }
            },
        ));
    }
    let root = if narrow {
        let on_close = screen::action(&s.input_scope, close);
        let nav_items: Vec<_> = sections
            .iter()
            .map(|&section| (section.nav_key(), section.label(), panel.section == section))
            .collect();
        let bar = chrome::compact_bar_in(
            t("settings.navigationAriaLabel"),
            panel.section.nav_key(),
            panel.section.label(),
            panel.narrow.picker_open(),
            nav_items,
            t("settings.close"),
            touch,
            Some("embedded-preferences"),
            &mut layers,
            move |s: &mut State, tx| {
                s.settings.web.narrow.seed_touch(compact_on_touch);
                s.settings.web.narrow.toggle_picker(tx);
            },
            |s: &mut State, tx| {
                s.settings.web.narrow.close_picker_focus(tx);
            },
            |s: &mut State, key, tx| {
                if let Some(section) = Section::from_nav_key(key) {
                    select_web_section(s, section, Some(tx));
                }
            },
            move |s: &mut State, _| on_close(s),
        );
        chrome::embedded_narrow_frame(
            t("settings.title"),
            chrome::narrow_pane(panel.section.pane_key(), bar, [body]),
            layers,
            handle_escape,
        )
    } else {
        let labels: Vec<_> = sections.iter().map(|section| section.label()).collect();
        let navigation = chrome::segments(
            t("settings.navigationAriaLabel"),
            &labels,
            sections
                .iter()
                .position(|section| *section == panel.section),
            false,
            move |s: &mut State, index| {
                if let Some(&section) = sections.get(index) {
                    select_web_section(s, section, None);
                }
            },
        );
        chrome::embedded_section(
            t("settings.title"),
            col()
                .full_width()
                .separate(Space::Md)
                .child(navigation)
                .child(body),
            close_button(
                CloseKind::Window,
                t("settings.close"),
                screen::action_tx(&s.input_scope, |s, _| close(s)),
            )
            .key("close-preferences"),
            close_or_dismiss_overlay,
        )
        .children(layers)
    }
    .on_key_preview(|s: &mut State, event, tx| {
        event.key == rune::Key::Escape
            && event.mods == rune::Mods::default()
            && !tx.key_repeat()
            && !tx.focus_within("opencode-logs-window")
            && !s.settings.web.narrow.picker_open()
            && s.settings.web.section == Section::OpenCode
            && s.settings.web.opencode.dismiss_logs()
    })
    .on_layout_tx(move |s: &mut State, [_, _, width, _], tx| {
        s.settings
            .web
            .narrow
            .measure_with_touch(width, compact_on_touch, tx);
    });
    Some(root)
}

fn select_web_section(s: &mut State, section: Section, tx: Option<&mut rune::Tx>) {
    let panel = &mut s.settings.web;
    if panel.is_closing() {
        return;
    }
    if let Some(tx) = tx {
        panel.narrow.close_picker_focus(tx);
    } else {
        panel.narrow.close_picker();
    }
    let mut prefs = s.settings.shared.borrow_mut();
    if !panel.shown
        || (section == Section::Stats && !super::stats::supported(&prefs))
        || (matches!(
            section,
            Section::OpenCode | Section::Remote | Section::Servers
        ) && !panel.can_open_section(&prefs, section))
        || (section == Section::ConfigFiles
            && !panel.can_open_section(&prefs, Section::ConfigFiles))
    {
        return;
    }
    if section != panel.section
        && (panel.config_files.busy()
            || panel.memory_editor.busy()
            || panel.memory_editor.has_unsaved()
            || prefs.memory.has_pending_entry_write())
    {
        return;
    }
    panel.deferred_open = None;
    if section != panel.section {
        if panel.general.busy(&prefs) {
            panel.after_palette_save =
                Some((prefs.binding_epoch(), AfterPaletteSave::Section(section)));
            return;
        }
        if panel.general.dirty() {
            panel.pending_section = Some(section);
            return;
        }
        apply_web_section(panel, &mut prefs, section);
    } else if !panel.narrow.is_narrow() {
        apply_web_section(panel, &mut prefs, section);
    }
}

fn dismiss_inline_overlay(s: &mut State, mut tx: Option<&mut rune::Tx>) -> bool {
    let panel = &mut s.settings.web;
    if panel.is_closing() {
        return true;
    }
    if let Some(tx) = tx.as_deref_mut()
        && panel.narrow.close_picker_focus(tx)
    {
        return true;
    }
    if panel.narrow.close_picker() {
        return true;
    }
    if panel.confirm_config_close {
        panel.confirm_config_close = false;
        return true;
    }
    if panel.confirm_palette_close {
        panel.confirm_palette_close = false;
        return true;
    }
    if panel.confirm_memory_close {
        panel.confirm_memory_close = false;
        return true;
    }
    if panel.save_warning {
        acknowledge_save_warning(s);
        return true;
    }
    if panel.pending_section.take().is_some() || panel.general.dismiss_overlay() {
        return true;
    }
    if panel.section == Section::OpenCode && panel.opencode.dismiss_overlays() {
        return true;
    }
    if panel.section == Section::SideCars && panel.sidecars.dismiss_picker() {
        return true;
    }
    if let Some(tx) = tx
        && panel.section == Section::Providers
        && (panel.catalog.dismiss_modal(tx) || panel.catalog.cancel_websearch_key())
    {
        return true;
    }
    if panel.memory_editor.shown() {
        panel.memory_editor.dismiss();
        return true;
    }
    if panel.section == Section::General && s.settings.shared.borrow_mut().memory.dismiss_overlay()
    {
        return true;
    }
    if panel.section == Section::Missions && panel.missions.cancel_confirm() {
        return true;
    }
    if panel.section == Section::Servers && panel.servers.dismiss_overlay() {
        return true;
    }
    if panel.section == Section::Voice && panel.speech.cancel_overlays() {
        return true;
    }
    s.settings
        .shared
        .borrow_mut()
        .memory
        .cancel_cleanup_confirmation()
}

fn handle_escape(s: &mut State, tx: &mut rune::Tx) {
    if dismiss_inline_overlay(s, Some(tx)) {
        return;
    }
    close(s);
}

fn close_or_dismiss_overlay(s: &mut State) {
    if dismiss_inline_overlay(s, None) {
        return;
    }
    close(s);
}

fn apply_web_section(panel: &mut Panel, prefs: &mut Preferences, section: Section) {
    panel.notification_sweep = Default::default();
    panel.section = section;
    panel.transcript_picker = None;
    panel.recording_shortcut = false;
    panel.shortcut_capture = Default::default();
    if section != Section::OpenCode {
        prefs.hide_opencode();
        panel.logging.close();
        panel.opencode.suspend();
    }
    if panel.section != Section::Providers {
        panel.catalog.suspend();
    }
    if panel.section != Section::Missions {
        panel.missions.close();
    }
    if panel.section != Section::Voice {
        panel.speech.close();
        prefs.show_speech(false);
    }
    if panel.section != Section::Servers {
        panel.servers.close();
    }
    prefs.show_sidecars(panel.section == Section::SideCars);
    if panel.section != Section::SideCars {
        panel.sidecars.close();
    }
    if panel.section != Section::Remote {
        panel.remote.close();
    }
    if panel.section != Section::Info {
        panel.info.close();
    }
    panel.general.close();
    panel.advanced_help = None;
    panel.notification_info = None;
    panel.behavior.close();
    if panel.section != Section::General && !panel.memory_editor.has_unsaved() {
        panel.memory_editor.close();
    }
    panel.memory_help.clear();
    prefs.show_memory(panel.section == Section::General);
}

fn open_remote_from_info(s: &mut State) {
    let prefs = s.settings.shared.borrow();
    let panel = &mut s.settings.web;
    if panel.shown
        && !panel.is_closing()
        && panel.section == Section::Info
        && panel.remote_ready(&prefs)
    {
        panel.info.close();
        panel.section = Section::Remote;
        panel.narrow.close_picker();
    }
}

#[cfg(all(test, not(any(target_arch = "wasm32", mobile))))]
#[test]
fn audit_prefs_inline_close_settles_second_visibility_edit_without_reopening() {
    use crate::{files::test_http::Http, platform};
    use std::{sync::Arc, time::Duration};

    platform::block_on(async {
        let host = Http::new().await;
        let mut prefs = Preferences::default();
        prefs.fixture();
        prefs.backend = Some(host.backend.clone());
        let mut panel = Panel {
            shown: true,
            section: Section::Providers,
            ..Panel::default()
        };
        let received = panel.catalog.audit_prefs_queue_visibility(&mut prefs).await;
        request_close_panel(&mut panel, &mut prefs);
        let wake: rune::Waker = Arc::new(|| {});
        let mut tx = rune::Tx::default();
        let patch = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                panel.poll(&mut prefs, &wake, true);
                panel.poll_stats(&mut prefs, &wake, true, 0.0, &mut tx);
                if !panel.shown()
                    && let Ok(patch) = received.try_recv()
                {
                    break patch;
                }
                platform::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("inline close lost the second edit");
        assert_eq!(
            patch["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
            serde_json::json!(["A", "B"])
        );
        assert!(prefs.provider_target.is_none());
        assert!(!panel.save_warning);
    });
}
