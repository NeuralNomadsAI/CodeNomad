//! Preferences -> Servers, matching Solid `ServersSettingsSection` + `ServerAddField` + `ServerEditor`.
use super::preferences::{Owner, Preferences};
use crate::{platform, strings::t};
use codenomad_client::{
    Receiver, bounded,
    pairing::looks_like_pairing_link,
    settings::servers::{
        self, CodeNomadLink, RemoteServerProfile, ServerError, SshConfig, carries_credentials,
        classify_link, display_name, link_default_name, new_server_id, valid_ssh_host,
    },
};
use rune::{El, TextEdit, col, text};
use rune_theme_codenomad::{
    Space, TextRole, info_trigger,
    layout::{self, Layout},
    settings as chrome,
};
use std::{
    cell::Cell,
    rc::{Rc, Weak},
};

pub(super) struct OpenRequest {
    pub(super) profile: RemoteServerProfile,
    pub(super) binding: u64,
    pub(super) allow_secrets: bool,
    pub(super) receipt: Weak<Cell<Option<bool>>>,
}

#[derive(Clone, Default)]
struct ServerEditorDraft {
    original: Option<RemoteServerProfile>,
    return_focus: String,
    name: TextEdit,
    base_url: TextEdit,
    ssh_host: TextEdit,
    skip_tls_verify: bool,
    confirm_change: bool,
    error: Option<&'static str>,
    url_help_open: bool,
    ssh_help_open: bool,
    ssh_aliases: layout::ComboboxState,
    aliases: Vec<layout::ComboboxOption>,
    alias_read: Option<(u64, Receiver<Vec<String>>)>,
    tls_help_open: bool,
}

impl ServerEditorDraft {
    fn target_edited(&mut self) {
        self.confirm_change = false;
        self.error = None;
        self.skip_tls_verify = false;
    }

    /// One pinned « i » tooltip at a time: the overlay draws a single tooltip.
    fn close_help(&mut self) {
        self.url_help_open = false;
        self.ssh_help_open = false;
        self.tls_help_open = false;
    }
}

enum FlightResult {
    Saved {
        snapshot: serde_json::Value,
        close_editor: bool,
    },
    InlineFailed {
        error: ServerError,
        tls_url: Option<String>,
        server_name: Option<String>,
        snapshot: Option<serde_json::Value>,
        uncertain: bool,
    },
    EditorFailed {
        error: ServerError,
        snapshot: Option<serde_json::Value>,
        uncertain: bool,
    },
    RowRemoved {
        outcome: Result<(serde_json::Value, Option<ServerError>), ServerError>,
        uncertain: bool,
    },
}

#[derive(Default)]
pub(super) struct Servers {
    add_input: TextEdit,
    add_error: Option<&'static str>,
    add_error_server: Option<String>,
    tls_failed_for: Option<String>,
    add_skip_tls: bool,
    row_error: Option<&'static str>,
    busy: bool,
    unconfirmed: bool,
    editor_open: bool,
    editor: ServerEditorDraft,
    confirm_remove: Option<RemoteServerProfile>,
    flight: Option<Receiver<FlightResult>>,
    flight_binding: u64,
    opening: Option<Rc<Cell<Option<bool>>>>,
    opened: bool,
    #[cfg(any(test, feature = "test-support"))]
    fixture_manageable: bool,
}

impl Servers {
    #[cfg(mobile)]
    pub(super) fn has_unresolved_write(&self) -> bool {
        self.busy || self.unconfirmed
    }

    pub(super) fn dismiss_overlay(&mut self) -> bool {
        if self.editor.ssh_aliases.is_open() {
            self.editor.ssh_aliases.close();
            return true;
        }
        if self.confirm_remove.take().is_some() {
            return true;
        }
        if self.editor_open {
            self.editor_open = false;
            self.editor = ServerEditorDraft::default();
            return true;
        }
        false
    }

    pub(super) fn close(&mut self) {
        self.editor_open = false;
        self.editor = ServerEditorDraft::default();
        self.confirm_remove = None;
        self.add_input = TextEdit::default();
        self.clear_add_error();
        self.row_error = None;
        self.opening = None;
        self.opened = false;
    }

    fn clear_add_error(&mut self) {
        self.add_error = None;
        self.add_error_server = None;
        self.tls_failed_for = None;
        self.add_skip_tls = false;
    }

    fn can_open(prefs: &Preferences, interactive: bool) -> bool {
        interactive
            && prefs.multi_backend()
            && prefs.can_retry()
            && !prefs.transport_lost()
            && prefs.main_wake.is_some()
    }

    fn open(&mut self, prefs: &mut Preferences, profile: RemoteServerProfile, allow_secrets: bool) {
        if !Self::can_open(prefs, true)
            || !prefs
                .remote_servers()
                .iter()
                .any(|saved| servers::same_destination(saved, &profile))
        {
            return;
        }
        let receipt = Rc::new(Cell::new(None));
        self.row_error = None;
        prefs.server_open = Some(OpenRequest {
            profile,
            binding: prefs.binding_epoch(),
            allow_secrets,
            receipt: Rc::downgrade(&receipt),
        });
        self.opening = Some(receipt);
        if let Some(wake) = &prefs.main_wake {
            wake();
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn fixture(&mut self) {
        self.fixture_manageable = true;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn fixture_enabled(&self) -> bool {
        self.fixture_manageable
    }

    pub(super) fn poll(&mut self, prefs: &mut Preferences, active: bool) -> bool {
        let mut changed = false;
        if let Some(result) = self.opening.as_ref().and_then(|receipt| receipt.get()) {
            self.opening = None;
            if active && !result {
                self.row_error = Some(ServerError::Unreachable.error_key());
            }
            self.opened = active && result;
            changed = true;
        }
        if let Some((binding, rx)) = &self.editor.alias_read {
            match rx.try_recv() {
                Ok(hosts) if active && *binding == prefs.binding_epoch() => {
                    self.editor.aliases = hosts
                        .into_iter()
                        .map(|host| layout::ComboboxOption::new(host.clone(), host))
                        .collect();
                    self.editor.alias_read = None;
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Empty)
                    if active && *binding == prefs.binding_epoch() => {}
                _ => self.editor.alias_read = None,
            }
        }
        if let Some(rx) = &self.flight {
            match rx.try_recv() {
                Ok(result) => {
                    self.flight = None;
                    self.busy = false;
                    if self.flight_binding != prefs.binding_epoch() {
                        return true;
                    }
                    match result {
                        FlightResult::Saved {
                            snapshot,
                            close_editor,
                        } => {
                            if close_editor {
                                self.editor_open = false;
                                self.editor = ServerEditorDraft::default();
                            } else {
                                self.add_input = TextEdit::default();
                                self.clear_add_error();
                            }
                            self.row_error = None;
                            self.unconfirmed = false;
                            prefs.apply_remote_servers_snapshot(snapshot);
                        }
                        FlightResult::InlineFailed {
                            error,
                            tls_url,
                            server_name,
                            snapshot,
                            uncertain,
                        } => {
                            if let Some(snapshot) = snapshot {
                                prefs.apply_remote_servers_snapshot(snapshot);
                            } else if uncertain || error == ServerError::Conflict {
                                prefs.invalidate_remote_servers();
                            }
                            if uncertain {
                                self.unconfirmed = true;
                            }
                            if active {
                                self.add_error = Some(error.error_key());
                                self.add_error_server = server_name;
                                self.tls_failed_for = tls_url;
                                if self.tls_failed_for.is_none() {
                                    self.add_skip_tls = false;
                                }
                            }
                        }
                        FlightResult::EditorFailed {
                            error,
                            snapshot,
                            uncertain,
                        } => {
                            if let Some(snapshot) = snapshot {
                                prefs.apply_remote_servers_snapshot(snapshot);
                            } else if uncertain || error == ServerError::Conflict {
                                prefs.invalidate_remote_servers();
                            }
                            if uncertain {
                                self.unconfirmed = true;
                            }
                            if active {
                                if self.editor_open {
                                    self.editor.error = Some(error.error_key());
                                    self.editor.confirm_change = false;
                                } else {
                                    self.row_error = Some(error.error_key());
                                }
                            }
                        }
                        FlightResult::RowRemoved { outcome, uncertain } => match outcome {
                            Ok((snapshot, cleanup_error)) => {
                                self.confirm_remove = None;
                                self.row_error = cleanup_error.map(ServerError::error_key);
                                self.unconfirmed = false;
                                prefs.apply_remote_servers_snapshot(snapshot);
                            }
                            Err(err) => {
                                self.confirm_remove = None;
                                if uncertain {
                                    self.unconfirmed = true;
                                }
                                if uncertain || err == ServerError::Conflict {
                                    prefs.invalidate_remote_servers();
                                }
                                if active {
                                    self.row_error = Some(err.error_key());
                                }
                            }
                        },
                    }
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Closed) => {
                    self.flight = None;
                    self.busy = false;
                    self.unconfirmed = true;
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Empty) => {}
            }
        }
        changed
    }

    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    pub(super) fn take_opened(&mut self) -> bool {
        std::mem::take(&mut self.opened)
    }

    fn open_editor(&mut self, initial: Option<&RemoteServerProfile>, prefs: &Preferences) {
        self.confirm_remove = None;
        self.editor = match initial {
            Some(profile) => ServerEditorDraft {
                original: Some(profile.clone()),
                return_focus: format!("server-edit-{}", profile.id),
                name: TextEdit::new(&profile.name),
                base_url: TextEdit::new(&profile.base_url),
                ssh_host: TextEdit::new(profile.ssh.as_ref().map_or("", |ssh| ssh.host.as_str())),
                skip_tls_verify: profile.skip_tls_verify,
                ..ServerEditorDraft::default()
            },
            None => ServerEditorDraft {
                return_focus: "servers-add-ssh".to_owned(),
                ..ServerEditorDraft::default()
            },
        };
        self.editor_open = true;
        if let Some(backend) = prefs.backend.clone() {
            let (out, rx) = bounded(1);
            self.editor.alias_read = Some((prefs.binding_epoch(), rx));
            let wake = prefs
                .window_wake
                .clone()
                .or_else(|| prefs.main_wake.clone());
            platform::spawn(async move {
                if let Some(hosts) =
                    codenomad_client::runtime::until_closed(&out, servers::list_ssh_hosts(&backend))
                        .await
                {
                    let _ = out.send(hosts).await;
                    if let Some(wake) = wake {
                        wake();
                    }
                }
            });
        }
    }

    fn submit_inline(
        &mut self,
        prefs: &Preferences,
        secret_entry_allowed: bool,
        wake: Option<rune::Waker>,
    ) {
        if self.busy {
            return;
        }
        let value = self.add_input.text.trim().to_owned();
        if value.is_empty() {
            return;
        }
        self.add_error = None;
        self.add_error_server = None;
        if carries_credentials(&value) {
            self.add_input = TextEdit::default();
            self.add_error = Some(ServerError::Credentials.error_key());
            return;
        }
        let Some(link) = classify_link(&value) else {
            let error = if looks_like_pairing_link(&value) {
                ServerError::PairingLinkInvalid
            } else {
                ServerError::Invalid
            };
            self.add_error = Some(error.error_key());
            return;
        };
        if matches!(link, CodeNomadLink::Pairing { .. }) && !secret_entry_allowed {
            self.add_input = TextEdit::default();
            self.add_error = Some(ServerError::SecretEntryForbidden.error_key());
            return;
        }
        let Some(backend) = prefs.backend.clone() else {
            self.add_error = Some(ServerError::Unreachable.error_key());
            return;
        };
        if prefs.saved(Owner::State).is_none() {
            self.add_error = Some(ServerError::Save.error_key());
            return;
        }
        let (base_url, pairing_entry, tls_pin) = match link {
            CodeNomadLink::Address { base_url } => (base_url, None, None),
            CodeNomadLink::Pairing {
                base_url,
                entry_url,
                tls_pin,
            } => (base_url, Some(entry_url), tls_pin),
        };
        let skip_tls_verify = pairing_entry.is_none()
            && self.tls_failed_for.as_deref() == Some(base_url.as_str())
            && self.add_skip_tls;
        if pairing_entry.is_some() {
            self.add_input = TextEdit::default();
        }
        let Some(id) = new_server_id() else {
            self.add_error = Some(ServerError::Save.error_key());
            return;
        };
        let name = link_default_name(&base_url);
        let (tx, rx) = bounded(1);
        self.flight = Some(rx);
        self.flight_binding = prefs.binding_epoch();
        self.busy = true;
        #[cfg(mobile)]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            let result = async {
                let normalized = if pairing_entry.is_some() {
                    base_url.clone()
                } else {
                    match servers::probe_with_pin(
                        &backend,
                        &base_url,
                        skip_tls_verify,
                        tls_pin.as_ref(),
                    )
                    .await
                    {
                        Ok(url) => url,
                        Err(err) => {
                            return FlightResult::InlineFailed {
                                error: err,
                                tls_url: (err == ServerError::TlsError && pairing_entry.is_none())
                                    .then_some(base_url.clone()),
                                server_name: pairing_entry
                                    .as_ref()
                                    .map(|_| link_default_name(&base_url)),
                                snapshot: None,
                                uncertain: false,
                            };
                        }
                    }
                };
                #[cfg(mobile)]
                if crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                    .await
                    .is_err()
                {
                    return FlightResult::InlineFailed {
                        error: ServerError::Save,
                        tls_url: None,
                        server_name: None,
                        snapshot: None,
                        uncertain: false,
                    };
                }
                let draft = RemoteServerProfile {
                    id,
                    name,
                    base_url: normalized.clone(),
                    skip_tls_verify,
                    tls_pin,
                    ssh: None,
                    extra: Default::default(),
                };
                let paired = pairing_entry.is_some();
                let snapshot = match save_server_profile(
                    &backend,
                    None,
                    draft,
                    pairing_entry.as_deref(),
                    false,
                )
                .await
                {
                    Ok(snapshot) => snapshot,
                    Err(err) => {
                        return FlightResult::InlineFailed {
                            uncertain: matches!(err, ServerError::Save | ServerError::Unreachable),
                            error: err,
                            tls_url: None,
                            server_name: paired.then(|| link_default_name(&normalized)),
                            snapshot: None,
                        };
                    }
                };
                FlightResult::Saved {
                    snapshot,
                    close_editor: false,
                }
            }
            .await;
            let _ = tx.send(result).await;
            if let Some(wake) = wake {
                wake();
            }
        });
    }

    fn submit_editor(
        &mut self,
        prefs: &Preferences,
        secret_entry_allowed: bool,
        wake: Option<rune::Waker>,
    ) {
        if self.busy || !self.editor_open {
            return;
        }
        let editor = &mut self.editor;
        let raw_url = editor.base_url.text.trim().to_owned();
        if raw_url.is_empty() {
            editor.error = Some(ServerError::Required.error_key());
            return;
        }
        if carries_credentials(&raw_url) {
            editor.base_url = TextEdit::default();
            editor.error = Some(ServerError::Credentials.error_key());
            return;
        }
        let Some(link) = classify_link(&raw_url) else {
            editor.error = Some(ServerError::Invalid.error_key());
            return;
        };
        if matches!(link, CodeNomadLink::Pairing { .. }) && !secret_entry_allowed {
            editor.base_url = TextEdit::default();
            editor.error = Some(ServerError::SecretEntryForbidden.error_key());
            return;
        }
        let ssh_trimmed = editor.ssh_host.text.trim().to_owned();
        let ssh = if ssh_trimmed.is_empty() {
            None
        } else if valid_ssh_host(&ssh_trimmed) {
            Some(SshConfig { host: ssh_trimmed })
        } else {
            editor.error = Some(ServerError::Invalid.error_key());
            return;
        };
        let Some(backend) = prefs.backend.clone() else {
            editor.error = Some(ServerError::Unreachable.error_key());
            return;
        };
        if prefs.saved(Owner::State).is_none() {
            editor.error = Some(ServerError::Save.error_key());
            return;
        }
        let (base_url, pairing_entry) = match link {
            CodeNomadLink::Address { base_url } => (base_url, None),
            CodeNomadLink::Pairing {
                base_url,
                entry_url,
                ..
            } => (base_url, Some(entry_url)),
        };
        // The relay publishes a replacement pin only after pairing on an existing origin.
        // Changing the route to that origin does not change its certificate identity.
        let tls_pin = match editor.original.as_ref().filter(|original| {
            matches!(classify_link(&original.base_url), Some(CodeNomadLink::Address { base_url: old }) if old == base_url)
        }) {
            Some(original) => original.tls_pin.clone(),
            None => None,
        };
        let skip_tls_verify = if pairing_entry.is_some() || tls_pin.is_some() {
            false
        } else {
            editor.skip_tls_verify
        };
        let Some(id) = editor
            .original
            .as_ref()
            .map(|s| s.id.clone())
            .or_else(new_server_id)
        else {
            editor.error = Some(ServerError::Save.error_key());
            return;
        };
        let name_trimmed = editor.name.text.trim().to_owned();
        let name = if let Some(original) = &editor.original
            && original.name.trim() == name_trimmed
        {
            original.name.clone()
        } else if !name_trimmed.is_empty() {
            name_trimmed
        } else {
            link_default_name(&base_url)
        };
        let target_changed = editor.original.as_ref().is_some_and(|prev| {
            (prev.base_url.trim() != raw_url && prev.base_url != base_url)
                || prev.skip_tls_verify != skip_tls_verify
                || prev.tls_pin != tls_pin
                || prev.ssh != ssh
        });
        if target_changed && !editor.confirm_change {
            editor.confirm_change = true;
            editor.error = None;
            return;
        }
        let needs_probe = pairing_entry.is_none()
            && ssh.is_none()
            && (editor.original.is_none() || target_changed);
        if pairing_entry.is_some() {
            editor.base_url = TextEdit::default();
        }
        editor.confirm_change = false;
        editor.error = None;
        let original = editor.original.clone();
        let (tx, rx) = bounded(1);
        self.flight = Some(rx);
        self.flight_binding = prefs.binding_epoch();
        self.busy = true;
        #[cfg(mobile)]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            let result = async {
                let normalized = if needs_probe {
                    match servers::probe_with_pin(
                        &backend,
                        &base_url,
                        skip_tls_verify,
                        tls_pin.as_ref(),
                    )
                    .await
                    {
                        Ok(url) => url,
                        Err(err) => {
                            return FlightResult::EditorFailed {
                                error: err,
                                snapshot: None,
                                uncertain: false,
                            };
                        }
                    }
                } else {
                    base_url
                };
                #[cfg(mobile)]
                if crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                    .await
                    .is_err()
                {
                    return FlightResult::EditorFailed {
                        error: ServerError::Save,
                        snapshot: None,
                        uncertain: false,
                    };
                }
                let draft = RemoteServerProfile {
                    id,
                    name,
                    base_url: normalized,
                    skip_tls_verify,
                    tls_pin,
                    ssh,
                    extra: Default::default(),
                };
                let snapshot = match save_server_profile(
                    &backend,
                    original.as_ref(),
                    draft,
                    pairing_entry.as_deref(),
                    target_changed,
                )
                .await
                {
                    Ok(snapshot) => snapshot,
                    Err(err) => {
                        return FlightResult::EditorFailed {
                            uncertain: matches!(err, ServerError::Save | ServerError::Unreachable),
                            error: err,
                            snapshot: None,
                        };
                    }
                };
                FlightResult::Saved {
                    snapshot,
                    close_editor: true,
                }
            }
            .await;
            let _ = tx.send(result).await;
            if let Some(wake) = wake {
                wake();
            }
        });
    }

    fn remove_server(
        &mut self,
        profile: RemoteServerProfile,
        prefs: &Preferences,
        wake: Option<rune::Waker>,
    ) {
        if self.busy {
            return;
        }
        let Some(backend) = prefs.backend.clone() else {
            self.row_error = Some(ServerError::Save.error_key());
            return;
        };
        if prefs.saved(Owner::State).is_none() {
            self.row_error = Some(ServerError::Save.error_key());
            return;
        }
        self.row_error = None;
        let (tx, rx) = bounded(1);
        self.flight = Some(rx);
        self.flight_binding = prefs.binding_epoch();
        self.busy = true;
        #[cfg(mobile)]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            let (outcome, uncertain) = async {
                #[cfg(mobile)]
                if crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                    .await
                    .is_err()
                {
                    return (Err(ServerError::Save), false);
                }
                match remove_saved_profile(&backend, &profile).await {
                    Ok(removed) => (Ok(removed), false),
                    Err(err) => {
                        let uncertain = matches!(err, ServerError::Save | ServerError::Unreachable);
                        (Err(err), uncertain)
                    }
                }
            }
            .await;
            let _ = tx
                .send(FlightResult::RowRemoved { outcome, uncertain })
                .await;
            if let Some(wake) = wake {
                wake();
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn view<S: 'static>(
        &self,
        shared: &std::rc::Rc<std::cell::RefCell<Preferences>>,
        usable: bool,
        manageable: bool,
        secret_entry_allowed: bool,
        selection_available: bool,
        interactive: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) -> El {
        #[cfg(any(test, feature = "test-support"))]
        let manageable = manageable || self.fixture_manageable;
        #[cfg(any(test, feature = "test-support"))]
        let usable = usable || self.fixture_manageable;
        if !usable {
            return col().full_width();
        }
        let prefs = shared.borrow();
        let wake = prefs
            .window_wake
            .clone()
            .or_else(|| prefs.main_wake.clone());
        let state_loaded = prefs.saved(Owner::State).is_some();
        #[cfg(any(test, feature = "test-support"))]
        let selection_available = selection_available || self.fixture_manageable;
        let can_open = selection_available && Self::can_open(&prefs, interactive);
        let list = prefs.remote_servers();
        drop(prefs);

        let mut content = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::heading_with_icon(
                "server",
                t("folderSelection.servers.title"),
            ));

        if manageable {
            let add_shared = shared.clone();
            let ssh_shared = shared.clone();
            let add_wake = wake.clone();
            let can_mutate = interactive && state_loaded && !self.busy;
            let can_submit = can_mutate && !self.add_input.text.trim().is_empty();
            let label = t("folderSelection.browseMenu.addField");
            let mut add_bar = chrome::input_with_actions(
                layout::hinted_literal_field(&self.add_input, label)
                    .label(label)
                    .disabled(!can_mutate)
                    .on_edit(move |s: &mut S| &mut access(s).add_input)
                    .on_change(move |s, _| access(s).clear_add_error())
                    .build(&rune_theme_codenomad::field_kit(layout::dark()))
                    .key("servers-add-input"),
                [
                    chrome::server_action_icon_button(
                        "plus",
                        t("folderSelection.browseMenu.add"),
                        !can_submit,
                        move |s: &mut S| {
                            if !interactive {
                                return;
                            }
                            let prefs = add_shared.borrow();
                            access(s).submit_inline(&prefs, secret_entry_allowed, add_wake.clone());
                        },
                    )
                    .key("servers-add-submit"),
                    chrome::server_action_icon_button(
                        "terminal",
                        t("settings.servers.addSsh"),
                        !can_mutate,
                        move |s: &mut S| {
                            if !interactive {
                                return;
                            }
                            access(s).open_editor(None, &ssh_shared.borrow());
                        },
                    )
                    .key("servers-add-ssh"),
                ],
            );

            let enter_shared = shared.clone();
            let enter_wake = wake.clone();
            add_bar = add_bar.on_key(move |s: &mut S, event, tx| {
                if interactive
                    && event.mods == rune::Mods::default()
                    && event.key == rune::Key::Enter
                    && !tx.key_repeat()
                    && tx.focused() == Some("servers-add-input")
                {
                    let prefs = enter_shared.borrow();
                    access(s).submit_inline(&prefs, secret_entry_allowed, enter_wake.clone());
                    return true;
                }
                false
            });
            content = content.child(add_bar);

            if let Some(err_key) = self.add_error {
                let message = match &self.add_error_server {
                    Some(name) => format!("{name} · {}", t(err_key)),
                    None => t(err_key).to_owned(),
                };
                content = content.child(rune_theme_codenomad::feedback::inline_error(&message));
            }
            if self.tls_failed_for.is_some() {
                content = content.child(
                    rune_theme_codenomad::selection_controls::Checkbox::setting_row(
                        t("folderSelection.browseMenu.skipTls"),
                        self.add_skip_tls,
                    )
                    .disabled(!can_mutate)
                    .on_toggle(move |s: &mut S| {
                        if !interactive {
                            return;
                        }
                        let servers = access(s);
                        servers.add_skip_tls = !servers.add_skip_tls;
                    })
                    .build(),
                );
            }
        }

        if let Some(err_key) = self.row_error {
            content = content.child(rune_theme_codenomad::feedback::inline_error(t(err_key)));
        }

        if let Some(target) = &self.confirm_remove {
            let target_title = display_name(target, &list);
            let prompt =
                t("folderSelection.remoteProject.removeConfirm").replace("{name}", &target_title);
            let remove_profile = target.clone();
            let remove_shared = shared.clone();
            let remove_wake = wake.clone();
            content = content.child(
                col()
                    .key("server-confirm-remove")
                    .full_width()
                    .separate(Space::Xs)
                    .child(rune_theme_codenomad::feedback::inline_alert(prompt))
                    .child(rune_theme_codenomad::button::confirm_footer(
                        chrome::secondary_action(
                            t("folderSelection.servers.dialog.cancel"),
                            !interactive || self.busy,
                            move |s: &mut S| access(s).confirm_remove = None,
                        )
                        .autofocus(),
                        layout::danger_button(
                            t("folderSelection.servers.remove"),
                            !interactive || !state_loaded || self.busy,
                            move |s: &mut S| {
                                if !interactive {
                                    return;
                                }
                                let prefs = remove_shared.borrow();
                                access(s).remove_server(
                                    remove_profile.clone(),
                                    &prefs,
                                    remove_wake.clone(),
                                );
                            },
                        ),
                    )),
            );
        }

        if list.is_empty() {
            content = content.child(rune_theme_codenomad::feedback::empty_box(t(
                "folderSelection.servers.empty.title",
            )));
        } else {
            let mut rows = Vec::with_capacity(list.len());
            for server in &list {
                let title = display_name(server, &list);
                let open_label = format!("{}: {title}", t("settings.servers.open"));
                let open_shared = shared.clone();
                let open_profile = server.clone();
                let mut actions = vec![
                    chrome::server_action_icon_button(
                        "external-link",
                        &open_label,
                        !can_open,
                        move |s: &mut S| {
                            if can_open {
                                access(s).open(
                                    &mut open_shared.borrow_mut(),
                                    open_profile.clone(),
                                    secret_entry_allowed,
                                );
                            }
                        },
                    )
                    .key(format!("server-open-{}", server.id)),
                ];
                if manageable {
                    let edit_label =
                        format!("{}: {title}", t("folderSelection.remoteProject.edit"));
                    let edit_profile = server.clone();
                    let edit_shared = shared.clone();
                    actions.push(
                        chrome::server_action_icon_button(
                            "pencil",
                            &edit_label,
                            !interactive || !state_loaded || self.busy,
                            move |s: &mut S| {
                                if !interactive {
                                    return;
                                }
                                access(s).open_editor(Some(&edit_profile), &edit_shared.borrow());
                            },
                        )
                        .key(format!("server-edit-{}", server.id)),
                    );
                    let remove_label = format!("{}: {title}", t("folderSelection.servers.remove"));
                    let remove_profile = server.clone();
                    actions.push(
                        chrome::server_action_icon_button(
                            "trash-2",
                            &remove_label,
                            !interactive || !state_loaded || self.busy,
                            move |s: &mut S| {
                                if !interactive {
                                    return;
                                }
                                let servers = access(s);
                                if !servers.busy {
                                    servers.confirm_remove = Some(remove_profile.clone());
                                }
                            },
                        )
                        .key(format!("server-remove-{}", server.id)),
                    );
                }
                rows.push(chrome::server_row(
                    format!("remote-server-{}", server.id),
                    &title,
                    &server.base_url,
                    actions,
                ));
            }
            content = content.child(chrome::divided_rows(rows));
        }

        if self.editor_open {
            let editor = &self.editor;
            let dialog_title = t(if editor.original.is_some() {
                "folderSelection.remoteProject.edit"
            } else {
                "folderSelection.browseMenu.add"
            });
            let save_shared = shared.clone();
            let save_wake = wake.clone();
            let mut ssh_layers = Vec::new();
            let aliases = (!editor.aliases.is_empty()).then(|| {
                layout::combobox(
                    "server-editor-ssh-aliases",
                    t("rune.servers.sshAliases"),
                    t("rune.servers.sshAliases"),
                    &editor.ssh_aliases,
                    &editor.aliases,
                    move |s: &mut S| &mut access(s).editor.ssh_aliases,
                )
                .disabled(!interactive || self.busy)
                .on_choose(move |s, host, tx| {
                    let editor = &mut access(s).editor;
                    editor.ssh_host = TextEdit::new(host);
                    editor.target_edited();
                    tx.focus("server-editor-ssh", true);
                })
                .build(&rune_theme_codenomad::kit(layout::dark()), &mut ssh_layers)
            });
            let mut body = col()
                .full_width()
                .separate(Space::Sm)
                .child(
                    col()
                        .full_width()
                        .separate(Space::Xxs)
                        .child(chrome::label_with_info(
                            text(t("settings.servers.dialog.url")).text_role(TextRole::Label),
                            info_trigger::tip(
                                t("settings.servers.dialog.url"),
                                t("folderSelection.servers.dialog.urlHint"),
                                editor.url_help_open,
                                move |s: &mut S| {
                                    if !interactive {
                                        return;
                                    }
                                    let e = &mut access(s).editor;
                                    let open = !e.url_help_open;
                                    e.close_help();
                                    e.url_help_open = open;
                                },
                            ),
                        ))
                        .child(
                            layout::hinted_literal_field(
                                &editor.base_url,
                                t("folderSelection.servers.dialog.urlPlaceholder"),
                            )
                            .label(t("settings.servers.dialog.url"))
                            .disabled(!interactive || self.busy)
                            .on_edit(move |s: &mut S| &mut access(s).editor.base_url)
                            .on_change(move |s, _| access(s).editor.target_edited())
                            .build(&rune_theme_codenomad::field_kit(layout::dark()))
                            .key("server-editor-url"),
                        ),
                )
                .child(
                    col()
                        .full_width()
                        .separate(Space::Xxs)
                        .child(text(t("settings.servers.dialog.name")).text_role(TextRole::Label))
                        .child(chrome::text_field(
                            &editor.name,
                            "server-editor-name",
                            t("settings.servers.dialog.name"),
                            t("folderSelection.servers.dialog.namePlaceholder"),
                            false,
                            !interactive || self.busy,
                            move |s: &mut S| &mut access(s).editor.name,
                        )),
                )
                .child(
                    col()
                        .full_width()
                        .separate(Space::Xxs)
                        .child(chrome::label_with_info(
                            text(t("folderSelection.servers.dialog.sshHost"))
                                .text_role(TextRole::Label),
                            info_trigger::tip(
                                t("folderSelection.servers.dialog.sshHost"),
                                t("folderSelection.servers.dialog.sshHint"),
                                editor.ssh_help_open,
                                move |s: &mut S| {
                                    if !interactive {
                                        return;
                                    }
                                    let e = &mut access(s).editor;
                                    let open = !e.ssh_help_open;
                                    e.close_help();
                                    e.ssh_help_open = open;
                                },
                            ),
                        ))
                        .child(
                            layout::hinted_literal_field(
                                &editor.ssh_host,
                                t("folderSelection.servers.dialog.sshHost"),
                            )
                            .label(t("folderSelection.servers.dialog.sshHost"))
                            .disabled(!interactive || self.busy)
                            .on_edit(move |s: &mut S| &mut access(s).editor.ssh_host)
                            .on_change(move |s, _| access(s).editor.target_edited())
                            .build(&rune_theme_codenomad::field_kit(layout::dark()))
                            .key("server-editor-ssh"),
                        )
                        .children(aliases),
                )
                .child(chrome::label_with_info(
                    rune_theme_codenomad::selection_controls::Checkbox::setting_row(
                        t("folderSelection.browseMenu.skipTls"),
                        editor.skip_tls_verify,
                    )
                    .disabled(
                        !interactive
                            || self.busy
                            || editor
                                .original
                                .as_ref()
                                .is_some_and(|p| p.tls_pin.is_some()),
                    )
                    .on_toggle(move |s: &mut S| {
                        if !interactive {
                            return;
                        }
                        let e = &mut access(s).editor;
                        e.skip_tls_verify = !e.skip_tls_verify;
                        e.confirm_change = false;
                        e.error = None;
                    })
                    .build(),
                    info_trigger::tip(
                        t("folderSelection.browseMenu.skipTls"),
                        t("settings.servers.dialog.skipTls"),
                        editor.tls_help_open,
                        move |s: &mut S| {
                            if !interactive {
                                return;
                            }
                            let e = &mut access(s).editor;
                            let open = !e.tls_help_open;
                            e.close_help();
                            e.tls_help_open = open;
                        },
                    ),
                ));
            if editor.confirm_change {
                body = body.child(rune_theme_codenomad::feedback::inline_alert(t(
                    "remoteRestore.confirmChange",
                )));
            }
            if let Some(err_key) = editor.error {
                body = body.child(rune_theme_codenomad::feedback::inline_error(t(err_key)));
            }
            body = body.child(rune_theme_codenomad::button::confirm_footer(
                chrome::secondary_action(
                    t("folderSelection.servers.dialog.cancel"),
                    !interactive || self.busy,
                    move |s: &mut S| {
                        if !interactive {
                            return;
                        }
                        let servers = access(s);
                        if servers.editor.confirm_change {
                            servers.editor.confirm_change = false;
                        } else {
                            servers.dismiss_overlay();
                        }
                    },
                ),
                chrome::primary_action(
                    t("folderSelection.servers.dialog.save"),
                    !interactive || self.busy,
                    move |s: &mut S| {
                        if !interactive {
                            return;
                        }
                        let prefs = save_shared.borrow();
                        access(s).submit_editor(&prefs, secret_entry_allowed, save_wake.clone());
                    },
                ),
            ));
            use rune_theme_codenomad::window_control::{CloseKind, close_button_with_disabled};
            let close_btn = close_button_with_disabled(
                CloseKind::Window,
                t("settings.providers.actions.close"),
                !interactive,
                move |s: &mut S, _| {
                    if !interactive {
                        return;
                    }
                    access(s).dismiss_overlay();
                },
            )
            .key("server-editor-close");
            layers.push(chrome::modal_dialog(
                "server-editor-dialog",
                dialog_title,
                close_btn,
                body,
                Some(editor.return_focus.as_str()),
                move |s: &mut S, _| {
                    if !interactive {
                        return;
                    }
                    access(s).dismiss_overlay();
                },
            ));
            layers.extend(ssh_layers);
        }

        chrome::card(content)
    }
}

fn add_server_profile(
    profiles: &mut Vec<RemoteServerProfile>,
    mut profile: RemoteServerProfile,
) -> Result<(), ServerError> {
    stamp_profile_timestamps(&mut profile.extra, &current_iso_timestamp());
    servers::append_profile(profiles, profile)
}

fn apply_server_edit(
    current: &mut RemoteServerProfile,
    original: &RemoteServerProfile,
    draft: RemoteServerProfile,
    change_target: bool,
) -> Result<(), ServerError> {
    if change_target {
        // Address, SSH and TLS policy are confirmed together.
        if !servers::same_destination(original, current) {
            return Err(ServerError::Conflict);
        }
        current.base_url = draft.base_url;
        current.skip_tls_verify = draft.skip_tls_verify;
        current.tls_pin = draft.tls_pin;
        current.ssh = draft.ssh;
    }
    if draft.name != original.name {
        current.name = draft.name;
    }
    Ok(())
}

async fn remove_saved_profile(
    backend: &crate::backend::Backend,
    profile: &RemoteServerProfile,
) -> Result<(serde_json::Value, Option<ServerError>), ServerError> {
    let snapshot = servers::mutate_profiles(backend, |profiles| {
        if profiles
            .iter()
            .find(|saved| saved.id == profile.id)
            .is_some_and(|saved| !servers::same_destination(saved, profile))
        {
            return Err(ServerError::Conflict);
        }
        profiles.retain(|saved| saved.id != profile.id);
        Ok(())
    })
    .await?;
    let cleanup_error = servers::forget(backend, &profile.id).await.err();
    Ok((snapshot, cleanup_error))
}

async fn save_server_profile(
    backend: &crate::backend::Backend,
    original: Option<&RemoteServerProfile>,
    draft: RemoteServerProfile,
    link: Option<&str>,
    change_target: bool,
) -> Result<serde_json::Value, ServerError> {
    if let Some(link) = link {
        servers::save_paired_profile(backend, original, &draft, link).await?;
        return Owner::State
            .read(backend)
            .await
            .map_err(|_| ServerError::Save);
    }
    servers::mutate_profiles(backend, |profiles| {
        if let Some(original) = original {
            let current = profiles
                .iter_mut()
                .find(|profile| profile.id == original.id)
                .ok_or(ServerError::Conflict)?;
            apply_server_edit(current, original, draft, change_target)?;
            stamp_profile_timestamps(&mut current.extra, &current_iso_timestamp());
            Ok(())
        } else {
            add_server_profile(profiles, draft)
        }
    })
    .await
}

fn current_epoch_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now().clamp(0.0, 9_007_199_254_740_991.0) as u64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis().min(u128::from(u64::MAX)) as u64)
    }
}

fn epoch_ms_to_iso8601(ms: u64) -> String {
    let secs = ms / 1000;
    let millis = ms % 1000;
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let hour = sod / 3600;
    let minute = (sod % 3600) / 60;
    let second = sod % 60;
    // Howard Hinnant's civil-from-days algorithm (UTC proleptic Gregorian).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn current_iso_timestamp() -> String {
    epoch_ms_to_iso8601(current_epoch_ms())
}

fn stamp_profile_timestamps(extra: &mut serde_json::Map<String, serde_json::Value>, now_iso: &str) {
    if !extra.get("createdAt").is_some_and(|v| v.is_string()) {
        extra.insert("createdAt".to_owned(), serde_json::json!(now_iso));
    }
    extra.insert("updatedAt".to_owned(), serde_json::json!(now_iso));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    use crate::files::test_http::{Http, Request, wait};
    #[cfg(not(target_arch = "wasm32"))]
    use serde_json::json;

    #[test]
    fn formats_iso8601_utc_timestamps() {
        assert_eq!(epoch_ms_to_iso8601(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            epoch_ms_to_iso8601(1_795_917_600_123),
            "2026-11-29T02:00:00.123Z"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn saved_server_fixture() -> (Http, Preferences, RemoteServerProfile) {
        let http = Http::new().await;
        let profile = RemoteServerProfile {
            id: "srv-docs".into(),
            name: "Docs".into(),
            base_url: "http://127.0.0.1:8000".into(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: Some(SshConfig {
                host: "docs".into(),
            }),
            extra: Default::default(),
        };
        let mut prefs = Preferences::default();
        prefs.fixture();
        prefs.backend = Some(http.backend.clone());
        prefs.apply_remote_servers_snapshot(json!({"remoteServers": [profile]}));
        (http, prefs, profile)
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn receive_profile_patch(http: &Http, profiles: &[RemoteServerProfile]) -> Request {
        let read = http.accept().await;
        assert!(
            read.header
                .starts_with("GET /api/storage/state/ui?authoritative=1")
        );
        let revision = "ab".repeat(32);
        let body = json!({"remoteServers": profiles}).to_string();
        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-CodeNomad-Server-Profiles-Revision: {revision}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        read.send(&headers, body.as_bytes()).await;
        let patch = http.accept().await;
        assert!(patch.header.starts_with("PATCH /api/storage/state/ui "));
        let expected = format!("x-codenomad-server-profiles-revision: {revision}");
        assert!(
            patch
                .header
                .lines()
                .any(|line| line.eq_ignore_ascii_case(&expected))
        );
        patch
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn editing_with_another_origins_pairing_link_stages_the_change() {
        platform::block_on(async {
            let (http, mut prefs, mut profile) = saved_server_fixture().await;
            profile.base_url = "https://old.example".into();
            profile.tls_pin = Some("ab".repeat(32).try_into().unwrap());
            profile.ssh = None;
            prefs.apply_remote_servers_snapshot(json!({"remoteServers": [profile]}));
            let mut servers = Servers::default();
            servers.open_editor(Some(&profile), &Preferences::default());
            let link = format!(
                "https://new.example/remote-pair#{}&tlsPin={}",
                "x".repeat(32),
                "cd".repeat(32)
            );
            servers.editor.base_url = TextEdit::new(&link);
            servers.submit_editor(&prefs, true, None);
            assert!(servers.editor.confirm_change);
            servers.submit_editor(&prefs, true, None);
            let request = http.accept().await;
            assert!(
                request
                    .header
                    .starts_with("POST /api/remote-servers/srv-docs/connect ")
            );
            assert_eq!(request.body["expected"]["baseUrl"], profile.base_url);
            assert_eq!(request.body["expected"]["tlsPin"], "ab".repeat(32));
            assert_eq!(
                request.body["stagedProfile"]["baseUrl"],
                "https://new.example"
            );
            assert_eq!(request.body["pairingLink"], link);
            request.reply(409, json!({"error":"pairing_expired"})).await;
            assert!(matches!(
                wait(servers.flight.take().unwrap().recv()).await.unwrap(),
                FlightResult::EditorFailed {
                    error: ServerError::PairingExpired,
                    snapshot: None,
                    ..
                }
            ));
            http.quiet().await;
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn editing_ssh_keeps_the_pin_for_the_same_origin() {
        platform::block_on(async {
            let (http, mut prefs, mut profile) = saved_server_fixture().await;
            profile.base_url = "https://docs.example:8000".into();
            profile.tls_pin = Some("ab".repeat(32).try_into().unwrap());
            for old_host in [
                None,
                Some(SshConfig {
                    host: "old-forward".into(),
                }),
            ] {
                profile.ssh = old_host;
                prefs.apply_remote_servers_snapshot(json!({"remoteServers": [profile]}));
                let mut servers = Servers::default();
                servers.open_editor(Some(&profile), &Preferences::default());
                servers.editor.ssh_host = TextEdit::new("new-forward");
                servers.submit_editor(&prefs, false, None);
                assert!(servers.editor.confirm_change);
                servers.submit_editor(&prefs, false, None);
                let patch = receive_profile_patch(&http, std::slice::from_ref(&profile)).await;
                let saved = servers::parse_profiles(&patch.body).remove(0);
                assert_eq!(saved.ssh.unwrap().host, "new-forward");
                assert_eq!(saved.tls_pin, profile.tls_pin);
                let snapshot = patch.body.clone();
                patch.reply(200, snapshot).await;
                assert!(matches!(
                    wait(servers.flight.take().unwrap().recv()).await.unwrap(),
                    FlightResult::Saved { .. }
                ));
            }
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn inline_add_distinguishes_invalid_pairing_links_from_invalid_addresses() {
        let prefs = Preferences::default();
        let mut servers = Servers::default();
        for (input, message) in [
            (
                "https://server.example.test/remote-pair#",
                ServerError::PairingLinkInvalid,
            ),
            ("not an address", ServerError::Invalid),
        ] {
            servers.add_input = TextEdit::new(input);
            servers.submit_inline(&prefs, true, None);
            assert_eq!(servers.add_error, Some(message.error_key()));
            assert!(servers.flight.is_none());
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn inline_add_uses_a_fresh_id_even_if_the_cached_profile_changed_or_was_removed() {
        platform::block_on(async {
            let (http, mut prefs, mut cached) = saved_server_fixture().await;
            cached.ssh = None;
            prefs.apply_remote_servers_snapshot(json!({"remoteServers": [cached]}));
            let mut retargeted = cached.clone();
            retargeted.base_url = "http://127.0.0.1:8001".into();
            retargeted.ssh = Some(SshConfig {
                host: "new-docs".into(),
            });
            for live in [vec![retargeted], vec![]] {
                let mut servers = Servers::default();
                servers.add_input = TextEdit::new(&cached.base_url);
                servers.submit_inline(&prefs, false, None);
                let probe = http.accept().await;
                assert!(probe.header.starts_with("POST /api/remote-servers/probe "));
                probe
                    .reply(200, json!({"ok": true, "normalizedUrl": cached.base_url}))
                    .await;
                let patch = receive_profile_patch(&http, &live).await;
                let saved = servers::parse_profiles(&patch.body);
                assert_eq!(saved.len(), live.len() + 1);
                assert_eq!(&saved[..live.len()], live.as_slice());
                let added = &saved[live.len()];
                assert_ne!(added.id, cached.id);
                assert_eq!(added.base_url, cached.base_url);
                assert!(added.ssh.is_none());
                let snapshot = patch.body.clone();
                patch.reply(200, snapshot).await;
                assert!(matches!(
                    wait(servers.flight.take().unwrap().recv()).await.unwrap(),
                    FlightResult::Saved { .. }
                ));
            }
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn add_ssh_appends_without_reusing_a_cached_profile_id() {
        platform::block_on(async {
            let (http, prefs, cached) = saved_server_fixture().await;
            let mut retargeted = cached.clone();
            retargeted.base_url = "http://127.0.0.1:8001".into();
            retargeted.ssh = Some(SshConfig {
                host: "new-docs".into(),
            });
            for live in [vec![retargeted], vec![]] {
                let mut servers = Servers::default();
                servers.open_editor(None, &Preferences::default());
                servers.editor.base_url = TextEdit::new(&cached.base_url);
                servers.editor.ssh_host = TextEdit::new("docs");
                servers.submit_editor(&prefs, false, None);
                let patch = receive_profile_patch(&http, &live).await;
                let saved = servers::parse_profiles(&patch.body);
                assert_eq!(saved.len(), live.len() + 1);
                assert_eq!(&saved[..live.len()], live.as_slice());
                let added = &saved[live.len()];
                assert_ne!(added.id, cached.id);
                assert_eq!(added.base_url, cached.base_url);
                assert_eq!(added.ssh, cached.ssh);
                let snapshot = patch.body.clone();
                patch.reply(200, snapshot).await;
                assert!(matches!(
                    wait(servers.flight.take().unwrap().recv()).await.unwrap(),
                    FlightResult::Saved { .. }
                ));
            }
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn audit_prefs_rename_preserves_an_unrelated_unnamed_server() {
        platform::block_on(async {
            let (http, prefs, original) = saved_server_fixture().await;
            let mut servers = Servers::default();
            servers.open_editor(Some(&original), &Preferences::default());
            servers.editor.name = TextEdit::new("Documentation");
            servers.submit_editor(&prefs, false, None);
            let other = json!({"id":"other","baseUrl":"https://other.example"});
            http.accept()
                .await
                .reply(200, json!({"remoteServers":[original, other]}))
                .await;
            let patch = http.accept().await;
            assert_eq!(patch.body["remoteServers"][0]["name"], "Documentation");
            assert_eq!(patch.body["remoteServers"][1]["id"], other["id"]);
            assert_eq!(patch.body["remoteServers"][1]["baseUrl"], other["baseUrl"]);
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn audit_prefs_offline_ssh_rejects_an_invalid_port_before_saving() {
        platform::block_on(async {
            let (_http, prefs, profile) = saved_server_fixture().await;
            let mut servers = Servers::default();
            servers.open_editor(None, &Preferences::default());
            servers.editor.base_url = TextEdit::new(&profile.base_url);
            servers.editor.ssh_host = TextEdit::new("ssh://docs.example:65536");
            servers.submit_editor(&prefs, false, None);
            assert_eq!(servers.editor.error, Some(ServerError::Invalid.error_key()));
            assert!(!servers.busy);
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    type EditorHarness = (Servers, Rc<std::cell::RefCell<Preferences>>);

    #[cfg(not(target_arch = "wasm32"))]
    fn editor_runtime(servers: Servers, prefs: Preferences) -> rune::Runtime<EditorHarness> {
        rune::Runtime::new(
            (servers, Rc::new(std::cell::RefCell::new(prefs))),
            |s, cx| {
                crate::strings::with_locale("en", || {
                    layout::render(cx, |_| {
                        let mut layers = Vec::new();
                        let body = s.0.view(
                            &s.1,
                            true,
                            true,
                            true,
                            true,
                            true,
                            &mut layers,
                            |s: &mut EditorHarness| &mut s.0,
                        );
                        col().full_width().child(body).children(layers)
                    })
                })
            },
            (900.0, 900.0),
            rune::Env::new(false, 1.0),
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn audit_prefs_inline_tls_choice_is_cleared_on_address_edit() {
        let mut prefs = Preferences::default();
        prefs.fixture();
        let origin = "https://studio.example";
        let servers = Servers {
            add_input: TextEdit::new(origin),
            tls_failed_for: Some(origin.into()),
            add_skip_tls: true,
            ..Default::default()
        };
        let mut rt = editor_runtime(servers, prefs);
        rt.frame(0.0);
        assert!(rt.a11y_json().contains("Skip TLS verification"));
        rt.update(|_, tx| tx.focus("servers-add-input", true));
        rt.frame(0.02);
        rt.key(rune::Key::End.into());
        rt.paste(":8443");
        rt.frame(0.02);
        assert_eq!(rt.state.0.add_input.text, "https://studio.example:8443");
        assert!(!rt.a11y_json().contains("Skip TLS verification"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn audit_prefs_manual_ssh_edit_requires_confirmation_for_the_new_target() {
        platform::block_on(async {
            let (_http, prefs, profile) = saved_server_fixture().await;
            let mut servers = Servers::default();
            servers.open_editor(Some(&profile), &Preferences::default());
            servers.editor.ssh_host = TextEdit::new("other");
            servers.submit_editor(&prefs, false, None);
            assert!(servers.editor.confirm_change);
            let mut rt = editor_runtime(servers, prefs);
            rt.frame(0.0);
            rt.update(|_, tx| tx.focus("server-editor-ssh", true));
            rt.frame(0.02);
            rt.key(rune::Key::End.into());
            rt.paste("-2");
            rt.frame(0.02);
            assert_eq!(rt.state.0.editor.ssh_host.text, "other-2");
            rt.update(|s, _| s.0.submit_editor(&s.1.borrow(), false, None));
            assert!(
                !rt.state.0.busy,
                "the confirmation was for a different host"
            );
            assert!(rt.state.0.editor.confirm_change);
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn renaming_a_server_keeps_a_concurrent_destination_change() {
        platform::block_on(async {
            let (http, prefs, original) = saved_server_fixture().await;
            let mut servers = Servers::default();
            servers.open_editor(Some(&original), &Preferences::default());
            servers.editor.name = TextEdit::new("Documentation");
            let mut current = original;
            current.base_url = "https://127.0.0.1:8443".into();
            current.ssh = Some(SshConfig {
                host: "new-docs".into(),
            });
            current.skip_tls_verify = true;
            servers.submit_editor(&prefs, false, None);
            let patch = receive_profile_patch(&http, std::slice::from_ref(&current)).await;
            let saved = &patch.body["remoteServers"][0];
            assert_eq!(saved["name"], "Documentation");
            assert_eq!(saved["baseUrl"], current.base_url);
            assert_eq!(saved["ssh"]["host"], "new-docs");
            assert_eq!(saved["skipTlsVerify"], true);
            let snapshot = patch.body.clone();
            patch.reply(200, snapshot).await;
            assert!(matches!(
                wait(servers.flight.take().unwrap().recv()).await.unwrap(),
                FlightResult::Saved { .. }
            ));
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn removing_a_server_only_forgets_credentials_after_commit() {
        platform::block_on(async {
            let (http, prefs, profile) = saved_server_fixture().await;
            let mut servers = Servers::default();
            for status in [409, 200] {
                servers.busy = false;
                servers.remove_server(profile.clone(), &prefs, None);
                let patch = receive_profile_patch(&http, std::slice::from_ref(&profile)).await;
                assert_eq!(patch.body["remoteServers"], json!([]));
                patch.reply(status, json!({"remoteServers": []})).await;
                if status == 200 {
                    let forget = http.accept().await;
                    assert!(
                        forget
                            .header
                            .starts_with("POST /api/remote-servers/srv-docs/forget ")
                    );
                    forget.reply(200, json!({"ok": true})).await;
                }
                let FlightResult::RowRemoved { outcome, .. } =
                    wait(servers.flight.take().unwrap().recv()).await.unwrap()
                else {
                    panic!("expected removal result");
                };
                assert_eq!(outcome.is_ok(), status == 200);
                http.quiet().await;
            }
        });
    }
}
