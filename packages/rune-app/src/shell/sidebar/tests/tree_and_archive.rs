use super::{click, english, find_node, ready_project_state, settle, test_backend};
use crate::{State, backend::Backend, catalog::Session, strings, workspace};
use rune::{Cx, El, Env, Runtime};

fn deep_branch(status: workspace::SessionRowStatus) -> State {
    let mut s = ready_project_state();
    let l = s.screen.launcher_mut().unwrap();
    let project = l.project.as_ref().unwrap();
    let backend = test_backend(&project.id, "session");
    backend.replace_session_children(
        project,
        (1..=9).map(|depth| codenomad_client::http::ChildSession {
            id: format!("deep-{depth}"),
            title: format!("Level {depth}"),
            parent_id: if depth == 1 {
                "second".into()
            } else {
                format!("deep-{}", depth - 1)
            },
            updated: 1,
        }),
    );
    l.connection = Some(backend);
    workspace::fixture_session_marker(&mut s, "deep-9", Some("deep-8"), status);
    s
}

#[test]
fn nav_deep_pending_descendant_keeps_archived_branch_reachable() {
    let s = deep_branch(workspace::SessionRowStatus::NeedsInput);
    let l = s.screen.launcher().unwrap();
    l.connection
        .as_ref()
        .unwrap()
        .client
        .set_session_archived_flag(&l.project.as_ref().unwrap().id, "second", true);
    assert_eq!(
        crate::shell::sidebar::visible_session_ids(&s),
        ["second", "session"]
    );
}

#[test]
fn nav_mark_read_reaches_the_only_unread_deep_descendant() {
    let s = deep_branch(workspace::SessionRowStatus::Idle);
    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);
    assert_eq!(
        workspace::session_badge_state(&rt.state, "deep-9"),
        Some(workspace::SessionRowStatus::Idle)
    );
    let (x, y) = rt.find("session-expand-second").unwrap();
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(&mut rt);
    rt.resolve_popup(Some("mark-read")).unwrap();
    settle(&mut rt);
    assert_eq!(workspace::session_badge_state(&rt.state, "deep-9"), None);
}

mod expansion {
    use super::*;
    use crate::{shell::session_actions, workspace::SessionRowStatus::*};
    use rune::Tx;
    use serde_json::json;

    fn tree(enabled: Option<bool>, saved: Option<workspace::Snapshot>) -> State {
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let l = s.screen.launcher_mut().unwrap();
        let project = l.project.clone().unwrap();
        let backend = test_backend(&project.id, "session");
        let child = |id: &str, parent: &str| codenomad_client::http::ChildSession {
            id: id.into(),
            parent_id: parent.into(),
            title: id.into(),
            updated: 1,
        };
        backend.replace_session_children(
            &project,
            [child("worker", "session"), child("other", "second")],
        );
        l.sessions.push(Session {
            id: "second".into(),
            title: "Second".into(),
        });
        l.connection = Some(backend.clone());
        l.server_id = Some("fixture".into());
        crate::settings::fixture_backend(&mut s, backend.clone());
        crate::settings::fixture_settings(
            &s,
            enabled.map_or_else(|| json!({}), |v| json!({"autoExpandActiveSubsessions":v})),
        );
        let mut ui = workspace::Ui::new();
        if let Some(snapshot) = saved {
            ui.fixture_hydrate(snapshot);
        }
        ui.mark_ready();
        s.workspace = Some(ui);
        workspace::opened(&mut s, &project);
        workspace::bound(&mut s, &backend);
        let mut tx = Tx::default();
        session_actions::poll(&mut s, &mut tx);
        session_actions::fixture_favorites(&mut s, &[]);
        s.shell.measure(1400.0, 880.0, false, false, &mut tx);
        session_actions::poll(&mut s, &mut tx);
        assert!(s.shell.visible(0));
        assert_eq!(workspace::active_session(&s), Some("session"));
        assert!(crate::shell::sidebar_row_visible(&s, "session"));
        s
    }

    fn activity(enabled: Option<bool>, status: workspace::SessionRowStatus) -> State {
        let mut s = tree(enabled, None);
        assert!(!crate::shell::sidebar_row_visible(&s, "worker"));
        workspace::fixture_session_marker(&mut s, "worker", Some("session"), status.clone());
        assert_eq!(workspace::session_badge_state(&s, "worker"), Some(status));
        session_actions::poll(&mut s, &mut Tx::default());
        assert_eq!(
            crate::shell::sidebar_row_visible(&s, "worker"),
            enabled.unwrap_or(true)
        );
        s
    }

    #[test]
    fn expansion_working_child_opens_by_default_and_respects_manual_collapse() {
        let mut s = activity(None, Working);
        session_actions::toggle_expanded(&mut s, "session".into());
        session_actions::poll(&mut s, &mut Tx::default());
        assert!(!crate::shell::sidebar_row_visible(&s, "worker"));
    }

    #[test]
    fn expansion_enabled_working_child_opens_only_the_selected_branch() {
        let mut s = activity(Some(true), Working);
        workspace::fixture_session_marker(&mut s, "other", Some("second"), Working);
        session_actions::poll(&mut s, &mut Tx::default());
        assert!(!crate::shell::sidebar_row_visible(&s, "other"));
    }

    #[test]
    fn expansion_compacting_child_opens_parent() {
        activity(None, Compacting);
    }

    #[test]
    fn expansion_child_question_opens_parent() {
        activity(None, NeedsInput);
    }

    #[test]
    fn expansion_child_permission_opens_parent() {
        activity(None, NeedsPermission);
    }

    #[test]
    fn expansion_disabled_keeps_manual_and_explicit_navigation() {
        for status in [Working, Compacting, NeedsInput, NeedsPermission] {
            let mut s = activity(Some(false), status);
            session_actions::toggle_expanded(&mut s, "session".into());
            assert!(crate::shell::sidebar_row_visible(&s, "worker"));
            session_actions::toggle_expanded(&mut s, "session".into());
            let mut backend = s.screen.launcher().unwrap().connection.clone().unwrap();
            backend.session = "worker".into();
            workspace::bound(&mut s, &backend);
            session_actions::poll(&mut s, &mut Tx::default());
            assert!(crate::shell::sidebar_row_visible(&s, "worker"));
        }
    }

    fn restore(mut s: State) {
        workspace::capture(&mut s);
        let bytes = workspace::encode(&s.workspace.as_ref().unwrap().snapshot()).unwrap();
        let restored = tree(None, Some(workspace::decode(&bytes).unwrap()));
        assert!(crate::shell::sidebar_row_visible(&restored, "worker"));
        assert!(!crate::shell::sidebar_row_visible(&restored, "other"));
    }

    #[test]
    fn expansion_restores_manual_branch_in_a_fresh_window() {
        let mut s = tree(None, None);
        session_actions::toggle_expanded(&mut s, "session".into());
        session_actions::poll(&mut s, &mut Tx::default());
        assert!(crate::shell::sidebar_row_visible(&s, "worker"));
        restore(s);
    }

    #[test]
    fn expansion_restores_automatic_branch_without_replaying_activity() {
        restore(activity(None, Working));
    }
}

#[test]
fn parent_chevron_marks_unread_descendants_without_clearing_active_work() {
    let mut state = ready_project_state();
    let project = state.screen.launcher().unwrap().project.clone().unwrap();
    let backend = test_backend(&project.id, "session");
    let child = |id: &str, parent: &str| codenomad_client::http::ChildSession {
        id: id.into(),
        title: id.into(),
        parent_id: parent.into(),
        updated: 1,
    };
    backend.replace_session_children(
        &project,
        [
            child("unread", "session"),
            child("archived", "session"),
            child("working", "unread"),
            child("level-2", "unread"),
        ]
        .into_iter()
        .chain(
            (3..=10).map(|depth| child(&format!("level-{depth}"), &format!("level-{}", depth - 1))),
        ),
    );
    backend
        .client
        .set_session_archived_flag(&project.id, "archived", true);
    state.screen.launcher_mut().unwrap().connection = Some(backend);
    for (id, parent, status) in [
        ("session", None, workspace::SessionRowStatus::Idle),
        ("unread", Some("session"), workspace::SessionRowStatus::Idle),
        (
            "archived",
            Some("session"),
            workspace::SessionRowStatus::Idle,
        ),
        (
            "working",
            Some("unread"),
            workspace::SessionRowStatus::Working,
        ),
        (
            "level-9",
            Some("level-8"),
            workspace::SessionRowStatus::Idle,
        ),
        (
            "level-10",
            Some("level-9"),
            workspace::SessionRowStatus::NeedsInput,
        ),
    ] {
        workspace::fixture_session_marker(&mut state, id, parent, status);
    }

    let mut rt = Runtime::new(state, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);
    for id in ["session", "unread", "archived", "level-9"] {
        assert_eq!(
            workspace::session_badge_state(&rt.state, id),
            Some(workspace::SessionRowStatus::Idle),
        );
    }
    let (x, y) = rt.find("session-expand-session").unwrap();
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(&mut rt);
    assert!(rt.popup_menu().is_some());
    rt.resolve_popup(Some("mark-read")).unwrap();
    settle(&mut rt);
    for id in ["session", "unread", "archived", "level-9"] {
        assert_eq!(workspace::session_badge_state(&rt.state, id), None, "{id}");
    }
    assert_eq!(
        workspace::session_badge_state(&rt.state, "working"),
        Some(workspace::SessionRowStatus::Working),
    );
    assert_eq!(
        workspace::session_badge_state(&rt.state, "level-10"),
        Some(workspace::SessionRowStatus::NeedsInput),
    );
    assert!(rt.find("session-unread").is_none());
}

#[test]
fn chevron_only_when_session_has_visible_active_subsessions() {
    let mut state = ready_project_state();
    let project = state.screen.launcher().unwrap().project.clone().unwrap();
    let backend = test_backend(&project.id, "rune-android");
    {
        let l = state.screen.launcher_mut().unwrap();
        l.connection = Some(backend.clone());
        l.sessions = vec![
            crate::catalog::Session {
                id: "m12".into(),
                title: "M#12 · portage vers Rune".into(),
            },
            crate::catalog::Session {
                id: "rune-android".into(),
                title: "Rune android".into(),
            },
            crate::catalog::Session {
                id: "leaf".into(),
                title: "Leaf session".into(),
            },
        ];
    }
    backend.replace_session_children(
        &project,
        [
            codenomad_client::http::ChildSession {
                id: "m12-child".into(),
                title: "Active subsession".into(),
                parent_id: "m12".into(),
                updated: 200,
            },
            codenomad_client::http::ChildSession {
                id: "android-archived-child".into(),
                title: "Archived subsession".into(),
                parent_id: "rune-android".into(),
                updated: 150,
            },
        ],
    );
    backend
        .client
        .set_session_archived_flag(&project.id, "android-archived-child", true);

    let mut rt = Runtime::new(state, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    assert!(
        rt.find("session-expand-m12").is_some(),
        "session with active subsession must render an expand chevron"
    );
    assert!(
        rt.find("session-expand-rune-android").is_none(),
        "session whose only subsession is archived and inactive must NOT render a chevron"
    );
    assert!(
        rt.find("session-expand-leaf").is_none(),
        "session with zero subsessions must NOT render a chevron"
    );

    // If an archived subsession is live (working), its parent retains the chevron so it stays reachable.
    rt.update(|s, tx| {
        workspace::fixture_session_marker(
            s,
            "android-archived-child",
            Some("rune-android"),
            workspace::SessionRowStatus::Working,
        );
        tx.instant();
    });
    settle(&mut rt);
    assert!(
        rt.find("session-expand-rune-android").is_some(),
        "archived child that is actively working keeps its parent expandable"
    );
}

#[test]
fn subsession_tree_root_archive_propagation_activity_and_many_unfolded_rows() {
    let mut state = ready_project_state();
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let project = state.screen.launcher().unwrap().project.clone().unwrap();

    // Build a parent with 42 unarchived subsessions (2 working, 1 idle, 39 quiet)
    // plus nested grandchildren, and an archived root with one idle child + one working child.
    let mut children = Vec::new();
    for i in 0..42 {
        let id = format!("m12-sub-{i}");
        children.push(codenomad_client::http::ChildSession {
            id: id.clone(),
            title: format!("Worker {i}"),
            parent_id: "m12".into(),
            updated: 1_000 + i as u64,
        });
        if i < 6 {
            children.push(codenomad_client::http::ChildSession {
                id: format!("m12-grand-{i}"),
                title: format!("Grandchild {i}"),
                parent_id: id,
                updated: 2_000 + i as u64,
            });
        }
    }
    children.push(codenomad_client::http::ChildSession {
        id: "arch-idle-child".into(),
        title: "Archived root idle child".into(),
        parent_id: "arch-root".into(),
        updated: 500,
    });
    children.push(codenomad_client::http::ChildSession {
        id: "arch-live-child".into(),
        title: "Archived root live child".into(),
        parent_id: "arch-root".into(),
        updated: 501,
    });
    children.push(codenomad_client::http::ChildSession {
        id: "arch-live-idle-grand".into(),
        title: "Archived branch idle grandchild".into(),
        parent_id: "arch-live-child".into(),
        updated: 502,
    });
    backend.replace_session_children(&project, children);
    backend
        .client
        .set_session_archived_flag(&project.id, "arch-root", true);

    workspace::fixture_session_marker(
        &mut state,
        "m12-sub-0",
        Some("m12"),
        workspace::SessionRowStatus::Working,
    );
    workspace::fixture_session_marker(
        &mut state,
        "m12-sub-1",
        Some("m12"),
        workspace::SessionRowStatus::Working,
    );
    workspace::fixture_session_marker(
        &mut state,
        "m12-sub-2",
        Some("m12"),
        workspace::SessionRowStatus::Idle,
    );
    workspace::fixture_session_marker(
        &mut state,
        "arch-idle-child",
        Some("arch-root"),
        workspace::SessionRowStatus::Idle,
    );
    workspace::fixture_session_marker(
        &mut state,
        "arch-live-child",
        Some("arch-root"),
        workspace::SessionRowStatus::Working,
    );
    workspace::fixture_session_marker(
        &mut state,
        "arch-live-idle-grand",
        Some("arch-live-child"),
        workspace::SessionRowStatus::Idle,
    );

    {
        let l = state.screen.launcher_mut().unwrap();
        l.connection = Some(backend);
        l.sessions = vec![
            Session {
                id: "m12".into(),
                title: "M#12 · portage vers Rune".into(),
            },
            Session {
                id: "arch-root".into(),
                title: "Archived parent".into(),
            },
        ];
    }

    let mut rt = Runtime::new(state, english, (1280.0, 900.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Before expanding, chevron activity summary counts active/badged descendants (2 working, 1 idle),
    // matching Solid `countDescendantActivity`, while archived root excludes idle on archived branches.
    let tree_collapsed = rt.accessibility_json();
    let m12_exp =
        find_node(&tree_collapsed, "session-expand-m12").expect("m12 expander must be mounted");
    let m12_label = m12_exp["name"].as_str().unwrap_or_default();
    assert!(
        m12_label.contains("2 subsessions working") && m12_label.contains("1 subsession idle"),
        "chevron must summarize active descendants (2 subsessions working, 1 subsession idle), got: {m12_label}"
    );

    let arch_exp = find_node(&tree_collapsed, "session-expand-arch-root")
        .expect("archived root with a working child remains expandable");
    let arch_label = arch_exp["name"].as_str().unwrap_or_default();
    assert!(
        arch_label.contains("1 subsession working") && !arch_label.contains("idle"),
        "archived root must propagate archived status and exclude idle counts, got: {arch_label}"
    );

    // Expand arch-root first (before m12 unfolds 42 rows above it and scrolls it off-screen),
    // then expand m12. Archived root hides its non-live idle child (`arch-idle-child`) and
    // idle grandchild (`arch-live-idle-grand`), keeping only the live working child.
    click(&mut rt, "session-expand-arch-root");
    settle(&mut rt);
    click(&mut rt, "session-expand-m12");
    settle(&mut rt);

    let visible_ids = crate::shell::sidebar::visible_session_ids(&rt.state);
    assert!(
        visible_ids.contains(&"m12-sub-0".to_string())
            && visible_ids.contains(&"m12-sub-41".to_string()),
        "unfolding m12 must project all 42 unarchived subsessions"
    );
    assert!(
        visible_ids.contains(&"arch-live-child".to_string()),
        "archived root must keep live working child visible"
    );
    assert!(
        !visible_ids.contains(&"arch-idle-child".to_string()),
        "archived root must hide non-live idle child"
    );
    assert!(
        !visible_ids.contains(&"arch-live-idle-grand".to_string()),
        "archived root must propagate archived status to grandchildren"
    );
}

#[test]
fn hides_archived_roots_keeps_unarchived_subsessions_and_paginates_older_roots() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::thread;
    use std::time::{Duration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();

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
            let req = String::from_utf8_lossy(&buf[..n]);
            let first = req.lines().next().unwrap_or("");
            let payload = if first.contains("cursor=older-page") {
                serde_json::to_vec(&serde_json::json!({
                    "data": [
                        {
                            "id": "ses_prog",
                            "title": "prog : synchro auto multibackend / dev",
                            "parentID": null,
                            "location": { "directory": "/repo" },
                            "time": { "created": 10, "updated": 400 }
                        },
                        {
                            "id": "ses_backlog",
                            "title": "backlog",
                            "parentID": null,
                            "location": { "directory": "/repo" },
                            "time": { "created": 10, "updated": 300 }
                        },
                        {
                            "id": "ses_memory",
                            "title": "Tidy global CodeNomad agent memory",
                            "parentID": null,
                            "location": { "directory": "/repo" },
                            "time": { "created": 10, "updated": 200 }
                        },
                        {
                            "id": "ses_m26",
                            "title": "M#26 sessions favoris",
                            "parentID": null,
                            "location": { "directory": "/repo" },
                            "time": { "created": 10, "updated": 100 }
                        }
                    ],
                    "cursor": {}
                }))
                .unwrap()
            } else if first.contains("/session-favorites") {
                serde_json::to_vec(&serde_json::json!({
                    "source": "test-srv",
                    "revision": 1,
                    "records": {}
                }))
                .unwrap()
            } else {
                serde_json::to_vec(&serde_json::json!({ "data": [], "cursor": {} })).unwrap()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(&payload);
        }
    });

    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend = Backend::unauthenticated(&addr).unwrap();

    // Populate archived roots (12 Mission runs + 2 Rune runs), 3 active Mission runs,
    // Rune android with 2 real unarchived subsessions, and one archived root with
    // an unarchived subsession that must stay hidden because the branch is not live.
    let mut page1_rows = vec![
        Session {
            id: "ses_android".into(),
            title: "Rune android".into(),
        },
        Session {
            id: "ses_fork".into(),
            title: "Fork: pre-release, release, ect".into(),
        },
    ];
    for i in 1..=3 {
        page1_rows.push(Session {
            id: format!("ses_mission_active_{i}"),
            title: "Mission · Sync serveur Rust · dev".into(),
        });
    }
    let mut children = vec![
        codenomad_client::http::ChildSession {
            id: "ses_run_a".into(),
            title: "Mission run-a Android critique".into(),
            parent_id: "ses_android".into(),
            updated: 900,
        },
        codenomad_client::http::ChildSession {
            id: "ses_run_b".into(),
            title: "Mission run-b Android critique".into(),
            parent_id: "ses_android".into(),
            updated: 850,
        },
    ];
    for i in 1..=12 {
        let id = format!("ses_mission_arch_{i}");
        page1_rows.push(Session {
            id: id.clone(),
            title: "Mission · Sync serveur Rust · dev".into(),
        });
        backend
            .client
            .set_session_archived_flag(&project.id, &id, true);
        children.push(codenomad_client::http::ChildSession {
            id: format!("ses_mission_arch_{i}_sub"),
            title: "Subagent".into(),
            parent_id: id,
            updated: 700,
        });
    }
    for (id, title) in [
        ("ses_rune_arch_1", "Rune · reprise réelle · 3c9ccca2"),
        ("ses_rune_arch_2", "Rune · session neuve · 75c992be"),
    ] {
        page1_rows.push(Session {
            id: id.into(),
            title: title.into(),
        });
        backend
            .client
            .set_session_archived_flag(&project.id, id, true);
    }
    // Archived root with a live working descendant stays visible (matching Solid).
    page1_rows.push(Session {
        id: "ses_arch_live_root".into(),
        title: "Archived With Live Child".into(),
    });
    backend
        .client
        .set_session_archived_flag(&project.id, "ses_arch_live_root", true);
    children.push(codenomad_client::http::ChildSession {
        id: "ses_arch_live_child".into(),
        title: "Running Child".into(),
        parent_id: "ses_arch_live_root".into(),
        updated: 950,
    });
    backend.replace_session_children(&project, children);
    workspace::fixture_session_marker(
        &mut s,
        "ses_arch_live_child",
        None,
        workspace::SessionRowStatus::Working,
    );
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend);
        l.sessions = page1_rows;
        l.next = Some("older-page".into());
    }

    let mut rt = Runtime::new(s, english, (1280.0, 900.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Background auto-pagination loads older roots from page 2 ("older-page").
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        rt.update(|s, tx| {
            let _ = crate::shell::session_actions::poll(s, tx);
        });
        settle(&mut rt);
        if rt
            .state
            .screen
            .launcher()
            .is_some_and(|l| l.next.is_none() && l.sessions.iter().any(|r| r.id == "ses_m26"))
        {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }

    let visible = crate::shell::sidebar::visible_session_ids(&rt.state);
    assert_eq!(
        visible,
        vec![
            "ses_android",
            "ses_fork",
            "ses_mission_active_1",
            "ses_mission_active_2",
            "ses_mission_active_3",
            "ses_arch_live_root",
            "ses_prog",
            "ses_backlog",
            "ses_memory",
            "ses_m26",
        ],
        "sidebar must hide inactive archived roots, retain live archived branches, and paginate older active roots"
    );
    // Rune android retains its chevron and real unarchived subsessions on expand.
    assert!(
        rt.find("session-expand-ses_android").is_some(),
        "unarchived subsessions under Rune android must keep its expand chevron"
    );
    click(&mut rt, "session-expand-ses_android");
    settle(&mut rt);
    let expanded = crate::shell::sidebar::visible_session_ids(&rt.state);
    assert!(expanded.iter().any(|id| id == "ses_run_a"));
    assert!(expanded.iter().any(|id| id == "ses_run_b"));

    stop.store(true, Ordering::Relaxed);
    let _ = worker.join();
}

#[test]
fn archive_filter_badge_checkboxes_and_bulk_selection_match_legacy() {
    fn french(s: &State, cx: &mut Cx<State>) -> El {
        strings::with_locale("fr", || crate::view(s, cx))
    }

    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend
        .client
        .set_session_archived_flag(&project.id, "ses_arch_1", true);
    backend
        .client
        .set_session_archived_flag(&project.id, "ses_arch_2", true);
    backend
        .client
        .set_session_archived_flag(&project.id, "ses_active_arch", true);
    let mut active_backend = backend.clone();
    active_backend.workspace = project.id.clone();
    active_backend.session = "ses_active_arch".into();
    workspace::bound(&mut s, &active_backend);
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend.clone());
        l.sessions = vec![
            Session {
                id: "ses_live".into(),
                title: "Session active".into(),
            },
            Session {
                id: "ses_active_arch".into(),
                title: "Session sélectionnée archivée".into(),
            },
            Session {
                id: "ses_arch_1".into(),
                title: "Mission · Sync serveur Rust · dev".into(),
            },
            Session {
                id: "ses_arch_2".into(),
                title: "Rune · reprise réelle".into(),
            },
        ];
    }

    let mut rt = Runtime::new(s, french, (1280.0, 900.0), Env::new(true, 1.0));
    settle(&mut rt);

    // 1. Default view (filter bar closed): hides inactive archived rows, keeps selected archived
    //    row AND renders the "ARCHIVÉE" pill badge beside its title; no row checkboxes yet.
    assert_eq!(
        crate::shell::sidebar::visible_session_ids(&rt.state),
        vec!["ses_live", "ses_active_arch"]
    );
    assert!(rt.find("session-select-ses_live").is_none());
    let active_arch_badge = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("session-archived-ses_active_arch"))
        .expect("selected archived row must render ARCHIVÉE pill badge");
    assert_eq!(active_arch_badge.label.as_deref(), Some("Archivée"));
    let active_arch_title = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("session-ses_active_arch"))
        .expect("selected archived row title button");
    assert!(
        active_arch_badge.rect[0] >= active_arch_title.rect[0] + active_arch_title.rect[2] - 2.0,
        "ARCHIVÉE pill badge must sit to the right of the title"
    );

    // 2. Open search/filter bar -> shows archive filter select ("Sessions non archivées"),
    //    select-all button, and row checkboxes on the left of each row.
    click(&mut rt, "session-search-toggle");
    settle(&mut rt);
    assert!(rt.find("session-archive-filter-trigger").is_some());
    assert!(rt.find("session-select-all").is_some());
    assert_eq!(
        crate::shell::sidebar::visible_session_ids(&rt.state),
        vec!["ses_live"],
        "default Active archive filter shows only unarchived sessions"
    );
    let live_cb = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("session-select-ses_live"))
        .expect("filter bar active must show row selection checkbox");
    let live_btn = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("session-ses_live"))
        .expect("live session row");
    assert!(
        live_cb.rect[0] < live_btn.rect[0],
        "row checkbox must sit to the left of the row button"
    );

    // 3. Switch archive filter to Archived ("Sessions archivées") -> shows only archived rows,
    //    each carrying its "ARCHIVÉE" pill badge and left checkbox.
    click(&mut rt, "session-archive-filter-trigger");
    settle(&mut rt);
    let archived_opt = rt
        .elements()
        .into_iter()
        .find(|el| el.role == "option" && el.label.as_deref() == Some("Sessions archivées"))
        .expect("Sessions archivées option in archive filter menu");
    rt.pointer_down(
        archived_opt.rect[0] + archived_opt.rect[2] * 0.5,
        archived_opt.rect[1] + archived_opt.rect[3] * 0.5,
    );
    rt.pointer_up(
        archived_opt.rect[0] + archived_opt.rect[2] * 0.5,
        archived_opt.rect[1] + archived_opt.rect[3] * 0.5,
    );
    settle(&mut rt);
    assert_eq!(
        crate::shell::sidebar::visible_session_ids(&rt.state),
        vec!["ses_active_arch", "ses_arch_1", "ses_arch_2"]
    );
    for id in ["ses_active_arch", "ses_arch_1", "ses_arch_2"] {
        assert!(
            rt.find(&format!("session-archived-{id}")).is_some(),
            "archived row {id} must render ARCHIVÉE pill badge"
        );
        assert!(
            rt.find(&format!("session-select-{id}")).is_some(),
            "archived row {id} must render selection checkbox in filter view"
        );
    }

    // 4. Select a checkbox -> shows bulk Delete + Clear actions; Clear empties selection.
    click(&mut rt, "session-select-ses_arch_1");
    settle(&mut rt);
    assert!(rt.find("session-bulk-delete").is_some());
    assert!(rt.find("session-selection-clear").is_some());
    click(&mut rt, "session-selection-clear");
    settle(&mut rt);
    assert!(rt.find("session-bulk-delete").is_none());

    let (x, y) = rt.find("session-select-ses_arch_1").unwrap();
    let (end_x, end_y) = rt.find("session-select-ses_arch_2").unwrap();
    rt.pointer_down(x, y);
    rt.frame(0.02);
    rt.pointer_move(end_x, end_y);
    rt.frame(0.02);
    rt.pointer_up(end_x, end_y);
    settle(&mut rt);
    assert!(crate::shell::session_actions::is_selected(
        &rt.state,
        "ses_arch_1"
    ));
    assert!(crate::shell::session_actions::is_selected(
        &rt.state,
        "ses_arch_2"
    ));
    assert!(!crate::shell::session_actions::is_selected(
        &rt.state,
        "ses_active_arch"
    ));
    click(&mut rt, "session-selection-clear");

    // 5. Switch archive filter to All ("Toutes les sessions") -> shows both active & archived,
    //    with ARCHIVÉE badge ONLY on archived rows.
    click(&mut rt, "session-archive-filter-trigger");
    settle(&mut rt);
    let all_opt = rt
        .elements()
        .into_iter()
        .find(|el| el.role == "option" && el.label.as_deref() == Some("Toutes les sessions"))
        .expect("Toutes les sessions option in archive filter menu");
    rt.pointer_down(
        all_opt.rect[0] + all_opt.rect[2] * 0.5,
        all_opt.rect[1] + all_opt.rect[3] * 0.5,
    );
    rt.pointer_up(
        all_opt.rect[0] + all_opt.rect[2] * 0.5,
        all_opt.rect[1] + all_opt.rect[3] * 0.5,
    );
    settle(&mut rt);
    assert_eq!(
        crate::shell::sidebar::visible_session_ids(&rt.state),
        vec!["ses_live", "ses_active_arch", "ses_arch_1", "ses_arch_2"]
    );
    assert!(rt.find("session-archived-ses_live").is_none());
    assert!(rt.find("session-archived-ses_arch_1").is_some());

    // Normal browsing hides inactive archived rows. Reopening retains the filter.
    click(&mut rt, "session-search-toggle");
    settle(&mut rt);
    assert_eq!(
        crate::shell::sidebar::visible_session_ids(&rt.state),
        vec!["ses_live", "ses_active_arch"]
    );
    assert!(rt.find("session-archive-filter-trigger").is_none());
    click(&mut rt, "session-search-toggle");
    assert_eq!(
        crate::shell::sidebar::visible_session_ids(&rt.state),
        vec!["ses_live", "ses_active_arch", "ses_arch_1", "ses_arch_2"]
    );
}

#[test]
fn expand_chevron_mounts_only_for_sessions_with_visible_children() {
    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.client.record_session_children(
        &project.id,
        vec![
            codenomad_client::http::ChildSession {
                id: "child_visible".into(),
                title: "Visible subagent".into(),
                parent_id: "ses_with_child".into(),
                updated: 200,
            },
            codenomad_client::http::ChildSession {
                id: "child_archived".into(),
                title: "Archived subagent".into(),
                parent_id: "ses_only_archived_child".into(),
                updated: 150,
            },
            codenomad_client::http::ChildSession {
                id: "ses_already_listed".into(),
                title: "Already listed session".into(),
                parent_id: "ses_only_emitted_child".into(),
                updated: 180,
            },
        ],
    );
    backend
        .client
        .set_session_archived_flag(&project.id, "child_archived", true);
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend);
        l.sessions = vec![
            Session {
                id: "ses_already_listed".into(),
                title: "Already listed session".into(),
            },
            Session {
                id: "ses_with_child".into(),
                title: "Parent with visible child".into(),
            },
            Session {
                id: "ses_only_archived_child".into(),
                title: "Parent with only archived child".into(),
            },
            Session {
                id: "ses_only_emitted_child".into(),
                title: "Parent whose only child was already emitted".into(),
            },
            Session {
                id: "ses_leaf".into(),
                title: "Leaf session".into(),
            },
        ];
    }

    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    assert!(
        rt.find("session-expand-ses_with_child").is_some(),
        "session with visible child must render expand chevron"
    );
    assert!(
        rt.find("session-expand-ses_only_archived_child").is_none(),
        "session whose only children are archived must NOT render an expand chevron"
    );
    assert!(
        rt.find("session-expand-ses_only_emitted_child").is_none(),
        "session whose only children were already emitted must NOT render an expand chevron"
    );
    assert!(
        rt.find("session-expand-ses_leaf").is_none(),
        "leaf session with no children must NOT render an expand chevron"
    );
}
