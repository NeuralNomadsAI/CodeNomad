use super::{read_http_head, test_backend};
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
fn global_forms_discovered_and_routed_with_native_location_headers() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let recorded = Arc::new(Mutex::new(
        Vec::<(String, Option<String>, Option<String>)>::new(),
    ));
    let recorded_srv = recorded.clone();
    let mode = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mode_srv = mode.clone();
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
            let header = |name: &str| {
                head.lines().find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.eq_ignore_ascii_case(name).then(|| v.trim().to_string())
                })
            };
            let dir_hdr = header("x-opencode-directory");
            let loc_hdr = header("x-codenomad-location");
            recorded_srv
                .lock()
                .unwrap()
                .push((first_line.clone(), dir_hdr, loc_hdr));
            let cur_mode = mode_srv.load(Ordering::SeqCst);
            let (status_line, body) = if first_line.starts_with("GET ")
                && first_line.contains("/session/ses_g/form")
            {
                (
                    "200 OK",
                    r#"{"data":[{"id":"f_sess","sessionID":"ses_g","title":"Session Q","fields":[{"key":"ok","type":"boolean"}]}]}"#.to_string(),
                )
            } else if first_line.starts_with("GET ")
                && first_line.contains("/api/workspaces/ws1/worktrees")
            {
                match cur_mode {
                    0 => (
                        "200 OK",
                        r#"{"worktrees":[{"directory":"/工作/100% ready"}]}"#.to_string(),
                    ),
                    1 => (
                        "200 OK",
                        r#"{"worktrees":[{"directory":"/worktree"}]}"#.to_string(),
                    ),
                    2 => (
                        "200 OK",
                        r#"{"worktrees":[{"directory":"/工作/100% ready"}]}"#.to_string(),
                    ),
                    _ => (
                        "500 Internal Server Error",
                        r#"{"error":"worktrees down"}"#.to_string(),
                    ),
                }
            } else if first_line.starts_with("GET ")
                && first_line.contains("/api/workspaces/ws1/pending-requests")
            {
                match cur_mode {
                    0 => (
                        "200 OK",
                        r#"{"supported":true,"directories":[{"directory":"/工作/100% ready","status":"ok","locations":[{"location":{"directory":"/工作/100% ready","workspaceID":"ws-legacy"},"permissions":[],"forms":[{"id":"f_global_legacy","sessionID":"global","title":"MCP Auth","fields":[{"key":"auth","type":"external","url":"https://example.com/auth"}]},{"id":"f_other","sessionID":"ses_other","title":"Other","fields":[{"key":"x","type":"string"}]}]}]}]}"#.to_string(),
                    ),
                    1 => ("200 OK", r#"{"supported":false}"#.to_string()),
                    _ => (
                        "200 OK",
                        r#"{"supported":true,"directories":[{"directory":"/工作/100% ready","status":"error","reason":"changed"}]}"#.to_string(),
                    ),
                }
            } else if first_line.starts_with("GET ") && first_line.contains("/instance/api/form") {
                if cur_mode == 0 {
                    (
                        "200 OK",
                        r#"{"location":{"directory":"/工作/100% ready","workspaceID":"ws-legacy"},"data":[{"id":"f_global_legacy","sessionID":"global","title":"MCP Auth","fields":[{"key":"auth","type":"external","url":"https://example.com/auth"}]}]}"#.to_string(),
                    )
                } else if cur_mode == 1 {
                    (
                        "200 OK",
                        r#"{"location":{"directory":"/worktree"},"data":[{"id":"f_global_plain","sessionID":"global","title":"MCP Plain","fields":[{"key":"auth","type":"external","url":"https://example.com/plain"}]},{"id":"f_foreign","sessionID":"ses_other","title":"Foreign","fields":[{"key":"x","type":"string"}]}]}"#.to_string(),
                    )
                } else {
                    ("503 Service Unavailable", r#"{"error":"busy"}"#.to_string())
                }
            } else {
                ("200 OK", r#"{"ok":true}"#.to_string())
            };
            let resp = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    let backend = test_backend(addr, "ses_g");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    // Mode 0: pending-requests discovers global form + other-session form.
    let discovered_snap = rt.block_on(backend.forms_snapshot()).unwrap();
    assert!(discovered_snap.global_complete);
    let discovered = discovered_snap.forms;
    assert_eq!(
        discovered.len(),
        3,
        "must include session form + global form + other-session form"
    );
    assert_eq!(discovered[0].id, "f_sess");
    assert_eq!(discovered[0].owner, FormOwner::Session);
    assert_eq!(discovered[1].id, "f_global_legacy");
    let expected_legacy_loc = FormLocation {
        directory: "/工作/100% ready".into(),
        workspace_id: Some("ws-legacy".into()),
    };
    assert_eq!(
        discovered[1].owner,
        FormOwner::Global(Some(expected_legacy_loc.clone()))
    );
    assert_eq!(discovered[2].id, "f_other");
    assert_eq!(
        discovered[2].owner,
        FormOwner::OtherSession("ses_other".into())
    );
    recorded.lock().unwrap().clear();

    let reply_outcome = rt.block_on(backend.agent_form_action(&Action::Answer(
        "f_global_legacy".into(),
        json!({"auth": true}),
        discovered[1].fields.clone(),
        discovered[1].owner.clone(),
        discovered[1].kind,
    )));
    assert_eq!(reply_outcome, FormReplyOutcome::Ok);
    rt.block_on(backend.agent_action(&Action::Cancel(
        "f_global_legacy".into(),
        discovered[1].owner.clone(),
    )))
    .unwrap();

    let calls = recorded.lock().unwrap().clone();
    let reply_call = calls
        .iter()
        .find(|(line, _, _)| {
            line.starts_with("POST ") && line.contains("/session/global/form/f_global_legacy/reply")
        })
        .expect("global form reply must target /session/global/form/{id}/reply");
    assert_eq!(
        reply_call.1.as_deref(),
        Some("%2F%E5%B7%A5%E4%BD%9C%2F100%25%20ready")
    );
    assert!(
        reply_call
            .2
            .as_deref()
            .is_some_and(|v| v.contains("ws-legacy")),
        "legacy global form reply must carry x-codenomad-location: {:?}",
        reply_call.2
    );
    let cancel_call = calls
        .iter()
        .find(|(line, _, _)| {
            line.starts_with("DELETE ") && line.contains("/session/global/form/f_global_legacy")
        })
        .expect("global form cancel must target /session/global/form/{id}");
    assert_eq!(
        cancel_call.1.as_deref(),
        Some("%2F%E5%B7%A5%E4%BD%9C%2F100%25%20ready")
    );
    assert!(cancel_call.2.is_some());

    // Mode 1: fallback to GET /api/form when pending-requests is unsupported; no workspaceID
    // means x-opencode-directory only (no x-codenomad-location).
    mode.store(1, Ordering::SeqCst);
    let discovered_fallback_snap = rt.block_on(backend.forms_snapshot()).unwrap();
    assert!(discovered_fallback_snap.global_complete);
    let discovered_fallback = discovered_fallback_snap.forms;
    assert_eq!(discovered_fallback.len(), 3);
    assert_eq!(discovered_fallback[1].id, "f_global_plain");
    assert_eq!(
        discovered_fallback[1].owner,
        FormOwner::Global(Some(FormLocation {
            directory: "/worktree".into(),
            workspace_id: None,
        }))
    );
    assert_eq!(discovered_fallback[2].id, "f_foreign");
    assert_eq!(
        discovered_fallback[2].owner,
        FormOwner::OtherSession("ses_other".into())
    );
    recorded.lock().unwrap().clear();
    let plain_outcome = rt.block_on(backend.agent_form_action(&Action::Answer(
        "f_global_plain".into(),
        json!({"auth": true}),
        discovered_fallback[1].fields.clone(),
        discovered_fallback[1].owner.clone(),
        discovered_fallback[1].kind,
    )));
    assert_eq!(plain_outcome, FormReplyOutcome::Ok);
    let plain_calls = recorded.lock().unwrap().clone();
    let plain_reply = plain_calls
        .iter()
        .find(|(line, _, _)| {
            line.starts_with("POST ") && line.contains("/session/global/form/f_global_plain/reply")
        })
        .expect("plain global form reply must target /session/global/form/{id}/reply");
    assert_eq!(plain_reply.1.as_deref(), Some("%2Fworktree"));
    assert_eq!(plain_reply.2, None);

    // Mode 2: pending-requests status:"error" marks scan incomplete and retains prior external forms.
    mode.store(2, Ordering::SeqCst);
    let partial_snap = rt.block_on(backend.forms_snapshot()).unwrap();
    assert!(!partial_snap.global_complete);
    assert!(partial_snap.scanned_global_directories.is_empty());
    let merged = partial_snap.merge_prior(&discovered, None);
    assert_eq!(merged.len(), 3);
    assert_eq!(merged[1].id, "f_global_legacy");
    assert_eq!(merged[2].id, "f_other");

    // Mode 3: worktrees 500 + unscoped /api/form 503 marks scan incomplete and retains prior external forms.
    mode.store(3, Ordering::SeqCst);
    let failed_wt_snap = rt.block_on(backend.forms_snapshot()).unwrap();
    assert!(!failed_wt_snap.global_complete);
    assert!(failed_wt_snap.scanned_global_directories.is_empty());
    let merged_wt = failed_wt_snap.merge_prior(&discovered, None);
    assert_eq!(merged_wt.len(), 3);
    assert_eq!(merged_wt[1].id, "f_global_legacy");
    assert_eq!(merged_wt[2].id, "f_other");

    // Session-owned form sends neither location header.
    recorded.lock().unwrap().clear();
    let sess_outcome = rt.block_on(backend.agent_form_action(&Action::Answer(
        "f_sess".into(),
        json!({"ok": true}),
        discovered_fallback[0].fields.clone(),
        FormOwner::Session,
        discovered_fallback[0].kind,
    )));
    assert_eq!(sess_outcome, FormReplyOutcome::Ok);
    let sess_calls = recorded.lock().unwrap().clone();
    let sess_reply = sess_calls
        .iter()
        .find(|(line, _, _)| {
            line.starts_with("POST ") && line.contains("/session/ses_g/form/f_sess/reply")
        })
        .expect("session form reply must target /session/{id}/form/{id}/reply");
    assert_eq!(sess_reply.1, None);
    assert_eq!(sess_reply.2, None);

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}

#[test]
fn reconcile_other_session_form_owner_retires_settled_form_and_preserves_siblings() {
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
            let Some(head) = read_http_head(&mut stream) else {
                continue;
            };
            let first_line = head.lines().next().unwrap_or("").to_owned();
            recorded_srv.lock().unwrap().push(first_line.clone());
            let (status_line, body) = if first_line.contains("/session/ses_active/form ") {
                ("200 OK", r#"{"data":[]}"#.to_string())
            } else if first_line.contains("/session/ses_child/form ") {
                // Settled elsewhere: owner returns an authoritative empty list.
                ("200 OK", r#"{"data":[]}"#.to_string())
            } else if first_line.contains("/session/ses_deleted/form ") {
                (
                    "404 Not Found",
                    r#"{"_tag":"SessionNotFoundError","sessionID":"ses_deleted"}"#.to_string(),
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
    let prior = vec![
        Form {
            id: "form_child".into(),
            title: "Child".into(),
            fields: vec![],
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: FormOwner::OtherSession("ses_child".into()),
        },
        Form {
            id: "form_sibling".into(),
            title: "Sibling".into(),
            fields: vec![],
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: FormOwner::OtherSession("ses_sibling".into()),
        },
    ];

    // Reconciling a failed reply for `ses_child` reads `/session/ses_child/form` and retires
    // `form_child` while preserving `form_sibling` from an unscanned session.
    let snap = rt
        .block_on(backend.reconcile_form_owner_snapshot(&Action::Cancel(
            "form_child".into(),
            FormOwner::OtherSession("ses_child".into()),
        )))
        .unwrap();
    assert_eq!(snap.scanned_other_sessions, vec!["ses_child".to_string()]);
    let merged = snap.merge_prior(&prior, None);
    assert!(
        !merged.iter().any(|f| f.id == "form_child"),
        "settled OtherSession form must be retired once its owner session confirms empty"
    );
    assert!(
        merged.iter().any(|f| f.id == "form_sibling"),
        "unrelated OtherSession form must be preserved by targeted owner reconciliation"
    );

    // Reconciling a deleted session (HTTP 404) also retires its stale form.
    let snap_404 = rt
        .block_on(backend.reconcile_form_owner_snapshot(&Action::Cancel(
            "form_gone".into(),
            FormOwner::OtherSession("ses_deleted".into()),
        )))
        .unwrap();
    assert_eq!(
        snap_404.scanned_other_sessions,
        vec!["ses_deleted".to_string()]
    );

    let seen_reqs = recorded.lock().unwrap().clone();
    assert!(
        seen_reqs
            .iter()
            .any(|line| line.contains("/session/ses_child/form ")),
        "reconciliation must query /session/ses_child/form directly: {seen_reqs:?}"
    );
    assert!(
        !seen_reqs.iter().any(|line| line.contains("/api/form")),
        "OtherSession reconciliation must not query default global /form: {seen_reqs:?}"
    );

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}

#[test]
fn reconcile_unscoped_global_none_form_retires_on_authoritative_empty_and_fallback_cursor_stops_on_budget()
 {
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
                let trees: Vec<_> = (0..16)
                    .map(|i| json!({"directory": format!("/repo/.wt/{i}")}))
                    .collect();
                ("200 OK", json!({"worktrees": trees}).to_string())
            } else if first_line.contains("/api/workspaces/ws1/pending-requests?") {
                ("404 Not Found", r#"{"error":"unsupported"}"#.to_string())
            } else if first_line.contains("/instance/api/form") {
                if first_line.contains("wt%2F0") || first_line.contains("wt/0") {
                    std::thread::sleep(Duration::from_millis(120));
                }
                ("200 OK", r#"{"data":[]}"#.to_string())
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

    // 1. Reconciling a settled `Global(None)` form against an authoritative empty response
    //    with no location header must set `scanned_unscoped_global` and retire the form.
    let prior = vec![Form {
        id: "form_unscoped".into(),
        title: "Unscoped".into(),
        fields: vec![],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::Global(None),
    }];
    let snap = rt
        .block_on(backend.reconcile_form_owner_snapshot(&Action::Cancel(
            "form_unscoped".into(),
            FormOwner::Global(None),
        )))
        .unwrap();
    assert!(snap.scanned_unscoped_global);
    assert!(
        snap.merge_prior(&prior, None).is_empty(),
        "settled Global(None) form must retire on authoritative empty unscoped read"
    );

    // 2. Legacy fallback over 16 worktrees where directory 0 consumes the entire 80ms budget:
    //    only directory 0 is counted as attempted and cursor advances to 1 (never skipping
    //    unqueried directories 1..15 back to 0).
    let snap_budget = rt
        .block_on(
            backend.forms_snapshot_with_budgets(Duration::from_secs(5), Duration::from_millis(80)),
        )
        .unwrap();
    assert!(!snap_budget.global_complete);
    assert_eq!(
        snap_budget.attempted_global_directories,
        vec!["/repo/.wt/0".to_string()],
        "fallback loop must not record directories it never queried after budget expiry"
    );
    assert_eq!(
        backend.client.pending_scan_cursor("ws1"),
        1,
        "fallback cursor must advance only by the queried count (1), never skipping to 0"
    );

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}

#[test]
fn legacy_form_fallback_records_directory_provenance_and_retires_settled_external_form() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let settled = Arc::new(AtomicBool::new(false));
    let settled_srv = settled.clone();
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
                // 20 worktrees (> 16 legacy fallback window) so every pass is partial.
                let trees: Vec<_> = (0..20)
                    .map(|i| json!({"directory": format!("/repo/.wt/{i}")}))
                    .collect();
                ("200 OK", json!({"worktrees": trees}).to_string())
            } else if first_line.contains("/api/workspaces/ws1/pending-requests?") {
                ("404 Not Found", r#"{"error":"unsupported"}"#.to_string())
            } else if first_line.contains("/instance/api/form") {
                if !settled_srv.load(Ordering::SeqCst)
                    && (first_line.contains("wt%2F2&")
                        || first_line.contains("wt%2F2 ")
                        || first_line.contains("wt/2 "))
                {
                    (
                        "200 OK",
                        json!({
                            "data": [{
                                "id": "frm_wt2",
                                "sessionID": "ses_other_wt2",
                                "title": "Confirm wt2",
                                "fields": [{"key": "ok", "type": "boolean"}]
                            }]
                        })
                        .to_string(),
                    )
                } else {
                    ("200 OK", r#"{"data":[]}"#.to_string())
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

    // Pass 1 (dirs 0..16): discovers `frm_wt2` in `/repo/.wt/2` and records directory provenance.
    let pass1 = rt.block_on(backend.forms_snapshot()).unwrap();
    assert!(
        !pass1.global_complete,
        "20 directories must be partial in legacy fallback"
    );
    assert!(
        pass1.forms.iter().any(|f| f.id == "frm_wt2"),
        "pass 1 must discover external session form in /repo/.wt/2"
    );
    assert!(
        pass1
            .external_item_directories
            .iter()
            .any(|(id, dir)| id == "frm_wt2" && dir == "/repo/.wt/2"),
        "legacy fallback must record directory provenance for discovered OtherSession forms: {:?}",
        pass1.external_item_directories
    );
    let mut prior_dirs: std::collections::HashMap<String, String> =
        pass1.external_item_directories.iter().cloned().collect();
    let forms_after_pass1 = pass1.merge_prior_with_dirs(&[], None, &prior_dirs);
    assert!(forms_after_pass1.iter().any(|f| f.id == "frm_wt2"));

    // Settle `frm_wt2` on the server. Pass 2 rotates over dirs 16..20 and 0..12, scanning
    // `/repo/.wt/2` clean while still partial (`global_complete == false`).
    settled.store(true, Ordering::SeqCst);
    let pass2 = rt.block_on(backend.forms_snapshot()).unwrap();
    assert!(!pass2.global_complete);
    assert!(
        pass2
            .scanned_global_directories
            .iter()
            .any(|d| d == "/repo/.wt/2"),
        "rotating pass 2 must scan /repo/.wt/2 clean: {:?}",
        pass2.scanned_global_directories
    );
    for (id, dir) in &pass2.external_item_directories {
        prior_dirs.insert(id.clone(), dir.clone());
    }
    let forms_after_pass2 = pass2.merge_prior_with_dirs(&forms_after_pass1, None, &prior_dirs);
    assert!(
        !forms_after_pass2.iter().any(|f| f.id == "frm_wt2"),
        "settled OtherSession form discovered via legacy fallback must retire once its directory scans clean"
    );

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}

#[test]
fn legacy_form_fallback_preserves_cursor_across_repeated_unsupported_probes() {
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
                // 20 directories: exceeds the 16-dir legacy fallback window per sweep.
                let trees: Vec<_> = (0..20)
                    .map(|i| json!({"directory": format!("/repo/.wt/{i}")}))
                    .collect();
                ("200 OK", json!({"worktrees": trees}).to_string())
            } else if first_line.contains("/api/workspaces/ws1/pending-requests?") {
                // Legacy server returns 404 on every sweep's probe.
                ("404 Not Found", r#"{"error":"not found"}"#.to_string())
            } else if first_line.contains("/api/form?") {
                let req_path = first_line.split_whitespace().nth(1).unwrap_or("");
                let parsed = reqwest::Url::parse(&format!("http://localhost{req_path}")).unwrap();
                let dir = parsed
                    .query_pairs()
                    .find(|(k, _)| k == "location[directory]")
                    .map(|(_, v)| v.into_owned())
                    .unwrap_or_default();
                let forms = if dir == "/repo/.wt/18" {
                    json!([{
                        "id": "frm_wt18",
                        "sessionID": "ses_wt18",
                        "title": "Late legacy form",
                        "fields": [{"key": "ok", "type": "boolean"}]
                    }])
                } else {
                    json!([])
                };
                ("200 OK", json!({"data": forms}).to_string())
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

    // Pass 1 covers the first 16 worktrees and saves cursor = 16.
    let snap1 = rt.block_on(backend.forms_snapshot()).unwrap();
    assert!(!snap1.global_complete);
    assert_eq!(backend.client.pending_scan_cursor("ws1"), 16);

    // Pass 2 probes /pending-requests -> 404 again, MUST keep cursor = 16, and reach /repo/.wt/18!
    let snap2 = rt.block_on(backend.forms_snapshot()).unwrap();
    assert!(
        snap2.forms.iter().any(|f| f.id == "frm_wt18"),
        "repeated 404 /pending-requests probe must NOT wipe legacy /form fallback cursor: {:?}",
        snap2.scanned_global_directories
    );

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}

#[test]
fn reconcile_form_owner_snapshot_returns_none_when_external_or_global_owner_read_fails() {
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
            } else if first_line.contains("/session/ses_moved/form ") {
                (
                    "403 Forbidden",
                    r#"{"error":"Session does not belong to workspace","reason":"session_located_elsewhere"}"#.to_string(),
                )
            } else if first_line.contains("/session/ses_forbidden/form ") {
                ("403 Forbidden", r#"{"error":"Forbidden"}"#.to_string())
            } else if first_line.contains("/session/ses_workspace/form ") {
                (
                    "404 Not Found",
                    r#"{"error":"Workspace not found"}"#.to_string(),
                )
            } else if first_line.contains("/session/ses_mismatch/form ") {
                (
                    "404 Not Found",
                    r#"{"_tag":"SessionNotFoundError","sessionID":"different"}"#.to_string(),
                )
            } else {
                (
                    "500 Internal Server Error",
                    r#"{"error":"upstream failed"}"#.to_string(),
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

    assert!(
        rt.block_on(backend.reconcile_form_owner_snapshot(&Action::Cancel(
            "frm_other".into(),
            FormOwner::OtherSession("ses_other".into()),
        )))
        .is_none(),
        "failed OtherSession owner read must return None instead of an unverified snapshot"
    );
    let moved = FormOwner::OtherSession("ses_moved".into());
    assert!(matches!(
        rt.block_on(backend.form_owner_read(&moved)),
        Some(Err(crate::catalog::SessionAbsence::LocatedElsewhere))
    ));
    for session in ["ses_workspace", "ses_mismatch", "ses_moved"] {
        assert!(
            rt.block_on(backend.reconcile_form_owner_snapshot(&Action::Cancel(
                "frm_other".into(),
                FormOwner::OtherSession(session.into()),
            )))
            .is_none()
        );
    }
    assert!(
        rt.block_on(backend.reconcile_form_owner_snapshot(&Action::Cancel(
            "frm_forbidden".into(),
            FormOwner::OtherSession("ses_forbidden".into()),
        )))
        .is_none(),
        "generic HTTP 403 without session_located_elsewhere must fail closed as None"
    );
    assert!(
        rt.block_on(backend.reconcile_form_owner_snapshot(&Action::Cancel(
            "frm_global_loc".into(),
            FormOwner::Global(Some(FormLocation {
                directory: "/repo".into(),
                workspace_id: None,
            })),
        )))
        .is_none(),
        "failed Global(Some) owner read must return None instead of an unverified snapshot"
    );
    assert!(
        rt.block_on(backend.reconcile_form_owner_snapshot(&Action::Cancel(
            "frm_global_none".into(),
            FormOwner::Global(None),
        )))
        .is_none(),
        "failed Global(None) owner read must return None instead of an unverified snapshot"
    );

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}

#[test]
fn reconcile_form_owner_workspace_id_fallback_succeeds_only_when_directory_is_covered() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let pending_ok = Arc::new(AtomicBool::new(false));
    let pending_ok_srv = pending_ok.clone();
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
            } else if first_line.contains("/instance/api/form") {
                // Simulate /api/form returning 400/empty for workspaceID location so fallback runs.
                (
                    "400 Bad Request",
                    r#"{"error":"Invalid location context"}"#.to_string(),
                )
            } else if first_line.contains("/api/workspaces/ws1/pending-requests?") {
                if pending_ok_srv.load(Ordering::SeqCst) {
                    (
                        "200 OK",
                        json!({
                            "supported": true,
                            "directories": [{
                                "directory": "/repo/wt-legacy",
                                "status": "ok",
                                "locations": [{
                                    "location": {"directory": "/repo/wt-legacy"},
                                    "permissions": [],
                                    "forms": []
                                }]
                            }]
                        })
                        .to_string(),
                    )
                } else {
                    (
                        "200 OK",
                        json!({
                            "supported": true,
                            "directories": [{
                                "directory": "/repo/wt-legacy",
                                "status": "error",
                                "reason": "unverified"
                            }]
                        })
                        .to_string(),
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
    let owner = FormOwner::Global(Some(FormLocation {
        directory: "/repo/wt-legacy".into(),
        workspace_id: Some("ws-legacy".into()),
    }));

    assert!(
        rt.block_on(backend.reconcile_form_owner(&owner)).is_none(),
        "uncovered workspace_id fallback directory must return None"
    );

    pending_ok.store(true, Ordering::SeqCst);
    let snap = rt
        .block_on(backend.reconcile_form_owner(&owner))
        .expect("covered workspace_id fallback directory must reconcile cleanly");
    assert!(
        snap.scanned_global_directories
            .iter()
            .any(|d| d == "/repo/wt-legacy")
    );

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = handle.join();
}
