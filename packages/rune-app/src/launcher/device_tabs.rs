//! The opening device owns the history. The destination only resolves the selected item.
use super::{
    Launcher,
    recent::{self, RecentEntry, RecentKind},
    saved_server,
};
use crate::{State, backend::Backend, settings};
use codenomad_client::runtime::Instant;
use codenomad_client::{
    Receiver, TryRecvError, bounded,
    settings::{Owner, PatchOutcome},
};
use rune::Tx;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub key: String,
    pub server: String,
    pub profile: String,
    pub path: String,
    pub sidecar: bool,
    pub source: String,
}

#[derive(Default)]
pub(super) struct History {
    pub selected: Option<String>,
    opening: Option<Target>,
    owner: String,
    pending: Vec<Value>,
    flight: Option<Receiver<PatchOutcome>>,
    sent: Vec<Value>,
    retry: Option<Instant>,
    #[cfg(mobile)]
    open: Option<Value>,
    #[cfg(mobile)]
    revision: Option<u64>,
}

impl History {
    pub fn clear_selection(&mut self) {
        self.selected = None;
        self.opening = None;
    }

    fn bind(&mut self, owner: &str) {
        if self.owner != owner {
            *self = Self {
                owner: owner.to_owned(),
                ..Default::default()
            };
        }
    }
}

pub(crate) fn paired(l: &Launcher) -> bool {
    cfg!(mobile)
        || saved_server::host(l).is_some_and(|host| {
            host.client.is_paired_device()
                || saved_server::host_version_meta(l)
                    .and_then(|m| m.local_request)
                    .is_some_and(|local| !local)
        })
}

fn device(l: &Launcher) -> &'static str {
    if paired(l) { "mobile" } else { "computer" }
}

pub(crate) fn key(profile: &str, server: &str, path: &str, sidecar: bool) -> String {
    let path = if sidecar {
        path.to_owned()
    } else {
        codenomad_client::server_path_comparison_key(path)
            .map(|p| p.into_owned())
            .unwrap_or_else(|| path.to_owned())
    };
    codenomad_client::speech::sha256_bytes_hex(
        json!([profile, server, path, sidecar])
            .to_string()
            .as_bytes(),
    )
}

fn record(
    s: &mut State,
    profile: String,
    server: String,
    path: &str,
    name: Option<&str>,
    sidecar: bool,
    time: u64,
) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let Some(host) = saved_server::host(l) else {
        return;
    };
    let owner = host.client_id.clone();
    let id = key(&profile, &server, path, sidecar);
    l.device_tabs.bind(&owner);
    let mut row = json!({
        "key":id, "profile":profile, "server":server, "path":path,
        "name":name, "sidecar":sidecar, "time":time
    });
    if name.is_none() {
        row.as_object_mut().unwrap().remove("name");
    }
    l.device_tabs.pending.push(row);
    (l.wake)();
}

pub(super) fn remember_folder(s: &mut State, path: &str, time: u64, name: Option<&str>) {
    let Some(l) = s.screen.launcher() else { return };
    let Some(server) = l.server_id.clone() else {
        return;
    };
    let profile = l
        .saved_server
        .as_ref()
        .map(|p| p.profile.id.clone())
        .unwrap_or_default();
    record(s, profile, server, path, name, false, time);
}

pub(super) fn remember_sidecar(s: &mut State, backend: Option<&Backend>, id: &str, time: u64) {
    let Some(l) = s.screen.launcher() else { return };
    let Some(host) = saved_server::host(l) else {
        return;
    };
    let (profile, server) = if let Some(b) = backend {
        let Some(profile) = b
            .base
            .strip_prefix(&host.base)
            .and_then(|v| v.strip_prefix("api/backends/"))
            .and_then(|v| v.strip_suffix('/'))
        else {
            return;
        };
        let Some(server) = b.client.server_identity() else {
            return;
        };
        (profile.to_owned(), server.to_owned())
    } else {
        let Some(server) = saved_server::host_server_id(l) else {
            return;
        };
        (String::new(), server.to_owned())
    };
    let name = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.device_sidecar_name(backend, id))
        .or_else(|| {
            settings::sidecars_snapshot(s)
                .into_iter()
                .find(|item| item.id == id && backend.is_none())
                .map(|item| item.name)
        });
    record(
        s,
        profile,
        server,
        id,
        Some(name.as_deref().unwrap_or(id)),
        true,
        time,
    );
}

pub(super) fn devices(s: &State, l: &Launcher) -> Vec<(String, String)> {
    let prefs = s.settings.shared.borrow();
    let remote = l
        .saved_server
        .as_ref()
        .map(|p| p.recent_folders.lock().unwrap());
    let data = match remote.as_deref() {
        Some(snapshot) => snapshot.as_ref().map(|v| &v.devices),
        None => prefs.saved(Owner::State).map(|v| &v["deviceTabs"]),
    };
    data.and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(id, _)| id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        .filter_map(|(id, v)| {
            let os = match v["os"].as_str()? {
                "android" => "Android",
                "ios" => "iOS",
                _ => return None,
            };
            let name = v["deviceName"].as_str().unwrap_or(os);
            Some((id.clone(), format!("{name} · {}", &id[..6])))
        })
        .collect()
}

pub(crate) fn append(
    s: &State,
    l: &Launcher,
    entries: &mut Vec<RecentEntry>,
    selection: Option<&str>,
) {
    let prefs = s.settings.shared.borrow();
    let Some(host) = saved_server::host(l) else {
        return;
    };
    let own = device(l);
    let selected = selection.unwrap_or(own);
    let remote = selection
        .and(l.saved_server.as_ref())
        .map(|p| p.recent_folders.lock().unwrap());
    let data = match remote.as_deref() {
        Some(snapshot) => snapshot.as_ref().and_then(|v| v.devices.get(selected)),
        None => prefs
            .saved(Owner::State)
            .and_then(|v| v["deviceTabs"].get(selected)),
    };
    let mut rows = data
        .and_then(|v| v["rows"].as_object())
        .cloned()
        .unwrap_or_default();
    let open = data.and_then(|v| v["open"].as_array());
    if let Some(open) = open.filter(|_| selected != own) {
        for item in open {
            if let Some(id) = item["key"].as_str() {
                rows.entry(id).or_insert_with(|| item.clone());
            }
        }
    }
    if selected == own && l.device_tabs.owner == host.client_id {
        for item in l.device_tabs.sent.iter().chain(&l.device_tabs.pending) {
            if let Some(id) = item["key"].as_str() {
                let mut next = item.clone();
                if next.get("name").is_none()
                    && let Some(previous) = rows.get(id)
                {
                    next["name"] = previous["name"].clone();
                }
                rows.insert(id.to_owned(), next);
            }
        }
    }
    let profiles = settings::remote_servers_snapshot(s);
    for (id, item) in rows {
        let (Some(path), Some(profile), Some(server), Some(sidecar)) = (
            item["path"].as_str(),
            item["profile"].as_str(),
            item["server"].as_str(),
            item["sidecar"].as_bool(),
        ) else {
            continue;
        };
        if path.is_empty() || server.is_empty() || id != key(profile, server, path, sidecar) {
            continue;
        }
        // A phone paired to the selected server may reference only that server here.
        let profile = if remote.is_some() {
            if !profile.is_empty() || l.server_id.as_deref() != Some(server) {
                continue;
            }
            l.saved_server.as_ref().unwrap().profile.id.as_str()
        } else {
            profile
        };
        let source = if profile.is_empty() {
            if saved_server::host_server_id(l) != Some(server) {
                continue;
            }
            super::view::host_display(
                Some(host),
                saved_server::host_version_meta(l).and_then(|m| m.local_request),
            )
            .1
        } else {
            let Some(p) = profiles.iter().find(|p| p.id == profile) else {
                continue;
            };
            codenomad_client::settings::servers::display_name(p, &profiles)
        };
        let target = Target {
            key: id.clone(),
            server: server.into(),
            profile: profile.into(),
            path: path.into(),
            sidecar,
            source,
        };
        let label = item["name"].as_str().filter(|v| !v.is_empty());
        entries.push(RecentEntry {
            open_tab_key: s
                .workspace
                .as_ref()
                .and_then(|ui| ui.device_tab_key(profile, server, path, sidecar)),
            open_elsewhere: selected != own
                && open.is_some_and(|o| o.iter().any(|v| v["key"] == id)),
            display_name: recent::project_display_name(path, label),
            display_path: if sidecar {
                crate::strings::t("folderSelection.recent.sidecar").into()
            } else {
                recent::display_path(path)
            },
            path: path.into(),
            project_id: None,
            last_accessed: item["time"].as_u64(),
            kind: RecentKind::Device(target),
        });
    }
}

pub(crate) fn rename(s: &mut State, key: &str, name: &str) {
    let Some(l) = s.screen.launcher() else { return };
    let mut entries = Vec::new();
    append(s, l, &mut entries, None);
    if let Some(entry) = entries
        .into_iter()
        .find(|e| matches!(&e.kind, RecentKind::Device(t) if !t.sidecar && t.key == key))
        && let RecentKind::Device(t) = entry.kind
    {
        record(
            s,
            t.profile,
            t.server,
            &t.path,
            Some(name.trim()),
            false,
            entry.last_accessed.unwrap_or_default(),
        );
    }
}

pub(super) fn remove(s: &mut State, id: &str, tx: &mut Tx) {
    super::dismiss_recent_menu(s, tx);
    if let Some(l) = s.screen.launcher_mut()
        && l.device_tabs.selected.is_none()
        && let Some(owner) = saved_server::host(l).map(|b| b.client_id.clone())
    {
        l.device_tabs.bind(&owner);
        l.device_tabs.pending.push(json!({"key":id}));
        tx.instant();
    }
}

pub(crate) fn open(s: &mut State, target: Target, tx: &mut Tx) {
    if target.profile.is_empty() {
        if !s.screen.launcher().is_some_and(|l| {
            l.saved_server.is_none() && l.server_id.as_ref() == Some(&target.server)
        }) {
            return;
        }
        if target.sidecar {
            if let Some(item) = settings::sidecars_snapshot(s)
                .into_iter()
                .find(|sc| sc.id == target.path)
            {
                open_sidecar(s, item, tx);
            } else if let Some(l) = s.screen.launcher_mut() {
                l.error = Some("sidecars.open.notFound");
            }
        } else {
            super::choose_project(s, &target.path, tx)
        }
        return;
    }
    let Some(profile) = settings::remote_servers_snapshot(s)
        .into_iter()
        .find(|p| p.id == target.profile)
    else {
        return;
    };
    let Some(l) = s.screen.launcher() else { return };
    if !super::view::saved_servers_supported(s, l) {
        return;
    }
    let allow = super::server_add::secret_entry_allowed(l);
    if saved_server::select(s, profile, allow, tx)
        && let Some(l) = s.screen.launcher_mut()
    {
        l.device_tabs.opening = Some(target);
        tx.instant();
    }
}

fn open_sidecar(s: &mut State, item: codenomad_client::sidecars::SideCar, tx: &mut Tx) {
    if item.status.is_running() {
        super::open_recent_sidecar(s, item, tx);
    } else if let Some(l) = s.screen.launcher_mut() {
        l.error = Some("sidecars.status.stopped");
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if let Some(l) = s.screen.launcher()
        && let Some(id) = &l.device_tabs.selected
        && !devices(s, l).iter().any(|(key, _)| key == id)
    {
        s.screen
            .launcher_mut()
            .unwrap()
            .device_tabs
            .clear_selection();
        tx.instant();
    }
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    if !l.pending
        && !l.authentication_required
        && let Some(target) = l.device_tabs.opening.take()
    {
        if l.saved_server
            .as_ref()
            .is_some_and(|p| p.profile.id == target.profile)
            && l.server_id.as_ref() == Some(&target.server)
            && l.connection.is_some()
        {
            if !target.sidecar {
                super::choose_project(s, &target.path, tx);
                return true;
            }
            if let Some(item) = super::remote_sidecars::items(l)
                .iter()
                .find(|item| item.id == target.path)
                .cloned()
            {
                open_sidecar(s, item, tx);
                return true;
            }
            if super::remote_sidecars::browsed_server(l).is_some()
                && !super::remote_sidecars::loaded(l)
            {
                l.device_tabs.opening = Some(target);
            } else {
                l.error = Some("sidecars.open.notFound");
                return true;
            }
        } else if l.connection.is_some() {
            l.error = Some("remoteRestore.refused");
            return true;
        }
    }
    let Some(host) = saved_server::host(l) else {
        return false;
    };
    if !cfg!(mobile)
        && l.device_tabs.retry.is_none()
        && l.device_tabs.pending.is_empty()
        && l.device_tabs.flight.is_none()
        && l.device_tabs.owner == host.client_id
    {
        return false;
    }
    let host = host.clone();
    l.device_tabs.bind(&host.client_id);
    let id = device(l);
    let h = &mut l.device_tabs;
    let mut changed = false;
    if let Some(rx) = &h.flight {
        match rx.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Ok(PatchOutcome::Applied(value)) => {
                h.retry = None;
                s.settings.shared.borrow_mut().apply_device_tabs(&value);
            }
            _ => {
                if h.retry.is_none() {
                    #[cfg(mobile)]
                    {
                        h.open = None;
                        h.revision = None;
                    }
                    h.sent.append(&mut h.pending);
                    h.pending = std::mem::take(&mut h.sent);
                    h.retry = Some(Instant::now() + std::time::Duration::from_secs(3));
                } else {
                    h.retry = None;
                    l.error = Some("settings.preferenceSaveFailed");
                }
            }
        }
        h.sent.clear();
        h.flight = None;
        changed = true;
    }
    if let Some(retry) = h.retry
        && retry > Instant::now()
    {
        tx.wake_after(retry.saturating_duration_since(Instant::now()));
        return changed;
    }
    let mut patch = json!({});
    #[cfg(mobile)]
    if let Some(ui) = &s.workspace
        && let Some(server) = host.client.server_identity()
        && let Some((revision, open)) = ui.mobile_open_tabs(server, h.revision)
    {
        h.revision = Some(revision);
        if h.open.as_ref() != Some(&open) {
            patch["open"] = open.clone();
            h.open = Some(open);
        }
    }
    if h.pending.is_empty() && patch.get("open").is_none() {
        if changed {
            settings::invalidate_state_snapshot(s);
        }
        return changed;
    }
    patch["os"] = std::env::consts::OS.into();
    h.sent = std::mem::take(&mut h.pending);
    for item in &h.sent {
        let key = item["key"].as_str().unwrap();
        patch["rows"][key] = if item.get("path").is_some() {
            let mut row = item.clone();
            if row.get("name").is_none()
                && let Some(name) = patch["rows"][key].get("name")
            {
                row["name"] = name.clone();
            }
            row
        } else {
            Value::Null
        };
    }
    let (out, rx) = bounded(1);
    h.flight = Some(rx);
    let wake = l.wake.clone();
    crate::platform::spawn(async move {
        let result = Owner::State
            .patch(&host, &json!({"deviceTabs":{(id):patch}}), false)
            .await;
        let _ = out.send(result).await;
        wake();
    });
    true
}
