use super::*;

#[test]
fn calendar_url_preserves_saved_server_relay_prefix_with_and_without_trailing_slash() {
    for base in [
        "http://127.0.0.1:8080/api/backends/build",
        "http://127.0.0.1:8080/api/backends/build/",
    ] {
        let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
        backend.base = base.into();
        backend.workspace = "ws_1".into();

        let list = calendar_url(&backend, None, None, Some("D:/repo")).unwrap();
        assert_eq!(
            list.as_str(),
            "http://127.0.0.1:8080/api/backends/build/api/workspaces/ws_1/missions/calendars?directory=D%3A%2Frepo"
        );
        let pause = calendar_url(
            &backend,
            Some("cal_50"),
            Some(CalendarAction::Pause),
            Some("D:/repo"),
        )
        .unwrap();
        assert_eq!(
            pause.as_str(),
            "http://127.0.0.1:8080/api/backends/build/api/workspaces/ws_1/missions/calendars/cal_50/pause?directory=D%3A%2Frepo"
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod http_limits {
    use super::*;
    use crate::missions::{ExecutionProfile, ModelRef};
    use serde_json::json;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    fn sample_save_request() -> CalendarSaveRequest {
        let profile = ExecutionProfile {
            agent: Some("build".into()),
            model: Some(ModelRef {
                provider_id: "anthropic".into(),
                id: "claude-sonnet".into(),
                variant: None,
            }),
        };
        CalendarSaveRequest {
            configuration: CalendarConfiguration {
                title: Some("Daily review".into()),
                objective: Some("Review open changes".into()),
                notes: None,
                template: Some(Template::Custom),
                profiles: Some(Profiles {
                    coordinator: Some(profile.clone()),
                    roles: Some(BTreeMap::from([("specialist".into(), profile)])),
                }),
                profile_choices: None,
                task_mode: Some(TaskMode::Native),
                coordinator_session_id: None,
                parent_id: None,
                launch: Some(LaunchPolicy {
                    when: vec![LaunchCriterion::Cron {
                        expression: "0 9 * * *".into(),
                        zone: "UTC".into(),
                    }],
                }),
                unattended: None,
            },
            directory: Some("D:/repo".into()),
            paused: None,
        }
    }

    #[derive(Clone, Debug)]
    struct RecordedRequest {
        method: String,
        target: String,
    }

    async fn spawn_server(
        handler: impl Fn(RecordedRequest) -> (u16, String) + Send + Sync + 'static,
    ) -> (
        String,
        Arc<Mutex<Vec<RecordedRequest>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}/");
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
                    let req = RecordedRequest {
                        method: parts.next().unwrap_or_default().to_owned(),
                        target: parts.next().unwrap_or_default().to_owned(),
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

    fn page_body(
        order: Option<&str>,
        offset: usize,
        end: usize,
        total: usize,
        paused_index: Option<usize>,
    ) -> (u16, String) {
        let rows: Vec<_> = (offset..end)
            .map(|n| {
                json!({
                    "id": format!("cal_{n}"),
                    "title": "Daily",
                    "paused": paused_index == Some(n),
                    "mission": {},
                    "rules": [{"automationID": "aut", "trigger": {"type": "every", "every": "1 hour"}, "tz": "UTC", "runCount": 0}]
                })
            })
            .collect();
        let mut payload = json!({ "calendars": rows });
        if let Some(order) = order {
            payload["window"] = json!({
                "order": order.repeat(43),
                "offset": offset,
                "end": end,
                "total": total,
            });
        }
        (200, payload.to_string())
    }

    #[test]
    fn continuation_non_200_preserves_typed_calendar_outcome() {
        run(async {
            for (status, body, expected) in [
                (
                    400,
                    json!({"error": "Invalid calendar window", "code": "calendar-input-invalid"})
                        .to_string(),
                    CalendarOutcome::InvalidInput,
                ),
                (
                    404,
                    json!({"message": "Not Found"}).to_string(),
                    CalendarOutcome::RouteUnavailable,
                ),
                (
                    404,
                    json!({"error": "Missing", "code": "calendar-missing"}).to_string(),
                    CalendarOutcome::Missing,
                ),
            ] {
                let (base, recorded, server) = spawn_server(move |req| {
                    if req.target.contains("offset=") {
                        (status, body.clone())
                    } else {
                        page_body(Some("a"), 0, 50, 51, None)
                    }
                })
                .await;
                let mut backend = Backend::unauthenticated(&base).unwrap();
                backend.workspace = "ws_1".into();
                assert_eq!(backend.mission_calendars(None).await.unwrap(), expected);
                server.abort();
                assert_eq!(recorded.lock().unwrap().len(), 2);
            }
        });
    }

    #[test]
    fn real_limit_50_and_51_calendars_and_expired_order_restart_execute_mutation_once() {
        run(async {
            for (prefix, trim_slash) in [
                ("", false),
                ("api/backends/build/", false),
                ("api/backends/build", true),
            ] {
                let expected_prefix = if prefix.is_empty() {
                    String::new()
                } else {
                    format!("/{}", prefix.trim_end_matches('/'))
                };
                let mutations = Arc::new(AtomicUsize::new(0));
                let phase = Arc::new(AtomicUsize::new(0));
                let mutations_bg = Arc::clone(&mutations);
                let phase_bg = Arc::clone(&phase);
                let expected_prefix_bg = expected_prefix.clone();
                let (base, recorded, server) = spawn_server(move |req| {
                    let list =
                        format!("{expected_prefix_bg}/api/workspaces/ws_1/missions/calendars");
                    let current = phase_bg.load(Ordering::SeqCst);
                    match (current, req.method.as_str()) {
                        // Phase 0: exact real limit of 50 calendars -> single complete page (no window).
                        (0, "GET") => {
                            assert_eq!(req.target, list);
                            page_body(None, 0, 50, 50, None)
                        }
                        // Phase 1: 51 calendars -> 2 pages (0..50, 50..51).
                        (1, "GET") if !req.target.contains("offset=") => {
                            page_body(Some("a"), 0, 50, 51, None)
                        }
                        (1, "GET") => {
                            assert_eq!(
                                req.target,
                                format!("{list}?offset=50&order={}", "a".repeat(43))
                            );
                            page_body(Some("a"), 50, 51, 51, None)
                        }
                        // Phase 2: pause cal_50 on 51 calendars; order expires before page 2 -> restart GET once only.
                        (2, "POST") => {
                            assert_eq!(req.target, format!("{list}/cal_50/pause"));
                            mutations_bg.fetch_add(1, Ordering::SeqCst);
                            page_body(Some("a"), 0, 50, 51, Some(50))
                        }
                        (2, "GET") if req.target.contains("order=a") => {
                            (503, json!({"code": "calendar-unavailable"}).to_string())
                        }
                        (2, "GET") if !req.target.contains("offset=") => {
                            page_body(Some("b"), 0, 50, 51, Some(50))
                        }
                        (2, "GET") => {
                            assert_eq!(
                                req.target,
                                format!("{list}?offset=50&order={}", "b".repeat(43))
                            );
                            page_body(Some("b"), 50, 51, 51, Some(50))
                        }
                        // Phase 3: save on 51 calendars; shrink to 50 before page 2 -> restarted GET finishes in 1 page (no window).
                        (3, "PUT") => {
                            assert_eq!(req.target, format!("{list}/cal_0"));
                            mutations_bg.fetch_add(1, Ordering::SeqCst);
                            page_body(Some("c"), 0, 50, 51, None)
                        }
                        (3, "GET") if req.target.contains("order=c") => {
                            (503, json!({"code": "calendar-unavailable"}).to_string())
                        }
                        (3, "GET") => {
                            assert_eq!(req.target, format!("{list}?directory=D%3A%2Frepo"));
                            page_body(None, 0, 50, 50, None)
                        }
                        _ => panic!("unexpected request phase={current} {req:?}"),
                    }
                })
                .await;

                let mut backend = Backend::unauthenticated(&base).unwrap();
                backend.base = if prefix.is_empty() {
                    base
                } else if trim_slash {
                    format!("{}{}", base.trim_end_matches('/'), expected_prefix)
                } else {
                    format!("{base}{prefix}")
                };
                backend.workspace = "ws_1".into();

                // 50 calendars (complete single page).
                let CalendarOutcome::Ok(rows) = backend.mission_calendars(None).await.unwrap()
                else {
                    panic!("expected 50 calendars");
                };
                assert_eq!(rows.len(), 50);

                // 51 calendars (2 pages).
                phase.store(1, Ordering::SeqCst);
                let CalendarOutcome::Ok(rows) = backend.mission_calendars(None).await.unwrap()
                else {
                    panic!("expected 51 calendars");
                };
                assert_eq!(rows.len(), 51);
                assert_eq!(rows[50].id, "cal_50");

                // Pause cal_50 with expired order on page 2 -> exactly 1 POST mutation + GET restart.
                phase.store(2, Ordering::SeqCst);
                let CalendarOutcome::Ok(rows) = backend
                    .control_mission_calendar("cal_50", CalendarAction::Pause, None)
                    .await
                    .unwrap()
                else {
                    panic!("expected 51 calendars after pause restart");
                };
                assert_eq!(mutations.load(Ordering::SeqCst), 1);
                assert_eq!(rows.len(), 51);
                assert!(rows[50].paused);

                // Save with 51 -> 50 shrink during page-2 expiration -> exactly 1 PUT mutation + single-page GET restart.
                phase.store(3, Ordering::SeqCst);
                let req = sample_save_request();
                let CalendarOutcome::Ok(rows) =
                    backend.save_mission_calendar("cal_0", &req).await.unwrap()
                else {
                    panic!("expected 50 calendars after shrink restart");
                };
                assert_eq!(mutations.load(Ordering::SeqCst), 2);
                assert_eq!(rows.len(), 50);

                server.abort();
                let log = recorded.lock().unwrap();
                assert_eq!(log.iter().filter(|r| r.method == "POST").count(), 1);
                assert_eq!(log.iter().filter(|r| r.method == "PUT").count(), 1);
            }
        });
    }
}
