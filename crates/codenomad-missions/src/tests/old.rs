//! The Missions of CodeNomad 1.x that nobody converted.
use super::*;
use crate::old::Old;
use sha2::{Digest, Sha256};

const HOME: &str = "/project";
const NOW: i64 = 1_760_000_000_000;

fn token(id: &str) -> String {
    format!("{:x}", Sha256::digest(format!("{id}\0{HOME}")))[..24].to_owned()
}

fn row(id: &str, key: &str, value: serde_json::Value) -> (String, String) {
    let mut value = value;
    value["projectID"] = json!(id);
    value["projectCanonical"] = json!(HOME);
    (key.replace("TOKEN", &token(id)), value.to_string())
}

fn mission(project: &str, id: &str, state: &str, launch: serde_json::Value) -> (String, String) {
    let saved = json!({ "title": id, "objective": "O", "template": "custom", "launch": launch });
    let doc =
        json!({ "id": id, "createdAt": 10, "state": state, "configuration": saved, "history": [] });
    row(
        project,
        &format!("documents-v1/project/TOKEN/missions/{id}"),
        doc,
    )
}

fn event(id: &str, at: i64, kind: &str, more: serde_json::Value) -> (String, String) {
    let mut event = json!({ "id": format!("evt_{at}"), "type": kind, "createdAt": at });
    event
        .as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    row("prj", &format!("v2/TOKEN/{id}/evt_{at}"), event)
}

fn taken(old: &Old) -> Store {
    let rows: Vec<String> = old.convert(NOW).iter().map(ToString::to_string).collect();
    let (documents, left) = Store::readable(&rows).unwrap();
    assert_eq!(left, Vec::<String>::new());
    let mut store = Store::in_memory().unwrap();
    store
        .take_over(&documents, &Default::default(), NOW)
        .unwrap();
    store
}

#[test]
fn a_mission_keeps_its_work_and_its_results() {
    let worker = json!({ "taskKey": "fix", "actor": { "sessionID": "ses_worker" } });
    let done = json!({ "report": { "taskKey": "fix", "outcome": "completed", "summary": "Fixed", "evidence": ["log"] } });
    let old = Old {
        rows: vec![
            event(
                "msn_a",
                10,
                "mission.created",
                json!({ "title": "Repair", "objective": "O", "template": "debug",
                "notes": "N", "coordinator": { "sessionID": "ses_a" } }),
            ),
            event(
                "msn_a",
                20,
                "task.created",
                json!({ "task": { "key": "fix", "title": "Fix", "brief": "B", "role": "r" } }),
            ),
            event(
                "msn_a",
                21,
                "task.created",
                json!({ "task": { "key": "check", "title": "Check", "blockedBy": ["fix"] } }),
            ),
            event("msn_a", 30, "task.dispatching", worker),
            event("msn_a", 40, "task.reported", done),
            event(
                "msn_b",
                10,
                "mission.created",
                json!({ "title": "Gone", "objective": "O" }),
            ),
            event("msn_b", 20, "mission.deleted", json!({})),
            ("v2/TOKEN/msn_c/evt_1".into(), "{".into()),
        ],
        ..Default::default()
    };
    let store = taken(&old);
    assert_eq!(store.missions("prj").unwrap().len(), 1);
    let mission = store.mission("msn_a").unwrap();
    assert_eq!(
        (mission.title.as_str(), mission.notes.as_str()),
        ("Repair", "N")
    );
    assert_eq!(
        (mission.status, mission.session.as_deref()),
        (Status::Paused, Some("ses_a"))
    );
    let pass = store.passes("msn_a").unwrap().remove(0);
    let results = store.attempts(&pass.id).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(
        (results[0].step.as_str(), results[0].summary.as_deref()),
        ("fix", Some("Fixed"))
    );
}

#[test]
fn a_calendar_without_a_mission_comes_with_its_dates_and_launches() {
    let carrier = token("prj");
    let rule = json!({
        "id": "aut_1", "projectID": "prj", "sessionID": format!("ses_cn_schedule_calendar_{carrier}"), "directory": HOME,
        "name": "Nightly", "trigger": { "type": "cron", "cron": "0 4 * * *" }, "tz": "UTC", "status": "active",
        "action": { "type": "code", "code": "return { state: { last: await tools.codenomad.mission_calendar_run(args) } }",
            "args": { "calendar": "cal_night", "title": "Nightly", "objective": "O" } },
    });
    let launched = json!({ "launches": 1, "history": [{ "at": 50, "outcome": "completed" }] });
    let mut unknown = rule.clone();
    unknown["id"] = json!("aut_2");
    unknown["action"]["args"] =
        json!({ "calendar": "cal_other", "title": "Other", "when": [{ "kind": "new-kind" }] });
    let old = Old {
        rows: vec![(
            format!("calendar-v1/{carrier}/cal_night"),
            launched.to_string(),
        )],
        rules: vec![rule, unknown],
        ..Default::default()
    };
    let docs = old.convert(NOW);
    assert_eq!(
        docs.len(),
        1,
        "One whose condition is unknown would launch when it must not: {docs:?}"
    );
    assert_eq!(
        (
            &docs[0]["status"],
            &docs[0]["schedules"][0]["trigger"]["tz"]
        ),
        (&json!("idle"), &json!("UTC"))
    );
    assert_eq!(docs[0]["runs"][0]["startedAt"], 50);

    // Made from a folder inside a project that the plugin converted since, and whose Mission the user removed.
    let mut inside = old.rules[0].clone();
    let folder = format!("{HOME}/sub");
    let carrier = format!("{:x}", Sha256::digest(format!("prj\0{folder}")))[..24].to_owned();
    inside["directory"] = json!(folder);
    inside["sessionID"] = json!(format!("ses_cn_schedule_calendar_{carrier}"));
    let mut old = Old {
        rules: vec![inside],
        projects: [("prj".into(), HOME.into())].into(),
        ..Default::default()
    };
    assert_eq!(old.convert(NOW)[0]["projectCanonical"], HOME);
    old.marks.insert(format!("{}/_migrated", token("prj")));
    assert!(old.convert(NOW).is_empty());
}

#[test]
fn what_the_plugin_converted_stays_out() {
    let once = json!({ "when": [{ "kind": "now" }] });
    let mut old = Old {
        rows: vec![
            mission("prj", "msn_a", "paused", once.clone()),
            mission("global", "msn_b", "paused", once),
        ],
        projects: [("prj".into(), HOME.into())].into(),
        ..Default::default()
    };
    assert_eq!(old.convert(NOW).len(), 2);
    old.marks.insert(format!("{}/_migrated", token("prj")));
    assert_eq!(old.convert(NOW).len(), 1);
    // The folder became a project, which took the Missions of its `global` days.
    old.marks
        .insert(format!("{}/_recovered_global", token("prj")));
    assert!(old.convert(NOW).is_empty());
}
