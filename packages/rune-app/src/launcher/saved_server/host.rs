use super::super::{Backend, Launcher, VersionMeta};

pub(crate) fn has_restorable_home(l: &Launcher) -> bool {
    if l.saved_server.is_some() {
        l.home_server.is_some()
    } else {
        l.connection.is_some() && l.server_id.is_some()
    }
}

impl Launcher {
    pub(crate) fn host(&self) -> Option<&Backend> {
        if self.saved_server.is_some() {
            self.home_server
                .as_ref()
                .map(|connection| &connection.backend)
        } else {
            self.connection.as_ref()
        }
    }

    /// `backend` is the server this app started or rejoined on this computer. A loopback address
    /// proves nothing: a tunnel gives one to a server elsewhere.
    pub(crate) fn runs_server(&self, backend: &Backend) -> bool {
        self.has_local_host()
            && self
                .host()
                .is_some_and(|host| host.client.same_connection(&backend.client))
    }

    /// Shows a saved server on another computer, keeping the current connection as home.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(in crate::launcher) fn show_fixture_remote(&mut self) {
        let profile = serde_json::from_value(serde_json::json!({
            "id": "studio", "name": "Studio", "baseUrl": "https://studio.invalid"
        }))
        .unwrap();
        let backend = Backend::unauthenticated("https://studio.invalid/").unwrap();
        super::activate(
            self,
            Some(super::Selection::fixture_connected(
                profile,
                backend,
                "studio".into(),
            )),
        );
    }

    pub(crate) fn host_server_id(&self) -> Option<&str> {
        if self.saved_server.is_some() {
            self.home_server
                .as_ref()
                .map(|connection| connection.server.as_str())
        } else {
            self.server_id.as_deref()
        }
    }

    pub(crate) fn primary_backend_scope(&self) -> (Option<String>, Option<String>) {
        if self.has_local_host() {
            (None, None)
        } else {
            let backend_id = Some(if cfg!(target_arch = "wasm32") {
                "web".into()
            } else {
                "external".into()
            });
            let server_id = self.host_server_id().map(str::to_owned);
            (backend_id, server_id)
        }
    }

    pub(crate) fn host_version_meta(&self) -> Option<&VersionMeta> {
        if self.saved_server.is_some() {
            self.home_server
                .as_ref()
                .and_then(|connection| connection.version_meta.as_ref())
        } else {
            self.version_meta.as_ref()
        }
    }

    pub(crate) fn backend_scope(&self) -> (Option<String>, Option<String>) {
        if let Some(selected) = &self.saved_server {
            return (Some(selected.profile.id.clone()), self.server_id.clone());
        }
        self.primary_backend_scope()
    }
}

pub(crate) fn host(l: &Launcher) -> Option<&Backend> {
    l.host()
}

pub(crate) fn host_version_meta(l: &Launcher) -> Option<&VersionMeta> {
    l.host_version_meta()
}

pub(in crate::launcher) fn home_connection(
    l: &Launcher,
) -> Option<(&Backend, Option<&VersionMeta>)> {
    if l.saved_server.is_none() {
        return None;
    }
    l.home_server
        .as_ref()
        .map(|connection| (&connection.backend, connection.version_meta.as_ref()))
}

pub(in crate::launcher) fn set_home_version_meta(
    l: &mut Launcher,
    client_id: &str,
    meta: VersionMeta,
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

pub(crate) fn host_server_id(l: &Launcher) -> Option<&str> {
    l.host_server_id()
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
