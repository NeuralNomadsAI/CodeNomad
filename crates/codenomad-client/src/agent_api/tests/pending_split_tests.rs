use super::read_http_head;
use crate::agent_api::*;
use crate::backend::Backend;
use serde_json::json;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

#[test]
fn pending_requests_collects_external_permissions_and_routes_target_session_reply() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
    let recorded_srv = recorded.clone();
    let handle = std::thread::spawn(move || {
        for incoming in listener.incoming() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else {
                break;
            };
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]);
            let first_line = head.lines().next().unwrap_or("").to_string();
            recorded_srv.lock().unwrap().push(first_line.clone());
            let (status_line, body) = if first_line.starts_with("GET ")
                && first_line.contains("/session/ses_active/form")
            {
                ("200 OK", r#"{"data":[]}"#.to_string())
            } else if first_line.starts_with("GET ")
                && first_line.contains("/session/ses_other/form")
            {
                (
                    "200 OK",
                    r#"{"data":[{"id":"form_other","sessionID":"ses_other","title":"Other question","fields":[{"key":"ok","type":"boolean"}]}]}"#.to_string(),
                )
            } else if first_line.starts_with("GET ")
                && first_line.contains("/api/workspaces/ws1/worktrees")
            {
                (
                    "200 OK",
                    r#"{"worktrees":[{"directory":"/repo"}]}"#.to_string(),
                )
            } else if first_line.starts_with("GET ")
                && first_line.contains("/api/workspaces/ws1/pending-requests")
            {
                (
                    "200 OK",
                    r#"{"supported":true,"directories":[{"directory":"/repo","status":"ok","locations":[{"location":{"directory":"/repo"},"permissions":[{"id":"perm_active","sessionID":"ses_active","action":"read","resources":["a.rs"]},{"id":"perm_other","sessionID":"ses_other","action":"bash","resources":["cargo test"]}],"forms":[{"id":"form_other","sessionID":"ses_other","title":"Other question","fields":[{"key":"ok","type":"boolean"}]}]}]}]}"#.to_string(),
                )
            } else if first_line.starts_with("POST ")
                && first_line.contains("/session/ses_other/permission/perm_other/reply")
            {
                ("200 OK", r#"{"ok":true}"#.to_string())
            } else if first_line.starts_with("GET ")
                && first_line.contains("/session/ses_other/permission/perm_other")
            {
                (
                    "200 OK",
                    r#"{"data":{"id":"perm_other","sessionID":"ses_other","action":"bash","resources":["cargo test"]}}"#.to_string(),
                )
            } else if first_line.starts_with("GET ")
                && first_line.contains("/session/ses_other/permission")
            {
                (
                    "200 OK",
                    r#"{"data":[{"id":"perm_other","sessionID":"ses_other","action":"bash","resources":["cargo test"]}]}"#.to_string(),
                )
            } else if first_line.starts_with("POST ")
                && first_line.contains("/session/ses_other/form/form_other/reply")
            {
                ("200 OK", r#"{"ok":true}"#.to_string())
            } else {
                ("404 Not Found", r#"{"error":"unexpected"}"#.to_string())
            };
            let resp = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let mut backend = Backend::unauthenticated(&format!("http://{addr}")).unwrap();
    backend.workspace = "ws1".into();
    backend.session = "ses_active".into();
    backend.session_directory = Some("/repo".into());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let snap = rt.block_on(backend.forms_snapshot()).unwrap();
    assert!(snap.external_permissions_known);
    assert!(snap.external_permissions_complete);
    assert_eq!(snap.external_permissions.len(), 1);
    assert_eq!(snap.external_permissions[0].id, "perm_other");
    assert_eq!(snap.external_permissions[0].session_id, "ses_other");
    assert_eq!(snap.forms.len(), 1);
    assert_eq!(snap.forms[0].id, "form_other");
    assert_eq!(
        snap.forms[0].owner,
        FormOwner::OtherSession("ses_other".into())
    );

    rt.block_on(backend.agent_action(&Action::Permission(
        "perm_other".into(),
        "once".into(),
        String::new(),
        Some(snap.external_permissions[0].review()),
        Some("ses_other".into()),
    )))
    .unwrap();
    let form_outcome = rt.block_on(backend.agent_form_action(&Action::Answer(
        "form_other".into(),
        json!({"ok": true}),
        snap.forms[0].fields.clone(),
        FormOwner::OtherSession("ses_other".into()),
        snap.forms[0].kind,
    )));
    assert_eq!(form_outcome, FormReplyOutcome::Ok);

    let requests = recorded.lock().unwrap().clone();
    assert!(
        requests.iter().any(|line| line.starts_with("POST ")
            && line.contains("/session/ses_other/permission/perm_other/reply")),
        "permission reply must target the owning session route: {requests:?}"
    );
    assert!(
        requests.iter().any(|line| line.starts_with("POST ")
            && line.contains("/session/ses_other/form/form_other/reply")),
        "other-session form reply must target the owning session route: {requests:?}"
    );

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}

#[test]
fn pending_requests_splits_failed_batch_to_cover_healthy_siblings_in_same_batch() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let handle = std::thread::spawn(move || {
        for incoming in listener.incoming() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else {
                break;
            };
            let Some(head) = read_http_head(&mut stream) else {
                continue;
            };
            let first_line = head.lines().next().unwrap_or("");
            let (status_line, body) = if first_line.contains("/session/ses_active/form ") {
                ("200 OK", r#"{"data":[]}"#.to_string())
            } else if first_line.contains("/api/workspaces/ws1/worktrees ") {
                // 32 short worktrees -> two 16-directory batches ([0..16], [16..32]).
                let trees: Vec<_> = (0..32)
                    .map(|i| json!({"directory": format!("/repo/.wt/{i}")}))
                    .collect();
                ("200 OK", json!({"worktrees": trees}).to_string())
            } else if first_line.contains("/api/workspaces/ws1/pending-requests?") {
                let req_path = first_line.split_whitespace().nth(1).unwrap_or("");
                let parsed = reqwest::Url::parse(&format!("http://localhost{req_path}")).unwrap();
                let dirs: Vec<String> = parsed
                    .query_pairs()
                    .filter(|(k, _)| k == "directories")
                    .map(|(_, v)| v.into_owned())
                    .collect();
                // `/repo/.wt/3` poisons any RPC batch that includes it, simulating an
                // oversized or broken worktree in the same 16-directory batch as `/repo/.wt/5`.
                if dirs.iter().any(|d| d == "/repo/.wt/3") {
                    (
                        "500 Internal Server Error",
                        r#"{"error":"batch failed"}"#.to_string(),
                    )
                } else {
                    let entries: Vec<_> = dirs
                        .iter()
                        .map(|dir| {
                            if dir == "/repo/.wt/5" {
                                json!({
                                    "directory": dir,
                                    "status": "ok",
                                    "locations": [{
                                        "location": {"directory": dir},
                                        "permissions": [{
                                            "id": "perm_wt5_same_batch",
                                            "sessionID": "ses_wt5",
                                            "action": "bash",
                                            "resources": ["ls"]
                                        }],
                                        "forms": [{
                                            "id": "frm_wt5_same_batch",
                                            "sessionID": "ses_wt5",
                                            "title": "Healthy sibling in failed batch",
                                            "fields": [{"key": "ok", "type": "boolean"}]
                                        }]
                                    }]
                                })
                            } else {
                                json!({
                                    "directory": dir,
                                    "status": "ok",
                                    "locations": [{
                                        "location": {"directory": dir},
                                        "permissions": [],
                                        "forms": []
                                    }]
                                })
                            }
                        })
                        .collect();
                    (
                        "200 OK",
                        json!({"supported": true, "directories": entries}).to_string(),
                    )
                }
            } else {
                ("404 Not Found", r#"{"error":"unexpected"}"#.to_string())
            };
            let resp = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let mut backend = Backend::unauthenticated(&format!("http://{addr}")).unwrap();
    backend.workspace = "ws1".into();
    backend.session = "ses_active".into();
    backend.session_directory = Some("/repo".into());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let snap = rt.block_on(backend.forms_snapshot()).unwrap();
    assert!(
        !snap.global_complete,
        "snapshot must remain incomplete while /repo/.wt/3 fails"
    );
    assert!(
        snap.forms.iter().any(|f| f.id == "frm_wt5_same_batch"),
        "splitting the failed batch must discover forms from healthy sibling /repo/.wt/5 in the same batch"
    );
    assert!(
        snap.external_permissions
            .iter()
            .any(|p| p.id == "perm_wt5_same_batch"),
        "splitting the failed batch must discover permissions from healthy sibling /repo/.wt/5 in the same batch"
    );
    assert!(
        snap.scanned_global_directories
            .iter()
            .any(|d| d == "/repo/.wt/5"),
        "healthy sibling /repo/.wt/5 must be recorded as authoritatively scanned"
    );
    assert!(
        !snap
            .scanned_global_directories
            .iter()
            .any(|d| d == "/repo/.wt/3"),
        "poison worktree /repo/.wt/3 must NOT be marked scanned"
    );

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}

#[test]
fn pending_requests_depth_first_reaches_singletons_and_carries_splits_across_sweeps() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let seen_batch_sizes = Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
    let sizes_srv = seen_batch_sizes.clone();
    let handle = std::thread::spawn(move || {
        for incoming in listener.incoming() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else {
                break;
            };
            let Some(head) = read_http_head(&mut stream) else {
                continue;
            };
            let first_line = head.lines().next().unwrap_or("");
            let (status_line, body) = if first_line.contains("/session/ses_active/form ") {
                ("200 OK", r#"{"data":[]}"#.to_string())
            } else if first_line.contains("/api/workspaces/ws1/worktrees ") {
                // 32 directories -> two 16-directory batches initially.
                let trees: Vec<_> = (0..32)
                    .map(|i| json!({"directory": format!("/repo/.wt/{i}")}))
                    .collect();
                ("200 OK", json!({"worktrees": trees}).to_string())
            } else if first_line.contains("/api/workspaces/ws1/pending-requests?") {
                let req_path = first_line.split_whitespace().nth(1).unwrap_or("");
                let parsed = reqwest::Url::parse(&format!("http://localhost{req_path}")).unwrap();
                let dirs: Vec<String> = parsed
                    .query_pairs()
                    .filter(|(k, _)| k == "directories")
                    .map(|(_, v)| v.into_owned())
                    .collect();
                sizes_srv.lock().unwrap().push(dirs.len());
                // Simulate a 4 MiB aggregate payload limit: every multi-directory batch
                // (16, 8, 4, 2) fails, while singleton directory reads succeed!
                if dirs.len() > 1 {
                    (
                        "500 Internal Server Error",
                        r#"{"error":"payload exceeds 4 MiB"}"#.to_string(),
                    )
                } else {
                    let dir = &dirs[0];
                    let forms = if dir == "/repo/.wt/1" || dir == "/repo/.wt/31" {
                        json!([{
                            "id": format!("frm_{}", dir.rsplit('/').next().unwrap()),
                            "sessionID": format!("ses_{}", dir.rsplit('/').next().unwrap()),
                            "title": "Singleton form",
                            "fields": [{"key": "ok", "type": "boolean"}]
                        }])
                    } else {
                        json!([])
                    };
                    let entry = json!({
                        "directory": dir,
                        "status": "ok",
                        "locations": [{
                            "location": {"directory": dir},
                            "permissions": [],
                            "forms": forms
                        }]
                    });
                    (
                        "200 OK",
                        json!({"supported": true, "directories": [entry]}).to_string(),
                    )
                }
            } else {
                ("404 Not Found", r#"{"error":"unexpected"}"#.to_string())
            };
            let resp = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let mut backend = Backend::unauthenticated(&format!("http://{addr}")).unwrap();
    backend.workspace = "ws1".into();
    backend.session = "ses_active".into();
    backend.session_directory = Some("/repo".into());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    // 1. Depth-first splitting drills 16 -> 8 -> 4 -> 2 -> 1, learns singleton batching,
    //    and covers all 32 readable worktrees without repeating doomed 16-dir batches.
    let snap = rt.block_on(backend.forms_snapshot()).unwrap();
    assert!(
        snap.global_complete,
        "depth-first splitting must reach singletons and complete all 32 readable worktrees"
    );
    assert!(snap.forms.iter().any(|f| f.id == "frm_1"));
    assert!(snap.forms.iter().any(|f| f.id == "frm_31"));
    let sizes = seen_batch_sizes.lock().unwrap().clone();
    let multi_16 = sizes.iter().filter(|&&n| n == 16).count();
    assert_eq!(
        multi_16, 1,
        "after learning singleton batch size from batch 0, must NOT retry 16-dir batches: {sizes:?}"
    );

    // 2. Carried-forward unfinished splits resume from smaller sub-batches on the next sweep
    //    instead of restarting at 16-directory batches.
    seen_batch_sizes.lock().unwrap().clear();
    backend.client.set_pending_scan_state(
        "ws1",
        crate::http::PendingScanState {
            cursor: 0,
            pending_splits: vec![
                vec!["/repo/.wt/0".into(), "/repo/.wt/1".into()],
                vec!["/repo/.wt/2".into(), "/repo/.wt/3".into()],
            ],
            max_batch_size: Some(1),
        },
    );
    let carried = rt.block_on(backend.forms_snapshot()).unwrap();
    assert!(carried.global_complete);
    assert!(carried.forms.iter().any(|f| f.id == "frm_1"));
    assert!(carried.forms.iter().any(|f| f.id == "frm_31"));
    let carried_sizes = seen_batch_sizes.lock().unwrap().clone();
    assert!(
        carried_sizes.iter().all(|&n| n == 1),
        "carried split state with max_batch_size=1 must immediately issue singleton reads: {carried_sizes:?}"
    );

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}

#[test]
fn pending_requests_caps_hanging_leading_batch_so_healthy_trailing_worktrees_are_not_starved() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let handle = std::thread::spawn(move || {
        for incoming in listener.incoming() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else {
                break;
            };
            // Handle each connection on its own thread so a hanging batch does not block
            // subsequent healthy batches on the test server.
            std::thread::spawn(move || {
                let Some(head) = read_http_head(&mut stream) else {
                    return;
                };
                let first_line = head.lines().next().unwrap_or("");
                let (status_line, body) = if first_line.contains("/session/ses_active/form ") {
                    ("200 OK", r#"{"data":[]}"#.to_string())
                } else if first_line.contains("/api/workspaces/ws1/worktrees ") {
                    // 32 directories -> batch 0 (`0..16`, hangs) + batch 1 (`16..32`, healthy).
                    let trees: Vec<_> = (0..32)
                        .map(|i| json!({"directory": format!("/repo/.wt/{i}")}))
                        .collect();
                    ("200 OK", json!({"worktrees": trees}).to_string())
                } else if first_line.contains("/api/workspaces/ws1/pending-requests?") {
                    let req_path = first_line.split_whitespace().nth(1).unwrap_or("");
                    let parsed =
                        reqwest::Url::parse(&format!("http://localhost{req_path}")).unwrap();
                    let dirs: Vec<String> = parsed
                        .query_pairs()
                        .filter(|(k, _)| k == "directories")
                        .map(|(_, v)| v.into_owned())
                        .collect();
                    // Any batch touching `0..16` stalls longer than the entire sweep budget.
                    let touches_slow = dirs.iter().any(|d| {
                        d.rsplit('/')
                            .next()
                            .and_then(|n| n.parse::<usize>().ok())
                            .is_some_and(|idx| idx < 16)
                    });
                    if touches_slow {
                        std::thread::sleep(Duration::from_millis(1600));
                    }
                    let entries: Vec<_> = dirs
                        .iter()
                        .map(|dir| {
                            let forms = if dir == "/repo/.wt/20" {
                                json!([{
                                    "id": "frm_wt20",
                                    "sessionID": "ses_wt20",
                                    "title": "Healthy trailing form",
                                    "fields": [{"key": "ok", "type": "boolean"}]
                                }])
                            } else {
                                json!([])
                            };
                            json!({
                                "directory": dir,
                                "status": "ok",
                                "locations": [{
                                    "location": {"directory": dir},
                                    "permissions": [],
                                    "forms": forms
                                }]
                            })
                        })
                        .collect();
                    (
                        "200 OK",
                        json!({"supported": true, "directories": entries}).to_string(),
                    )
                } else {
                    ("404 Not Found", r#"{"error":"unexpected"}"#.to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            });
        }
    });

    let mut backend = Backend::unauthenticated(&format!("http://{addr}")).unwrap();
    backend.workspace = "ws1".into();
    backend.session = "ses_active".into();
    backend.session_directory = Some("/repo".into());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    // Sweep 1: leading batch `0..16` hits the per-batch cap (1/3 of 1200ms = 400ms),
    // defers splitting while fresh batches remain, and immediately reaches `16..32`!
    let snap1 = rt
        .block_on(
            backend
                .forms_snapshot_with_budgets(Duration::from_secs(5), Duration::from_millis(1200)),
        )
        .unwrap();
    assert!(
        snap1.forms.iter().any(|f| f.id == "frm_wt20"),
        "hanging leading batch must be capped so healthy trailing worktrees are discovered on sweep 1"
    );

    // Sweep 2 (with carried splits from `0..16`): interleaving carried splits with fresh
    // batches ensures healthy `16..32` is STILL discovered even while `0..16` keeps hanging.
    let snap2 = rt
        .block_on(
            backend
                .forms_snapshot_with_budgets(Duration::from_secs(5), Duration::from_millis(1200)),
        )
        .unwrap();
    assert!(
        snap2.forms.iter().any(|f| f.id == "frm_wt20"),
        "carried splits from a persistently hanging batch must not starve healthy trailing worktrees on sweep 2"
    );

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}

#[test]
fn a_server_timeout_ends_the_sweep_without_splitting() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let recorded = Arc::new(Mutex::new(0));
    let recorded_srv = recorded.clone();
    let handle = std::thread::spawn(move || {
        for incoming in listener.incoming() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else {
                break;
            };
            let Some(head) = read_http_head(&mut stream) else {
                continue;
            };
            let first_line = head.lines().next().unwrap_or("");
            let (status_line, body) = if first_line.contains("/session/ses_active/form ") {
                ("200 OK", r#"{"data":[]}"#.to_string())
            } else if first_line.contains("/api/workspaces/ws1/worktrees ") {
                // Two batches, so that a split or a second batch would show.
                let trees: Vec<_> = (0..20)
                    .map(|i| json!({"directory": format!("/repo/.wt/{i}")}))
                    .collect();
                ("200 OK", json!({"worktrees": trees}).to_string())
            } else {
                *recorded_srv.lock().unwrap() += 1;
                (
                    "503 Service Unavailable",
                    r#"{"error":"unavailable","code":"timeout"}"#.to_string(),
                )
            };
            let resp = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let mut backend = Backend::unauthenticated(&format!("http://{addr}")).unwrap();
    backend.workspace = "ws1".into();
    backend.session = "ses_active".into();
    backend.session_directory = Some("/repo".into());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let snap = rt.block_on(backend.forms_snapshot()).unwrap();
    assert!(!snap.global_complete);
    assert!(snap.attempted_global_directories.is_empty());
    assert_eq!(*recorded.lock().unwrap(), 1);

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}
