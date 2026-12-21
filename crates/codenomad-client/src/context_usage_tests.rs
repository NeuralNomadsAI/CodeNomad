use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

use serde_json::json;

use crate::backend::Backend;
use crate::context_usage::{
    CacheTokens, ContextBucket, ContextCache, ContextStep, ContextUsageError, ContextWindow,
    MAX_CONTEXT_BUCKETS, MAX_CONTEXT_STEPS, SessionContextUsage,
};

fn test_rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

struct MiniServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MiniServer {
    fn spawn(handler: impl Fn(String) -> (&'static str, String) + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let handler = Arc::new(handler);
        let handle = std::thread::spawn(move || {
            while !stop_flag.load(Ordering::SeqCst) {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                if stop_flag.load(Ordering::SeqCst) {
                    break;
                }
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = Vec::with_capacity(512);
                let mut chunk = [0u8; 512];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 16_384 {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let line = String::from_utf8_lossy(&buf)
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                let (status, body) = handler(line);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
            }
        });
        Self {
            addr,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for MiniServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn backend_for(addr: SocketAddr, workspace: &str, session: &str) -> Backend {
    let mut b = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    b.workspace = workspace.into();
    b.session = session.into();
    b
}

fn sample_projected(session_id: &str) -> serde_json::Value {
    json!({
        "sessionId": session_id,
        "throughSeq": 9,
        "compacted": true,
        "compactionCount": 1,
        "estimatedTotal": 31000,
        "window": {
            "measured": 30250,
            "limit": 0,
            "lastOutput": 900,
            "lastReasoning": 150
        },
        "cache": {
            "last": { "input": 500, "cacheRead": 29000, "cacheWrite": 750 },
            "session": { "input": 2000, "cacheRead": 90000, "cacheWrite": 3000 },
            "misses": 2
        },
        "buckets": [
            { "id": "files", "tokens": 12000, "count": 3 },
            { "id": "unknown_bucket", "tokens": 400, "count": 1 }
        ],
        "steps": [
            { "seq": 8, "prompt": 35000, "delta": 5000 },
            { "seq": 9, "prompt": 30250, "delta": -4750 }
        ]
    })
}

#[test]
fn decodes_minimal_dto_preserving_unknown_buckets_zero_limit_and_negative_delta() {
    let seen = Arc::new(Mutex::new(String::new()));
    let seen_srv = seen.clone();
    let server = MiniServer::spawn(move |line| {
        *seen_srv.lock().unwrap() = line;
        ("200 OK", sample_projected("ses_1").to_string())
    });

    let backend = backend_for(server.addr, "ws1", "ses_1");
    let usage = test_rt().block_on(backend.session_context_usage()).unwrap();
    assert!(
        seen.lock()
            .unwrap()
            .starts_with("GET /api/workspaces/ws1/sessions/ses_1/context/usage HTTP/")
    );
    assert_eq!(
        usage,
        SessionContextUsage {
            session_id: "ses_1".into(),
            through_seq: 9,
            compacted: true,
            compaction_count: 1,
            estimated_total: 31000,
            window: ContextWindow {
                measured: 30250,
                limit: 0,
                compaction_trigger: None,
                reserve: None,
                last_output: 900,
                last_reasoning: 150,
            },
            cache: ContextCache {
                last: CacheTokens {
                    input: 500,
                    cache_read: 29000,
                    cache_write: 750,
                },
                session: CacheTokens {
                    input: 2000,
                    cache_read: 90000,
                    cache_write: 3000,
                },
                misses: 2,
            },
            buckets: vec![
                ContextBucket {
                    id: "files".into(),
                    tokens: 12000,
                    count: 3,
                },
                ContextBucket {
                    id: "unknown_bucket".into(),
                    tokens: 400,
                    count: 1,
                },
            ],
            steps: vec![
                ContextStep {
                    seq: 8,
                    prompt: 35000,
                    delta: 5000,
                },
                ContextStep {
                    seq: 9,
                    prompt: 30250,
                    delta: -4750,
                },
            ],
        }
    );
}

#[test]
fn rejects_invalid_ids_and_schedule_carriers_without_network_io() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let server = MiniServer::spawn(move |_| {
        hits_srv.fetch_add(1, Ordering::SeqCst);
        ("200 OK", sample_projected("ses_1").to_string())
    });

    let rt = test_rt();
    let err = rt
        .block_on(backend_for(server.addr, "ws1", "").session_context_usage())
        .unwrap_err();
    assert!(matches!(
        err.downcast_ref::<ContextUsageError>(),
        Some(ContextUsageError::InvalidRequest(_))
    ));

    let err_carrier = rt
        .block_on(backend_for(server.addr, "ws1", "ses_cn_schedule_abc").session_context_usage())
        .unwrap_err();
    assert!(matches!(
        err_carrier.downcast_ref::<ContextUsageError>(),
        Some(ContextUsageError::Forbidden(_))
    ));
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[test]
fn distinguishes_all_http_error_categories_and_auth_expiry_helpers() {
    let rt = test_rt();
    let cases: Vec<(&'static str, String, fn(&ContextUsageError) -> bool)> = vec![
        (
            "404 Not Found",
            json!({ "message": "Not Found" }).to_string(),
            |e| matches!(e, ContextUsageError::Unavailable),
        ),
        (
            "404 Not Found",
            json!({ "error": "Workspace not found" }).to_string(),
            |e| matches!(e, ContextUsageError::WorkspaceUnavailable),
        ),
        (
            "404 Not Found",
            json!({ "error": "Session not found" }).to_string(),
            |e| matches!(e, ContextUsageError::SessionUnavailable),
        ),
        ("405 Method Not Allowed", json!({}).to_string(), |e| {
            matches!(e, ContextUsageError::Unavailable)
        }),
        (
            "501 Not Implemented",
            json!({ "error": "Unsupported", "code": "unsupported" }).to_string(),
            |e| matches!(e, ContextUsageError::Unavailable),
        ),
        (
            "401 Unauthorized",
            json!({ "error": "Unauthorized" }).to_string(),
            |e| matches!(e, ContextUsageError::Unauthorized),
        ),
        (
            "403 Forbidden",
            json!({ "error": "Session does not belong to workspace" }).to_string(),
            |e| matches!(e, ContextUsageError::Forbidden(_)),
        ),
        (
            "413 Payload Too Large",
            json!({ "error": "Too large", "code": "too_large" }).to_string(),
            |e| matches!(e, ContextUsageError::TooLarge),
        ),
        (
            "400 Bad Request",
            json!({ "error": "Invalid query" }).to_string(),
            |e| matches!(e, ContextUsageError::InvalidRequest(_)),
        ),
        (
            "503 Service Unavailable",
            json!({ "error": "Unavailable" }).to_string(),
            |e| matches!(e, ContextUsageError::TemporaryUnavailable(_)),
        ),
        (
            "507 Insufficient Storage",
            json!({ "error": "Full" }).to_string(),
            |e| matches!(e, ContextUsageError::TemporaryUnavailable(_)),
        ),
    ];

    for (status, body, check) in cases {
        let body_clone = body.clone();
        let server = MiniServer::spawn(move |_| (status, body_clone.clone()));
        let err = rt
            .block_on(backend_for(server.addr, "ws1", "ses_1").session_context_usage())
            .unwrap_err();
        let typed = err
            .downcast_ref::<ContextUsageError>()
            .unwrap_or_else(|| panic!("expected ContextUsageError for {status}/{body}"));
        assert!(
            check(typed),
            "unexpected error {typed:?} for {status}/{body}"
        );
    }

    let unauth: crate::history::Error = ContextUsageError::Unauthorized.into();
    assert!(crate::http::is_unauthorized(&unauth));
    assert!(crate::http::authentication_expired(&unauth));
}

#[test]
fn rejects_session_mismatch_malformed_and_oversized_payloads() {
    let rt = test_rt();

    // Mismatched sessionId -> UnexpectedResponse.
    let mismatch = sample_projected("ses_other").to_string();
    let server = MiniServer::spawn(move |_| ("200 OK", mismatch.clone()));
    let err = rt
        .block_on(backend_for(server.addr, "ws1", "ses_1").session_context_usage())
        .unwrap_err();
    assert_eq!(
        err.downcast_ref::<ContextUsageError>(),
        Some(&ContextUsageError::UnexpectedResponse)
    );

    // Bucket cap exceeded -> TooLarge.
    let mut too_many_buckets = sample_projected("ses_1");
    too_many_buckets["buckets"] = serde_json::Value::Array(
        (0..=MAX_CONTEXT_BUCKETS)
            .map(|i| json!({ "id": format!("b_{i}"), "tokens": 1, "count": 1 }))
            .collect(),
    );
    let body = too_many_buckets.to_string();
    let server2 = MiniServer::spawn(move |_| ("200 OK", body.clone()));
    let err2 = rt
        .block_on(backend_for(server2.addr, "ws1", "ses_1").session_context_usage())
        .unwrap_err();
    assert_eq!(
        err2.downcast_ref::<ContextUsageError>(),
        Some(&ContextUsageError::TooLarge)
    );

    // Step cap exceeded -> TooLarge.
    let mut too_many_steps = sample_projected("ses_1");
    too_many_steps["steps"] = serde_json::Value::Array(
        (0..=MAX_CONTEXT_STEPS)
            .map(|i| json!({ "seq": i, "prompt": 10, "delta": 1 }))
            .collect(),
    );
    let body3 = too_many_steps.to_string();
    let server3 = MiniServer::spawn(move |_| ("200 OK", body3.clone()));
    let err3 = rt
        .block_on(backend_for(server3.addr, "ws1", "ses_1").session_context_usage())
        .unwrap_err();
    assert_eq!(
        err3.downcast_ref::<ContextUsageError>(),
        Some(&ContextUsageError::TooLarge)
    );

    // Wire byte cap (> 1 MiB) -> TooLarge.
    let huge = format!("{{\"pad\":\"{}\"}}", "a".repeat(1024 * 1024 + 32));
    let server4 = MiniServer::spawn(move |_| ("200 OK", huge.clone()));
    let err4 = rt
        .block_on(backend_for(server4.addr, "ws1", "ses_1").session_context_usage())
        .unwrap_err();
    assert_eq!(
        err4.downcast_ref::<ContextUsageError>(),
        Some(&ContextUsageError::TooLarge)
    );
}
