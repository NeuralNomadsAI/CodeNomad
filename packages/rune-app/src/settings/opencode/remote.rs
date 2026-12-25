//! Remote backend selection, admission and isolated install state for Settings -> OpenCode.
use super::super::Preferences;
use crate::{backend::Backend, platform, strings::t};
use codenomad_client::{
    Receiver, Sender, bounded,
    settings::servers::{
        RemoteAdmissionError, RemoteServerProfile, admit_profile, display_name, same_destination,
    },
};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, TextRole,
    layout::{self, Layout},
    settings as chrome,
};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::settings) enum ServersSupport {
    Usable,
    Pending,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::settings) enum Target {
    Local,
    Remote(String),
}

impl Default for Target {
    fn default() -> Self {
        Self::Local
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Admission {
    Admitting,
    Compatible,
    Refused,
    Unauthorized,
    Unreachable,
    PinMismatch,
}

pub(in crate::settings) trait ServerPicker {
    const KEY: &'static str;
    fn picker(&mut self) -> &mut State;
    fn choose(&mut self, prefs: &mut Preferences, target: Target);
    fn retry(&mut self);

    /// Moves to the server Settings is about, unless the page cannot leave its own yet.
    fn follow(&mut self, prefs: &mut Preferences, support: ServersSupport) -> bool {
        // Gone for good: back to this computer rather than waiting for it.
        let withdrawn = withdrawn(prefs, support, &prefs.server_choices.wanted(Self::KEY));
        if withdrawn {
            prefs.server_choices.pick(Self::KEY, Target::Local);
        }
        let wanted = prefs.server_choices.wanted(Self::KEY);
        let picker = self.picker();
        if picker.selected == wanted || picker.picker_open || !offers(prefs, support, &wanted) {
            return withdrawn;
        }
        self.choose(prefs, wanted.clone());
        withdrawn || self.picker().selected == wanted
    }
}

/// Deleted, or this computer offers no saved server: known, not merely still loading.
fn withdrawn(prefs: &Preferences, support: ServersSupport, target: &Target) -> bool {
    let Target::Remote(id) = target else {
        return false;
    };
    prefs.can_retry()
        && (support == ServersSupport::Unsupported
            || !prefs.multi_backend()
            || (support == ServersSupport::Usable
                && prefs.state_loaded()
                && !prefs.remote_servers().iter().any(|server| server.id == *id)))
}

fn offers(prefs: &Preferences, support: ServersSupport, target: &Target) -> bool {
    let Target::Remote(id) = target else {
        return true;
    };
    prefs.can_retry()
        && support != ServersSupport::Unsupported
        && prefs.multi_backend()
        && (!prefs.state_loaded() || prefs.remote_servers().iter().any(|server| server.id == *id))
}

#[derive(Default)]
pub(in crate::settings) struct State {
    selected: Target,
    picker_open: bool,
    host_authority: Option<String>,
    servers_confirmed: bool,
    admitted_profile: Option<RemoteServerProfile>,
    admission: Option<Admission>,
    backend: Option<Backend>,
    admit_flight: Option<(
        u64,
        Sender<()>,
        Receiver<std::result::Result<Backend, RemoteAdmissionError>>,
    )>,
    generation: u64,
    install: super::install::Install,
    #[cfg(mobile)]
    install_unconfirmed: bool,
}

impl State {
    pub(in crate::settings) fn is_local(&self) -> bool {
        self.selected == Target::Local
    }

    pub(in crate::settings) fn ready(&self) -> bool {
        self.is_local() || (self.admission == Some(Admission::Compatible) && self.backend.is_some())
    }

    pub(in crate::settings) fn backend(&self) -> Option<&Backend> {
        (self.admission == Some(Admission::Compatible))
            .then_some(self.backend.as_ref())
            .flatten()
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    #[cfg(test)]
    pub(super) fn admission(&self) -> Option<Admission> {
        self.admission
    }

    #[cfg(test)]
    pub(super) fn selected_id(&self) -> Option<&str> {
        match &self.selected {
            Target::Local => None,
            Target::Remote(id) => Some(id.as_str()),
        }
    }

    pub(super) fn install(&self) -> &super::install::Install {
        &self.install
    }

    pub(super) fn install_mut(&mut self) -> &mut super::install::Install {
        &mut self.install
    }

    #[cfg(mobile)]
    pub(super) fn has_unresolved_write(&self) -> bool {
        self.install.has_unresolved_write() || self.install_unconfirmed
    }

    #[cfg(mobile)]
    pub(super) fn set_unconfirmed(&mut self, unconfirmed: bool) {
        self.install_unconfirmed = unconfirmed;
    }

    pub(in crate::settings) fn dismiss_picker(&mut self) -> bool {
        if !self.picker_open {
            return false;
        }
        self.picker_open = false;
        true
    }

    fn invalidate_remote(&mut self, keep_profile: bool) {
        #[cfg(mobile)]
        if self.install.has_unresolved_write() {
            self.install_unconfirmed = true;
        }
        self.generation = self.generation.wrapping_add(1);
        self.admit_flight = None;
        if !keep_profile {
            self.admitted_profile = None;
        }
        self.admission = None;
        self.backend = None;
        self.install.cancel_check();
        self.install = super::install::Install::default();
    }

    fn clear_remote(&mut self) {
        self.invalidate_remote(false);
    }

    pub(in crate::settings) fn note_failure(&mut self, error: RemoteAdmissionError) -> bool {
        if self.is_local() {
            return false;
        }
        // Keep `admitted_profile` so `sync` does not auto-loop; Retry clears it to re-bootstrap.
        self.invalidate_remote(true);
        self.admission = Some(match error {
            RemoteAdmissionError::Refused => Admission::Refused,
            RemoteAdmissionError::Unauthorized => Admission::Unauthorized,
            RemoteAdmissionError::Unreachable => Admission::Unreachable,
            RemoteAdmissionError::PinMismatch => Admission::PinMismatch,
        });
        true
    }

    pub(in crate::settings) fn select(&mut self, target: Target) -> bool {
        self.picker_open = false;
        if self.selected == target {
            return false;
        }
        if target != Target::Local {
            self.servers_confirmed = true;
        }
        self.selected = target;
        self.clear_remote();
        true
    }

    pub(in crate::settings) fn preselect(&mut self, prefs: &Preferences, target: Target) -> bool {
        let host = prefs.backend.as_ref().map(|b| b.client_id.clone());
        if self.host_authority != host {
            self.host_authority = host;
            self.clear_remote();
        }
        self.select(target)
    }

    pub(in crate::settings) fn profile(&self) -> Option<&RemoteServerProfile> {
        self.admitted_profile.as_ref()
    }

    pub(in crate::settings) fn retry(&mut self) -> bool {
        if self.is_local()
            || !matches!(
                self.admission,
                Some(Admission::Unauthorized | Admission::Unreachable)
            )
        {
            return false;
        }
        self.clear_remote();
        true
    }

    pub(super) fn available_servers(
        &self,
        prefs: &Preferences,
        support: ServersSupport,
    ) -> Vec<RemoteServerProfile> {
        let usable = match support {
            ServersSupport::Usable => true,
            ServersSupport::Pending => self.servers_confirmed,
            ServersSupport::Unsupported => false,
        };
        if usable && prefs.multi_backend() {
            prefs.remote_servers()
        } else {
            Vec::new()
        }
    }

    pub(in crate::settings) fn sync(
        &mut self,
        prefs: &Preferences,
        support: ServersSupport,
        wake: &rune::Waker,
    ) -> bool {
        let host = prefs.backend.as_ref().filter(|_| prefs.can_retry());
        let host_authority = host.map(|backend| backend.client_id.as_str());
        let mut changed = false;

        if host_authority != self.host_authority.as_deref() {
            self.host_authority = host_authority.map(str::to_owned);
            self.servers_confirmed = false;
            if !self.is_local()
                || self.picker_open
                || self.admit_flight.is_some()
                || self.backend.is_some()
            {
                self.selected = Target::Local;
                self.picker_open = false;
                self.clear_remote();
                changed = true;
            }
        }

        let effective_support = if !prefs.multi_backend() {
            ServersSupport::Unsupported
        } else {
            support
        };
        match effective_support {
            ServersSupport::Usable => {
                if !self.servers_confirmed {
                    self.servers_confirmed = true;
                    changed = true;
                }
            }
            ServersSupport::Unsupported => {
                if self.servers_confirmed {
                    self.servers_confirmed = false;
                    changed = true;
                }
            }
            ServersSupport::Pending => {}
        }

        let servers = self.available_servers(prefs, effective_support);
        if servers.is_empty() && self.picker_open {
            self.picker_open = false;
            changed = true;
        }

        let Target::Remote(selected_id) = &self.selected else {
            if self.admit_flight.is_some()
                || self.backend.is_some()
                || self.admitted_profile.is_some()
                || self.admission.is_some()
            {
                self.clear_remote();
                changed = true;
            }
            return changed;
        };

        if effective_support == ServersSupport::Unsupported {
            self.selected = Target::Local;
            self.picker_open = false;
            self.clear_remote();
            return true;
        }

        let profile = if prefs.state_loaded() {
            let Some(profile) = servers.iter().find(|server| server.id == *selected_id) else {
                self.selected = Target::Local;
                self.picker_open = false;
                self.clear_remote();
                return true;
            };
            Some(profile.clone())
        } else {
            self.admitted_profile.clone()
        };

        // Poll any in-flight admission before checking whether a new admission is needed.
        let flight_done = match &self.admit_flight {
            Some((gen_id, _, rx)) => match rx.try_recv() {
                Ok(result) => Some((*gen_id, result)),
                Err(codenomad_client::TryRecvError::Closed) => {
                    Some((*gen_id, Err(RemoteAdmissionError::Unreachable)))
                }
                Err(codenomad_client::TryRecvError::Empty) => None,
            },
            None => None,
        };
        if let Some((gen_id, result)) = flight_done {
            self.admit_flight = None;
            if gen_id == self.generation {
                match result {
                    Ok(remote_backend) => {
                        self.backend = Some(remote_backend);
                        self.admission = Some(Admission::Compatible);
                    }
                    Err(RemoteAdmissionError::Refused) => {
                        self.backend = None;
                        self.admission = Some(Admission::Refused);
                    }
                    Err(RemoteAdmissionError::Unauthorized) => {
                        self.backend = None;
                        self.admission = Some(Admission::Unauthorized);
                    }
                    Err(RemoteAdmissionError::Unreachable) => {
                        self.backend = None;
                        self.admission = Some(Admission::Unreachable);
                    }
                    Err(RemoteAdmissionError::PinMismatch) => {
                        self.backend = None;
                        self.admission = Some(Admission::PinMismatch);
                    }
                }
                changed = true;
            }
        }

        let Some(profile) = profile else {
            if (host.is_none() || prefs.is_transport_lost())
                && (self.admission != Some(Admission::Unreachable)
                    || self.backend.is_some()
                    || self.admit_flight.is_some())
            {
                self.clear_remote();
                self.admission = Some(Admission::Unreachable);
                changed = true;
            }
            return changed;
        };

        let same_target = self
            .admitted_profile
            .as_ref()
            .is_some_and(|current| same_destination(current, &profile));
        if !same_target {
            if let Some(host_backend) = host.filter(|_| {
                !prefs.is_transport_lost() && effective_support == ServersSupport::Usable
            }) {
                self.clear_remote();
                self.admitted_profile = Some(profile.clone());
                self.admission = Some(Admission::Admitting);
                let gen_id = self.generation;
                let (cancel, cancelled) = bounded(1);
                let (out, rx) = bounded(1);
                self.admit_flight = Some((gen_id, cancel, rx));
                let host_backend = host_backend.clone();
                let wake = wake.clone();
                platform::spawn(async move {
                    if let Some(result) = platform::reads::cancellable(
                        &cancelled,
                        admit_profile(&host_backend, &profile),
                    )
                    .await
                        && out.send(result).await.is_ok()
                    {
                        wake();
                    }
                });
                changed = true;
            } else if host.is_none() || prefs.is_transport_lost() {
                if self.admission != Some(Admission::Unreachable)
                    || self.backend.is_some()
                    || self.admit_flight.is_some()
                    || self.admitted_profile.is_some()
                {
                    self.clear_remote();
                    self.admission = Some(Admission::Unreachable);
                    changed = true;
                }
            } else if self.backend.is_some()
                || self.admit_flight.is_some()
                || self.admitted_profile.is_some()
            {
                self.clear_remote();
                self.admission = Some(Admission::Admitting);
                changed = true;
            }
        } else if matches!(
            self.admission,
            Some(Admission::Compatible | Admission::Admitting)
        ) && (host.is_none() || prefs.is_transport_lost())
        {
            self.clear_remote();
            self.admission = Some(Admission::Unreachable);
            changed = true;
        }

        changed
    }

    pub(in crate::settings) fn selector_view<S: 'static, P: ServerPicker + 'static>(
        &self,
        prefs: &Preferences,
        support: ServersSupport,
        shared: &Rc<RefCell<Preferences>>,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut P,
    ) -> Option<El> {
        let trigger_key = format!("{}-trigger", P::KEY);
        let servers = self.available_servers(prefs, support);
        if servers.is_empty() {
            return None;
        }
        let title = t("settings.opencode.server.title");
        let local_label = crate::settings::HostKind::classify(prefs.backend.as_ref(), None)
            .label()
            .to_owned();
        let mut labels: Vec<String> = Vec::with_capacity(servers.len() + 1);
        let mut targets: Vec<Target> = Vec::with_capacity(servers.len() + 1);
        labels.push(local_label);
        targets.push(Target::Local);
        for server in &servers {
            labels.push(display_name(server, &servers));
            targets.push(Target::Remote(server.id.clone()));
        }
        let selected_index = targets
            .iter()
            .position(|candidate| candidate == &self.selected)
            .unwrap_or(0);
        let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let current = label_refs.get(selected_index).copied();

        let toggle = move |s: &mut S| {
            let state = access(s).picker();
            state.picker_open = !state.picker_open;
            true
        };
        let press = toggle;
        let targets_for_choose = targets;
        let shared = shared.clone();
        let trigger = chrome::build_stacked_picker(
            chrome::stepping_picker(P::KEY, title, &label_refs)
                .selected_index(Some(selected_index))
                .open(self.picker_open)
                .on_toggle(move |s| {
                    press(s);
                })
                .on_close(move |s| {
                    access(s).picker().picker_open = false;
                })
                .on_choose_index(move |s, index, _, _| {
                    if let Some(target) = targets_for_choose.get(index).cloned() {
                        let mut prefs = shared.borrow_mut();
                        let page = access(s);
                        page.choose(&mut prefs, target.clone());
                        // A refused switch keeps what the page still shows.
                        if page.picker().selected == target {
                            prefs.server_choices.pick(P::KEY, target);
                        }
                    }
                }),
            layers,
        );
        #[cfg(target_arch = "wasm32")]
        let trigger = trigger.description(current.unwrap_or(""));
        #[cfg(not(target_arch = "wasm32"))]
        let _ = current;

        Some(chrome::card(
            col()
                .full_width()
                .separate(Space::Sm)
                .on_key(move |s, event, tx| {
                    event.key == rune::Key::Enter
                        && event.mods == rune::Mods::default()
                        && !tx.key_repeat()
                        && !access(s).picker().picker_open
                        && tx.focused() == Some(trigger_key.as_str())
                        && toggle(s)
                })
                .child(chrome::picker_row(title, None, trigger)),
        ))
    }

    pub(in crate::settings) fn status_card_view<S: 'static, P: ServerPicker + 'static>(
        &self,
        prefs: &Preferences,
        access: fn(&mut S) -> &mut P,
    ) -> El {
        let admission = self.admission.unwrap_or(Admission::Admitting);
        let (message_key, is_error, can_retry) = match admission {
            Admission::Refused => ("remoteRestore.refused", true, false),
            Admission::Unauthorized => ("authRecovery.title", true, true),
            Admission::Unreachable => ("remoteRestore.unreachable", true, true),
            Admission::PinMismatch => ("remoteBrowse.tlsPinMismatch", true, false),
            Admission::Admitting | Admission::Compatible => {
                ("remoteRestore.admitting", false, false)
            }
        };
        let message = if is_error {
            rune_theme_codenomad::feedback::inline_error(t(message_key))
                .key("opencode-remote-status")
        } else {
            text(t(message_key))
                .text_role(TextRole::Small)
                .full_width()
                .wrap()
                .role("status")
                .key("opencode-remote-status")
        };
        let mut card = col().full_width().separate(Space::Sm).child(message);
        if can_retry {
            let disabled = !prefs.can_retry() || prefs.is_transport_lost();
            card = card.child(
                layout::action_row().child(
                    chrome::secondary_action(
                        t("settings.opencode.update.retry"),
                        disabled,
                        move |s: &mut S| {
                            access(s).retry();
                        },
                    )
                    .key("opencode-remote-retry"),
                ),
            );
        }
        chrome::card(card)
    }
}
