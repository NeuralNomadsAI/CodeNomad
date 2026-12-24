//! When a Mission of 1.x launched by itself: its own launch policy, or a calendar kept as an automation of OpenCode.
use super::{Project, digest, list, number, object, text};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const CODE: &str = "return { state: { last: await tools.codenomad.mission_calendar_run(args) } }";

/// A calendar and the Mission it stands for.
pub(super) struct Calendar<'a> {
    pub args: &'a Value,
    /// Its launches so far.
    pub slot: Option<&'a Value>,
    pub schedules: Vec<Value>,
}

pub(super) fn is_calendar(rule: &Value) -> bool {
    rule["action"]["type"] == "code"
        && rule["action"]["code"] == CODE
        && rule["action"]["args"].is_object()
        && rule["status"] != "done"
}

fn calendar_id(value: &Value) -> Option<&str> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    value
        .as_str()
        .filter(|id| (3..=100).contains(&id.len()) && id.chars().all(plain))
}

pub(super) fn calendars<'a>(
    project: &'a Project,
    rules: &'a [Value],
) -> BTreeMap<String, Calendar<'a>> {
    let mut found = BTreeMap::<String, Calendar>::new();
    for rule in rules.iter().filter(|rule| is_calendar(rule)) {
        let (id, folder) = (text(&rule["projectID"]), text(&rule["directory"]));
        let (Some(id), Some(folder), Some(own)) = (id, folder, text(&rule["id"])) else {
            continue;
        };
        // 1.x reserved one conversation per folder for its calendars.
        let carrier = format!("ses_cn_schedule_calendar_{}", super::token(id, folder));
        let repeats = rule["trigger"]["type"] == "cron" || rule["trigger"]["type"] == "every";
        if !project.owns(id, folder) || rule["sessionID"] != carrier || !repeats {
            continue;
        }
        let args = &rule["action"]["args"];
        // Without one of its conditions, it would launch when it must not.
        let conditions: Option<Vec<Value>> = list(&args["when"]).map(condition).collect();
        let Some(conditions) = conditions else {
            continue;
        };
        let calendar = calendar_id(&args["calendar"]).unwrap_or(own);
        let slot = project.slots.get(calendar);
        let launched = slot.and_then(|slot| calendar_id(&slot["launched"]["missionID"]));
        let linked = launched.or_else(|| calendar_id(&args["prepared"]));
        let mission = match linked.filter(|id| !project.deleted.contains(*id)) {
            Some(id) => id.to_owned(),
            None => format!("msn_cal_{}", digest(calendar, 24)),
        };
        let entry = found.entry(mission).or_insert(Calendar {
            args,
            slot,
            schedules: vec![],
        });
        let mut trigger = rule["trigger"].clone();
        if trigger["tz"].is_null() {
            trigger["tz"] = rule["tz"].clone();
        }
        let key = match entry.schedules.is_empty() {
            true => format!("cal:{calendar}"),
            false => format!("sch_{}", digest(own, 24)),
        };
        entry.schedules.push(json!({
            "id": key, "name": text(&rule["name"]).unwrap_or_default(), "kind": "mission",
            "enabled": rule["status"] == "active", "trigger": object(trigger), "conditions": conditions,
        }));
    }
    found
}

/// Empty for a launch by hand. None when it cannot be told, so that nothing launches by mistake.
pub(super) fn schedules(
    mission: &str,
    title: &str,
    launch: &Value,
    enabled: bool,
    once: Option<i64>,
) -> Option<Vec<Value>> {
    let zone = |value: &Value| text(value).map(str::to_owned);
    let cron = |rule: &Value| {
        let cron = text(&rule["expression"])?;
        Some(
            json!({ "type": "cron", "cron": cron, "tz": zone(&rule["zone"]).unwrap_or("UTC".into()) }),
        )
    };
    let (mut triggers, mut conditions) = (Vec::<Value>::new(), Vec::new());
    if let Some(when) = launch["when"].as_array() {
        if when.len() == 1 && when[0]["kind"] == "now" {
            return Some(vec![]);
        }
        for item in when {
            match cron(item).filter(|_| item["kind"] == "cron") {
                Some(trigger) => triggers.push(trigger),
                None => conditions.push(condition(item)?),
            }
        }
        if triggers.is_empty() && !conditions.is_empty() {
            triggers.push(json!({ "type": "every", "every": "15 minutes" }));
        }
    } else if launch["timing"].is_object() {
        let timing = &launch["timing"];
        let kind = timing["kind"].as_str().unwrap_or_default();
        match kind {
            "cron" => triggers.extend(cron(timing)),
            "multi" => triggers.extend(list(&timing["calendars"]).filter_map(cron)),
            "every" => triggers.extend(
                number(&timing["intervalMs"])
                    .filter(|every| *every > 0)
                    .map(|every| {
                        let every = every.max(60_000);
                        let every = match every % 60_000 {
                            0 => format!("{} minutes", every / 60_000),
                            _ => format!("{every} millis"),
                        };
                        json!({ "type": "every", "every": every })
                    }),
            ),
            "at" | "in" => {
                // Editing a delay moves its date: only the date it saved then counts.
                let at = if kind == "in" {
                    once
                } else {
                    number(&timing["at"])
                };
                let at = jiff::Timestamp::from_millisecond(at.filter(|at| *at >= 0)?).ok()?;
                triggers.push(object(
                    json!({ "type": "at", "at": at.to_string(), "tz": zone(&timing["zone"]) }),
                ));
            }
            _ => {}
        }
        if !launch["condition"].is_null() {
            conditions.push(condition(&launch["condition"])?);
        }
        if triggers.is_empty() && (kind != "immediate" || !conditions.is_empty()) {
            return None;
        }
    }
    let several = triggers.len() > 1;
    let schedules = triggers.into_iter().enumerate().map(|(index, trigger)| {
        json!({
            "id": format!("sch_{}", digest(&format!("{mission}\0{index}\0{trigger}"), 16)),
            "name": if several { format!("{title} #{}", index + 1) } else { title.to_owned() },
            "kind": "mission", "enabled": enabled, "trigger": trigger, "conditions": conditions,
        })
    });
    Some(schedules.collect())
}

/// None for one that this version does not know.
fn condition(raw: &Value) -> Option<Value> {
    let field = |name: &str| text(&raw[name]);
    let provider = field("provider")
        .filter(|name| matches!(*name, "gitlab" | "gitea"))
        .unwrap_or("github");
    let kind = field("kind")?;
    Some(object(match kind {
        "files-changed" => {
            let paths: Vec<&str> = super::texts(&raw["paths"])
                .into_iter()
                .filter(|path| !path.is_empty())
                .collect();
            json!({ "kind": kind, "paths": (!paths.is_empty()).then_some(paths)? })
        }
        "branch-commits" => {
            json!({ "kind": kind, "ref": field("ref")?, "directory": field("directory") })
        }
        "remote-branch-commits" => json!({
            "kind": kind, "provider": provider, "host": field("host")?, "repository": field("repository")?, "ref": field("ref")?,
        }),
        "repository-activity" => {
            let event = match field("event") {
                Some("pull-request-created") => Some("pull-request-opened"),
                event => event,
            };
            let activity = field("activity");
            let known = match event {
                Some(event) => matches!(
                    event,
                    "issue-created" | "pull-request-opened" | "pull-request-merged"
                ),
                None => matches!(activity?, "issues" | "pull-requests" | "releases" | "all"),
            };
            if !known {
                return None;
            }
            json!({
                "kind": kind, "provider": provider, "host": field("host")?, "repository": field("repository")?,
                "author": field("author").map(str::to_lowercase), "event": event,
                "activity": activity.filter(|_| event.is_none()),
            })
        }
        "github-issue"
        | "github-pull-request"
        | "github-security-alert"
        | "github-notification" => {
            json!({ "kind": kind, "repository": field("repository"), "author": field("author") })
        }
        _ => return None,
    }))
}
