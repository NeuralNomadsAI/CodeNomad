//! What the events of one Mission add up to.
use super::{digest, list, number, text, texts};
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Journal {
    pub deleted: bool,
    pub title: Option<String>,
    pub objective: Option<String>,
    pub notes: Option<String>,
    pub playbook: Value,
    pub profiles: Value,
    pub session: Option<String>,
    pub prepared_by: Option<String>,
    pub status: Option<&'static str>,
    /// What the user last asked: "paused", "stopped" or "running".
    pub control: Option<&'static str>,
    pub reopened: Option<i64>,
    pub summary: Option<String>,
    pub created: Option<i64>,
    pub updated: Option<i64>,
    pub tasks: Vec<Value>,
    pub reports: Vec<Value>,
    retired: HashSet<String>,
}

impl Journal {
    pub fn replay(mission: &str, mut events: Vec<Value>) -> Self {
        events.sort_by_cached_key(|event| {
            (
                number(&event["createdAt"]).unwrap_or(0),
                event["id"].as_str().unwrap_or_default().to_owned(),
            )
        });
        let mut journal = Self::default();
        for event in &events {
            let at = number(&event["createdAt"]).unwrap_or(0);
            if at > 0 {
                journal.created = Some(journal.created.map_or(at, |first| first.min(at)));
                journal.updated = journal.updated.max(Some(at));
            }
            let kind = event["type"].as_str().unwrap_or_default();
            if kind == "mission.deleted" || number(&event["deletedAt"]).is_some() {
                journal.deleted = true;
                continue;
            }
            journal.apply(mission, kind, event, at);
        }
        journal.untangle();
        journal
    }

    fn apply(&mut self, mission: &str, kind: &str, event: &Value, at: i64) {
        let set = |field: &mut Option<String>, value: &Value| {
            if let Some(value) = text(value) {
                *field = Some(value.to_owned());
            }
        };
        match kind {
            "mission.created" | "mission.prepared" => {
                set(&mut self.title, &event["title"]);
                set(&mut self.objective, &event["objective"]);
                set(&mut self.notes, &event["notes"]);
                set(&mut self.session, &event["coordinator"]["sessionID"]);
                set(&mut self.prepared_by, &event["preparedBy"]["missionID"]);
                self.playbook = event["template"].clone();
                if event["profiles"].is_object() {
                    self.profiles = event["profiles"].clone();
                }
                let draft = event["prepared"] == true;
                self.status
                    .get_or_insert(if draft { "draft" } else { "running" });
            }
            "mission.updated" | "mission.revised" => {
                set(&mut self.objective, &event["objective"]);
                if event["notesSpecified"] == true {
                    self.notes = text(&event["notes"]).map(str::to_owned);
                }
                list(&event["addedTasks"]).for_each(|task| self.add(mission, task, at));
                for entry in list(&event["retiredTasks"]) {
                    if let Some(task) = self.task(&entry["taskKey"]) {
                        (task["status"], task["updatedAt"]) = (json!("cancelled"), json!(at));
                        let key = task["key"].as_str().unwrap_or_default().to_owned();
                        self.retired.insert(key);
                    }
                }
                for update in list(&event["dependencyUpdates"]) {
                    if let Some(task) = self.task(&update["taskKey"])
                        && update["blockedBy"].is_array()
                    {
                        task["blockedBy"] = json!(texts(&update["blockedBy"]));
                        task["updatedAt"] = json!(at);
                    }
                }
            }
            "task.created" => self.add(mission, &event["task"], at),
            "task.dispatching" | "task.native-bound" => {
                if self.is_retired(&event["taskKey"]) {
                    return;
                }
                if let Some(task) = self.task(&event["taskKey"]) {
                    (task["status"], task["updatedAt"]) = (json!("running"), json!(at));
                    if let Some(session) = text(&event["actor"]["sessionID"]) {
                        task["sessionID"] = json!(session);
                    }
                }
            }
            "task.reported" => self.report(&event["report"], at),
            "mission.control-requested" => match event["action"].as_str() {
                Some("pause") => self.control = Some("paused"),
                Some("stop") => self.control = Some("stopped"),
                Some("resume" | "start") => self.control = Some("running"),
                _ => {}
            },
            "mission.finished" => {
                let failed = event["outcome"] == "failed";
                self.status = Some(if failed { "failed" } else { "completed" });
                self.reopened = None;
                set(&mut self.summary, &event["summary"]);
            }
            "mission.reopened" => {
                (self.status, self.control) = (Some("running"), Some("running"));
                self.reopened = Some(at);
            }
            _ => {}
        }
    }

    fn task(&mut self, key: &Value) -> Option<&mut Value> {
        let key = text(key)?;
        self.tasks.iter_mut().find(|task| task["key"] == key)
    }

    fn is_retired(&self, key: &Value) -> bool {
        text(key).is_some_and(|key| self.retired.contains(key))
    }

    fn add(&mut self, mission: &str, task: &Value, at: i64) {
        let Some(key) = text(&task["key"]) else {
            return;
        };
        self.retired.remove(key);
        let added = json!({
            "id": text(&task["id"]).map_or_else(|| format!("nod_{}", digest(&format!("{mission}\0{key}"), 16)), str::to_owned),
            "key": key, "kind": "task", "title": text(&task["title"]).unwrap_or(key),
            "brief": text(&task["brief"]).unwrap_or_default(), "role": text(&task["role"]).unwrap_or("specialist"),
            "status": "pending", "blockedBy": texts(&task["blockedBy"]), "createdAt": at, "updatedAt": at,
        });
        match self.task(&task["key"]) {
            Some(task) => *task = added,
            None => self.tasks.push(added),
        }
    }

    fn report(&mut self, report: &Value, at: i64) {
        if !report.is_object() {
            return;
        }
        let at = number(&report["createdAt"]).unwrap_or(at);
        self.reports.push(super::object(json!({
            "nodeKey": text(&report["taskKey"]), "evidence": texts(&report["evidence"]), "artifact": report["artifact"],
        })));
        // It came after its task was withdrawn, or done again.
        if report["late"] == true || self.is_retired(&report["taskKey"]) {
            return;
        }
        let coordinator = self.session.clone();
        let Some(task) = self.task(&report["taskKey"]) else {
            return;
        };
        let outcome = report["outcome"].as_str();
        let outcome =
            outcome.filter(|outcome| matches!(*outcome, "completed" | "failed" | "blocked"));
        (task["status"], task["updatedAt"]) = (json!(outcome.unwrap_or("running")), json!(at));
        if let Some(summary) = text(&report["summary"]) {
            task["summary"] = json!(summary);
        }
        let worker =
            text(&report["sessionId"]).filter(|worker| coordinator.as_deref() != Some(*worker));
        if let (Some(worker), true) = (worker, task["sessionID"].is_null()) {
            task["sessionID"] = json!(worker);
        }
    }

    /// 1.x accepted steps that wait for each other, and would never start here.
    fn untangle(&mut self) {
        for index in 0..self.tasks.len() {
            let own = self.tasks[index]["key"].clone();
            let kept = texts(&self.tasks[index]["blockedBy"]);
            let kept = kept.into_iter().filter(|dep| !self.waits_for(dep, &own));
            let kept: Vec<String> = kept.map(str::to_owned).collect();
            self.tasks[index]["blockedBy"] = json!(kept);
        }
    }

    fn waits_for(&self, from: &str, target: &Value) -> bool {
        let (mut next, mut seen) = (vec![from], HashSet::new());
        while let Some(key) = next.pop() {
            if target == key {
                return true;
            }
            if seen.insert(key) {
                let task = self.tasks.iter().find(|task| task["key"] == key);
                next.extend(task.into_iter().flat_map(|task| texts(&task["blockedBy"])));
            }
        }
        false
    }
}
