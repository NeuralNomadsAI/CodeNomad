use super::{TestServer, test_backend};
use crate::agent_api::*;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

#[test]
fn session_inactive_at_enforces_shared_budget_across_active_and_session_reads() {
    let session_requested = Arc::new(AtomicBool::new(false));
    let session_requested_srv = session_requested.clone();
    let server = TestServer::spawn(move |line, gate| {
        if line.contains("/session/active?") {
            // Consume more than half of the 900 ms shared budget.
            gate.wait(Duration::from_millis(500));
            r#"{"data":{}}"#.into()
        } else if line.contains("/session/ses_idle HTTP") {
            session_requested_srv.store(true, Ordering::SeqCst);
            // Reply with a valid idle root session after 700 ms: longer than the remaining
            // ~400 ms shared budget, but shorter than a fresh 900 ms budget.
            gate.wait(Duration::from_millis(700));
            r#"{"data":{"id":"ses_idle","location":{"directory":"/repo"},"time":{"busy":1,"idle":2}}}"#.into()
        } else {
            r#"{"data":{}}"#.into()
        }
    });
    let backend = test_backend(server.addr, "ses_idle");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let inactive =
        rt.block_on(backend.session_inactive_at_within("/repo", Duration::from_millis(900)));
    assert!(
        session_requested.load(Ordering::SeqCst),
        "GET /session/{{id}} must be dispatched after GET /session/active"
    );
    assert!(
        !inactive,
        "session verification exceeding the remaining shared deadline must time out instead of receiving a fresh budget"
    );
}

#[test]
fn model_action_enforces_shared_budget_across_session_and_catalog() {
    let model_requested = Arc::new(AtomicBool::new(false));
    let post_requested = Arc::new(AtomicBool::new(false));
    let current_model = Arc::new(Mutex::new("m0".to_owned()));
    let session_reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let model_requested_srv = model_requested.clone();
    let post_requested_srv = post_requested.clone();
    let current_model_srv = current_model.clone();
    let session_reads_srv = session_reads.clone();
    let server = TestServer::spawn(move |line, gate| {
        if line.starts_with("GET ") && line.contains("/session/ses_m_budget HTTP") {
            if session_reads_srv.fetch_add(1, Ordering::SeqCst) == 0 {
                gate.wait(Duration::from_millis(500));
            }
            let model = current_model_srv.lock().unwrap().clone();
            format!(
                r#"{{"data":{{"id":"ses_m_budget","location":{{"directory":"/repo"}},"model":{{"id":"{model}","providerID":"p1"}},"time":{{"busy":0,"idle":1}}}}}}"#
            )
        } else if line.starts_with("GET ") && line.contains("/api/model?") {
            model_requested_srv.store(true, Ordering::SeqCst);
            // Reply with a matching model after 700 ms: exceeds the remaining ~400 ms shared
            // deadline under a 900 ms budget, but succeeds under a fresh 900 ms or 2000 ms budget.
            gate.wait(Duration::from_millis(700));
            r#"{"data":[{"id":"m1","providerID":"p1","name":"Model 1","enabled":true,"cost":[{"input":0,"output":0}]}]}"#.into()
        } else if line.starts_with("POST ") && line.contains("/session/ses_m_budget/model HTTP") {
            post_requested_srv.store(true, Ordering::SeqCst);
            *current_model_srv.lock().unwrap() = "m1".into();
            r#"{"ok":true}"#.into()
        } else {
            r#"{"ok":true}"#.into()
        }
    });
    let backend = test_backend(server.addr, "ses_m_budget");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let result = rt.block_on(backend.action_model_within(
        &json!({"id":"m1","providerID":"p1"}),
        Duration::from_millis(900),
    ));
    assert!(
        model_requested.load(Ordering::SeqCst),
        "GET /api/model must be dispatched during Action::Model precondition check"
    );
    assert!(
        !post_requested.load(Ordering::SeqCst),
        "POST /model must never be dispatched when GET /api/model exceeds the shared deadline"
    );
    assert!(
        result.is_err(),
        "model catalog exceeding the remaining shared deadline must fail Action::Model"
    );

    // Positive control with the exact same server delays (500 ms + 700 ms = 1200 ms) under a
    // sufficient 2000 ms shared budget: proves POST + confirmation succeed when budget suffices.
    model_requested.store(false, Ordering::SeqCst);
    session_reads.store(0, Ordering::SeqCst);
    let (confirmed, _) = rt
        .block_on(backend.action_model_within(
            &json!({"id":"m1","providerID":"p1"}),
            Duration::from_millis(2000),
        ))
        .expect("Action::Model must succeed when the shared budget covers session + catalog");
    assert!(model_requested.load(Ordering::SeqCst));
    assert!(post_requested.load(Ordering::SeqCst));
    assert_eq!(*current_model.lock().unwrap(), "m1");
    assert_eq!(
        confirmed.current,
        Some(json!({"id":"m1","providerID":"p1"}))
    );
}

#[test]
fn notification_session_enforces_shared_budget_across_session_and_pending_read() {
    let form_requested = Arc::new(AtomicBool::new(false));
    let form_requested_srv = form_requested.clone();
    let server = TestServer::spawn(move |line, gate| {
        if line.contains("/session/ses_notif/form") {
            form_requested_srv.store(true, Ordering::SeqCst);
            gate.wait(Duration::from_millis(700));
            r#"{"data":[{"id":"form_1","sessionID":"ses_notif","title":"Q","fields":[{"id":"q1","label":"Proceed?","type":"text"}]}]}"#
                .into()
        } else if line.contains("/session/ses_notif HTTP") {
            gate.wait(Duration::from_millis(500));
            r#"{"data":{"id":"ses_notif","title":"Notify","location":{"directory":"/repo"}}}"#
                .into()
        } else {
            r#"{"data":[]}"#.into()
        }
    });
    let backend = test_backend(server.addr, "ses_notif");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let timed_out = rt.block_on(
        backend.notification_session_within(Some((true, "form_1")), Duration::from_millis(900)),
    );
    assert!(form_requested.load(Ordering::SeqCst));
    assert!(
        timed_out.is_none(),
        "pending read exceeding remaining shared budget must fail notification_session"
    );
    let ok = rt.block_on(
        backend.notification_session_within(Some((true, "form_1")), Duration::from_millis(2000)),
    );
    assert_eq!(ok.as_deref(), Some("Notify"));
}

#[test]
fn permissions_and_forms_snapshots_read_only_their_own_endpoint() {
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_srv = seen.clone();
    let server = TestServer::spawn(move |line, _| {
        seen_srv.lock().unwrap().push(line.clone());
        if line.contains("/session/ses_split/permission") {
            r#"{"data":[{"id":"perm_1","sessionID":"ses_split","action":"bash","resources":["git status"]}]}"#.into()
        } else if line.contains("/session/ses_split/form") {
            r#"{"data":[{"id":"form_1","sessionID":"ses_split","title":"Confirm","fields":[{"id":"q1","label":"Proceed?","type":"text"}]}]}"#.into()
        } else {
            r#"{"data":[]}"#.into()
        }
    });
    let backend = test_backend(server.addr, "ses_split");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let perms = rt.block_on(backend.permissions_snapshot()).unwrap();
    assert_eq!(perms.rows.len(), 1);
    assert!(!perms.truncated);
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert!(seen.lock().unwrap()[0].contains("/session/ses_split/permission"));
    let forms = rt.block_on(backend.forms_snapshot()).unwrap();
    assert_eq!(forms.forms.len(), 1);
    let requests = seen.lock().unwrap().clone();
    assert!(
        requests
            .iter()
            .any(|line| line.contains("/session/ses_split/form")),
        "forms_snapshot must read session form endpoint: {requests:?}"
    );
    assert!(
        !requests
            .iter()
            .skip(1)
            .any(|line| line.contains("/permission") || line.contains("/model")),
        "forms_snapshot must not read unrelated permission or model endpoints: {requests:?}"
    );
}

#[test]
fn model_action_checks_only_session_and_models_without_permission_or_form_reads() {
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_server = seen.clone();
    let current_model = Arc::new(Mutex::new("m0".to_owned()));
    let current_model_server = current_model.clone();
    let server = TestServer::spawn(move |line, _| {
        seen_server.lock().unwrap().push(line.clone());
        if line.starts_with("GET ") && line.contains("/api/model?") {
            r#"{"data":[{"id":"m1","providerID":"p1","name":"Model 1","enabled":true,"cost":[{"input":0,"output":0}]}]}"#.into()
        } else if line.starts_with("POST ") && line.contains("/session/ses_m/model") {
            *current_model_server.lock().unwrap() = "m1".into();
            r#"{"ok":true}"#.into()
        } else {
            let model = current_model_server.lock().unwrap().clone();
            format!(
                r#"{{"data":{{"id":"ses_m","location":{{"directory":"/repo"}},"model":{{"id":"{model}","providerID":"p1","variant":"default"}},"time":{{"busy":0,"idle":1}}}}}}"#
            )
        }
    });
    let backend = test_backend(server.addr, "ses_m");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let requested = json!({"id":"m1","providerID":"p1"});
    let (snapshot, _) = rt.block_on(backend.apply_model(&requested)).unwrap();
    assert_eq!(snapshot.current, Some(requested));
    drop(server);
    assert_eq!(*current_model.lock().unwrap(), "m1");
    let requests = seen.lock().unwrap().clone();
    assert_eq!(
        requests.len(),
        4,
        "exact 4-step Action::Model sequence: {requests:?}"
    );
    assert!(requests[0].starts_with("GET ") && requests[0].contains("/session/ses_m HTTP"));
    assert!(requests[1].starts_with("GET ") && requests[1].contains("/api/model?"));
    assert!(requests[2].starts_with("POST ") && requests[2].contains("/session/ses_m/model HTTP"));
    assert!(requests[3].starts_with("GET ") && requests[3].contains("/session/ses_m HTTP"));
    assert!(
        requests
            .iter()
            .all(|line| !line.contains("/permission") && !line.contains("/form")),
        "Action::Model must not read unrelated permission or form endpoints: {requests:?}"
    );
}

#[test]
fn apply_agent_switches_and_confirms_session_agent() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let current_agent = std::sync::Arc::new(std::sync::Mutex::new(String::from("build")));
    let seen_ref = seen.clone();
    let agent_ref = current_agent.clone();
    let server = TestServer::spawn(move |line, _| {
        seen_ref.lock().unwrap().push(line.clone());
        if line.contains("/api/agent") {
            r#"{"location":{"directory":"/repo"},"data":[{"name":"build","mode":"primary","description":"Default coding agent"},{"name":"plan","mode":"primary","description":"Planning agent"},{"name":"explore","mode":"subagent","description":"Subagent only"}]}"#.to_string()
        } else if line.starts_with("POST ") && line.contains("/session/ses_a/agent ") {
            *agent_ref.lock().unwrap() = "plan".into();
            r#"{"ok":true}"#.to_string()
        } else {
            let agent = agent_ref.lock().unwrap().clone();
            format!(
                r#"{{"data":{{"id":"ses_a","location":{{"directory":"/repo"}},"agent":"{agent}","model":{{"id":"m1","providerID":"p1"}},"time":{{"busy":0,"idle":1}}}}}}"#
            )
        }
    });
    let backend = test_backend(server.addr, "ses_a");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (snap, _) = rt.block_on(backend.apply_agent("plan")).unwrap();
    assert_eq!(snap.agent.as_deref(), Some("plan"));
    assert!(rt.block_on(backend.apply_agent("explore")).is_err());
    drop(server);
    assert_eq!(*current_agent.lock().unwrap(), "plan");
    let requests = seen.lock().unwrap().clone();
    assert!(requests[0].starts_with("GET ") && requests[0].contains("/session/ses_a HTTP"));
    assert!(requests[1].starts_with("GET ") && requests[1].contains("/api/agent?"));
    assert!(requests[2].starts_with("POST ") && requests[2].contains("/session/ses_a/agent HTTP"));
    assert!(requests[3].starts_with("GET ") && requests[3].contains("/session/ses_a HTTP"));
}

#[test]
fn apply_agent_posts_native_ids_and_recovers_sessions_saved_with_display_names() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let current_agent = Arc::new(Mutex::new(String::from("Build")));
    let posted_bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let current_srv = current_agent.clone();
    let posted_srv = posted_bodies.clone();
    let stop_srv = stop.clone();
    let handle = std::thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            let (first, body) = loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break (String::new(), String::new());
                }
                raw.extend_from_slice(&buf[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..pos]).into_owned();
                    let content_len = head
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if raw.len() >= pos + 4 + content_len {
                        let first = head.lines().next().unwrap_or("").to_owned();
                        let body = String::from_utf8_lossy(&raw[pos + 4..pos + 4 + content_len])
                            .into_owned();
                        break (first, body);
                    }
                }
            };
            let reply = if first.contains("/api/agent") {
                r#"{"location":{"directory":"/repo"},"data":[{"id":"build","name":"Build","mode":"primary"},{"id":"plan","name":"Plan","mode":"primary"},{"id":"my-Custom_Agent","name":"My Custom Agent","mode":"primary"},{"id":"explore","name":"Explore","mode":"subagent"}]}"#.to_string()
            } else if first.starts_with("POST ") && first.contains("/session/ses_a/agent ") {
                let payload: Value = serde_json::from_str(&body).unwrap();
                posted_srv.lock().unwrap().push(payload.clone());
                *current_srv.lock().unwrap() =
                    payload["agent"].as_str().unwrap_or_default().to_owned();
                r#"{"ok":true}"#.to_string()
            } else {
                let agent = current_srv.lock().unwrap().clone();
                format!(
                    r#"{{"data":{{"id":"ses_a","location":{{"directory":"/repo"}},"agent":"{agent}","model":{{"id":"m1","providerID":"p1"}},"time":{{"busy":0,"idle":1}}}}}}"#
                )
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let backend = test_backend(addr, "ses_a");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    // Display name must never be accepted as an agent ID.
    assert!(rt.block_on(backend.apply_agent("Plan")).is_err());

    // Repair a session previously saved with display name "Build" -> "build".
    let (snap, _) = rt.block_on(backend.apply_agent("build")).unwrap();
    assert_eq!(snap.agent.as_deref(), Some("build"));

    // Preserve exact case-sensitive custom agent IDs verbatim.
    let (snap, _) = rt.block_on(backend.apply_agent("my-Custom_Agent")).unwrap();
    assert_eq!(snap.agent.as_deref(), Some("my-Custom_Agent"));

    // Repair a root session previously saved with a subagent display name "Explore" -> "explore".
    *current_agent.lock().unwrap() = "Explore".into();
    let (snap, _) = rt.block_on(backend.apply_agent("explore")).unwrap();
    assert_eq!(snap.agent.as_deref(), Some("explore"));

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    handle.join().unwrap();

    assert_eq!(
        *posted_bodies.lock().unwrap(),
        vec![
            json!({"agent": "build"}),
            json!({"agent": "my-Custom_Agent"}),
            json!({"agent": "explore"}),
        ]
    );
}

#[test]
fn review_input_active_snapshot_cannot_confirm_absence_after_truncation() {
    let server = TestServer::spawn(|_, _| {
        let rows: Vec<_> = (0..129)
            .map(|i| {
                json!({"id":format!("p{i}"),"sessionID":"ses_active","action":"read","resources":["a.rs"]})
            })
            .collect();
        json!({"data":rows}).to_string()
    });
    let backend = test_backend(server.addr, "ses_active");
    let snapshot = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(backend.permissions_snapshot())
        .expect("the first 128 requests must remain usable");
    assert!(snapshot.truncated);
    assert_eq!(snapshot.rows.len(), 128);
    assert_eq!(snapshot.rows[0].id, "p0");
    assert_eq!(snapshot.rows[127].id, "p127");
}

#[test]
fn pending_owner_read_does_not_confirm_absence_beyond_the_permission_limit() {
    let server = TestServer::spawn(|line, _| {
        let full = line.contains("/session/ses_full/");
        let session = if full { "ses_full" } else { "ses_other" };
        let mut rows: Vec<_> = (0..129)
            .map(|i| {
                json!({
                    "id":format!("p{i}"),"sessionID":session,
                    "action":"read","resources":["a.rs"]
                })
            })
            .collect();
        if full {
            rows[128] = rows[0].clone();
        }
        json!({"data":rows}).to_string()
    });
    let backend = test_backend(server.addr, "ses_active");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let owner = rt
        .block_on(backend.permissions_snapshot_for("ses_other"))
        .expect("a partial owner read is distinct from failure");
    assert!(owner.truncated);
    assert_eq!(owner.rows.len(), 128);
    assert!(!owner.rows.iter().any(|row| row.id == "p128"));
    let full = rt
        .block_on(backend.permissions_snapshot_for("ses_full"))
        .expect("all 128 distinct requests fit");
    assert!(!full.truncated);
    assert_eq!(full.rows.len(), 128);
    assert!(!full.rows[0].supported && full.rows[1].supported);
}

#[test]
fn pending_receipt_page_accepts_multibyte_resources_within_record_limits() {
    let server = TestServer::spawn(|line, _| {
        let path = line.split_whitespace().nth(1).unwrap();
        let url = reqwest::Url::parse(&format!("http://localhost{path}")).unwrap();
        let limit = url.query_pairs().find(|(k, _)| k == "limit").unwrap().1;
        let limit = limit.parse::<usize>().unwrap().min(16);
        let resources = vec!["é".repeat(3072); 64];
        let receipts: Vec<_> = (0..limit)
            .map(|i| {
                json!({
                    "requestId":format!("p{i}"),"sessionId":"ses_f","resources":resources,
                    "decision":"once","origin":"native","resolvedAt":1
                })
            })
            .collect();
        let next = (limit < 16).then(|| format!("{}.json", "a".repeat(64)));
        json!({"receipts":receipts,"next":next}).to_string()
    });
    let backend = test_backend(server.addr, "ses_f");
    let page = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(backend.permission_receipts(None, None))
        .unwrap();
    assert_eq!(page.receipts[0].resources.len(), 64);
    assert!(page.receipts.len() == 16 || page.next.is_some());
}

#[test]
fn pending_redirect_does_not_confirm_permission_form_or_interrupt() {
    let server = TestServer::spawn_with_status(|line, _| {
        if line.starts_with("GET ") && line.contains("/session/ses_f/form ") {
            return (
                "200 OK",
                json!({"data":[{"id":"f1","sessionID":"ses_f","title":"Q",
                    "fields":[{"key":"ok","type":"boolean"}]}]})
                .to_string(),
            );
        }
        ("307 Temporary Redirect", String::new())
    });
    let backend = test_backend(server.addr, "ses_f");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let deny = Action::Permission("p1".into(), "reject".into(), String::new(), None, None);
    let cancel = Action::Cancel("f1".into(), FormOwner::Session);
    let answer = Action::Answer(
        "f1".into(),
        json!({"ok": true}),
        vec![json!({"key":"ok","type":"boolean"})],
        FormOwner::Session,
        None,
    );
    assert_eq!(
        (
            rt.block_on(backend.agent_action(&deny)).is_ok(),
            rt.block_on(backend.agent_form_action(&cancel)),
            rt.block_on(backend.agent_action(&answer)).is_ok(),
            rt.block_on(backend.interrupt()).is_ok(),
        ),
        (false, FormReplyOutcome::Failed, false, false)
    );
}

#[test]
fn interrupt_posts_resume_true() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let captured = Arc::new(Mutex::new((String::new(), String::new())));
    let captured_srv = captured.clone();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&buf[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&raw[..pos]).into_owned();
                let content_len = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                if raw.len() >= pos + 4 + content_len {
                    let first = head.lines().next().unwrap_or("").to_owned();
                    let body =
                        String::from_utf8_lossy(&raw[pos + 4..pos + 4 + content_len]).into_owned();
                    *captured_srv.lock().unwrap() = (first, body);
                    break;
                }
            }
        }
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
        );
    });
    let backend = test_backend(addr, "ses_stop");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(backend.interrupt())
        .expect("interrupt must succeed");
    let _ = handle.join();
    let (request_line, body) = captured.lock().unwrap().clone();
    assert!(
        request_line.starts_with(
            "POST /workspaces/ws1/instance/api/session/ses_stop/interrupt?resume=true "
        ),
        "unexpected request line: {request_line}"
    );
    let parsed: Value = serde_json::from_str(&body).expect("valid JSON body");
    assert_eq!(parsed, json!({}));
}

#[test]
fn form_reply_streams_at_most_16kib_on_400_and_treats_503_as_transient_failure() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let handle = std::thread::spawn(move || {
        let fields_json = r#"[{"key":"code","type":"string","required":true}]"#;
        let form_body = format!(
            r#"{{"data":[{{"id":"f1","sessionID":"ses_f","title":"Q","fields":{fields_json}}}]}}"#
        );
        let mut reply_count = 0usize;
        for incoming in listener.incoming() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else {
                break;
            };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]);
            let first_line = head.lines().next().unwrap_or("");
            if first_line.starts_with("GET ") && first_line.contains("/form HTTP") {
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    form_body.len(),
                    form_body
                );
                let _ = stream.write_all(resp.as_bytes());
            } else if first_line.starts_with("POST ") && first_line.contains("/form/f1/reply") {
                reply_count += 1;
                if reply_count == 1 {
                    // Stream 20 KiB then hold the connection open for 5s before closing:
                    // client must stop at 16 KiB without waiting for EOF.
                    let _ = stream.write_all(
                        b"HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                    );
                    let chunk = "x".repeat(20_000);
                    let header = format!("{:x}\r\n", chunk.len());
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(chunk.as_bytes());
                    let _ = stream.write_all(b"\r\n");
                    let _ = stream.flush();
                    std::thread::sleep(Duration::from_secs(3));
                } else {
                    let msg = "service unavailable";
                    let resp = format!(
                        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        msg.len(),
                        msg
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
            }
        }
    });
    let backend = test_backend(addr, "ses_f");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let action = Action::Answer(
        "f1".into(),
        json!({"code": "abc"}),
        vec![json!({"key":"code","type":"string","required":true})],
        FormOwner::Session,
        None,
    );
    let t0 = std::time::Instant::now();
    let outcome_400 = rt.block_on(backend.agent_form_action(&action));
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "400 rejection must stop reading after 16 KiB without waiting for slow EOF"
    );
    match outcome_400 {
        FormReplyOutcome::ValidationRejected(Some(body)) => {
            assert_eq!(body.len(), 16_384);
        }
        other => panic!("expected capped ValidationRejected, got {other:?}"),
    }
    let outcome_503 = rt.block_on(backend.agent_form_action(&action));
    assert_eq!(
        outcome_503,
        FormReplyOutcome::Failed,
        "HTTP 503 must classify as transient Failed, not ValidationRejected"
    );
    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}

#[test]
fn models_decode_limits_and_available_budget() {
    let payload = json!({
        "data": [
            {
                "id": "claude-sonnet-4-5",
                "providerID": "anthropic",
                "name": "Claude Sonnet 4.5",
                "enabled": true,
                "cost": [{"input": 3.0, "output": 15.0}],
                "limit": {"input": 168_000, "context": 200_000, "output": 32_000},
                "variants": [
                    {"id": "default"},
                    {"id": "high"},
                    {"id": "extended", "limit": {"context": 1_000_000, "output": 64_000}}
                ]
            },
            {
                "id": "gpt-5",
                "providerID": "openai",
                "name": "GPT-5",
                "enabled": true,
                "cost": [{"input": 0.0, "output": 0.0}],
                "limit": {"input": 0, "context": 128_000.0}
            },
            {
                "id": "no-limit",
                "providerID": "local",
                "name": "Local",
                "enabled": true,
                "cost": [{"input": 0.0, "output": 0.0}]
            },
            {
                "id": "malformed-limit",
                "providerID": "local",
                "name": "Malformed",
                "enabled": true,
                "cost": [{"input": 0.0, "output": 0.0}],
                "limit": {"input": -1, "context": "bad", "output": 8192}
            }
        ]
    });

    let decoded = models(&payload).unwrap();
    assert_eq!(decoded.len(), 6);

    let base = &decoded[0];
    assert_eq!(
        base.limit,
        Some(ModelLimit {
            input: Some(168_000),
            context: Some(200_000),
            output: Some(32_000),
        })
    );
    assert_eq!(base.limit.unwrap().available(), Some(168_000));

    // Variant without its own limit inherits the parent model's limit.
    assert_eq!(decoded[1].limit, base.limit);
    // Variant with an explicit limit overrides the parent model's limit.
    assert_eq!(
        decoded[2].limit,
        Some(ModelLimit {
            input: None,
            context: Some(1_000_000),
            output: Some(64_000),
        })
    );
    assert_eq!(decoded[2].limit.unwrap().available(), Some(1_000_000));

    // Non-positive input falls back to positive context (including exact integer f64).
    assert_eq!(
        decoded[3].limit,
        Some(ModelLimit {
            input: Some(0),
            context: Some(128_000),
            output: None,
        })
    );
    assert_eq!(decoded[3].limit.unwrap().available(), Some(128_000));

    // Missing limit stays None.
    assert_eq!(decoded[4].limit, None);

    // Invalid fields are ignored without failing catalog decoding.
    assert_eq!(
        decoded[5].limit,
        Some(ModelLimit {
            input: None,
            context: None,
            output: Some(8192),
        })
    );
    assert_eq!(decoded[5].limit.unwrap().available(), None);

    // Direct serde deserialization honors #[serde(default)].
    let partial: ModelLimit = serde_json::from_value(json!({"context": 64_000})).unwrap();
    assert_eq!(
        partial,
        ModelLimit {
            input: None,
            context: Some(64_000),
            output: None,
        }
    );
    assert_eq!(partial.available(), Some(64_000));
}

#[test]
fn model_limit_available_caps_input_at_context() {
    let capped = ModelLimit {
        input: Some(1_000_000),
        context: Some(432_000),
        output: Some(64_000),
    };
    assert_eq!(capped.available(), Some(432_000));

    let input_smaller = ModelLimit {
        input: Some(168_000),
        context: Some(200_000),
        output: Some(32_000),
    };
    assert_eq!(input_smaller.available(), Some(168_000));

    let input_only = ModelLimit {
        input: Some(200_000),
        context: Some(0),
        output: None,
    };
    assert_eq!(input_only.available(), Some(200_000));

    let context_only = ModelLimit {
        input: Some(0),
        context: Some(128_000),
        output: None,
    };
    assert_eq!(context_only.available(), Some(128_000));

    assert_eq!(ModelLimit::default().available(), None);
}

#[test]
fn parse_external_keeps_multi_session_permissions_and_rejects_global_or_empty() {
    let mut raw = json!([
        {"id": "p-a", "sessionID": "ses-a", "action": "bash", "resources": ["echo hi"]},
        {"id": "p-b", "sessionID": "ses-b", "action": "edit", "resources": ["README.md"]},
        {"id": "p-global", "sessionID": "global", "action": "edit", "resources": ["x"]},
        {"id": "p-empty", "sessionID": "", "action": "edit", "resources": ["y"]}
    ]);
    let any = crate::agent_permissions::parse_external(&mut raw, "ses_active")
        .unwrap()
        .rows;
    assert_eq!(any.len(), 2);
    assert_eq!(any[0].id, "p-a");
    assert_eq!(any[0].session_id, "ses-a");
    assert!(any[0].supported);
    assert_eq!(any[1].id, "p-b");
    assert_eq!(any[1].session_id, "ses-b");
    assert!(any[1].supported);

    let strict = permissions(
        &json!({"data": [
            {"id": "p-a", "sessionID": "ses-a", "action": "bash", "resources": ["echo hi"]},
            {"id": "p-b", "sessionID": "ses-b", "action": "edit", "resources": ["README.md"]}
        ]}),
        "ses-a",
    );
    assert!(
        strict.is_err(),
        "strict per-session decode must reject foreign session permissions"
    );
}

#[test]
fn permission_save_patterns_control_can_save() {
    let rows = permissions(
        &json!({"data": [
            {"id": "p-save", "sessionID": "ses-1", "action": "bash", "resources": ["echo hi"], "save": ["*"]},
            {"id": "p-omitted", "sessionID": "ses-1", "action": "bash", "resources": ["echo hi"]},
            {"id": "p-empty", "sessionID": "ses-1", "action": "bash", "resources": ["echo hi"], "save": []},
            {"id": "p-blank", "sessionID": "ses-1", "action": "bash", "resources": ["echo hi"], "save": ["   ", 42]}
        ]}),
        "ses-1",
    )
    .unwrap();
    assert_eq!(rows.len(), 4);
    assert!(rows[0].can_save);
    assert!(!rows[1].can_save);
    assert!(!rows[2].can_save);
    assert!(!rows[3].can_save);
}
