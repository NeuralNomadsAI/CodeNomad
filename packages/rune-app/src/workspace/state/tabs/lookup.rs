use super::super::{
    Entry, State, Tab, Ui, Workspace, active_workspace, backend_scope, same_folder, strip,
};
use crate::launcher::remote_sidecars::same_remote_server;

pub(in crate::workspace::state) fn path_basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|part| !part.is_empty())
        .unwrap_or(path)
}

impl Workspace {
    pub(crate) fn matches_primary_host(&self, server: Option<&str>) -> bool {
        match self.backend_id.as_deref() {
            None => true,
            Some("web" | "external") => self.server_id.as_deref() == server,
            Some(_) => false,
        }
    }

    pub(crate) fn sanitize_project_name(raw: &str) -> Option<String> {
        let mut out = String::new();
        let mut units = 0;
        for ch in raw
            .trim_start_matches(|c: char| c.is_whitespace() || c.is_control())
            .chars()
        {
            units += ch.len_utf16();
            if units > 256 {
                break;
            }
            out.push(if ch.is_control() { ' ' } else { ch });
        }
        out.truncate(out.trim_end().len());
        (!out.is_empty()).then_some(out)
    }
}

pub fn active_project_title(s: &State) -> Option<&str> {
    let (_, saved) = active_workspace(s)?;
    Some(
        saved
            .project_name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(saved.folder.as_str()),
    )
}

pub fn tab_rename_seed(s: &State, tab_key: &str) -> Option<String> {
    let ui = s.workspace.as_ref()?;
    let entry = ui.entries.iter().find(|entry| entry.key == tab_key)?;
    let Tab::Workspace(saved) = &entry.saved else {
        return None;
    };
    let base_name = s.workspace_hooks.temporary_base_name;
    Some(strip::project_title(entry, saved, base_name))
}

pub fn tab_folder(s: &State, tab_key: &str) -> Option<String> {
    let ui = s.workspace.as_ref()?;
    let (backend_id, server_id) = current_backend_scope(s);
    ui.entries
        .iter()
        .find(|entry| entry.key == tab_key)
        .and_then(|entry| match &entry.saved {
            Tab::Workspace(w)
                if w.backend_id == backend_id
                    && (backend_id.is_none() || w.server_id == server_id) =>
            {
                Some(w.folder.clone())
            }
            _ => None,
        })
}

pub(super) fn current_backend_scope(s: &State) -> (Option<String>, Option<String>) {
    s.screen.launcher().map_or((None, None), backend_scope)
}

pub fn has_tab_key(s: &State, key: &str) -> bool {
    s.workspace.as_ref().is_some_and(|ui| ui.has_tab_key(key))
}

fn find_tab_preferring_active(ui: &Ui, matches: impl Fn(&Entry) -> bool) -> Option<String> {
    if let Some(active) = ui.entries.get(ui.active)
        && matches(active)
    {
        return Some(active.key.clone());
    }
    ui.entries
        .iter()
        .find(|entry| matches(entry))
        .map(|entry| entry.key.clone())
}

pub fn open_tab_for_workspace(s: &State, workspace_id: &str) -> Option<String> {
    let ui = s.workspace.as_ref()?;
    let (backend_id, server_id) = current_backend_scope(s);
    find_tab_preferring_active(ui, |entry| {
        let Tab::Workspace(w) = &entry.saved else {
            return false;
        };
        if w.backend_id != backend_id || (backend_id.is_some() && w.server_id != server_id) {
            return false;
        }
        entry
            .project
            .as_ref()
            .map(|p| p.id.as_str())
            .or(w.workspace_id.as_deref())
            == Some(workspace_id)
    })
}

pub fn open_tab_for_workspace_or_unbound_folder(
    s: &State,
    workspace_id: &str,
    folder: Option<&str>,
) -> Option<String> {
    open_tab_for_workspace(s, workspace_id).or_else(|| {
        let folder = folder?;
        let ui = s.workspace.as_ref()?;
        let (backend_id, server_id) = current_backend_scope(s);
        find_tab_preferring_active(ui, |entry| {
            let Tab::Workspace(w) = &entry.saved else {
                return false;
            };
            entry.project.is_none()
                && w.workspace_id.is_none()
                && same_folder(&w.folder, folder)
                && w.backend_id == backend_id
                && (backend_id.is_none() || w.server_id == server_id)
        })
    })
}

pub fn open_tab_for_folder(s: &State, folder: &str) -> Option<String> {
    let ui = s.workspace.as_ref()?;
    let (backend_id, server_id) = current_backend_scope(s);
    ui.entries.iter().find_map(|entry| match &entry.saved {
        Tab::Workspace(w)
            if same_folder(&w.folder, folder)
                && w.backend_id == backend_id
                && (backend_id.is_none() || w.server_id == server_id) =>
        {
            Some(entry.key.clone())
        }
        _ => None,
    })
}

impl Ui {
    pub(crate) fn device_sidecar_name(
        &self,
        backend: Option<&crate::backend::Backend>,
        id: &str,
    ) -> Option<String> {
        let b = backend?;
        self.entries.iter().find_map(|e| {
            let (item, owner) = e.remote_sidecar.as_ref()?;
            (item.id == id && same_remote_server(owner, b)).then(|| item.name.clone())
        })
    }

    pub(crate) fn device_history_key(&self, tab: &str, paired: bool) -> Option<String> {
        let Tab::Workspace(w) = &self.entries.iter().find(|e| e.key == tab)?.saved else {
            return None;
        };
        let profile = w
            .backend_id
            .as_deref()
            .filter(|id| !matches!(*id, "external" | "web"))
            .unwrap_or("");
        if profile.is_empty() && !paired {
            return None;
        }
        Some(crate::launcher::device_tabs::key(
            profile,
            w.server_id.as_deref()?,
            &w.folder,
            false,
        ))
    }

    pub(crate) fn device_tab_index(&self, tab: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.key == tab)
    }

    pub(crate) fn device_tab_key(
        &self,
        profile: &str,
        server: &str,
        path: &str,
        sidecar: bool,
    ) -> Option<String> {
        self.entries.iter().find_map(|e| {
            let matches = match &e.saved {
                Tab::Workspace(w) if !sidecar => {
                    let same = if profile.is_empty() {
                        e.selected_server.is_none() && w.matches_primary_host(Some(server))
                    } else {
                        w.backend_id.as_deref() == Some(profile)
                            && w.server_id.as_deref() == Some(server)
                    };
                    same && same_folder(&w.folder, path)
                }
                Tab::SideCar(id) if sidecar && id == path => match &e.remote_sidecar {
                    None => profile.is_empty(),
                    Some((_, b)) => {
                        !profile.is_empty()
                            && b.client.server_identity() == Some(server)
                            && b.base.ends_with(&format!("/api/backends/{profile}/"))
                    }
                },
                _ => false,
            };
            matches.then(|| e.key.clone())
        })
    }

    pub(crate) fn mobile_open_tabs(
        &self,
        host: &str,
        previous: Option<u64>,
    ) -> Option<(u64, serde_json::Value)> {
        if !self.ready || Some(self.revision) == previous {
            return None;
        }
        let rows: Vec<_> = self
            .entries
            .iter()
            .filter_map(|e| {
                let (profile, server, path, name, sidecar) = match &e.saved {
                    Tab::Workspace(w)
                        if !w.temporary && !e.project.as_ref().is_some_and(|p| p.temporary) =>
                    {
                        let profile = w
                            .backend_id
                            .as_deref()
                            .filter(|id| !matches!(*id, "external" | "web"))
                            .unwrap_or("");
                        let server = w.server_id.as_deref()?;
                        if profile.is_empty() && server != host {
                            return None;
                        }
                        (
                            profile,
                            server,
                            w.folder.as_str(),
                            w.project_name.as_deref().unwrap_or(""),
                            false,
                        )
                    }
                    Tab::SideCar(id) => match &e.remote_sidecar {
                        None => ("", host, id.as_str(), id.as_str(), true),
                        Some((item, b)) => (
                            b.base.trim_end_matches('/').rsplit('/').next()?,
                            b.client.server_identity()?,
                            id.as_str(),
                            item.name.as_str(),
                            true,
                        ),
                    },
                    _ => return None,
                };
                let key = crate::launcher::device_tabs::key(profile, server, path, sidecar);
                Some(serde_json::json!({
                    "key":key, "profile":profile, "server":server,
                    "path":path, "name":name, "sidecar":sidecar
                }))
            })
            .collect();
        Some((self.revision, serde_json::Value::Array(rows)))
    }
}
