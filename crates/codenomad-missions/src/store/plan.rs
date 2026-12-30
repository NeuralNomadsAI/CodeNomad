//! Steps of a plan: their versions and the links between them.
use super::{Error, Result, json, live_attempts, set_plan};
use crate::agent::latest;
use crate::model::{AttemptState, Pass, Step, StepKind};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{HashMap, HashSet};

pub(super) fn read_plan(db: &Connection, mission: &str, revision: i64) -> Result<Vec<Step>> {
    let mut statement = db.prepare(
        "SELECT spec FROM (
           SELECT spec, min(plan) OVER (PARTITION BY key) AS added,
             row_number() OVER (PARTITION BY key ORDER BY plan DESC) AS age
           FROM step WHERE mission = ?1 AND plan <= ?2
         ) WHERE age = 1 AND spec IS NOT NULL ORDER BY added",
    )?;
    let steps = statement.query_map(params![mission, revision], |r| json(r, 0))?;
    Ok(steps.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn read_plan_ordered(
    db: &Connection,
    mission: &str,
    revision: i64,
) -> Result<Vec<(i64, i64, Step)>> {
    let mut statement = db.prepare(
        "SELECT added, plan, spec FROM (
           SELECT plan, spec, min(plan) OVER (PARTITION BY key) AS added,
             row_number() OVER (PARTITION BY key ORDER BY plan DESC) AS age
           FROM step WHERE mission = ?1 AND plan <= ?2
         ) WHERE age = 1 AND spec IS NOT NULL ORDER BY added",
    )?;
    let rows = statement.query_map(params![mission, revision], |r| {
        Ok((r.get(0)?, r.get(1)?, json(r, 2)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn read_retired_steps(
    db: &Connection,
    mission: &str,
    keys: &HashSet<&str>,
    revision: i64,
) -> Result<Vec<(i64, i64, Step)>> {
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let mut statement = db.prepare(
        "SELECT key, added, plan, spec FROM (
           SELECT key, plan, spec, min(plan) OVER (PARTITION BY key) AS added,
             row_number() OVER (PARTITION BY key ORDER BY plan DESC) AS age
           FROM step WHERE mission = ?1 AND plan <= ?2 AND spec IS NOT NULL
         ) WHERE age = 1 ORDER BY added",
    )?;
    let rows = statement.query_map(params![mission, revision], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (key, added, plan, spec) = row?;
        if keys.contains(key.as_str()) {
            let step: Step = serde_json::from_str(&spec)?;
            out.push((added, plan, step));
        }
    }
    Ok(out)
}

pub(super) fn read_step_versions(
    db: &Connection,
    mission: &str,
) -> Result<HashMap<String, Vec<(i64, Step)>>> {
    let mut statement = db.prepare(
        "SELECT key, plan, spec FROM step WHERE mission = ?1 AND spec IS NOT NULL ORDER BY key, plan",
    )?;
    let rows = statement.query_map([mission], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, json(r, 2)?))
    })?;
    let mut out: HashMap<String, Vec<(i64, Step)>> = HashMap::new();
    for row in rows {
        let (key, plan, step) = row?;
        out.entry(key).or_default().push((plan, step));
    }
    Ok(out)
}

/// Saves one version of a step. No spec retires it.
pub(super) fn revise(
    db: &Connection,
    mission: &str,
    key: &str,
    spec: Option<String>,
    plan: i64,
    now: i64,
) -> Result<()> {
    // What a fresh launch cleared can come back: the results under that key belong to an earlier launch.
    let current: Option<(Option<String>, bool)> = db
        .query_row(
            "SELECT spec, at <= (SELECT coalesce(max(started), -1) FROM pass WHERE mission = ?1 AND fresh)
             FROM step WHERE mission = ?1 AND key = ?2 ORDER BY plan DESC LIMIT 1",
            [mission, key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match (&current, &spec) {
        (Some((None, cleared)), _) if !cleared || spec.is_none() => {
            return Err(Error::Conflict(format!(
                "Step {key} was retired; add a new one"
            )));
        }
        (None, None) => return Err(Error::NotFound(format!("Step {key}"))),
        _ => {}
    }
    let open = "SELECT EXISTS (SELECT 1 FROM attempt JOIN pass ON pass.id = attempt.pass
        WHERE pass.mission = ?1 AND attempt.step = ?2 AND attempt.ended IS NULL)";
    if spec.is_none() && db.query_row(open, [mission, key], |r| r.get(0))? {
        return Err(Error::Conflict(format!(
            "Step {key} is still open: report it before retiring it"
        )));
    }
    db.execute(
        "INSERT INTO step (mission, key, plan, spec, at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![mission, key, plan, spec, now],
    )?;
    Ok(())
}

/// Every link leads to a step of the plan, and following them never comes back to the start.
pub(super) fn check_links(steps: &[Step]) -> Result<()> {
    for step in steps {
        if step.key.trim().is_empty() || step.round == 0 {
            return Err(Error::Conflict(
                "A step needs a key, and rounds start at 1".into(),
            ));
        }
        if let Some(gone) = step
            .blocked_by
            .iter()
            .find(|key| !steps.iter().any(|other| other.key == **key))
        {
            return Err(Error::Conflict(format!(
                "Step {} waits for {gone}, which is not in the plan",
                step.key
            )));
        }
    }
    let mut left: Vec<&Step> = steps.iter().collect();
    loop {
        let blocked: Vec<&Step> = left
            .iter()
            .copied()
            .filter(|step| {
                step.blocked_by
                    .iter()
                    .any(|key| left.iter().any(|other| other.key == *key))
            })
            .collect();
        if blocked.is_empty() {
            return Ok(());
        }
        if blocked.len() == left.len() {
            let keys: Vec<_> = blocked.iter().map(|step| step.key.as_str()).collect();
            return Err(Error::Conflict(format!(
                "These steps wait for each other: {}. Add new steps for the next round instead",
                keys.join(", ")
            )));
        }
        left = blocked;
    }
}

/// Clears the plan of what earlier launches finished, so a fresh one only finds what they left to do. Their attempts
/// keep the whole story.
pub(super) fn clear_finished(db: &Connection, mission: &str, last: &Pass, now: i64) -> Result<()> {
    let mut plan: i64 = db.query_row("SELECT plan FROM mission WHERE id = ?1", [mission], |r| {
        r.get(0)
    })?;
    let attempts = live_attempts(db, mission, last)?;
    let latest = latest(&attempts);
    let succeeded = |step: &&Step| {
        let attempt = latest.get(step.key.as_str());
        attempt.is_some_and(|attempt| attempt.state == AttemptState::Succeeded)
    };
    let steps = read_plan(db, mission, plan)?;
    // The parts of a Mission stay, whatever they did last time.
    let tasks = steps
        .iter()
        .filter(|step| matches!(step.kind, StepKind::Task { .. }));
    let done: HashSet<String> = tasks
        .filter(succeeded)
        .map(|step| step.key.clone())
        .collect();
    for mut step in steps {
        let links = step.blocked_by.len();
        step.blocked_by.retain(|key| !done.contains(key));
        let spec = match done.contains(&step.key) {
            true => None,
            false if step.blocked_by.len() == links => continue,
            false => Some(serde_json::to_string(&step)?),
        };
        plan += 1;
        revise(db, mission, &step.key, spec, plan, now)?;
    }
    set_plan(db, mission, plan, now)
}

impl super::Store {
    pub(crate) fn plan_ordered(
        &self,
        mission: &str,
        revision: i64,
    ) -> Result<Vec<(i64, i64, Step)>> {
        read_plan_ordered(&self.db, mission, revision)
    }

    pub(crate) fn retired_steps(
        &self,
        mission: &str,
        keys: &HashSet<&str>,
        revision: i64,
    ) -> Result<Vec<(i64, i64, Step)>> {
        read_retired_steps(&self.db, mission, keys, revision)
    }

    pub(crate) fn step_versions(&self, mission: &str) -> Result<HashMap<String, Vec<(i64, Step)>>> {
        read_step_versions(&self.db, mission)
    }
}
