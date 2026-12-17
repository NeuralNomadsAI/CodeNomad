use super::super::preferences::{Owner, Preferences};
use super::{
    FlightResult, ServerEditorDraft, Servers,
    storage::{remove_saved_profile, save_server_profile},
};
use crate::platform;
use codenomad_client::{
    bounded,
    pairing::looks_like_pairing_link,
    settings::servers::{
        self, CodeNomadLink, RemoteServerProfile, ServerError, SshConfig, carries_credentials,
        classify_link, link_default_name, new_server_id, valid_ssh_host,
    },
};
use rune::TextEdit;

impl Servers {
    pub(super) fn open_editor(
        &mut self,
        initial: Option<&RemoteServerProfile>,
        prefs: &Preferences,
    ) {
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

    pub(super) fn submit_inline(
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

    pub(super) fn submit_editor(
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

    pub(super) fn remove_server(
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
}
