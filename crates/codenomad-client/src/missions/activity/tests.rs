use super::*;
use crate::missions::codec::digest;

const ORDER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn observation() -> Value {
    json!({
        "context":{"id":"mission","projectID":"project","revision":9,"status":"active",
            "coordinatorSessionId":"coordinator","actors":[{"sessionId":"actor","title":"Léa 🦀",
                "location":{"directory":"/fixture"},"reportOwed":false,"callOpen":false,"taskContext":null}],
            "actorPage":{"order":ORDER,"offset":0,"end":1,"total":1},
            "discardedEvents":0,"controlUnavailable":false,"notificationUnavailable":false,"cleanupUnavailable":false,
            "control":null},
        "coverage":"unknown",
        "requests":{"state":"unknown","items":[]},
        "activity":{"actors":[],"family":{"state":"unknown","members":[]}}
    })
}

fn read(row: Value, phase: &str) -> Result<Activity> {
    let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
    backend.workspace = "workspace".into();
    let mut read = backend
        .mission_activity("project", "mission", 0, None)
        .unwrap();
    let row = row.to_string();
    let page = json!({"available":true,"version":1,"projectID":"project","source":"activity",
        "missionID":"mission","revision":9,"phase":phase,"observedAt":30,
        "discardedEvents":0,"controlUnavailable":false,"notificationUnavailable":false,"cleanupUnavailable":false,
        "page":{"digest":digest(std::slice::from_ref(&row)),"total":1,"pieces":[
            {"index":0,"offset":0,"characters":row.encode_utf16().count(),"text":row}]}});
    read.accept(page)?
        .ok_or_else(|| "missing observation".into())
}

#[test]
fn server_observation_lists_the_mission_actors() {
    let page = read(observation(), "observed").unwrap();
    assert_eq!(page.actors[0].session_id, "actor");
    assert_eq!(page.actors[0].title, "Léa 🦀");
    assert!(read(observation(), "context").is_err());
}
