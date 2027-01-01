//! Side tables for form profile choices, pending coordinator syncs, and frozen per-attempt task profiles.
use super::{Result, Store, read_mission, rows::json};
use crate::choices::{CoordinatorSync, ProfileChoices};
use crate::model::{Execution, Model};
use crate::turn::session_id;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS mission_profile_choices (
  mission TEXT PRIMARY KEY REFERENCES mission(id) ON DELETE CASCADE,
  choices TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS coordinator_sync (
  mission TEXT PRIMARY KEY REFERENCES mission(id) ON DELETE CASCADE,
  session TEXT NOT NULL,
  agent TEXT,
  model TEXT,
  generation INTEGER NOT NULL DEFAULT 1
) STRICT;
CREATE TABLE IF NOT EXISTS attempt_profile (
  attempt INTEGER PRIMARY KEY REFERENCES attempt(id) ON DELETE CASCADE,
  profile TEXT NOT NULL
) STRICT;
";

pub(super) fn ensure_tables(db: &Connection) -> Result<()> {
    db.execute_batch(SCHEMA)?;
    Ok(())
}

pub(super) fn read_choices(db: &Connection, mission: &str) -> Result<Option<ProfileChoices>> {
    db.query_row(
        "SELECT choices FROM mission_profile_choices WHERE mission = ?1",
        [mission],
        |r| json(r, 0),
    )
    .optional()
    .map_err(Into::into)
}

pub(super) fn save_choices(
    db: &Connection,
    mission: &str,
    choices: Option<&ProfileChoices>,
) -> Result<()> {
    let before: Option<String> = db
        .query_row(
            "SELECT choices FROM mission_profile_choices WHERE mission = ?1",
            [mission],
            |r| r.get(0),
        )
        .optional()?;
    let after = choices.map(serde_json::to_string).transpose()?;
    if before == after {
        return Ok(());
    }
    match after {
        Some(raw) => {
            db.execute(
                "INSERT OR REPLACE INTO mission_profile_choices (mission, choices) VALUES (?1, ?2)",
                params![mission, raw],
            )?;
        }
        None => {
            db.execute(
                "DELETE FROM mission_profile_choices WHERE mission = ?1",
                [mission],
            )?;
        }
    }
    Ok(())
}

/// True only when the conversation was created for this Mission and no other Mission references it.
pub(super) fn dedicated_session(db: &Connection, mission: &str) -> Result<bool> {
    let Some(session) = read_mission(db, mission)?.session else {
        return Ok(false);
    };
    let shared: i64 = db.query_row(
        "SELECT count(*) FROM mission WHERE session = ?1 AND id != ?2",
        params![session, mission],
        |r| r.get(0),
    )?;
    if shared > 0 {
        return Ok(false);
    }
    let mut statement = db.prepare("SELECT id FROM pass WHERE mission = ?1")?;
    let passes = statement.query_map([mission], |r| r.get::<_, String>(0))?;
    for pass in passes {
        if session_id(&pass?) == session {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn queue_coordinator_sync(db: &Connection, mission: &str) -> Result<()> {
    let record = read_mission(db, mission)?;
    let dedicated = dedicated_session(db, mission)?;
    let coordinator = &record.profiles.coordinator;
    if !dedicated || coordinator.is_empty() {
        db.execute("DELETE FROM coordinator_sync WHERE mission = ?1", [mission])?;
        return Ok(());
    }
    let session = record.session.as_deref().unwrap_or_default();
    let model = coordinator
        .model
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    db.execute(
        "INSERT INTO coordinator_sync (mission, session, agent, model, generation)
         VALUES (?1, ?2, ?3, ?4, 1)
         ON CONFLICT(mission) DO UPDATE SET
           session = excluded.session,
           agent = excluded.agent,
           model = excluded.model,
           generation = coordinator_sync.generation + 1",
        params![mission, session, coordinator.agent, model],
    )?;
    Ok(())
}

/// Removes pending coordinator sync rows without bumping `mission.revision` (same background rule as `pass.halt`).
pub(super) fn clear_sync(db: &Connection, mission: &str, generation: Option<i64>) -> Result<()> {
    match generation {
        Some(generation) => db.execute(
            "DELETE FROM coordinator_sync WHERE mission = ?1 AND generation = ?2",
            params![mission, generation],
        )?,
        None => db.execute("DELETE FROM coordinator_sync WHERE mission = ?1", [mission])?,
    };
    Ok(())
}

fn read_sync_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<CoordinatorSync> {
    let model: Option<Model> = match r.get::<_, Option<String>>(3)? {
        Some(_) => Some(json(r, 3)?),
        None => None,
    };
    Ok(CoordinatorSync {
        mission: r.get(0)?,
        session: r.get(1)?,
        agent: r.get(2)?,
        model,
        generation: r.get(4)?,
    })
}

pub(super) fn read_sync(db: &Connection, mission: &str) -> Result<Option<CoordinatorSync>> {
    db.query_row(
        "SELECT mission, session, agent, model, generation FROM coordinator_sync WHERE mission = ?1",
        [mission],
        read_sync_row,
    )
    .optional()
    .map_err(Into::into)
}

pub(super) fn list_syncs(db: &Connection) -> Result<Vec<CoordinatorSync>> {
    let mut statement = db.prepare(
        "SELECT mission, session, agent, model, generation FROM coordinator_sync ORDER BY mission",
    )?;
    let rows = statement.query_map([], read_sync_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn save_attempt_profile(
    db: &Connection,
    attempt_id: i64,
    profile: &Execution,
) -> Result<()> {
    // Store `{}` even when empty so `None` stays reserved for attempts created before this table existed.
    db.execute(
        "INSERT OR IGNORE INTO attempt_profile (attempt, profile) VALUES (?1, ?2)",
        params![attempt_id, serde_json::to_string(profile)?],
    )?;
    Ok(())
}

pub(super) fn read_attempt_profile(db: &Connection, attempt_id: i64) -> Result<Option<Execution>> {
    db.query_row(
        "SELECT profile FROM attempt_profile WHERE attempt = ?1",
        [attempt_id],
        |r| json(r, 0),
    )
    .optional()
    .map_err(Into::into)
}

pub(super) fn read_attempt_profiles(
    db: &Connection,
    mission: &str,
) -> Result<HashMap<i64, Execution>> {
    let mut statement = db.prepare(
        "SELECT ap.attempt, ap.profile FROM attempt_profile ap
         JOIN attempt a ON a.id = ap.attempt
         JOIN pass p ON p.id = a.pass
         WHERE p.mission = ?1",
    )?;
    let rows = statement.query_map([mission], |r| Ok((r.get(0)?, json(r, 1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

impl Store {
    pub fn profile_choices(&self, mission: &str) -> Result<Option<ProfileChoices>> {
        read_choices(&self.db, mission)
    }

    pub fn dedicated_session(&self, mission: &str) -> Result<bool> {
        dedicated_session(&self.db, mission)
    }

    pub fn coordinator_sync(&self, mission: &str) -> Result<Option<CoordinatorSync>> {
        read_sync(&self.db, mission)
    }

    pub fn coordinator_syncs(&self) -> Result<Vec<CoordinatorSync>> {
        list_syncs(&self.db)
    }

    pub fn clear_coordinator_sync(&mut self, mission: &str, generation: i64) -> Result<()> {
        clear_sync(&self.db, mission, Some(generation))
    }

    pub fn attempt_profile(&self, attempt_id: i64) -> Result<Option<Execution>> {
        read_attempt_profile(&self.db, attempt_id)
    }

    pub(crate) fn attempt_profiles(&self, mission: &str) -> Result<HashMap<i64, Execution>> {
        read_attempt_profiles(&self.db, mission)
    }
}
