//! Keeps the Missions recorded in `missions.sqlite` moving: reads where each coordinator stopped, then sends the turn
//! it is owed. Decisions and durable state live in `codenomad-missions`; contract in `dev-docs/MISSIONS_ENGINE.md`.
mod link;
mod observe;
mod open;
#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use codenomad_missions::{Move, Owed, PauseReason, Running, Store, Turn, continue_text, next_move};
use serde_json::json;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::{Shared, auth::Principal, host::log_file, opencode_wire::Endpoint, shared::panic_guard::Lock};
use link::Links;
use observe::Unread;

const FILE: &str = "missions.sqlite";
const TICK: Duration = Duration::from_secs(3);
/// After a failed read or delivery. The saved turn waits.
const RETRY: Duration = Duration::from_secs(30);

pub async fn run(app: Shared, stop: CancellationToken) -> bool {
    let path = app.data.join(FILE);
    let mut engine: Option<Engine> = None;
    let mut open_held: Option<(String, Instant)> = None;
    loop {
        tokio::select! {
            biased;
            _ = stop.cancelled() => return true,
            _ = tokio::time::sleep(TICK) => {}
        }
        if engine.is_none()
            && open_held.as_ref().is_none_or(|(_, until)| Instant::now() >= *until)
            && tokio::fs::try_exists(&path).await.unwrap_or(false)
        {
            let path = path.clone();
            match tokio::task::spawn_blocking(move || Store::open(&path)).await {
                Ok(Ok(store)) => {
                    engine = Some(Engine::new(store, stop.clone()));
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
            engine.tick(&app).await;
        }
    }
}

struct Engine {
    store: Arc<Lock<Store>>,
    principal: Principal,
    /// Missions whose last attempt failed, with its error and when to try again.
    held: HashMap<String, (String, Instant)>,
    /// Directory of each coordinator conversation.
    homes: HashMap<String, String>,
    links: Links,
}

impl Engine {
    fn new(store: Store, stop: CancellationToken) -> Self {
        let store = Arc::new(Lock::new(store));
        let links = Links::new(store.clone());
        Self { store, principal: Principal(stop), held: HashMap::new(), homes: HashMap::new(), links }
    }

    async fn tick(&mut self, app: &Shared) {
        let (running, coordinators) = match self.record(|store| Ok((store.running()?, store.coordinators()?))).await {
            Ok(open) => open,
            Err(err) => return log_file::warn("missions", &err),
        };
        self.homes.retain(|session, _| coordinators.contains(session));
        self.settle_homes(app, coordinators).await;
        self.held.retain(|id, _| running.iter().any(|run| run.mission == *id));
        for run in running {
            if self.principal.live().is_err() {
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
        self.links.keep(app, &self.homes.values().collect(), &self.principal.0);
    }

    async fn advance(&mut self, app: &Shared, run: &Running) -> Result<(), String> {
        let Some(endpoint) = app.native.endpoint() else {
            return Ok(());
        };
        let session = match &run.session {
            Some(session) => session.clone(),
            None => self.open_conversation(app, &endpoint, run).await?,
        };
        let stop = match observe::latest_stop(app, &endpoint, &self.principal.0, &session).await {
            Ok(stop) => stop,
            Err(Unread::Stopped) => return Ok(()),
            Err(Unread::Gone) => return self.pause(run, PauseReason::Gone, None).await,
            Err(Unread::Failed(err)) => return Err(err),
        };
        if !run.opened {
            if !self.tools_ready(app, &endpoint, &session).await? {
                return Ok(());
            }
            // The launch does not depend on how earlier work in this conversation ended.
            let (pass, stop) = (run.pass.clone(), stop.map_or_else(|| "start".to_owned(), |stop| stop.id));
            let turn = self.record(move |store| store.prepare_opening(&pass, &session, &stop, now())).await?;
            return self.deliver(app, &endpoint, run, turn).await;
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
        let stop_id = stop.id.clone();
        let seen = match observe::rest(app, &endpoint, &self.principal.0, &session, stop).await {
            Ok(seen) => seen,
            Err(Unread::Stopped) => return Ok(()),
            Err(Unread::Gone) => return self.pause(run, PauseReason::Gone, None).await,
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
        match next_move(turn.as_ref(), run.stalled, &seen) {
            Move::Wait => return Ok(()),
            Move::Pause(reason) => return self.pause(run, reason, Some(stop_id)).await,
            Move::Continue => {}
        }
        if !self.tools_ready(app, &endpoint, &session).await? {
            return Ok(());
        }
        let (pass, text) = (run.pass.clone(), continue_text(run.stalled));
        let turn = self
            .record(move |store| {
                store.prepare_turn(&pass, &Owed { session: &session, stop: &stop_id, text }, now())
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

    async fn pause(&self, run: &Running, reason: PauseReason, stop: Option<String>) -> Result<(), String> {
        let pass = run.pass.clone();
        self.record(move |store| store.pause(&pass, reason, stop.as_deref(), now()).map(drop)).await
    }

    /// The record is written to disk before each send, so it stays off the async threads.
    async fn record<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Store) -> codenomad_missions::Result<T> + Send + 'static,
    ) -> Result<T, String> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || work(&mut store.lock().unwrap()))
            .await
            .map_err(|_| "the Missions record failed".to_owned())?
            .map_err(|err| err.to_string())
    }
}

fn now() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}
