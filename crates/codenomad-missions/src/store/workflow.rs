//! Side tables for frozen per-attempt assignments, optional plan revision reasons, pending user
//! step edits, unattended mode, and live human-input pauses.
use super::{
    AT_WORK, Error, Result, Store, find_turn, launch, live_attempts,
    plan::{read_plan, revise},
    read_mission, read_open_pass, read_pass, save_turn, set_plan, tag, untag_option,
};
use crate::{
    agent::{latest, waiting},
    model::{
        AttemptState, Mission, Owed, Pass, PauseReason, PlanNote, Status, Step, StepEdit, StepKind,
        Trigger,
    },
    turn::message_id,
};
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
CREATE TABLE IF NOT EXISTS mission_mode (
  mission TEXT PRIMARY KEY REFERENCES mission(id) ON DELETE CASCADE,
  unattended INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE TABLE IF NOT EXISTS waiting_input_pending (
  pass TEXT PRIMARY KEY REFERENCES pass(id) ON DELETE CASCADE,
  awaiting_request INTEGER NOT NULL DEFAULT 0
) STRICT;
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

pub(super) fn read_unattended(db: &Connection, mission: &str) -> Result<bool> {
    Ok(db
        .query_row(
            "SELECT unattended FROM mission_mode WHERE mission = ?1",
            [mission],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .unwrap_or(0)
        != 0)
}

pub(super) fn insert_unattended(db: &Connection, mission: &str, unattended: bool) -> Result<()> {
    if unattended {
        db.execute(
            "INSERT OR REPLACE INTO mission_mode (mission, unattended) VALUES (?1, 1)",
            [mission],
        )?;
    }
    Ok(())
}

pub(super) fn set_unattended(
    db: &Connection,
    mission: &str,
    unattended: bool,
    now: i64,
) -> Result<()> {
    if read_unattended(db, mission)? == unattended {
        return Ok(());
    }
    if unattended {
        db.execute(
            "INSERT OR REPLACE INTO mission_mode (mission, unattended) VALUES (?1, 1)",
            [mission],
        )?;
    } else {
        db.execute("DELETE FROM mission_mode WHERE mission = ?1", [mission])?;
    }
    db.execute(
        "UPDATE mission SET revision = revision + 1, updated = ?2 WHERE id = ?1",
        params![mission, now],
    )?;
    Ok(())
}

pub(super) fn mark_waiting_request(db: &Connection, pass: &str) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO waiting_input_pending (pass, awaiting_request) VALUES (?1, 1)",
        [pass],
    )?;
    Ok(())
}

pub(super) fn clear_waiting_request(db: &Connection, pass: &str) -> Result<()> {
    db.execute("DELETE FROM waiting_input_pending WHERE pass = ?1", [pass])?;
    Ok(())
}

pub(super) fn is_blocked_only(store: &Store, mission: &str, pass: &str) -> Result<bool> {
    let mission = read_mission(&store.db, mission)?;
    let pass = read_pass(&store.db, pass)?;
    let attempts = live_attempts(&store.db, &mission.id, &pass)?;
    let latest = latest(&attempts);
    let plan = read_plan(&store.db, &mission.id, mission.plan)?;
    let mut has_blocked = false;
    for step in &plan {
        match latest.get(step.key.as_str()) {
            Some(attempt) => {
                if attempt.state == AttemptState::Running {
                    return Ok(false);
                }
                if attempt.state == AttemptState::Unconfirmed
                    || (attempt.state == AttemptState::Failed
                        && attempt.verdict.as_deref() == Some("blocked"))
                {
                    has_blocked = true;
                }
            }
            None => {
                if !store.on_its_own(step)? && waiting(step, &latest).is_empty() {
                    return Ok(false);
                }
            }
        }
    }
    Ok(has_blocked)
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

    /// Starts a pass with an optional note included in the coordinator's opening message.
    pub fn open_pass_with_note(
        &mut self,
        mission: &str,
        trigger: &Trigger,
        note: Option<String>,
        now: i64,
    ) -> Result<Option<Pass>> {
        let tx = self.write()?;
        let fresh = trigger.kind == "schedule";
        let pass = launch(&tx, mission, trigger, note, fresh, now)?;
        tx.commit()?;
        Ok(pass)
    }

    /// Distinct subagent conversations currently attached to open running attempts of `pass`.
    pub fn open_task_sessions(&self, pass: &str) -> Result<Vec<String>> {
        let mut statement = self.db.prepare(
            "SELECT DISTINCT session FROM attempt
             WHERE pass = ?1 AND ended IS NULL AND state = 'running' AND session IS NOT NULL
             ORDER BY id",
        )?;
        let rows = statement.query_map([pass], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Pauses an unattended running pass while OpenCode holds a live permission or form request,
    /// without interrupting the conversation so the user can answer it directly.
    pub fn pause_waiting_request(&mut self, pass: &str, now: i64) -> Result<bool> {
        let tx = self.write()?;
        let open = read_open_pass(&tx, pass)?;
        let current = read_mission(&tx, &open.mission)?;
        if current.status != Status::Running {
            return Ok(false);
        }
        set_status(&tx, &open.mission, Status::Paused, now)?;
        tx.execute(
            "UPDATE pass SET paused = ?2, paused_at = ?3, halt = 0 WHERE id = ?1",
            params![pass, tag(&PauseReason::WaitingInput)?, now],
        )?;
        mark_waiting_request(&tx, pass)?;
        tx.commit()?;
        Ok(true)
    }

    /// Open passes paused on a live OpenCode permission/form request, with their coordinator and
    /// open running task conversations.
    pub fn waiting_requests(&self) -> Result<Vec<(String, String, String, Vec<String>)>> {
        let mut statement = self.db.prepare(
            "SELECT m.id, p.id, m.session
             FROM waiting_input_pending w
             JOIN pass p ON p.id = w.pass
             JOIN mission m ON m.id = p.mission
             WHERE w.awaiting_request = 1
               AND m.status = ?1
               AND p.ended IS NULL
               AND p.paused = ?2
               AND m.session IS NOT NULL
             ORDER BY p.paused_at, p.id",
        )?;
        let rows = statement
            .query_map(
                params![tag(&Status::Paused)?, tag(&PauseReason::WaitingInput)?],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::with_capacity(rows.len());
        for (mission, pass, session) in rows {
            let tasks = self.open_task_sessions(&pass)?;
            out.push((mission, pass, session, tasks));
        }
        Ok(out)
    }

    /// Auto-resumes a pass paused by `pause_waiting_request` once its live OpenCode request clears.
    /// Returns `false` if the user manually paused or ended it meanwhile.
    pub fn resume_waiting_request(&mut self, pass: &str, now: i64) -> Result<bool> {
        let tx = self.write()?;
        let open = read_pass(&tx, pass)?;
        if open.ended.is_some() || open.paused != Some(PauseReason::WaitingInput) {
            return Ok(false);
        }
        let current = read_mission(&tx, &open.mission)?;
        if current.status != Status::Paused {
            return Ok(false);
        }
        let pending: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM waiting_input_pending WHERE pass = ?1 AND awaiting_request = 1)",
            [pass],
            |r| r.get(0),
        )?;
        if !pending {
            return Ok(false);
        }
        set_status(&tx, &open.mission, Status::Running, now)?;
        tx.execute(
            "UPDATE pass SET paused = NULL, resumed = ?2, halt = 0 WHERE id = ?1",
            params![pass, now],
        )?;
        clear_waiting_request(&tx, pass)?;
        tx.commit()?;
        Ok(true)
    }

    /// Resumes an open pass when `message` can be durably attached to its opening or owed turn,
    /// returning `(_, true)`. Returns `Err(Error::Conflict)` if the pass shares its conversation
    /// with another Mission currently at work. Returns `(_, false)` without unpausing (while
    /// clearing any pending `halt` so a late interrupt cannot cancel the queued prompt) when the
    /// latest stop already has a sent turn, so the caller delivers `message` as an idempotent
    /// prompt before committing the resume.
    pub fn resume_with_message(
        &mut self,
        pass: &str,
        session: Option<&str>,
        stop: Option<&str>,
        message: &str,
        now: i64,
    ) -> Result<(Mission, bool)> {
        let tx = self.write()?;
        let open = read_open_pass(&tx, pass)?;
        let has_sent: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM turn WHERE pass = ?1 AND sent IS NOT NULL)",
            [pass],
            |r| r.get(0),
        )?;
        let at_work: bool = tx.query_row(
            &format!("SELECT {AT_WORK} FROM pass WHERE id = ?1"),
            [pass],
            |r| r.get(0),
        )?;
        if has_sent && !at_work {
            return Err(Error::Conflict(
                "Conversation is currently busy with another Mission".into(),
            ));
        }
        let delivered = if !has_sent {
            tx.execute(
                "UPDATE pass SET note = CASE WHEN note IS NULL OR note = '' THEN ?2 ELSE note || char(10) || char(10) || ?2 END WHERE id = ?1",
                params![pass, message],
            )?;
            tx.execute(
                "UPDATE turn SET text = text || char(10) || char(10) || ?2 WHERE pass = ?1 AND sent IS NULL",
                params![pass, message],
            )?;
            true
        } else if let (Some(session), Some(stop)) = (session, stop) {
            match find_turn(&tx, pass, stop)? {
                None => {
                    let owed = Owed {
                        session,
                        stop,
                        text: message,
                        failures: 0,
                    };
                    save_turn(&tx, pass, &owed, true, now)?;
                    true
                }
                Some(existing) if existing.sent.is_none() => {
                    let (text, had_edits) = turn_text(&tx, &open.mission, message, true)?;
                    tx.execute(
                        "UPDATE turn SET text = ?2, prepared = ?3, failures = 0 WHERE message = ?1 AND sent IS NULL",
                        params![message_id(pass, stop), text.as_ref(), now],
                    )?;
                    if had_edits {
                        clear_step_edits(&tx, &open.mission)?;
                    }
                    true
                }
                Some(_) => false,
            }
        } else {
            false
        };
        if delivered {
            set_status(&tx, &open.mission, Status::Running, now)?;
            clear_waiting_request(&tx, pass)?;
            tx.execute(
                "UPDATE pass SET paused = NULL, resumed = ?2, halt = 0 WHERE id = ?1",
                params![pass, now],
            )?;
        } else {
            let current = read_mission(&tx, &open.mission)?;
            if let Some(target) = session.or(current.session.as_deref()) {
                tx.execute(
                    "UPDATE pass SET halt = 0 WHERE halt AND (id = ?1 OR mission IN (SELECT id FROM mission WHERE session = ?2))",
                    params![pass, target],
                )?;
            }
        }
        let mission = read_mission(&tx, &open.mission)?;
        tx.commit()?;
        Ok((mission, delivered))
    }

    /// Returns the current `(paused, paused_at)` stamp of an open pass, if still open.
    pub fn pass_pause_stamp(
        &self,
        pass: &str,
    ) -> Result<Option<(Option<PauseReason>, Option<i64>)>> {
        Ok(self
            .db
            .query_row(
                "SELECT paused, paused_at FROM pass WHERE id = ?1 AND ended IS NULL",
                [pass],
                |r| Ok((untag_option(r, 0)?, r.get(1)?)),
            )
            .optional()?)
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

pub(super) fn set_status(db: &Connection, mission: &str, status: Status, now: i64) -> Result<()> {
    db.execute(
        "UPDATE mission SET status = ?2, updated = ?3 WHERE id = ?1",
        params![mission, tag(&status)?, now],
    )?;
    Ok(())
}

pub(super) fn new_id(db: &Connection, prefix: &str) -> Result<String> {
    Ok(db.query_row(
        "SELECT ?1 || '_' || lower(hex(randomblob(12)))",
        [prefix],
        |r| r.get(0),
    )?)
}
