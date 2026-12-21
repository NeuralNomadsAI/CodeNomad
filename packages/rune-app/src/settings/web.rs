mod close;
mod host_sections;
mod navigation;
mod poll;
mod push;
mod sections;
mod view;

pub(super) use close::{close_for_navigation, finish_server_open};
pub(super) use navigation::{entry, open, open_section};
pub(super) use view::view;

use super::{
    Preferences, info, notification_settings, opencode,
    providers::Catalog,
    remote,
    responsive::{NarrowState, Section},
};
use crate::State;
#[cfg(target_arch = "wasm32")]
use crate::platform;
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
    pub(super) deferred_open: Option<super::host_support::DeferredOpen>,
    memory_deferred: bool,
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
    push: push::WebPushState,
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

    pub fn shown(&self) -> bool {
        self.shown
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(in crate::settings) fn on_pairing_lost(&mut self) {
        self.deferred_open = None;
        self.push.on_disconnect();
    }

    pub(super) fn host_section_blocked(&self, prefs: &Preferences, section: Section) -> bool {
        self.shown && (self.scope.section_unsupported(prefs, section) || self.scope.failed(prefs))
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

    fn local(&self, prefs: &Preferences) -> bool {
        self.scope.is_local(prefs)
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
