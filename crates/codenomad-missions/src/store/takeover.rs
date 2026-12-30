//! Takes over the Missions of the plugin, once. Their documents stay where they are.
use super::{Error, Result, Store, calendar, new_id, set_status, tag};
use crate::calendar::{Rule, When};
use crate::model::*;
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::iter::successors;

/// An agent at work learns it when its Mission goes on.
const MOVED: &str = "It was already at work, and your Mission tools changed: use tools.missions, the earlier tools.mission are gone. The switch interrupted your subagents and closed any question you had asked: check what each running step really did, report it, then start again what is not done, and ask again what you still need to know.";

/// What the record keeps of a plugin document.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    id: String,
    #[serde(rename = "projectID")]
    project: String,
    project_canonical: String,
    #[serde(rename = "parentID")]
    parent: Option<String>,
    title: String,
    objective: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    template: Option<String>,
    status: Status,
    #[serde(default)]
    profiles: Profiles,
    #[serde(rename = "sessionID")]
    session: Option<String>,
    nodes: Vec<Node>,
    schedules: Vec<Value>,
    /// The runs of the document are only the last ones.
    #[serde(default)]
    launches: usize,
    runs: Vec<Run>,
    reports: Vec<Report>,
    summary: Option<String>,
    revision: i64,
    created_at: i64,
    updated_at: i64,
    /// Single launches that wait for the Mission to be free, already marked as done in their rule.
    #[serde(default)]
    deferred_ticks: Vec<Deferred>,
    launch_limit: Option<i64>,
    launch_ends_at: Option<i64>,
    autonomy: Option<Autonomy>,
    /// Paused with the Mission it is a part of, not by itself.
    #[serde(skip)]
    with_parent: bool,
}

#[derive(Deserialize)]
struct Deferred {
    #[serde(rename = "scheduleID")]
    schedule: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Autonomy {
    token_budget: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    key: String,
    title: String,
    brief: String,
    role: Option<String>,
    status: String,
    blocked_by: Vec<String>,
    #[serde(rename = "childMissionID")]
    child: Option<String>,
    #[serde(rename = "sessionID")]
    session: Option<String>,
    summary: Option<String>,
    created_at: i64,
    updated_at: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Run {
    id: String,
    trigger: String,
    #[serde(rename = "scheduleID")]
    schedule: Option<String>,
    #[serde(default)]
    shell: bool,
    status: String,
    started_at: i64,
    ended_at: Option<i64>,
    summary: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    node_key: Option<String>,
    #[serde(default)]
    evidence: Value,
    artifact: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tick {
    kind: String,
    #[serde(rename = "oneShotDueAt")]
    due: Option<i64>,
    last_tick_at: Option<i64>,
    last_outcome: Option<String>,
    #[serde(rename = "lastRunID")]
    run: Option<String>,
}

impl Document {
    fn passes(&self) -> impl DoubleEndedIterator<Item = &Run> {
        let launched = |run: &&Run| run.status != "skipped" && !run.shell;
        self.runs.iter().filter(launched)
    }

    /// The run under way. Anything else still marked as running was abandoned.
    fn open(&self) -> Option<&Run> {
        let active = matches!(self.status, Status::Running | Status::Paused);
        self.passes()
            .rev()
            .find(|run| active && run.status == "running")
    }

    /// The limits its user set in the plugin, which this engine does not apply.
    fn limits(&self) -> Option<String> {
        let ends = self
            .launch_ends_at
            .and_then(|at| jiff::Timestamp::from_millisecond(at).ok());
        let tokens = self.autonomy.as_ref().and_then(|state| state.token_budget);
        let limits = [
            self.launch_limit
                .map(|count| format!("{count} launches, {} done", self.launches)),
            ends.map(|at| format!("no launch after {at}")),
            tokens.map(|count| format!("{count} tokens per launch")),
        ];
        let limits: Vec<_> = limits.into_iter().flatten().collect();
        (!limits.is_empty()).then(|| limits.join("; "))
    }
}

/// The plugin pauses a whole tree, so resuming the first one has to resume the parts it had launched.
fn pause_with_parent(documents: &mut [Document]) {
    let paused = |doc: &&Document| doc.status == Status::Paused && doc.open().is_some();
    let nodes = documents.iter().filter(paused).flat_map(|doc| &doc.nodes);
    let launched = nodes.filter(|node| node.status == "running");
    let launched: HashSet<String> = launched.filter_map(|node| node.child.clone()).collect();
    for doc in documents {
        doc.with_parent = paused(&&*doc) && launched.contains(&doc.id);
    }
}

/// The user decides whether a limited Mission goes on without its limit. Until then its parts do not work either.
fn hold_limited(documents: &mut [Document]) {
    let limited = documents.iter().filter(|doc| doc.limits().is_some());
    let limited: HashSet<String> = limited.map(|doc| doc.id.clone()).collect();
    let parents = documents
        .iter()
        .filter_map(|doc| Some((doc.id.clone(), doc.parent.clone()?)));
    let parents: HashMap<String, String> = parents.collect();
    for doc in documents {
        let own = limited.contains(&doc.id);
        let above = successors(parents.get(&doc.id), |id| parents.get(*id))
            .take(parents.len())
            .any(|id| limited.contains(id));
        if (own && doc.status == Status::Idle) || ((own || above) && doc.status == Status::Running)
        {
            doc.status = Status::Paused;
            doc.with_parent = !own;
        }
        if let Some(limits) = doc.limits() {
            let told = format!(
                "CodeNomad no longer applies the limits of this Mission ({limits}). Only start or resume it if it can go on without them.\n\n{}",
                doc.notes
            );
            doc.notes = told.trim_end().to_owned();
        }
    }
}

impl Store {
    /// The Missions among the rows of the plugin, and why the others stay there: one of them must not hold the rest.
    pub fn readable(rows: &[String]) -> Result<(Vec<Value>, Vec<String>)> {
        let mut trial = Self::in_memory()?;
        let (mut found, mut left) = (Vec::new(), Vec::new());
        for row in rows {
            match serde_json::from_str::<Value>(row) {
                // Its other rows are marks and counters.
                Ok(row) if row["version"] == 3 && row["nodes"].is_array() => found.push(row),
                Ok(_) => {}
                Err(err) => left.push(format!("a row cannot be read: {err}")),
            }
        }
        // The plugin copies a Mission out of the `global` project and keeps the original, which it no longer runs.
        found.sort_by_key(|doc| {
            (
                doc["projectID"] == "global",
                std::cmp::Reverse(doc["updatedAt"].as_i64()),
            )
        });
        let mut seen = HashSet::new();
        found.retain(|doc| {
            let id = doc["id"].as_str().unwrap_or_default().to_owned();
            // Even when it cannot be read, the original must not come back instead.
            if !seen.insert(id.clone()) {
                return false;
            }
            let taken = trial.try_document(doc);
            if let Err(err) = &taken {
                left.push(format!("Mission {id} cannot be read: {err}"));
            }
            taken.is_ok()
        });
        Ok((found, left))
    }

    fn try_document(&mut self, document: &Value) -> Result<()> {
        let document = Document::deserialize(document)?;
        let tx = self.write()?;
        save(&tx, &document, &HashMap::new(), 0)?;
        Ok(tx.commit()?)
    }

    /// All of them, or none, except those the record already has. The plugin paused them for this; `live` are those to
    /// set going again.
    pub fn take_over(
        &mut self,
        documents: &[Value],
        live: &HashSet<String>,
        now: i64,
    ) -> Result<usize> {
        let read = |document: &Value| -> Result<Document> {
            let id = document["id"].as_str().unwrap_or_default();
            let mut read = Document::deserialize(document)
                .map_err(|err| Error::Invalid(format!("Mission {id} cannot be read: {err}")))?;
            if live.contains(id) && read.status == Status::Paused {
                read.status = match read.open() {
                    Some(_) => Status::Running,
                    None => Status::Idle,
                };
            } else if !live.contains(id) && matches!(read.status, Status::Running | Status::Idle) {
                read.status = Status::Paused;
            }
            Ok(read)
        };
        let mut documents = documents.iter().map(read).collect::<Result<Vec<_>>>()?;
        let tx = self.write()?;
        let present = |id: &str| -> Result<bool> {
            let find = "SELECT EXISTS (SELECT 1 FROM mission WHERE id = ?1)";
            Ok(tx.query_row(find, [id], |r| r.get(0))?)
        };
        let mut added = Vec::new();
        for document in documents {
            if !present(&document.id)? {
                added.push(document);
            }
        }
        documents = added;
        pause_with_parent(&mut documents);
        hold_limited(&mut documents);
        let known: HashMap<_, _> = documents
            .iter()
            .map(|document| (document.id.as_str(), document))
            .collect();

        // A sub-Mission can come before its parent.
        tx.execute_batch("PRAGMA defer_foreign_keys=ON")?;
        for document in &documents {
            save(&tx, document, &known, now)
                .map_err(|err| Error::Invalid(format!("Mission {}: {err}", document.id)))?;
        }
        // The parent gets the result of what it launched.
        let added: Vec<_> = known.keys().collect();
        tx.execute(
            "UPDATE pass SET trigger_kind = 'parent', cause = CAST(launched.attempt AS TEXT)
             FROM (SELECT attempt.id AS attempt, step.spec ->> 'id' AS child FROM attempt
               JOIN pass ON pass.id = attempt.pass JOIN step ON step.mission = pass.mission AND step.key = attempt.step
               WHERE attempt.ended IS NULL AND step.spec ->> 'kind' = 'mission') AS launched
             WHERE pass.mission = launched.child AND pass.ended IS NULL
               AND pass.mission IN (SELECT value FROM json_each(?1))",
            [serde_json::to_string(&added)?],
        )?;
        tx.commit()?;
        Ok(documents.len())
    }
}

fn save(db: &Connection, doc: &Document, known: &HashMap<&str, &Document>, now: i64) -> Result<()> {
    let parent = doc.parent.as_deref().filter(|id| {
        known
            .get(id)
            .is_some_and(|parent| parent.project == doc.project)
    });
    let (playbook, profiles) = match doc
        .template
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        Some(template) => (template, doc.profiles.clone()),
        None => {
            let mut profiles = doc.profiles.clone();
            if let Some(allowed) = crate::playbook::role_ids("custom") {
                profiles
                    .roles
                    .retain(|role, _| allowed.contains(&role.as_str()));
            }
            ("custom", profiles)
        }
    };
    db.execute(
        "INSERT INTO mission (id, project, parent, title, objective, notes, playbook, profiles, directory, session, status, plan, revision, created, updated)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            doc.id, doc.project, parent, doc.title, doc.objective, doc.notes, playbook,
            serde_json::to_string(&profiles)?, doc.project_canonical, doc.session, tag(&doc.status)?,
            doc.nodes.len() as i64, doc.revision, doc.created_at, doc.updated_at
        ],
    )?;
    let passes = save_passes(db, doc)?;
    for (index, node) in doc.nodes.iter().enumerate() {
        let child = node.child.as_deref().and_then(|id| known.get(id));
        let step = Step {
            key: node.key.clone(),
            title: node.title.clone(),
            blocked_by: node.blocked_by.clone(),
            stage: None,
            round: 1,
            kind: match child {
                Some(child) => StepKind::Mission {
                    id: child.id.clone(),
                },
                None => StepKind::Task {
                    role: node.role.clone().unwrap_or_else(|| "specialist".into()),
                    brief: node.brief.clone(),
                },
            },
        };
        db.execute(
            "INSERT INTO step (mission, key, plan, spec, at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                doc.id,
                node.key,
                index as i64 + 1,
                serde_json::to_string(&step)?,
                node.created_at
            ],
        )?;
        save_result(db, doc, node, child.copied(), &passes)?;
    }
    save_calendar(db, doc, now)
}

/// Returns each pass and when it started, in order.
fn save_passes(db: &Connection, doc: &Document) -> Result<Vec<(String, i64)>> {
    let mut passes = Vec::new();
    let open = doc.open().map(|run| run.id.as_str());
    let paused = (doc.status == Status::Paused).then_some(match doc.with_parent {
        true => PauseReason::Parent,
        false => PauseReason::User,
    });
    let count = doc.passes().count();
    let earlier = doc.launches.saturating_sub(count);
    for (index, run) in doc.passes().enumerate() {
        // The document can have learned more since its last run ended.
        let summary = match index + 1 == count {
            true => doc.summary.as_ref().or(run.summary.as_ref()),
            false => run.summary.as_ref(),
        };
        let is_open = open == Some(run.id.as_str());
        let outcome = match run.status.as_str() {
            "completed" => PassOutcome::Completed,
            "failed" => PassOutcome::Failed,
            _ => PassOutcome::Stopped,
        };
        let kind = match run.trigger.as_str() {
            kind @ ("schedule" | "parent") => kind,
            _ => "manual",
        };
        let cause = run
            .schedule
            .as_ref()
            .map(|rule| format!("{rule}@{}", run.id));
        db.execute(
            "INSERT INTO pass (id, mission, number, trigger_kind, cause, started, ended, outcome, summary, paused, note)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                run.id, doc.id, (earlier + index + 1) as i64, kind, cause, run.started_at,
                (!is_open).then(|| run.ended_at.unwrap_or(doc.updated_at)),
                (!is_open).then(|| tag(&outcome)).transpose()?, summary,
                paused.filter(|_| is_open).map(|reason| tag(&reason)).transpose()?,
                is_open.then_some(MOVED)
            ],
        )?;
        passes.push((run.id.clone(), run.started_at));
    }
    // The oldest documents have results without a run.
    if passes.is_empty() && doc.nodes.iter().any(|node| state(&node.status).is_some()) {
        let id = new_id(db, "run")?;
        let outcome = match doc.status {
            Status::Completed => PassOutcome::Completed,
            Status::Failed => PassOutcome::Failed,
            _ => PassOutcome::Stopped,
        };
        db.execute(
            "INSERT INTO pass (id, mission, number, trigger_kind, started, ended, outcome, summary)
             VALUES (?1, ?2, 1, 'manual', ?3, ?4, ?5, ?6)",
            params![
                id,
                doc.id,
                doc.created_at,
                doc.updated_at,
                tag(&outcome)?,
                doc.summary
            ],
        )?;
        passes.push((id, doc.created_at));
    }
    Ok(passes)
}

fn state(status: &str) -> Option<AttemptState> {
    match status {
        "running" => Some(AttemptState::Running),
        "completed" => Some(AttemptState::Succeeded),
        "failed" | "blocked" => Some(AttemptState::Failed),
        "cancelled" => Some(AttemptState::Cancelled),
        _ => None,
    }
}

/// The document only tells how each step ended last.
fn save_result(
    db: &Connection,
    doc: &Document,
    node: &Node,
    child: Option<&Document>,
    passes: &[(String, i64)],
) -> Result<()> {
    let Some(mut state) = state(&node.status) else {
        return Ok(());
    };
    if state == AttemptState::Running {
        match child {
            // It waits for its own calendar, or never started.
            Some(child) if child.open().is_none() => return Ok(()),
            _ if doc.open().is_none() => state = AttemptState::Cancelled,
            _ => {}
        }
    }
    let during = passes
        .iter()
        .rev()
        .find(|(_, started)| *started <= node.updated_at);
    let during = match state {
        AttemptState::Running => passes
            .iter()
            .find(|(id, _)| doc.open().is_some_and(|run| run.id == *id)),
        _ => during.or(passes.first()),
    };
    let Some((pass, _)) = during else {
        return Ok(());
    };
    let report = doc
        .reports
        .iter()
        .rfind(|report| report.node_key.as_ref() == Some(&node.key));
    db.execute(
        "INSERT INTO attempt (pass, step, number, plan, session, state, verdict, summary, evidence, artifact, started, ended)
         VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            pass, node.key, doc.nodes.len() as i64, node.session, tag(&state)?,
            (node.status == "blocked").then_some("blocked"), node.summary,
            report.map_or(Value::Null, |report| report.evidence.clone()).to_string(),
            report.and_then(|report| report.artifact.as_ref()).map(Value::to_string),
            node.created_at, state.is_final().then_some(node.updated_at)
        ],
    )?;
    Ok(())
}

/// Conditions start from what they show at the first look: the plugin remembers it in another form.
fn save_calendar(db: &Connection, doc: &Document, now: i64) -> Result<()> {
    for (position, schedule) in doc.schedules.iter().enumerate() {
        let tick = Tick::deserialize(schedule)?;
        // Commands are not launches of a Mission.
        if tick.kind == "shell" {
            continue;
        }
        let mut rule = Rule::deserialize(schedule)?;
        let deferred = doc.deferred_ticks.iter().any(|t| t.schedule == rule.id);
        if deferred {
            // They held when its time came.
            rule.conditions.clear();
        }
        let due = match &rule.trigger {
            _ if !rule.enabled => Ok(None),
            When::At { .. } if deferred => Ok(tick.due.or(tick.last_tick_at)),
            When::At { .. } if tick.last_tick_at.is_some() => Ok(None),
            // Missed, it still happens, late.
            When::At { .. } => match tick.due {
                None => rule.trigger.date(doc.updated_at),
                due => Ok(due),
            },
            trigger => trigger.first(now).map(Some),
        };
        // One date that cannot be read must not hold every Mission: the calendar shows this rule off.
        let due = due.unwrap_or_else(|_| {
            rule.enabled = false;
            None
        });
        let outcome = tick.last_outcome.map(|outcome| match outcome.as_str() {
            "failed" => "skipped".to_owned(),
            _ => outcome,
        });
        db.execute(
            "INSERT INTO rule (mission, key, position, spec, due, seen, ticks, last, outcome, pass)
             VALUES (?1, ?2, ?3, ?4, ?5, '[]', ?6, ?7, ?8, ?9)",
            params![
                doc.id,
                rule.id,
                position as i64,
                serde_json::to_string(&rule)?,
                due,
                doc.passes()
                    .filter(|run| run.schedule.as_ref() == Some(&rule.id))
                    .count() as i64,
                tick.last_tick_at,
                tick.last_tick_at.and(outcome),
                tick.run
            ],
        )?;
    }
    let waits = matches!(doc.status, Status::Idle) || doc.open().is_none();
    if waits && matches!(doc.status, Status::Idle | Status::Paused | Status::Running) {
        let status = match calendar::alive(db, &doc.id)? {
            false => calendar::last_result(db, &doc.id)?,
            true if doc.status == Status::Paused => Status::Paused,
            true => Status::Idle,
        };
        set_status(db, &doc.id, status, doc.updated_at)?;
    }
    Ok(())
}
