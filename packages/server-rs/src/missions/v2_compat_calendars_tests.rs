use super::*;

fn project(launches: Option<u64>, statuses: &[&str]) -> Value {
    let runs: Vec<_> = statuses
        .iter()
        .enumerate()
        .map(|(i, status)| {
            json!({"id": format!("run_{i}"), "trigger": "schedule", "status": status, "startedAt": 1000 + i})
        })
        .collect();
    let mut doc = json!({
        "id": "msn_count", "status": "idle", "title": "Daily", "objective": "Check", "runs": runs,
        "schedules": [{
            "id": "cal:cal_count", "name": "Daily", "kind": "mission", "enabled": true,
            "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"},
            "automationID": "aut_daily", "lastTickAt": 2000, "lastOutcome": "skipped"
        }]
    });
    if let Some(total) = launches {
        doc["launches"] = json!(total);
    }
    let live = HashMap::from([(
        "aut_daily".to_owned(),
        AutomationLive {
            run_count: 40,
            ..Default::default()
        },
    )]);
    project_calendar_view(&doc, &live).unwrap()
}

#[test]
fn projects_admissions_beyond_the_run_window() {
    let view = project(Some(31), &["completed"; 30]);
    assert_eq!(view["rules"][0]["runCount"], 40);
    assert_eq!(view["last"]["history"].as_array().unwrap().len(), 20);
    assert_eq!(view["last"]["launches"], 31);
}

#[test]
fn preserves_the_v2_total_across_the_latest_launch_and_twenty_older_receipts() {
    let view = project(Some(37), &["completed"; 21]);
    assert_eq!(view["last"]["launches"], 37);
}

#[test]
fn falls_back_to_non_skipped_runs_only_when_the_total_is_absent() {
    let view = project(None, &["completed", "skipped", "failed", "stopped"]);
    assert_eq!(view["last"]["launches"], 3);
    assert_eq!(view["last"]["history"].as_array().unwrap().len(), 3);
}

#[test]
fn keeps_an_explicit_zero_after_a_failed_v2_reservation() {
    let view = project(Some(0), &["failed"]);
    assert_eq!(view["last"]["launches"], 0);
    assert_eq!(view["last"]["history"][0]["outcome"], "failed");
}

#[test]
fn a_refused_reservation_remains_visible_without_an_automation_tick() {
    let doc = json!({
        "status": "idle", "launches": 0,
        "runs": [{"status": "failed", "startedAt": 1000, "endedAt": 1010}]
    });
    let last = project_last_state(&doc, "msn_count", &[], &HashMap::new()).unwrap();
    assert_eq!(last["launches"], 0);
    assert_eq!(last["at"], 1010);
    assert_eq!(last["history"], json!([{"at": 1010, "outcome": "failed"}]));
}

#[test]
fn projects_bounded_failure_detail_for_failed_runs_only() {
    let long_reason = "x".repeat(CALENDAR_HISTORY_DETAIL_MAX_CHARS + 20);
    let doc = json!({
        "status": "failed",
        "launches": 3,
        "runs": [
            {"status": "completed", "startedAt": 1000, "endedAt": 1010, "summary": "All green"},
            {"status": "failed", "startedAt": 2000, "endedAt": 2010, "summary": "Nothing ran\n  for\u{0000}30 minutes"},
            {"status": "interrupted", "startedAt": 3000, "endedAt": 3010, "summary": long_reason},
            {"status": "failed", "startedAt": 4000, "endedAt": 4010, "summary": "   ", "error": "Quota exceeded"},
            {"status": "failed", "startedAt": 5000, "endedAt": 5010, "summary": " \u{0000} "}
        ]
    });
    let last = project_last_state(&doc, "msn_detail", &[], &HashMap::new()).unwrap();
    let history = last["history"].as_array().unwrap();
    assert_eq!(history.len(), 5);
    assert!(history[0].get("detail").is_none());
    assert_eq!(history[1]["detail"], "Nothing ran for 30 minutes");
    let bounded = history[2]["detail"].as_str().unwrap();
    assert!(bounded.ends_with('…'));
    assert_eq!(
        bounded.chars().count(),
        CALENDAR_HISTORY_DETAIL_MAX_CHARS + 1
    );
    assert_eq!(history[3]["detail"], "Quota exceeded");
    assert!(history[4].get("detail").is_none());
}
