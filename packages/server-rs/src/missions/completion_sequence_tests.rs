use super::*;

#[test]
fn completed_pass_changes_identity_only_on_a_new_launch_even_after_history_rollover() {
    let mut doc = child_draft_doc();
    doc["status"] = json!("idle");
    let run = |n: u64| {
        json!({
            "id": format!("run_{n}"), "trigger": "schedule", "scheduleID": "sch_0",
            "status": "completed", "startedAt": 2000 + n * 10, "endedAt": 2001 + n * 10
        })
    };
    doc["runs"] = Value::Array((1..=30).map(run).collect());
    doc["launches"] = json!(30);
    doc["revision"] = json!(61);
    doc["updatedAt"] = json!(2301);
    let first = project_summary(&doc);
    assert_eq!(first["status"], "completed");
    assert_eq!(first["finishSequence"], 30);

    doc["title"] = json!("Renamed");
    doc["notes"] = json!("Edited between runs");
    doc["schedules"][0]["lastOutcome"] = json!("skipped");
    doc["revision"] = json!(63);
    doc["updatedAt"] = json!(2305);
    assert_eq!(project_summary(&doc)["finishSequence"], first["finishSequence"]);

    doc["runs"] = Value::Array((2..=31).map(run).collect());
    doc["launches"] = json!(31);
    doc["revision"] = json!(65);
    doc["updatedAt"] = json!(2311);
    let next = project_summary(&doc);
    assert_eq!(next["status"], "completed");
    assert_eq!(next["finishSequence"], 31);
}

#[test]
fn a_document_without_a_launch_total_keeps_its_identity_when_the_counter_is_backfilled() {
    let mut doc = child_draft_doc();
    assert!(project_summary(&doc)["finishSequence"].is_null());
    doc["status"] = json!("idle");
    doc["runs"] = json!([
        {"id":"run_1","trigger":"schedule","status":"completed","startedAt":1500,"endedAt":1600},
        {"id":"run_2","trigger":"schedule","status":"skipped","startedAt":1700}
    ]);
    assert_eq!(project_summary(&doc)["finishSequence"], 1);
    doc["launches"] = json!(1);
    doc["notes"] = json!("First edit");
    doc["revision"] = json!(2);
    assert_eq!(project_summary(&doc)["finishSequence"], 1);
}

#[test]
fn only_completed_missions_with_a_positive_launch_count_have_a_finish_sequence() {
    let mut doc = child_draft_doc();
    doc["status"] = json!("completed");
    doc["launches"] = json!(0);
    assert!(project_summary(&doc)["finishSequence"].is_null());

    doc["launches"] = json!(1);
    for status in ["running", "failed", "stopped"] {
        doc["status"] = json!(status);
        assert!(project_summary(&doc)["finishSequence"].is_null());
    }
}
