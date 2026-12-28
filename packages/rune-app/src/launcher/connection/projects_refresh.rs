use super::super::{Backend, Launcher, Project, Reply, State, TextEdit, VersionMeta};
use codenomad_client::bounded;

pub(in crate::launcher) enum ProjectsRefresh {
    Loaded(Vec<Project>),
    AuthenticationExpired(Backend),
    Failed,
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

pub(in crate::launcher) fn start_projects_refresh(l: &mut Launcher) {
    refresh_with_attempts(l, 1);
}

/// Reads the list again while the server warms up, a second apart at first.
pub(in crate::launcher) fn refresh_with_attempts(l: &mut Launcher, attempts: u32) {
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
        let mut read = backend.projects().await;
        for attempt in 1..attempts {
            let expired = read
                .as_ref()
                .is_err_and(codenomad_client::http::authentication_expired);
            if read.is_ok() || expired {
                break;
            }
            let delay = std::time::Duration::from_secs(1 << (attempt - 1));
            let again = async {
                crate::platform::sleep(delay).await;
                backend.projects().await
            };
            match codenomad_client::runtime::until_closed(&out, again).await {
                Some(next) => read = next,
                None => return,
            }
        }
        let outcome = match read {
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

pub(in crate::launcher) fn poll_projects_refresh(s: &mut State) -> bool {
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
            #[cfg(not(target_arch = "wasm32"))]
            let open = {
                let server = s.screen.launcher().and_then(|l| l.saved_server.as_ref());
                let id = server.map(|server| server.profile.id.clone());
                crate::workspace::server_project_ids(s, id.as_deref())
            };
            if let Some(l) = s.screen.launcher_mut() {
                l.projects = projects;
                l.projects_stale = false;
                if l.error == Some("rune.list_error") {
                    l.error = None;
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let mut ids = std::mem::take(&mut l.unconfirmed_projects);
                    // One opened again meanwhile has left its tab.
                    ids.retain(|id| open.contains(id));
                    l.lose_unlisted(ids, Some(&live_ids));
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

pub(in crate::launcher) fn poll_boot(l: &mut Launcher) -> bool {
    let mut boot_changed = false;
    if let Some(result) = l
        .boot
        .as_ref()
        .and_then(|receiver| receiver.try_recv().ok())
    {
        l.boot = None;
        l.pending = false;
        l.pending_selection = None;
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
            Err(_) => l.error = Some("rune.local_server_error"),
        }
    }
    boot_changed
}
