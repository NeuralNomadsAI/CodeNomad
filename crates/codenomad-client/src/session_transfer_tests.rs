use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

use serde_json::json;

use crate::backend::Backend;
use crate::session_transfer::{
    MAX_SESSION_EXPORT_BYTES, SessionTransferError, validate_export_bytes,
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

#[test]
fn exports_exact_utf8_bytes_preserving_unknown_fields_and_explicit_sanitize_flag() {
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_srv = seen.clone();
    let payload = r#"{"info":{"id":"ses_1","projectID":"proj_1","location":{"directory":"/[redacted:session-directory:ses_1]"},"unknownExtra":123.450},"messages":[{"id":"msg_1","type":"user","text":"[redacted:text:msg_1]","custom":true}],"futureRoot":"kept"}"#;
    let payload_srv = payload.to_owned();
    let server = MiniServer::spawn(move |line| {
        seen_srv.lock().unwrap().push(line);
        ("200 OK", payload_srv.clone())
    });

    let backend = backend_for(server.addr, "ws1", "ses_1");
    let rt = test_rt();
    let sanitized_bytes = rt.block_on(backend.export_session(true)).unwrap();
    assert_eq!(sanitized_bytes, payload.as_bytes());
    let raw_bytes = rt.block_on(backend.export_session(false)).unwrap();
    assert_eq!(raw_bytes, payload.as_bytes());

    let lines = seen.lock().unwrap();
    assert_eq!(lines.len(), 2);
    assert!(
        lines[0].starts_with("GET /api/workspaces/ws1/sessions/ses_1/export?sanitize=true HTTP/")
    );
    assert!(
        lines[1].starts_with("GET /api/workspaces/ws1/sessions/ses_1/export?sanitize=false HTTP/")
    );
}

#[test]
fn rejects_invalid_ids_and_schedule_carriers_without_network_io() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let server = MiniServer::spawn(move |_| {
        hits_srv.fetch_add(1, Ordering::SeqCst);
        ("200 OK", r#"{"info":{"id":"ses_1"},"messages":[]}"#.into())
    });
    let rt = test_rt();

    let err = rt
        .block_on(backend_for(server.addr, "ws1", "").export_session(true))
        .unwrap_err();
    assert!(matches!(
        err.downcast_ref::<SessionTransferError>(),
        Some(SessionTransferError::InvalidRequest(_))
    ));

    let err_carrier = rt
        .block_on(backend_for(server.addr, "ws1", "ses_cn_schedule_1").export_session(true))
        .unwrap_err();
    assert!(matches!(
        err_carrier.downcast_ref::<SessionTransferError>(),
        Some(SessionTransferError::Forbidden(_))
    ));
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[test]
fn distinguishes_all_http_error_categories_never_retries_plaintext_and_strips_sensitive_text() {
    let rt = test_rt();
    let cases: Vec<(&'static str, String, fn(&SessionTransferError) -> bool)> = vec![
        (
            "404 Not Found",
            json!({ "message": "Not Found" }).to_string(),
            |e| matches!(e, SessionTransferError::Unavailable),
        ),
        (
            "404 Not Found",
            json!({ "error": "Workspace not found" }).to_string(),
            |e| matches!(e, SessionTransferError::WorkspaceUnavailable),
        ),
        (
            "404 Not Found",
            json!({ "error": "Session not found" }).to_string(),
            |e| matches!(e, SessionTransferError::SessionUnavailable),
        ),
        ("405 Method Not Allowed", json!({}).to_string(), |e| {
            matches!(e, SessionTransferError::Unavailable)
        }),
        (
            "501 Not Implemented",
            json!({ "error": "Unsupported", "code": "unsupported" }).to_string(),
            |e| matches!(e, SessionTransferError::Unavailable),
        ),
        (
            "401 Unauthorized",
            json!({ "error": "Unauthorized" }).to_string(),
            |e| matches!(e, SessionTransferError::Unauthorized),
        ),
        (
            "403 Forbidden",
            json!({ "error": "SECRET_PATH_LEAK" }).to_string(),
            |e| matches!(e, SessionTransferError::Forbidden(msg) if !msg.contains("SECRET_PATH_LEAK")),
        ),
        (
            "413 Payload Too Large",
            json!({ "error": "Too large", "code": "too_large" }).to_string(),
            |e| matches!(e, SessionTransferError::TooLarge),
        ),
        (
            "400 Bad Request",
            json!({ "error": "SECRET_QUERY_LEAK" }).to_string(),
            |e| matches!(e, SessionTransferError::InvalidRequest(msg) if !msg.contains("SECRET_QUERY_LEAK")),
        ),
        (
            "503 Service Unavailable",
            json!({ "error": "SECRET_TRACE_LEAK" }).to_string(),
            |e| matches!(e, SessionTransferError::TemporaryUnavailable(msg) if !msg.contains("SECRET_TRACE_LEAK")),
        ),
    ];

    for (status, body, check) in cases {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let body_clone = body.clone();
        let server = MiniServer::spawn(move |_| {
            hits_srv.fetch_add(1, Ordering::SeqCst);
            (status, body_clone.clone())
        });
        let err = rt
            .block_on(backend_for(server.addr, "ws1", "ses_1").export_session(true))
            .unwrap_err();
        let typed = err
            .downcast_ref::<SessionTransferError>()
            .unwrap_or_else(|| panic!("expected SessionTransferError for {status}/{body}"));
        assert!(
            check(typed),
            "unexpected error {typed:?} for {status}/{body}"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "must never retry sanitize=true as plaintext"
        );
    }

    let unauth: crate::history::Error = SessionTransferError::Unauthorized.into();
    assert!(crate::http::is_unauthorized(&unauth));
    assert!(crate::http::authentication_expired(&unauth));
}

#[test]
fn rejects_wrapped_envelope_session_mismatch_malformed_json_and_oversized_payload() {
    let rt = test_rt();
    let bad_bodies = [
        // Still wrapped in { data: ... } instead of unwrapped CLI { info, messages }
        r#"{"data":{"info":{"id":"ses_1"},"messages":[]},"info":{"id":"ses_1"},"messages":[]}"#,
        r#"{"data":{"info":{"id":"ses_1"},"messages":[]}}"#,
        // Wrong session id
        r#"{"info":{"id":"ses_other"},"messages":[]}"#,
        // Missing messages array
        r#"{"info":{"id":"ses_1"},"messages":{}}"#,
        // Invalid JSON
        "not-json",
    ];
    for body in bad_bodies {
        let body_owned = body.to_owned();
        let server = MiniServer::spawn(move |_| ("200 OK", body_owned.clone()));
        let err = rt
            .block_on(backend_for(server.addr, "ws1", "ses_1").export_session(true))
            .unwrap_err();
        assert_eq!(
            err.downcast_ref::<SessionTransferError>(),
            Some(&SessionTransferError::UnexpectedResponse),
            "body {body}"
        );
    }

    // Exceeding MAX_SESSION_EXPORT_BYTES returns explicit TooLarge.
    let huge = vec![b' '; MAX_SESSION_EXPORT_BYTES + 1];
    let err = validate_export_bytes(&huge, "ses_1").unwrap_err();
    assert_eq!(
        err.downcast_ref::<SessionTransferError>(),
        Some(&SessionTransferError::TooLarge)
    );
}

#[test]
fn import_returns_the_new_id_or_says_why_nothing_was_imported() {
    let answers = Arc::new(Mutex::new(vec![
        (
            "201 Created",
            json!({"sessionID": "ses_1", "recorded": false}).to_string(),
        ),
        (
            "409 Conflict",
            json!({"code": "exists", "sessionID": "ses_1", "openable": true}).to_string(),
        ),
        ("201 Created", json!({"sessionID": "ses_1"}).to_string()),
    ]));
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let (answers_srv, seen_srv) = (answers.clone(), seen.clone());
    let server = MiniServer::spawn(move |line| {
        seen_srv.lock().unwrap().push(line);
        answers_srv.lock().unwrap().pop().unwrap()
    });
    let backend = backend_for(server.addr, "ws1", "");
    let rt = test_rt();

    let id = rt.block_on(backend.import_session(b"{}".to_vec())).unwrap();
    assert_eq!(id, "ses_1");
    let err = rt
        .block_on(backend.import_session(b"{}".to_vec()))
        .unwrap_err();
    assert_eq!(
        err.downcast_ref::<SessionTransferError>(),
        Some(&SessionTransferError::AlreadyPresent {
            session: "ses_1".into(),
            openable: true
        })
    );
    let err = rt
        .block_on(backend.import_session(b"{}".to_vec()))
        .unwrap_err();
    assert_eq!(
        err.downcast_ref::<SessionTransferError>(),
        Some(&SessionTransferError::Unrecorded {
            session: "ses_1".into()
        })
    );
    assert!(seen.lock().unwrap()[0].starts_with("POST /api/workspaces/ws1/sessions/import HTTP/"));
}
