use super::super::{Backend, Launcher, Reply, State, TextEdit, Tx, VersionMeta};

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

pub(crate) fn paired_transport_error_key(error: &codenomad_client::history::Error) -> &'static str {
    if codenomad_client::pairing::is_pin_mismatch(error.as_ref()) {
        "remoteBrowse.tlsPinMismatch"
    } else {
        "remoteBrowse.unreachable"
    }
}

pub(super) fn start_pairing_job(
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

pub(in crate::launcher) async fn finish_pairing(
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

async fn saved_pairing_connect_failure(
    backend: &Backend,
    store_dir: Option<&std::path::Path>,
    saved: &crate::platform::paired_device::SavedPairing,
    err: codenomad_client::history::Error,
) -> Reply {
    if codenomad_client::http::authentication_expired(&err) {
        if let Ok(status) = backend.auth_status_details().await
            && !status.authenticated
        {
            let _ = crate::platform::paired_device::clear(store_dir, saved);
            return Reply::ConnectFailed {
                error: if status.pairing_required {
                    "remoteBrowse.pairingExpired"
                } else {
                    "remoteBrowse.connectionRequired"
                },
                password_required: !status.pairing_required,
                clear_saved_pairing: true,
            };
        }
        return Reply::ConnectFailed {
            error: "remoteBrowse.unreachable",
            password_required: false,
            clear_saved_pairing: false,
        };
    }
    Reply::ConnectFailed {
        error: paired_transport_error_key(&err),
        password_required: false,
        clear_saved_pairing: false,
    }
}

pub(super) fn start_saved_pairing_job(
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
            Err(err) => {
                return Ok(saved_pairing_connect_failure(
                    &backend,
                    store_dir.as_deref(),
                    &saved,
                    err,
                )
                .await);
            }
        };
        // The pinned connection is verified: keep its key even if what follows fails.
        let _ = crate::platform::paired_device::remember_key(store_dir.as_deref(), &saved);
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
            Err(err) => {
                return Ok(saved_pairing_connect_failure(
                    &backend,
                    store_dir.as_deref(),
                    &saved,
                    err,
                )
                .await);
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

pub(in crate::launcher) fn restore_saved_pairing(l: &mut Launcher) {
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
