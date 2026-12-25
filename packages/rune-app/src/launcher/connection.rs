#[cfg(not(target_arch = "wasm32"))]
mod pairing;
mod projects_refresh;
#[cfg(not(target_arch = "wasm32"))]
mod qr;
mod renewal;

#[cfg(not(target_arch = "wasm32"))]
pub(super) use pairing::{finish_pairing, restore_saved_pairing};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use pairing::{open_url, pairing_error_key, show_password_field};
pub use projects_refresh::refresh_projects;
#[cfg(not(target_arch = "wasm32"))]
pub(super) use projects_refresh::refresh_with_attempts;
pub(super) use projects_refresh::{
    ProjectsRefresh, poll_boot, poll_projects_refresh, start_projects_refresh,
};
#[cfg(not(target_arch = "wasm32"))]
pub(super) use qr::poll_qr_scan;
#[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
pub(crate) use qr::{
    ANDROID_QR_SCAN_MIME, apply_qr_scan_payload, finish_qr_scan_pick, qr_scan_error_key,
};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use qr::{qr_scan_available, start_qr_scan};
#[cfg(not(target_arch = "wasm32"))]
pub(super) use renewal::poll_local_server;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use renewal::retry_local_server;
pub(super) use renewal::{ManagedRenewal, poll_managed_renewal, start_managed_renewal};

#[cfg(not(target_arch = "wasm32"))]
use super::TextEdit;
use super::{Backend, Launcher, Reply, State, Tx, VersionMeta};

impl Launcher {
    pub(crate) fn watch_catalogue(&mut self) {
        if self.catalogue_watch.is_none()
            && let Some(backend) = &self.connection
        {
            let (watch, task) =
                codenomad_client::stream::CatalogueWatch::new(backend.clone(), self.wake.clone());
            self.catalogue_watch = Some(watch);
            self.workspace_stream_generation = 0;
            self.detached_reconcile = None;
            self.detached_reconcile_trailing = false;
            self.failed_detached_workspaces.clear();
            crate::platform::spawn(task);
        }
    }
}

pub(super) fn watch_catalogue(l: &mut Launcher) {
    l.watch_catalogue();
}

pub(crate) fn browse_local(s: &mut State, tx: &mut Tx) {
    crate::platform::pick_folder(s, tx, super::open);
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(crate) fn titlebar_hooks() -> crate::platform::titlebar::LauncherHooks {
    crate::platform::titlebar::LauncherHooks {
        browse: super::browse,
        trigger_desktop_update_check: super::trigger_desktop_update_check,
        reload_session: super::reload_session,
        refresh_projects: super::refresh_projects,
        list: super::list,
    }
}

pub fn connect(s: &mut State, _: &mut Tx) {
    start_connection(s);
}

/// Connects with what the launcher form holds.
pub(crate) fn start_connection(s: &mut State) {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return;
    }
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.pending || l.managed_renewal.is_some() || l.is_qr_scan_pending() {
        return;
    }
    if l.saved_server.is_some() {
        super::saved_server::connect(l);
        return;
    }
    let expected_server = l
        .authentication_required
        .then(|| {
            l.server_id.clone().or_else(|| {
                l.connection
                    .as_ref()
                    .and_then(|backend| backend.client.server_identity().map(str::to_owned))
            })
        })
        .flatten();

    #[cfg(not(target_arch = "wasm32"))]
    {
        use codenomad_client::pairing::{ConnectInput, classify_connect_input};
        if l.authentication_required && l.is_paired_session() {
            match classify_connect_input(&l.address.text) {
                ConnectInput::Pairing(link) => {
                    pairing::start_pairing_job(l, link, expected_server);
                }
                ConnectInput::InsecurePairing => {
                    l.address = TextEdit::new("");
                    l.error = Some("remoteBrowse.secretEntryForbidden");
                }
                ConnectInput::InvalidCredentials => {
                    l.address = TextEdit::new("");
                    l.error = Some("folderSelection.browseMenu.errorCredentials");
                }
                ConnectInput::InvalidPairing | ConnectInput::Address(_) => {
                    l.error = Some("remoteBrowse.pairingLinkInvalid");
                }
            }
            return;
        }
        if !l.authentication_required {
            match classify_connect_input(&l.address.text) {
                ConnectInput::Pairing(link) => {
                    pairing::start_pairing_job(l, link, None);
                    return;
                }
                ConnectInput::InvalidCredentials => {
                    l.address = TextEdit::new("");
                    l.error = Some("folderSelection.browseMenu.errorCredentials");
                    return;
                }
                ConnectInput::InsecurePairing => {
                    l.address = TextEdit::new("");
                    l.error = Some("remoteBrowse.secretEntryForbidden");
                    return;
                }
                ConnectInput::InvalidPairing => {
                    l.address = TextEdit::new("");
                    l.error = Some("remoteBrowse.pairingLinkInvalid");
                    return;
                }
                ConnectInput::Address(address) => {
                    if address.is_empty() {
                        l.error = Some("folderSelection.browseMenu.errorInvalid");
                        return;
                    }
                    let store_dir = l.pairing_store_dir();
                    if l.password.text.is_empty()
                        && let Some(saved) = crate::platform::paired_device::load_for_origin(
                            store_dir.as_deref(),
                            &address,
                        )
                    {
                        pairing::start_saved_pairing_job(l, saved, None);
                        return;
                    }
                }
            }
        }
    }

    let address = if l.authentication_required {
        let Some(backend) = &l.connection else { return };
        backend.base.clone()
    } else {
        if l.connection.is_none() {
            l.host = None;
            l.managed_renewal_failed_for = None;
        }
        l.address.text.clone()
    };
    let password = l.password.text.clone();
    l.job("rune.connect_error", async move {
        let b = match Backend::connect(&address, &password).await {
            Ok(b) => b,
            Err(err)
                if codenomad_client::http::authentication_expired(&err) && !password.is_empty() =>
            {
                return Ok(Reply::ConnectFailed {
                    error: "rune.connect_error",
                    password_required: true,
                    clear_saved_pairing: false,
                });
            }
            Err(err) => return Err(err),
        };
        let (attested, projects) = if expected_server.is_none() {
            let (attested, projects) =
                codenomad_client::runtime::zip(b.attest_server_meta(), b.projects()).await;
            (attested, Some(projects))
        } else {
            (b.attest_server_meta().await, None)
        };
        let (server_id, meta) = match attested {
            Ok(attested) => attested,
            Err(err) if codenomad_client::http::authentication_expired(&err) => {
                if let Ok(status) = b.auth_status_details().await
                    && !status.authenticated
                {
                    return Ok(Reply::ConnectFailed {
                        error: if status.pairing_required {
                            "remoteBrowse.pairingExpired"
                        } else if password.is_empty() {
                            "remoteBrowse.connectionRequired"
                        } else {
                            "rune.connect_error"
                        },
                        password_required: !status.pairing_required,
                        clear_saved_pairing: false,
                    });
                }
                return Err(err);
            }
            Err(err) => return Err(err),
        };
        if expected_server.is_some_and(|expected| expected != server_id) {
            return Err("Server identity changed during authentication".into());
        }
        let projects = match projects {
            Some(projects) => projects,
            None => b.projects().await,
        };
        let projects = match projects {
            Ok(projects) => projects,
            Err(err) if codenomad_client::http::authentication_expired(&err) => {
                if let Ok(status) = b.auth_status_details().await
                    && !status.authenticated
                {
                    return Ok(Reply::ConnectFailed {
                        error: if status.pairing_required {
                            "remoteBrowse.pairingExpired"
                        } else if password.is_empty() {
                            "remoteBrowse.connectionRequired"
                        } else {
                            "rune.connect_error"
                        },
                        password_required: !status.pairing_required,
                        clear_saved_pairing: false,
                    });
                }
                return Err(err);
            }
            Err(err) => return Err(err),
        };
        Ok(Reply::Connected(
            b,
            projects,
            server_id,
            VersionMeta::from_json(&meta),
        ))
    });
}
