mod active;
mod owned_dirs;
mod parents;
mod pending;
mod share;

pub(in crate::workspace::state) use share::{refresh_idle_presentation, share_pending};

use super::super::strip::matches_launcher_host;
use super::super::{Entry, State, Tx, Ui};
use super::authority::attested_server;
use super::hints::{apply_hints, apply_hints_for_source, entry_knows_root, observe_bound_tab};
use super::{ACTIVE_HYDRATION_INITIAL_BACKOFF_SECS, ACTIVE_HYDRATION_MAX_BACKOFF_SECS};
use crate::{backend::Backend, catalog::Project, settings};

#[derive(Default)]
struct PhaseOutcome {
    changed: bool,
    refresh_parents: bool,
}

struct EntryContext {
    is_active: bool,
    auth_blocked: bool,
    backend: Option<Backend>,
    project: Option<Project>,
    now: f64,
    keep_unseen: bool,
}

struct LauncherPollState {
    shared_conn: Option<Backend>,
    auth_required: bool,
    pairing_blocked: bool,
}

impl LauncherPollState {
    fn capture(s: &State) -> Self {
        let shared_conn = s.screen.launcher().and_then(|l| l.connection.clone());
        let auth_required = s
            .screen
            .launcher()
            .is_some_and(|l| l.authentication_required);
        #[cfg(target_arch = "wasm32")]
        let pairing_blocked = crate::platform::pairing::required(s);
        #[cfg(not(target_arch = "wasm32"))]
        let pairing_blocked = false;
        Self {
            shared_conn,
            auth_required,
            pairing_blocked,
        }
    }

    fn entry_context(
        &self,
        entry: &Entry,
        is_active: bool,
        s: &State,
        bg_auth_expired: bool,
        now: f64,
        keep_unseen: bool,
    ) -> EntryContext {
        let on_launcher_host = matches_launcher_host(entry, s);
        let backend = entry
            .binding
            .clone()
            .or_else(|| on_launcher_host.then(|| self.shared_conn.clone()).flatten());
        let auth_blocked =
            on_launcher_host && (self.auth_required || self.pairing_blocked) || bg_auth_expired;
        let project = entry.project.clone();
        EntryContext {
            is_active,
            auth_blocked,
            backend,
            project,
            now,
            keep_unseen,
        }
    }
}

fn schedule_backoff(retry_backoff: &mut f64, retry_after: &mut Option<f64>, now: f64, tx: &mut Tx) {
    let next_backoff = if *retry_backoff > 0.0 {
        (*retry_backoff * 2.0).min(ACTIVE_HYDRATION_MAX_BACKOFF_SECS)
    } else {
        ACTIVE_HYDRATION_INITIAL_BACKOFF_SECS
    };
    *retry_backoff = next_backoff;
    let retry_at = now + next_backoff;
    *retry_after = Some(retry_at);
    tx.wake_at(retry_at);
}

fn retry_ready(retry_after: &mut Option<f64>, now: f64, tx: &mut Tx) -> bool {
    let Some(retry_at) = *retry_after else {
        return true;
    };
    if now < retry_at {
        tx.wake_at(retry_at);
        false
    } else {
        *retry_after = None;
        true
    }
}

fn apply_watch_hints(ui: &mut Ui, s: &mut State, now: f64, keep_unseen: bool) -> bool {
    let mut changed = false;
    if let Some((watch_id, generation, hints)) = s
        .screen
        .launcher()
        .and_then(|l| l.catalogue_watch.as_ref())
        .map(|watch| {
            let (generation, hints) = watch.take_session_activity();
            (watch.id(), generation, hints)
        })
    {
        changed |= apply_hints(ui, s, watch_id, generation, hints, now, keep_unseen);
    }
    let background = ui.background_watches.take_session_activity();
    for (backend, watch_id, generation, hints) in background {
        changed |= apply_hints_for_source(
            ui,
            s,
            Some(backend),
            false,
            watch_id,
            generation,
            hints,
            now,
            keep_unseen,
        );
    }
    changed
}

fn observe_entry_local(
    entry: &mut Entry,
    is_active: bool,
    s: &State,
    now: f64,
    keep_unseen: bool,
    tx: &mut Tx,
) -> bool {
    let mut changed = observe_bound_tab(entry, is_active, s, now, keep_unseen);
    let agent = if is_active {
        s.agent.as_ref()
    } else {
        entry
            .cache
            .as_ref()
            .and_then(crate::workspace::cache::Cache::agent)
    };
    if let Some(agent) = agent {
        changed |= entry
            .idle_markers
            .reconcile_agent_pending(agent, now, keep_unseen);
        if agent.marker_refresh_pending() {
            tx.wake_at(now);
        }
    }
    let (retry_changed, retry_deadline) = entry.idle_markers.poll_retry_deadlines(now);
    changed |= retry_changed;
    if is_active && let Some(deadline) = retry_deadline {
        tx.wake_at(deadline);
    }
    changed
}

fn tracks_viewed(active: &Entry, other: &Entry, session: &str) -> bool {
    other.idle_markers.tracks(session)
        && attested_server(active).is_some_and(|id| attested_server(other) == Some(id))
}

fn mark_viewed_entry(
    entries: &mut [Entry],
    index: usize,
    active_index: usize,
    viewed: Option<&str>,
    s: &State,
    keep_unseen: bool,
) -> bool {
    let Some(session) = viewed else {
        return false;
    };
    let is_active = index == active_index;
    if !is_active && !tracks_viewed(&entries[active_index], &entries[index], session) {
        return false;
    }
    let known_root = entry_knows_root(&entries[index], is_active, s, session);
    entries[index]
        .idle_markers
        .mark_viewed(session, keep_unseen, known_root)
}

pub(in crate::workspace::state) fn poll(s: &mut State, ui: &mut Ui, now: f64, tx: &mut Tx) -> bool {
    let keep_unseen = settings::keep_unseen_subagent_idle_status(s);
    let mut changed = apply_watch_hints(ui, s, now, keep_unseen);
    let active_index = ui.active;
    let viewed = ui
        .entries
        .get(active_index)
        .and_then(|entry| super::api::viewed_in(s, entry))
        .map(str::to_owned);
    let launcher = LauncherPollState::capture(s);
    let nested = owned_dirs::nested_root_pairs(&ui.entries);

    let mut refresh_parents = false;
    for index in 0..ui.entries.len() {
        let is_active = index == active_index;
        changed |= observe_entry_local(&mut ui.entries[index], is_active, s, now, keep_unseen, tx);
        let bg_auth_expired = ui.entries[index]
            .binding
            .as_ref()
            .is_some_and(|b| ui.background_watches.auth_expired(b));
        let ctx = launcher.entry_context(
            &ui.entries[index],
            is_active,
            s,
            bg_auth_expired,
            now,
            keep_unseen,
        );
        refresh_parents |= ctx.project.as_ref().is_some_and(|p| {
            ui.entries[index]
                .idle_markers
                .pending_hydration_workspace
                .as_ref()
                != Some(&p.id)
        });

        changed |= active::poll(&mut ui.entries[index], &ctx, s, tx);
        let pending_outcome = pending::poll(&mut ui.entries[index], &ctx, s, tx);
        changed |= pending_outcome.changed;
        refresh_parents |= pending_outcome.refresh_parents;
        changed |= parents::poll(&mut ui.entries[index], &ctx, s, tx);
        changed |= mark_viewed_entry(
            &mut ui.entries,
            index,
            active_index,
            viewed.as_deref(),
            s,
            keep_unseen,
        );
        let owned_outcome = owned_dirs::poll(&mut ui.entries[index], &ctx, s, &nested, index, tx);
        changed |= owned_outcome.changed;
        refresh_parents |= owned_outcome.refresh_parents;
    }
    changed |= share_pending(&mut ui.entries, refresh_parents, now, keep_unseen);
    changed |= share::refresh_idle_presentation_in(s, ui, now, tx);
    changed
}
