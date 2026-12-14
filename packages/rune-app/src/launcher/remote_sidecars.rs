//! The SideCars a browsed saved server registered, listed through the local host's relay and
//! shown as that server's preview content.
use super::{Launcher, device_tabs};
use crate::{backend::Backend, history::Result};
use codenomad_client::{
    Receiver, TryRecvError, bounded,
    runtime::{Instant, until_closed},
    sidecars::{Catalog, SideCar},
};
use std::time::Duration;

pub(super) fn content_allowed(s: &crate::State) -> bool {
    let Some(l) = s.screen.launcher() else {
        return false;
    };
    browsed_server(l).is_some()
        || (super::sidecars_supported(l)
            && l.version_meta.as_ref().is_some_and(|meta| {
                meta.local_request == Some(true)
                    || (meta.sidecars_allowed && s.version_refresh.sidecar_access_current(l))
            }))
}

pub(crate) fn open_recent_sidecar(s: &mut crate::State, sidecar: SideCar, tx: &mut rune::Tx) {
    open_recent_by_id(s, &sidecar.id, tx);
}

const OPEN_FAILED: &str = "sidecars.open.errorTitle";

struct Retry {
    device: Option<String>,
    target: device_tabs::Target,
}

pub(super) fn clear_retry(l: &mut Launcher) {
    l.remote_sidecars.retry = None;
    if matches!(
        l.error,
        Some(OPEN_FAILED | "sidecars.open.notFound" | "sidecars.status.stopped")
    ) {
        l.error = None;
    }
}

pub(crate) fn open_device(s: &mut crate::State, target: device_tabs::Target, tx: &mut rune::Tx) {
    let remote = target.sidecar && !target.profile.is_empty();
    if let Some(l) = s.screen.launcher_mut() {
        clear_retry(l);
    }
    // Joining needs no Browse slot. Activation revalidates the endpoint on the tab's relay.
    if remote
        && let Some(l) = s.screen.launcher()
        && l.server_id.as_ref() == Some(&target.server)
        && let Some(selected) = &l.saved_server
        && selected.profile.id == target.profile
        && super::view::still_saved(s, &selected.profile)
        && let Some(backend) = browsed_server(l)
        && backend.client.server_identity() == Some(target.server.as_str())
        && let Some(key) = crate::workspace::open_tab_for_remote_sidecar(s, backend, &target.path)
        && display_items(l).any(|item| item.id == target.path && item.status.is_running())
    {
        let backend = backend.clone();
        focus_remote_sidecar(s, key, backend, &target.path, tx);
        return;
    }
    device_tabs::open(s, target.clone(), tx);
    if remote
        && let Some(l) = s.screen.launcher_mut()
        && l.saved_server
            .as_ref()
            .is_some_and(|p| p.profile.id == target.profile)
    {
        l.remote_sidecars.retry = Some(Retry {
            device: l.device_tabs.selected.clone(),
            target,
        });
    }
}

pub(super) fn can_retry(l: &Launcher) -> bool {
    l.error == Some(OPEN_FAILED)
        && l.remote_sidecars.retry.as_ref().is_some_and(|retry| {
            retry.device == l.device_tabs.selected
                && l.saved_server
                    .as_ref()
                    .is_some_and(|p| p.profile.id == retry.target.profile)
                && l.server_id.as_ref() == Some(&retry.target.server)
        })
}

pub(super) fn retry_open(s: &mut crate::State, tx: &mut rune::Tx) {
    let Some(l) = s.screen.launcher_mut().filter(|l| can_retry(l)) else {
        return;
    };
    let Some(retry) = l.remote_sidecars.retry.take() else {
        return;
    };
    if l.remote_sidecars.refresh.flight.is_none() {
        l.remote_sidecars.refresh = ListRefresh::default();
        l.remote_sidecars.read = Read::Waiting;
    }
    open_device(s, retry.target, tx);
}

pub(super) fn open_recent_by_id(s: &mut crate::State, id: &str, tx: &mut rune::Tx) {
    if let Some(l) = s.screen.launcher_mut() {
        l.device_tabs.cancel_open();
        clear_retry(l);
    }
    let Some(l) = s.screen.launcher().filter(|_| content_allowed(s)) else {
        return;
    };
    if let Some(selected) = &l.saved_server
        && !super::view::still_saved(s, &selected.profile)
    {
        return;
    }
    let running = |sc: &SideCar| sc.id == id && sc.status.is_running();
    if let Some(backend) = browsed_server(l).cloned() {
        if let Some(sidecar) = items(l).iter().find(|sc| running(sc)).cloned() {
            open_remote_sidecar(s, sidecar, backend, tx);
        } else if let (Some(selected), Some(server)) = (&l.saved_server, &l.server_id) {
            let profile = &selected.profile;
            let target = device_tabs::Target {
                key: device_tabs::key(&profile.id, server, id, true),
                profile: profile.id.clone(),
                server: server.clone(),
                path: id.into(),
                sidecar: true,
                source: profile.name.clone(),
            };
            open_device(s, target, tx);
        }
    } else if let Some(sidecar) = crate::settings::sidecars_snapshot(s)
        .into_iter()
        .find(running)
    {
        crate::workspace::open_sidecar_in_tab(s, sidecar, None, tx);
    }
}

pub(crate) fn open_remote_sidecar(
    s: &mut crate::State,
    sidecar: SideCar,
    backend: Backend,
    tx: &mut rune::Tx,
) -> bool {
    if let Some(key) = crate::workspace::open_tab_for_remote_sidecar(s, &backend, &sidecar.id) {
        return focus_remote_sidecar(s, key, backend, &sidecar.id, tx);
    }
    crate::workspace::open_remote_sidecar_in_tab(s, sidecar, backend, tx)
}

fn focus_remote_sidecar(
    s: &mut crate::State,
    key: String,
    backend: Backend,
    id: &str,
    tx: &mut rune::Tx,
) -> bool {
    if let Some(l) = s.screen.launcher_mut() {
        l.device_tabs.cancel_open();
    }
    crate::workspace::select(s, &key, tx);
    if crate::workspace::active_sidecar_tab_key(s).as_ref() != Some(&key) {
        return false;
    }
    remember(s, backend, id);
    true
}

pub(crate) fn remember(s: &mut crate::State, backend: Backend, id: &str) {
    if backend.client.relayed() {
        super::device_tabs::remember_sidecar(s, Some(&backend), id, super::recent::now_epoch_ms());
    }
}

const REFRESH: Duration = Duration::from_secs(5);

pub(crate) fn same_remote_server(a: &Backend, b: &Backend) -> bool {
    // Closing a Settings observer expires its live attestation, not the relay identity.
    if a.client.relayed() || b.client.relayed() {
        return a.client.same_relay_generation(&b.client)
            && a.client.server_identity() == b.client.server_identity();
    }
    a.base == b.base
        && !a.client.attestation_revoked()
        && !b.client.attestation_revoked()
        && a.client.server_identity() == b.client.server_identity()
}

pub(crate) fn apply_change(
    s: &mut crate::State,
    backend: &Backend,
    id: &str,
    saved: Option<&SideCar>,
    tx: &mut rune::Tx,
) {
    if let Some(l) = s.screen.launcher_mut()
        && browsed_server(l).is_some_and(|b| same_remote_server(b, backend))
    {
        let list = &mut l.remote_sidecars;
        if list.generation != Some(l.connection_generation) {
            *list = RemoteSideCars {
                generation: Some(l.connection_generation),
                ..Default::default()
            };
        }
        // Drop the pre-write read. The visible surface will start a fresh one.
        list.refresh = ListRefresh::default();
        list.read = Read::Waiting;
        list.snapshot.retain(|item| item.id != id);
        list.snapshot.extend(saved.cloned());
        list.partial.retain(|sc| sc.id != id);
        list.retained.retain(|sc| sc.id != id);
    }
    if let Some(ui) = &mut s.workspace {
        ui.update_remote_sidecar(backend, id, saved);
    }
    if s.preview.active_sidecar.as_ref().is_some_and(|active| {
        active.sidecar.id == id && same_remote_server(&active.backend, backend)
    }) {
        if let Some(saved) = saved {
            crate::preview::saved_remote_sidecar(s, saved, tx);
        } else {
            crate::preview::close_sidecar_preview(s, tx);
        }
    }
}

#[derive(PartialEq)]
enum Read {
    Waiting,
    Complete,
    Partial,
    Failed,
}

impl Default for Read {
    fn default() -> Self {
        Self::Waiting
    }
}

#[derive(Default)]
pub(crate) struct RemoteSideCars {
    /// The connection generation the list belongs to.
    generation: Option<u64>,
    snapshot: Vec<SideCar>,
    partial: Vec<SideCar>,
    retained: Vec<SideCar>,
    read: Read,
    failed_lookup: bool,
    retry: Option<Retry>,
    refresh: ListRefresh,
}

impl RemoteSideCars {
    fn has_overlay(&self) -> bool {
        !self.partial.is_empty() || !self.retained.is_empty()
    }

    fn replace_partial(&mut self, items: Vec<SideCar>) {
        let previous = std::mem::replace(&mut self.partial, items);
        let current: std::collections::HashMap<_, _> = self
            .partial
            .iter()
            .map(|sc| (sc.id.as_str(), sc.status))
            .collect();
        // Even if an older observation is evicted, never revive a stopped registration.
        for sc in &mut self.snapshot {
            if let Some(status) = current.get(sc.id.as_str()) {
                sc.status = *status;
            }
        }
        // Keep omitted rows for display only, newest first, within one response budget.
        let mut bytes = 0;
        self.retained = previous
            .into_iter()
            .chain(std::mem::take(&mut self.retained))
            .filter(|sc| !current.contains_key(sc.id.as_str()))
            .take_while(|sc| {
                bytes += size_of::<SideCar>()
                    + sc.id.capacity()
                    + sc.name.capacity()
                    + sc.created_at.capacity()
                    + sc.updated_at.capacity();
                bytes <= 2 * 1024 * 1024
            })
            .collect();
    }
}

/// One reader per visible surface. Dropping it cancels the previous selection's read.
#[derive(Clone, Default)]
pub(crate) struct ListRefresh {
    flight: Option<Receiver<Result<Catalog>>>,
    next_read: Option<Instant>,
}

impl ListRefresh {
    pub(crate) fn poll(
        &mut self,
        backend: &Backend,
        wake: &codenomad_client::Wake,
        tx: &mut rune::Tx,
    ) -> Option<Result<Catalog>> {
        let now = Instant::now();
        if let Some(flight) = &self.flight {
            let result = match flight.try_recv() {
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Closed) => Err("SideCar catalogue unavailable".into()),
                Ok(result) => result,
            };
            self.flight = None;
            self.next_read = Some(now + REFRESH);
            tx.wake_after(REFRESH);
            return Some(result);
        }
        if let Some(next) = self.next_read
            && now < next
        {
            tx.wake_after(next.saturating_duration_since(now));
            return None;
        }
        let (out, rx) = bounded(1);
        self.flight = Some(rx);
        let wake = wake.clone();
        let backend = backend.clone();
        crate::platform::spawn(async move {
            let read = async {
                if backend.client.needs_capability_recheck()
                    || backend.client.has_unattested_stream_drop()
                {
                    backend.attest_server().await?;
                }
                codenomad_client::sidecars::catalog(&backend).await
            };
            if let Some(result) = until_closed(&out, read).await {
                let _ = out.send(result).await;
                wake();
            }
        });
        None
    }
}

/// The browsed saved server's connection, when its SideCars can be listed.
pub(crate) fn browsed_server(l: &Launcher) -> Option<&Backend> {
    l.saved_server.as_ref()?;
    l.connection.as_ref().filter(|backend| {
        !l.authentication_required
            && backend.client.relayed()
            && backend.client.supports("sidecars")
    })
}

// A partial response can confirm an ID, but never remove a row from the last full snapshot.
pub(crate) fn display_items(l: &Launcher) -> impl Iterator<Item = &SideCar> {
    let list = &l.remote_sidecars;
    let current = browsed_server(l).is_some() && list.generation == Some(l.connection_generation);
    let observed = list.partial.iter().chain(&list.retained);
    let updated: std::collections::HashSet<_> = observed.clone().map(|sc| sc.id.as_str()).collect();
    observed
        .chain(
            list.snapshot
                .iter()
                .filter(move |item| !updated.contains(item.id.as_str())),
        )
        .filter(move |_| current)
}

pub(crate) fn items(l: &Launcher) -> &[SideCar] {
    if browsed_server(l).is_some() && l.remote_sidecars.generation == Some(l.connection_generation)
    {
        let list = &l.remote_sidecars;
        match list.read {
            Read::Complete => &list.snapshot,
            Read::Partial => &list.partial,
            Read::Waiting | Read::Failed => &[],
        }
    } else {
        &[]
    }
}

// Called only for a device lookup that didn't match any confirmed registration.
pub(super) fn loaded(l: &mut Launcher) -> bool {
    let list = &mut l.remote_sidecars;
    if list.generation != Some(l.connection_generation) {
        return false;
    }
    list.failed_lookup = matches!(list.read, Read::Partial | Read::Failed);
    list.read == Read::Complete
}

pub(super) fn poll_device_tabs(s: &mut crate::State, tx: &mut rune::Tx) -> bool {
    let changed = device_tabs::poll(s, tx);
    // History can also deselect a phone when it disappears from the inventory.
    if let Some(l) = s.screen.launcher_mut()
        && l.remote_sidecars
            .retry
            .as_ref()
            .is_some_and(|retry| retry.device != l.device_tabs.selected)
    {
        clear_retry(l);
        return true;
    }
    // History queues an unresolved miss again. Only a read still in flight warrants waiting.
    if let Some(l) = s.screen.launcher_mut()
        && std::mem::take(&mut l.remote_sidecars.failed_lookup)
    {
        l.device_tabs.cancel_open();
        l.error = Some(OPEN_FAILED);
        return true;
    }
    changed
}

pub(super) fn poll(
    l: &mut Launcher,
    visible: bool,
    wake: &codenomad_client::Wake,
    tx: &mut rune::Tx,
) -> bool {
    let generation = l.connection_generation;
    let backend = browsed_server(l).filter(|_| visible).cloned();
    let list = &mut l.remote_sidecars;
    let scope = backend.as_ref().map(|_| generation);
    let mut changed = false;
    if list.generation != scope {
        changed = !list.snapshot.is_empty() || list.has_overlay();
        *list = RemoteSideCars {
            generation: scope,
            retry: list.retry.take().filter(|retry| {
                l.saved_server
                    .as_ref()
                    .is_some_and(|p| p.profile.id == retry.target.profile)
                    && l.server_id
                        .as_ref()
                        .is_none_or(|id| id == &retry.target.server)
            }),
            ..Default::default()
        };
    }
    let Some(backend) = backend else {
        return changed;
    };
    match list.refresh.poll(&backend, wake, tx) {
        Some(Ok(catalog)) if catalog.complete => {
            list.read = Read::Complete;
            changed |= list.has_overlay() || list.snapshot != catalog.items;
            list.snapshot = catalog.items;
            list.partial.clear();
            list.retained.clear();
        }
        Some(Ok(catalog)) => {
            list.read = Read::Partial;
            if list.partial != catalog.items {
                list.replace_partial(catalog.items);
                changed = true;
            }
        }
        Some(Err(_)) => list.read = Read::Failed,
        None if list.refresh.flight.is_some() => list.read = Read::Waiting,
        None => {}
    }
    changed
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::{
        files::test_http::{Http, wait},
        launcher::saved_server::Selection,
    };
    use codenomad_client::settings::servers::{RemoteServerProfile, admit_profile};
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn quick_launcher_joins_open_sidecar_during_refresh_even_at_capacity() {
        use crate::{catalog::Project, shell::new_instance_launcher as quick, workspace};

        let (mut s, server) = crate::launcher::view::browsing_studio();
        let mut tx = rune::Tx::default();
        let l = s.screen.launcher_mut().unwrap();
        let backend = browsed_server(l).unwrap().clone();
        let project = Project {
            id: "studio-project".into(),
            path: "/studio".into(),
            temporary: false,
        };
        l.project = Some(project.clone());
        workspace::opened(&mut s, &project);
        let project_tab = s.workspace.as_ref().unwrap().active_key().to_owned();
        let docs = json!({
            "id":"docs","name":"Docs","port":8765,"insecure":true,
            "prefixMode":"strip","status":"running"
        });
        server.store.lock().unwrap().push(docs.clone());
        let item = codenomad_client::sidecars::parse_sidecar(&docs).unwrap();
        assert!(workspace::open_remote_sidecar_in_tab(
            &mut s,
            item.clone(),
            backend,
            &mut tx
        ));
        let docs_tab = workspace::active_sidecar_tab_key(&s).unwrap();
        for count in [3, workspace::MAX_TABS_LIMIT] {
            for i in s.workspace.as_ref().unwrap().tab_count()..count {
                workspace::new_tab(&mut s, &mut tx);
                let filler = Project {
                    id: format!("filler-{i}"),
                    path: format!("/filler-{i}"),
                    temporary: false,
                };
                s.screen.launcher_mut().unwrap().project = Some(filler.clone());
                workspace::opened(&mut s, &filler);
            }
            workspace::select(&mut s, &project_tab, &mut tx);
            let l = s.screen.launcher_mut().unwrap();
            let (_held, rx) = bounded(1);
            l.remote_sidecars.generation = Some(l.connection_generation);
            l.remote_sidecars.snapshot = vec![item.clone()];
            l.remote_sidecars.refresh.flight = Some(rx);
            let wake = l.wake.clone();
            poll(l, true, &wake, &mut tx);
            assert!(items(l).is_empty());
            assert!(display_items(l).any(|sc| sc.id == "docs"));
            assert!(quick::open(&mut s, &mut tx));
            // Up from the search field selects the last row, the only listed SideCar.
            for key in [rune::Key::Up, rune::Key::Enter] {
                let event = rune::KeyEvent {
                    key,
                    mods: Default::default(),
                };
                assert!(quick::handle_key(&mut s, &event, &mut tx));
            }
            assert_eq!(
                s.workspace.as_ref().unwrap().active_key(),
                docs_tab.as_str()
            );
            assert_eq!(s.workspace.as_ref().unwrap().tab_count(), count);
            assert!(crate::preview::is_active_sidecar(&s));
        }
    }

    #[test]
    fn phone_source_change_revokes_pending_open_and_failed_retry() {
        use crate::launcher::{remote_recents, saved_server};

        let (s, _server) = crate::launcher::view::browsing_studio();
        let phone = "01234567-1234-4321-8000-0123456789ab";
        let other = "01234567-1234-4321-8000-0123456789ac";
        let key = device_tabs::key("", "srv-remote-crud", "docs", true);
        let l = s.screen.launcher().unwrap();
        let history = l.saved_server.as_ref().unwrap().recent_folders.clone();
        *history.lock().unwrap() = remote_recents::snapshot(json!({"deviceTabs":{
            (phone):{"os":"ios","open":[{
                "key":key,"profile":"","server":"srv-remote-crud","path":"docs","sidecar":true
            }]},
            (other):{"os":"android","open":[]}
        }}));
        let mut rt = rune::Runtime::new(s, crate::view, (1120.0, 760.0), rune::Env::default());
        let click = |rt: &mut rune::Runtime<crate::State>, key: &str| {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
        };
        let settle = |s: &mut crate::State, tx: &mut rune::Tx| {
            let l = s.screen.launcher_mut().unwrap();
            let wake = l.wake.clone();
            poll(l, true, &wake, tx);
            poll_device_tabs(s, tx);
        };
        for change in ["server", "phone", "unpaired"] {
            let (out, rx) = bounded(1);
            rt.update(|s, tx| {
                saved_server::select_device(s, Some(phone), tx);
                let l = s.screen.launcher_mut().unwrap();
                l.remote_sidecars.generation = Some(l.connection_generation);
                l.remote_sidecars.refresh.flight = Some(rx.clone());
            });
            rt.update(settle);
            rt.frame(0.02);
            click(&mut rt, &format!("device-recent-{key}"));
            rt.update(settle);
            assert!(
                rt.state
                    .screen
                    .launcher()
                    .unwrap()
                    .remote_sidecars
                    .retry
                    .is_some()
            );
            if change != "server" {
                assert!(out.try_send(Err("offline".into())).is_ok());
                rt.update(settle);
                assert!(can_retry(rt.state.screen.launcher().unwrap()));
                if change == "phone" {
                    rt.update(|s, tx| saved_server::select_device(s, Some(other), tx));
                    rt.update(|s, tx| saved_server::select_device(s, Some(phone), tx));
                } else {
                    *history.lock().unwrap() = None;
                    rt.update(|s, tx| {
                        poll_device_tabs(s, tx);
                    });
                }
                rt.update(retry_open);
            } else {
                click(&mut rt, "launcher-saved-server-studio");
                assert!(
                    rt.state
                        .screen
                        .launcher()
                        .unwrap()
                        .device_tabs
                        .selected
                        .is_none()
                );
                let docs = codenomad_client::sidecars::parse_sidecar(&json!({
                    "id":"docs","name":"Docs","port":8765,"insecure":true,
                    "prefixMode":"strip","status":"running"
                }))
                .unwrap();
                assert!(
                    out.try_send(Ok(Catalog {
                        items: vec![docs],
                        complete: true
                    }))
                    .is_ok()
                );
                rt.update(settle);
                assert_eq!(items(rt.state.screen.launcher().unwrap()).len(), 1);
            }
            let l = rt.state.screen.launcher().unwrap();
            assert!(!can_retry(l));
            assert!(l.remote_sidecars.retry.is_none());
            assert_ne!(l.error, Some(OPEN_FAILED));
            assert!(crate::workspace::active_sidecar_tab_key(&rt.state).is_none());
        }
    }

    #[test]
    fn successive_partial_catalogs_keep_the_last_seen_status_only_for_display() {
        use crate::launcher::{recent, remote_recents};

        let (mut s, server) = crate::launcher::view::browsing_studio();
        let l = s.screen.launcher().unwrap();
        let history = &l.saved_server.as_ref().unwrap().recent_folders;
        *history.lock().unwrap() = remote_recents::snapshot(json!({"sidecarRecents":{"docs":1}}));
        let mut tx = rune::Tx::default();
        let (out, woke) = bounded(1);
        let wake: codenomad_client::Wake = Arc::new(move || {
            let _ = out.try_send(());
        });
        let read = |l: &mut Launcher, rows, tx: &mut rune::Tx| {
            *server.store.lock().unwrap() = rows;
            l.remote_sidecars.refresh.next_read = None;
            poll(l, true, &wake, tx);
            assert!(items(l).is_empty());
            crate::platform::block_on(wait(woke.recv())).unwrap();
            poll(l, true, &wake, tx)
        };
        for (id, status, complete) in [
            ("docs", "running", true),
            ("docs", "stopped", false),
            ("other", "running", false),
            ("other", "stopped", false),
            ("third", "running", false),
        ] {
            let mut rows = vec![json!({
                "id":id, "name":id, "port":8765, "insecure":true,
                "prefixMode":"strip", "status":status
            })];
            if !complete {
                rows.push(json!({}));
            }
            let l = s.screen.launcher_mut().unwrap();
            assert!(read(l, rows, &mut tx));
            let [confirmed] = items(l) else {
                panic!("only {id} should be confirmed")
            };
            assert_eq!(confirmed.id, id);
            let entries = recent::collect_recent_entries(&s);
            assert_eq!(entries.len(), 1);
            let recent::RecentKind::SideCar(docs) = &entries[0].kind else {
                panic!("expected a recent SideCar")
            };
            assert_eq!(docs.id, "docs");
            let expected = if complete { "running" } else { "stopped" };
            assert_eq!(docs.status.as_str(), expected, "after {id} {status}");
        }
        let l = s.screen.launcher_mut().unwrap();
        read(l, vec![json!({})], &mut tx);
        assert!(items(l).is_empty());
        assert_eq!(display_items(l).count(), 3);
        assert!(display_items(l).any(|sc| sc.id == "other" && !sc.status.is_running()));
        let backend = browsed_server(l).unwrap().clone();
        apply_change(&mut s, &backend, "other", None, &mut tx);
        let l = s.screen.launcher_mut().unwrap();
        assert!(!display_items(l).any(|sc| sc.id == "other"));
        assert!(read(l, vec![], &mut tx));
        assert_eq!(display_items(l).count(), 0);
    }

    #[test]
    fn device_open_uses_partial_matches_and_stops_on_failed_lookups() {
        let (mut s, server) = crate::launcher::view::browsing_studio();
        let mut tx = rune::Tx::default();
        let target = device_tabs::Target {
            key: device_tabs::key("studio", "srv-remote-crud", "docs", true),
            server: "srv-remote-crud".into(),
            profile: "studio".into(),
            path: "docs".into(),
            sidecar: true,
            source: "Studio".into(),
        };
        let docs = json!({
            "id":"docs", "kind":"port", "name":"Docs", "port":8765,
            "insecure":true, "prefixMode":"strip", "status":"running"
        });
        let mut other = docs.clone();
        other["id"] = "other".into();
        let deliver = |s: &mut crate::State, rows, tx: &mut rune::Tx| {
            *server.store.lock().unwrap() = rows;
            let l = s.screen.launcher_mut().unwrap();
            let wake = l.wake.clone();
            let result = crate::platform::block_on(codenomad_client::sidecars::catalog(
                browsed_server(l).unwrap(),
            ));
            let (out, rx) = bounded(1);
            assert!(out.try_send(result).is_ok());
            l.remote_sidecars.generation = Some(l.connection_generation);
            l.remote_sidecars.refresh.flight = Some(rx);
            poll(l, true, &wake, tx);
            poll_device_tabs(s, tx);
        };
        open_device(&mut s, target.clone(), &mut tx);
        deliver(&mut s, vec![other.clone(), json!({})], &mut tx);
        assert!(can_retry(s.screen.launcher().unwrap()));
        // A later passive read cannot open a failed request.
        deliver(&mut s, vec![docs.clone()], &mut tx);
        assert!(crate::workspace::active_sidecar_tab_key(&s).is_none());
        for _ in 0..2 {
            retry_open(&mut s, &mut tx);
            deliver(&mut s, vec![json!({})], &mut tx);
            let l = s.screen.launcher().unwrap();
            assert!(can_retry(l));
            assert!(display_items(l).any(|sc| sc.id == "docs"));
            assert!(items(l).is_empty());
        }
        retry_open(&mut s, &mut tx);
        deliver(&mut s, vec![], &mut tx);
        assert_eq!(
            s.screen.launcher().unwrap().error,
            Some("sidecars.open.notFound")
        );

        open_device(&mut s, target, &mut tx);
        deliver(&mut s, vec![other, json!({})], &mut tx);
        retry_open(&mut s, &mut tx);
        deliver(&mut s, vec![docs, json!({})], &mut tx);
        assert!(crate::workspace::active_sidecar_tab_key(&s).is_some());
    }

    #[test]
    fn published_sidecar_name_reaches_the_phone_row_without_changing_recency() {
        use crate::{
            launcher::{recent, saved_server},
            settings, workspace,
        };

        let (mut s, _server) = crate::launcher::view::browsing_studio();
        let backend = browsed_server(s.screen.launcher().unwrap())
            .unwrap()
            .clone();
        let mut renamed = codenomad_client::sidecars::parse_sidecar(&json!({
            "id":"docs","name":"Docs","port":8765,"insecure":true,
            "prefixMode":"strip","status":"running"
        }))
        .unwrap();
        assert!(workspace::open_remote_sidecar_in_tab(
            &mut s,
            renamed.clone(),
            backend.clone(),
            &mut rune::Tx::default()
        ));
        let ui = s.workspace.as_mut().unwrap();
        let (revision, before) = ui.mobile_open_tabs("srv-crud", None).unwrap();
        let key = device_tabs::key("studio", "srv-remote-crud", "docs", true);
        let mut row = before
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["key"] == key)
            .unwrap()
            .clone();
        row["time"] = 123.into();
        renamed.name = "Renamed docs".into();
        ui.update_remote_sidecar(&backend, "docs", Some(&renamed));
        let (next, open) = ui.mobile_open_tabs("srv-crud", Some(revision)).unwrap();
        ui.update_remote_sidecar(&backend, "docs", Some(&renamed));
        assert!(ui.mobile_open_tabs("srv-crud", Some(next)).is_none());

        let phone = "01234567-1234-4321-8000-0123456789ab";
        let mut rt = rune::Runtime::new(s, crate::view, (1120.0, 760.0), rune::Env::default());
        rt.update(workspace::new_tab);
        let mut blank = row.clone();
        blank["name"] = "  ".into();
        let mut foreign = row.clone();
        foreign["server"] = "other".into();
        foreign["name"] = "Unrelated".into();
        let label = format!("device-recent-{key}-name");
        for (published, expected) in [(open, "Renamed docs"), (json!([blank, foreign]), "Docs")] {
            settings::fixture_state(
                &mut rt.state,
                json!({
                    "remoteServers":[{"id":"studio","name":"Studio","baseUrl":"https://studio.example"}],
                    "deviceTabs":{(phone):{"os":"ios","rows":{(key.clone()):row},"open":published}}
                }),
            );
            rt.update(|s, tx| saved_server::select_device(s, Some(phone), tx));
            rt.frame(0.02);
            let entries = recent::collect_recent_entries(&rt.state);
            let [entry] = entries.as_slice() else {
                panic!("expected one device row")
            };
            assert_eq!(entry.last_accessed, Some(123));
            assert!(entry.open_elsewhere);
            assert_eq!(entry.display_name, expected);
            assert!(rt.elements().iter().any(|el| {
                el.key.as_deref() == Some(label.as_str()) && el.text.as_deref() == Some(expected)
            }));
        }
    }

    #[test]
    fn browse_wakes_to_refresh_sidecars_without_reselecting_the_server() {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let profile = RemoteServerProfile {
                id: "saved-docs".into(),
                name: "Docs server".into(),
                base_url: "http://127.0.0.1:8000".into(),
                skip_tls_verify: false,
                tls_pin: None,
                ssh: None,
                extra: Default::default(),
            };
            let host = http.backend.clone();
            let admission = tokio::spawn(async move {
                let request = http.accept().await;
                let body =
                    br#"{"apiContract":1,"serverId":"remote-docs","capabilities":["sidecars"]}"#;
                let headers = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-CodeNomad-Backend-Authority: {}\r\nConnection: close\r\n\r\n",
                    body.len(),
                    "a".repeat(43)
                );
                request.send(&headers, body).await;
                http
            });
            let backend = admit_profile(&host, &profile).await.unwrap();
            let http = admission.await.unwrap();
            let client_id = backend.client_id.clone();
            let (wake_out, woke) = bounded(1);
            let mut launcher = Launcher::fixture();
            launcher.wake = Arc::new(move || {
                let _ = wake_out.try_send(());
            });
            launcher.saved_server = Some(Selection::fixture_connected(
                profile,
                backend.clone(),
                "remote-docs".into(),
            ));
            launcher.connection = Some(backend);
            let generation = launcher.connection_generation;
            let mut rt = rune::Runtime::new(
                launcher,
                |_, _| rune::col(),
                (100.0, 100.0),
                rune::Env::default(),
            );
            rt.poll = Some(|l, _, tx| {
                let wake = l.wake.clone();
                poll(l, true, &wake, tx)
            });

            rt.frame(0.0);
            for (code, status) in [(200, "stopped"), (503, "stopped"), (200, "running")] {
                let request = http.accept().await;
                assert!(
                    request
                        .header
                        .starts_with("GET /api/backends/saved-docs/api/sidecars ")
                );
                let body = if code == 200 {
                    json!({"sidecars": [{
                        "id":"docs", "kind":"port", "name":"Docs", "port":8765, "insecure":true, "prefixMode":"strip", "status":status
                    }]})
                } else {
                    json!({"error":"temporarily unavailable"})
                };
                request.reply(code, body).await;
                wait(woke.recv()).await.unwrap();
                rt.frame(0.02);
                let sidecars: Vec<_> = display_items(&rt.state).collect();
                assert_eq!(sidecars.len(), 1);
                assert_eq!(sidecars[0].id, "docs");
                assert_eq!(sidecars[0].status.as_str(), status);
                assert_eq!(items(&rt.state).is_empty(), code != 200);
                assert_eq!(rt.state.connection_generation, generation);
                assert_eq!(rt.state.connection.as_ref().unwrap().client_id, client_id);
                if status == "stopped" {
                    let due = rt
                        .wake_deadline()
                        .expect("Browse must schedule its next SideCar refresh");
                    let delay = due - rt.clock;
                    assert!((4.9..5.2).contains(&delay), "wake delay {delay}");
                    tokio::time::sleep(REFRESH).await;
                    rt.frame(delay + 0.01);
                }
            }
            // A confirmed removal supersedes a list already requested by Browse.
            let mut s = crate::init();
            let mut l = rt.state;
            let backend = l.connection.clone().unwrap();
            let old = items(&l)[0].clone();
            let (out, rx) = bounded(1);
            l.remote_sidecars.refresh.flight = Some(rx);
            s.screen = crate::Screen::Launcher(Box::new(l));
            apply_change(&mut s, &backend, "docs", None, &mut rune::Tx::default());
            let _ = out.try_send(Ok(Catalog {
                items: vec![old],
                complete: true,
            }));
            let l = s.screen.launcher_mut().unwrap();
            let wake = l.wake.clone();
            poll(l, true, &wake, &mut rune::Tx::default());
            assert!(items(l).is_empty());
        });
    }
}
