//! Synthetic qualification tests for U3 permission review projections, v2 proofs, and version negotiation.
use super::test_backend;
use crate::agent_api::{
    Action, ArtifactPublishReview, ArtifactVisibility, AutomationPayload, AutomationReview,
    AutomationTrigger, PermissionDiff, PermissionReviewDetail,
};
use serde_json::json;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

struct CapturedRequest {
    line: String,
    headers: HashMap<String, String>,
}

struct MockReply {
    status: &'static str,
    headers: Vec<(&'static str, &'static str)>,
    body: String,
}

struct HeaderServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl HeaderServer {
    fn spawn(handler: impl Fn(CapturedRequest) -> MockReply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let handler = Arc::new(handler);
        let handle = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut raw = Vec::new();
                let mut chunk = [0u8; 1024];
                while !raw.windows(4).any(|w| w == b"\r\n\r\n") && raw.len() < 32_768 {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => raw.extend_from_slice(&chunk[..n]),
                    }
                }
                if raw.is_empty() {
                    continue;
                }
                let head = String::from_utf8_lossy(&raw);
                let mut lines = head.split("\r\n");
                let line = lines.next().unwrap_or_default().to_owned();
                let mut headers = HashMap::new();
                for h in lines {
                    if h.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
                    }
                }
                let reply = handler(CapturedRequest { line, headers });
                let mut wire = format!(
                    "HTTP/1.1 {}\r\nContent-Type: application/json\r\n",
                    reply.status
                );
                for (k, v) in reply.headers {
                    wire.push_str(&format!("{k}: {v}\r\n"));
                }
                wire.push_str(&format!(
                    "Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                    reply.body.len(),
                    reply.body
                ));
                let _ = stream.write_all(wire.as_bytes());
            }
        });
        Self {
            addr,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for HeaderServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn v2_automation_and_artifact_publish_bind_full_projection_and_refuse_mutated_reread() {
    let posts = Arc::new(Mutex::new(Vec::<(String, HashMap<String, String>)>::new()));
    let posts_srv = posts.clone();
    let detail_override = Arc::new(Mutex::new(None::<serde_json::Value>));
    let detail_srv = detail_override.clone();

    let summary = json!({"data": [
        {
            "id": "per_art", "sessionID": "ses_1", "action": "artifact_publish",
            "resources": ["github-gist:public"], "save": ["github-gist:public"],
            "metadata": {"codenomadReviewDeferred": true}
        },
        {
            "id": "per_auto", "sessionID": "ses_1", "action": "code",
            "resources": ["nightly"],
            "metadata": {"codenomadReviewDeferred": true}
        }
    ]})
    .to_string();

    let art_detail = json!({"data": {
        "id": "per_art", "sessionID": "ses_1", "action": "artifact_publish",
        "resources": ["github-gist:public"], "save": ["github-gist:public"],
        "metadata": {
            "title": "Weekly report",
            "provider": "github-gist",
            "destination": "github-gist",
            "visibility": "public"
        }
    }});

    let auto_detail = json!({"data": {
        "id": "per_auto", "sessionID": "ses_1", "action": "code",
        "resources": ["nightly"],
        "metadata": {
            "automation": "nightly",
            "unattended": true,
            "trigger": {"type": "cron", "cron": "0 4 * * *", "tz": "UTC"},
            "code": "await tools.fs.read({ path: 'a.txt' })",
            "tools": ["fs.read"]
        }
    }});

    let server = HeaderServer::spawn(move |req| {
        if req.line.starts_with("POST ") {
            posts_srv.lock().unwrap().push((req.line, req.headers));
            return MockReply {
                status: "204 No Content",
                headers: vec![],
                body: String::new(),
            };
        }
        let body = if req.line.contains("/permission/per_art ") {
            detail_srv
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| art_detail.clone())
                .to_string()
        } else if req.line.contains("/permission/per_auto ") {
            detail_srv
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| auto_detail.clone())
                .to_string()
        } else {
            summary.clone()
        };
        MockReply {
            status: "200 OK",
            headers: vec![("x-codenomad-permission-review", "v2")],
            body,
        }
    });

    let runtime = rt();
    let backend = test_backend(server.addr, "ses_1");

    // 1. Summary marks both guarded categories as deferred on v2.
    let list = runtime
        .block_on(backend.permissions_snapshot())
        .unwrap()
        .rows;
    assert_eq!(list.len(), 2);
    assert!(
        list.iter()
            .all(|p| p.review_v2 && p.detail == Some(PermissionReviewDetail::Deferred))
    );

    // 2. Detail projections decode cleanly into typed structs.
    let art = runtime
        .block_on(backend.permission_detail("per_art"))
        .unwrap();
    assert!(art.supported && art.review_v2 && art.can_save);
    assert_eq!(
        art.detail,
        Some(PermissionReviewDetail::ArtifactPublish(Box::new(
            ArtifactPublishReview {
                title: "Weekly report".into(),
                provider: "github-gist".into(),
                destination: "github-gist".into(),
                visibility: ArtifactVisibility::Public,
            }
        )))
    );

    let auto = runtime
        .block_on(backend.permission_detail("per_auto"))
        .unwrap();
    assert!(auto.supported && auto.review_v2 && !auto.can_save);
    assert_eq!(
        auto.detail,
        Some(PermissionReviewDetail::Automation(Box::new(
            AutomationReview {
                name: "nightly".into(),
                trigger: AutomationTrigger::Cron {
                    cron: "0 4 * * *".into(),
                    tz: Some("UTC".into()),
                },
                payload: AutomationPayload::Code {
                    code: "await tools.fs.read({ path: 'a.txt' })".into(),
                    tools: vec!["fs.read".into()],
                },
            }
        )))
    );

    // 3. Mutated destination/visibility on re-read blocks POST before dispatch.
    *detail_override.lock().unwrap() = Some(json!({"data": {
        "id": "per_art", "sessionID": "ses_1", "action": "artifact_publish",
        "resources": ["github-gist:private"], "save": ["github-gist:private"],
        "metadata": {
            "title": "Weekly report",
            "provider": "github-gist",
            "destination": "github-gist",
            "visibility": "private"
        }
    }}));
    assert!(
        runtime
            .block_on(backend.agent_action(&Action::Permission(
                "per_art".into(),
                "once".into(),
                String::new(),
                Some(art.review()),
                None,
            )))
            .is_err()
    );
    assert!(posts.lock().unwrap().is_empty());

    // 4. Mutated schedule/tz on re-read blocks POST before dispatch.
    *detail_override.lock().unwrap() = Some(json!({"data": {
        "id": "per_auto", "sessionID": "ses_1", "action": "code",
        "resources": ["nightly"],
        "metadata": {
            "automation": "nightly",
            "unattended": true,
            "trigger": {"type": "cron", "cron": "* * * * *", "tz": "UTC"},
            "code": "await tools.fs.read({ path: 'a.txt' })",
            "tools": ["fs.read"]
        }
    }}));
    assert!(
        runtime
            .block_on(backend.agent_action(&Action::Permission(
                "per_auto".into(),
                "once".into(),
                String::new(),
                Some(auto.review()),
                None,
            )))
            .is_err()
    );
    assert!(posts.lock().unwrap().is_empty());

    // 5. Unchanged re-read sends v2 review header + v2:<64-hex> proof.
    *detail_override.lock().unwrap() = None;
    runtime
        .block_on(backend.agent_action(&Action::Permission(
            "per_art".into(),
            "always".into(),
            String::new(),
            Some(art.review()),
            None,
        )))
        .unwrap();
    runtime
        .block_on(backend.agent_action(&Action::Permission(
            "per_auto".into(),
            "once".into(),
            String::new(),
            Some(auto.review()),
            None,
        )))
        .unwrap();

    let sent = posts.lock().unwrap();
    assert_eq!(sent.len(), 2);
    for (_, headers) in sent.iter() {
        assert_eq!(
            headers
                .get("x-codenomad-permission-review")
                .map(String::as_str),
            Some("v2")
        );
        let proof = headers.get("x-codenomad-permission-diff").unwrap();
        assert!(
            proof.starts_with("v2:") && proof.len() == 67,
            "unexpected proof {proof}"
        );
    }
}

#[test]
fn server_conflict_409_never_replays_and_unavailable_keeps_reject_working() {
    let posts = Arc::new(Mutex::new(Vec::<(String, HashMap<String, String>)>::new()));
    let posts_srv = posts.clone();
    let list_body = json!({"data": [
        {
            "id": "per_art", "sessionID": "ses_1", "action": "artifact_publish",
            "resources": ["gist:local"],
            "metadata": {"codenomadReviewDeferred": true}
        },
        {
            "id": "per_bad", "sessionID": "ses_1", "action": "code",
            "resources": ["evt"],
            "metadata": {"codenomadReviewUnavailable": true}
        }
    ]})
    .to_string();
    let art_detail = json!({"data": {
        "id": "per_art", "sessionID": "ses_1", "action": "artifact_publish",
        "resources": ["gist:local"],
        "metadata": {"title": "Doc", "provider": "gist", "destination": "gist", "visibility": "local"}
    }})
    .to_string();

    let server = HeaderServer::spawn(move |req| {
        if req.line.starts_with("POST ") {
            let is_bad = req.line.contains("/permission/per_bad/reply");
            posts_srv.lock().unwrap().push((req.line, req.headers));
            return if is_bad {
                MockReply {
                    status: "204 No Content",
                    headers: vec![],
                    body: String::new(),
                }
            } else {
                MockReply {
                    status: "409 Conflict",
                    headers: vec![],
                    body: json!({"error": "permission_review_changed"}).to_string(),
                }
            };
        }
        let body = if req.line.contains("/permission/per_art ") {
            art_detail.clone()
        } else {
            list_body.clone()
        };
        MockReply {
            status: "200 OK",
            headers: vec![("x-codenomad-permission-review", "v2")],
            body,
        }
    });

    let runtime = rt();
    let backend = test_backend(server.addr, "ses_1");
    let list = runtime
        .block_on(backend.permissions_snapshot())
        .unwrap()
        .rows;
    let bad = list.iter().find(|p| p.id == "per_bad").unwrap();
    assert!(!bad.supported);
    assert_eq!(bad.detail, Some(PermissionReviewDetail::Unavailable));

    // Unavailable request refuses once/always without posting, but allows reject.
    assert!(
        runtime
            .block_on(backend.agent_action(&Action::Permission(
                "per_bad".into(),
                "once".into(),
                String::new(),
                Some(bad.review()),
                None,
            )))
            .is_err()
    );
    assert!(posts.lock().unwrap().is_empty());

    runtime
        .block_on(backend.agent_action(&Action::Permission(
            "per_bad".into(),
            "reject".into(),
            "incomplete".into(),
            None,
            None,
        )))
        .unwrap();
    assert_eq!(posts.lock().unwrap().len(), 1);
    assert_eq!(
        posts.lock().unwrap()[0]
            .1
            .get("x-codenomad-permission-review")
            .map(String::as_str),
        Some("v1")
    );

    // Server-side 409 conflict fails once with zero automatic replay.
    let art = runtime
        .block_on(backend.permission_detail("per_art"))
        .unwrap();
    assert!(
        runtime
            .block_on(backend.agent_action(&Action::Permission(
                "per_art".into(),
                "once".into(),
                String::new(),
                Some(art.review()),
                None,
            )))
            .is_err()
    );
    assert_eq!(
        posts.lock().unwrap().len(),
        2,
        "must not auto-replay on 409"
    );
}

#[test]
fn version_negotiation_blocks_guarded_fallback_on_v1_while_keeping_ordinary_permissions() {
    let posts = Arc::new(Mutex::new(Vec::<(String, HashMap<String, String>)>::new()));
    let posts_srv = posts.clone();
    // Simulate a real v1 server: summary-v1 strips automation/unattended on GET .../permission,
    // while GET .../permission/{id} returns raw OpenCode metadata without x-codenomad-permission-review: v2.
    let v1_list = json!({"data": [
        {
            "id": "per_auto_stripped", "sessionID": "ses_1", "action": "shell",
            "resources": ["echo nightly"],
            "metadata": {"codenomadPatchDeferred": false}
        },
        {
            "id": "per_art", "sessionID": "ses_1", "action": "artifact_publish",
            "resources": ["gist:public"],
            "metadata": {"codenomadPatchDeferred": false}
        },
        {
            "id": "per_ord", "sessionID": "ses_1", "action": "edit",
            "resources": ["a.rs"],
            "metadata": {"diff": "+ok\n", "path": "a.rs"}
        }
    ]})
    .to_string();
    let v1_auto_detail = json!({"data": {
        "id": "per_auto_stripped", "sessionID": "ses_1", "action": "shell",
        "resources": ["echo nightly"],
        "metadata": {
            "automation": "nightly",
            "unattended": true,
            "trigger": {"type": "cron", "cron": "0 3 * * *"},
            "command": "echo nightly"
        }
    }})
    .to_string();
    let v1_art_detail = json!({"data": {
        "id": "per_art", "sessionID": "ses_1", "action": "artifact_publish",
        "resources": ["gist:public"],
        "metadata": {"title": "Doc", "provider": "gist", "destination": "gist", "visibility": "public"}
    }})
    .to_string();
    let v1_ord_detail = json!({"data": {
        "id": "per_ord", "sessionID": "ses_1", "action": "edit",
        "resources": ["a.rs"],
        "metadata": {"diff": "+ok\n", "path": "a.rs"}
    }})
    .to_string();

    // Old v1 server (no x-codenomad-permission-review: v2 header).
    let server = HeaderServer::spawn(move |req| {
        if req.line.starts_with("POST ") {
            posts_srv.lock().unwrap().push((req.line, req.headers));
            return MockReply {
                status: "204 No Content",
                headers: vec![],
                body: String::new(),
            };
        }
        let body = if req.line.contains("/permission/per_auto_stripped ") {
            v1_auto_detail.clone()
        } else if req.line.contains("/permission/per_art ") {
            v1_art_detail.clone()
        } else if req.line.contains("/permission/per_ord ") {
            v1_ord_detail.clone()
        } else {
            v1_list.clone()
        };
        MockReply {
            status: "200 OK",
            headers: vec![],
            body,
        }
    });

    let runtime = rt();
    let backend = test_backend(server.addr, "ses_1");
    let rows = runtime
        .block_on(backend.permissions_snapshot())
        .unwrap()
        .rows;
    let auto_stripped = rows.iter().find(|p| p.id == "per_auto_stripped").unwrap();
    let art = rows.iter().find(|p| p.id == "per_art").unwrap();
    let ord = rows.iter().find(|p| p.id == "per_ord").unwrap();
    assert!(!auto_stripped.review_v2 && auto_stripped.detail.is_none());
    assert!(!art.review_v2 && art.detail.is_some());
    assert!(!ord.review_v2 && ord.detail.is_none());
    assert!(matches!(ord.diff, Some(PermissionDiff::Source { .. })));

    // Unattended automation stripped by v1 summary-v1 MUST be caught via detail re-read and refused.
    assert!(
        runtime
            .block_on(backend.agent_action(&Action::Permission(
                "per_auto_stripped".into(),
                "once".into(),
                String::new(),
                Some(auto_stripped.review()),
                None,
            )))
            .is_err()
    );
    // artifact_publish on v1 server MUST also refuse approval (no silent fallback to diff-only).
    assert!(
        runtime
            .block_on(backend.agent_action(&Action::Permission(
                "per_art".into(),
                "once".into(),
                String::new(),
                Some(art.review()),
                None,
            )))
            .is_err()
    );
    assert!(posts.lock().unwrap().is_empty());

    // Reject still works on v1 server.
    runtime
        .block_on(backend.agent_action(&Action::Permission(
            "per_auto_stripped".into(),
            "reject".into(),
            String::new(),
            None,
            None,
        )))
        .unwrap();

    // Ordinary permission still succeeds on v1 server with v1 header.
    runtime
        .block_on(backend.agent_action(&Action::Permission(
            "per_ord".into(),
            "once".into(),
            String::new(),
            Some(ord.review()),
            None,
        )))
        .unwrap();

    let sent = posts.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[1]
            .1
            .get("x-codenomad-permission-review")
            .map(String::as_str),
        Some("v1")
    );
    let v1_diff = sent[1].1.get("x-codenomad-permission-diff").unwrap();
    assert!(!v1_diff.starts_with("v2:"));
}
