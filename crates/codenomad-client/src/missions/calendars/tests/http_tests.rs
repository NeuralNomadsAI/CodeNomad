use super::*;
use serde_json::json;
use std::sync::{Arc, Mutex};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[derive(Clone, Debug)]
struct RecordedRequest {
    method: String,
    target: String,
    body: String,
}

async fn spawn_calendar_server(
    handler: impl Fn(RecordedRequest) -> (u16, String) + Send + Sync + 'static,
) -> (
    String,
    Arc<Mutex<Vec<RecordedRequest>>>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let log = recorded.clone();
    let handler = Arc::new(handler);
    let handle = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let log = log.clone();
            let handler = handler.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let header_end = loop {
                    let Ok(n) = stream.read(&mut chunk).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                let content_length = head
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                while buf.len() < header_end + content_length {
                    let Ok(n) = stream.read(&mut chunk).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let mut parts = head.lines().next().unwrap_or_default().split_whitespace();
                let method = parts.next().unwrap_or_default().to_owned();
                let target = parts.next().unwrap_or_default().to_owned();
                let body = String::from_utf8_lossy(
                    &buf[header_end..(header_end + content_length).min(buf.len())],
                )
                .into_owned();
                let req = RecordedRequest {
                    method,
                    target,
                    body,
                };
                log.lock().unwrap().push(req.clone());
                let (status, payload) = handler(req);
                let response = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    (base, recorded, handle)
}

fn run<F: std::future::Future<Output = ()>>(future: F) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future);
}

fn calendar_page(order: &str, offset: usize, end: usize, total: usize) -> (u16, String) {
    let rows: Vec<_> = (offset..end)
        .map(|n| json!({
            "id":format!("cal_{n}"), "title":"Daily", "paused":n == 1 && order == "b", "mission":{},
            "rules":[{"automationID":"aut","trigger":{"type":"every","every":"1 hour"},"tz":"UTC","runCount":0}]
        }))
        .collect();
    (
        200,
        json!({"calendars":rows, "window":{
            "order":order.repeat(43), "offset":offset, "end":end, "total":total
        }})
        .to_string(),
    )
}

#[test]
fn calendar_save_restarts_only_the_read_once_when_the_order_expires() {
    run(async {
        for expires_again in [false, true] {
            let (base, recorded, server) = spawn_calendar_server(move |req| {
                if req.method == "PUT" {
                    calendar_page("a", 0, 50, 51)
                } else if !req.target.contains("offset=") {
                    calendar_page("b", 0, 50, 51)
                } else if expires_again || req.target.contains("order=a") {
                    (503, json!({"code":"calendar-unavailable"}).to_string())
                } else {
                    calendar_page("b", 50, 51, 51)
                }
            })
            .await;
            let mut backend = Backend::unauthenticated(&base).unwrap();
            backend.workspace = "ws_1".into();
            let request = CalendarSaveRequest {
                configuration: sample_configuration(vec![cron("0 9 * * *", "UTC")]),
                directory: Some("D:/repo".into()),
                paused: None,
            };
            let result = backend
                .save_mission_calendar("cal_0", &request)
                .await
                .unwrap();
            server.abort();
            let log = recorded.lock().unwrap();
            let list = "/api/workspaces/ws_1/missions/calendars?directory=D%3A%2Frepo";
            assert_eq!(log.len(), 4);
            assert_eq!(log[0].method, "PUT");
            assert!(log[1..].iter().all(|req| req.method == "GET"));
            assert_eq!(
                log[1].target,
                format!("{list}&offset=50&order={}", "a".repeat(43))
            );
            assert_eq!(log[2].target, list);
            assert_eq!(
                log[3].target,
                format!("{list}&offset=50&order={}", "b".repeat(43))
            );
            if expires_again {
                assert_eq!(result, CalendarOutcome::Unavailable);
            } else {
                let CalendarOutcome::Ok(rows) = result else {
                    panic!("missing refreshed calendars")
                };
                assert_eq!(rows.len(), 51);
                assert!(rows[1].paused);
                assert_eq!(rows[50].id, "cal_50");
            }
        }
    });
}

#[test]
fn calendar_reads_never_expand_a_target_or_retry_unrelated_errors() {
    run(async {
        let unavailable = r#"{"code":"calendar-unavailable"}"#;
        for (initial, status, body, expected) in [
            (true, 503, unavailable, CalendarOutcome::Unavailable),
            (false, 401, "Unauthorized", CalendarOutcome::AuthExpired),
            (false, 409, unavailable, CalendarOutcome::Unavailable),
            (false, 503, "{}", CalendarOutcome::Unavailable),
        ] {
            let (base, recorded, server) = spawn_calendar_server(move |req| {
                if initial || req.target.contains("offset=") {
                    (status, body.into())
                } else {
                    calendar_page("a", 0, 1, 2)
                }
            })
            .await;
            let mut backend = Backend::unauthenticated(&base).unwrap();
            backend.workspace = "ws_1".into();
            assert_eq!(backend.mission_calendars(None).await.unwrap(), expected);
            let targeted = backend.mission_calendar_for("msn_1").await;
            if initial {
                assert_eq!(targeted.unwrap(), CalendarOutcome::Unavailable);
            } else {
                assert!(targeted.is_err());
            }
            server.abort();
            assert_eq!(recorded.lock().unwrap().len(), if initial { 2 } else { 3 });
        }
    });
}

#[test]
fn a_calendar_read_stops_before_request_257_even_after_a_restart() {
    run(async {
        let restarted = std::sync::atomic::AtomicBool::new(false);
        let (base, recorded, server) = spawn_calendar_server(move |request| {
            let offset = request
                .target
                .split_once("?offset=")
                .map_or(0, |(_, query)| {
                    query.split('&').next().unwrap().parse::<usize>().unwrap()
                });
            if offset == 1 && !restarted.swap(true, std::sync::atomic::Ordering::Relaxed) {
                return (503, json!({"code":"calendar-unavailable"}).to_string());
            }
            calendar_page("a", offset, offset + 1, 257)
        })
        .await;
        let mut backend = Backend::unauthenticated(&base).unwrap();
        backend.workspace = "ws_1".into();
        assert!(backend.mission_calendars(None).await.is_err());
        server.abort();
        assert_eq!(recorded.lock().unwrap().len(), 256);
    });
}

#[test]
fn calendar_windows_cross_four_mib_without_repeating_a_mutation_or_mixing_orders() {
    run(async {
        for changed in [false, true] {
            let (base, recorded, server) = spawn_calendar_server(move |req| {
                let offset = if req.method == "POST" { 0 } else { 35 };
                let order = if changed && offset == 35 { "b" } else { "a" }.repeat(43);
                let rows: Vec<_> = (offset..offset + 35)
                    .map(|n| json!({
                        "id":format!("cal_{n}"),"missionID":format!("msn_{n}"),"title":"Daily","paused":true,
                        "mission":{"objective":"例".repeat(20_000)},
                        "rules":[{"automationID":"aut","trigger":{"type":"every","every":"1 hour"},"tz":"UTC","runCount":0}]
                    }))
                    .collect();
                (200, json!({"calendars":rows,"window":{"order":order,"offset":offset,"end":offset+35,"total":70}}).to_string())
            }).await;
            let mut backend = Backend::unauthenticated(&base).unwrap();
            backend.workspace = "ws_1".into();
            let result = backend
                .control_mission_calendar("cal_1", CalendarAction::Pause, None)
                .await;
            if changed {
                assert!(result.is_err());
            } else {
                let CalendarOutcome::Ok(rows) = result.unwrap() else {
                    panic!("missing calendars")
                };
                assert_eq!(rows.len(), 70);
                assert_eq!(rows[69].mission.objective, Some("例".repeat(20_000)));
            }
            server.abort();
            let log = recorded.lock().unwrap();
            assert_eq!(log.len(), 2);
            assert_eq!(log[1].method, "GET");
            assert!(
                log[1]
                    .target
                    .ends_with(&format!("?offset=35&order={}", "a".repeat(43)))
            );
        }
    });
}

#[test]
fn programmed_calendar_rejects_only_confirmed_revision_conflicts() {
    run(async {
        let (base, recorded, server) = spawn_calendar_server(|req| {
            let code = if req.target.ends_with("/resume") {
                "revision-conflict"
            } else {
                "calendar-unavailable"
            };
            (409, json!({"code":code}).to_string())
        })
        .await;
        let mut backend = Backend::unauthenticated(&base).unwrap();
        backend.workspace = "ws_1".into();
        for (action, outcome) in [
            (CalendarAction::Resume, LifecycleOutcome::Rejected),
            (CalendarAction::Pause, LifecycleOutcome::Unconfirmed),
        ] {
            assert_eq!(
                backend
                    .control_mission_calendar_at_revision("cal_review", action, "msn_a", 8)
                    .await
                    .unwrap(),
                outcome
            );
        }
        server.abort();
        let log = recorded.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(
            serde_json::from_str::<Value>(&log[0].body).unwrap(),
            json!({"missionID":"msn_a","expectedRevision":8})
        );
    });
}

#[test]
fn calendar_http_crud_pause_resume_and_error_codes_match_server_routes() {
    run(async {
        let state = Arc::new(Mutex::new((false, false, false)));
        let st = state.clone();
        let (base, recorded, server) = spawn_calendar_server(move |req| {
            let mut guard = st.lock().unwrap();
            match (req.method.as_str(), req.target.as_str()) {
                ("GET", t) if t.starts_with("/api/workspaces/ws_1/missions/calendars") => {
                    if guard.2 {
                        return (401, "Unauthorized".into());
                    }
                    if !guard.0 {
                        return (200, json!({"calendars": []}).to_string());
                    }
                    (
                        200,
                        json!({"calendars": [{
                            "id": "cal_review",
                            "title": "Daily review",
                            "paused": guard.1,
                            "missionID": "msn_prepared",
                            "launch": {"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]},
                            "mission": {"title": "Daily review", "objective": "Review open changes", "template": "custom", "taskMode": "native", "coordinatorGoal": true},
                            "rules": [{"automationID": "aut_1", "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"}, "tz": "UTC", "runCount": 0}]
                        }]})
                        .to_string(),
                    )
                }
                ("PUT", "/api/workspaces/ws_1/missions/calendars/cal_review") => {
                    let parsed: Value = serde_json::from_str(&req.body).unwrap();
                    assert!(parsed["configuration"].get("coordinatorGoal").is_none());
                    assert_eq!(parsed["directory"], json!("D:/repo with space"));
                    guard.0 = true;
                    (
                        200,
                        json!({"calendars": [{
                            "id": "cal_review",
                            "title": "Daily review",
                            "paused": guard.1,
                            "missionID": "msn_prepared",
                            "launch": parsed["configuration"]["launch"],
                            "mission": {"title": "Daily review", "objective": "Review open changes", "template": "custom", "taskMode": "native", "coordinatorGoal": true},
                            "rules": [{"automationID": "aut_1", "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"}, "tz": "UTC", "runCount": 0}]
                        }]})
                        .to_string(),
                    )
                }
                ("PUT", "/api/workspaces/ws_1/missions/calendars/cal_bad") => (
                    422,
                    json!({"error": "Launch criteria a calendar cannot carry", "code": "calendar-unsupported", "reason": "event"}).to_string(),
                ),
                ("POST", t)
                    if t.starts_with(
                        "/api/workspaces/ws_1/missions/calendars/cal_review/pause",
                    ) =>
                {
                    guard.1 = true;
                    (
                        200,
                        json!({"calendars": [{
                            "id": "cal_review",
                            "title": "Daily review",
                            "paused": true,
                            "missionID": "msn_prepared",
                            "mission": {"objective": "Review open changes", "template": "custom"},
                            "rules": [{"automationID": "aut_1", "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"}, "tz": "UTC", "runCount": 0}]
                        }]})
                        .to_string(),
                    )
                }
                ("POST", t)
                    if t.starts_with(
                        "/api/workspaces/ws_1/missions/calendars/cal_review/resume",
                    ) =>
                {
                    guard.1 = false;
                    (
                        200,
                        json!({"calendars": [{
                            "id": "cal_review",
                            "title": "Daily review",
                            "paused": false,
                            "missionID": "msn_prepared",
                            "mission": {"objective": "Review open changes", "template": "custom"},
                            "rules": [{"automationID": "aut_1", "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"}, "tz": "UTC", "runCount": 0}]
                        }]})
                        .to_string(),
                    )
                }
                ("DELETE", t)
                    if t.starts_with("/api/workspaces/ws_1/missions/calendars/cal_review") =>
                {
                    if !guard.0 {
                        return (
                            404,
                            json!({"error": "Mission calendar not found", "code": "calendar-missing"}).to_string(),
                        );
                    }
                    guard.0 = false;
                    (200, json!({"calendars": []}).to_string())
                }
                _ => (
                    503,
                    json!({"error": "Mission calendars unavailable", "code": "calendar-unavailable"}).to_string(),
                ),
            }
        })
        .await;

        let mut backend = Backend::unauthenticated(&base).unwrap();
        backend.workspace = "ws_1".into();

        // Empty list initially.
        assert_eq!(
            backend
                .mission_calendars(Some("D:/repo with space"))
                .await
                .unwrap(),
            CalendarOutcome::Ok(vec![])
        );

        // Save prepares the Mission before first launch.
        let save_req = CalendarSaveRequest {
            configuration: sample_configuration(vec![cron("0 9 * * *", "UTC")]),
            directory: Some("D:/repo with space".into()),
            paused: None,
        };
        let CalendarOutcome::Ok(saved) = backend
            .save_mission_calendar("cal_review", &save_req)
            .await
            .unwrap()
        else {
            panic!("expected saved calendar");
        };
        assert_eq!(saved.len(), 1);
        assert!(saved[0].is_awaiting_first_launch(&sample_summary(
            "msn_prepared",
            Status::Active,
            Some(RunState::Prepared),
        )));
        assert_eq!(saved[0].current_mission_id(), Some("msn_prepared"));

        // Pause & resume with directory query parameter.
        let CalendarOutcome::Ok(paused) = backend
            .control_mission_calendar(
                "cal_review",
                CalendarAction::Pause,
                Some("D:/repo with space"),
            )
            .await
            .unwrap()
        else {
            panic!("expected paused");
        };
        assert!(paused[0].paused);

        let CalendarOutcome::Ok(resumed) = backend
            .control_mission_calendar(
                "cal_review",
                CalendarAction::Resume,
                Some("D:/repo with space"),
            )
            .await
            .unwrap()
        else {
            panic!("expected resumed");
        };
        assert!(!resumed[0].paused);

        // Unsupported criteria returns typed 422 reason.
        let unsupported_req = CalendarSaveRequest {
            configuration: sample_configuration(vec![LaunchCriterion::MissionCompleted {
                mission_id: "msn_other".into(),
            }]),
            directory: None,
            paused: None,
        };
        assert_eq!(
            backend
                .save_mission_calendar("cal_bad", &unsupported_req)
                .await
                .unwrap(),
            CalendarOutcome::Unsupported(CalendarUnsupportedReason::Event)
        );

        // Delete with directory query parameter succeeds, then second delete reports Missing.
        assert_eq!(
            backend
                .delete_mission_calendar("cal_review", Some("D:/repo with space"))
                .await
                .unwrap(),
            CalendarOutcome::Ok(vec![])
        );
        assert_eq!(
            backend
                .delete_mission_calendar("cal_review", Some("D:/repo with space"))
                .await
                .unwrap(),
            CalendarOutcome::Missing
        );

        // 401 returns AuthExpired even with plain-text body.
        state.lock().unwrap().2 = true;
        assert_eq!(
            backend.mission_calendars(None).await.unwrap(),
            CalendarOutcome::AuthExpired
        );

        // Verify URL query encoding for directory on GET, POST (pause/resume), and DELETE.
        let log = recorded.lock().unwrap();
        assert_eq!(
            log[0].target,
            "/api/workspaces/ws_1/missions/calendars?directory=D%3A%2Frepo+with+space"
        );
        assert_eq!(
            log[2].target,
            "/api/workspaces/ws_1/missions/calendars/cal_review/pause?directory=D%3A%2Frepo+with+space"
        );
        assert_eq!(
            log[3].target,
            "/api/workspaces/ws_1/missions/calendars/cal_review/resume?directory=D%3A%2Frepo+with+space"
        );
        assert_eq!(
            log[5].target,
            "/api/workspaces/ws_1/missions/calendars/cal_review?directory=D%3A%2Frepo+with+space"
        );

        server.abort();
    });
}
