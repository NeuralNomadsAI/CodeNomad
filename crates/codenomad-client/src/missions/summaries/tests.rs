use super::*;
use serde_json::{Value, json};

fn row(changes: Value) -> Value {
    let mut row = json!({
        "id": "msn_one", "parentID": null, "title": "T", "excerpt": "Objective", "status": "running",
        "scheduled": false, "open": false, "lastOutcome": null, "passes": 0, "steps": 2,
        "sessionID": "ses_one", "revision": 3, "updatedAt": 4,
    });
    for (key, value) in changes.as_object().unwrap() {
        row[key] = value.clone();
    }
    row
}

fn derived(changes: Value) -> Summary {
    summary(serde_json::from_value(row(changes)).unwrap())
}

#[test]
fn a_row_derives_its_status_finish_title_and_coordinator() {
    use RunState::{Paused, Prepared, Running};
    use Status::{Active, Completed, Failed, Stopped};
    // status, scheduled, open, lastOutcome, derived status and run state
    for (status, scheduled, open, outcome, expected) in [
        ("draft", false, false, None, (Active, Prepared)),
        ("running", true, true, Some("failed"), (Active, Running)),
        ("idle", false, false, Some("failed"), (Failed, Running)),
        ("idle", true, false, Some("stopped"), (Stopped, Running)),
        (
            "idle",
            true,
            false,
            Some("interrupted"),
            (Completed, Running),
        ),
        ("idle", true, false, None, (Active, Prepared)),
        (
            "paused",
            true,
            false,
            Some("completed"),
            (Completed, Running),
        ),
        ("paused", true, false, None, (Active, Prepared)),
        ("paused", true, true, Some("completed"), (Active, Paused)),
        ("paused", false, false, Some("completed"), (Active, Paused)),
        ("stopped", false, false, None, (Stopped, RunState::Stopped)),
        ("completed", false, false, None, (Completed, Running)),
        ("failed", false, false, None, (Failed, Running)),
        ("unknown", false, false, None, (Active, Running)),
    ] {
        let found = derived(json!({
            "status": status, "scheduled": scheduled, "open": open, "lastOutcome": outcome,
            "passes": 5,
        }));
        let case = format!("{status} {scheduled} {open} {outcome:?}");
        assert_eq!((found.status, found.run_state.unwrap()), expected, "{case}");
        let finish = (expected.0 == Completed).then_some(5);
        assert_eq!(found.finish_sequence, finish, "{case}");
    }
    assert_eq!(
        derived(json!({"status": "completed"})).finish_sequence,
        None
    );

    let found = derived(json!({"title": format!("  {}😀 ", "a".repeat(59))}));
    assert_eq!(found.title.as_deref(), Some("a".repeat(59).as_str()));
    assert_eq!(derived(json!({"title": "  "})).title, None);
    assert_eq!(derived(json!({"title": null})).title, None);
    assert_eq!(found.objective, "Objective");
    assert_eq!(found.coordinator_session_id, "ses_one");
    assert_eq!(found.task_count, Some(2));
    let found = derived(json!({"id": "m".repeat(240), "sessionID": null}));
    assert_eq!(
        found.coordinator_session_id,
        format!("pending:{}", "m".repeat(232))
    );

    let answer = |missions| {
        decode(
            serde_json::from_value(json!({"projectID": "project", "missions": missions})).unwrap(),
        )
    };
    assert!(answer(vec![row(json!({}))]).is_ok());
    assert!(answer(vec![row(json!({})), row(json!({}))]).is_err());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn one_get_answers_the_list_and_tells_why_it_could_not() {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut backend =
        Backend::unauthenticated(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    backend.workspace = "workspace".into();
    let mut added = row(json!({}));
    added["addedLater"] = json!(true);
    let answers = [
        (
            "200 OK",
            json!({"projectID": "project", "missions": [added], "addedLater": 1}),
        ),
        ("409 Conflict", json!({})),
        ("401 Unauthorized", json!({})),
        // An older server, directly and behind its server-device route catalog.
        ("404 Not Found", json!({"code": "mission-not-found"})),
        ("404 Not Found", json!({"error": "Not found"})),
        // A current server's own 404, and the relay's.
        ("404 Not Found", json!({"error": "Workspace unavailable"})),
        ("404 Not Found", json!({"error": "unreachable"})),
        // Missions the server does not hold yet: an older CodeNomad by its code, then any other reason.
        (
            "503 Service Unavailable",
            json!({"error": "close it", "code": "older-codenomad-running"}),
        ),
        (
            "503 Service Unavailable",
            json!({"error": "OpenCode is loading"}),
        ),
    ];
    let worker = std::thread::spawn(move || {
        for (status, body) in answers {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = BufReader::new(&mut socket);
            let mut line = String::new();
            request.read_line(&mut line).unwrap();
            assert_eq!(
                line.trim_end(),
                "GET /api/workspaces/workspace/missions/v3/summaries HTTP/1.1"
            );
            while line != "\r\n" {
                line.clear();
                assert!(request.read_line(&mut line).unwrap() > 0);
            }
            let body = body.to_string();
            write!(
                socket,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let page = backend.mission_summaries().await.unwrap();
            assert_eq!(page.project_id, "project");
            assert_eq!(page.rows[0].id, "msn_one");
            let changed = backend.mission_summaries().await.unwrap_err();
            assert!(changed.is::<DirectoryChanged>());
            let expired = backend.mission_summaries().await.unwrap_err();
            assert!(super::super::is_auth_expired(&expired));
            for outdated in [true, true, false, false] {
                let error = backend.mission_summaries().await.unwrap_err();
                assert_eq!(error.is::<ServerOutdated>(), outdated);
            }
            for (older, reason) in [(true, "close it"), (false, "OpenCode is loading")] {
                let error = backend.mission_summaries().await.unwrap_err();
                let held = error.downcast_ref::<Held>().unwrap();
                assert_eq!((held.older, held.reason.as_str()), (older, reason));
            }
        });
    worker.join().unwrap();
}
