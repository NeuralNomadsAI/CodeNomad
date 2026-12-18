use super::ready_project_state;
#[cfg(not(target_arch = "wasm32"))]
use super::{click, settle};
#[cfg(not(target_arch = "wasm32"))]
use crate::strings;
use crate::{State, workspace};
#[cfg(not(target_arch = "wasm32"))]
use rune::{Cx, Key, KeyEvent, Mods};
use rune::{Env, Runtime};
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn session_actions_favorite_rename_archive_and_confirmed_delete_work_end_to_end() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
        thread,
        time::{Duration, Instant},
    };

    let s = ready_project_state();
    let project_id = s
        .screen
        .launcher()
        .unwrap()
        .project
        .as_ref()
        .unwrap()
        .id
        .clone();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = format!("http://{}/", listener.local_addr().unwrap());
    let recorded = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let recorded_srv = recorded.clone();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_srv = stop.clone();
    let srv_pid = project_id.clone();

    let worker = thread::spawn(move || {
        let fav_get = format!("GET /api/workspaces/{srv_pid}/session-favorites");
        let fav_put = format!("PUT /api/workspaces/{srv_pid}/session-favorites/");
        let wt_get = format!("GET /api/workspaces/{srv_pid}/worktrees");
        let sess_list = format!("GET /workspaces/{srv_pid}/instance/api/session");
        let sess_patch = format!("PATCH /workspaces/{srv_pid}/instance/api/session/");
        let sess_del = format!("DELETE /workspaces/{srv_pid}/instance/api/session/");
        let mut fav_rev = 1u64;
        let mut favs = std::collections::BTreeSet::<String>::new();
        // Seed "session" as already archived on the server to verify native `time.archived` hydration.
        let mut archived = std::collections::BTreeSet::<String>::from(["session".to_owned()]);
        while !stop_srv.load(std::sync::atomic::Ordering::Relaxed) {
            let mut stream = match listener.accept() {
                Ok((s, _)) => s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(_) => break,
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            loop {
                let n = match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                buf.extend_from_slice(&chunk[..n]);
                if header_end.is_none()
                    && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    for line in String::from_utf8_lossy(&buf[..pos]).lines() {
                        if let Some((k, v)) = line.split_once(':')
                            && k.eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if let Some(end) = header_end
                    && buf.len() >= end + content_len
                {
                    break;
                }
            }
            let end = header_end.unwrap_or(buf.len());
            let head = String::from_utf8_lossy(&buf[..end]).into_owned();
            let req_line = head.lines().next().unwrap_or("").to_owned();
            let body = String::from_utf8_lossy(&buf[end..]).into_owned();
            recorded_srv
                .lock()
                .unwrap()
                .push((req_line.clone(), body.clone()));

            let (status, reason, payload) = if req_line.starts_with(&fav_get) {
                let map: serde_json::Map<String, serde_json::Value> = favs
                    .iter()
                    .map(|id| (id.clone(), serde_json::json!([])))
                    .collect();
                (
                    200,
                    "OK",
                    serde_json::to_vec(&serde_json::json!({
                        "source": "test-srv",
                        "revision": fav_rev,
                        "records": map
                    }))
                    .unwrap(),
                )
            } else if let Some(rest) = req_line.strip_prefix(&fav_put) {
                let sid = rest.split_whitespace().next().unwrap_or("");
                let parsed: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
                if parsed["favorite"].as_bool() == Some(true) {
                    favs.insert(sid.to_owned());
                } else {
                    favs.remove(sid);
                }
                fav_rev += 1;
                let map: serde_json::Map<String, serde_json::Value> = favs
                    .iter()
                    .map(|id| (id.clone(), serde_json::json!([])))
                    .collect();
                (
                    200,
                    "OK",
                    serde_json::to_vec(&serde_json::json!({
                        "source": "test-srv",
                        "revision": fav_rev,
                        "records": map
                    }))
                    .unwrap(),
                )
            } else if req_line.starts_with(&wt_get) {
                (
                    200,
                    "OK",
                    serde_json::to_vec(&serde_json::json!({ "worktrees": [] })).unwrap(),
                )
            } else if req_line.starts_with(&sess_list) {
                let rows: Vec<serde_json::Value> = ["session", "second"]
                    .iter()
                    .map(|id| {
                        let mut time = serde_json::json!({ "created": 1 });
                        if archived.contains(*id) {
                            time["archived"] = serde_json::json!(1700000000);
                        }
                        serde_json::json!({
                            "id": id,
                            "parentID": null,
                            "location": { "directory": "/repo" },
                            "time": time
                        })
                    })
                    .collect();
                (
                    200,
                    "OK",
                    serde_json::to_vec(&serde_json::json!({ "data": rows, "cursor": {} })).unwrap(),
                )
            } else if let Some(rest) = req_line.strip_prefix(&sess_patch) {
                let sid = rest.split_whitespace().next().unwrap_or("");
                let parsed: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
                if let Some(flag) = parsed.get("archived").and_then(|v| v.as_bool()) {
                    if flag {
                        archived.insert(sid.to_owned());
                    } else {
                        archived.remove(sid);
                    }
                }
                (204, "No Content", Vec::new())
            } else if req_line.starts_with(&sess_del) {
                (204, "No Content", Vec::new())
            } else {
                (
                    200,
                    "OK",
                    serde_json::to_vec(&serde_json::json!({ "data": [], "cursor": {} })).unwrap(),
                )
            };
            let resp = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(&payload);
        }
    });

    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend = crate::backend::Backend::unauthenticated(&addr).unwrap();
    // Hydrate native `time.archived` through the ordinary catalog inventory fetch.
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(backend.sessions(&project, None))
        .unwrap();
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend);
    }
    let full_english =
        |s: &State, cx: &mut Cx<State>| strings::with_locale("en", || crate::view(s, cx));
    let mut rt = Runtime::new(s, full_english, (411.0, 914.0), Env::new(true, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    settle(&mut rt);

    let recorded_dbg = recorded.clone();
    let poll_until = |rt: &mut Runtime<State>, step: &str, pred: &dyn Fn(&State) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            rt.update(|s, tx| {
                let _ = crate::shell::session_actions::poll(s, tx);
            });
            settle(rt);
            if pred(&rt.state) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!(
            "timed out waiting for session action condition at step={step}; recorded={:?}",
            recorded_dbg.lock().unwrap()
        );
    };

    let click_and_poll = |rt: &mut Runtime<State>, key: &str| {
        click(rt, key);
        for _ in 0..4 {
            rt.update(|s, tx| {
                let _ = crate::launcher::poll(s, tx);
                let _ = crate::shell::session_actions::poll(s, tx);
                let _ = crate::launcher::poll_session_menu(s, tx);
            });
            rt.frame(1.0 / 60.0);
        }
    };

    // Open phone floating drawer so the sessions sidebar mounts and loads favorites + archived state.
    click_and_poll(&mut rt, "sessions-panel-toggle");
    poll_until(&mut rt, "favorites-and-archived-load", &|s| {
        !crate::shell::session_actions::favorite_disabled(s, "second")
            && crate::shell::session_actions::is_archived(s, "session")
            && !crate::shell::session_actions::is_archived(s, "second")
    });
    click_and_poll(&mut rt, "session-actions-second:trigger");
    for item in [
        "session-actions-second:item:favorite",
        "session-actions-second:item:rename",
        "session-actions-second:item:copy-id",
        "session-actions-second:item:reload",
        "session-actions-second:item:archive",
        "session-actions-second:item:delete",
    ] {
        assert!(
            rt.find(item).is_some(),
            "session overflow menu must expose {item}"
        );
    }

    // 1. Toggle Favorite -> PUT /api/workspaces/project/session-favorites/second
    click_and_poll(&mut rt, "session-actions-second:item:favorite");
    poll_until(&mut rt, "favorite-toggle", &|s| {
        crate::shell::session_actions::is_favorite(s, "second")
    });

    // 2. Rename -> open modal, edit title, submit PATCH { title }
    click_and_poll(&mut rt, "session-actions-second:trigger");
    click_and_poll(&mut rt, "session-actions-second:item:rename");
    assert!(rt.find("session-rename-dialog").is_some());
    let select_all = KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            ctrl: !cfg!(target_os = "macos"),
            cmd: true,
            logo: cfg!(target_os = "macos"),
            shift: false,
            alt: false,
        },
    };
    rt.key(select_all.clone());
    settle(&mut rt);
    rt.key_up(select_all);
    let typed = KeyEvent {
        key: Key::Text("Renamed Second".into()),
        mods: Mods::default(),
    };
    rt.key(typed.clone());
    settle(&mut rt);
    rt.key_up(typed);
    click_and_poll(&mut rt, "session-rename-confirm");
    poll_until(&mut rt, "rename-commit", &|s| {
        !crate::shell::session_actions::is_open(s)
            && s.screen.launcher().is_some_and(|l| {
                l.sessions
                    .iter()
                    .any(|r| r.id == "second" && r.title == "Renamed Second")
            })
    });

    // 3. Delete -> confirm dialog with favorite warning, Cancel aborts, Confirm sends DELETE
    click_and_poll(&mut rt, "session-actions-second:trigger");
    click_and_poll(&mut rt, "session-actions-second:item:delete");
    assert!(rt.find("session-delete-dialog").is_some());
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("This also removes any affected favorites"),
        "deleting a favorited session must display the favorite warning: {tree}"
    );
    click_and_poll(&mut rt, "session-delete-cancel");
    assert!(rt.find("session-delete-dialog").is_none());
    assert!(
        rt.state
            .screen
            .launcher()
            .is_some_and(|l| l.sessions.iter().any(|r| r.id == "second"))
    );

    // 4. Archive -> PATCH { archived: true } hides inactive archived root,
    // while active archived "session" stays visible.
    click_and_poll(&mut rt, "session-actions-second:trigger");
    click_and_poll(&mut rt, "session-actions-second:item:archive");
    poll_until(&mut rt, "archive-toggle", &|s| {
        crate::shell::session_actions::is_archived(s, "second")
    });
    assert!(
        rt.find("session-row-second").is_none(),
        "archiving an inactive root session must hide it from the unarchived sidebar"
    );
    assert!(
        rt.find("session-row-session").is_some(),
        "active archived session must remain visible in the sidebar"
    );

    // Unarchive "second" on the test backend flag so we can exercise Delete Confirm via the menu.
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher()
            && let (Some(b), Some(p)) = (&l.connection, &l.project)
        {
            b.client.set_session_archived_flag(&p.id, "second", false);
        }
    });
    settle(&mut rt);

    click_and_poll(&mut rt, "session-actions-second:trigger");
    click_and_poll(&mut rt, "session-actions-second:item:delete");
    click_and_poll(&mut rt, "session-delete-confirm");
    poll_until(&mut rt, "delete-confirm", &|s| {
        s.screen
            .launcher()
            .is_some_and(|l| l.sessions.iter().all(|r| r.id != "second"))
    });

    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = worker.join();

    let calls = recorded.lock().unwrap();
    let want_fav = format!("PUT /api/workspaces/{project_id}/session-favorites/second");
    let want_patch = format!("PATCH /workspaces/{project_id}/instance/api/session/second");
    let want_del = format!("DELETE /workspaces/{project_id}/instance/api/session/second");
    assert!(
        calls
            .iter()
            .any(|(line, body)| line.starts_with(&want_fav) && body.contains("\"favorite\":true")),
        "expected favorite PUT call, got: {calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|(line, body)| line.starts_with(&want_patch)
                && body.contains("\"title\":\"Renamed Second\"")),
        "expected rename PATCH call, got: {calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|(line, body)| line.starts_with(&want_patch)
                && body.contains("\"archived\":true")),
        "expected archive PATCH call, got: {calls:?}"
    );
    assert!(
        calls.iter().any(|(line, _)| line.starts_with(&want_del)),
        "expected delete DELETE call, got: {calls:?}"
    );
}

#[test]
fn streaming_session_keeps_sidebar_switchable_recovers_from_502_and_blocks_active_delete() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use std::thread;
    use std::time::{Duration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    let m12_hits = Arc::new(AtomicUsize::new(0));
    let m12_hits_srv = Arc::clone(&m12_hits);
    let worker = thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            let Ok((mut stream, _)) = listener.accept() else {
                thread::sleep(Duration::from_millis(2));
                continue;
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let req_line = req.lines().next().unwrap_or("");
            let (status, payload) = if req_line.contains("/instance/api/session/m12") {
                let hit = m12_hits_srv.fetch_add(1, Ordering::SeqCst);
                if hit == 0 {
                    ("502 Bad Gateway", br#"{"error":"Bad Gateway"}"#.to_vec())
                } else {
                    (
                        "200 OK",
                        br#"{"data":{"id":"m12","title":"M#12","location":{"directory":"/repo"},"listWorktreeSlug":"root"}}"#.to_vec(),
                    )
                }
            } else {
                ("200 OK", br#"{"data":[]}"#.to_vec())
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(&payload);
        }
    });

    let mut state = ready_project_state();
    let pid = state
        .screen
        .launcher()
        .unwrap()
        .project
        .as_ref()
        .unwrap()
        .id
        .clone();
    let base_backend = crate::backend::Backend::unauthenticated(&addr).unwrap();
    let streaming_backend = crate::backend::Backend {
        workspace: pid.clone(),
        session: "rune-android".into(),
        ..base_backend.clone()
    };
    {
        let l = state.screen.launcher_mut().unwrap();
        l.connection = Some(base_backend);
        l.sessions = vec![
            crate::catalog::Session {
                id: "m12".into(),
                title: "M#12".into(),
            },
            crate::catalog::Session {
                id: "rune-android".into(),
                title: "Rune android".into(),
            },
            crate::catalog::Session {
                id: "other".into(),
                title: "Other session".into(),
            },
        ];
    }
    let _ = workspace::bound(&mut state, &streaming_backend);
    state.phase = crate::Phase::Streaming;

    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("fr", || crate::view(s, cx)),
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    let settle = |rt: &mut Runtime<State>| {
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
    };
    settle(&mut rt);

    fn find_a11y<'a>(
        tree: &'a rune::rune_json::Value,
        key: &str,
    ) -> Option<&'a rune::rune_json::Value> {
        if tree["key"] == key {
            return Some(tree);
        }
        tree["children"]
            .as_array()?
            .iter()
            .find_map(|child| find_a11y(child, key))
    }
    let is_disabled = |rt: &Runtime<State>, key: &str| {
        let tree = rt.accessibility_json();
        let node = find_a11y(&tree, key).unwrap_or_else(|| panic!("missing a11y node {key}"));
        node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "disabled"))
    };

    // Active streaming session (empty draft): sidebar session rows stay enabled,
    // while deleting the active streaming session remains disabled.
    assert!(
        !is_disabled(&rt, "session-m12"),
        "sidebar session rows must NOT be disabled while active session is streaming"
    );
    assert!(
        !is_disabled(&rt, "session-other"),
        "other sidebar session rows must NOT be disabled while active session is streaming"
    );
    assert!(
        crate::shell::session_actions::delete_disabled(&rt.state, "rune-android"),
        "deleting the active streaming session must stay disabled"
    );
    assert!(
        !crate::shell::session_actions::delete_disabled(&rt.state, "m12"),
        "deleting a non-active session remains enabled while another session streams"
    );

    // 1. Click on `m12` hits HTTP 502: `l.pending` resets to false and rows remain clickable.
    let click_m12 = |rt: &mut Runtime<State>| {
        let (x, y) = rt.find("session-m12").expect("session-m12");
        rt.pointer_move(x, y);
        settle(rt);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    };
    click_m12(&mut rt);
    let deadline_502 = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline_502 {
        rt.update(|s, tx| {
            let _ = crate::launcher::poll(s, tx);
        });
        settle(&mut rt);
        if m12_hits.load(Ordering::SeqCst) >= 1 && !rt.state.screen.launcher().unwrap().pending {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        m12_hits.load(Ordering::SeqCst) >= 1,
        "clicking session row while streaming must issue choose request"
    );
    assert!(
        !rt.state.screen.launcher().unwrap().pending,
        "HTTP 502 during choose must clear launcher.pending"
    );
    assert_eq!(
        workspace::active_session(&rt.state),
        Some("rune-android"),
        "HTTP 502 must leave the current session active"
    );
    assert!(
        !is_disabled(&rt, "session-m12"),
        "sidebar session rows must remain clickable after HTTP 502 recovery"
    );

    // 2. With an unsent draft in the streaming session's composer, clicking `m12` succeeds
    //    (HTTP 200), switches active session, resets phase cleanly, and preserves the draft.
    rt.state.draft = rune::edit::TextEdit::new("draft on streaming session");
    settle(&mut rt);
    assert!(
        !is_disabled(&rt, "session-m12"),
        "sidebar session rows must stay enabled while streaming even with an unsent draft"
    );
    click_m12(&mut rt);
    let deadline_200 = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline_200 {
        rt.update(|s, tx| {
            let _ = crate::launcher::poll(s, tx);
        });
        settle(&mut rt);
        if workspace::active_session(&rt.state) == Some("m12") {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        workspace::active_session(&rt.state),
        Some("m12"),
        "clicking another session while streaming must switch active session"
    );
    assert!(
        rt.state.phase == crate::Phase::Loading,
        "switching away from a streaming session must reset phase cleanly without leaking Streaming"
    );
    let restored = workspace::bound(&mut rt.state, &streaming_backend);
    assert_eq!(
        restored, "draft on streaming session",
        "leaving a streaming session must preserve its unsent composer draft"
    );

    stop.store(true, Ordering::Relaxed);
    let _ = worker.join();
}
