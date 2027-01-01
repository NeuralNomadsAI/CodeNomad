use super::{Launcher, Reply, Restored, State, TextEdit, Tx};
use crate::catalog::{Project, SessionMissing};
use codenomad_client::settings::servers::RemoteAdmissionError;
#[cfg(not(target_arch = "wasm32"))]
use std::collections::HashSet;

impl Launcher {
    pub(crate) fn set_project(&mut self, project: Option<Project>) {
        if self.project.as_ref().map(|p| &p.id) != project.as_ref().map(|p| &p.id) {
            self.search_results = Default::default();
            self.linked = Default::default();
            self.bump_sessions_revision();
            self.adopt_recovered_for = None;
            self.moved_session = None;
            self.move_destination = None;
        }
        self.project = project;
    }

    pub(crate) fn note_move(&mut self, hint: &codenomad_client::stream::SessionActivityHint) {
        // The relay can notify the destination before the departing tab.
        if self.project.as_ref().map(|p| &p.id) == Some(&hint.workspace)
            && self.move_destination.as_ref().is_some_and(|previous| {
                previous.session == hint.session && previous.directory == hint.directory
            })
        {
            return;
        }
        self.move_destination = Some(hint.clone());
    }

    pub(crate) fn moved_hint(&self) -> Option<(&str, &str)> {
        let hint = self.move_destination.as_ref()?;
        (self.moved_session.as_ref() == Some(&hint.session))
            .then_some((hint.workspace.as_str(), hint.directory.as_deref()?))
    }

    pub(super) fn moved_target(&self, s: &State) -> Option<crate::workspace::NotificationTarget> {
        let ui = s.workspace.as_ref()?;
        let host = self.connection.as_ref()?;
        let id = self.moved_session.as_deref()?;
        let directory = self.moved_hint().map(|(_, dir)| dir);
        let backend = ui.moved_session_backend(s, host, id, directory)?;
        ui.workspace_notification_for(s, &backend, &backend.workspace, id)
            .map(|(target, _, _)| target)
    }

    pub(crate) fn matches_saved_backend(&self, saved: &crate::workspace::Workspace) -> bool {
        let local = self.local_connection();
        if let Some(selected) = &self.saved_server {
            saved.backend_id.as_deref() == Some(&selected.profile.id)
                && saved.server_id.is_some()
                && saved.server_id == self.server_id
        } else if local {
            saved.backend_id.is_none()
        } else {
            saved.backend_id.as_deref()
                == Some(if cfg!(target_arch = "wasm32") {
                    "web"
                } else {
                    "external"
                })
                && saved.server_id.is_some()
                && saved.server_id == self.server_id
        }
    }

    pub(crate) fn allows_saved_servers(&self, multi_backend: bool) -> bool {
        multi_backend
            && !self
                .host_version_meta()
                .is_some_and(|meta| !meta.allows_servers())
    }

    pub(crate) fn saved_server_host_valid(&self, backend: &crate::backend::Backend) -> bool {
        self.host().is_none_or(|host| {
            !host.client.attestation_revoked()
                && !host.client.server_identity_mismatch()
                && backend.host_base() == host.base
        })
    }

    pub(crate) fn authorizes_active_backend(
        &self,
        saved: &crate::workspace::Workspace,
        backend: &crate::backend::Backend,
        multi_backend: bool,
    ) -> bool {
        if self.authentication_required
            || self.password_required
            || !self.matches_saved_backend(saved)
            || backend.client.attestation_revoked()
            || backend.client.server_identity_mismatch()
        {
            return false;
        }
        let is_saved_server = saved
            .backend_id
            .as_deref()
            .is_some_and(|id| !matches!(id, "web" | "external"));
        if is_saved_server {
            let Some(selected) = self.saved_server.as_ref() else {
                return false;
            };
            self.allows_saved_servers(multi_backend)
                && backend.client.relayed()
                && saved.backend_id.as_deref() == Some(selected.profile.id.as_str())
                && saved.server_id.is_some()
                && backend.client.server_identity() == saved.server_id.as_deref()
                && self.saved_server_host_valid(backend)
        } else {
            !backend.client.relayed()
                && self.saved_server.is_none()
                && saved
                    .server_id
                    .as_deref()
                    .zip(backend.client.server_identity())
                    .is_none_or(|(expected, actual)| actual == expected)
        }
    }

    pub(crate) fn cancel_pending_restore(&mut self, intent: &str) -> bool {
        if !self.pending || self.pending_restore_intent.as_deref() != Some(intent) {
            return false;
        }
        self.openings.revoke_intent(intent);
        self.result = None;
        self.pending = false;
        self.listing = false;
        self.pending_restore_intent = None;
        self.pending_selection = None;
        self.resume_after_job = false;
        self.stopped_during_pending.clear();
        self.stopped_during_pending_overflow = false;
        true
    }
}

pub fn choose_project(s: &mut State, path: &str, tx: &mut Tx) {
    if !path.trim().is_empty() {
        open_path(s, path.to_owned(), tx);
    }
}
pub fn open(s: &mut State, tx: &mut Tx) {
    let Some(folder) = s
        .screen
        .launcher()
        .map(|l| &l.folder.text)
        .filter(|path| !path.trim().is_empty())
        .cloned()
    else {
        return;
    };
    open_path(s, folder, tx);
}
pub(super) fn open_path(s: &mut State, folder: String, tx: &mut Tx) {
    if !crate::workspace::input_ready(s) {
        return;
    }
    if !crate::workspace::prepare_open(s, tx) {
        if let Some(l) = s.screen.launcher_mut() {
            l.error = Some("rune.open_error");
        }
        return;
    }
    let intent = s
        .workspace
        .as_ref()
        .map(|ui| ui.active_key().to_string())
        .unwrap_or_else(|| "launcher".into());
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let Some(b) = l.connection.clone() else {
        return;
    };
    if l.pending {
        return;
    }
    l.device_tabs.cancel_open();
    l.folder = TextEdit::new(&folder);
    let pending = match l.openings.begin(b.clone(), &intent) {
        Ok(pending) => pending,
        Err(_) => {
            l.error = Some("rune.open_error");
            return;
        }
    };
    l.saved_server_connecting = l.saved_server.is_some() && l.project.is_none();
    l.job("rune.open_error", async move {
        let opening = pending.create(&folder).await?;
        let rows = b.sessions(&opening.project, None).await?;
        Ok(Reply::Opened(opening, rows, Restored::Empty))
    });
}

pub fn open_temporary_folder(
    s: &mut State,
    created: codenomad_client::temporary_workspaces::CreatedTemporaryFolder,
    tx: &mut Tx,
) -> bool {
    if !crate::workspace::input_ready(s) {
        return false;
    }
    if !crate::workspace::prepare_open(s, tx) {
        if let Some(l) = s.screen.launcher_mut() {
            l.error = Some("rune.open_error");
        }
        return false;
    }
    let intent = s
        .workspace
        .as_ref()
        .map(|ui| ui.active_key().to_string())
        .unwrap_or_else(|| "launcher".into());
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    let Some(b) = l.connection.clone() else {
        return false;
    };
    if l.pending {
        return false;
    }
    let pending = match l.openings.begin(b.clone(), &intent) {
        Ok(pending) => pending,
        Err(_) => {
            l.error = Some("rune.open_error");
            return false;
        }
    };
    l.device_tabs.cancel_open();
    let request_id = pending.request_id().to_owned();
    let cleanup_req = created
        .supports_cancel_and_abandon
        .then(|| request_id.clone());
    l.pending_temporary_cleanup = Some((b.clone(), created.path.clone(), cleanup_req));
    l.folder = TextEdit::new(&created.path);
    l.job("rune.open_error", async move {
        let mut opening = match pending.create(&created.path).await {
            Ok(opening) => opening,
            Err(err) => {
                let _ = b
                    .abandon_temporary_folder(
                        &created.path,
                        created
                            .supports_cancel_and_abandon
                            .then_some(request_id.as_str()),
                    )
                    .await;
                return Err(err);
            }
        };
        opening.project.temporary = true;
        let rows = match b.sessions(&opening.project, None).await {
            Ok(rows) => rows,
            Err(err) => {
                let _ = b
                    .abandon_temporary_folder(
                        &created.path,
                        created
                            .supports_cancel_and_abandon
                            .then_some(request_id.as_str()),
                    )
                    .await;
                return Err(err);
            }
        };
        Ok(Reply::Opened(opening, rows, Restored::Empty))
    });
    true
}

async fn bind_saved_session(
    backend: &crate::backend::Backend,
    project: &Project,
    saved: &crate::workspace::Workspace,
) -> crate::history::Result<Restored> {
    let mut bound = Restored::Empty;
    for id in saved
        .active_session_id
        .iter()
        .chain(&saved.view.restore_parent_session)
    {
        let fence = super::selection::placement_fence(backend, project, id);
        match backend.bind_history_selection(project, id, false).await {
            Ok((session_backend, session, slug, stamp)) => {
                bound = Restored::Bound(Box::new((
                    session_backend,
                    session.title,
                    slug,
                    fence.map(|fence| (fence, stamp)),
                )));
                break;
            }
            Err(err) if err.is::<SessionMissing>() => {
                if matches!(bound, Restored::Empty) {
                    bound = Restored::Missing(
                        id.clone(),
                        err.downcast_ref::<SessionMissing>()
                            .is_some_and(|reason| reason.is_deleted()),
                    );
                }
            }
            Err(err) => return Err(err),
        }
    }
    Ok(bound)
}

pub fn restore(s: &mut State, saved: crate::workspace::Workspace) {
    restore_on(s, saved, None);
}

/// Opens the saved folder, after checking that `server` still answers when it is given.
fn restore_on(s: &mut State, saved: crate::workspace::Workspace, server: Option<String>) {
    let intent = s
        .workspace
        .as_ref()
        .map(|ui| ui.active_key().to_string())
        .unwrap_or_else(|| "launcher".into());
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.pending {
        return;
    }
    let Some(backend) = l.connection.clone() else {
        return;
    };
    if l.server_id.is_none() && backend.client.needs_capability_recheck() {
        return;
    }
    if !l.matches_saved_backend(&saved) {
        l.error = Some("rune.restore_error");
        return;
    }
    let pending = match l.openings.begin(backend.clone(), &intent) {
        Ok(pending) => pending,
        Err(_) => {
            l.error = Some("rune.restore_error");
            return;
        }
    };
    l.job("rune.restore_error", async move {
        if let Some(server) = server {
            match backend.server_id().await {
                Ok(id) if id == server => {}
                Ok(_) => return Err("server identity changed".into()),
                // A saved server reports an expired sign-in through the relay's own error.
                Err(err)
                    if matches!(err.downcast_ref(), Some(RemoteAdmissionError::Unauthorized)) =>
                {
                    return Ok(Reply::AuthenticationExpired(backend));
                }
                Err(err) => return Err(err),
            }
        }
        let opening = pending.create(&saved.folder).await?;
        let (rows, bound) = codenomad_client::runtime::zip(
            backend.sessions(&opening.project, None),
            bind_saved_session(&backend, &opening.project, &saved),
        )
        .await;
        Ok(Reply::Opened(opening, rows?, bound?))
    });
    l.pending_restore_intent = Some(intent);
}

/// Opens the active tab's folder again when the server no longer lists its workspace: a restarted
/// server gives each folder a new ID. `keep_view` leaves the conversation on screen meanwhile, so
/// that it resumes as after a reconnection.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn reopen_missing(s: &mut State, keep_view: bool) {
    crate::workspace::capture(s);
    let Some(saved) = crate::workspace::active_workspace(s).map(|(_, saved)| saved.clone()) else {
        return;
    };
    s.incoming = None;
    // Binding from the launcher rebuilds the panels that still hold the old ID.
    if !keep_view {
        s.show_launcher();
    }
    let server = s.screen.launcher().and_then(|l| {
        let attested = || {
            l.connection
                .as_ref()?
                .client
                .server_identity()
                .map(Into::into)
        };
        l.server_id.clone().or_else(attested)
    });
    restore_on(s, saved, server);
}

pub(crate) fn restore_opened(s: &mut State, project: Project, saved: crate::workspace::Workspace) {
    let intent = s
        .workspace
        .as_ref()
        .map(|ui| ui.active_key().to_string())
        .unwrap_or_else(|| "launcher".into());
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.pending {
        return;
    }
    let Some(backend) = l.connection.clone() else {
        return;
    };
    if l.server_id.is_none() && backend.client.needs_capability_recheck() {
        return;
    }
    if !l.matches_saved_backend(&saved) {
        l.error = Some("rune.restore_error");
        return;
    }
    l.job("rune.restore_error", async move {
        let (rows, bound) = codenomad_client::runtime::zip(
            backend.sessions(&project, None),
            bind_saved_session(&backend, &project, &saved),
        )
        .await;
        Ok(Reply::RestoredProject(project, rows?, bound?))
    });
    l.pending_restore_intent = Some(intent);
}

impl Launcher {
    /// Whether a restarted server dropped this workspace.
    pub(crate) fn lost_project(&self, id: &str) -> bool {
        self.lost_projects.contains_key(id)
    }

    /// Folders missing from the server's list, unless announced as closed, open again once on screen.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn lose_unlisted(&mut self, ids: Vec<String>, live: Option<&HashSet<String>>) {
        let closed = &self.closed_projects;
        self.lost_projects.extend(
            ids.into_iter()
                .filter(|id| live.is_none_or(|live| !live.contains(id)) && !closed.contains(id))
                .map(|id| (id, true)),
        );
        if self.lost_projects.values().any(|due| *due) {
            (self.wake)();
        }
    }

    /// A saved server no longer lists the folder on screen: it restarted, so the folder opens
    /// again as after a local restart, unless that server announced it closed.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn lose_saved_server_project(&mut self) {
        if self.saved_server.is_some()
            && let Some(project) = &self.project
            && !self.closed_projects.contains(&project.id)
        {
            self.lost_projects.insert(project.id.clone(), true);
            (self.wake)();
        }
    }

    /// Fields beside a folder start over, unless it is the one on screen, opened again after a
    /// replaced server.
    pub(super) fn reset_folder_fields(&mut self, project: &Project) {
        let in_place = self.project.as_ref().is_some_and(|old| {
            self.lost_project(&old.id)
                && codenomad_client::same_server_path(&old.path, &project.path)
        });
        if !in_place {
            self.folder = TextEdit::new(&project.path);
            self.search = TextEdit::new("");
            self.recent_query = TextEdit::new("");
        }
    }
}
