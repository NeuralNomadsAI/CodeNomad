//! The opening device owns the history. The destination only resolves the selected item.
use super::{
    Launcher,
    recent::{self, RecentEntry, RecentKind},
    saved_server,
};
use crate::{State, backend::Backend, settings};
use codenomad_client::runtime::Instant;
use codenomad_client::{
    Receiver,
    settings::{Owner, PatchOutcome},
};
use rune::Tx;
use serde_json::{Value, json};
mod sync;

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
    /// A device of the browsed saved server. The primary host uses `shown`.
    pub selected: Option<String>,
    /// Checked devices until the host confirms them in this device's snapshot.
    shown: Option<Vec<String>>,
    shown_unsent: bool,
    opening: Option<Target>,
    owner: Option<settings::ServerOwner>,
    pending: Vec<Value>,
    flight: Option<Receiver<PatchOutcome>>,
    sent: Vec<Value>,
    retry: Option<(Instant, u64)>,
    open: Option<Value>,
    revision: Option<u64>,
}

impl History {
    fn queue(&mut self, mut row: Value) {
        if let Some(index) = self.pending.iter().position(|v| v["key"] == row["key"]) {
            let previous = self.pending.remove(index);
            if row.get("path").is_some() && row.get("name").is_none() {
                row["name"] = previous["name"].clone();
            }
        }
        if self.pending.len() >= 200 {
            self.pending.remove(0);
        }
        self.pending.push(row);
    }

    pub fn clear_selection(&mut self) {
        self.selected = None;
        self.opening = None;
    }

    pub(super) fn cancel_open(&mut self) {
        self.opening = None;
    }

    fn owns(&self, host: &Backend) -> bool {
        self.owner
            .as_ref()
            .is_some_and(|owner| owner.same_backend_server(host))
    }

    fn bind(&mut self, owner: settings::ServerOwner) {
        if let Some(current) = &self.owner {
            if owner.server().is_none() && current.client_id() == owner.client_id() {
                return;
            }
            if !current.same_server(&owner) {
                *self = Self::default();
            } else if current.client_id() != owner.client_id() {
                // A fresh pairing gets a new device slot even on the same host.
                self.open = None;
                self.revision = None;
            }
        }
        self.owner = Some(owner);
    }
}

pub(crate) fn paired(l: &Launcher) -> bool {
    cfg!(mobile)
        || saved_server::host(l).is_some_and(|host| {
            host.client.is_paired_device()
                || saved_server::host_version_meta(l)
                    .and_then(|m| m.local_request)
                    .map_or_else(
                        || !codenomad_client::http::is_loopback_http_url(&host.base),
                        |local| !local,
                    )
        })
}

fn device(l: &Launcher) -> &'static str {
    if paired(l) { "mobile" } else { "computer" }
}

/// The devices whose tabs Recent tabs lists. Like a browser, it starts with the one in use.
/// Empty while browsing a saved server's own list.
pub(super) fn shown(s: &State, l: &Launcher) -> Vec<String> {
    if l.saved_server.is_some() {
        return l.device_tabs.selected.iter().cloned().collect();
    }
    let supported = saved_server::host(l).is_some_and(|host| supports_history(l, host));
    let mut ids = l.device_tabs.shown.clone().unwrap_or_else(|| {
        let prefs = s.settings.shared.borrow();
        prefs
            .saved(Owner::State)
            .filter(|_| supported)
            .and_then(|state| state["deviceTabs"][device(l)]["shown"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect()
    });
    if !ids.is_empty() {
        let known = devices(s, l);
        ids.retain(|id| id == "computer" || known.iter().any(|d| d.home && d.id == *id));
    }
    if ids.is_empty() {
        ids.push(if supported { device(l) } else { "computer" }.into());
    }
    ids
}

/// Records the checked devices with this device's history. An empty list restores the default.
pub(super) fn show(l: &mut Launcher, ids: Vec<String>) {
    if let Some(owner) = saved_server::host(l).map(settings::ServerOwner::from_backend) {
        l.device_tabs.bind(owner);
    }
    l.device_tabs.shown = Some(ids);
    l.device_tabs.shown_unsent = true;
    (l.wake)();
}

/// Rename and Remove act on this device's list, so they need it to be the only one shown.
pub(super) fn own_history(s: &State, l: &Launcher) -> bool {
    l.saved_server.is_none() && shown(s, l) == [device(l)]
}

pub(super) fn selection_available(s: &State, l: &Launcher) -> bool {
    l.device_tabs.selected.as_ref().is_none_or(|id| {
        l.saved_server.is_some() && devices(s, l).iter().any(|d| !d.home && d.id == *id)
    })
}

fn supports_history(l: &Launcher, host: &Backend) -> bool {
    !paired(l) || host.client.supports("device-tabs")
}

pub(crate) use crate::workspace::device_tab_key as key;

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
    let owner = settings::ServerOwner::from_backend(host);
    let id = key(&profile, &server, path, sidecar);
    l.device_tabs.bind(owner);
    let mut row = json!({
        "key":id, "profile":profile, "server":server, "path":path,
        "name":name, "sidecar":sidecar, "time":time
    });
    if name.is_none() {
        row.as_object_mut().unwrap().remove("name");
    }
    l.device_tabs.queue(row);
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

pub(super) fn remember_kept(
    s: &mut State,
    backend: &Backend,
    path: &str,
    time: u64,
    name: Option<&str>,
) {
    let Some(l) = s.screen.launcher() else { return };
    let Some(host) = saved_server::host(l) else {
        return;
    };
    if settings::ServerOwner::from_backend(backend).same_backend_server(host)
        && let Some(server) = saved_server::host_server_id(l)
    {
        record(s, String::new(), server.to_owned(), path, name, false, time);
    }
}

impl Launcher {
    pub(crate) fn device_folder_name(&self, s: &State, path: &str) -> Option<String> {
        if self.saved_server.is_none() && !paired(self) {
            return None;
        }
        let profile = self
            .saved_server
            .as_ref()
            .map_or("", |p| p.profile.id.as_str());
        let id = key(profile, self.server_id.as_deref()?, path, false);
        let host = saved_server::host(self)?;
        if self.device_tabs.owns(host) {
            for row in self
                .device_tabs
                .pending
                .iter()
                .rev()
                .chain(self.device_tabs.sent.iter().rev())
            {
                if row["key"] == id {
                    if row.get("path").is_none() {
                        return None;
                    }
                    if let Some(name) = row["name"].as_str() {
                        return Some(name.to_owned());
                    }
                }
            }
        }
        if !supports_history(self, host) {
            return None;
        }
        s.settings.shared.borrow().saved(Owner::State)?["deviceTabs"][device(self)]["rows"][id]
            ["name"]
            .as_str()
            .map(str::to_owned)
    }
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

pub(super) enum ClientKind {
    Phone,
    Browser,
    Desktop,
}

pub(super) struct Device {
    pub id: String,
    pub label: String,
    pub home: bool,
    pub kind: ClientKind,
}

fn client_os() -> &'static str {
    if cfg!(target_arch = "wasm32") {
        "web"
    } else {
        std::env::consts::OS
    }
}

fn client(id: &str, home: bool, os: &str, snapshot: &Value) -> Option<Device> {
    let (kind, fallback) = match os {
        "android" => (ClientKind::Phone, "Android"),
        "ios" => (ClientKind::Phone, "iOS"),
        "web" => (ClientKind::Browser, "CodeNomad Web"),
        "windows" => (ClientKind::Desktop, "Windows"),
        "macos" => (ClientKind::Desktop, "macOS"),
        "linux" => (ClientKind::Desktop, "Linux"),
        _ => return None,
    };
    let name = snapshot["deviceName"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    Some(Device {
        id: id.into(),
        label: name.unwrap_or(fallback).into(),
        home,
        kind,
    })
}

pub(super) fn devices(s: &State, l: &Launcher) -> Vec<Device> {
    let prefs = s.settings.shared.borrow();
    let home = prefs
        .saved(Owner::State)
        .and_then(|v| v["deviceTabs"].as_object());
    let remote = l
        .saved_server
        .as_ref()
        .map(|p| p.recent_folders.lock().unwrap());
    let extra = remote
        .as_deref()
        .and_then(Option::as_ref)
        .and_then(|v| v.devices.as_object());
    let mut entries: Vec<Device> = home
        .into_iter()
        .flatten()
        .chain(
            extra
                .into_iter()
                .flatten()
                .filter(|(id, _)| !home.is_some_and(|rows| rows.contains_key(*id))),
        )
        .filter(|(id, _)| id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        .filter_map(|(id, v)| {
            client(
                id,
                home.is_some_and(|rows| rows.contains_key(id)),
                v["os"].as_str()?,
                v,
            )
        })
        .collect();
    if paired(l)
        && let Some(host) = saved_server::host(l)
    {
        let snapshot = home
            .and_then(|rows| rows.get("mobile"))
            .filter(|_| supports_history(l, host));
        let history = &l.device_tabs;
        if supports_history(l, host)
            || (history.owns(host) && (!history.pending.is_empty() || !history.sent.is_empty()))
        {
            let data = snapshot.unwrap_or(&Value::Null);
            let os = data["os"].as_str().unwrap_or(client_os());
            if let Some(caller) = client("mobile", true, os, data) {
                // Browse splits the list at the first saved-server device.
                entries.insert(0, caller);
            }
        }
    }
    let mut counts: std::collections::HashMap<(bool, String), usize> =
        std::collections::HashMap::with_capacity(entries.len());
    for d in &entries {
        *counts.entry((d.home, d.label.to_lowercase())).or_insert(0) += 1;
    }
    for d in &mut entries {
        if d.id != "mobile" && counts[&(d.home, d.label.to_lowercase())] > 1 {
            d.label.push_str(" · ");
            d.label.push_str(&d.id[..6]);
        }
    }
    entries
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
        None if selected == own && !supports_history(l, host) => None,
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
                let row = rows.entry(id).or_insert_with(|| item.clone());
                // Saved SideCars publish their live name; host SideCars publish only their ID.
                if item["sidecar"] == true
                    && row["sidecar"] == true
                    && item["profile"].as_str().is_some_and(|p| !p.is_empty())
                    && row["profile"] == item["profile"]
                    && row["server"] == item["server"]
                    && row["path"] == item["path"]
                    && let Some(name) = item["name"].as_str().map(str::trim)
                    && !name.is_empty()
                    && !name.chars().any(char::is_control)
                {
                    row["name"] = name.into();
                }
            }
        }
    }
    if selected == own && l.device_tabs.owns(host) {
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
    if s.screen.launcher().is_some_and(|l| own_history(s, l))
        && let Some(l) = s.screen.launcher_mut()
        && let Some(owner) = saved_server::host(l).map(settings::ServerOwner::from_backend)
    {
        l.device_tabs.bind(owner);
        l.device_tabs.queue(json!({"key":id}));
        tx.instant();
    }
}

pub(crate) fn open(s: &mut State, target: Target, tx: &mut Tx) {
    if let Some(l) = s.screen.launcher_mut() {
        l.device_tabs.cancel_open();
    }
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
    if target.sidecar
        && l.saved_server.as_ref().is_some_and(|p| {
            codenomad_client::settings::servers::same_destination(&p.profile, &profile)
        })
        && l.server_id.as_ref() == Some(&target.server)
        && let Some(item) = super::remote_sidecars::items(l)
            .iter()
            .find(|item| item.id == target.path)
            .cloned()
    {
        open_sidecar(s, item, tx);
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

pub(crate) fn open_sidecar_link(
    s: &mut State,
    sidecar: codenomad_client::sidecars::SideCar,
    backend: Backend,
    tx: &mut Tx,
) -> bool {
    let is_host = s.workspace.is_none()
        || s.screen
            .launcher()
            .and_then(saved_server::host)
            .is_some_and(|host| {
                host.base == backend.base && host.client.same_connection(&backend.client)
            });
    if is_host {
        if let Some(tab_key) = crate::workspace::open_tab_for_host_sidecar(s, &sidecar.id) {
            super::remember_sidecar_recent(s, &sidecar.id, recent::now_epoch_ms());
            crate::workspace::select(s, &tab_key, tx);
            true
        } else {
            crate::workspace::open_sidecar_in_tab(s, sidecar, Some(backend), tx)
        }
    } else if let Some(tab_key) =
        crate::workspace::open_tab_for_remote_sidecar(s, &backend, &sidecar.id)
    {
        crate::workspace::select(s, &tab_key, tx);
        true
    } else {
        crate::workspace::open_remote_sidecar_in_tab(s, sidecar, backend, tx)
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
        && !selection_available(s, l)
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
    if l.project.is_some() {
        l.device_tabs.cancel_open();
    }
    if !l.pending
        && !l.authentication_required
        && !l.password_required
        && l.connection.is_some()
        && let Some(target) = l.device_tabs.opening.take()
    {
        if l.saved_server
            .as_ref()
            .is_some_and(|p| p.profile.id == target.profile)
            && l.server_id.as_ref() == Some(&target.server)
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
        } else {
            l.error = Some("remoteRestore.refused");
            return true;
        }
    }
    sync::poll(s, tx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::{Launcher, remote_recents, saved_server};
    use codenomad_client::settings::servers::RemoteServerProfile;

    fn test_state() -> State {
        let mut s = crate::init();
        s.screen = crate::screen::Screen::Launcher(Box::new(Launcher::fixture()));
        s
    }

    #[test]
    fn devices_only_append_short_id_on_same_group_name_collision() {
        let mut s = test_state();
        let pixel = "11111111-1111-4111-8111-111111111111";
        let chrome_a = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let chrome_b = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let remote_pixel = "22222222-2222-4222-8222-222222222222";
        let remote_ios = "33333333-3333-4333-8333-333333333333";

        settings::fixture_state(
            &mut s,
            json!({
                "deviceTabs": {
                    (pixel): {"os": "android", "deviceName": "Pixel 9"},
                    (chrome_a): {"os": "web", "deviceName": "Android · Chrome"},
                    (chrome_b): {"os": "web", "deviceName": "android · chrome"}
                }
            }),
        );

        let profile = RemoteServerProfile {
            id: "srv-remote".into(),
            name: "codenomad-2".into(),
            base_url: "https://remote.example:9898".into(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        let backend = Backend::unauthenticated("https://remote.example:9898/").unwrap();
        let selection =
            saved_server::Selection::fixture_connected(profile, backend, "srv-2".into());
        *selection.recent_folders.lock().unwrap() = remote_recents::snapshot(json!({
            "recentFolders": [],
            "deviceTabs": {
                (remote_pixel): {"os": "android", "deviceName": "Pixel 9"},
                (remote_ios): {"os": "ios", "deviceName": "   "}
            }
        }));
        s.screen.launcher_mut().unwrap().saved_server = Some(selection);

        let list = devices(&s, s.screen.launcher().unwrap());
        let label = |id: &str| {
            list.iter()
                .find(|d| d.id == id)
                .map(|d| (d.label.as_str(), d.home))
        };
        assert_eq!(label(pixel), Some(("Pixel 9", true)));
        assert_eq!(label(chrome_a), Some(("Android · Chrome · aaaaaa", true)));
        assert_eq!(label(chrome_b), Some(("android · chrome · bbbbbb", true)));
        assert_eq!(label(remote_pixel), Some(("Pixel 9", false)));
        assert_eq!(label(remote_ios), Some(("iOS", false)));
    }
}
