//! Rows of the record, read back into the model.
use super::*;

pub(super) fn read_mission(db: &Connection, id: &str) -> Result<Mission> {
    db.query_row(
        "SELECT m.id, m.project, m.parent, m.title, m.objective, m.notes, m.playbook, m.session, m.status, m.plan, m.created, m.updated, m.profiles, m.directory, m.revision,
                coalesce(mm.unattended, 0)
         FROM mission m LEFT JOIN mission_mode mm ON mm.mission = m.id WHERE m.id = ?1",
        [id],
        |r| {
            Ok(Mission {
                id: r.get(0)?,
                project: r.get(1)?,
                parent: r.get(2)?,
                title: r.get(3)?,
                objective: r.get(4)?,
                notes: r.get(5)?,
                playbook: r.get(6)?,
                session: r.get(7)?,
                status: untag(r, 8)?,
                plan: r.get(9)?,
                created: r.get(10)?,
                updated: r.get(11)?,
                profiles: json(r, 12)?,
                directory: r.get(13)?,
                revision: r.get(14)?,
                unattended: r.get::<_, i64>(15)? != 0,
            })
        },
    )
    .optional()?
    .ok_or_else(|| Error::NotFound(format!("Mission {id}")))
}

pub(super) fn read_pass(db: &Connection, id: &str) -> Result<Pass> {
    db.query_row(
        "SELECT id, mission, number, trigger_kind, cause, started, ended, outcome, summary, paused, note, fresh
         FROM pass WHERE id = ?1",
        [id],
        |r| {
            Ok(Pass {
                id: r.get(0)?,
                mission: r.get(1)?,
                number: r.get(2)?,
                trigger: Trigger {
                    kind: r.get(3)?,
                    cause: r.get(4)?,
                },
                started: r.get(5)?,
                ended: r.get(6)?,
                outcome: untag_option(r, 7)?,
                summary: r.get(8)?,
                paused: untag_option(r, 9)?,
                note: r.get(10)?,
                fresh: r.get(11)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| Error::NotFound(format!("Pass {id}")))
}

pub(super) fn read_open_pass(db: &Connection, id: &str) -> Result<Pass> {
    let pass = read_pass(db, id)?;
    if pass.ended.is_some() {
        return Err(Error::Conflict(format!("Pass {id} already ended")));
    }
    Ok(pass)
}

/// New work needs an open pass of a Mission that is not paused.
pub(super) fn running_pass(db: &Connection, id: &str) -> Result<Pass> {
    let pass = read_open_pass(db, id)?;
    if read_mission(db, &pass.mission)?.status != Status::Running {
        return Err(Error::Conflict(format!("Pass {id} is not running")));
    }
    Ok(pass)
}

pub(super) fn read_attempt(db: &Connection, id: i64) -> Result<Attempt> {
    db.query_row(&format!("{ATTEMPT} WHERE id = ?1"), [id], attempt)
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("Attempt {id}")))
}

pub(super) fn attempt(r: &Row<'_>) -> rusqlite::Result<Attempt> {
    Ok(Attempt {
        id: r.get(0)?,
        pass: r.get(1)?,
        step: r.get(2)?,
        number: r.get(3)?,
        plan: r.get(4)?,
        session: r.get(5)?,
        effect: r.get(6)?,
        state: untag(r, 7)?,
        verdict: r.get(8)?,
        summary: r.get(9)?,
        evidence: json(r, 10)?,
        started: r.get(11)?,
        ended: r.get(12)?,
        artifact: match r.get::<_, Option<String>>(13)? {
            Some(_) => Some(json(r, 13)?),
            None => None,
        },
    })
}

pub(super) fn turn(r: &Row<'_>) -> rusqlite::Result<Turn> {
    Ok(Turn {
        message: r.get(0)?,
        pass: r.get(1)?,
        session: r.get(2)?,
        text: r.get(3)?,
        sent: r.get(4)?,
    })
}

/// Unit enum variants are stored as their bare serde name, readable in SQL.
pub(super) fn tag<T: Serialize>(value: &T) -> Result<String> {
    Ok(serde_json::to_string(value)?.trim_matches('"').to_owned())
}

fn untag<T: DeserializeOwned>(r: &Row<'_>, column: usize) -> rusqlite::Result<T> {
    serde_json::from_value(Value::String(r.get(column)?)).map_err(|e| invalid(column, e))
}

pub(super) fn untag_option<T: DeserializeOwned>(
    r: &Row<'_>,
    column: usize,
) -> rusqlite::Result<Option<T>> {
    match r.get::<_, Option<String>>(column)? {
        Some(_) => untag(r, column).map(Some),
        None => Ok(None),
    }
}

pub(super) fn json<T: DeserializeOwned>(r: &Row<'_>, column: usize) -> rusqlite::Result<T> {
    serde_json::from_str(&r.get::<_, String>(column)?).map_err(|e| invalid(column, e))
}

fn invalid(column: usize, error: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(error))
}
