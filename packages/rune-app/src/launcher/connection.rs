use super::{Backend, Launcher, Project, Reply, State, TextEdit, Tx, VersionMeta};
use codenomad_client::{Receiver, bounded};

pub(super) enum RenewOutcome {
    Connected {
        backend: Box<Backend>,
        projects: Option<Vec<Project>>,
        server_id: String,
        version_meta: Option<VersionMeta>,
    },
    Denied,
    Transient,
}

pub(super) enum ProjectsRefresh {
    Loaded(Vec<Project>),
    AuthenticationExpired(Backend),
    Failed,
}

pub(super) struct ManagedRenewal {
    expired: Backend,
    receiver: Receiver<RenewOutcome>,
}

const MAX_ATTEST_ATTEMPTS: usize = 3;
const MAX_RENEWAL_ATTEMPTS: u8 = 2;

pub(crate) fn watch_catalogue(l: &mut Launcher) {
    if l.catalogue_watch.is_none()
        && let Some(backend) = &l.connection
    {
        let (watch, task) =
            codenomad_client::stream::CatalogueWatch::new(backend.clone(), l.wake.clone());
        l.catalogue_watch = Some(watch);
        l.workspace_stream_generation = 0;
        l.detached_reconcile = None;
        l.detached_reconcile_trailing = false;
        l.failed_detached_workspaces.clear();
        crate::platform::spawn(task);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn show_password_field(
    address: &str,
    password: &str,
    authentication_required: bool,
    password_required: bool,
    paired_session: bool,
    mobile: bool,
) -> bool {
    if codenomad_client::pairing::looks_like_pairing_link(address) {
        return false;
    }
    if authentication_required {
        return !paired_session;
    }
    if mobile {
        return (password_required && !address.trim().is_empty()) || !password.is_empty();
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn pairing_error_key(error: codenomad_client::pairing::PairingError) -> &'static str {
    use codenomad_client::pairing::PairingError;
    match error {
        PairingError::InvalidOrExpired => "remoteBrowse.pairingExpired",
        PairingError::Full => "remoteControl.approval.full",
        PairingError::RateLimited => "remoteBrowse.pairingRateLimited",
        PairingError::Unavailable => "remoteBrowse.pairingUnavailable",
        PairingError::InvalidResponse => "remoteBrowse.incompatible",
        PairingError::InsecureTransport => "remoteBrowse.secretEntryForbidden",
        PairingError::Unreachable => "remoteBrowse.unreachable",
        PairingError::PinMismatch => "remoteBrowse.tlsPinMismatch",
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn paired_transport_error_key(error: &codenomad_client::history::Error) -> &'static str {
    if codenomad_client::pairing::is_pin_mismatch(error.as_ref()) {
        "remoteBrowse.tlsPinMismatch"
    } else {
        "remoteBrowse.unreachable"
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) const ANDROID_QR_SCAN_MIME: &str = "application/vnd.codenomad.qr-pairing";
#[cfg(not(target_arch = "wasm32"))]
const QR_ERROR_CAMERA_PERMISSION_DENIED: &str = "camera_permission_denied";
#[cfg(not(target_arch = "wasm32"))]
const MAX_QR_PAYLOAD_BYTES: usize = 4096;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn qr_scan_available(address_disabled: bool, android: bool) -> bool {
    android && !address_disabled
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn qr_scan_error_key(message: &str) -> &'static str {
    if message.trim() == QR_ERROR_CAMERA_PERMISSION_DENIED {
        "interruption.permission"
    } else {
        "settings.info.actions.failed"
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn start_pairing_job(
    l: &mut Launcher,
    link: codenomad_client::pairing::PairingLink,
    expected_server: Option<String>,
) {
    // Strip the single-use pairing code from UI state before network dispatch.
    l.qr_scan_generation = l.qr_scan_generation.wrapping_add(1);
    l.qr_scan_pending = false;
    l.qr_scan_read = None;
    l.address = TextEdit::new(&link.origin);
    l.password = TextEdit::new("");
    l.password_required = false;
    if l.connection.is_none() {
        l.host = None;
        l.managed_renewal_failed_for = None;
    }
    let store_dir = l.pairing_store_dir();
    #[cfg(all(test, feature = "test-support"))]
    let loopback_base = l.pairing_loopback_base.clone();
    l.job("remoteBrowse.pairingExpired", async move {
        #[cfg(all(test, feature = "test-support"))]
        let paired = match loopback_base.as_deref() {
            Some(base) => Backend::pair_loopback(&link, base).await,
            None => Backend::pair(&link).await,
        };
        #[cfg(not(all(test, feature = "test-support")))]
        let paired = Backend::pair(&link).await;
        let paired = match paired {
            Ok(paired) => paired,
            Err(err) => {
                return Ok(Reply::ConnectFailed {
                    error: pairing_error_key(err),
                    password_required: false,
                    clear_saved_pairing: false,
                });
            }
        };
        finish_pairing(paired, expected_server, store_dir).await
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn inventory_outage(error: &codenomad_client::history::Error) -> bool {
    use std::{error::Error, io::ErrorKind};

    let Some(http) = error.downcast_ref::<reqwest::Error>() else {
        return false;
    };
    if codenomad_client::pairing::is_pin_mismatch(error.as_ref()) {
        return false;
    }
    if let Some(status) = http.status() {
        return status.is_server_error() || matches!(status.as_u16(), 408 | 429);
    }
    if http.is_timeout() {
        return true;
    }
    if !http.is_connect() && !http.is_decode() {
        return http.is_request() || http.is_body();
    }
    // reqwest can wrap a truncated HTTP body as a decode error. JSON is parsed separately.
    std::iter::successors(http.source(), |&cause| cause.source())
        .filter_map(|cause| cause.downcast_ref::<std::io::Error>())
        .any(|io| {
            if http.is_decode() && io.kind() == ErrorKind::UnexpectedEof {
                return true;
            }
            matches!(
                io.kind(),
                ErrorKind::ConnectionRefused
                    | ErrorKind::ConnectionReset
                    | ErrorKind::ConnectionAborted
                    | ErrorKind::NetworkUnreachable
                    | ErrorKind::HostUnreachable
            )
        })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn convergence_inventory_tcp_refusal_is_an_outage() {
    crate::platform::block_on(async {
        // Bind and drop an ephemeral listener so macOS XNU immediately replies with RST
        // (`ECONNREFUSED`) instead of stalling SYNs on a bound-but-unlistened socket.
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let error = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{addr}/api/workspaces"))
            .send()
            .await
            .unwrap_err();
        assert!(error.is_connect() && !error.is_timeout() && error.status().is_none());
        assert!(inventory_outage(&error.into()));
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) async fn finish_pairing(
    paired: codenomad_client::pairing::PairedConnection,
    expected_server: Option<String>,
    store_dir: Option<std::path::PathBuf>,
) -> codenomad_client::history::Result<Reply> {
    let (attested, projects) = if expected_server.is_none() {
        let (attested, projects) = codenomad_client::runtime::zip(
            paired.backend.attest_server_meta(),
            paired.backend.projects(),
        )
        .await;
        (attested, Some(projects))
    } else {
        (paired.backend.attest_server_meta().await, None)
    };
    let (server_id, meta) = match attested {
        Ok(attested) => attested,
        Err(err) if codenomad_client::http::authentication_expired(&err) => {
            return Ok(Reply::ConnectFailed {
                error: "remoteBrowse.pairingExpired",
                password_required: false,
                clear_saved_pairing: false,
            });
        }
        Err(error) => {
            return Ok(Reply::ConnectFailed {
                error: paired_transport_error_key(&error),
                password_required: false,
                clear_saved_pairing: false,
            });
        }
    };
    if expected_server.is_some_and(|expected| expected != server_id) {
        return Ok(Reply::ConnectFailed {
            error: "remoteBrowse.incompatible",
            password_required: false,
            clear_saved_pairing: false,
        });
    }
    let projects = match projects {
        Some(projects) => projects,
        None => paired.backend.projects().await,
    };
    // The link is already consumed. Keep the attested pairing through an inventory outage.
    let saved = if projects.as_ref().err().is_none_or(inventory_outage)
        && let Some(saved) = crate::platform::paired_device::SavedPairing::new(
            paired.origin.clone(),
            paired.credential().to_owned(),
            paired.tls_pin.clone(),
        ) {
        let _ = crate::platform::paired_device::save(store_dir.as_deref(), &saved);
        Some(saved)
    } else {
        None
    };
    let version = VersionMeta::from_json(&meta);
    Ok(match projects {
        Ok(projects) => match saved {
            Some(saved) => Reply::Paired(paired.backend, projects, server_id, saved, version),
            None => Reply::Connected(paired.backend, projects, server_id, version),
        },
        Err(error) => Reply::ConnectFailed {
            error: if codenomad_client::http::authentication_expired(&error) {
                "remoteBrowse.pairingExpired"
            } else {
                paired_transport_error_key(&error)
            },
            password_required: false,
            clear_saved_pairing: false,
        },
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn start_saved_pairing_job(
    l: &mut Launcher,
    saved: crate::platform::paired_device::SavedPairing,
    expected_server: Option<String>,
) {
    l.address = TextEdit::new(&saved.server_origin);
    l.password = TextEdit::new("");
    l.password_required = false;
    l.saved_pairing_origin = Some(saved.server_origin.clone());
    if l.connection.is_none() {
        l.host = None;
        l.managed_renewal_failed_for = None;
    }
    let store_dir = l.pairing_store_dir();
    #[cfg(all(test, feature = "test-support"))]
    let loopback_base = l.pairing_loopback_base.clone();
    l.job("remoteBrowse.unreachable", async move {
        #[cfg(all(test, feature = "test-support"))]
        let backend = match loopback_base.as_deref() {
            Some(base) => Backend::connect_with_device_cookie_for_loopback_test(
                base,
                &saved.server_origin,
                saved.credential(),
            ),
            None => Backend::connect_with_pinned_device_cookie(
                &saved.server_origin,
                saved.credential(),
                saved.tls_pin.as_ref(),
            ),
        };
        #[cfg(not(all(test, feature = "test-support")))]
        let backend = Backend::connect_with_pinned_device_cookie(
            &saved.server_origin,
            saved.credential(),
            saved.tls_pin.as_ref(),
        );
        let Ok(backend) = backend else {
            let _ = crate::platform::paired_device::clear(store_dir.as_deref(), &saved);
            return Ok(Reply::ConnectFailed {
                error: "remoteBrowse.pairingExpired",
                password_required: false,
                clear_saved_pairing: true,
            });
        };
        let (attested, projects) = if expected_server.is_none() {
            let (attested, projects) =
                codenomad_client::runtime::zip(backend.attest_server_meta(), backend.projects())
                    .await;
            (attested, Some(projects))
        } else {
            (backend.attest_server_meta().await, None)
        };
        let (server_id, meta) = match attested {
            Ok(attested) => attested,
            Err(err) if codenomad_client::http::authentication_expired(&err) => {
                if let Ok(status) = backend.auth_status_details().await
                    && !status.authenticated
                {
                    let _ = crate::platform::paired_device::clear(store_dir.as_deref(), &saved);
                    return Ok(Reply::ConnectFailed {
                        error: if status.pairing_required {
                            "remoteBrowse.pairingExpired"
                        } else {
                            "remoteBrowse.connectionRequired"
                        },
                        password_required: !status.pairing_required,
                        clear_saved_pairing: true,
                    });
                }
                return Ok(Reply::ConnectFailed {
                    error: "remoteBrowse.unreachable",
                    password_required: false,
                    clear_saved_pairing: false,
                });
            }
            Err(error) => {
                return Ok(Reply::ConnectFailed {
                    error: paired_transport_error_key(&error),
                    password_required: false,
                    clear_saved_pairing: false,
                });
            }
        };
        if expected_server.is_some_and(|expected| expected != server_id) {
            return Ok(Reply::ConnectFailed {
                error: "remoteBrowse.incompatible",
                password_required: false,
                clear_saved_pairing: false,
            });
        }
        let projects = match projects {
            Some(projects) => projects,
            None => backend.projects().await,
        };
        let projects = match projects {
            Ok(projects) => projects,
            Err(err) if codenomad_client::http::authentication_expired(&err) => {
                if let Ok(status) = backend.auth_status_details().await
                    && !status.authenticated
                {
                    let _ = crate::platform::paired_device::clear(store_dir.as_deref(), &saved);
                    return Ok(Reply::ConnectFailed {
                        error: if status.pairing_required {
                            "remoteBrowse.pairingExpired"
                        } else {
                            "remoteBrowse.connectionRequired"
                        },
                        password_required: !status.pairing_required,
                        clear_saved_pairing: true,
                    });
                }
                return Ok(Reply::ConnectFailed {
                    error: "remoteBrowse.unreachable",
                    password_required: false,
                    clear_saved_pairing: false,
                });
            }
            Err(error) => {
                return Ok(Reply::ConnectFailed {
                    error: paired_transport_error_key(&error),
                    password_required: false,
                    clear_saved_pairing: false,
                });
            }
        };
        Ok(Reply::Paired(
            backend,
            projects,
            server_id,
            saved,
            VersionMeta::from_json(&meta),
        ))
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn restore_saved_pairing(l: &mut Launcher) {
    if l.pending || l.connection.is_some() || l.boot.is_some() {
        return;
    }
    let store_dir = l.pairing_store_dir();
    let saved = if crate::platform::setting("RUNE_BACKEND").is_some() {
        if !l.password.text.is_empty() {
            return;
        }
        crate::platform::paired_device::load_for_origin(store_dir.as_deref(), &l.address.text)
    } else {
        crate::platform::paired_device::load(store_dir.as_deref())
    };
    if let Some(saved) = saved {
        start_saved_pairing_job(l, saved, None);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open_url(s: &mut State, url: &str, _tx: &mut Tx) {
    let Some(link) = codenomad_client::pairing::parse_pairing_link(url) else {
        return;
    };
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.pending || l.managed_renewal.is_some() {
        return;
    }
    if l.connection.is_some() && !(l.authentication_required && l.is_paired_session()) {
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
    start_pairing_job(l, link, expected_server);
    s.show_launcher();
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn apply_qr_scan_payload(s: &mut State, raw: &str) {
    use codenomad_client::pairing::{ConnectInput, classify_connect_input};
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.pending || l.managed_renewal.is_some() {
        return;
    }
    if l.connection.is_some() && !(l.authentication_required && l.is_paired_session()) {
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
    match classify_connect_input(raw) {
        ConnectInput::Pairing(link) => {
            start_pairing_job(l, link, expected_server);
            s.show_launcher();
        }
        ConnectInput::InsecurePairing => {
            l.error = Some("remoteBrowse.secretEntryForbidden");
        }
        ConnectInput::InvalidCredentials => {
            l.error = Some("folderSelection.browseMenu.errorCredentials");
        }
        ConnectInput::InvalidPairing | ConnectInput::Address(_) => {
            l.error = Some("remoteBrowse.pairingExpired");
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn finish_qr_scan_pick(
    s: &mut State,
    generation: u64,
    result: rune::file_dialog::FileHandleResult,
) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.qr_scan_generation != generation {
        return;
    }
    if l.connection.is_some() && !(l.authentication_required && l.is_paired_session()) {
        l.qr_scan_pending = false;
        l.qr_scan_read = None;
        return;
    }
    match result {
        Ok(Some(handle)) => {
            let (out, input) = bounded(1);
            let wake = l.wake.clone();
            l.qr_scan_read = Some((generation, input));
            crate::platform::spawn(async move {
                let outcome = match handle.read().await {
                    Ok(bytes) if bytes.len() > MAX_QR_PAYLOAD_BYTES => {
                        Err("remoteBrowse.pairingExpired")
                    }
                    Ok(bytes) => {
                        String::from_utf8(bytes).map_err(|_| "remoteBrowse.pairingExpired")
                    }
                    Err(_) => Err("settings.info.actions.failed"),
                };
                let _ = out.send(outcome).await;
                wake();
            });
        }
        Ok(None) => {
            l.qr_scan_pending = false;
            l.qr_scan_read = None;
        }
        Err(err) => {
            l.qr_scan_pending = false;
            l.qr_scan_read = None;
            l.error = Some(qr_scan_error_key(&err.0));
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn start_qr_scan(s: &mut State, tx: &mut Tx) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.pending || l.managed_renewal.is_some() || l.qr_scan_pending {
        return;
    }
    if l.connection.is_some() && !(l.authentication_required && l.is_paired_session()) {
        return;
    }
    l.qr_scan_generation = l.qr_scan_generation.wrapping_add(1);
    let generation = l.qr_scan_generation;
    l.qr_scan_pending = true;
    l.qr_scan_read = None;
    l.error = None;
    let options = rune::file_dialog::FileDialogOptions {
        title: crate::strings::t("remoteControl.pairing.qrAlt").into(),
        filters: vec![("QR".into(), vec![ANDROID_QR_SCAN_MIME.into()])],
        ..Default::default()
    };
    tx.pick_file(options, move |s: &mut State, result, _| {
        finish_qr_scan_pick(s, generation, result);
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn poll_qr_scan(s: &mut State) -> bool {
    let settled = s.screen.launcher_mut().and_then(|l| {
        let (generation, rx) = l.qr_scan_read.as_ref()?;
        let outcome = match rx.try_recv() {
            Ok(outcome) => outcome,
            Err(codenomad_client::TryRecvError::Empty) => return None,
            Err(codenomad_client::TryRecvError::Closed) => Err("settings.info.actions.failed"),
        };
        let generation = *generation;
        l.qr_scan_read = None;
        if l.qr_scan_generation == generation {
            l.qr_scan_pending = false;
            Some(outcome)
        } else {
            None
        }
    });
    let Some(outcome) = settled else {
        return false;
    };
    match outcome {
        Ok(raw) => apply_qr_scan_payload(s, &raw),
        Err(error) => {
            if let Some(l) = s.screen.launcher_mut() {
                l.error = Some(error);
            }
        }
    }
    true
}

pub fn connect(s: &mut State, _: &mut Tx) {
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
                    start_pairing_job(l, link, expected_server);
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
                    start_pairing_job(l, link, None);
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
                        start_saved_pairing_job(l, saved, None);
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

pub(super) fn start_managed_renewal(l: &mut Launcher, expired: &Backend) -> bool {
    if l.managed_renewal
        .as_ref()
        .is_some_and(|r| r.expired.client.same_connection(&expired.client))
    {
        return true;
    }
    if l.managed_renewal_failed_for
        .as_ref()
        .is_some_and(|failed| failed.client.same_connection(&expired.client))
    {
        return false;
    }
    let Some(current) = &l.connection else {
        return false;
    };
    if !current.client.same_connection(&expired.client) {
        return false;
    }
    let Some(host) = &l.host else {
        return false;
    };
    let Some(rx) = host.renew_managed_session() else {
        l.managed_renewal_failed_for = Some(expired.clone());
        return false;
    };
    l.catalogue_watch = None;
    l.workspace_stream_generation = 0;
    l.detached_reconcile = None;
    l.detached_reconcile_trailing = false;
    l.projects_refresh = None;
    let expected_server = l
        .server_id
        .clone()
        .or_else(|| current.client.server_identity().map(str::to_owned));
    let (out, input) = bounded(1);
    let wake = l.wake.clone();
    crate::platform::spawn(async move {
        let outcome = async {
            let backend = match rx.recv().await {
                Ok(crate::platform::ManagedRenewal::Renewed(backend)) => backend,
                Ok(crate::platform::ManagedRenewal::Transient) => return RenewOutcome::Transient,
                Ok(crate::platform::ManagedRenewal::Denied) | Err(_) => {
                    return RenewOutcome::Denied;
                }
            };
            backend.client.require_attestation();
            // Keep the same renewed cookie across bounded attestation retries if /api/meta's
            // response was lost after the server already marked the cookie delivered.
            let mut attested = None;
            for attempt in 0..MAX_ATTEST_ATTEMPTS {
                match backend.attest_server_meta().await {
                    Ok(meta) => {
                        attested = Some(meta);
                        break;
                    }
                    Err(err) if codenomad_client::http::authentication_expired(&err) => {
                        return RenewOutcome::Denied;
                    }
                    Err(_) if attempt + 1 < MAX_ATTEST_ATTEMPTS => {
                        let delay_ms = if attempt == 0 { 150 } else { 400 };
                        crate::platform::sleep(std::time::Duration::from_millis(delay_ms)).await;
                    }
                    Err(_) => return RenewOutcome::Transient,
                }
            }
            let Some((server_id, meta)) = attested else {
                return RenewOutcome::Transient;
            };
            if expected_server.is_some_and(|expected| expected != server_id) {
                return RenewOutcome::Denied;
            }
            // Attestation already marked the renewed cookie delivered on the server;
            // keep it across transient /api/workspaces errors, but reject if revoked (401).
            let projects = match backend.projects().await {
                Ok(projects) => Some(projects),
                Err(err)
                    if codenomad_client::http::authentication_expired(&err)
                        && matches!(backend.authentication_status().await, Ok(false)) =>
                {
                    return RenewOutcome::Denied;
                }
                Err(_) => None,
            };
            RenewOutcome::Connected {
                backend: Box::new(backend),
                projects,
                server_id,
                version_meta: VersionMeta::from_json(&meta),
            }
        }
        .await;
        let _ = out.send(outcome).await;
        wake();
    });
    l.managed_renewal = Some(ManagedRenewal {
        expired: expired.clone(),
        receiver: input,
    });
    true
}

pub(super) fn poll_managed_renewal(s: &mut State, selected: Option<String>, tx: &mut Tx) -> bool {
    let outcome = s.screen.launcher_mut().and_then(|l| {
        let result = l.managed_renewal.as_ref()?.receiver.try_recv().ok()?;
        let renewal = l.managed_renewal.take()?;
        Some((renewal.expired, result))
    });
    let Some((expired, result)) = outcome else {
        return false;
    };
    let still_current = s.screen.launcher().is_some_and(|l| {
        l.host.is_some()
            && l.connection
                .as_ref()
                .is_some_and(|c| c.client.same_connection(&expired.client))
    });
    if !still_current {
        return true;
    }
    match result {
        RenewOutcome::Connected {
            backend,
            projects,
            server_id,
            version_meta,
        } => {
            if let Some(l) = s.screen.launcher_mut() {
                l.managed_renewal_failed_for = None;
                l.managed_renewal_attempts = 0;
                l.projects_stale = projects.is_none();
                l.error = projects.is_none().then_some("rune.list_error");
            }
            super::apply_connected_with_meta(
                s,
                *backend,
                projects,
                server_id,
                version_meta,
                selected,
                tx,
            );
        }
        RenewOutcome::Transient => {
            let retried = s.screen.launcher_mut().is_some_and(|l| {
                l.managed_renewal_attempts = l.managed_renewal_attempts.saturating_add(1);
                if l.managed_renewal_attempts < MAX_RENEWAL_ATTEMPTS {
                    start_managed_renewal(l, &expired)
                } else {
                    l.managed_renewal_failed_for = Some(expired.clone());
                    false
                }
            });
            if !retried {
                s.phase = crate::Phase::Failed;
                s.show_launcher();
            }
        }
        RenewOutcome::Denied => {
            if let Some(l) = s.screen.launcher_mut() {
                l.managed_renewal_failed_for = Some(expired);
            }
            s.phase = crate::Phase::Failed;
            s.show_launcher();
        }
    }
    true
}

pub fn refresh_projects(s: &mut State) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.saved_server.is_some() && l.project.is_none() {
        l.remote_recents.requested = true;
    }
    if l.server_id.is_none() {
        if l.pending || l.authentication_required || l.managed_renewal.is_some() {
            return;
        }
        if let Some(backend) = l.connection.clone() {
            l.job("rune.list_error", async move {
                let (attested, projects) = codenomad_client::runtime::zip(
                    backend.attest_server_meta(),
                    backend.projects(),
                )
                .await;
                let (server_id, meta) = attested?;
                let projects = projects?;
                Ok(Reply::Connected(
                    backend,
                    projects,
                    server_id,
                    VersionMeta::from_json(&meta),
                ))
            });
        }
        return;
    }
    start_projects_refresh(l);
}

pub(super) fn start_projects_refresh(l: &mut Launcher) {
    if l.projects_refresh.is_some() || l.authentication_required || l.managed_renewal.is_some() {
        return;
    }
    let Some(backend) = l.connection.clone() else {
        return;
    };
    let generation = l.connection_generation;
    let (out, input) = bounded(1);
    let wake = l.wake.clone();
    l.projects_refresh = Some((generation, input));
    crate::platform::spawn(async move {
        let outcome = match backend.projects().await {
            Ok(projects) => ProjectsRefresh::Loaded(projects),
            Err(err)
                if codenomad_client::http::authentication_expired(&err)
                    && matches!(backend.authentication_status().await, Ok(false)) =>
            {
                ProjectsRefresh::AuthenticationExpired(backend)
            }
            Err(_) => ProjectsRefresh::Failed,
        };
        let _ = out.send(outcome).await;
        wake();
    });
}

pub(super) fn poll_projects_refresh(s: &mut State) -> bool {
    let settled = s.screen.launcher_mut().and_then(|l| {
        let (generation, rx) = l.projects_refresh.as_ref()?;
        let outcome = rx.try_recv().ok()?;
        let generation = *generation;
        l.projects_refresh = None;
        Some((generation, outcome))
    });
    let Some((generation, outcome)) = settled else {
        return false;
    };
    let current_generation = s
        .screen
        .launcher()
        .is_some_and(|l| l.connection_generation == generation);
    if !current_generation {
        return true;
    }
    match outcome {
        ProjectsRefresh::Loaded(projects) => {
            let live_ids: std::collections::HashSet<String> =
                projects.iter().map(|p| p.id.clone()).collect();
            if let Some(l) = s.screen.launcher_mut() {
                l.projects = projects;
                l.projects_stale = false;
                if l.error == Some("rune.list_error") {
                    l.error = None;
                }
            }
            let live: std::collections::HashSet<&str> =
                live_ids.iter().map(String::as_str).collect();
            crate::workspace::stop_unlisted_detached(s, &live);
        }
        ProjectsRefresh::AuthenticationExpired(expired) => {
            let _ = crate::settings::authentication_required(s, &expired);
        }
        ProjectsRefresh::Failed => {
            if let Some(l) = s.screen.launcher_mut() {
                l.projects_stale = true;
                l.error = Some("rune.list_error");
            }
        }
    }
    true
}

pub(super) fn poll_boot(l: &mut Launcher) -> bool {
    let mut boot_changed = false;
    if let Some(result) = l
        .boot
        .as_ref()
        .and_then(|receiver| receiver.try_recv().ok())
    {
        l.boot = None;
        l.pending = false;
        l.rebinding_failed = false;
        l.managed_renewal = None;
        l.managed_renewal_failed_for = None;
        boot_changed = true;
        match result {
            Ok((backend, host)) => {
                l.address = TextEdit::new(&backend.base);
                l.host = Some(host);
                // Bootstrap owns the authenticated cookie jar even if project listing fails.
                backend.client.require_attestation();
                l.connection = Some(backend.clone());
                l.job("rune.list_error", async move {
                    let (attested, projects) = codenomad_client::runtime::zip(
                        backend.attest_server_meta(),
                        backend.projects(),
                    )
                    .await;
                    let (server_id, meta) = attested?;
                    let projects = projects?;
                    Ok(Reply::Connected(
                        backend,
                        projects,
                        server_id,
                        VersionMeta::from_json(&meta),
                    ))
                });
            }
            Err(_) => l.error = Some("rune.connect_error"),
        }
    }
    boot_changed
}
