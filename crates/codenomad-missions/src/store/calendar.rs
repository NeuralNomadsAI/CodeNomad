//! The rules that launch a Mission by themselves, and what each due rule did.
use super::{Error, Result, Store, json, launch, read_mission, set_status, tag, untag_option};
use crate::calendar::{Rule, RuleKind, When};
use crate::model::*;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

/// A rule and where it stands.
#[derive(Clone, Debug, PartialEq)]
pub struct Scheduled {
    pub id: i64,
    pub mission: String,
    pub rule: Rule,
    /// The next launch. None once no launch remains.
    pub due: Option<i64>,
    /// What its conditions showed at the last look, in their order.
    pub seen: Vec<Value>,
    pub ticks: i64,
    pub last: Option<i64>,
    pub outcome: Option<TickOutcome>,
    pub pass: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TickOutcome {
    /// It launched the Mission.
    Fired,
    /// No condition changed.
    Waiting,
    /// The Mission was already running.
    Skipped,
    /// Its conditions could not be read.
    Unread,
}

/// What the conditions of a due rule show now.
#[derive(Clone, Debug, PartialEq)]
pub enum Look {
    /// `event` tells the coordinator what changed. None without conditions.
    Changed {
        seen: Vec<Value>,
        event: Option<String>,
    },
    Unchanged {
        seen: Vec<Value>,
    },
    Unread,
}

impl Scheduled {
    /// Its name for the application, among all Missions.
    pub fn automation(&self) -> String {
        format!("aut_{}", self.id)
    }
}

impl Store {
    pub fn calendar(&self, mission: &str) -> Result<Vec<Scheduled>> {
        read(&self.db, mission)
    }

    /// Rules to look at now, the oldest first.
    pub fn due(&self, now: i64) -> Result<Vec<(Mission, Scheduled)>> {
        let mut statement = self.db.prepare(&format!(
            "{RULE} WHERE due <= ?1 AND mission IN (SELECT id FROM mission WHERE status IN (?2, ?3)) ORDER BY due, id"
        ))?;
        let active = params![now, tag(&Status::Idle)?, tag(&Status::Running)?];
        let rules = statement
            .query_map(active, scheduled)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rules
            .into_iter()
            .map(|rule| Ok((read_mission(&self.db, &rule.mission)?, rule)))
            .collect()
    }

    /// Consumes a due rule and launches the Mission if it has to. None when the calendar changed since it was read.
    pub fn tick(&mut self, due: &Scheduled, look: Look, now: i64) -> Result<Option<TickOutcome>> {
        let tx = self.write()?;
        let find = format!("{RULE} WHERE id = ?1");
        let current = tx.query_row(&find, [due.id], scheduled).optional()?;
        let current = current.filter(|current| current.due == due.due && current.rule == due.rule);
        let (Some(current), Some(at)) = (current, due.due) else {
            return Ok(None);
        };
        let status = read_mission(&tx, &current.mission)?.status;
        if !matches!(status, Status::Idle | Status::Running) {
            return Ok(None);
        }
        let mut pass = None;
        let (outcome, seen) = match look {
            // What changed is still news at the next look.
            _ if status == Status::Running => (TickOutcome::Skipped, None),
            Look::Unread => (TickOutcome::Unread, None),
            Look::Unchanged { seen } => (TickOutcome::Waiting, Some(seen)),
            Look::Changed { seen, event } => {
                let trigger = Trigger {
                    kind: "schedule".into(),
                    cause: Some(format!("{}@{at}", current.rule.id)),
                };
                match launch(
                    &tx,
                    &current.mission,
                    &trigger,
                    Some(note(&current.rule, event)),
                    true,
                    now,
                ) {
                    Ok(opened) => pass = opened,
                    // Another Mission runs in the same conversation.
                    Err(Error::Conflict(_)) => {}
                    Err(err) => return Err(err),
                }
                match pass {
                    Some(_) => (TickOutcome::Fired, Some(seen)),
                    None => (TickOutcome::Skipped, None),
                }
            }
        };
        tx.execute(
            "UPDATE rule SET due = ?2, seen = coalesce(?3, seen), ticks = ticks + 1, last = ?4, outcome = ?5,
               pass = coalesce(?6, pass)
             WHERE id = ?1",
            params![
                current.id,
                current.rule.trigger.following(at, now)?,
                seen.map(|seen| serde_json::to_string(&seen)).transpose()?,
                now,
                tag(&outcome)?,
                pass.map(|pass| pass.id)
            ],
        )?;
        if status == Status::Idle && outcome != TickOutcome::Fired && !alive(&tx, &current.mission)?
        {
            set_status(
                &tx,
                &current.mission,
                last_result(&tx, &current.mission)?,
                now,
            )?;
        }
        tx.commit()?;
        Ok(Some(outcome))
    }

    /// Suspends or resumes the calendar of a Mission that is not running.
    pub fn suspend(&mut self, mission: &str, suspended: bool, now: i64) -> Result<()> {
        let tx = self.write()?;
        hold(&tx, mission, suspended, now)?;
        tx.commit()?;
        Ok(())
    }
}

/// Text for the coordinator: what this launch is about.
fn note(rule: &Rule, event: Option<String>) -> String {
    let mut note = match (&rule.kind, &rule.prompt) {
        (RuleKind::Prompt, Some(prompt)) => prompt.clone(),
        _ => format!("Schedule \"{}\"", rule.name),
    };
    if let Some(event) = event {
        note += &format!("\nEvent: {event}");
    }
    note
}

/// Some launch remains.
pub(super) fn alive(db: &Connection, mission: &str) -> Result<bool> {
    let find = "SELECT EXISTS (SELECT 1 FROM rule WHERE mission = ?1 AND due IS NOT NULL)";
    Ok(db.query_row(find, [mission], |r| r.get(0))?)
}

/// Where a Mission stands once its calendar has nothing left to launch.
pub(super) fn last_result(db: &Connection, mission: &str) -> Result<Status> {
    let find = "SELECT outcome FROM pass WHERE mission = ?1 AND ended IS NOT NULL ORDER BY number DESC LIMIT 1";
    let last: Option<PassOutcome> = db
        .query_row(find, [mission], |r| untag_option(r, 0))
        .optional()?
        .flatten();
    Ok(match last {
        Some(PassOutcome::Completed) => Status::Completed,
        Some(PassOutcome::Stopped) => Status::Stopped,
        Some(PassOutcome::Failed) => Status::Failed,
        None => Status::Draft,
    })
}

pub(super) fn hold(db: &Connection, mission: &str, suspended: bool, now: i64) -> Result<()> {
    let status = read_mission(db, mission)?.status;
    let open = "SELECT EXISTS (SELECT 1 FROM pass WHERE mission = ?1 AND ended IS NULL)";
    if db.query_row(open, [mission], |r| r.get(0))? || !alive(db, mission)? {
        return Err(Error::Conflict(format!(
            "Mission {mission} has no calendar to suspend or resume"
        )));
    }
    if !suspended && status != Status::Idle {
        rearm(db, mission, now)?;
    }
    let status = if suspended {
        Status::Paused
    } else {
        Status::Idle
    };
    set_status(db, mission, status, now)
}

/// Skips the launches missed while the calendar was inactive. A single launch still happens, late.
pub(super) fn rearm(db: &Connection, mission: &str, now: i64) -> Result<()> {
    for rule in read(db, mission)? {
        if let Some(due) = rule.due.filter(|due| *due <= now)
            && let Some(next) = rule.rule.trigger.following(due, now)?
        {
            db.execute("UPDATE rule SET due = ?2 WHERE id = ?1", [rule.id, next])?;
        }
    }
    Ok(())
}

/// Replaces the calendar. A rule whose dates did not change keeps its next launch, and one whose conditions did not
/// change keeps what they showed.
pub(super) fn save(db: &Connection, mission: &str, rules: &[Rule], now: i64) -> Result<()> {
    let before = read(db, mission)?;
    let mut keys: HashSet<String> = rules.iter().map(|rule| rule.id.clone()).collect();
    if rules.iter().filter(|rule| !rule.id.is_empty()).count()
        != keys.iter().filter(|key| !key.is_empty()).count()
    {
        return Err(Error::Invalid("Two rules have the same ID".into()));
    }
    for (position, rule) in rules.iter().enumerate() {
        let mut rule = rule.clone();
        if rule.kind == RuleKind::Prompt
            && rule
                .prompt
                .as_ref()
                .is_none_or(|text| text.trim().is_empty())
        {
            return Err(Error::Invalid("A prompt rule needs its prompt".into()));
        }
        if rule.id.is_empty() {
            let mut free = (position..).map(|index| format!("sch_{index}"));
            rule.id = free
                .find(|key| keys.insert(key.clone()))
                .unwrap_or_default();
        }
        let old = before.iter().find(|old| old.rule.id == rule.id);
        let same_dates =
            old.filter(|old| old.rule.trigger == rule.trigger && old.rule.enabled == rule.enabled);
        let due = match same_dates {
            Some(old) => old.due,
            None if rule.enabled => Some(rule.trigger.first(now)?),
            None => None,
        };
        // A new single launch has no past.
        let history = old.filter(|old| {
            old.rule.trigger == rule.trigger || !matches!(rule.trigger, When::At { .. })
        });
        let seen = old.filter(|old| old.rule.conditions == rule.conditions);
        let seen = seen.map(|old| old.seen.as_slice()).unwrap_or_default();
        db.execute(
            "INSERT INTO rule (mission, key, position, spec, due, seen) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (mission, key) DO UPDATE SET position = ?3, spec = ?4, due = ?5, seen = ?6,
               ticks = iif(?7, ticks, 0), last = iif(?7, last, NULL), outcome = iif(?7, outcome, NULL),
               pass = iif(?7, pass, NULL)",
            params![
                mission,
                rule.id,
                position as i64,
                serde_json::to_string(&rule)?,
                due,
                serde_json::to_string(seen)?,
                history.is_some()
            ],
        )?;
    }
    for old in before.iter().filter(|old| !keys.contains(&old.rule.id)) {
        db.execute("DELETE FROM rule WHERE id = ?1", [old.id])?;
    }
    let open = "SELECT EXISTS (SELECT 1 FROM pass WHERE mission = ?1 AND ended IS NULL)";
    if db.query_row(open, [mission], |r| r.get(0))? {
        return Ok(());
    }
    let waiting = matches!(
        read_mission(db, mission)?.status,
        Status::Idle | Status::Paused
    );
    let launched_before = before.iter().any(|old| old.due.is_some());
    match (launched_before, alive(db, mission)?) {
        // Its first launch to come puts the Mission back to waiting.
        (false, true) if !waiting => set_status(db, mission, Status::Idle, now),
        // Without one, it is where its last pass left it.
        (true, false) if waiting => set_status(db, mission, last_result(db, mission)?, now),
        _ => Ok(()),
    }
}

const RULE: &str = "SELECT id, mission, spec, due, seen, ticks, last, outcome, pass FROM rule";

fn read(db: &Connection, mission: &str) -> Result<Vec<Scheduled>> {
    let mut statement = db.prepare(&format!("{RULE} WHERE mission = ?1 ORDER BY position"))?;
    let rules = statement.query_map([mission], scheduled)?;
    Ok(rules.collect::<rusqlite::Result<_>>()?)
}

fn scheduled(r: &Row<'_>) -> rusqlite::Result<Scheduled> {
    Ok(Scheduled {
        id: r.get(0)?,
        mission: r.get(1)?,
        rule: json(r, 2)?,
        due: r.get(3)?,
        seen: json(r, 4)?,
        ticks: r.get(5)?,
        last: r.get(6)?,
        outcome: untag_option(r, 7)?,
        pass: r.get(8)?,
    })
}
