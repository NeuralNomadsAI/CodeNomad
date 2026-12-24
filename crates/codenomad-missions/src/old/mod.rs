//! Reads the Missions of CodeNomad 1.x that its later plugin never converted, in the shape `Store::take_over` takes.
//! Several versions wrote these rows: a field that is missing or of another type counts as absent.
mod journal;
mod launches;
mod mission;

use journal::Journal;
use launches::Calendar;
use mission::{Candidate, candidate};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// OpenCode up to 2.4 gave this ID to every folder without a commit.
const GLOBAL: &str = "global";

/// What the plugin left in OpenCode.
#[derive(Default)]
pub struct Old {
    /// Its rows under `codenomad-missions/`, by the rest of their key.
    pub rows: Vec<(String, String)>,
    /// Its marks under `missions-v3/`: `<project>/_migrated` once it converted a project.
    pub marks: HashSet<String>,
    /// The automations of OpenCode.
    pub rules: Vec<Value>,
    /// The projects of OpenCode, by ID, and their folder.
    pub projects: BTreeMap<String, String>,
}

/// What a project of 1.x kept, by Mission or by calendar.
#[derive(Default)]
struct Project {
    id: String,
    home: String,
    documents: BTreeMap<String, Value>,
    events: BTreeMap<String, Vec<Value>>,
    slots: BTreeMap<String, Value>,
    deleted: HashSet<String>,
}

impl Old {
    pub fn convert(&self, now: i64) -> Vec<Value> {
        let mut projects = BTreeMap::<String, Project>::new();
        for (key, value) in &self.rows {
            let Ok(value) = serde_json::from_str::<Value>(value) else {
                continue;
            };
            let parts: Vec<&str> = key.split('/').collect();
            let token = match parts[..] {
                ["documents-v1", "project", token, ..]
                | ["v2", token, _, _]
                | ["calendar-v1", token, _] => token,
                _ => continue,
            };
            let project = projects.entry(token.to_owned()).or_default();
            if let (Some(id), Some(home)) =
                (text(&value["projectID"]), text(&value["projectCanonical"]))
            {
                (project.id, project.home) = (id.to_owned(), home.to_owned());
            }
            match parts[..] {
                ["documents-v1", _, _, "missions", id] => {
                    project.documents.insert(id.to_owned(), value);
                }
                ["documents-v1", _, _, "tombstones"] => {
                    let gone = list(&value["entries"]).filter_map(|entry| text(&entry["id"]));
                    project.deleted.extend(gone.map(str::to_owned));
                }
                ["v2", _, id, _] => project.events.entry(id.to_owned()).or_default().push(value),
                ["calendar-v1", _, id] => drop(project.slots.insert(id.to_owned(), value)),
                _ => {}
            }
        }
        // Nothing else names the project of a calendar without a Mission: it can even be only a rule of OpenCode.
        for rule in self.rules.iter().filter(|rule| launches::is_calendar(rule)) {
            let (Some(id), Some(home)) = (text(&rule["projectID"]), text(&rule["directory"]))
            else {
                continue;
            };
            // Its folder can be inside the one of its project. The `global` project has none.
            let own = self.projects.get(id).filter(|_| id != GLOBAL);
            let home = own.map_or(home, String::as_str);
            if !projects.values().any(|project| project.owns(id, home)) {
                let project = projects.entry(token(id, home)).or_default();
                (project.id, project.home) = (id.to_owned(), home.to_owned());
            }
        }
        projects.retain(|_, project| !project.id.is_empty() && !self.converted(project));
        let documents = projects
            .into_values()
            .flat_map(|project| project.convert(&self.rules, now));
        documents.collect()
    }

    /// The plugin gave the Missions of a `global` folder to the project this folder became.
    fn converted(&self, project: &Project) -> bool {
        let marked = |id: &str, mark| {
            self.marks
                .contains(&format!("{}/{mark}", token(id, &project.home)))
        };
        marked(&project.id, "_migrated")
            || (project.id == GLOBAL
                && self
                    .projects
                    .keys()
                    .any(|id| marked(id, "_recovered_global")))
    }
}

impl Project {
    /// A folder shares the `global` ID with every other one.
    fn owns(&self, id: &str, folder: &str) -> bool {
        let plain = |path: &str| path.replace('\\', "/").trim_end_matches('/').to_lowercase();
        let (home, folder) = (plain(&self.home), plain(folder));
        self.id == id && (id != GLOBAL || folder == home || folder.starts_with(&format!("{home}/")))
    }

    fn convert(mut self, rules: &[Value], now: i64) -> Vec<Value> {
        let journals = std::mem::take(&mut self.events);
        let journals = journals.into_iter().map(|(id, events)| {
            let journal = Journal::replay(&id, events);
            (id, journal)
        });
        let journals: BTreeMap<String, Journal> = journals.collect();
        let gone = |doc: &Value| number(&doc["deletedAt"]).is_some() || !doc["deletion"].is_null();
        let gone = self
            .documents
            .iter()
            .filter(|(_, doc)| gone(doc))
            .map(|(id, _)| id.clone());
        let gone: Vec<String> = gone
            .chain(
                journals
                    .iter()
                    .filter(|(_, journal)| journal.deleted)
                    .map(|(id, _)| id.clone()),
            )
            .collect();
        self.deleted.extend(gone);

        let calendars = launches::calendars(&self, rules);
        let by_launch: HashMap<&str, &Value> = self
            .slots
            .values()
            .filter_map(|slot| Some((text(&slot["launched"]["missionID"])?, slot)))
            .collect();
        let ids = self
            .documents
            .keys()
            .chain(journals.keys())
            .chain(calendars.keys());
        let ids: BTreeSet<&String> = ids.filter(|id| !self.deleted.contains(*id)).collect();
        let found = ids.into_iter().map(|id| {
            let calendar = calendars.get(id);
            let slot = match calendar {
                Some(calendar) => calendar.slot,
                None => by_launch.get(id.as_str()).copied(),
            };
            candidate(&self, id, journals.get(id), calendar, slot, now)
        });
        link(once_each(found.collect()))
    }
}

/// A calendar and its last launch can describe the same work: one Mission per title and conversation.
fn once_each(found: Vec<Candidate>) -> Vec<Candidate> {
    let mut kept = Vec::<Candidate>::new();
    for item in found {
        let session = item.doc["sessionID"].as_str();
        let same = kept.iter_mut().find(|other| {
            session.is_some()
                && other.doc["sessionID"].as_str() == session
                && title(&other.doc) == title(&item.doc)
                && !(other.calendar && item.calendar)
        });
        match same {
            None => kept.push(item),
            Some(other) if item.rank() > other.rank() => *other = item,
            Some(_) => {}
        }
    }
    kept
}

fn title(doc: &Value) -> String {
    doc["title"].as_str().unwrap_or_default().to_lowercase()
}

/// A Mission prepared by another one becomes a part of it, unless that one had already ended.
fn link(found: Vec<Candidate>) -> Vec<Value> {
    let parents: Vec<_> = found
        .iter()
        .map(|item| (item.doc["id"].clone(), item.prepared_by.clone()))
        .collect();
    let mut docs: Vec<Value> = found.into_iter().map(|item| item.doc).collect();
    for (id, parent) in parents {
        let at = |id: &str| docs.iter().position(|doc| doc["id"] == id);
        let own = |index: usize| docs[index]["parentID"].as_str();
        let Some(parent) = parent else { continue };
        let (Some(child), Some(above)) = (at(id.as_str().unwrap_or_default()), at(&parent)) else {
            continue;
        };
        let mut line = std::iter::successors(Some(above), |index| own(*index).and_then(at));
        let ended = ["completed", "failed", "stopped"]
            .iter()
            .any(|end| docs[above]["status"] == *end);
        let ended = ended && docs[above]["updatedAt"].as_i64() <= docs[child]["createdAt"].as_i64();
        if ended || line.any(|index| index == child) {
            continue;
        }
        docs[child]["parentID"] = json!(parent);
        let part = &docs[child];
        let state = part["status"]
            .as_str()
            .filter(|state| matches!(*state, "completed" | "failed" | "running"));
        let step = json!({
            "key": format!("sub_{}", digest(part["id"].as_str().unwrap_or_default(), 10)), "kind": "mission",
            "title": part["title"], "brief": part["objective"], "status": state.unwrap_or("pending"), "blockedBy": [],
            "childMissionID": part["id"], "sessionID": part["sessionID"],
            "createdAt": part["createdAt"], "updatedAt": part["updatedAt"],
        });
        if let Some(nodes) = docs[above]["nodes"].as_array_mut() {
            nodes.push(step);
        }
    }
    docs
}

/// The same project has one name in every row of the plugin.
fn token(id: &str, home: &str) -> String {
    digest(&format!("{id}\0{home}"), 24)
}

fn digest(value: &str, length: usize) -> String {
    let mut hex = format!("{:x}", Sha256::digest(value));
    hex.truncate(length);
    hex
}

fn text(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn number(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_f64().map(|number| number as i64))
}

fn count(value: &Value) -> Option<i64> {
    number(value).filter(|count| *count >= 0)
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn texts(value: &Value) -> Vec<&str> {
    list(value).filter_map(Value::as_str).collect()
}

/// An object without its empty fields.
fn object(value: Value) -> Value {
    match value {
        Value::Object(fields) => fields
            .into_iter()
            .filter(|(_, value)| !value.is_null())
            .collect::<Map<_, _>>()
            .into(),
        value => value,
    }
}
