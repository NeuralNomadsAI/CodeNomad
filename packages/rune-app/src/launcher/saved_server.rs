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
#[cfg(test)]
pub(crate) use selection::activate;
pub(crate) use selection::{back, invalidate_selection, select, use_home};
pub(super) use selection::{escape, select_device, select_for, toggle_device};

#[cfg(test)]
use super::Project;
use super::{Backend, Launcher};
#[cfg(test)]
use codenomad_client::settings::servers::RemoteServerProfile;

pub(crate) use crate::workspace::saved_server::Selection;
pub(super) use crate::workspace::saved_server::{Connection, RecentFolders};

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

pub(super) fn capture_connection(l: &Launcher) -> Option<Connection> {
    Some(Connection {
        backend: l.connection.clone()?,
        server: l.server_id.clone()?,
        projects: l.projects.clone(),
        version_meta: l.version_meta.clone(),
    })
}
