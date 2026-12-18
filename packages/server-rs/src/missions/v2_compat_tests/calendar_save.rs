use super::*;

#[test]
fn calendars_save_omits_missing_and_null_fields() {
    let payload = json!({
        "title": "Morning Sync",
        "notes": Value::Null,
        "parentID": "msn_ignored",
    });
    let input = build_calendar_save_input("msn_cal_1", "cal_client_1", &payload, None).unwrap().unwrap();
    let obj = input.as_object().unwrap();
    assert_eq!(obj.get("missionID"), Some(&json!("msn_cal_1")));
    assert_eq!(obj.get("title"), Some(&json!("Morning Sync")));
    assert!(!obj.contains_key("objective"));
    assert!(!obj.contains_key("notes"));
    assert!(!obj.contains_key("parentID"));
    assert!(!obj.contains_key("schedules"));
}

#[test]
fn calendars_save_rejects_all_null_or_empty_payload() {
    let err =
        build_calendar_save_input("msn_cal_1", "cal_client_1", &json!({ "title": Value::Null }), None).unwrap_err();
    assert_eq!(err.0, Status::BAD_REQUEST);
    let parent_only =
        build_calendar_save_input("msn_cal_1", "cal_client_1", &json!({ "parentID": "msn_root" }), None).unwrap_err();
    assert_eq!(parent_only.0, Status::BAD_REQUEST);
}

#[test]
fn calendars_save_preserves_event_poll_schedule_on_title_only_edit() {
    let mut stored_doc = child_draft_doc();
    stored_doc["projectCanonical"] = json!("/repo");
    stored_doc["schedules"] = json!([{
        "id": "cal:cal_poll_15m",
        "name": "PR watch",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_15m",
        "trigger": { "type": "every", "every": "15 minutes" },
        "conditions": [
            {
                "kind": "repository-activity",
                "provider": "github",
                "host": "github.com",
                "repository": "org/repo",
                "event": "pull-request-opened",
                "author": "dependabot[bot]"
            },
            { "kind": "branch-commits", "ref": "refs/heads/main" }
        ],
        "checkpoints": [{ "key": "k1", "value": "v1" }]
    }]);
    let view = project_calendar_view(&stored_doc, &HashMap::new()).unwrap();
    let projected_when = view["launch"]["when"].clone();

    // Title-only edit echoing the projected launch.when omits schedules so stored ids,
    // automationID, and checkpoints stay untouched.
    let title_only = json!({
        "configuration": {
            "title": "Renamed PR watch",
            "launch": { "when": projected_when }
        }
    });
    let update =
        build_calendar_save_input("msn_child", "cal_poll_15m", &title_only, Some(&stored_doc)).unwrap().unwrap();
    let obj = update.as_object().unwrap();
    assert_eq!(obj.get("missionID"), Some(&json!("msn_child")));
    assert_eq!(obj.get("title"), Some(&json!("Renamed PR watch")));
    assert!(!obj.contains_key("schedules"));

    // Criteria-only save with unchanged criteria is a no-op rather than a 400 error.
    let unchanged_only = json!({ "configuration": { "launch": { "when": view["launch"]["when"] } } });
    assert_eq!(
        build_calendar_save_input("msn_child", "cal_poll_15m", &unchanged_only, Some(&stored_doc)).unwrap(),
        None
    );

    // Changing the criteria rebuilds and sends schedules in the update.
    let modified = json!({
        "configuration": {
            "title": "Renamed PR watch",
            "launch": {
                "when": [{ "kind": "github-issue", "repository": "org/repo" }]
            }
        }
    });
    let replaced =
        build_calendar_save_input("msn_child", "cal_poll_15m", &modified, Some(&stored_doc)).unwrap().unwrap();
    let schedules = replaced["schedules"].as_array().unwrap();
    assert_eq!(schedules.len(), 1);
    assert_eq!(schedules[0]["trigger"], json!({ "type": "every", "every": "15 minutes" }));
    assert_eq!(schedules[0]["conditions"], json!([{ "kind": "github-issue", "repository": "org/repo" }]));
}

#[test]
fn calendars_save_preserves_surviving_schedule_id_and_name_when_deleting_a_rule() {
    let branch_cond_stored = json!([{ "kind": "branch-commits", "ref": "refs/heads/main" }]);
    let branch_cond_projected = json!({ "kind": "branch-commits", "directory": "/repo", "ref": "refs/heads/main" });

    // 1. Rune-created 3-rule calendar (`cal:cal_pair` on rule 0): deleting the tagged first rule
    // never renames surviving matched rules, so every survivor keeps its own id, name, trigger,
    // and verbatim stored conditions (preserving its Automation and checkpoints). The calendar
    // view ID falls back to the Mission ID when no rule carries a `cal:` tag.
    let mut tagged_doc = child_draft_doc();
    tagged_doc["projectCanonical"] = json!("/repo");
    tagged_doc["schedules"] = json!([
        {
            "id": "cal:cal_pair",
            "name": "Morning",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_morning",
            "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" },
            "conditions": branch_cond_stored,
            "checkpoints": [{ "key": "branch", "value": "sha_morning" }]
        },
        {
            "id": "sch_noon",
            "name": "Noon",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_noon",
            "trigger": { "type": "cron", "cron": "0 12 * * *", "tz": "UTC" },
            "conditions": branch_cond_stored,
            "checkpoints": [{ "key": "branch", "value": "sha_noon" }]
        },
        {
            "id": "sch_evening",
            "name": "Evening",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_evening",
            "trigger": { "type": "cron", "cron": "0 18 * * *", "tz": "UTC" },
            "conditions": branch_cond_stored,
            "checkpoints": [{ "key": "branch", "value": "sha_evening" }]
        }
    ]);

    let delete_morning = json!({
        "configuration": {
            "title": "Noon and evening",
            "launch": {
                "when": [
                    { "kind": "cron", "expression": "0 12 * * *", "zone": "UTC" },
                    { "kind": "cron", "expression": "0 18 * * *", "zone": "UTC" },
                    branch_cond_projected
                ]
            }
        }
    });
    let update =
        build_calendar_save_input("msn_child", "cal_pair", &delete_morning, Some(&tagged_doc)).unwrap().unwrap();
    let schedules = update["schedules"].as_array().unwrap();
    assert_eq!(schedules.len(), 2);
    assert_eq!(schedules[0]["id"], "sch_noon");
    assert_eq!(schedules[0]["name"], "Noon");
    assert_eq!(schedules[0]["trigger"], json!({ "type": "cron", "cron": "0 12 * * *", "tz": "UTC" }));
    assert_eq!(schedules[0]["conditions"], branch_cond_stored);
    assert_eq!(schedules[1]["id"], "sch_evening");
    assert_eq!(schedules[1]["name"], "Evening");
    assert_eq!(schedules[1]["trigger"], json!({ "type": "cron", "cron": "0 18 * * *", "tz": "UTC" }));
    assert_eq!(schedules[1]["conditions"], branch_cond_stored);
    let mut after_delete = tagged_doc.clone();
    after_delete["schedules"] = Value::Array(schedules.clone());
    assert_eq!(calendar_view_id(&after_delete), Some("msn_child"));

    // 2. Replacing morning with 15:00 puts `cal:cal_pair` on the new unmatched rule while both
    // surviving rules keep their own ids, names, and verbatim conditions (checkpoints preserved).
    let replace_morning = json!({
        "configuration": {
            "title": "Afternoon, noon and evening",
            "launch": {
                "when": [
                    { "kind": "cron", "expression": "0 15 * * *", "zone": "UTC" },
                    { "kind": "cron", "expression": "0 12 * * *", "zone": "UTC" },
                    { "kind": "cron", "expression": "0 18 * * *", "zone": "UTC" },
                    branch_cond_projected
                ]
            }
        }
    });
    let replaced =
        build_calendar_save_input("msn_child", "cal_pair", &replace_morning, Some(&tagged_doc)).unwrap().unwrap();
    let replaced_schedules = replaced["schedules"].as_array().unwrap();
    assert_eq!(replaced_schedules.len(), 3);
    assert_eq!(replaced_schedules[0]["id"], "cal:cal_pair");
    assert_eq!(replaced_schedules[1]["id"], "sch_noon");
    assert_eq!(replaced_schedules[1]["name"], "Noon");
    assert_eq!(replaced_schedules[1]["conditions"], branch_cond_stored);
    assert_eq!(replaced_schedules[2]["id"], "sch_evening");
    assert_eq!(replaced_schedules[2]["name"], "Evening");
    assert_eq!(replaced_schedules[2]["conditions"], branch_cond_stored);

    // 3. Moving the tagged rule away from index 0 still preserves calendar_view_id.
    let mut reordered = tagged_doc.clone();
    reordered["schedules"] = json!([tagged_doc["schedules"][2], tagged_doc["schedules"][0]]);
    assert_eq!(calendar_view_id(&reordered), Some("cal_pair"));

    // 4. Native Mission without a `cal:` tag: deleting the first rule keeps the survivor's own id,
    // name, and verbatim conditions without rewriting its id.
    let mut native_doc = child_draft_doc();
    native_doc["projectCanonical"] = json!("/repo");
    native_doc["schedules"] = json!([
        {
            "id": "sch_morning",
            "name": "Morning",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_m",
            "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" },
            "conditions": branch_cond_stored
        },
        {
            "id": "sch_evening",
            "name": "Evening",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_e",
            "trigger": { "type": "cron", "cron": "0 18 * * *", "tz": "UTC" },
            "conditions": branch_cond_stored
        }
    ]);
    let delete_native_morning = json!({
        "configuration": {
            "title": "Evening only",
            "launch": {
                "when": [
                    { "kind": "cron", "expression": "0 18 * * *", "zone": "UTC" },
                    branch_cond_projected
                ]
            }
        }
    });
    let native_update = build_calendar_save_input("msn_child", "msn_child", &delete_native_morning, Some(&native_doc))
        .unwrap()
        .unwrap();
    let native_schedules = native_update["schedules"].as_array().unwrap();
    assert_eq!(native_schedules.len(), 1);
    assert_eq!(native_schedules[0]["id"], "sch_evening");
    assert_eq!(native_schedules[0]["name"], "Evening");
    assert_eq!(native_schedules[0]["conditions"], branch_cond_stored);
}

#[test]
fn calendars_save_rejects_missing_calendar_on_edit_and_creates_only_with_paused() {
    let edit_put = json!({
        "configuration": {
            "title": "Renamed",
            "objective": "Review PRs",
            "launch": {
                "when": [{ "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" }]
            }
        }
    });
    let err = plan_calendar_save("cal_missing", &edit_put, None).unwrap_err();
    assert_eq!(err.0, Status::NOT_FOUND);
    assert_eq!(err.1.0["code"], "calendar-missing");

    let mut create_put = edit_put;
    create_put["paused"] = json!(true);
    let plan = plan_calendar_save("cal_new", &create_put, None).unwrap();
    let CalendarSavePlan::Create(create_input) = plan else {
        panic!("expected Create plan when paused is present");
    };
    assert_eq!(create_input["schedules"][0]["id"], "cal:cal_new");
}

#[test]
fn calendars_save_persists_reordered_cron_schedules_and_keeps_explicit_empty_conditions() {
    let mut stored_doc = child_draft_doc();
    stored_doc["schedules"] = json!([
        {
            "id": "cal:cal_order",
            "name": "Morning",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_m",
            "trigger": { "type": "cron", "cron": "0 9 * * *", "tz": "UTC" },
            "conditions": []
        },
        {
            "id": "sch_evening",
            "name": "Evening",
            "kind": "mission",
            "enabled": true,
            "automationID": "aut_e",
            "trigger": { "type": "cron", "cron": "0 18 * * *", "tz": "UTC" }
        }
    ]);

    // Same order -> unchanged (no-op).
    let same_order = json!({
        "configuration": {
            "launch": {
                "when": [
                    { "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" },
                    { "kind": "cron", "expression": "0 18 * * *", "zone": "UTC" }
                ]
            }
        }
    });
    assert_eq!(build_calendar_save_input("msn_child", "cal_order", &same_order, Some(&stored_doc)).unwrap(), None);

    // Reordered -> saved in the new order, preserving each rule's id, name, and explicit `conditions: []`.
    let reordered = json!({
        "configuration": {
            "launch": {
                "when": [
                    { "kind": "cron", "expression": "0 18 * * *", "zone": "UTC" },
                    { "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" }
                ]
            }
        }
    });
    let update = build_calendar_save_input("msn_child", "cal_order", &reordered, Some(&stored_doc)).unwrap().unwrap();
    let schedules = update["schedules"].as_array().unwrap();
    assert_eq!(schedules.len(), 2);
    assert_eq!(schedules[0]["id"], "sch_evening");
    assert_eq!(schedules[0]["name"], "Evening");
    assert!(schedules[0].get("conditions").is_none());
    assert_eq!(schedules[1]["id"], "cal:cal_order");
    assert_eq!(schedules[1]["name"], "Morning");
    assert_eq!(schedules[1].get("conditions"), Some(&json!([])));
}

#[test]
fn calendars_save_treats_whitespace_only_cron_difference_as_unchanged() {
    let mut stored_doc = child_draft_doc();
    stored_doc["schedules"] = json!([{
        "id": "cal:cal_mission_ws",
        "name": "Morning summary",
        "kind": "mission",
        "enabled": true,
        "automationID": "aut_mission_1",
        "trigger": { "type": "cron", "cron": "0  9\t* * *", "tz": "UTC" }
    }]);

    let title_only = json!({
        "configuration": {
            "title": "Renamed summary",
            "launch": {
                "when": [{ "kind": "cron", "expression": "0 9 * * *", "zone": "UTC" }]
            }
        }
    });
    let update =
        build_calendar_save_input("msn_child", "cal_mission_ws", &title_only, Some(&stored_doc)).unwrap().unwrap();
    let obj = update.as_object().unwrap();
    assert_eq!(obj.get("missionID"), Some(&json!("msn_child")));
    assert_eq!(obj.get("title"), Some(&json!("Renamed summary")));
    assert!(!obj.contains_key("schedules"), "whitespace-only cron difference must not rebuild a stored schedule");

    let changed = json!({
        "configuration": {
            "title": "Renamed summary",
            "launch": {
                "when": [{ "kind": "cron", "expression": "0 10 * * *", "zone": "UTC" }]
            }
        }
    });
    let replaced =
        build_calendar_save_input("msn_child", "cal_mission_ws", &changed, Some(&stored_doc)).unwrap().unwrap();
    let schedules = replaced["schedules"].as_array().unwrap();
    assert_eq!(schedules.len(), 1);
    assert_eq!(schedules[0]["trigger"], json!({ "type": "cron", "cron": "0 10 * * *", "tz": "UTC" }));
}
