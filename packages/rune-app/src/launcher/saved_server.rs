use super::{Backend, Launcher, Project, Reply, State, TextEdit, Tx, connection};
use codenomad_client::settings::servers::{
    RemoteServerProfile, ServerError, open_profile, same_destination,
};

#[derive(Clone)]
pub(crate) struct Selection {
    pub(crate) profile: RemoteServerProfile,
    connection: Option<Connection>,
    allow_secrets: bool,
    expected_server: Option<String>,
    pub(super) recent_folders: RecentFolders,
    pub(crate) username: TextEdit,
    pub(crate) pairing: TextEdit,
    pub(crate) info_open: bool,
}

// Tab captures of a connection share the result of writes completed while another tab is active.
pub(super) type RecentFolders =
    std::sync::Arc<std::sync::Mutex<Option<super::remote_recents::Snapshot>>>;

pub(super) struct SavedHistory {
    client: codenomad_client::http::Http,
    pub(super) rows: RecentFolders,
    // A write overlapping a connect takes precedence over that connect's GET.
    pub(super) written: bool,
}

impl SavedHistory {
    pub(super) fn matches(&self, backend: &Backend) -> bool {
        self.client.same_relay_generation(&backend.client)
            || self.client.same_connection(&backend.client)
    }

    pub(super) fn connected(
        histories: &mut Vec<Self>,
        backend: &Backend,
        recents: Option<super::remote_recents::Snapshot>,
    ) -> RecentFolders {
        if let Some(history) = histories.iter().find(|h| h.matches(backend)) {
            if !history.written && recents.is_some() {
                *history.rows.lock().unwrap() = recents;
            }
            return history.rows.clone();
        }
        let rows = std::sync::Arc::new(std::sync::Mutex::new(recents));
        histories.push(Self {
            client: backend.client.clone(),
            rows: rows.clone(),
            written: false,
        });
        rows
    }
}

#[cfg(test)]
impl Selection {
    pub(crate) fn allows_secrets(&self) -> bool {
        self.allow_secrets
    }

    pub(crate) fn fixture_connected(
        profile: RemoteServerProfile,
        backend: Backend,
        server: String,
    ) -> Self {
        Self {
            profile,
            connection: Some(Connection {
                backend,
                server: server.clone(),
                projects: Vec::new(),
                version_meta: None,
            }),
            allow_secrets: false,
            expected_server: Some(server),
            recent_folders: Default::default(),
            username: TextEdit::default(),
            pairing: TextEdit::default(),
            info_open: false,
        }
    }
}

#[derive(Clone)]
pub(super) struct Connection {
    backend: Backend,
    server: String,
    projects: Vec<Project>,
    version_meta: Option<super::VersionMeta>,
}

impl Connection {
    fn capture(l: &Launcher) -> Option<Self> {
        Some(Self {
            backend: l.connection.clone()?,
            server: l.server_id.clone()?,
            projects: l.projects.clone(),
            version_meta: l.version_meta.clone(),
        })
    }
}

pub(crate) fn has_restorable_home(l: &Launcher) -> bool {
    if l.saved_server.is_some() {
        l.home_server.is_some()
    } else {
        l.connection.is_some() && l.server_id.is_some()
    }
}

pub(crate) fn host(l: &Launcher) -> Option<&Backend> {
    if l.saved_server.is_some() {
        l.home_server.as_ref().map(|connection| &connection.backend)
    } else {
        l.connection.as_ref()
    }
}

pub(crate) fn host_version_meta(l: &Launcher) -> Option<&super::VersionMeta> {
    if l.saved_server.is_some() {
        l.home_server
            .as_ref()
            .and_then(|connection| connection.version_meta.as_ref())
    } else {
        l.version_meta.as_ref()
    }
}

pub(super) fn home_connection(l: &Launcher) -> Option<(&Backend, Option<&super::VersionMeta>)> {
    if l.saved_server.is_none() {
        return None;
    }
    l.home_server
        .as_ref()
        .map(|connection| (&connection.backend, connection.version_meta.as_ref()))
}

pub(super) fn set_home_version_meta(
    l: &mut Launcher,
    client_id: &str,
    meta: super::VersionMeta,
) -> bool {
    let Some(home) = l
        .home_server
        .as_mut()
        .filter(|connection| connection.backend.client_id == client_id)
    else {
        return false;
    };
    if home.version_meta.as_ref() == Some(&meta) {
        return false;
    }
    home.version_meta = Some(meta);
    true
}

pub(crate) fn host_projects(l: &Launcher) -> &[Project] {
    if l.saved_server.is_some() {
        l.home_server
            .as_ref()
            .map_or(&[], |connection| connection.projects.as_slice())
    } else {
        l.projects.as_slice()
    }
}

pub(crate) fn host_server_id(l: &Launcher) -> Option<&str> {
    if l.saved_server.is_some() {
        l.home_server
            .as_ref()
            .map(|connection| connection.server.as_str())
    } else {
        l.server_id.as_deref()
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn rebind_home_server(
    l: &mut Launcher,
    verified: Backend,
    expected_server: Option<&str>,
) -> bool {
    let Some(home) = l.home_server.as_mut() else {
        return false;
    };
    if expected_server.is_some_and(|expected| expected != home.server) {
        return false;
    }
    home.backend = verified;
    true
}
pub(crate) fn capture(l: &Launcher) -> Option<Selection> {
    let mut selected = l.saved_server.clone()?;
    selected.connection = Connection::capture(l);
    selected.username = TextEdit::default();
    selected.pairing = TextEdit::default();
    selected.info_open = false;
    Some(selected)
}

pub(crate) fn activate(l: &mut Launcher, selected: Option<Selection>) -> bool {
    clear_device_selection(l);
    if l.saved_server.is_none() && selected.is_none() {
        return false;
    }
    let reuse = matches!(
        (
            l.saved_server.as_ref(),
            selected.as_ref(),
            l.connection.as_ref(),
            l.server_id.as_deref(),
        ),
        (Some(current), Some(next), Some(active_conn), Some(active_server))
            if same_destination(&current.profile, &next.profile)
                && !l.authentication_required
                && !l.password_required
                && next
                    .expected_server
                    .as_deref()
                    .is_none_or(|expected| expected == active_server)
                && next.connection.as_ref().is_none_or(|conn| {
                    conn.server == active_server
                        && active_conn.client.same_connection(&conn.backend.client)
                })
    );
    if reuse {
        if let Some(mut next) = selected {
            if l.projects.is_empty()
                && let Some(conn) = &next.connection
            {
                l.projects = conn.projects.clone();
            }
            if let Some(current) = &l.saved_server {
                next.recent_folders = current.recent_folders.clone();
            }
            connection::watch_catalogue(l);
            next.connection = Connection::capture(l);
            l.saved_server = Some(next);
        }
        return false;
    }
    if let Some(pending) = l.pending_selection.as_mut() {
        pending.clear_warm(None);
    }
    if l.saved_server.is_none() {
        l.home_server = Connection::capture(l);
    }
    let display = selected
        .as_ref()
        .map(|selected| selected.profile.base_url.clone());
    let connection = match &selected {
        Some(selected) => selected.connection.clone(),
        None => l.home_server.clone(),
    };
    l.saved_server = selected;
    #[cfg(not(target_arch = "wasm32"))]
    {
        l.access_request = Default::default();
    }
    l.connection = connection.as_ref().map(|c| c.backend.clone());
    if let (Some(server), Some(backend)) = (&mut l.saved_server, &l.connection)
        && let Some(snapshot) = l
            .recent_writes
            .iter()
            .find_map(|q| q.saved_snapshot(backend))
    {
        server.recent_folders = snapshot;
    }
    l.server_id = connection.as_ref().map(|c| c.server.clone());
    l.version_meta = connection.as_ref().and_then(|c| c.version_meta.clone());
    l.projects = connection.map_or_else(Vec::new, |c| c.projects);
    l.address = TextEdit::new(
        display
            .or_else(|| l.connection.as_ref().map(|b| b.base.clone()))
            .unwrap_or_default(),
    );
    l.password = TextEdit::default();
    l.password_required = false;
    l.authentication_required = false;
    l.error = None;
    l.catalogue_watch = None;
    l.workspace_stream_generation = 0;
    l.detached_reconcile = None;
    l.detached_reconcile_trailing = false;
    l.failed_detached_workspaces.clear();
    l.projects_refresh = None;
    l.projects_stale = false;
    l.remote_recents = Default::default();
    l.remote_recents.requested = l.saved_server.is_some() && l.connection.is_some();
    l.recent_query = TextEdit::default();
    l.custom_names.clear();
    l.removed_recents.clear();
    l.clone.reset_for_connection_change();
    if l.project.is_some() {
        l.server_add.reset();
    }
    l.disconnected.clear();
    l.connection_generation = l.connection_generation.wrapping_add(1);
    connection::watch_catalogue(l);
    true
}

pub(crate) fn select(
    s: &mut State,
    profile: RemoteServerProfile,
    allow_secrets: bool,
    tx: &mut Tx,
) -> bool {
    select_for(s, profile, allow_secrets, false, tx)
}

pub(super) fn select_for(
    s: &mut State,
    profile: RemoteServerProfile,
    allow_secrets: bool,
    browse: bool,
    tx: &mut Tx,
) -> bool {
    if !s.screen.launcher().is_some_and(has_restorable_home)
        || !crate::workspace::server_browse_slot(s, tx)
    {
        return false;
    }
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    if !has_restorable_home(l) {
        return false;
    }
    let target_id = profile.id.clone();
    if l.saved_server
        .as_ref()
        .is_some_and(|selected| same_destination(&selected.profile, &profile))
    {
        if l.connection.is_none() && !l.pending {
            connect_with(l, false, browse);
        }
        return true;
    }
    let intent = current_intent(s);
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    if l.project.is_none() {
        #[cfg(not(target_arch = "wasm32"))]
        if l.access_request.active() && !l.access_request.cancel_wait() {
            return false;
        }
        cancel_connection(l, &intent);
    }
    if l.pending || l.managed_renewal.is_some() {
        return false;
    }
    let switched = activate(
        l,
        Some(Selection {
            profile,
            connection: None,
            allow_secrets,
            expected_server: None,
            recent_folders: Default::default(),
            username: TextEdit::default(),
            pairing: TextEdit::default(),
            info_open: false,
        }),
    );
    l.folder = TextEdit::default();
    connect_with(l, false, browse);
    if switched {
        s.session_snapshots.clear();
    }
    s.show_launcher();
    tx.focus(
        format!("launcher-saved-server-{target_id}"),
        tx.focus_visible(),
    );
    true
}

pub(crate) fn back(s: &mut State, tx: &mut Tx) {
    let intent = current_intent(s);
    let Some(l) = s.screen.launcher_mut().filter(|l| l.saved_server.is_some()) else {
        return;
    };
    #[cfg(not(target_arch = "wasm32"))]
    let cancelled_approval = if l.access_request.active() {
        if !l.access_request.cancel_wait() {
            return;
        }
        true
    } else {
        false
    };
    #[cfg(target_arch = "wasm32")]
    let cancelled_approval = false;
    if cancelled_approval || l.project.is_none() {
        cancel_connection(l, &intent);
    }
    if l.project.is_some() || l.pending {
        return;
    }
    let restore = l
        .saved_server
        .as_ref()
        .is_some_and(|selection| selection.expected_server.is_some());
    let switched = activate(l, None);
    l.folder = TextEdit::default();
    l.error = None;
    if switched {
        s.renew_scope();
        s.session_snapshots.clear();
        if let Some(ui) = &mut s.workspace {
            ui.clear_active_selected_server();
        }
    }
    if restore {
        crate::workspace::cancel_saved_server_restore(s);
    }
    super::meta::sync(s);
    tx.focus("browse", tx.focus_visible());
}

/// Local actions must never fall through to a saved server, even if a switch is blocked.
pub(crate) fn use_home(s: &mut State, tx: &mut Tx) -> bool {
    if s.screen
        .launcher()
        .is_some_and(|l| l.saved_server.is_some())
    {
        back(s, tx);
    }
    s.screen.launcher().is_some_and(|l| {
        l.saved_server.is_none()
            && l.connection.is_some()
            && !l.authentication_required
            && !l.pending
    })
}

fn clear_device_selection(l: &mut Launcher) {
    l.device_tabs.clear_selection();
    super::remote_sidecars::clear_retry(l);
}

pub(super) fn select_device(s: &mut State, id: Option<&str>, tx: &mut Tx) {
    let intent = current_intent(s);
    let Some(l) = s.screen.launcher_mut().filter(|l| l.project.is_none()) else {
        return;
    };
    // Keep this server as the phone's host, but revoke its pending folder open.
    cancel_connection(l, &intent);
    if l.pending || l.managed_renewal.is_some() {
        return;
    }
    clear_device_selection(l);
    l.device_tabs.selected = id.map(str::to_owned);
    l.recent_query = Default::default();
    tx.instant();
}

fn current_intent(s: &State) -> String {
    s.workspace
        .as_ref()
        .map(|ui| ui.active_key().to_string())
        .unwrap_or_else(|| "launcher".into())
}

fn cancel_connection(l: &mut Launcher, intent: &str) {
    if std::mem::take(&mut l.saved_server_connecting) {
        l.openings.revoke_intent(intent);
        l.result = None;
        l.pending = false;
        #[cfg(not(target_arch = "wasm32"))]
        {
            l.access_request = Default::default();
        }
    }
}

pub(crate) fn invalidate_selection(s: &mut State, tx: &mut Tx) -> bool {
    if s.screen
        .launcher()
        .is_some_and(|l| l.saved_server.is_some() && l.project.is_none())
    {
        back(s, tx);
        return s
            .screen
            .launcher()
            .is_some_and(|l| l.saved_server.is_none());
    }
    false
}

pub(super) fn escape(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    event.key == rune::Key::Escape
        && event.mods == rune::Mods::default()
        && invalidate_selection(s, tx)
}

pub(super) fn connect(l: &mut Launcher) {
    connect_with(l, false, false);
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn can_request_access(l: &Launcher) -> bool {
    l.error != Some(ServerError::PinMismatch.error_key())
        && l.saved_server.as_ref().is_some_and(|s| {
            s.allow_secrets
                && s.profile.ssh.is_none()
                && !s.profile.skip_tls_verify
                && codenomad_client::device_approval::https_origin(&s.profile.base_url).is_some()
        })
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn request_access(s: &mut State, _: &mut Tx) {
    if let Some(l) = s.screen.launcher_mut().filter(|l| can_request_access(l)) {
        connect_with(l, true, false);
    }
}

fn connect_with(l: &mut Launcher, request_access: bool, browse: bool) {
    if l.pending {
        return;
    }
    let Some(host) = host(l).cloned() else { return };
    let Some(selection) = &mut l.saved_server else {
        return;
    };
    let profile = selection.profile.clone();
    let username = selection.username.text.trim().to_owned();
    let password = std::mem::take(&mut l.password.text);
    l.password = TextEdit::default();
    let pairing = if request_access {
        String::new()
    } else {
        selection.pairing.text.trim().to_owned()
    };
    selection.pairing = TextEdit::default();
    if !selection.allow_secrets && (!password.is_empty() || !pairing.is_empty()) {
        l.error = Some(ServerError::SecretEntryForbidden.error_key());
        return;
    }
    if pairing.is_empty() && l.error == Some(ServerError::PinMismatch.error_key()) {
        return;
    }
    let expected_server = l
        .server_id
        .clone()
        .or_else(|| selection.expected_server.clone());
    #[cfg(not(target_arch = "wasm32"))]
    let access = request_access.then(|| l.access_request.begin());
    #[cfg(not(target_arch = "wasm32"))]
    let password_required = l.password_required;
    #[cfg(not(target_arch = "wasm32"))]
    let wake = l.wake.clone();
    #[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
    let loopback = l.pairing_loopback_base.clone();
    // Retain only histories still held by a tab or a pending write.
    l.saved_histories.retain_mut(|history| {
        history.written = false;
        std::sync::Arc::strong_count(&history.rows) > 1
    });
    l.saved_server_connecting = true;
    l.launch_job("remoteBrowse.unreachable", true, async move {
        #[cfg(not(target_arch = "wasm32"))]
        let pairing = if let Some(access) = access {
            match super::access_request::saved_link(
                &profile.base_url,
                profile.tls_pin.clone(),
                access,
                &wake,
                #[cfg(all(test, feature = "test-support"))]
                loopback.as_deref(),
            )
            .await
            {
                Ok(link) => link,
                Err(error) => {
                    return Ok(Reply::ConnectFailed {
                        error: error.message_key(),
                        password_required,
                        clear_saved_pairing: false,
                    });
                }
            }
        } else {
            pairing
        };
        let username = if username.is_empty() {
            "codenomad"
        } else {
            &username
        };
        let backend = match open_profile(
            &host,
            &profile,
            (pairing.is_empty() && !password.is_empty()).then_some((username, password.as_str())),
            (!pairing.is_empty()).then_some(pairing.as_str()),
            expected_server.as_deref(),
        )
        .await
        {
            Ok(backend) => backend,
            Err(error) => {
                return Ok(Reply::ConnectFailed {
                    error: error.error_key(),
                    password_required: !pairing.is_empty()
                        || matches!(error, ServerError::Auth | ServerError::PinMismatch),
                    clear_saved_pairing: false,
                });
            }
        };
        let (server, meta, projects, recents_state) = if expected_server.is_none() {
            let (attested, (projects, recents_state)) = codenomad_client::runtime::zip(
                backend.attest_server_meta(),
                codenomad_client::runtime::zip(
                    backend.projects(),
                    codenomad_client::settings::Owner::State.read(&backend),
                ),
            )
            .await;
            let (server, meta) = attested?;
            (server, meta, projects?, recents_state)
        } else {
            let (server, meta) = backend.attest_server_meta().await?;
            if expected_server.is_some_and(|expected| expected != server) {
                return Ok(Reply::ConnectFailed {
                    error: "remoteBrowse.incompatible",
                    password_required: false,
                    clear_saved_pairing: false,
                });
            }
            let (projects, recents_state) = codenomad_client::runtime::zip(
                backend.projects(),
                codenomad_client::settings::Owner::State.read(&backend),
            )
            .await;
            (server, meta, projects?, recents_state)
        };
        let version_meta = super::VersionMeta::from_json(&meta);
        let recents = recents_state.ok().and_then(super::remote_recents::snapshot);
        Ok(Reply::SavedServerConnected(
            backend,
            projects,
            server,
            version_meta,
            recents,
            browse,
        ))
    });
}

pub(crate) fn restore(
    s: &mut State,
    profile: RemoteServerProfile,
    server: String,
    allow_secrets: bool,
) -> bool {
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    if l.saved_server.is_some() || l.pending || l.project.is_some() || !has_restorable_home(l) {
        return false;
    }
    activate(
        l,
        Some(Selection {
            profile,
            connection: None,
            allow_secrets,
            expected_server: Some(server),
            recent_folders: Default::default(),
            username: TextEdit::default(),
            pairing: TextEdit::default(),
            info_open: false,
        }),
    );
    connect(l);
    true
}

pub(crate) fn reconnect(s: &mut State) -> bool {
    let Some(l) = s.screen.launcher_mut().filter(|l| l.saved_server.is_some()) else {
        return false;
    };
    if !l.pending {
        l.authentication_required = l.project.is_some();
        connect(l);
        s.show_launcher();
    }
    true
}

pub(super) fn secrets(l: &Launcher) -> bool {
    l.password_required
        && l.saved_server
            .as_ref()
            .is_some_and(|selected| selected.allow_secrets)
}

pub(super) fn can_forget(l: &Launcher) -> bool {
    l.error == Some(ServerError::Identity.error_key())
        && l.project.is_none()
        && l.saved_server
            .as_ref()
            .is_some_and(|selection| selection.expected_server.is_none())
}

pub(super) fn forget(s: &mut State, _: &mut Tx) {
    let Some(l) = s
        .screen
        .launcher_mut()
        .filter(|l| can_forget(l) && !l.pending)
    else {
        return;
    };
    let Some(backend) = host(l).cloned() else {
        return;
    };
    let Some(id) = l
        .saved_server
        .as_ref()
        .map(|selection| selection.profile.id.clone())
    else {
        return;
    };
    l.saved_server_connecting = true;
    l.launch_job("remoteBrowse.unreachable", true, async move {
        codenomad_client::settings::servers::forget(&backend, &id)
            .await
            .map_err(|error| error.error_key())?;
        Ok(Reply::SavedServerForgotten)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(id: &str, url: &str) -> RemoteServerProfile {
        RemoteServerProfile {
            id: id.into(),
            name: id.into(),
            base_url: url.into(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        }
    }

    #[test]
    fn switching_between_tabs_on_same_saved_server_preserves_connection_and_generation() {
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let l = s.screen.launcher_mut().unwrap();
        let backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
        let first = Selection::fixture_connected(
            profile("srv-a", "http://127.0.0.1:9999"),
            backend.clone(),
            "server-1".into(),
        );
        assert!(activate(l, Some(first)));
        let gen_after_first = l.connection_generation;
        l.projects = vec![Project {
            id: "ws-1".into(),
            path: "/srv/one".into(),
            temporary: false,
        }];

        // Switching to a second tab bound to the same saved server must short-circuit without
        // bumping connection_generation or dropping cached projects.
        let second = Selection::fixture_connected(
            profile("srv-a", "http://127.0.0.1:9999"),
            backend.clone(),
            "server-1".into(),
        );
        assert!(
            !activate(l, Some(second)),
            "same-server tab switch must reuse active connection without tearing down SSE"
        );
        assert_eq!(l.connection_generation, gen_after_first);
        assert_eq!(l.projects.len(), 1);

        // When re-authentication is required, same-server activation must still reset auth state.
        l.authentication_required = true;
        let auth_retry = Selection::fixture_connected(
            profile("srv-a", "http://127.0.0.1:9999"),
            backend.clone(),
            "server-1".into(),
        );
        assert!(activate(l, Some(auth_retry)));
        assert!(!l.authentication_required);
        let gen_after_auth_reset = l.connection_generation;
        assert_eq!(gen_after_auth_reset, gen_after_first.wrapping_add(1));

        // Switching to a different saved server must still tear down and bump generation.
        let other = Selection::fixture_connected(
            profile("srv-b", "http://127.0.0.1:9998"),
            Backend::unauthenticated("http://127.0.0.1:9998").unwrap(),
            "server-2".into(),
        );
        assert!(activate(l, Some(other)));
        assert_eq!(
            l.connection_generation,
            gen_after_auth_reset.wrapping_add(1)
        );
    }
}
