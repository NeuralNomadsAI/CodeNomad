//! SQLite record of Missions. Every method is one transaction: after a crash, a change is either whole or absent.
mod calendar;
mod children;
mod manage;
mod plan;
mod profiles;
mod rows;
mod takeover;
mod workflow;

use crate::model::*;
use crate::playbook::opening;
use crate::turn::message_id;
pub use calendar::{Look, Scheduled, TickOutcome};
pub use manage::Removed;
use plan::{check_links, clear_finished, read_plan, revise};
use rows::*;
use rusqlite::{
    Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params, types::Type,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    time::Duration,
};
use workflow::{new_id, set_status};

const VERSION: i64 = 1;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0} not found")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Invalid(String),
    /// The caller decided from an older state of the Mission.
    #[error("The Mission changed")]
    Stale,
    #[error("Missions were saved by a newer CodeNomad (format {0})")]
    Newer(i64),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct Store {
    db: Connection,
    /// Root and revision of each Mission at the last `changes`.
    told: HashMap<String, (String, i64)>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::prepare(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?)
    }

    fn prepare(db: Connection) -> Result<Self> {
        db.busy_timeout(Duration::from_secs(5))?;
        // Checked first: opening a newer record must not touch its file.
        version(&db)?;
        // FULL: a turn must not be sent before its record can survive a power cut.
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;",
        )?;
        let mut store = Self {
            db,
            told: HashMap::new(),
        };
        let tx = store.write()?;
        // Read again under the lock: another server may have just created or upgraded the record.
        if version(&tx)? == 0 {
            tx.execute_batch(include_str!("schema.sql"))?;
        }
        profiles::ensure_tables(&tx)?;
        workflow::ensure_tables(&tx)?;
        tx.commit()?;
        store.told = store.revisions()?;
        Ok(store)
    }

    fn write(&mut self) -> Result<Transaction<'_>> {
        Ok(self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?)
    }

    pub fn create(&mut self, new: &NewMission, now: i64) -> Result<Mission> {
        let tx = self.write()?;
        let id = insert(&tx, new, now)?;
        children::link(&tx, &read_mission(&tx, &id)?, now)?;
        calendar::save(&tx, &id, &new.calendar, now)?;
        if calendar::alive(&tx, &id)? {
            set_status(&tx, &id, Status::Idle, now)?;
        }
        let mission = read_mission(&tx, &id)?;
        tx.commit()?;
        Ok(mission)
    }

    pub fn mission(&self, id: &str) -> Result<Mission> {
        read_mission(&self.db, id)
    }

    /// Retires steps, then adds or changes others, together or not at all. Each one opens a plan revision.
    /// A retired key never comes back; attempts and earlier revisions keep the step.
    pub fn change_plan(
        &mut self,
        mission: &str,
        set: &[Step],
        retire: &[String],
        now: i64,
    ) -> Result<i64> {
        let set = set.iter().map(|step| (step.clone(), None, None)).collect();
        self.change_parts_with_defaults(
            mission,
            set,
            retire,
            None,
            &crate::choices::ProfileDefaults::default(),
            now,
        )
    }

    /// `change_plan`, where a step done by a sub-Mission can come with what to change in it and a partial profiles
    /// patch. A step without the ID of its sub-Mission creates it.
    pub(crate) fn change_parts_with_defaults(
        &mut self,
        mission: &str,
        set: Vec<(Step, Option<Edit>, Option<Value>)>,
        retire: &[String],
        reason: Option<&str>,
        defaults: &crate::choices::ProfileDefaults,
        now: i64,
    ) -> Result<i64> {
        let tx = self.write()?;
        let owner = read_mission(&tx, mission)?;
        let mut plan = owner.plan;
        for key in retire {
            plan += 1;
            revise(&tx, mission, key, None, plan, now)?;
        }
        for (mut step, part, raw_profiles) in set {
            plan += 1;
            if let (StepKind::Mission { id }, Some(part)) = (&mut step.kind, &part) {
                match id.is_empty() {
                    true => {
                        *id =
                            children::add(&tx, &owner, part, raw_profiles.as_ref(), defaults, now)?
                    }
                    false => children::change(&tx, id, part, raw_profiles.as_ref(), now)?,
                }
            }
            revise(
                &tx,
                mission,
                &step.key,
                Some(serde_json::to_string(&step)?),
                plan,
                now,
            )?;
        }
        check_links(&read_plan(&tx, mission, plan)?)?;
        if plan > owner.plan
            && let Some(reason) = reason.map(str::trim).filter(|text| !text.is_empty())
        {
            workflow::save_plan_note(&tx, mission, plan, reason, now)?;
        }
        set_plan(&tx, mission, plan, now)?;
        tx.commit()?;
        Ok(plan)
    }

    /// The plan as it stood at `revision`, in the order its steps were added.
    pub fn plan(&self, mission: &str, revision: i64) -> Result<Vec<Step>> {
        read_plan(&self.db, mission, revision)
    }

    /// The Mission the conversation `session` works for: the one that gave it its last turn, even when another waits for
    /// the agent to stop.
    pub fn coordinated(&self, session: &str) -> Result<(Mission, Pass)> {
        let last = "SELECT mission FROM pass WHERE id =
            (SELECT pass FROM turn WHERE session = ?1 ORDER BY prepared DESC, rowid DESC LIMIT 1)";
        let open = "SELECT mission.id FROM mission JOIN pass ON pass.mission = mission.id AND pass.ended IS NULL
            WHERE session = ?1 ORDER BY status = 'running' DESC, started LIMIT 1";
        let find = |sql: &str| self.db.query_row(sql, [session], |r| r.get(0)).optional();
        let mission: Option<String> = match find(last)? {
            None => find(open)?,
            found => found,
        };
        let pass = match &mission {
            Some(mission) => self.current_pass(mission)?,
            None => None,
        };
        let pass = pass.ok_or_else(|| {
            Error::NotFound("An open Mission coordinated by this conversation".into())
        })?;
        Ok((read_mission(&self.db, &pass.mission)?, pass))
    }

    /// Missions the server has to keep moving, oldest first. Those that share a conversation take turns: the one that gave
    /// it its last turn keeps it until it ends, pauses, or only waits for its sub-Missions.
    pub fn running(&self) -> Result<Vec<Running>> {
        let recent = "FROM turn WHERE turn.pass = pass.id AND prepared > max(
            coalesce(resumed, pass.started),
            (SELECT coalesce(max(max(started, coalesce(ended, 0))), 0) FROM attempt
             WHERE attempt.pass IN (SELECT id FROM pass AS own WHERE own.mission = mission.id)))";
        let mut statement = self.db.prepare(&format!(
            "SELECT mission.id, pass.id, mission.session,
               (SELECT count(*) {recent} AND sent IS NOT NULL AND failures = 0),
               coalesce((SELECT failures {recent} ORDER BY prepared DESC, rowid DESC LIMIT 1), 0),
               (SELECT min(prepared) FROM turn WHERE turn.pass = pass.id AND sent IS NOT NULL),
               {AT_WORK}, coalesce((SELECT unattended FROM mission_mode WHERE mission = mission.id), 0)
             FROM mission JOIN pass ON pass.mission = mission.id AND pass.ended IS NULL
             WHERE mission.status = ?1 ORDER BY coalesce(resumed, pass.started), pass.started, pass.id",
        ))?;
        let running = statement.query_map([tag(&Status::Running)?], |r| {
            Ok(Running {
                mission: r.get(0)?,
                pass: r.get(1)?,
                session: r.get(2)?,
                stalled: r.get(3)?,
                failures: r.get(4)?,
                opened: r.get(5)?,
                own: r.get(6)?,
                waits: false,
                unattended: r.get::<_, i64>(7)? != 0,
                blocked_only: false,
            })
        })?;
        let mut running = running.collect::<rusqlite::Result<Vec<Running>>>()?;
        for run in &mut running {
            run.waits = self.waits(&run.mission, &run.pass, run.stalled)?;
            run.blocked_only =
                run.unattended && workflow::is_blocked_only(self, &run.mission, &run.pass)?;
        }
        let mut first: Vec<&Running> = running.iter().collect();
        first.sort_by_key(|run| (run.waits, !run.own));
        let mut taken = HashSet::new();
        first.retain(|run| {
            run.session
                .as_ref()
                .is_none_or(|session| taken.insert(session))
        });
        let first: HashSet<String> = first.into_iter().map(|run| run.pass.clone()).collect();
        running.retain(|run| first.contains(&run.pass));
        Ok(running)
    }

    /// Whether interrupting the conversation of this pass stops its own work, not that of another Mission there.
    pub fn at_work(&self, pass: &str) -> Result<bool> {
        let find = format!("SELECT {AT_WORK} FROM pass WHERE id = ?1");
        Ok(self
            .db
            .query_row(&find, [pass], |r| r.get(0))
            .optional()?
            .unwrap_or(false))
    }

    /// Conversations that coordinate an open pass, paused or not.
    pub fn coordinators(&self) -> Result<HashSet<String>> {
        let mut statement = self.db.prepare(
            "SELECT mission.session FROM mission JOIN pass ON pass.mission = mission.id AND pass.ended IS NULL
             WHERE mission.session IS NOT NULL",
        )?;
        let sessions = statement.query_map([], |r| r.get(0))?;
        Ok(sessions.collect::<rusqlite::Result<_>>()?)
    }

    /// The open pass of a Mission.
    pub fn current_pass(&self, mission: &str) -> Result<Option<Pass>> {
        let open = "SELECT id FROM pass WHERE mission = ?1 AND ended IS NULL";
        let id: Option<String> = self
            .db
            .query_row(open, [mission], |r| r.get(0))
            .optional()?;
        id.map(|id| read_pass(&self.db, &id)).transpose()
    }

    /// Starts a pass. `None` when this exact cause already launched one.
    pub fn open_pass(
        &mut self,
        mission: &str,
        trigger: &Trigger,
        now: i64,
    ) -> Result<Option<Pass>> {
        self.open_pass_with_note(mission, trigger, None, now)
    }

    /// Ends the open pass and leaves the Mission in `status`, or idle until the next launch of its calendar. Open work
    /// is cancelled, its sub-Missions stop, unsent turns are dropped.
    pub fn close_pass(
        &mut self,
        pass: &str,
        outcome: PassOutcome,
        summary: &str,
        status: Status,
        now: i64,
    ) -> Result<Pass> {
        if matches!(status, Status::Draft | Status::Running | Status::Paused) {
            return Err(Error::Conflict(format!(
                "A Mission without an open pass cannot be {status:?}"
            )));
        }
        let tx = self.write()?;
        let closed = close(&tx, pass, outcome, summary, status, now)?;
        tx.commit()?;
        Ok(closed)
    }

    /// Pauses an open pass. `stop` is the stop that calls for it: once the user resumed from it, a server that saw it
    /// earlier must not pause again.
    pub fn pause(
        &mut self,
        pass: &str,
        reason: PauseReason,
        stop: Option<&str>,
        now: i64,
    ) -> Result<Mission> {
        self.pause_inner(pass, reason, stop, false, now)
    }

    /// Pauses an open pass and, when `halt` is set for an immediate pause at work, marks its conversation to be
    /// interrupted.
    pub fn pause_and_halt(
        &mut self,
        pass: &str,
        reason: PauseReason,
        halt: bool,
        now: i64,
    ) -> Result<Mission> {
        self.pause_inner(pass, reason, None, halt, now)
    }

    fn pause_inner(
        &mut self,
        pass: &str,
        reason: PauseReason,
        stop: Option<&str>,
        halt: bool,
        now: i64,
    ) -> Result<Mission> {
        let tx = self.write()?;
        let open = read_open_pass(&tx, pass)?;
        let current = read_mission(&tx, &open.mission)?;
        let resumed = match stop {
            Some(stop) => find_turn(&tx, pass, stop)?.is_some(),
            None => false,
        };
        // The user no longer waits for the turn under way or overrides an unattended input wait.
        let now_only = (reason == PauseReason::User && open.paused == Some(PauseReason::Graceful))
            || (matches!(reason, PauseReason::User | PauseReason::Graceful)
                && open.paused == Some(PauseReason::WaitingInput));
        let mission = if current.status == Status::Running && !resumed || now_only {
            set_status(&tx, &open.mission, Status::Paused, now)?;
            workflow::clear_waiting_request(&tx, pass)?;
            tx.execute(
                &format!(
                    "UPDATE pass SET paused = ?2, paused_at = ?3, halt = ?4 AND {AT_WORK} WHERE id = ?1"
                ),
                params![pass, tag(&reason)?, now, halt && reason == PauseReason::User],
            )?;
            if matches!(reason, PauseReason::User | PauseReason::Graceful) {
                children::pause(&tx, pass, reason == PauseReason::Graceful, now)?;
            }
            read_mission(&tx, &open.mission)?
        } else {
            current
        };
        tx.commit()?;
        Ok(mission)
    }

    /// Resumes an open pass. `owed` answers the stop that paused it, in the same change:
    /// without it, that stop would pause the Mission again.
    pub fn resume(&mut self, pass: &str, owed: Option<&Owed>, now: i64) -> Result<Mission> {
        let tx = self.write()?;
        let open = read_open_pass(&tx, pass)?;
        set_status(&tx, &open.mission, Status::Running, now)?;
        workflow::clear_waiting_request(&tx, pass)?;
        tx.execute(
            "UPDATE pass SET paused = NULL, resumed = ?2, halt = 0 WHERE id = ?1",
            params![pass, now],
        )?;
        // A coordinator that never received its opening still gets that first. When another Mission used the conversation
        // since, that stop is not its own.
        let opened = format!(
            "SELECT EXISTS (SELECT 1 FROM turn WHERE pass = ?1 AND sent IS NOT NULL) AND {AT_WORK} FROM pass WHERE id = ?1"
        );
        if let Some(owed) = owed
            && tx.query_row(&opened, [pass], |r| r.get(0))?
        {
            save_turn(&tx, pass, owed, true, now)?;
        }
        let mission = read_mission(&tx, &open.mission)?;
        tx.commit()?;
        Ok(mission)
    }

    /// Gives the Mission the conversation created for this pass, unless it already has one.
    pub fn give_session(&mut self, pass: &str, session: &str) -> Result<()> {
        self.db.execute(
            "UPDATE mission SET session = ?2 WHERE session IS NULL AND id = (SELECT mission FROM pass WHERE id = ?1)",
            [pass, session],
        )?;
        Ok(())
    }

    /// Saves the first turn of a pass, or returns the one already saved: its answer may have been lost, and the
    /// conversation may have moved on since.
    pub fn prepare_opening(
        &mut self,
        pass: &str,
        session: &str,
        stop: &str,
        now: i64,
    ) -> Result<Turn> {
        let tx = self.write()?;
        let open = running_pass(&tx, pass)?;
        let saved = tx
            .query_row(&format!("{TURN} WHERE pass = ?1"), [pass], turn)
            .optional()?;
        let saved = match saved {
            Some(saved) => saved,
            None => {
                let mission = read_mission(&tx, &open.mission)?;
                let text = opening(&mission, &open);
                let owed = Owed {
                    session,
                    stop,
                    text: &text,
                    failures: 0,
                };
                save_turn(&tx, pass, &owed, false, now)?
            }
        };
        tx.commit()?;
        Ok(saved)
    }

    /// Starts an attempt at a step of the current plan, unless the Mission still has one open for this step or its
    /// effect may already have happened, in any pass.
    pub fn start_attempt(
        &mut self,
        pass: &str,
        step: &str,
        session: Option<&str>,
        effect: Option<&str>,
        now: i64,
    ) -> Result<Attempt> {
        let tx = self.write()?;
        let attempt = begin(&tx, pass, step, session, effect, now)?;
        tx.commit()?;
        Ok(attempt)
    }

    /// Names the conversation of an attempt, known only once it runs.
    pub fn link_session(&mut self, attempt: i64, session: &str) -> Result<Attempt> {
        self.db.execute(
            "UPDATE attempt SET session = ?2 WHERE id = ?1 AND ended IS NULL",
            params![attempt, session],
        )?;
        read_attempt(&self.db, attempt)
    }

    /// Records how an open attempt ended, or that its effect must be checked. A final attempt never changes.
    pub fn settle(&mut self, attempt: i64, settlement: &Settlement, now: i64) -> Result<Attempt> {
        if settlement.state == AttemptState::Running {
            return Err(Error::Conflict(
                "An attempt cannot return to running".into(),
            ));
        }
        let tx = self.write()?;
        if read_attempt(&tx, attempt)?.state.is_final() {
            return Err(Error::Conflict(format!(
                "Attempt {attempt} is already settled"
            )));
        }
        let child = children::doing(&tx, attempt)?;
        let given_up = matches!(
            settlement.state,
            AttemptState::Failed | AttemptState::Cancelled
        );
        if child.is_some() && !given_up {
            return Err(Error::Conflict(
                "A sub-Mission records its own result. To give it up, report the step cancelled"
                    .into(),
            ));
        }
        tx.execute(
            "UPDATE attempt SET state = ?2, verdict = ?3, summary = ?4, evidence = ?5, ended = ?6, artifact = ?7 WHERE id = ?1",
            params![
                attempt, tag(&settlement.state)?, settlement.verdict, settlement.summary,
                settlement.evidence.to_string(), settlement.state.is_final().then_some(now),
                settlement.artifact.as_ref().map(Value::to_string)
            ],
        )?;
        if let Some(child) = child {
            children::stop(&tx, &child, now)?;
        }
        let settled = read_attempt(&tx, attempt)?;
        tx.commit()?;
        Ok(settled)
    }

    /// What earlier launches did, the last ones, in order.
    pub fn past_attempts(
        &self,
        mission: &str,
        live: &[Attempt],
        count: usize,
    ) -> Result<Vec<Attempt>> {
        let mut statement = self.db.prepare(&format!(
            "{ATTEMPT} WHERE pass IN (SELECT id FROM pass WHERE mission = ?1) AND ended IS NOT NULL
             ORDER BY id DESC LIMIT ?2"
        ))?;
        let last = statement.query_map(params![mission, (count + live.len()) as i64], attempt)?;
        let mut past = last.collect::<rusqlite::Result<Vec<_>>>()?;
        past.retain(|attempt| live.iter().all(|live| live.id != attempt.id));
        past.truncate(count);
        past.reverse();
        Ok(past)
    }

    /// Everything a pass attempted, in order, whatever the plan became since.
    pub fn attempts(&self, pass: &str) -> Result<Vec<Attempt>> {
        let mut statement = self
            .db
            .prepare(&format!("{ATTEMPT} WHERE pass = ?1 ORDER BY id"))?;
        let attempts = statement.query_map([pass], attempt)?;
        Ok(attempts.collect::<rusqlite::Result<_>>()?)
    }

    pub fn live_attempts(&self, mission: &str, pass: &Pass) -> Result<Vec<Attempt>> {
        live_attempts(&self.db, mission, pass)
    }

    /// Saves a turn before it is sent. Preparing the same stop again returns the saved turn.
    pub fn prepare_turn(&mut self, pass: &str, owed: &Owed, now: i64) -> Result<Turn> {
        let tx = self.write()?;
        running_pass(&tx, pass)?;
        let saved = save_turn(&tx, pass, owed, true, now)?;
        tx.commit()?;
        Ok(saved)
    }

    /// The turn already prepared for `stop`, sent or not.
    pub fn turn(&self, pass: &str, stop: &str) -> Result<Option<Turn>> {
        find_turn(&self.db, pass, stop)
    }
    pub fn confirm_turn(&mut self, message: &str, now: i64) -> Result<()> {
        self.db.execute(
            "UPDATE turn SET sent = ?2 WHERE message = ?1 AND sent IS NULL",
            params![message, now],
        )?;
        Ok(())
    }
}

const ATTEMPT: &str = "SELECT id, pass, step, number, plan, session, effect, state, verdict, summary, evidence, started, ended, artifact FROM attempt";
const TURN: &str = "SELECT message, pass, session, text, sent FROM turn";
/// Whether the last turn of its conversation is one of this `pass`.
const AT_WORK: &str = "coalesce((SELECT turn.pass FROM turn
    WHERE turn.session = (SELECT session FROM mission WHERE mission.id = pass.mission)
    ORDER BY prepared DESC, turn.rowid DESC LIMIT 1) = pass.id, 1)";

/// The attempts that tell where the plan stands, in order: those since the last fresh pass, and work left open before it.
fn live_attempts(db: &Connection, mission: &str, pass: &Pass) -> Result<Vec<Attempt>> {
    let since = "SELECT coalesce(max(number), 0), coalesce(max(started), 0) FROM pass
        WHERE mission = ?1 AND fresh AND number <= ?2";
    let (number, started): (i64, i64) =
        db.query_row(since, params![mission, pass.number], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let mut statement = db.prepare(&format!(
        "{ATTEMPT} WHERE pass IN (SELECT id FROM pass WHERE mission = ?1 AND number >= ?2)
           OR (pass IN (SELECT id FROM pass WHERE mission = ?1) AND (ended IS NULL OR ended > ?3)) ORDER BY id"
    ))?;
    let attempts = statement.query_map(params![mission, number, started], attempt)?;
    Ok(attempts.collect::<rusqlite::Result<_>>()?)
}

fn set_plan(db: &Connection, mission: &str, plan: i64, now: i64) -> Result<()> {
    db.execute(
        "UPDATE mission SET plan = ?2, updated = ?3 WHERE id = ?1",
        params![mission, plan, now],
    )?;
    Ok(())
}

fn insert(db: &Connection, new: &NewMission, now: i64) -> Result<String> {
    let id = new_id(db, "msn")?;
    db.execute(
        "INSERT INTO mission (id, project, parent, title, objective, notes, playbook, profiles, directory, session, status, created, updated)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)",
        params![
            id, new.project, new.parent, new.title, new.objective, new.notes, new.playbook,
            serde_json::to_string(&new.profiles)?, new.directory, new.session,
            tag(&Status::Draft)?, now
        ],
    )?;
    if let Some(choices) = &new.profile_choices {
        profiles::save_choices(db, &id, Some(choices))?;
    }
    workflow::insert_unattended(db, &id, new.unattended)?;
    Ok(id)
}

fn close(
    db: &Connection,
    pass: &str,
    outcome: PassOutcome,
    summary: &str,
    status: Status,
    now: i64,
) -> Result<Pass> {
    let open = read_open_pass(db, pass)?;
    db.execute(
        "UPDATE pass SET ended = ?2, outcome = ?3, summary = ?4, halt = 0 WHERE id = ?1",
        params![pass, now, tag(&outcome)?, summary],
    )?;
    // Ending the pass does not tell whether an external effect happened: it stays open, to be checked.
    db.execute(
        "UPDATE attempt SET state = iif(effect IS NULL, 'cancelled', 'unconfirmed'), ended = iif(effect IS NULL, ?2, NULL)
         WHERE pass = ?1 AND state = 'running'",
        params![pass, now],
    )?;
    db.execute("DELETE FROM turn WHERE pass = ?1 AND sent IS NULL", [pass])?;
    workflow::clear_waiting_request(db, pass)?;
    workflow::clear_step_edits(db, &open.mission)?;
    let ended = matches!(status, Status::Completed | Status::Failed);
    let status = match ended && calendar::alive(db, &open.mission)? {
        true => Status::Idle,
        false => status,
    };
    set_status(db, &open.mission, status, now)?;
    let closed = read_pass(db, pass)?;
    children::ended(db, &closed, now)?;
    Ok(closed)
}

/// Opens an attempt, unless the Mission still has one open for this step, or its effect happened since this pass started
/// or may have happened before.
fn begin(
    db: &Connection,
    pass: &str,
    step: &str,
    session: Option<&str>,
    effect: Option<&str>,
    now: i64,
) -> Result<Attempt> {
    let open = running_pass(db, pass)?;
    let planned: Option<Option<String>> = db
        .query_row(
            "SELECT spec FROM step WHERE mission = ?1 AND key = ?2 ORDER BY plan DESC LIMIT 1",
            [open.mission.as_str(), step],
            |r| r.get(0),
        )
        .optional()?;
    let spec = planned
        .flatten()
        .ok_or_else(|| Error::NotFound(format!("Step {step}")))?;
    let blocked = "SELECT EXISTS (
        SELECT 1 FROM attempt JOIN pass ON pass.id = attempt.pass WHERE pass.mission = ?1 AND (
          (attempt.ended IS NULL AND (attempt.step = ?2 OR attempt.effect = ?3))
          OR (attempt.effect = ?3 AND attempt.state = 'succeeded' AND (attempt.pass = ?4 OR attempt.ended > ?5))))";
    let found = params![open.mission, step, effect, pass, open.started];
    if db.query_row(blocked, found, |r| r.get(0))? {
        return Err(Error::Conflict(format!(
            "Step {step} is still open, or its effect may already have happened"
        )));
    }
    db.execute(
        "INSERT INTO attempt (pass, step, number, plan, session, effect, state, started)
         SELECT ?1, ?2, coalesce(max(number), 0) + 1, (SELECT plan FROM mission WHERE id = ?3), ?4, ?5, ?6, ?7
         FROM attempt WHERE pass = ?1 AND step = ?2",
        params![pass, step, open.mission, session, effect, tag(&AttemptState::Running)?, now],
    )?;
    let attempt = read_attempt(db, db.last_insert_rowid())?;
    if let Ok(step) = serde_json::from_str::<Step>(&spec)
        && let StepKind::Task { role, .. } = &step.kind
    {
        let mission = read_mission(db, &open.mission)?;
        let exec = crate::choices::role_execution(&mission, role);
        profiles::save_attempt_profile(db, attempt.id, &exec)?;
        if let Some(prompt) = crate::playbook::assignment(&mission, &step) {
            workflow::save_attempt_assignment(db, attempt.id, &prompt)?;
        }
    }
    Ok(attempt)
}

fn launch(
    db: &Connection,
    mission: &str,
    trigger: &Trigger,
    note: Option<String>,
    fresh: bool,
    now: i64,
) -> Result<Option<Pass>> {
    let known = "SELECT EXISTS (SELECT 1 FROM pass WHERE mission = ?1 AND trigger_kind = ?2 AND cause = ?3)";
    if db.query_row(known, params![mission, trigger.kind, trigger.cause], |r| {
        r.get(0)
    })? {
        return Ok(None);
    }
    if db.query_row(
        "SELECT EXISTS (SELECT 1 FROM pass WHERE mission = ?1 AND ended IS NULL)",
        [mission],
        |r| r.get(0),
    )? {
        return Err(Error::Conflict(format!(
            "Mission {mission} is already running"
        )));
    }
    let id = new_id(db, "run")?;
    db.execute(
        "INSERT INTO pass (id, mission, number, trigger_kind, cause, started, note, fresh)
         SELECT ?1, ?2, coalesce(max(number), 0) + 1, ?3, ?4, ?5, ?6, ?7 FROM pass WHERE mission = ?2",
        params![id, mission, trigger.kind, trigger.cause, now, note, fresh],
    )?;
    db.execute("UPDATE pass SET halt = 0 WHERE mission = ?1", [mission])?;
    // Its calendar was inactive: what it missed since is not due.
    if read_mission(db, mission)?.status != Status::Idle {
        calendar::rearm(db, mission, now)?;
    }
    set_status(db, mission, Status::Running, now)?;
    let pass = read_pass(db, &id)?;
    let last =
        "SELECT id FROM pass WHERE mission = ?1 AND number < ?2 ORDER BY number DESC LIMIT 1";
    let last: Option<String> = db
        .query_row(last, params![mission, pass.number], |r| r.get(0))
        .optional()?;
    if let Some(last) = last.filter(|_| fresh) {
        clear_finished(db, mission, &read_pass(db, &last)?, now)?;
    }
    Ok(Some(pass))
}

fn version(db: &Connection) -> Result<i64> {
    let version = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > VERSION {
        return Err(Error::Newer(version));
    }
    Ok(version)
}

fn save_turn(
    db: &Connection,
    pass: &str,
    owed: &Owed,
    include_edits: bool,
    now: i64,
) -> Result<Turn> {
    let mission: String = db.query_row("SELECT mission FROM pass WHERE id = ?1", [pass], |r| {
        r.get(0)
    })?;
    let (text, had_edits) = workflow::turn_text(db, &mission, owed.text, include_edits)?;
    let inserted = db.execute(
        "INSERT INTO turn (message, pass, session, text, failures, prepared) VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT DO NOTHING",
        params![message_id(pass, owed.stop), pass, owed.session, text.as_ref(), owed.failures, now],
    )?;
    if inserted > 0 && (!include_edits || had_edits) {
        workflow::clear_step_edits(db, &mission)?;
    }
    // Interrupting the conversation, even for another Mission that used it, would now stop this turn.
    db.execute(
        "UPDATE pass SET halt = 0 WHERE halt AND mission IN (SELECT id FROM mission WHERE session = ?1)",
        [owed.session],
    )?;
    find_turn(db, pass, owed.stop)?
        .ok_or_else(|| Error::NotFound(format!("Turn for {}", owed.stop)))
}

fn find_turn(db: &Connection, pass: &str, stop: &str) -> Result<Option<Turn>> {
    let find = format!("{TURN} WHERE message = ?1");
    Ok(db
        .query_row(&find, [message_id(pass, stop)], turn)
        .optional()?)
}
