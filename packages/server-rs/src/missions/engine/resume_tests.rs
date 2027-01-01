use codenomad_missions::{NewMission, PauseReason, Status as MissionStatus};
use serde_json::{Value, json};

use super::tests::{SESSION, launched};

/// A coordinator paused by interruption can read its pause reason and resume itself when asked.
#[tokio::test]
async fn a_paused_coordinator_can_read_its_pause_reason_and_resume_itself() {
    let new = NewMission { project: "prj".into(), session: Some(SESSION.into()), ..Default::default() };
    let mut f = launched("missions-engine-self-resume", new).await;
    {
        let mut store = f.engine.store.lock().unwrap();
        let pass = store.current_pass(&f.mission).unwrap().unwrap().id;
        let opening = store.prepare_opening(&pass, SESSION, "start", 2).unwrap();
        store.confirm_turn(&opening.message, 2).unwrap();
    }
    f.stop("msg_interrupted", "interrupted");
    f.tick().await;
    assert_eq!(f.state(), (MissionStatus::Paused, Some(PauseReason::Interrupted)));

    let step = json!({ "key": "a", "title": "A", "role": "builder", "brief": "Do A" });
    let planned = f.call(SESSION, "plan", json!({ "set": [step] })).await;
    assert_ne!(planned["isError"], true, "{planned}");

    let read = f.call(SESSION, "read", Value::Null).await["structuredContent"].clone();
    assert_eq!((&read["status"], &read["paused"]), (&json!("paused"), &json!("interrupted")), "{read}");

    let refused = f.call(SESSION, "start", json!({ "step": "a" })).await;
    assert_eq!(refused["isError"], true, "{refused}");
    let refused_text = refused["content"][0]["text"].as_str().unwrap_or_default();
    assert!(refused_text.contains("tools.missions.control"), "{refused}");

    let resumed = f.call(SESSION, "control", json!({ "mission": f.mission, "action": "resume" })).await;
    assert_ne!(resumed["isError"], true, "{resumed}");
    assert_eq!(resumed["structuredContent"]["status"], "running", "{resumed}");
    assert_eq!(f.state(), (MissionStatus::Running, None));

    let read = f.call(SESSION, "read", Value::Null).await["structuredContent"].clone();
    assert_eq!(read["status"], "running", "{read}");
    assert!(read.get("paused").is_none(), "{read}");

    let started = f.call(SESSION, "start", json!({ "step": "a" })).await;
    assert_ne!(started["isError"], true, "{started}");

    // The saved turn for the interrupted stop prevents the next tick from re-pausing.
    f.tick().await;
    assert_eq!(f.state(), (MissionStatus::Running, None));
}
