use super::super::{Backend, Launcher, Project, State, Tx, VersionMeta};
use codenomad_client::{Receiver, bounded};

pub(in crate::launcher) enum RenewOutcome {
    Connected {
        backend: Box<Backend>,
        projects: Option<Vec<Project>>,
        server_id: String,
        version_meta: Option<VersionMeta>,
    },
    Denied,
    Transient,
    Unavailable,
}

pub(in crate::launcher) struct ManagedRenewal {
    expired: Backend,
    receiver: Receiver<RenewOutcome>,
}

const MAX_ATTEST_ATTEMPTS: usize = 3;
const MAX_RENEWAL_ATTEMPTS: u8 = 2;

pub(in crate::launcher) fn start_managed_renewal(l: &mut Launcher, expired: &Backend) -> bool {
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
    // The host outlives the choice of a saved server, whose refusal must not start this one.
    let Some(host) = l.host.as_ref().filter(|_| l.local_connection()) else {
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
                Ok(crate::platform::ManagedRenewal::Unavailable) => {
                    return RenewOutcome::Unavailable;
                }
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

impl Launcher {
    /// The sign-in screen: the server refused this window and none is being renewed.
    pub(crate) fn signed_out(&self) -> bool {
        self.authentication_required && self.managed_renewal.is_none()
    }
    /// The renewal gave up: the connection left is dead.
    pub(crate) fn server_gone(&self) -> bool {
        self.server_unavailable
    }
}

pub(in crate::launcher) fn poll_managed_renewal(
    s: &mut State,
    selected: Option<String>,
    tx: &mut Tx,
) -> bool {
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
            super::super::apply_connected_with_meta(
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
        // The text stays on screen with Retry, which the next server or the user takes up.
        RenewOutcome::Unavailable => {
            if let Some(l) = s.screen.launcher_mut() {
                l.managed_renewal_failed_for = Some(expired);
                l.authentication_required = false;
                l.server_unavailable = true;
            }
            s.phase = crate::Phase::Failed;
        }
    }
    true
}

/// Attaches the window again when its local server died or another one runs. A window on a
/// remote server takes no notice.
#[cfg(not(target_arch = "wasm32"))]
pub(in crate::launcher) fn poll_local_server(s: &mut State) -> bool {
    let changed = s.screen.launcher().is_some_and(|l| {
        l.local_connection()
            && l.host
                .as_ref()
                .is_some_and(crate::platform::LocalHost::take_server_change)
    });
    changed && reattach(s)
}

/// Retry after the local server stayed away. False when that is not why the window waits.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn retry_local_server(s: &mut State) -> bool {
    let Some(l) = s
        .screen
        .launcher()
        .filter(|l| l.server_unavailable && l.local_connection())
    else {
        return false;
    };
    if let Some(host) = &l.host {
        host.forget_server_starts();
    }
    reattach(s)
}

#[cfg(not(target_arch = "wasm32"))]
fn reattach(s: &mut State) -> bool {
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    if !l.local_connection() || l.managed_renewal.is_some() {
        return false;
    }
    let Some(current) = l.connection.clone() else {
        return false;
    };
    l.managed_renewal_failed_for = None;
    l.managed_renewal_attempts = 0;
    crate::settings::authentication_required(s, &current)
}
