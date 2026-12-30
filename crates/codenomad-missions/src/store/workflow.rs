//! Side tables for frozen per-attempt assignments, optional plan revision reasons, and pending user step edits.
use super::{
    Error, Result, Store, live_attempts,
    plan::{read_plan, revise},
    read_mission, read_pass, set_plan,
};
use crate::model::{PlanNote, Step, StepEdit, StepKind};
use rusqlite::{Connection, OptionalExtension, params};
use std::{borrow::Cow, collections::HashMap};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS attempt_assignment (
  attempt INTEGER PRIMARY KEY REFERENCES attempt(id) ON DELETE CASCADE,
  assignment TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS plan_note (
  mission TEXT NOT NULL REFERENCES mission(id) ON DELETE CASCADE,
  plan INTEGER NOT NULL,
  reason TEXT NOT NULL,
  at INTEGER NOT NULL,
  PRIMARY KEY (mission, plan)
) STRICT, WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS pending_step_edit (
  mission TEXT NOT NULL REFERENCES mission(id) ON DELETE CASCADE,
  key TEXT NOT NULL,
  at INTEGER NOT NULL,
  PRIMARY KEY (mission, key)
) STRICT, WITHOUT ROWID;
";

pub(super) fn ensure_tables(db: &Connection) -> Result<()> {
    db.execute_batch(SCHEMA)?;
    Ok(())
}

pub(super) fn save_attempt_assignment(
    db: &Connection,
    attempt_id: i64,
    assignment: &str,
) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO attempt_assignment (attempt, assignment) VALUES (?1, ?2)",
        params![attempt_id, assignment],
    )?;
    Ok(())
}

pub(super) fn read_attempt_assignment(db: &Connection, attempt_id: i64) -> Result<Option<String>> {
    db.query_row(
        "SELECT assignment FROM attempt_assignment WHERE attempt = ?1",
        [attempt_id],
        |r| r.get(0),
    )
    .optional()
    .map_err(Into::into)
}

pub(super) fn read_attempt_assignments(
    db: &Connection,
    mission: &str,
) -> Result<HashMap<i64, String>> {
    let mut statement = db.prepare(
        "SELECT aa.attempt, aa.assignment FROM attempt_assignment aa
         JOIN attempt a ON a.id = aa.attempt
         JOIN pass p ON p.id = a.pass
         WHERE p.mission = ?1",
    )?;
    let rows = statement.query_map([mission], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn save_plan_note(
    db: &Connection,
    mission: &str,
    plan: i64,
    reason: &str,
    at: i64,
) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO plan_note (mission, plan, reason, at) VALUES (?1, ?2, ?3, ?4)",
        params![mission, plan, reason, at],
    )?;
    Ok(())
}

pub(super) fn read_plan_note(
    db: &Connection,
    mission: &str,
    plan: i64,
) -> Result<Option<PlanNote>> {
    db.query_row(
        "SELECT plan, reason, at FROM plan_note WHERE mission = ?1 AND plan = ?2",
        params![mission, plan],
        |r| {
            Ok(PlanNote {
                plan: r.get(0)?,
                reason: r.get(1)?,
                at: r.get(2)?,
            })
        },
    )
    .optional()
    .map_err(Into::into)
}

pub(super) fn record_step_edit(db: &Connection, mission: &str, key: &str, at: i64) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO pending_step_edit (mission, key, at) VALUES (?1, ?2, ?3)",
        params![mission, key, at],
    )?;
    Ok(())
}

pub(super) fn pending_step_edits(db: &Connection, mission: &str) -> Result<Vec<String>> {
    let mut statement =
        db.prepare("SELECT key FROM pending_step_edit WHERE mission = ?1 ORDER BY at, key")?;
    let rows = statement.query_map([mission], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn clear_step_edits(db: &Connection, mission: &str) -> Result<()> {
    db.execute(
        "DELETE FROM pending_step_edit WHERE mission = ?1",
        [mission],
    )?;
    Ok(())
}

pub(super) fn turn_text<'a>(
    db: &Connection,
    mission: &str,
    base: &'a str,
    include_edits: bool,
) -> Result<(Cow<'a, str>, bool)> {
    let edited = if include_edits {
        pending_step_edits(db, mission)?
    } else {
        Vec::new()
    };
    if edited.is_empty() {
        return Ok((Cow::Borrowed(base), false));
    }
    Ok((
        Cow::Owned(format!(
            "{base}\nThe user updated upcoming steps: {}. Read the Mission before starting them.",
            edited.join(", ")
        )),
        true,
    ))
}

impl Store {
    /// Updates an upcoming task step (`pending` or `ready`) in a new plan revision.
    pub fn edit_step(
        &mut self,
        mission: &str,
        expected_revision: Option<i64>,
        key: &str,
        edit: &StepEdit,
        now: i64,
    ) -> Result<i64> {
        let tx = self.write()?;
        let current = read_mission(&tx, mission)?;
        if expected_revision.is_some_and(|seen| seen != current.revision) {
            return Err(Error::Stale);
        }
        if edit.title.is_none() && edit.brief.is_none() && edit.role.is_none() {
            return Err(Error::Invalid("Empty step edit".into()));
        }
        let existing = read_plan(&tx, mission, current.plan)?
            .into_iter()
            .find(|step| step.key == key)
            .ok_or_else(|| Error::NotFound(format!("Step {key}")))?;
        let (role, brief) = match &existing.kind {
            StepKind::Task { role, brief } => (role, brief),
            StepKind::Mission { .. } => {
                return Err(Error::Conflict(format!(
                    "Step {key} is a sub-Mission; edit the sub-Mission instead"
                )));
            }
        };
        let last_pass: Option<String> = tx
            .query_row(
                "SELECT id FROM pass WHERE mission = ?1 ORDER BY number DESC LIMIT 1",
                [mission],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(pass_id) = last_pass {
            let pass = read_pass(&tx, &pass_id)?;
            if live_attempts(&tx, mission, &pass)?
                .iter()
                .any(|attempt| attempt.step == key)
            {
                return Err(Error::Conflict(format!(
                    "Step {key} already started and cannot be edited"
                )));
            }
        }
        let next_title = match &edit.title {
            Some(title) => {
                let trimmed = title.trim();
                if trimmed.is_empty() {
                    return Err(Error::Invalid("Step title cannot be empty".into()));
                }
                trimmed.to_owned()
            }
            None => existing.title.clone(),
        };
        let next_role = match &edit.role {
            Some(next) => {
                if !crate::playbook::has_role(&current.playbook, next) {
                    return Err(Error::Invalid(format!(
                        "The {} playbook has no role {next}",
                        current.playbook
                    )));
                }
                next.clone()
            }
            None => role.clone(),
        };
        let next_brief = edit.brief.clone().unwrap_or_else(|| brief.clone());
        let updated = Step {
            key: existing.key.clone(),
            title: next_title,
            blocked_by: existing.blocked_by.clone(),
            stage: existing.stage.clone(),
            round: existing.round,
            kind: StepKind::Task {
                role: next_role,
                brief: next_brief,
            },
        };
        if updated == existing {
            return Ok(current.plan);
        }
        let plan = current.plan + 1;
        revise(
            &tx,
            mission,
            key,
            Some(serde_json::to_string(&updated)?),
            plan,
            now,
        )?;
        set_plan(&tx, mission, plan, now)?;
        let has_open: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM pass WHERE mission = ?1 AND ended IS NULL)",
            [mission],
            |r| r.get(0),
        )?;
        if has_open {
            record_step_edit(&tx, mission, key, now)?;
        }
        tx.commit()?;
        Ok(plan)
    }

    pub fn attempt_assignment(&self, attempt_id: i64) -> Result<Option<String>> {
        read_attempt_assignment(&self.db, attempt_id)
    }

    pub(crate) fn attempt_assignments(&self, mission: &str) -> Result<HashMap<i64, String>> {
        read_attempt_assignments(&self.db, mission)
    }

    pub fn plan_note(&self, mission: &str, plan: i64) -> Result<Option<PlanNote>> {
        read_plan_note(&self.db, mission, plan)
    }

    pub(crate) fn clear_step_edits(&mut self, mission: &str) -> Result<()> {
        clear_step_edits(&self.db, mission)
    }

    #[cfg(test)]
    pub(crate) fn delete_attempt_assignment_for_test(&mut self, attempt_id: i64) -> Result<()> {
        self.db.execute(
            "DELETE FROM attempt_assignment WHERE attempt = ?1",
            [attempt_id],
        )?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn delete_attempt_profile_for_test(&mut self, attempt_id: i64) -> Result<()> {
        self.db.execute(
            "DELETE FROM attempt_profile WHERE attempt = ?1",
            [attempt_id],
        )?;
        Ok(())
    }
}
