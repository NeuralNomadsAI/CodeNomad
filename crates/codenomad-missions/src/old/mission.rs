//! One Mission of 1.x, from its document, its journal and its calendar.
use super::{Calendar, Journal, Project, count, digest, launches, list, number, object, text};
use crate::model::Profiles;
use crate::playbook::{check, has_role};
use serde::Deserialize;
use serde_json::{Value, json};

const PLAYBOOKS: [&str; 5] = ["custom", "debug", "wayfinder", "delivery", "compare"];

pub(super) struct Candidate {
    pub doc: Value,
    pub prepared_by: Option<String>,
    pub calendar: bool,
    settled: usize,
}

impl Candidate {
    /// Which of two that describe the same work to keep.
    pub fn rank(&self) -> (bool, bool, usize, Option<i64>, Option<i64>) {
        let scheduled = self.doc["schedules"]
            .as_array()
            .is_some_and(|rules| !rules.is_empty());
        let revision = self.doc["revision"].as_i64();
        (
            self.calendar,
            scheduled,
            self.settled,
            revision,
            self.doc["updatedAt"].as_i64(),
        )
    }
}

pub(super) fn candidate(
    project: &Project,
    id: &str,
    journal: Option<&Journal>,
    calendar: Option<&Calendar>,
    slot: Option<&Value>,
    now: i64,
) -> Candidate {
    let (none, blank) = (Value::Null, Journal::default());
    let raw = project.documents.get(id).unwrap_or(&none);
    let journal = journal.unwrap_or(&blank);
    let (saved, args) = (
        &raw["configuration"],
        calendar.map_or(&none, |calendar| calendar.args),
    );
    let slot = slot.unwrap_or(&none);
    let first = |name: &str, last: &Option<String>| {
        let own = text(&args[name]).or_else(|| text(&saved[name]));
        own.map(str::to_owned).or_else(|| last.clone())
    };
    let objective = first("objective", &journal.objective);
    let title = first("title", &journal.title)
        .or_else(|| objective.as_deref().map(shortened))
        .unwrap_or_else(|| id.to_owned());
    // The user can have emptied them since.
    let notes = match saved["notes"].as_str() {
        Some(saved) => text(&args["notes"]).unwrap_or(saved).to_owned(),
        None => first("notes", &journal.notes).unwrap_or_default(),
    };
    let playbook = [&args["template"], &saved["template"], &journal.playbook];
    let playbook = playbook
        .into_iter()
        .find(|name| !name.is_null())
        .and_then(Value::as_str);
    let playbook = playbook
        .filter(|name| PLAYBOOKS.contains(name))
        .unwrap_or("custom");
    let profiles = [&args["profiles"], &saved["profiles"], &journal.profiles];
    let profiles = profiles
        .into_iter()
        .find(|given| given.is_object())
        .and_then(|given| fitting(given, playbook));

    let (once, waiting) = (&raw["oneTime"], &raw["pending"]);
    let admitted = count(&once["firstPlay"]["admittedAt"]);
    // Before it is admitted, a launch is only a reservation.
    let pending = number(&waiting["admittedAt"]);
    let session = text(&waiting["coordinatorSessionID"])
        .or_else(|| text(&once["coordinatorSessionID"]))
        .or(journal.session.as_deref())
        .or_else(|| text(&saved["coordinatorSessionID"]))
        .or_else(|| text(&slot["coordinatorSessionID"]))
        .or_else(|| text(&args["coordinatorSessionID"]));

    let limits = Limits::read(raw, calendar.is_some());
    let exhausted = limits.exhausted(raw, now);
    let state = raw["state"].as_str().unwrap_or_default();
    let enabled = !matches!(state, "stopped" | "finished") && !exhausted && !limits.unanchored;
    let paused = calendar.is_some_and(|calendar| {
        calendar
            .schedules
            .iter()
            .all(|rule| rule["enabled"] != true)
    });
    let own = match calendar {
        // The Mission is paused, not its rules: they go on when it resumes.
        Some(calendar) if paused => {
            let mut rules = calendar.schedules.clone();
            rules
                .iter_mut()
                .for_each(|rule| rule["enabled"] = json!(true));
            Some(rules)
        }
        Some(calendar) => Some(calendar.schedules.clone()),
        None => launches::schedules(
            id,
            &title,
            &saved["launch"],
            enabled,
            number(&raw["oneShotAt"]),
        ),
    };
    let known = own.is_some();
    let schedules = own.unwrap_or_default();
    let active_rule = schedules.iter().any(|rule| rule["enabled"] == true);

    let (mut runs, not_started) = past_runs(id, raw, slot, calendar.is_some(), now);
    let mut active = pending.is_some() || (admitted.is_some() && known && schedules.is_empty());
    let status = if calendar.is_some() {
        let launch = &slot["launched"];
        let real = launch.is_object() && launch["placeholder"] != true;
        let at = number(&launch["at"]);
        let finished = journal
            .status
            .filter(|status| matches!(*status, "completed" | "failed"));
        let reopened = journal
            .reopened
            .is_some_and(|reopened| reopened > at.unwrap_or(0));
        let settled = match journal.control {
            Some("stopped") => Some(finished.unwrap_or("stopped")),
            _ if reopened => None,
            _ => text(&launch["outcome"]).or(finished),
        };
        if let (Some(settled), Some(at), true) = (settled, at, real && launch["missionID"] == id) {
            let told = list(&slot["history"])
                .any(|run| run["missionID"] == id && run["at"] == launch["at"]);
            if !told {
                runs.push(calendar_run(id, runs.len(), at, Some(settled)));
            }
        }
        // The launch can be recorded before its Mission really started.
        let started = once.get("firstPlay").is_none() || admitted.is_some();
        let held = matches!(journal.control, Some("paused" | "stopped"));
        active = settled.is_none()
            && (pending.is_some() || (real && started && state == "running" && !held));
        if paused {
            "paused"
        } else if active {
            "running"
        } else {
            "idle"
        }
    } else if (!matches!(raw["blocked"], Value::Null | Value::Bool(false)) || limits.unanchored)
        && !schedules.is_empty()
        && state != "stopped"
        && journal.control != Some("stopped")
    {
        "paused"
    } else if let Some(ended @ ("completed" | "failed")) = journal.status {
        active = false;
        match (active_rule && ended == "completed", state) {
            (true, "paused") => "paused",
            (true, _) => "idle",
            _ => ended,
        }
    } else if journal.control == Some("stopped") || state == "stopped" {
        "stopped"
    } else if journal.control == Some("paused") || state == "paused" {
        "paused"
    } else if pending.is_some() {
        "running"
    } else if state == "finished" || (exhausted && !schedules.is_empty()) {
        "completed"
    } else if !known {
        "draft"
    } else if !schedules.is_empty() {
        "idle"
    } else {
        journal.status.unwrap_or(if state == "running" {
            "running"
        } else {
            "draft"
        })
    };

    let settled = runs.len();
    let created = number(&raw["createdAt"])
        .into_iter()
        .chain(journal.created)
        .min()
        .unwrap_or(now);
    let updated = [
        Some(created),
        journal.updated,
        number(&raw["firstPlayedAt"]),
    ]
    .into_iter()
    .max()
    .flatten();
    if status == "running" || (status == "paused" && active) {
        let launched =
            pending.or_else(|| number(&slot["launched"]["at"]).filter(|_| calendar.is_some()));
        let by_itself = calendar.is_some() || pending.is_some();
        runs.push(json!({
            "id": format!("run_{}", digest(&format!("{id}\0active"), 16)), "status": "running",
            "trigger": if by_itself { "schedule" } else { "manual" }, "startedAt": launched.or(admitted).or(updated),
        }));
    }
    let counted = if slot.is_object() {
        &slot["launches"]
    } else {
        &raw["launchedCount"]
    };
    let launches = count(counted)
        .unwrap_or(0)
        .max(runs.len().saturating_sub(not_started) as i64);
    let doc = object(json!({
        "version": 3, "id": id, "projectID": project.id, "projectCanonical": project.home,
        "title": title, "objective": objective.unwrap_or_else(|| title.clone()),
        "notes": notes, "template": playbook, "profiles": profiles, "status": status,
        "sessionID": session, "nodes": journal.tasks, "launches": launches, "launchLimit": limits.count.filter(|_| limits.repeats),
        "launchEndsAt": limits.end.filter(|_| limits.repeats), "schedules": schedules, "runs": runs, "reports": journal.reports,
        "summary": journal.summary, "revision": number(&raw["revision"]).unwrap_or(1).max(1),
        "createdAt": created, "updatedAt": updated,
    }));
    Candidate {
        doc,
        prepared_by: journal.prepared_by.clone(),
        calendar: calendar.is_some(),
        settled,
    }
}

/// How often and until when its policy let it launch.
struct Limits {
    count: Option<i64>,
    end: Option<i64>,
    single: bool,
    /// The application only showed them for a Mission that launches again and again.
    repeats: bool,
    /// It ends some time after a first launch that nothing tells.
    unanchored: bool,
}

impl Limits {
    fn read(raw: &Value, calendar: bool) -> Self {
        let policy = &raw["configuration"]["launch"];
        let (ends, timing) = (
            &policy["ends"],
            policy["timing"]["kind"].as_str().unwrap_or_default(),
        );
        let repeats = !calendar && matches!(timing, "cron" | "every" | "multi");
        let (after, saved) = (count(&ends["afterMs"]), count(&raw["slotEndsAt"]));
        let relative = count(&raw["firstPlayedAt"])
            .zip(after)
            .and_then(|(first, after)| first.checked_add(after));
        let end = [saved, count(&ends["at"]), relative]
            .into_iter()
            .flatten()
            .min();
        Self {
            count: count(&ends["maxLaunches"]),
            end,
            repeats,
            single: matches!(timing, "in" | "at"),
            unanchored: repeats && after.is_some() && relative.is_none() && saved.is_none(),
        }
    }

    fn exhausted(&self, raw: &Value, now: i64) -> bool {
        let done = number(&raw["launchedCount"]).unwrap_or(0);
        let limit = if self.single { Some(1) } else { self.count };
        self.end.is_some_and(|end| end <= now) || limit.is_some_and(|limit| done >= limit)
    }
}

fn past_runs(id: &str, raw: &Value, slot: &Value, calendar: bool, now: i64) -> (Vec<Value>, usize) {
    if raw["history"].is_array() && (!calendar || !slot["history"].is_array()) {
        let past: Vec<&Value> = list(&raw["history"])
            .filter(|run| run.is_object())
            .collect();
        let skipped = |run: &&&Value| {
            run.get("admittedAt") == Some(&Value::Null) || run["reason"] == "not-started"
        };
        let runs = past.iter().enumerate().map(|(index, run)| {
            let created = number(&run["createdAt"]);
            let own = text(&run["id"]).map(str::to_owned);
            json!({
                "id": own.unwrap_or_else(|| format!("run_{}", digest(&format!("{id}\0{index}"), 16))),
                "trigger": "schedule", "status": ended(run["outcome"].as_str()),
                "startedAt": created.or(number(&run["dueAt"])).unwrap_or(now),
                "endedAt": number(&run["settledAt"]).or(created).unwrap_or(now),
            })
        });
        return (runs.collect(), past.iter().filter(skipped).count());
    }
    let past = list(&slot["history"])
        .filter(|run| run.is_object())
        .enumerate();
    let runs = past.map(|(index, run)| {
        calendar_run(
            id,
            index,
            number(&run["at"]).unwrap_or(now),
            run["outcome"].as_str(),
        )
    });
    (runs.collect(), 0)
}

fn calendar_run(id: &str, index: usize, at: i64, outcome: Option<&str>) -> Value {
    json!({
        "id": format!("run_{}", digest(&format!("{id}\0cal\0{at}\0{index}"), 16)), "trigger": "schedule",
        "status": ended(outcome), "startedAt": at, "endedAt": at,
    })
}

fn ended(outcome: Option<&str>) -> &str {
    outcome
        .filter(|outcome| matches!(*outcome, "completed" | "failed"))
        .unwrap_or("stopped")
}

fn shortened(objective: &str) -> String {
    match objective.char_indices().nth(79) {
        Some((end, _)) => format!("{}…", objective[..end].trim_end()),
        None => objective.to_owned(),
    }
}

/// The agents and models it chose, as far as its playbook still has these roles.
fn fitting(given: &Value, playbook: &str) -> Option<Value> {
    let mut profiles = Profiles::deserialize(given).ok()?;
    profiles.roles.retain(|role, _| has_role(playbook, role));
    if check(playbook, &profiles).is_err() {
        profiles.roles.clear();
    }
    check(playbook, &profiles).ok()?;
    serde_json::to_value(profiles).ok()
}
