use super::super::{Launcher, device_tabs, remote_recents, saved_server};
use super::{
    dismiss_recent_menu,
    recent_diff::{
        Rows, merge_recent_folders_diff, same_recent_path, set_recent_name, trim_recents,
        upsert_recent_row,
    },
};
use crate::{State, backend::Backend};
use codenomad_client::{bounded, settings::PatchOutcome};
use rune::Tx;

type Renames = Vec<(String, Option<String>)>;

pub(crate) fn current_recent_rows(s: &State) -> Option<Vec<serde_json::Value>> {
    let l = s.screen.launcher()?;
    l.connection
        .as_ref()
        .and_then(|b| l.recent_writes.iter().find(|q| q.matches(b)))
        .map(|q| q.rows.clone())
        .or_else(|| match &l.saved_server {
            Some(server) => server
                .recent_folders
                .lock()
                .unwrap()
                .as_ref()
                .map(|snapshot| snapshot.folders.clone()),
            None => crate::settings::recent_folders_raw(s),
        })
}

pub(in crate::launcher) struct RecentWrite {
    backend: Backend,
    saved: Option<saved_server::RecentFolders>,
    sent: Rows,
    rows: Rows,
    pending_names: Renames,
    rx: codenomad_client::Receiver<PatchOutcome>,
}

impl RecentWrite {
    fn queue_name(&mut self, folder: &str, name: Option<&str>) {
        self.pending_names
            .retain(|(path, _)| !same_recent_path(path, folder));
        self.pending_names
            .push((folder.to_owned(), name.map(str::to_owned)));
        set_recent_name(&mut self.rows, folder, name);
    }

    pub(in crate::launcher) fn saved_snapshot(
        &self,
        backend: &Backend,
    ) -> Option<saved_server::RecentFolders> {
        self.saved
            .as_ref()
            .filter(|_| self.matches(backend))
            .cloned()
    }

    pub(in crate::launcher) fn matches(&self, backend: &Backend) -> bool {
        self.backend.client.same_connection(&backend.client)
            || self.backend.client.same_relay_generation(&backend.client)
    }

    fn start(
        backend: Backend,
        saved: Option<saved_server::RecentFolders>,
        base: Rows,
        rows: Rows,
        names: Renames,
        wake: rune::Waker,
    ) -> Self {
        let (tx, rx) = bounded(1);
        let mut display = rows.clone();
        for (folder, name) in &names {
            set_recent_name(&mut display, folder, name.as_deref());
        }
        let job = Self {
            backend: backend.clone(),
            saved,
            sent: display.clone(),
            rows: display,
            pending_names: Vec::new(),
            rx,
        };
        crate::platform::spawn(async move {
            let result = codenomad_client::settings::mutate_recent_folders(&backend, |current| {
                let mut changed = rows != base;
                if changed {
                    if *current == base {
                        current.clone_from(&rows);
                        trim_recents(current);
                    } else {
                        *current = merge_recent_folders_diff(&base, &rows, std::mem::take(current));
                    }
                }
                for (folder, name) in &names {
                    changed |= set_recent_name(current, folder, name.as_deref());
                }
                changed
            })
            .await;
            let _ = tx.send(result).await;
            wake();
        });
        job
    }
}

fn queue_recent_folders_patch(s: &mut State, rows: Rows) {
    let base = current_recent_rows(s);
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let Some(backend) = l.connection.clone() else {
        return;
    };
    enqueue(l, backend, base, rows);
}

fn enqueue(l: &mut Launcher, backend: Backend, base: Option<Rows>, rows: Rows) {
    if let Some(q) = l.recent_writes.iter_mut().find(|q| q.matches(&backend)) {
        q.rows = rows;
    } else {
        let saved = l
            .saved_server
            .as_ref()
            .filter(|_| {
                l.connection
                    .as_ref()
                    .is_some_and(|b| b.client.same_connection(&backend.client))
            })
            .map(|server| server.recent_folders.clone());
        l.recent_writes.push(RecentWrite::start(
            backend,
            saved,
            base.unwrap_or_default(),
            rows,
            Vec::new(),
            l.wake.clone(),
        ));
    }
}

const RECENT_TOUCH_COALESCE_MS: u64 = 60_000;

/// Refreshes the active non-temporary project's timestamp in Recent tabs on real session activity.
pub(crate) fn touch_active_recent(s: &mut State) {
    touch_active_recent_at(s, super::super::recent::now_epoch_ms());
}

pub(crate) fn touch_active_recent_at(s: &mut State, now_ms: u64) {
    if now_ms == 0 || !crate::settings::state_loaded(s) {
        return;
    }
    let Some(l) = s.screen.launcher() else {
        return;
    };
    let Some(project) = l.project.as_ref() else {
        return;
    };
    if project.temporary || l.connection.is_none() || l.authentication_required {
        return;
    }
    let folder = project.path.clone();
    if folder.trim().is_empty() {
        return;
    }
    let uses_device_tabs = l.saved_server.is_some() || device_tabs::paired(l);
    let (existing, max_time) = if uses_device_tabs {
        let Some(server) = l.server_id.as_deref() else {
            return;
        };
        let profile = l
            .saved_server
            .as_ref()
            .map_or("", |p| p.profile.id.as_str());
        let id = device_tabs::key(profile, server, &folder, false);
        let (existing, mut max_time) = device_tabs::own_recent_times(s, l, &id);
        if !device_tabs::paired(l)
            && let Some(rows) = crate::settings::recent_folders_raw(s)
        {
            max_time = max_time.max(
                rows.iter()
                    .filter_map(|row| row["lastAccessed"].as_u64())
                    .max()
                    .unwrap_or(0),
            );
        }
        (existing, max_time)
    } else {
        let Some(rows) = current_recent_rows(s) else {
            return;
        };
        let existing = rows
            .iter()
            .find(|row| {
                row["path"]
                    .as_str()
                    .is_some_and(|p| same_recent_path(p, &folder))
            })
            .and_then(|row| row["lastAccessed"].as_u64())
            .unwrap_or(0);
        let max_time = rows
            .iter()
            .filter_map(|row| row["lastAccessed"].as_u64())
            .max()
            .unwrap_or(0);
        (existing, max_time)
    };
    if existing > 0
        && existing == max_time
        && now_ms.saturating_sub(existing) < RECENT_TOUCH_COALESCE_MS
    {
        return;
    }
    remember_recent_with_name(s, &folder, now_ms, None);
}

/// Moves a folder opened on this connection to the front of its recent history, keeping its
/// saved name (or applying `custom_name` when provided).
pub(crate) fn remember_recent(s: &mut State, folder: &str, now_ms: u64) {
    remember_recent_with_name(s, folder, now_ms, None);
}

pub(crate) fn remember_recent_with_name(
    s: &mut State,
    folder: &str,
    now_ms: u64,
    custom_name: Option<&str>,
) {
    if folder.trim().is_empty() {
        return;
    }
    let remote = s
        .screen
        .launcher()
        .is_some_and(|l| l.saved_server.is_some());
    if remote || s.screen.launcher().is_some_and(device_tabs::paired) {
        device_tabs::remember_folder(s, folder, now_ms, custom_name);
        return;
    }
    let rows = match current_recent_rows(s) {
        Some(rows) => rows,
        None if !crate::settings::state_loaded(s) => Vec::new(),
        None => return,
    };
    // Evict after merging so an eviction isn't an explicit removal.
    let next = upsert_recent_row(rows, folder, now_ms, custom_name);
    queue_recent_folders_patch(s, next);
}

/// Persists a kept primary-host temporary folder to `ui.recentFolders`, even when the user
/// currently has a saved-server tab active (in which case it patches the primary host directly
/// without disturbing the active saved server's recent list).
pub(crate) fn remember_kept_recent(
    s: &mut State,
    backend: &crate::backend::Backend,
    folder: &str,
    now_ms: u64,
    custom_name: Option<&str>,
) {
    if folder.trim().is_empty() {
        return;
    }
    if s.screen.launcher().is_some_and(device_tabs::paired) {
        device_tabs::remember_kept(s, backend, folder, now_ms, custom_name);
        return;
    }
    if s.screen
        .launcher()
        .is_some_and(|l| l.saved_server.is_none())
    {
        remember_recent_with_name(s, folder, now_ms, custom_name);
        return;
    }
    let base = crate::settings::recent_folders_raw(s);
    if base.is_none() && crate::settings::state_loaded(s) {
        return;
    }
    if let Some(l) = s.screen.launcher_mut() {
        let rows = l
            .recent_writes
            .iter()
            .find(|q| q.matches(backend))
            .map(|q| q.rows.clone())
            .unwrap_or_else(|| base.clone().unwrap_or_default());
        let next = upsert_recent_row(rows, folder, now_ms, custom_name);
        enqueue(l, backend.clone(), base, next.clone());
        crate::settings::update_recent_folders_optimistic(
            s,
            &serde_json::json!({"recentFolders": next}),
        );
    }
}

pub(crate) fn persist_tab_name(s: &mut State, key: &str, name: Option<&str>) {
    let paired = s.screen.launcher().is_some_and(device_tabs::paired);
    if let Some(folder) = crate::workspace::tab_folder(s, key) {
        if !paired
            || s.screen
                .launcher()
                .is_some_and(|l| l.saved_server.is_some())
        {
            persist_recent_name(s, &folder, name);
        }
        return;
    }
    let Some((folder, backend, server)) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.inactive_recent_target(key))
    else {
        return;
    };
    let saved = server.map(|server| server.recent_folders.clone());
    let rows = match &saved {
        Some(snapshot) => snapshot
            .lock()
            .unwrap()
            .as_ref()
            .map(|value| value.folders.clone()),
        None => crate::settings::recent_folders_raw(s),
    }
    .unwrap_or_default();
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if saved.is_none()
        && (paired
            || !saved_server::host(l)
                .is_some_and(|host| host.client.same_connection(&backend.client)))
    {
        return;
    }
    enqueue_name(l, backend.clone(), saved, rows, folder, name);
}

// The display snapshot can be missing or stale, even for the active tab.
fn enqueue_name(
    l: &mut Launcher,
    backend: Backend,
    saved: Option<saved_server::RecentFolders>,
    rows: Rows,
    folder: &str,
    name: Option<&str>,
) {
    if let Some(job) = l.recent_writes.iter_mut().find(|q| q.matches(&backend)) {
        job.queue_name(folder, name);
    } else {
        l.recent_writes.push(RecentWrite::start(
            backend,
            saved,
            rows.clone(),
            rows,
            vec![(folder.to_owned(), name.map(str::to_owned))],
            l.wake.clone(),
        ));
    }
}

fn persist_recent_name(s: &mut State, folder: &str, custom_name: Option<&str>) {
    let trimmed = custom_name.map(str::trim).filter(|n| !n.is_empty());
    if folder.trim().is_empty() {
        return;
    }
    let rows = current_recent_rows(s);
    if let Some(l) = s.screen.launcher_mut() {
        l.custom_names
            .retain(|(path, _)| !same_recent_path(path, folder));
        if let Some(name) = trimmed {
            l.custom_names.push((folder.to_owned(), name.to_owned()));
        }
        let Some(backend) = l.connection.clone() else {
            return;
        };
        let saved = l
            .saved_server
            .as_ref()
            .map(|server| server.recent_folders.clone());
        if saved.is_some() || rows.is_some() {
            enqueue_name(l, backend, saved, rows.unwrap_or_default(), folder, trimmed);
        }
    }
}

pub(crate) fn rename_recent(s: &mut State, folder: &str, raw_name: &str) {
    let trimmed = raw_name.trim();
    if folder.trim().is_empty() || trimmed.is_empty() {
        return;
    }
    crate::workspace::rename_folder(s, folder, trimmed);
    persist_recent_name(s, folder, Some(trimmed));
}

pub(crate) fn remove_recent(s: &mut State, folder: &str, tx: &mut Tx) {
    dismiss_recent_menu(s, tx);
    if let Some(l) = s.screen.launcher_mut() {
        l.custom_names
            .retain(|(path, _)| !same_recent_path(path, folder));
        if !l
            .removed_recents
            .iter()
            .any(|path| same_recent_path(path, folder))
        {
            l.removed_recents.push(folder.to_owned());
        }
    }
    crate::workspace::remove_closed_recent(s, folder);
    if let Some(mut rows) = current_recent_rows(s) {
        let before = rows.len();
        rows.retain(|row| {
            !row.get("path")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|path| same_recent_path(path, folder))
        });
        if rows.len() != before {
            queue_recent_folders_patch(s, rows);
        }
    }
    tx.instant();
}

pub(in crate::launcher) fn poll_recent_save(s: &mut State) -> bool {
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    let mut home = None;
    let (mut changed, mut failed) = remote_recents::settle_sidecars(l);
    let wake = l.wake.clone();
    let host = saved_server::host(l).cloned();
    l.recent_writes.retain_mut(|q| {
        let outcome = match q.rx.try_recv() {
            Ok(value) => value,
            Err(codenomad_client::TryRecvError::Empty) => return true,
            Err(codenomad_client::TryRecvError::Closed) => PatchOutcome::Uncertain,
        };
        changed = true;
        // Keep the last confirmed snapshot even if a trailing edit fails.
        if let (Some(saved), PatchOutcome::Applied(value)) = (&q.saved, &outcome)
            && let Some(rows) = value["recentFolders"].as_array()
        {
            saved.lock().unwrap().get_or_insert_default().folders = rows.clone();
            if let Some(history) = l.saved_histories.iter_mut().find(|h| h.matches(&q.backend)) {
                history.written = true;
            }
        }
        if q.rows != q.sent || !q.pending_names.is_empty() {
            // Only the trailing edits are new. The first write may already have committed.
            failed |= !matches!(outcome, PatchOutcome::Applied(_));
            *q = RecentWrite::start(
                q.backend.clone(),
                q.saved.clone(),
                q.sent.clone(),
                q.rows.clone(),
                std::mem::take(&mut q.pending_names),
                wake.clone(),
            );
            return true;
        }
        let value = match outcome {
            PatchOutcome::Applied(v) => Some(v),
            _ => {
                failed = true;
                None
            }
        };
        if l.connection.as_ref().is_some_and(|b| q.matches(b)) {
            l.custom_names.clear();
            l.removed_recents.clear();
        }
        if host.as_ref().is_some_and(|b| q.matches(b)) {
            home = Some(value);
        }
        false
    });
    match home {
        Some(Some(value)) => crate::settings::apply_recent_folders_snapshot(s, &value),
        Some(None) => crate::settings::invalidate_state_snapshot(s),
        None => {}
    }
    if failed {
        let loc = crate::settings::app_locale(s);
        crate::strings::with_locale(loc, || {
            if let Some(source) = crate::settings::notification_source(s) {
                s.notifications.enqueue_outcome(
                    source,
                    crate::settings::notification_routing::Category::Settings,
                    None,
                    crate::strings::t("settings.preferenceSaveFailed"),
                    true,
                );
            }
        });
    }
    changed
}
