use super::{click, english, ready_project_state, settle};
use crate::{Phase, State, backend::Backend, catalog::Session, workspace};
use rune::{Env, Runtime};

#[test]
fn clicking_center_and_title_of_badged_rows_opens_session_and_never_focuses_favorite() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use std::thread;
    use std::time::{Duration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let opened_requests = Arc::new(Mutex::new(Vec::<String>::new()));
    let opened_srv = opened_requests.clone();

    let worker = thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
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
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]);
            let req_line = head.lines().next().unwrap_or("").to_owned();
            if req_line.contains("/instance/api/session/") && req_line.starts_with("GET ") {
                opened_srv.lock().unwrap().push(req_line.clone());
            }
            let payload = if req_line.contains("/session-favorites") {
                serde_json::to_vec(&serde_json::json!({
                    "source": "srv",
                    "revision": 1,
                    "records": {
                        "m12": true,
                        "rune-android": true
                    }
                }))
                .unwrap()
            } else if req_line.contains("/worktrees") {
                serde_json::to_vec(&serde_json::json!({ "worktrees": [] })).unwrap()
            } else if req_line.contains("/instance/api/session/rune-android") {
                serde_json::to_vec(&serde_json::json!({
                    "data": {
                        "id": "rune-android",
                        "title": "Rune android",
                        "parentID": null,
                        "location": { "directory": "/repo" },
                        "time": { "created": 100, "updated": 200 }
                    }
                }))
                .unwrap()
            } else if req_line.contains("/instance/api/session/m12") {
                serde_json::to_vec(&serde_json::json!({
                    "data": {
                        "id": "m12",
                        "title": "M#12 · portage vers Rune",
                        "parentID": null,
                        "location": { "directory": "/repo" },
                        "time": { "created": 100, "updated": 180 }
                    }
                }))
                .unwrap()
            } else {
                serde_json::to_vec(&serde_json::json!({ "data": [] })).unwrap()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(&payload);
        }
    });

    let mut state = ready_project_state();
    crate::settings::fixture_config(&mut state, &addr, serde_json::json!({}));
    crate::settings::fixture_state(&mut state, serde_json::json!({}));
    let backend = crate::backend::Backend::unauthenticated(&addr).unwrap();
    {
        let l = state.screen.launcher_mut().unwrap();
        l.connection = Some(backend);
        let mut rows = vec![
            crate::catalog::Session {
                id: "m12".into(),
                title: "M#12 · portage vers Rune".into(),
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
        for idx in 0..30 {
            rows.push(crate::catalog::Session {
                id: format!("extra-{idx}"),
                title: format!("Extra session {idx}"),
            });
        }
        l.sessions = rows;
    }
    crate::shell::session_actions::seed_favorites_for_test(&mut state, &["m12", "rune-android"]);
    workspace::fixture_session_marker(&mut state, "m12", None, workspace::SessionRowStatus::Idle);
    workspace::fixture_session_marker(
        &mut state,
        "rune-android",
        None,
        workspace::SessionRowStatus::Working,
    );
    // Non-favorite badged row must ALSO stay single-line with zero horizontal shift on hover.
    workspace::fixture_session_marker(
        &mut state,
        "other",
        None,
        workspace::SessionRowStatus::Working,
    );

    let mut rt = Runtime::new(state, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    let rect_of = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing element {key}"))
            .rect
    };
    let click_point = |rt: &mut Runtime<State>, x: f32, y: f32| {
        rt.pointer_move(x, y);
        settle(rt);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    };
    let wait_for_choose = |rt: &mut Runtime<State>, target: &str| {
        let needle = format!("/instance/api/session/{target}");
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if opened_requests
                .lock()
                .unwrap()
                .iter()
                .any(|r| r.contains(&needle))
            {
                return true;
            }
            rt.update(|s, tx| {
                let _ = crate::launcher::poll(s, tx);
            });
            settle(rt);
            thread::sleep(Duration::from_millis(5));
        }
        false
    };

    // 4. Verify single-line desktop geometry (36px min-height) and zero horizontal shift on hover
    //    for BOTH favorite badged rows (`rune-android`, `m12`) and non-favorite badged rows (`other`).
    for (id, is_favorite) in [("rune-android", true), ("m12", true), ("other", false)] {
        let row_before = rect_of(&rt, &format!("session-row-{id}"));
        let title_before = rect_of(&rt, &format!("session-{id}"));
        let badge_before = rect_of(&rt, &format!("session-status-{id}"));
        assert!(
            (36.0..=40.0).contains(&row_before[3]),
            "single-line desktop height for {id} must match Solid 36px min-height, got {}",
            row_before[3]
        );
        if is_favorite {
            let star_before = rect_of(&rt, &format!("session-favorite-pin-{id}"));
            assert!(
                title_before[0] + title_before[2] <= badge_before[0] + 1.0
                    && badge_before[0] + badge_before[2] <= star_before[0] + 1.0,
                "order must be title -> badge -> star: title={title_before:?} badge={badge_before:?} star={star_before:?}"
            );
        } else {
            assert!(
                title_before[0] + title_before[2] <= badge_before[0] + 1.0,
                "order must be title -> badge: title={title_before:?} badge={badge_before:?}"
            );
        }
        // Hovering the center of the row must NOT shift title or badge horizontally or mount inline favorite button over center.
        let cx = row_before[0] + row_before[2] * 0.5;
        let cy = row_before[1] + row_before[3] * 0.5;
        rt.pointer_move(cx, cy);
        settle(&mut rt);
        let title_hovered = rect_of(&rt, &format!("session-{id}"));
        let badge_hovered = rect_of(&rt, &format!("session-status-{id}"));
        assert!(
            (title_hovered[2] - title_before[2]).abs() <= 1.0
                && (badge_hovered[0] - badge_before[0]).abs() <= 1.0,
            "hovering badged row {id} must not crush title or shift badge: before=({title_before:?},{badge_before:?}) hovered=({title_hovered:?},{badge_hovered:?})"
        );
        assert!(
            rt.find(&format!("session-favorite-{id}")).is_none(),
            "hovering badged row {id} must use far-right compact overflow trigger instead of crushing inline favorite button into the row center"
        );
    }

    // 1. Real click at exact center of `Working` ("EN COURS") row opens the session and does NOT focus favorite.
    let working_row = rect_of(&rt, "session-row-rune-android");
    opened_requests.lock().unwrap().clear();
    click_point(
        &mut rt,
        working_row[0] + working_row[2] * 0.5,
        working_row[1] + working_row[3] * 0.5,
    );
    assert!(
        wait_for_choose(&mut rt, "rune-android"),
        "clicking center of Working (EN COURS) session row must open the session, requests={:?}",
        opened_requests.lock().unwrap()
    );
    assert!(
        !rt.elements().iter().any(|el| el.focused
            && el
                .key
                .as_deref()
                .is_some_and(|k| k.starts_with("session-favorite-"))),
        "clicking Working session row must NEVER move focus to Remove from favorites"
    );
    assert!(
        !rt.elements().iter().any(|el| el.focused
            && el
                .key
                .as_deref()
                .is_some_and(|k| k.starts_with("session-actions-"))),
        "clicking Working session row must NEVER bounce focus onto More actions trigger"
    );
    let focused_keys: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|el| el.focused)
        .map(|el| (el.key, el.role, el.path))
        .collect();
    assert!(
        focused_keys
            .iter()
            .any(|(key, _, _)| key.as_deref() == Some("session-rune-android")),
        "clicking Working session row must keep focus on the clicked session row while switching, got focused={focused_keys:?}"
    );
    // Clicking the non-clearable Working status badge itself also selects the session (matching Solid).
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.clear_pending_for_test();
        }
    });
    settle(&mut rt);
    let working_badge = rect_of(&rt, "session-status-rune-android");
    opened_requests.lock().unwrap().clear();
    click_point(
        &mut rt,
        working_badge[0] + working_badge[2] * 0.5,
        working_badge[1] + working_badge[3] * 0.5,
    );
    assert!(
        wait_for_choose(&mut rt, "rune-android"),
        "clicking non-clearable Working status badge must also open the session"
    );

    // 2. Real click directly on the `INACTIF` badge clears the badge WITHOUT opening the session.
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.clear_pending_for_test();
        }
    });
    settle(&mut rt);
    let idle_row = rect_of(&rt, "session-row-m12");
    let idle_badge = rect_of(&rt, "session-status-m12");
    assert!(
        idle_badge[0] > idle_row[0] + idle_row[2] * 0.5,
        "INACTIF badge must sit to the right of row center so row-center clicks hit the title: row={idle_row:?} badge={idle_badge:?}"
    );
    opened_requests.lock().unwrap().clear();
    click_point(
        &mut rt,
        idle_badge[0] + idle_badge[2] * 0.5,
        idle_badge[1] + idle_badge[3] * 0.5,
    );
    assert!(
        rt.find("session-status-m12").is_none(),
        "clicking directly on Clear Idle badge must clear the INACTIF badge"
    );
    assert!(
        opened_requests.lock().unwrap().is_empty(),
        "clicking directly on Clear Idle badge must clear the badge without opening the session"
    );

    // 3. Re-seed Idle on `m12` and verify real click at exact center of the `INACTIF` row opens
    //    the session (without moving focus to Remove from favorites), and title click works after clearing too.
    rt.update(|s, _| {
        workspace::fixture_session_marker(s, "m12", None, workspace::SessionRowStatus::Idle);
        if let Some(l) = s.screen.launcher_mut() {
            l.clear_pending_for_test();
        }
    });
    settle(&mut rt);
    let idle_row = rect_of(&rt, "session-row-m12");
    opened_requests.lock().unwrap().clear();
    click_point(
        &mut rt,
        idle_row[0] + idle_row[2] * 0.5,
        idle_row[1] + idle_row[3] * 0.5,
    );
    assert!(
        wait_for_choose(&mut rt, "m12"),
        "clicking center of Idle (INACTIF) session row must open the session, requests={:?}",
        opened_requests.lock().unwrap()
    );
    assert!(
        !rt.elements().iter().any(|el| el.focused
            && el
                .key
                .as_deref()
                .is_some_and(|k| k.starts_with("session-favorite-"))),
        "clicking center of Idle favorite row must never move focus to Remove from favorites"
    );

    // Clicking title after badge is cleared still opens the session cleanly.
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.clear_pending_for_test();
        }
    });
    settle(&mut rt);
    let idle_title = rect_of(&rt, "session-m12");
    opened_requests.lock().unwrap().clear();
    click_point(
        &mut rt,
        idle_title[0] + idle_title[2] * 0.5,
        idle_title[1] + idle_title[3] * 0.5,
    );
    assert!(
        wait_for_choose(&mut rt, "m12"),
        "clicking title after clearing badge must still open the session"
    );
    // even on an unbadged favorite row (`m12` after clearing Idle), clicking the center
    // of the row opens the session and MUST NOT move keyboard focus to Remove from favorites.
    assert!(
        !rt.elements().iter().any(|el| el.focused
            && el
                .key
                .as_deref()
                .is_some_and(|k| k.starts_with("session-favorite-"))),
        "clicking an unbadged favorite row must never move focus to Remove from favorites"
    );

    // selecting the 2nd visible row (`rune-android`) or promoting `m12` above it must
    // NEVER scroll `session-list` down to push `m12` above the top of the viewport.
    let list_rect = rect_of(&rt, "session-list");
    let m12_rect = rect_of(&rt, "session-row-m12");
    let (scroll_y, max_scroll) = rt.state.tool_diff_preferences.session_list_scroll.get();
    assert!(
        max_scroll > 0.0,
        "test requires a scrollable session-list (max_scroll={max_scroll})"
    );
    assert!(
        scroll_y <= 1.0 && m12_rect[1] >= list_rect[1] - 1.0,
        "session-list must stay at top without hiding M#12 above viewport: scroll_y={scroll_y} m12={m12_rect:?} list={list_rect:?}"
    );

    stop.store(true, Ordering::Relaxed);
    let _ = worker.join();
}

#[test]
fn hovering_subsession_keeps_inline_actions_across_launcher_poll() {
    let mut state = ready_project_state();
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let project = state.screen.launcher().unwrap().project.clone().unwrap();
    backend.replace_session_children(
        &project,
        vec![codenomad_client::http::ChildSession {
            id: "child-sub".into(),
            title: "Subagent worker".into(),
            parent_id: "parent-root".into(),
            updated: 200,
        }],
    );
    {
        let l = state.screen.launcher_mut().unwrap();
        l.connection = Some(backend);
        l.sessions = vec![Session {
            id: "parent-root".into(),
            title: "Parent session".into(),
        }];
    }
    let mut rt = Runtime::new(state, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Expand parent-root to reveal child-sub.
    click(&mut rt, "session-expand-parent-root");
    settle(&mut rt);
    let child_row = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("session-row-child-sub"))
        .expect("expanded subsession row")
        .rect;

    // Hover child-sub and pump launcher::poll across frames; hover must NOT be cleared.
    rt.pointer_move(
        child_row[0] + child_row[2] * 0.5,
        child_row[1] + child_row[3] * 0.5,
    );
    settle(&mut rt);
    for _ in 0..4 {
        rt.update(|s, tx| {
            let _ = crate::launcher::poll(s, tx);
            let _ = crate::launcher::poll_session_menu(s, tx);
        });
        settle(&mut rt);
    }
    assert_eq!(
        rt.state
            .screen
            .launcher()
            .and_then(|l| l.hovered_session_row.as_deref()),
        Some("child-sub"),
        "launcher::poll must preserve hovered_session_row for known subsessions"
    );
    let (copy_x, copy_y) = rt
        .find("session-copy-child-sub")
        .expect("hovering a subsession must keep inline Copy ID action mounted");
    rt.pointer_down(copy_x, copy_y);
    rt.pointer_up(copy_x, copy_y);
    settle(&mut rt);
}

#[test]
fn first_click_on_right_half_of_unhovered_row_switches_session_during_redraw() {
    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = project.id.clone();
    backend.session = "ses_m12".into();
    workspace::bound(&mut s, &backend);
    s.phase = Phase::Streaming;
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend);
        l.sessions = vec![
            Session {
                id: "ses_m12".into(),
                title: "M#12 · portage vers Rune".into(),
            },
            Session {
                id: "ses_yolo".into(),
                title: "YOLO evolution".into(),
            },
        ];
    }

    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    let yolo_rect_before = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("session-ses_yolo"))
        .expect("YOLO evolution select button")
        .rect;

    // 1. Real pointer hover over the title area reveals inline actions without shrinking select_btn.
    let title_x = yolo_rect_before[0] + 60.0;
    let click_y = yolo_rect_before[1] + yolo_rect_before[3] * 0.5;
    rt.pointer_move(title_x, click_y);
    rt.frame(0.016);
    let yolo_rect_hovered = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("session-ses_yolo"))
        .expect("YOLO evolution select button while hovered")
        .rect;
    assert!(
        (yolo_rect_hovered[2] - yolo_rect_before[2]).abs() <= 1.0,
        "hovering a row must not shrink select button: before={yolo_rect_before:?} hovered={yolo_rect_hovered:?}"
    );

    // Move pointer off the row so inline actions hide again, then click the right half of the
    // unhovered row while hover + active-session redraw arrive between PointerDown and PointerUp:
    // select_btn must NOT shrink out from under the pointer, so the VERY FIRST click switches session!
    rt.pointer_move(10.0, 10.0);
    rt.frame(0.016);
    let click_x = yolo_rect_before[0] + yolo_rect_before[2] - 24.0;
    rt.pointer_down(click_x, click_y);
    rt.pointer_move(click_x, click_y);
    rt.update(|s, tx| {
        let _ = crate::launcher::poll(s, tx);
        if let Some(l) = s.screen.launcher_mut() {
            l.focused_session_row = Some("ses_yolo".into());
        }
    });
    rt.frame(0.016);
    let yolo_rect_during = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("session-ses_yolo"))
        .expect("YOLO evolution select button while actions revealed")
        .rect;
    assert!(
        (yolo_rect_during[2] - yolo_rect_before[2]).abs() <= 1.0,
        "revealing inline actions must not shrink select button under pointer: before={yolo_rect_before:?} during={yolo_rect_during:?}"
    );
    rt.pointer_up(click_x, click_y);
    settle(&mut rt);

    let switched = rt.state.screen.launcher().is_some_and(|l| l.pending)
        || workspace::active_session(&rt.state) == Some("ses_yolo");
    assert!(
        switched,
        "first click on right half of unhovered row must immediately trigger session switch"
    );
}

#[test]
fn long_title_desktop_row_folds_actions_into_overflow_menu_instead_of_overlapping_text() {
    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = project.id.clone();
    backend.session = "ses_short".into();
    workspace::bound(&mut s, &backend);
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend);
        l.sessions = vec![
            Session {
                id: "ses_short".into(),
                title: "Short".into(),
            },
            Session {
                id: "ses_long".into(),
                title: "Assemblage Missions · Fin du travail pendant la confirmation".into(),
            },
        ];
    }

    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    // 1. Short title fits inline actions on hover.
    let short_row = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("session-row-ses_short"))
        .expect("short row")
        .rect;
    rt.pointer_move(
        short_row[0] + short_row[2] * 0.5,
        short_row[1] + short_row[3] * 0.5,
    );
    settle(&mut rt);
    assert!(
        rt.find("session-rename-ses_short").is_some(),
        "short title row must show inline actions on hover"
    );
    assert!(
        rt.find("session-actions-ses_short:trigger").is_none(),
        "short title row must not collapse to overflow menu when inline actions fit"
    );

    // 2. Long title does not fit inline actions beside the title -> folds into `…` menu trigger.
    let long_row = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("session-row-ses_long"))
        .expect("long row")
        .rect;
    rt.pointer_move(
        long_row[0] + long_row[2] * 0.5,
        long_row[1] + long_row[3] * 0.5,
    );
    settle(&mut rt);
    assert!(
        rt.find("session-rename-ses_long").is_none(),
        "long title row must not paint inline actions over the title text"
    );
    let (tx, ty) = rt
        .find("session-actions-ses_long:trigger")
        .expect("long title row must expose compact overflow trigger on hover");

    // 3. Clicking `…` opens the action menu and poll_session_menu keeps it open.
    rt.pointer_move(tx, ty);
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    settle(&mut rt);
    rt.update(|s, tx| {
        let _ = crate::launcher::poll_session_menu(s, tx);
    });
    settle(&mut rt);
    assert!(
        rt.find("session-actions-ses_long:menu").is_some(),
        "compact overflow menu must stay open across poll_session_menu for long-title rows"
    );

    // 4. Dismiss the open modal menu, then verify Right arrow from the long row focuses `…`.
    let escape = rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    };
    rt.key(escape.clone());
    settle(&mut rt);
    rt.key_up(escape);
    assert!(
        rt.find("session-actions-ses_long:menu").is_none(),
        "Escape must close the open compact overflow menu before row keyboard navigation"
    );
    rt.update(|_, tx| tx.focus("session-ses_long", true));
    settle(&mut rt);
    let right = rune::KeyEvent {
        key: rune::Key::Right,
        mods: rune::Mods::default(),
    };
    rt.key(right.clone());
    settle(&mut rt);
    rt.key_up(right);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.focused && el.key.as_deref() == Some("session-actions-ses_long:trigger")),
        "Right arrow on a long-title row must focus the compact overflow trigger"
    );
}

#[test]
fn session_tree_exposes_aria_hierarchy_and_supports_home_end_navigation() {
    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.client.record_session_children(
        &project.id,
        vec![
            codenomad_client::http::ChildSession {
                id: "sub_a".into(),
                title: "Sub A".into(),
                parent_id: "ses_1".into(),
                updated: 200,
            },
            codenomad_client::http::ChildSession {
                id: "sub_b".into(),
                title: "Sub B".into(),
                parent_id: "ses_1".into(),
                updated: 150,
            },
        ],
    );
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend);
        l.sessions = vec![
            Session {
                id: "ses_1".into(),
                title: "First".into(),
            },
            Session {
                id: "ses_2".into(),
                title: "Second".into(),
            },
            Session {
                id: "ses_3".into(),
                title: "Third".into(),
            },
        ];
    }

    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    click(&mut rt, "session-expand-ses_1");
    settle(&mut rt);

    let a11y = rt.accessibility_json();
    let root_1 = super::find_node(&a11y, "session-ses_1").expect("ses_1 treeitem");
    assert_eq!(root_1["role"], "tree-item");
    assert_eq!(root_1["level"], 1);
    assert_eq!(root_1["position"], 1);
    assert_eq!(root_1["setSize"], 3);
    assert!(
        root_1["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "expanded"))
    );

    let child_a = super::find_node(&a11y, "session-sub_a").expect("sub_a treeitem");
    assert_eq!(child_a["level"], 2);
    assert_eq!(child_a["position"], 1);
    assert_eq!(child_a["setSize"], 2);

    let child_b = super::find_node(&a11y, "session-sub_b").expect("sub_b treeitem");
    assert_eq!(child_b["level"], 2);
    assert_eq!(child_b["position"], 2);
    assert_eq!(child_b["setSize"], 2);

    let root_3 = super::find_node(&a11y, "session-ses_3").expect("ses_3 treeitem");
    assert_eq!(root_3["level"], 1);
    assert_eq!(root_3["position"], 3);
    assert_eq!(root_3["setSize"], 3);

    rt.update(|_, tx| tx.focus("session-ses_1", true));
    settle(&mut rt);
    rt.key(rune::KeyEvent {
        key: rune::Key::End,
        mods: rune::Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.focused && el.key.as_deref() == Some("session-ses_3")),
        "End must focus the last visible session row"
    );

    rt.key(rune::KeyEvent {
        key: rune::Key::Home,
        mods: rune::Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.focused && el.key.as_deref() == Some("session-ses_1")),
        "Home must focus the first visible session row"
    );
}
