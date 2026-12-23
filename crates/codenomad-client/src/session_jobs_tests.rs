use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use serde_json::json;

use crate::backend::Backend;
use crate::http::{authentication_expired, is_unauthorized};
use crate::session_jobs::{
    MAX_SESSION_JOBS, SessionJobKind, SessionJobProgress, SessionJobStatus, SessionJobsError,
    invalidated_session_id,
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
                let handler = handler.clone();
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("")
                        .to_owned();
                    let (status, body) = handler(path);
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                });
            }
        });
        Self {
            addr,
            stop,
            handle: Some(handle),
        }
    }

    fn base(&self) -> String {
        format!("http://{}", self.addr)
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

#[test]
fn session_jobs_parses_projected_jobs_without_query_and_preserves_optional_progress_fields() {
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_srv = seen.clone();

    let server = MiniServer::spawn(move |path| {
        seen_srv.lock().unwrap().push(path);
        let body = json!({
            "jobs": [
                {
                    "id": "job_1",
                    "sessionId": "ses_1",
                    "kind": "subagent",
                    "status": "running",
                    "title": "Audit module",
                    "startedMs": 1700000001000u64,
                    "progress": {
                        "progress": 0.25,
                        "phase": "scanning",
                        "message": "3 files",
                        "etaSeconds": 4.5
                    }
                },
                {
                    "id": "job_2",
                    "sessionId": "ses_1",
                    "kind": "codemode",
                    "status": "completed",
                    "startedMs": 1700000002000u64,
                    "completedMs": 1700000003000u64
                }
            ]
        });
        ("200 OK", body.to_string())
    });

    test_rt().block_on(async {
        let mut backend = Backend::unauthenticated(&server.base()).unwrap();
        backend.workspace = "ws-1".into();
        backend.session = "ses_1".into();
        let listed = backend.session_jobs().await.unwrap();
        assert!(
            !listed.can_cancel,
            "a server without the flag offers no cancellation"
        );
        let jobs = listed.jobs;
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].id, "job_1");
        assert_eq!(jobs[0].session_id, "ses_1");
        assert_eq!(jobs[0].kind, SessionJobKind::Subagent);
        assert_eq!(jobs[0].status, SessionJobStatus::Running);
        assert_eq!(jobs[0].title.as_deref(), Some("Audit module"));
        assert_eq!(jobs[0].started_ms, 1700000001000);
        assert_eq!(jobs[0].completed_ms, None);
        assert_eq!(
            jobs[0].progress,
            Some(SessionJobProgress {
                progress: Some(0.25),
                total: None,
                phase: Some("scanning".into()),
                message: Some("3 files".into()),
                eta_seconds: Some(4.5),
            })
        );
        assert_eq!(jobs[1].kind, SessionJobKind::CodeMode);
        assert_eq!(jobs[1].status, SessionJobStatus::Completed);
        assert_eq!(jobs[1].completed_ms, Some(1700000003000));
        assert_eq!(jobs[1].progress, None);
    });

    let paths = seen.lock().unwrap();
    assert_eq!(
        paths.as_slice(),
        &["/api/workspaces/ws-1/sessions/ses_1/jobs"]
    );
}

#[test]
fn session_jobs_maps_errors_auth_ceilings_and_filters_job_invalidation_events() {
    let server = MiniServer::spawn(move |path| {
        if path.contains("ses_unauth") {
            (
                "401 Unauthorized",
                json!({"error": "unauthorized"}).to_string(),
            )
        } else if path.contains("ses_ws_missing") {
            (
                "404 Not Found",
                json!({"error": "Workspace not found"}).to_string(),
            )
        } else if path.contains("ses_missing") {
            (
                "404 Not Found",
                json!({"error": "Session not found"}).to_string(),
            )
        } else if path.contains("ses_unsup") {
            (
                "501 Not Implemented",
                json!({"error": "unsupported", "code": "unsupported"}).to_string(),
            )
        } else if path.contains("ses_large") {
            (
                "413 Payload Too Large",
                json!({"error": "too large", "code": "too_large"}).to_string(),
            )
        } else if path.contains("ses_mismatch") {
            (
                "200 OK",
                json!({
                    "jobs": [{
                        "id": "job_1",
                        "sessionId": "ses_other",
                        "kind": "image",
                        "status": "running",
                        "startedMs": 1700000001000u64
                    }]
                })
                .to_string(),
            )
        } else {
            let rows: Vec<_> = (0..=MAX_SESSION_JOBS)
                .map(|i| {
                    json!({
                        "id": format!("job_{i}"),
                        "sessionId": "ses_many",
                        "kind": "video",
                        "status": "running",
                        "startedMs": 1700000001000u64
                    })
                })
                .collect();
            ("200 OK", json!({"jobs": rows}).to_string())
        }
    });

    test_rt().block_on(async {
        let make = |sid: &str| {
            let mut b = Backend::unauthenticated(&server.base()).unwrap();
            b.workspace = "ws-1".into();
            b.session = sid.into();
            b
        };

        let carrier = make("ses_cn_schedule_1").session_jobs().await.unwrap_err();
        assert!(matches!(
            carrier.downcast_ref::<SessionJobsError>(),
            Some(SessionJobsError::Forbidden(_))
        ));

        let unauth = make("ses_unauth").session_jobs().await.unwrap_err();
        assert_eq!(
            unauth.downcast_ref::<SessionJobsError>(),
            Some(&SessionJobsError::Unauthorized)
        );
        assert!(is_unauthorized(&unauth));
        assert!(authentication_expired(&unauth));

        assert_eq!(
            make("ses_ws_missing")
                .session_jobs()
                .await
                .unwrap_err()
                .downcast_ref::<SessionJobsError>(),
            Some(&SessionJobsError::WorkspaceUnavailable)
        );
        assert_eq!(
            make("ses_missing")
                .session_jobs()
                .await
                .unwrap_err()
                .downcast_ref::<SessionJobsError>(),
            Some(&SessionJobsError::SessionUnavailable)
        );
        assert_eq!(
            make("ses_unsup")
                .session_jobs()
                .await
                .unwrap_err()
                .downcast_ref::<SessionJobsError>(),
            Some(&SessionJobsError::Unavailable)
        );
        assert_eq!(
            make("ses_large")
                .session_jobs()
                .await
                .unwrap_err()
                .downcast_ref::<SessionJobsError>(),
            Some(&SessionJobsError::TooLarge)
        );
        assert_eq!(
            make("ses_mismatch")
                .session_jobs()
                .await
                .unwrap_err()
                .downcast_ref::<SessionJobsError>(),
            Some(&SessionJobsError::UnexpectedResponse)
        );
        assert_eq!(
            make("ses_many")
                .session_jobs()
                .await
                .unwrap_err()
                .downcast_ref::<SessionJobsError>(),
            Some(&SessionJobsError::TooLarge)
        );
    });

    // Event invalidation helper admits non-shell jobs and ignores shell jobs and schedule carriers.
    assert_eq!(
        invalidated_session_id(&json!({
            "type": "experimental.job.updated",
            "data": { "info": { "id": "job_1", "sessionID": "ses_1", "kind": "subagent" } }
        })),
        Some("ses_1")
    );
    assert_eq!(
        invalidated_session_id(&json!({
            "type": "experimental.job.updated",
            "data": { "info": { "id": "job_2", "sessionID": "ses_1", "kind": "shell" } }
        })),
        None
    );
    assert_eq!(
        invalidated_session_id(&json!({
            "type": "experimental.job.updated",
            "data": { "info": { "id": "job_3", "sessionID": "ses_cn_schedule_1", "kind": "image" } }
        })),
        None
    );
}
