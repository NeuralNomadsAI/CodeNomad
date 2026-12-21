//! Preferences -> Servers, matching Solid `ServersSettingsSection` + `ServerAddField` + `ServerEditor`.
mod actions;
mod editor_view;
mod storage;
#[cfg(test)]
mod tests;
mod view;

use super::preferences::Preferences;
use codenomad_client::{
    Receiver,
    settings::servers::{self, RemoteServerProfile, ServerError},
};
use rune::TextEdit;
use rune_theme_codenomad::layout;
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

    pub(super) fn has_active_draft_or_confirm(&self) -> bool {
        self.busy
            || self.editor_open
            || self.confirm_remove.is_some()
            || !self.add_input.text.trim().is_empty()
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
}
