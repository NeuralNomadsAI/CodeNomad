//! Keeps the Missions recorded in `missions.sqlite` moving: reads where each coordinator stopped, then sends the turn
//! it is owed. Decisions and durable state live in `codenomad-missions`; contract in `dev-docs/MISSIONS_ENGINE.md`.
pub(super) mod calendar;
mod changes;
mod guide;
mod link;
pub(crate) mod manage;
mod observe;
mod old;
mod open;
#[cfg(test)]
mod profile_tests;
mod project_scope;
#[cfg(test)]
mod project_scope_tests;
#[cfg(test)]
mod resume_tests;
pub(super) mod rpc;
mod rpc_control;
mod stop;
#[cfg(test)]
mod stuck_jobs_tests;
mod switch;
mod sync_profile;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod unattended_tests;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use codenomad_missions::{
    Ending, Move, Owed, PauseReason, Running, Store, Turn, continue_text, next_move, stuck_jobs_text,
};
use serde_json::json;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use axum::{Json, http::StatusCode as Status};

use crate::{
    App, Error, Shared,
    auth::Principal,
    error_silent,
    host::log_file,
    mission_files::{FILE, off_reason, present, switched_on},
    older_install,
    opencode_wire::Endpoint,
    shared::panic_guard::Lock,
    tool_link::{self, Links},
};
use observe::Unread;

/// One lock for the engine, the tools of the agents and the application: a decision and its change are one step.
pub type Record = Arc<Lock<Store>>;

const TICK: Duration = Duration::from_secs(3);
/// After a failed read or delivery. The saved turn waits.
const RETRY: Duration = Duration::from_secs(30);

pub async fn run(app: Shared, stop: CancellationToken) -> bool {
    tokio::join!(drive(app.clone(), stop.clone()), calendar::run(app, stop)).0
}

async fn drive(app: Shared, stop: CancellationToken) -> bool {
    let path = app.data.join(FILE);
    let mut engine: Option<Engine> = None;
    let mut open_held: Option<(String, Instant)> = None;
    let mut move_held: Option<(String, Instant)> = None;
    let mut old_held: Option<(String, Instant)> = None;
    // What was last cleared of an older CodeNomad: with or without its Missions, in which OpenCode, and where.
    let mut retired: Option<(bool, Option<Arc<Endpoint>>, Vec<PathBuf>)> = None;
    let mut retire_at = Instant::now();
    let mut look_at = Instant::now();
    // Why the older plugin was last left in place.
    let mut kept: Option<String> = None;
    let waits = |held: &Option<(String, Instant)>| held.as_ref().is_some_and(|(_, until)| Instant::now() < *until);
    loop {
        // The plugin goes on until something connects this server to OpenCode.
        if !present(&app)
            && crate::config::server_missions()
            && !waits(&move_held)
            && let Some(endpoint) = app.native.endpoint()
        {
            let moved = tokio::select! {
                biased;
                _ = stop.cancelled() => return true,
                moved = switch::run(&app, &endpoint) => moved,
            };
            // Before the first pause, the plugin still runs them.
            let held = |message: &String| match switch::halfway(&app) {
                true => {
                    format!("Missions are paused while they move to the CodeNomad server, which tries again: {message}")
                }
                false => {
                    format!("Missions stay with the OpenCode plugin while the CodeNomad server tries again: {message}")
                }
            };
            *app.missions_held.lock().unwrap() = moved.as_ref().err().map(held);
            if let Err(message) = moved {
                if move_held.as_ref().is_none_or(|(last, _)| *last != message) {
                    log_file::warn("missions", &format!("The Missions stay with the plugin for now: {message}"));
                }
                move_held = Some((message, Instant::now() + RETRY));
            }
        }
        // Another server can have moved them, and an older CodeNomad can have installed its plugin again.
        let (holds, endpoint) = (present(&app), app.native.endpoint());
        // An older CodeNomad started again installs its plugin again.
        if let Some((missions, _, folders)) = &retired
            && Instant::now() >= look_at
        {
            look_at = Instant::now() + RETRY;
            if older_install::returned(folders.clone(), *missions).await {
                retired = None;
            }
        }
        let cleared = retired.as_ref().is_some_and(|(missions, last, _)| {
            *missions == holds && last.as_ref().map(Arc::as_ptr) == endpoint.as_ref().map(Arc::as_ptr)
        });
        if crate::config::server_missions() && !cleared && Instant::now() >= retire_at {
            let mut left = older_install::leave_local(&app, holds).await;
            if let Some(endpoint) = &endpoint {
                left = match (left, older_install::leave(&app, endpoint, holds).await) {
                    (Ok(mut folders), Ok(folder)) => {
                        folders.push(folder);
                        folders.sort();
                        folders.dedup();
                        Ok(folders)
                    }
                    (Err(err), _) | (_, Err(err)) => Err(err),
                };
            }
            match left {
                Ok(folders) => {
                    (retired, kept) = (Some((holds, endpoint, folders)), None);
                    look_at = Instant::now() + RETRY;
                }
                Err(err) => {
                    if kept.as_ref() != Some(&err) {
                        log_file::warn(
                            "missions",
                            &format!("The plugin of an older CodeNomad stays in OpenCode: {err}"),
                        );
                    }
                    kept = Some(err);
                    retire_at = Instant::now() + RETRY;
                }
            }
        }
        if engine.is_none() && present(&app) && !waits(&open_held) {
            let path = path.clone();
            match tokio::task::spawn_blocking(move || Store::open(&path)).await {
                Ok(Ok(store)) => {
                    let record = Arc::new(Lock::new(store));
                    let _ = app.missions.set(record.clone());
                    engine = Some(Engine::new(record, stop.clone()));
                    open_held = None;
                }
                Ok(Err(err @ codenomad_missions::Error::Newer(_))) => {
                    log_file::error("missions", &format!("Missions are unavailable: {err}"));
                    return true;
                }
                Ok(Err(err)) => {
                    let message = err.to_string();
                    if open_held.as_ref().is_none_or(|(last, _)| *last != message) {
                        log_file::warn("missions", &format!("Missions record is waiting: {message}"));
                    }
                    open_held = Some((message, Instant::now() + RETRY));
                }
                Err(err) => {
                    log_file::error("missions", &format!("Missions record task failed: {err}"));
                    return false;
                }
            }
        }
        if let Some(engine) = &mut engine {
            if switched_on(&app) {
                if !waits(&old_held)
                    && !app.data.join(old::DONE).exists()
                    && let Some(endpoint) = app.native.endpoint()
                    && let Err(message) = old::late(&app, &endpoint, engine).await
                {
                    if old_held.as_ref().is_none_or(|(last, _)| *last != message) {
                        log_file::warn("missions", &format!("The Missions of CodeNomad 1.x wait: {message}"));
                    }
                    old_held = Some((message, Instant::now() + RETRY));
                }
                engine.tick(&app).await;
            } else {
                engine.links.clear();
                if !app.link_served.load(std::sync::atomic::Ordering::Relaxed) {
                    app.link_callers.lock().unwrap().clear();
                }
            }
            changes::publish(&app, &engine.store).await;
        }
        tokio::select! {
            biased;
            _ = stop.cancelled() => return true,
            _ = tokio::time::sleep(TICK) => {}
        }
    }
}

/// The record of this server's Missions, or why it cannot answer for them.
pub(super) fn record(app: &App) -> Result<&Record, Error> {
    let why = match app.missions.get() {
        Some(record) if switched_on(app) => return Ok(record),
        Some(_) => off_reason(app),
        None => app.missions_held.lock().unwrap().clone().unwrap_or_else(|| "Missions are not open yet".to_owned()),
    };
    // The panel reads again while it gets this: the engine logs why once, not once per read.
    let (status, Json(mut body)) = error_silent(Status::SERVICE_UNAVAILABLE, &why);
    // The application words this one itself, since the user can end it.
    if why.ends_with(older_install::OLDER_RUNS) {
        body["code"] = json!("older-codenomad-running");
    }
    Err((status, Json(body)))
}

async fn with<T: Send + 'static>(
    record: &Record,
    work: impl FnOnce(&mut Store) -> codenomad_missions::Result<T> + Send + 'static,
) -> Result<T, codenomad_missions::Error> {
    let record = record.clone();
    tokio::task::spawn_blocking(move || work(&mut record.lock().unwrap()))
        .await
        .unwrap_or_else(|_| Err(codenomad_missions::Error::Conflict("The Missions record failed".into())))
}

/// Whether a Mission of this server still uses `session`, `None` when it holds none. True when its record
/// cannot say.
pub(crate) async fn drives(app: &App, session: &str) -> Option<bool> {
    let Some(record) = app.missions.get() else { return present(app).then_some(true) };
    let session = session.to_owned();
    Some(!matches!(with(record, move |store| store.drives(&session)).await, Ok(None)))
}

struct Engine {
    store: Record,
    principal: Principal,
    /// Missions whose last attempt failed, with its error and when to try again.
    held: HashMap<String, (String, Instant)>,
    /// Missions whose queued coordinator profile sync failed, with its generation, error, and retry time.
    sync_held: HashMap<String, (i64, String, Instant)>,
    /// Directory of each coordinator conversation.
    homes: HashMap<String, String>,
    /// Instructions last given to each coordinator conversation.
    guides: HashMap<String, String>,
    links: Links,
}

impl Engine {
    fn new(store: Record, stop: CancellationToken) -> Self {
        let links = link::links(store.clone());
        Self {
            store,
            principal: Principal(stop),
            held: HashMap::new(),
            sync_held: HashMap::new(),
            homes: HashMap::new(),
            guides: HashMap::new(),
            links,
        }
    }

    async fn tick(&mut self, app: &Shared) {
        let (running, coordinators, waiting) =
            match self.record(|store| Ok((store.running()?, store.coordinators()?, store.waiting_requests()?))).await {
                Ok(open) => open,
                Err(err) => return log_file::warn("missions", &err),
            };
        self.homes.retain(|session, _| coordinators.contains(session));
        self.settle_homes(app, coordinators).await;
        if let Some(endpoint) = app.native.endpoint() {
            self.halt(app, &endpoint).await;
            self.retire_guides(app, &endpoint).await;
            self.sync_coordinators(app, &endpoint).await;
            self.check_waiting_requests(app, &endpoint, &waiting).await;
        }
        self.held.retain(|id, _| {
            running.iter().any(|run| run.mission == *id) || waiting.iter().any(|(mission, _, _, _)| mission == id)
        });
        for run in running {
            if self.principal.live().is_err() || !switched_on(app) {
                return;
            }
            if self.held.get(&run.mission).is_some_and(|(_, until)| Instant::now() < *until) {
                continue;
            }
            match self.advance(app, &run).await {
                Ok(()) => {
                    self.held.remove(&run.mission);
                }
                Err(err) => {
                    if self.principal.live().is_err() {
                        return;
                    }
                    if self.held.get(&run.mission).is_none_or(|(last, _)| *last != err) {
                        log_file::warn("missions", &format!("Mission {} is waiting: {err}", run.mission));
                    }
                    self.held.insert(run.mission, (err, Instant::now() + RETRY));
                }
            }
        }
    }

    /// Links the tools where each coordinator is now: after a restart or a move, an agent in the middle of a turn needs
    /// them back. So does a paused one, which can still be recording what it did.
    async fn settle_homes(&mut self, app: &Shared, coordinators: HashSet<String>) {
        let Some(endpoint) = app.native.endpoint() else { return };
        for session in coordinators {
            if let Ok(home) = observe::directory(app, &endpoint, &self.principal.0, &session).await {
                self.homes.insert(session, home);
            }
        }
        let places = tool_link::places(app, &endpoint, &self.principal.0).await;
        self.links.keep(app, &places.iter().chain(self.homes.values()).collect(), &self.principal.0);
    }

    async fn advance(&mut self, app: &Shared, run: &Running) -> Result<(), String> {
        let Some(endpoint) = app.native.endpoint() else {
            // The server only connects to OpenCode for an open project.
            return self.open_project(app, &run.mission, None).await;
        };
        let session = match &run.session {
            Some(session) => session.clone(),
            None => self.open_conversation(app, &endpoint, run).await?,
        };
        let stop = match observe::latest_stop(app, &endpoint, &self.principal.0, &session).await {
            Ok(stop) => stop,
            Err(Unread::Stopped) => return Ok(()),
            Err(Unread::Gone) => return self.lose(run).await,
            Err(Unread::Failed(err)) => return Err(err),
        };
        if run.own {
            self.guide(app, &endpoint, run, &session).await?;
        }
        if run.opened.is_none() {
            // The agent first finishes what it does for the Mission before this one.
            if !run.own {
                match observe::rest(app, &endpoint, &self.principal.0, &session, stop.clone(), None).await {
                    Ok(rest) if rest.observed.at_rest() => self.guide(app, &endpoint, run, &session).await?,
                    Ok(_) | Err(Unread::Stopped) => return Ok(()),
                    Err(Unread::Gone) => return self.lose(run).await,
                    Err(Unread::Failed(err)) => return Err(err),
                }
            }
            if !self.tools_ready(app, &endpoint, &session).await? {
                return Ok(());
            }
            if !self.sync_coordinator_for(app, &endpoint, &run.mission, None).await? {
                return Ok(());
            }
            crate::sessions::permission_mode::allow_mission_tools(app, &endpoint, &session, &link::actions())
                .await
                .map_err(|(_, body)| body["error"].as_str().unwrap_or_default().to_owned())?;
            // The launch does not depend on how earlier work in this conversation ended.
            let (pass, stop) = (run.pass.clone(), stop.map_or_else(|| "start".to_owned(), |stop| stop.id));
            let turn = self.record(move |store| store.prepare_opening(&pass, &session, &stop, now())).await?;
            return self.deliver(app, &endpoint, run, turn).await;
        }
        if run.unattended && run.own {
            let pass = run.pass.clone();
            let tasks = self.record(move |store| store.open_task_sessions(&pass)).await?;
            match observe::has_pending_input(app, &endpoint, &self.principal.0, &session, &tasks).await {
                Ok(true) => {
                    let pass = run.pass.clone();
                    self.record(move |store| store.pause_waiting_request(&pass, now()).map(drop)).await?;
                    return Ok(());
                }
                Ok(false) => {}
                Err(Unread::Stopped) => return Ok(()),
                Err(Unread::Gone) => return self.lose(run).await,
                Err(Unread::Failed(err)) => return Err(err),
            }
        }
        let Some(stop) = stop else {
            return Ok(());
        };
        let (pass, id) = (run.pass.clone(), stop.id.clone());
        let turn = self.record(move |store| store.turn(&pass, &id)).await?;
        // Most ticks end here: the agent is still working on the turn it was sent.
        if turn.as_ref().is_some_and(|turn| turn.sent.is_some()) {
            return Ok(());
        }
        let (stop_id, failed) = (stop.id.clone(), run.own && stop.ending == Ending::Failed);
        let rest = match observe::rest(app, &endpoint, &self.principal.0, &session, Some(stop), run.opened).await {
            Ok(rest) => rest,
            Err(Unread::Stopped) => return Ok(()),
            Err(Unread::Gone) => return self.lose(run).await,
            Err(Unread::Failed(err)) => return Err(err),
        };
        if self.principal.live().is_err() {
            return Ok(());
        }
        // The agent may have recorded progress since this check began.
        let running = self.record(|store| store.running()).await?;
        let Some(run) = running.iter().find(|open| open.pass == run.pass) else {
            return Ok(());
        };
        match next_move(turn.as_ref(), run, &rest.observed) {
            Move::Wait => return Ok(()),
            Move::Pause(reason) => {
                if reason == PauseReason::Stalled && !rest.quiet_jobs.is_empty() {
                    log_file::warn(
                        "missions",
                        &format!("Mission {} stalled with quiet background jobs: {}", run.mission, rest.quiet_jobs),
                    );
                }
                return self.pause(run, reason, Some(stop_id)).await;
            }
            Move::Continue => {}
        }
        if !run.own {
            self.guide(app, &endpoint, run, &session).await?;
        }
        if !self.tools_ready(app, &endpoint, &session).await? {
            return Ok(());
        }
        if !self.sync_coordinator_for(app, &endpoint, &run.mission, run.opened).await? {
            return Ok(());
        }
        let text = if rest.observed.jobs > 0 && turn.is_none() {
            log_file::warn(
                "missions",
                &format!("Mission {} waking coordinator after quiet background jobs: {}", run.mission, rest.quiet_jobs),
            );
            stuck_jobs_text(run.stalled, &rest.quiet_jobs)
        } else {
            continue_text(run.stalled).to_owned()
        };
        let pass = run.pass.clone();
        let failures = if failed { run.failures + 1 } else { 0 };
        let turn = self
            .record(move |store| {
                store.prepare_turn(&pass, &Owed { session: &session, stop: &stop_id, text: &text, failures }, now())
            })
            .await?;
        self.deliver(app, &endpoint, run, turn).await
    }

    /// Whether the agent would find its tools where its conversation is now.
    async fn tools_ready(&mut self, app: &Shared, endpoint: &Endpoint, session: &str) -> Result<bool, String> {
        let home = match observe::directory(app, endpoint, &self.principal.0, session).await {
            Ok(home) => home,
            Err(Unread::Failed(err)) => return Err(err),
            Err(_) => return Ok(false),
        };
        let ready = self.links.ready(&home);
        self.homes.insert(session.to_owned(), home);
        Ok(ready)
    }

    async fn deliver(&self, app: &Shared, endpoint: &Arc<Endpoint>, run: &Running, turn: Turn) -> Result<(), String> {
        if let Some(home) = self.homes.get(&turn.session) {
            self.open_project(app, &run.mission, Some(home)).await?;
        }
        let payload = json!({
            "id": turn.message,
            "text": turn.text,
            "delivery": "queue",
            "metadata": { "missionID": run.mission, "runID": run.pass },
        });
        let send = crate::direct::delivery::send_guarded(
            app,
            endpoint,
            &self.principal,
            &turn.session,
            axum::http::Method::POST,
            "synthetic",
            &payload,
            || Ok(()),
        );
        tokio::select! {
            biased;
            // The saved turn is sent again after the restart, under the same ID.
            _ = self.principal.0.cancelled() => return Ok(()),
            sent = send => sent?,
        }
        self.record(move |store| store.confirm_turn(&turn.message, now())).await
    }

    async fn lose(&self, run: &Running) -> Result<(), String> {
        let pass = run.pass.clone();
        self.record(move |store| store.lose_session(&pass, now())).await
    }

    async fn pause(&self, run: &Running, reason: PauseReason, stop: Option<String>) -> Result<(), String> {
        let pass = run.pass.clone();
        self.record(move |store| store.pause(&pass, reason, stop.as_deref(), now()).map(drop)).await
    }

    async fn check_waiting_requests(
        &mut self,
        app: &Shared,
        endpoint: &Endpoint,
        waiting: &[(String, String, String, Vec<String>)],
    ) {
        for (mission, pass, session, tasks) in waiting {
            if self.principal.live().is_err() || !switched_on(app) {
                return;
            }
            if self.held.get(mission).is_some_and(|(_, until)| Instant::now() < *until) {
                continue;
            }
            match observe::has_pending_input(app, endpoint, &self.principal.0, session, tasks).await {
                Ok(true) => {
                    self.held.remove(mission);
                }
                Ok(false) => {
                    self.held.remove(mission);
                    let pass_id = pass.clone();
                    if let Err(err) =
                        self.record(move |store| store.resume_waiting_request(&pass_id, now()).map(drop)).await
                    {
                        log_file::warn("missions", &format!("Mission {mission} waiting resume failed: {err}"));
                    }
                }
                Err(Unread::Stopped) => return,
                Err(Unread::Gone) => {
                    self.held.remove(mission);
                    let pass_id = pass.clone();
                    if let Err(err) = self.record(move |store| store.lose_session(&pass_id, now())).await {
                        log_file::warn("missions", &format!("Mission {mission} lost session record failed: {err}"));
                    }
                }
                Err(Unread::Failed(err)) => {
                    if self.principal.live().is_err() {
                        return;
                    }
                    if self.held.get(mission).is_none_or(|(last, _)| *last != err) {
                        log_file::warn("missions", &format!("Mission {mission} input check is waiting: {err}"));
                    }
                    self.held.insert(mission.clone(), (err, Instant::now() + RETRY));
                }
            }
        }
    }

    /// The record is written to disk before each send, so it stays off the async threads.
    async fn record<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Store) -> codenomad_missions::Result<T> + Send + 'static,
    ) -> Result<T, String> {
        with(&self.store, work).await.map_err(|err| err.to_string())
    }
}

fn now() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}
