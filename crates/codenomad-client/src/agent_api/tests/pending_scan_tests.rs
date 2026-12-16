use super::{TestServer, read_http_head, test_backend};
use crate::backend::Backend;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

fn global_form(id: &str) -> Value {
    json!({"id": id, "sessionID": "global", "title": "Q",
        "fields": [{"key": "ok", "type": "boolean"}]})
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn pending_directory(directory: &str, forms: Value, permissions: Value) -> Value {
    json!({"directory":directory,"status":"ok","locations":[{
        "location":{"directory":directory},"forms":forms,"permissions":permissions
    }]})
}

#[test]
fn pending_single_location_with_a_large_patch_fits_the_broker_budget() {
    let server = TestServer::spawn(|line, _| {
        if line.contains("/worktrees ") {
            return json!({"worktrees":[{"directory":"/repo"}]}).to_string();
        }
        let permissions = json!([{
            "id":"p1","sessionID":"ses_other","action":"edit","resources":["a.rs"],
            "metadata":{"diff":"x".repeat(2 * 1024 * 1024)}
        }]);
        let dir = pending_directory("/repo", json!([]), permissions);
        json!({"supported":true,"directories":[dir]}).to_string()
    });
    let backend = test_backend(server.addr, "ses_active");
    let snapshot = runtime().block_on(backend.global_forms_only_snapshot());
    assert!(snapshot.external_permissions.iter().any(|p| p.id == "p1"));
}

#[test]
fn pending_undecodable_form_does_not_settle_a_known_request() {
    let rt = runtime();
    let mut large = global_form("f1");
    large["fields"] = Value::Array(
        (0..33)
            .map(|n| json!({"key": format!("q{n}"), "type": "boolean"}))
            .collect(),
    );
    let server = TestServer::spawn(move |line, _| {
        if line.contains("/worktrees ") {
            return json!({"worktrees":[{"directory":"/repo"}]}).to_string();
        }
        if line.contains("/session/ses_active/form ") {
            return json!({"data":[]}).to_string();
        }
        let rows = json!([large, global_form("f2")]);
        if line.contains("/pending-requests?") {
            let dir = pending_directory("/repo", rows, json!([]));
            return json!({"supported":true,"directories":[dir]}).to_string();
        }
        json!({"location":{"directory":"/repo"},"data":rows}).to_string()
    });
    let backend = test_backend(server.addr, "ses_active");
    let snapshot = rt.block_on(backend.global_forms_only_snapshot());
    let mut prior = snapshot
        .forms
        .iter()
        .find(|f| f.id == "f2")
        .unwrap()
        .clone();
    prior.id = "f1".into();
    let retry = rt.block_on(backend.reconcile_form_owner(&prior.owner));
    let merged = snapshot.merge_prior(&[prior], None);
    assert_eq!(
        (
            merged.iter().any(|f| f.id == "f1"),
            retry.is_none_or(|s| s.forms.iter().any(|f| f.id == "f1")),
        ),
        (true, true),
        "neither the project scan nor the owner read may report f1 absent"
    );
}

#[test]
fn review_input_active_permissions_do_not_hide_the_only_external_permission() {
    let server = TestServer::spawn(|line, _| {
        if line.contains("/worktrees ") {
            return json!({"worktrees":[{"directory":"/repo"}]}).to_string();
        }
        let rows = (0..129)
            .map(|i| {
                let session = if i < 128 { "ses_active" } else { "ses_other" };
                json!({"id":format!("p{i}"),"sessionID":session,"action":"read","resources":["a.rs"]})
            })
            .collect();
        let dir = pending_directory("/repo", json!([]), Value::Array(rows));
        json!({"supported":true,"directories":[dir]}).to_string()
    });
    let backend = test_backend(server.addr, "ses_active");
    let snapshot = runtime().block_on(backend.global_forms_only_snapshot());
    let external = &snapshot.external_permissions;
    assert_eq!(external.len(), 1);
    assert_eq!(external[0].id, "p128");
    assert_eq!(external[0].session_id, "ses_other");
    assert!(snapshot.external_permissions_complete);
    assert_eq!(snapshot.scanned_global_directories, ["/repo"]);

    let other = test_backend(server.addr, "ses_third");
    let partial = runtime().block_on(other.global_forms_only_snapshot());
    assert_eq!(partial.external_permissions.len(), 128);
    assert!(!partial.external_permissions_complete);
    assert!(partial.scanned_global_directories.is_empty());
}

#[test]
fn pending_large_location_keeps_the_only_external_form() {
    let server = TestServer::spawn(|line, _| {
        if line.contains("/worktrees ") {
            return json!({"worktrees":[{"directory":"/repo"}]}).to_string();
        }
        let mut rows = Vec::new();
        for i in 0..128 {
            let mut row = global_form(&format!("f{i}"));
            row["sessionID"] = json!("ses_active");
            rows.push(row);
        }
        rows.push(global_form("external"));
        let dir = pending_directory("/repo", Value::Array(rows), json!([]));
        json!({"supported":true,"directories":[dir]}).to_string()
    });
    let backend = test_backend(server.addr, "ses_active");
    let snapshot = runtime().block_on(backend.global_forms_only_snapshot());
    assert!(snapshot.forms.iter().any(|f| f.id == "external"));
}

#[test]
fn pending_full_form_page_does_not_hide_a_permission_in_the_next_worktree() {
    let server = TestServer::spawn(|line, _| {
        if line.contains("/worktrees ") {
            return json!({"worktrees":[{"directory":"/a"},{"directory":"/b"}]}).to_string();
        }
        let path = line.split_whitespace().nth(1).unwrap();
        let url = reqwest::Url::parse(&format!("http://localhost{path}")).unwrap();
        let entries: Vec<_> = url
            .query_pairs()
            .map(|(_, dir)| {
                if dir == "/a" {
                    let forms = (0..128).map(|i| global_form(&format!("f{i}"))).collect();
                    return pending_directory(&dir, Value::Array(forms), json!([]));
                }
                let permissions = json!([{
                    "id":"p1","sessionID":"ses_other","action":"read","resources":["a.rs"]
                }]);
                pending_directory(&dir, json!([global_form("later")]), permissions)
            })
            .collect();
        json!({"supported":true,"directories":entries}).to_string()
    });
    let backend = test_backend(server.addr, "ses_active");
    let rt = runtime();
    let first = rt.block_on(backend.global_forms_only_snapshot());
    assert_eq!(first.forms.len(), 128);
    assert!(!first.global_complete);
    assert_eq!(first.scanned_global_directories, ["/a"]);
    let next = rt.block_on(backend.global_forms_only_snapshot());
    assert!(next.forms.iter().any(|f| f.id == "later"));
    assert!(
        first
            .external_permissions
            .iter()
            .chain(&next.external_permissions)
            .any(|p| p.id == "p1"),
        "a full form page starved /b even on the follow-up scan"
    );
}

#[test]
fn pending_fallback_revisits_the_directory_truncated_at_the_form_limit() {
    let server = TestServer::spawn(|line, _| {
        if line.contains("/worktrees ") {
            return json!({"worktrees":[{"directory":"/a"},{"directory":"/b"}]}).to_string();
        }
        if line.contains("/pending-requests?") {
            return json!({"supported":false}).to_string();
        }
        let path = line.split_whitespace().nth(1).unwrap();
        let url = reqwest::Url::parse(&format!("http://localhost{path}")).unwrap();
        let (_, dir) = url.query_pairs().next().unwrap();
        let rows: Vec<_> = if dir == "/a" {
            (0..127).map(|i| global_form(&format!("f{i}"))).collect()
        } else {
            vec![global_form("first"), global_form("last")]
        };
        json!({"data":rows}).to_string()
    });
    let backend = test_backend(server.addr, "ses_active");
    let rt = runtime();
    let first = rt.block_on(backend.global_forms_only_snapshot());
    assert!(!first.global_complete);
    assert_eq!(first.forms.len(), 128);
    let next = rt.block_on(backend.global_forms_only_snapshot());
    assert!(next.forms.iter().any(|f| f.id == "last"));
}

#[test]
fn pending_requests_batches_over_128_worktrees_without_dropping_deep_worktree_forms() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let batch_sizes = Arc::new(Mutex::new(Vec::<usize>::new()));
    let batch_sizes_srv = batch_sizes.clone();
    let handle = std::thread::spawn(move || {
        for incoming in listener.incoming() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else {
                break;
            };
            let mut buf = [0u8; 16384];
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                continue;
            }
            let head = String::from_utf8_lossy(&buf[..n]);
            let first_line = head.lines().next().unwrap_or("");
            let (status_line, body) = if first_line.starts_with("GET ")
                && first_line.contains("/session/ses_active/form")
            {
                ("200 OK", r#"{"data":[]}"#.to_string())
            } else if first_line.starts_with("GET ")
                && first_line.contains("/api/workspaces/ws1/worktrees")
            {
                let mut trees = vec![json!({"directory": "/repo"})];
                for i in 1..150 {
                    trees.push(json!({"directory": format!("/repo/.wt/{i}")}));
                }
                ("200 OK", json!({"worktrees": trees}).to_string())
            } else if first_line.starts_with("GET ")
                && first_line.contains("/api/workspaces/ws1/pending-requests?")
            {
                let target = first_line.split_whitespace().nth(1).unwrap_or("");
                let parsed = reqwest::Url::parse(&format!("http://localhost{target}")).unwrap();
                let dirs: Vec<String> = parsed
                    .query_pairs()
                    .filter(|(k, _)| k == "directories")
                    .map(|(_, v)| v.into_owned())
                    .collect();
                batch_sizes_srv.lock().unwrap().push(dirs.len());
                let entries: Vec<Value> = dirs
                    .into_iter()
                    .map(|dir| {
                        let forms = if dir == "/repo/.wt/140" {
                            json!([{
                                "id": "form_deep",
                                "sessionID": "ses_deep",
                                "title": "Deep worktree form",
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
    assert!(snap.global_complete);
    assert!(snap.external_permissions_complete);
    assert_eq!(snap.forms.len(), 1);
    assert_eq!(snap.forms[0].id, "form_deep");
    let sizes = batch_sizes.lock().unwrap().clone();
    assert!(
        sizes.len() > 1 && sizes.iter().all(|&n| n > 0 && n <= 64),
        "expected multiple bounded pending-requests batches: {sizes:?}"
    );
    assert_eq!(sizes.iter().sum::<usize>(), 150);

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}

#[test]
fn pending_requests_preserves_progress_across_budget_exhaustion_to_reach_late_batch() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let slow_first_pass = Arc::new(AtomicBool::new(true));
    let slow_srv = slow_first_pass.clone();
    let record_pass2 = Arc::new(AtomicBool::new(false));
    let record_pass2_srv = record_pass2.clone();
    let pass2_first_dirs = Arc::new(Mutex::new(Vec::<String>::new()));
    let pass2_first_dirs_srv = pass2_first_dirs.clone();
    let handle = std::thread::spawn(move || {
        let mut workers = Vec::new();
        for incoming in listener.incoming() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else {
                break;
            };
            let stop_conn = stop_srv.clone();
            let slow_conn = slow_srv.clone();
            let record_conn = record_pass2_srv.clone();
            let dirs_conn = pass2_first_dirs_srv.clone();
            workers.push(std::thread::spawn(move || {
                let mut buf = [0u8; 16384];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    return;
                }
                let head = String::from_utf8_lossy(&buf[..n]);
                let first_line = head.lines().next().unwrap_or("");
                let (status_line, body) = if first_line.starts_with("GET ")
                    && first_line.contains("/session/ses_active/form")
                {
                    ("200 OK", r#"{"data":[]}"#.to_string())
                } else if first_line.starts_with("GET ")
                    && first_line.contains("/api/workspaces/ws1/worktrees")
                {
                    let mut trees = vec![json!({"directory": "/repo"})];
                    for i in 1..80 {
                        trees.push(json!({"directory": format!("/repo/.wt/{i}")}));
                    }
                    ("200 OK", json!({"worktrees": trees}).to_string())
                } else if first_line.starts_with("GET ")
                    && first_line.contains("/api/workspaces/ws1/pending-requests?")
                {
                    let target = first_line.split_whitespace().nth(1).unwrap_or("");
                    let parsed =
                        reqwest::Url::parse(&format!("http://localhost{target}")).unwrap();
                    let dirs: Vec<String> = parsed
                        .query_pairs()
                        .filter(|(k, _)| k == "directories")
                        .map(|(_, v)| v.into_owned())
                        .collect();
                    if record_conn.load(Ordering::SeqCst) {
                        if let Some(first_dir) = dirs.first() {
                            dirs_conn.lock().unwrap().push(first_dir.clone());
                        }
                    }
                    // On the first pass, sleep past the short budget for non-root batches so
                    // batch 0 completes while batches 1..3 time out and cursor advances to 16.
                    if slow_conn.load(Ordering::SeqCst) && !dirs.iter().any(|d| d == "/repo") {
                        for _ in 0..25 {
                            if stop_conn.load(Ordering::SeqCst) {
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    }
                    let entries: Vec<Value> = dirs
                        .into_iter()
                        .map(|dir| {
                            let forms = if dir == "/repo/.wt/75" {
                                json!([{
                                    "id": "form_late",
                                    "sessionID": "ses_late",
                                    "title": "Late batch form",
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
            }));
        }
        for worker in workers {
            let _ = worker.join();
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
    // Pass 1 exhausts the 100ms global budget after batch 0 (0..16), preserving progress at 16.
    let first = rt
        .block_on(
            backend.forms_snapshot_with_budgets(Duration::from_secs(5), Duration::from_millis(100)),
        )
        .unwrap();
    assert!(!first.global_complete);
    assert!(first.forms.is_empty());
    assert_eq!(backend.client.pending_scan_cursor("ws1"), 16);

    // Pass 2 resumes at directory index 16 (`/repo/.wt/16`) so wave 0 covers indices 16..80
    // (discovering `form_late` at `/repo/.wt/75`) before wave 1 wraps back to `/repo`.
    slow_first_pass.store(false, Ordering::SeqCst);
    record_pass2.store(true, Ordering::SeqCst);
    let second = rt
        .block_on(
            backend.forms_snapshot_with_budgets(Duration::from_secs(5), Duration::from_secs(5)),
        )
        .unwrap();
    assert!(second.global_complete);
    assert_eq!(second.forms.len(), 1);
    assert_eq!(second.forms[0].id, "form_late");
    let recorded = pass2_first_dirs.lock().unwrap().clone();
    assert_eq!(
        recorded.len(),
        5,
        "second scan should issue all 5 batches (4 resumed + 1 wrapped)"
    );
    assert_eq!(
        recorded[0], "/repo/.wt/16",
        "second scan's initial batch must resume at saved cursor 16 rather than restarting at /repo"
    );
    let mut remaining = recorded[1..].to_vec();
    remaining.sort();
    assert_eq!(
        remaining,
        vec!["/repo", "/repo/.wt/32", "/repo/.wt/48", "/repo/.wt/64"],
        "remaining concurrent wave must cover 32..80 and wrap back to /repo"
    );
    assert_eq!(backend.client.pending_scan_cursor("ws1"), 0);

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}

#[test]
fn pending_requests_repeated_wave_exhaustion_over_160_dirs_advances_fairly_without_oscillating() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    // Track which batch index starts each pass (fast batch 0) vs subsequent wave (explicitly
    // parked on `wave_gate` until the pass's budget expires and releases the gate).
    let pass_first_batch = Arc::new(Mutex::new(Option::<String>::None));
    let pass_first_srv = pass_first_batch.clone();
    let wave_gate = Arc::new((Mutex::new(0usize), std::sync::Condvar::new()));
    let wave_gate_srv = wave_gate.clone();
    let handle = std::thread::spawn(move || {
        let mut workers = Vec::new();
        for incoming in listener.incoming() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else {
                break;
            };
            let stop_conn = stop_srv.clone();
            let first_conn = pass_first_srv.clone();
            let gate_conn = wave_gate_srv.clone();
            workers.push(std::thread::spawn(move || {
                let Some(head) = read_http_head(&mut stream) else {
                    return;
                };
                let first_line = head.lines().next().unwrap_or("");
                let (status_line, body) = if first_line.starts_with("GET ")
                    && first_line.contains("/session/ses_active/form")
                {
                    ("200 OK", r#"{"data":[]}"#.to_string())
                } else if first_line.starts_with("GET ")
                    && first_line.contains("/api/workspaces/ws1/worktrees")
                {
                    let mut trees = vec![json!({"directory": "/repo"})];
                    for i in 1..160 {
                        trees.push(json!({"directory": format!("/repo/.wt/{i}")}));
                    }
                    ("200 OK", json!({"worktrees": trees}).to_string())
                } else if first_line.starts_with("GET ")
                    && first_line.contains("/api/workspaces/ws1/pending-requests?")
                {
                    let target = first_line.split_whitespace().nth(1).unwrap_or("");
                    let parsed =
                        reqwest::Url::parse(&format!("http://localhost{target}")).unwrap();
                    let dirs: Vec<String> = parsed
                        .query_pairs()
                        .filter(|(k, _)| k == "directories")
                        .map(|(_, v)| v.into_owned())
                        .collect();
                    let is_batch0 = first_conn.lock().unwrap().as_deref()
                        == dirs.first().map(String::as_str);
                    if !is_batch0 {
                        let (lock, cv) = &*gate_conn;
                        let mut epoch = lock.lock().unwrap();
                        let seen = *epoch;
                        while *epoch == seen && !stop_conn.load(Ordering::SeqCst) {
                            epoch = cv.wait(epoch).unwrap();
                        }
                        return;
                    }
                    let entries: Vec<Value> = dirs
                        .into_iter()
                        .map(|dir| {
                            let forms = if dir == "/repo/.wt/155" {
                                json!([{
                                    "id": "form_155",
                                    "sessionID": "ses_155",
                                    "title": "Deepest worktree form",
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
            }));
        }
        for worker in workers {
            let _ = worker.join();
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
    let mut observed_cursors = Vec::new();
    let mut discovered_155 = false;
    // 160 dirs = 10 batches of 16. Even when wave 1 (batches 1..4) times out on EVERY pass
    // with batches 5..9 still unstarted, the cursor must advance monotonically by 16 per pass
    // (`16, 32, 48, 64, 80, 96, 112, 128, 144, 0`) instead of oscillating `0 <-> 80`.
    for pass in 0..10usize {
        let expected_start = if pass == 0 {
            "/repo".to_string()
        } else {
            format!("/repo/.wt/{}", pass * 16)
        };
        *pass_first_batch.lock().unwrap() = Some(expected_start);
        let snap = rt
            .block_on(
                backend.forms_snapshot_with_budgets(
                    Duration::from_secs(5),
                    Duration::from_millis(250),
                ),
            )
            .unwrap();
        {
            let (lock, cv) = &*wave_gate;
            *lock.lock().unwrap() += 1;
            cv.notify_all();
        }
        assert!(!snap.global_complete);
        if snap.forms.iter().any(|f| f.id == "form_155") {
            discovered_155 = true;
        }
        observed_cursors.push(backend.client.pending_scan_cursor("ws1"));
    }
    assert_eq!(
        observed_cursors,
        vec![16, 32, 48, 64, 80, 96, 112, 128, 144, 0],
        "repeated wave exhaustion must step cleanly through all 10 batches without oscillating"
    );
    assert!(
        discovered_155,
        "deepest worktree /repo/.wt/155 must be reached across repeated partial passes"
    );

    stop.store(true, Ordering::SeqCst);
    {
        let (lock, cv) = &*wave_gate;
        *lock.lock().unwrap() += 1;
        cv.notify_all();
    }
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}

#[test]
fn pending_requests_failed_leading_batches_still_reach_healthy_trailing_worktrees() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let handle = std::thread::spawn(move || {
        let mut workers = Vec::new();
        for incoming in listener.incoming() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else {
                break;
            };
            workers.push(std::thread::spawn(move || {
                let Some(head) = read_http_head(&mut stream) else {
                    return;
                };
                let first_line = head.lines().next().unwrap_or("");
                let (status_line, body) = if first_line.starts_with("GET ")
                    && first_line.contains("/session/ses_active/form")
                {
                    ("200 OK", r#"{"data":[]}"#.to_string())
                } else if first_line.starts_with("GET ")
                    && first_line.contains("/api/workspaces/ws1/worktrees")
                {
                    let mut trees = vec![json!({"directory": "/repo"})];
                    for i in 1..160 {
                        trees.push(json!({"directory": format!("/repo/.wt/{i}")}));
                    }
                    ("200 OK", json!({"worktrees": trees}).to_string())
                } else if first_line.starts_with("GET ")
                    && first_line.contains("/api/workspaces/ws1/pending-requests?")
                {
                    let target = first_line.split_whitespace().nth(1).unwrap_or("");
                    let parsed =
                        reqwest::Url::parse(&format!("http://localhost{target}")).unwrap();
                    let dirs: Vec<String> = parsed
                        .query_pairs()
                        .filter(|(k, _)| k == "directories")
                        .map(|(_, v)| v.into_owned())
                        .collect();
                    // Fail the first 5 batches (dirs 0..80) with HTTP 500; batches 5..9 are healthy.
                    let is_broken = dirs.first().is_some_and(|first| {
                        first == "/repo"
                            || first
                                .strip_prefix("/repo/.wt/")
                                .and_then(|s| s.parse::<usize>().ok())
                                .is_some_and(|idx| idx < 80)
                    });
                    if is_broken {
                        ("500 Internal Server Error", r#"{"error":"broken batch"}"#.to_string())
                    } else {
                        let entries: Vec<Value> = dirs
                            .into_iter()
                            .map(|dir| {
                                let forms = if dir == "/repo/.wt/155" {
                                    json!([{
                                        "id": "form_healthy_155",
                                        "sessionID": "ses_155",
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
                    }
                } else {
                    ("404 Not Found", r#"{"error":"unexpected"}"#.to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }));
        }
        for worker in workers {
            let _ = worker.join();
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
        "failed leading batches must keep global_complete false"
    );
    assert!(
        snap.forms.iter().any(|f| f.id == "form_healthy_155"),
        "failing leading batches must not prevent reaching healthy trailing worktrees"
    );
    assert!(
        snap.attempted_global_directories.len() == 160,
        "all 160 directories must be recorded as attempted"
    );
    assert!(
        snap.scanned_global_directories.len() == 80,
        "only the 80 healthy directories may be recorded as authoritatively scanned"
    );

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}
