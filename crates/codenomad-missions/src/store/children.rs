//! Sub-Missions. A step of the parent launches one, and how it ends is the result of that step.
use super::plan::{check_links, read_plan, revise};
use super::{
    AT_WORK, Error, Result, Store, begin, calendar, close, insert, launch, manage, profiles,
    read_mission, read_pass, set_plan, set_status, tag,
};
use crate::agent::{latest, waiting};
use crate::choices::{
    ProfileDefaults, merge_child_profiles, merge_partial_coordinator, merge_partial_profiles,
    partial_touches_roles,
};
use crate::model::*;
use crate::playbook::{check, check_execution};
use rusqlite::{Connection, params};
use serde_json::Value;

/// Kind of the passes a parent launches. Their cause is the ID of its attempt.
const PARENT: &str = "parent";

const LAUNCHED: &str = "SELECT child.id FROM pass child
    JOIN attempt ON child.trigger_kind = 'parent' AND child.cause = CAST(attempt.id AS TEXT)
    WHERE child.ended IS NULL";

impl Store {
    /// Starts a step done by a sub-Mission, and launches it in the same change.
    pub fn start_child(
        &mut self,
        pass: &str,
        step: &str,
        child: &str,
        now: i64,
    ) -> Result<Attempt> {
        let tx = self.write()?;
        if calendar::alive(&tx, child)? {
            return Err(Error::Conflict(format!(
                "Step {step} launches by its own calendar"
            )));
        }
        let attempt = begin(&tx, pass, step, None, None, now)?;
        let trigger = Trigger {
            kind: PARENT.into(),
            cause: Some(attempt.id.to_string()),
        };
        // What a calendar launched starts over, all the way down. Another attempt carries on.
        let fresh = read_pass(&tx, pass)?.fresh && attempt.number == 1;
        launch(&tx, child, &trigger, None, fresh, now)?;
        tx.commit()?;
        Ok(attempt)
    }

    /// Whether only its sub-Missions can move this pass on: one runs or has its own calendar, the coordinator has
    /// nothing else to do, and nothing happened to them since its last turn.
    pub(super) fn waits(&self, mission: &str, pass: &str, stalled: i64) -> Result<bool> {
        let launched = !launched(&self.db, pass)?.is_empty();
        // Calendars can go on forever: the coordinator gets one turn to end the Mission, then is left alone.
        if !launched && stalled == 0 {
            return Ok(false);
        }
        let news = "SELECT EXISTS (
            SELECT 1 FROM attempt
            JOIN pass child ON child.trigger_kind = 'parent' AND child.cause = CAST(attempt.id AS TEXT)
            WHERE attempt.pass = ?1
              AND iif(child.ended IS NULL AND child.paused IN ('interrupted', 'failed', 'stalled', 'waiting_input'), child.paused_at, child.ended)
                >= (SELECT coalesce(max(prepared), 0) FROM turn WHERE turn.pass = ?1))";
        if self.db.query_row(news, [pass], |r| r.get(0))? {
            return Ok(false);
        }
        let mission = read_mission(&self.db, mission)?;
        let attempts = self.live_attempts(&mission.id, &read_pass(&self.db, pass)?)?;
        let latest = latest(&attempts);
        let plan = read_plan(&self.db, &mission.id, mission.plan)?;
        let mut waits = launched;
        for step in &plan {
            let scheduled = self.on_its_own(step)?;
            waits |= scheduled;
            let own_work = match latest.get(step.key.as_str()) {
                Some(attempt) => {
                    !attempt.state.is_final() && matches!(step.kind, StepKind::Task { .. })
                }
                // With nothing running, a blocked step stays so until the coordinator changes the plan.
                None => !scheduled && (!launched || waiting(step, &latest).is_empty()),
            };
            if own_work {
                return Ok(false);
            }
        }
        Ok(waits)
    }

    /// A sub-Mission with its own calendar launches by itself: its parent neither starts nor waits for it.
    pub(crate) fn on_its_own(&self, step: &Step) -> Result<bool> {
        match &step.kind {
            StepKind::Mission { id } => calendar::alive(&self.db, id),
            StepKind::Task { .. } => Ok(false),
        }
    }

    /// The sub-Missions paused with this pass, and their conversation. The deepest come first.
    pub fn held(&self, pass: &str) -> Result<Vec<(String, Option<String>)>> {
        let mut held = Vec::new();
        for child in launched(&self.db, pass)? {
            let read = read_pass(&self.db, &child)?;
            // One the user paused keeps its own sub-Missions paused.
            if !matches!(read.paused, Some(PauseReason::User | PauseReason::Graceful)) {
                held.extend(self.held(&child)?);
            }
            if read.paused == Some(PauseReason::Parent) {
                held.push((child, read_mission(&self.db, &read.mission)?.session));
            }
        }
        Ok(held)
    }

    /// Passes whose conversation still has to be interrupted.
    pub fn halts(&self) -> Result<Vec<(String, String)>> {
        let mut statement = self.db.prepare(
            "SELECT pass.id, mission.session FROM pass JOIN mission ON mission.id = pass.mission
             WHERE pass.halt AND mission.session IS NOT NULL",
        )?;
        let halts = statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(halts.collect::<rusqlite::Result<_>>()?)
    }

    /// Records that the conversation of this pass is about to receive its instructions.
    pub fn guided(&mut self, pass: &str) -> Result<()> {
        self.db
            .execute("UPDATE pass SET guided = 1 WHERE id = ?1", [pass])?;
        Ok(())
    }

    /// Ended passes, and the conversation that still holds the instructions of the Mission.
    pub fn stale_guides(&self) -> Result<Vec<(String, String)>> {
        let mut statement = self.db.prepare(
            "SELECT pass.id, mission.session FROM pass JOIN mission ON mission.id = pass.mission
             WHERE pass.guided AND pass.ended IS NOT NULL AND mission.session IS NOT NULL AND mission.session NOT IN (
               SELECT mission.session FROM mission JOIN pass ON pass.mission = mission.id AND pass.ended IS NULL
               WHERE mission.session IS NOT NULL)",
        )?;
        let stale = statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(stale.collect::<rusqlite::Result<_>>()?)
    }

    pub fn unguided(&mut self, pass: &str) -> Result<()> {
        self.db
            .execute("UPDATE pass SET guided = 0 WHERE id = ?1", [pass])?;
        Ok(())
    }

    pub fn halted(&mut self, pass: &str) -> Result<()> {
        self.db
            .execute("UPDATE pass SET halt = 0 WHERE id = ?1", [pass])?;
        Ok(())
    }
}

/// Open passes that this one launched.
fn launched(db: &Connection, pass: &str) -> Result<Vec<String>> {
    let mut statement = db.prepare(&format!("{LAUNCHED} AND attempt.pass = ?1"))?;
    let passes = statement.query_map([pass], |r| r.get(0))?;
    Ok(passes.collect::<rusqlite::Result<_>>()?)
}

/// The open pass that does this attempt.
pub(super) fn doing(db: &Connection, attempt: i64) -> Result<Option<String>> {
    let mut statement = db.prepare(&format!("{LAUNCHED} AND attempt.id = ?1"))?;
    let pass = statement.query_map([attempt], |r| r.get(0))?.next();
    Ok(pass.transpose()?)
}

/// A pass ended: the parent that launched it gets its result, and what it launched itself stops.
pub(super) fn ended(db: &Connection, pass: &Pass, now: i64) -> Result<()> {
    if pass.trigger.kind == PARENT {
        let state = match pass.outcome {
            Some(PassOutcome::Completed) => AttemptState::Succeeded,
            Some(PassOutcome::Failed) => AttemptState::Failed,
            Some(PassOutcome::Stopped) | None => AttemptState::Cancelled,
        };
        db.execute(
            "UPDATE attempt SET state = ?2, summary = ?3, session = (SELECT session FROM mission WHERE id = ?4), ended = ?5
             WHERE id = CAST(?1 AS INTEGER) AND ended IS NULL",
            params![pass.trigger.cause, tag(&state)?, pass.summary, pass.mission, now],
        )?;
    }
    for child in launched(db, &pass.id)? {
        stop(db, &child, now)?;
    }
    Ok(())
}

pub(super) fn stop(db: &Connection, pass: &str, now: i64) -> Result<()> {
    close(db, pass, PassOutcome::Stopped, "", Status::Stopped, now)?;
    let halt = format!("UPDATE pass SET halt = {AT_WORK} WHERE id = ?1");
    db.execute(&halt, [pass])?;
    Ok(())
}

/// Pauses what this pass launched, all the way down. A graceful pause lets the work under way finish.
pub(super) fn pause(db: &Connection, pass: &str, graceful: bool, now: i64) -> Result<()> {
    for child in launched(db, pass)? {
        pause(db, &child, graceful, now)?;
        let open = read_pass(db, &child)?;
        let mission = read_mission(db, &open.mission)?;
        // One that already paused has its own reason, and only the user resumes it.
        let finishing = open.paused == Some(PauseReason::Parent) && !graceful;
        if mission.status == Status::Running || finishing {
            set_status(db, &mission.id, Status::Paused, now)?;
            db.execute(
                &format!("UPDATE pass SET paused = ?2, halt = ?3 AND {AT_WORK} WHERE id = ?1"),
                params![child, tag(&PauseReason::Parent)?, !graceful],
            )?;
        }
    }
    Ok(())
}

/// Creates the sub-Mission a new step describes, merging child scenario defaults, parent profiles, and step overrides.
pub(super) fn add(
    db: &Connection,
    parent: &Mission,
    step: &Edit,
    raw_profiles: Option<&Value>,
    defaults: &ProfileDefaults,
    now: i64,
) -> Result<String> {
    let playbook = step.playbook.clone().unwrap_or_else(|| "custom".into());
    let (profiles, choices) = merge_child_profiles(parent, &playbook, raw_profiles, defaults)?;
    check(&playbook, &profiles)?;
    let new = NewMission {
        project: parent.project.clone(),
        parent: Some(parent.id.clone()),
        title: step.title.clone().unwrap_or_default(),
        objective: step.objective.clone().unwrap_or_default(),
        playbook,
        profiles,
        profile_choices: Some(choices),
        directory: parent.directory.clone(),
        ..Default::default()
    };
    insert(db, &new, now)
}

pub(super) fn change(
    db: &Connection,
    id: &str,
    edit: &Edit,
    raw_profiles: Option<&Value>,
    now: i64,
) -> Result<()> {
    let mission = read_mission(db, id)?;
    let unknown = edit.playbook.is_none() && !crate::playbook::known_playbook(&mission.playbook);
    let named_unknown = unknown && !mission.playbook.trim().is_empty();
    let playbook = match edit.playbook.as_deref() {
        Some(playbook) => playbook,
        None if unknown => "custom",
        None => mission.playbook.as_str(),
    };
    let current_choices = profiles::read_choices(db, id)?;
    let (merged_profiles, merged_choices, keep_unknown) = match raw_profiles {
        Some(raw) if named_unknown && !partial_touches_roles(raw) => {
            let (profiles, choices) =
                merge_partial_coordinator(&mission.profiles, raw, current_choices.as_ref())?;
            (profiles, choices, true)
        }
        Some(raw) => {
            let (profiles, choices) =
                merge_partial_profiles(playbook, &mission.profiles, raw, current_choices.as_ref())?;
            (profiles, choices, false)
        }
        None => {
            let keep = named_unknown
                && edit
                    .profiles
                    .as_ref()
                    .is_some_and(|p| p.roles == mission.profiles.roles);
            let mut choices = current_choices;
            if (edit.playbook.is_some() || (unknown && !keep && edit.profiles.is_some()))
                && let Some(allowed) = crate::playbook::role_ids(playbook)
                && let Some(saved) = choices.as_mut()
            {
                saved
                    .roles
                    .retain(|role, _| allowed.contains(&role.as_str()));
            }
            (
                edit.profiles
                    .clone()
                    .unwrap_or_else(|| mission.profiles.clone()),
                choices,
                keep,
            )
        }
    };
    let profiles_touched = raw_profiles.is_some() || edit.profiles.is_some();
    if edit.playbook.is_some() || profiles_touched {
        if keep_unknown {
            check_execution(&merged_profiles.coordinator)?;
        } else {
            check(playbook, &merged_profiles)?;
        }
    }
    let next = Edit {
        playbook: edit
            .playbook
            .clone()
            .or_else(|| (profiles_touched && unknown && !keep_unknown).then(|| "custom".into())),
        profiles: Some(merged_profiles.clone()),
        ..edit.clone()
    };
    manage::apply(db, id, &next, now)?;
    if raw_profiles.is_some() || next.playbook.is_some() {
        profiles::save_choices(db, id, merged_choices.as_ref())?;
    }
    if merged_profiles.coordinator != mission.profiles.coordinator {
        profiles::queue_coordinator_sync(db, id)?;
    } else if raw_profiles.is_none() && edit.profiles.is_some() {
        profiles::clear_sync(db, id, None)?;
    }
    Ok(())
}

/// Adds the step that stands for a Mission in the plan of its parent.
pub(super) fn link(db: &Connection, child: &Mission, now: i64) -> Result<()> {
    let Some(parent) = &child.parent else {
        return Ok(());
    };
    let parent = read_mission(db, parent)?;
    if parent.project != child.project {
        return Err(Error::Conflict(
            "A sub-Mission belongs to the project of its parent".into(),
        ));
    }
    let above = "WITH RECURSIVE up(id) AS (
        SELECT ?1 UNION SELECT mission.parent FROM mission JOIN up ON mission.id = up.id WHERE mission.parent IS NOT NULL)
        SELECT count(*) FROM up JOIN mission ON mission.id = up.id AND mission.parent = ?1";
    if db.query_row(above, [&child.id], |r| r.get::<_, i64>(0))? > 0 {
        return Err(Error::Conflict("A Mission cannot be part of itself".into()));
    }
    // One that comes back gets another key: a retired one stays with its past.
    let used = "SELECT count(*) FROM step WHERE mission = ?1 AND spec IS NULL AND (key = ?2 OR key LIKE ?2 || '-%')";
    let key = match db.query_row(used, [&parent.id, &child.id], |r| r.get::<_, i64>(0))? {
        0 => child.id.clone(),
        times => format!("{}-{}", child.id, times + 1),
    };
    let step = Step {
        key,
        title: child.title.clone(),
        blocked_by: vec![],
        stage: None,
        round: 1,
        kind: StepKind::Mission {
            id: child.id.clone(),
        },
    };
    let plan = parent.plan + 1;
    let spec = serde_json::to_string(&step)?;
    revise(db, &parent.id, &step.key, Some(spec), plan, now)?;
    set_plan(db, &parent.id, plan, now)
}

/// Takes a Mission out of the plan of its parent. Nothing waits for it anymore.
pub(super) fn unlink(db: &Connection, child: &Mission, now: i64) -> Result<()> {
    let Some(parent) = &child.parent else {
        return Ok(());
    };
    let parent = read_mission(db, parent)?;
    let steps = read_plan(db, &parent.id, parent.plan)?;
    let stands = |step: &&Step| matches!(&step.kind, StepKind::Mission { id } if *id == child.id);
    let Some(gone) = steps.iter().find(stands).map(|step| step.key.clone()) else {
        return Ok(());
    };
    let mut plan = parent.plan + 1;
    revise(db, &parent.id, &gone, None, plan, now)?;
    for mut step in steps {
        if step.blocked_by.contains(&gone) {
            step.blocked_by.retain(|key| *key != gone);
            plan += 1;
            let spec = serde_json::to_string(&step)?;
            revise(db, &parent.id, &step.key, Some(spec), plan, now)?;
        }
    }
    check_links(&read_plan(db, &parent.id, plan)?)?;
    set_plan(db, &parent.id, plan, now)
}
