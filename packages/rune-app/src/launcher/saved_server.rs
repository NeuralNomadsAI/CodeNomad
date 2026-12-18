mod connect;
mod host;
mod selection;
#[cfg(test)]
mod tests;

pub(super) use connect::{can_forget, connect, forget, secrets};
#[cfg(not(target_arch = "wasm32"))]
pub(super) use connect::{can_request_access, request_access};
pub(crate) use connect::{reconnect, restore};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use host::rebind_home_server;
pub(crate) use host::{
    has_restorable_home, host, host_projects, host_server_id, host_version_meta,
};
pub(super) use host::{home_connection, set_home_version_meta};
pub(crate) use selection::{activate, back, capture, invalidate_selection, select, use_home};
pub(super) use selection::{escape, select_device, select_for};

use super::{Backend, Launcher, Project, TextEdit};
use codenomad_client::settings::servers::RemoteServerProfile;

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
