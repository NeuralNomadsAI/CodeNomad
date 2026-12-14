use super::*;
use crate::{
    State,
    backend::Backend,
    catalog::Project,
    gallery::shell::fixture,
    init, platform, shell, strings,
    workspace::{self, Tab},
};
use codenomad_client::bounded;
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

fn english(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("en", || crate::view(s, cx))
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.update(|s, tx| {
            let _ = shell::poll(s, tx);
        });
        rt.frame(1.0 / 60.0);
    }
}

fn send_key(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    let event = KeyEvent { key, mods };
    rt.key(event.clone());
    settle(rt);
    rt.key_up(event);
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key: {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn attested_backend(capabilities_json: &'static str) -> Backend {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 2048];
            let Ok(n) = stream.read(&mut buf) else {
                continue;
            };
            if n == 0 {
                continue;
            }
            if buf[..n].starts_with(b"GET /api/events") {
                thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n: ready\n\n",
                    );
                    let _ = stream.read(&mut [0]);
                });
                continue;
            }
            let body = if buf[..n].starts_with(b"GET /api/sidecars ") {
                r#"{"sidecars":[{"id":"docs","name":"Docs","port":3000,"insecure":false,"prefixMode":"strip","status":"running"},{"id":"paused","name":"Paused","port":4000,"insecure":false,"prefixMode":"strip","status":"stopped"}]}"#.to_owned()
            } else if buf[..n].starts_with(b"GET /api/storage/config/ui") {
                r#"{"settings":{"locale":"en"}}"#.to_owned()
            } else if buf[..n].starts_with(b"GET /api/storage/state/ui") {
                "{}".to_owned()
            } else {
                format!(
                    r#"{{"serverId":"srv-launcher","apiContract":1,"localRequest":true,"capabilities":{capabilities_json}}}"#
                )
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let attest = backend.clone();
    let (tx, rx) = bounded(1);
    platform::spawn(async move {
        let _ = tx.try_send(attest.attest_server().await.is_ok());
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(ok) = rx.try_recv() {
            assert!(ok, "mock server attestation failed");
            break;
        }
        assert!(Instant::now() < deadline, "timed out attesting mock server");
        thread::sleep(Duration::from_millis(5));
    }
    backend
}

fn workspace_runtime(with_temporary_capability: bool) -> Runtime<State> {
    let mut s = init();
    fixture(&mut s);
    let backend = if with_temporary_capability {
        attested_backend(r#"["temporary-workspaces"]"#)
    } else {
        Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
    };
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend);
        l.project = Some(Project {
            id: "project-0".into(),
            path: "/repos/alpha".into(),
            temporary: false,
        });
        l.projects = vec![
            Project {
                id: "project-0".into(),
                path: "/repos/alpha".into(),
                temporary: false,
            },
            Project {
                id: "project-1".into(),
                path: "/repos/beta".into(),
                temporary: false,
            },
            Project {
                id: "project-2".into(),
                path: "/repos/gamma".into(),
                temporary: false,
            },
            Project {
                id: "project-server-only".into(),
                path: "/repos/unregistered-server-only".into(),
                temporary: false,
            },
            Project {
                id: "project-tmp".into(),
                path: "/tmp/temp-session".into(),
                temporary: true,
            },
        ];
    }
    crate::settings::fixture_state(
        &mut s,
        serde_json::json!({
            "locale": "en",
            "recentFolders": [
                { "path": "/repos/gamma", "lastAccessed": 1_700_000_000_000u64 },
                { "path": "/tmp/temp-session", "lastAccessed": 1_700_000_000_001u64 }
            ]
        }),
    );
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let alpha = s.screen.launcher().unwrap().project.clone().unwrap();
    workspace::opened(&mut s, &alpha);
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(false, 1.0));
    rt.on_key =
        Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    // Add a second open tab for /repos/beta and switch back to tab 0 (/repos/alpha).
    rt.update(|s, tx| {
        workspace::new_tab(s, tx);
        let beta = Project {
            id: "project-1".into(),
            path: "/repos/beta".into(),
            temporary: false,
        };
        if let Some(l) = s.screen.launcher_mut() {
            l.project = Some(beta.clone());
        }
        workspace::opened(s, &beta);
        workspace::select_index(s, 0, tx);
    });
    settle(&mut rt);
    rt
}

#[test]
fn running_sidecars_appear_in_recents_and_open_tabs() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, tx| {
        s.screen.launcher_mut().unwrap().connection = Some(attested_backend(r#"["sidecars"]"#));
        assert!(open(s, tx));
        crate::settings::poll(s, tx);
    });
    // Wait for the Docs row itself: the SideCar list can arrive before the settings reads, and
    // until those land the window draws only its bootstrap screen.
    let docs_row = |rt: &Runtime<State>| {
        filtered_entries(&rt.state)
            .0
            .iter()
            .position(|e| e.kind == RecentKind::SideCar && e.path == "docs")
            .filter(|index| rt.find(&item_key(*index)).is_some())
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while docs_row(&rt).is_none() {
        assert!(
            Instant::now() < deadline,
            "running SideCar did not appear in recent tabs"
        );
        rt.update(|s, tx| {
            crate::settings::poll(s, tx);
        });
        settle(&mut rt);
        thread::yield_now();
    }
    let (entries, _) = filtered_entries(&rt.state);
    assert!(
        !entries
            .iter()
            .any(|e| e.kind == RecentKind::SideCar && e.path == "paused"),
        "stopped SideCar must not appear in quick recents"
    );
    let docs_index = entries
        .iter()
        .position(|e| e.kind == RecentKind::SideCar && e.path == "docs")
        .expect("docs sidecar row");
    let tab_count = rt.state.workspace.as_ref().unwrap().snapshot().tabs.len();
    click(&mut rt, &item_key(docs_index));
    assert!(!is_open(&rt.state));
    let snapshot = rt.state.workspace.as_ref().unwrap().snapshot();
    assert_eq!(snapshot.tabs.len(), tab_count + 1);
    assert!(matches!(snapshot.tabs.last(), Some(Tab::SideCar(id)) if id == "docs"));
    assert!(crate::preview::is_active_sidecar(&rt.state));
}

#[test]
fn secondary_click_and_keyboard_on_new_tab_button_open_menu_and_restore_focus() {
    let mut rt = workspace_runtime(false);

    // Secondary click on an ordinary tab opens that tab's menu.
    let (tx_tab, ty_tab) = rt.find("t-tab-0").expect("tab 0");
    rt.secondary_down(tx_tab, ty_tab);
    rt.secondary_up(tx_tab, ty_tab);
    settle(&mut rt);
    assert!(!is_open(&rt.state));
    let menu = rt.popup_menu().expect("project tab context menu");
    assert!(menu.find("rename").is_some());
    assert!(menu.find("keep").is_none());
    rt.resolve_popup(Some("rename")).unwrap();
    settle(&mut rt);
    assert!(crate::shell::tab_rename::is_open(&rt.state));
    send_key(&mut rt, Key::Escape, Mods::default());

    // Secondary click on the `+` button opens NewInstanceLauncher.
    let (x, y) = rt.find(NEW_TAB_KEY).expect("new tab button");
    let expected_shortcut = crate::settings::shortcut_label(&rt.state, "new-instance");
    assert!(rt.elements().iter().any(|el| {
        el.key.as_deref() == Some(NEW_TAB_KEY)
            && el
                .help
                .as_ref()
                .is_some_and(|help| help.ends_with(&format!("({expected_shortcut})")))
    }));
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(&mut rt);
    assert!(is_open(&rt.state));

    // Escape closes and returns focus to `+`.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!is_open(&rt.state));
    let focused = rt
        .elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key);
    assert_eq!(focused.as_deref(), Some(NEW_TAB_KEY));

    // Pressing Down, ContextMenu, or Shift+F10 while `+` is focused opens NewInstanceLauncher.
    send_key(&mut rt, Key::Down, Mods::default());
    assert!(is_open(&rt.state));
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!is_open(&rt.state));

    send_key(&mut rt, Key::ContextMenu, Mods::default());
    assert!(is_open(&rt.state));
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!is_open(&rt.state));

    send_key(
        &mut rt,
        Key::Function(10),
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert!(is_open(&rt.state));
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!is_open(&rt.state));
    let focused = rt
        .elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key);
    assert_eq!(focused.as_deref(), Some(NEW_TAB_KEY));
}

#[test]
fn lists_deduplicated_recents_filters_joins_via_open_badge_and_opens_second_tab_on_row() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, tx| {
        assert!(open(s, tx));
    });
    settle(&mut rt);

    // Search field uses Search input mode and disables autofill.
    assert_eq!(view::QUERY_INPUT_MODE, rune::InputMode::Search);
    assert_eq!(view::QUERY_AUTOFILL, rune::Autofill::Off);

    // Excludes temporary project and deduplicates open tabs against launcher projects.
    let (entries, has_any) = filtered_entries(&rt.state);
    assert!(has_any);
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].path, "/repos/alpha");
    assert_eq!(entries[0].open_tab_index, Some(0));
    assert_eq!(entries[1].path, "/repos/beta");
    assert_eq!(entries[1].open_tab_index, Some(1));
    assert_eq!(entries[2].path, "/repos/gamma");
    assert_eq!(entries[2].open_tab_index, None);

    // Non-matching filter shows no-match empty state.
    rt.update(|s, _| set_query_for_test(s, "does-not-exist"));
    settle(&mut rt);
    let (none, has_any) = filtered_entries(&rt.state);
    assert!(has_any);
    assert!(none.is_empty());

    // Filtering for "beta" and clicking its OPEN badge switches to existing tab 1 without creating a 3rd tab.
    rt.update(|s, _| set_query_for_test(s, "beta"));
    settle(&mut rt);
    click(&mut rt, &open_badge_key(0));
    assert!(!is_open(&rt.state));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);

    // Reopening the launcher, filtering for "beta", and pressing Enter opens a 2nd independent tab for "/repos/beta".
    rt.update(|s, tx| {
        assert!(open(s, tx));
        set_query_for_test(s, "beta");
    });
    settle(&mut rt);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(!is_open(&rt.state));
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 3);
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 2);
    assert_eq!(
        rt.state.screen.launcher().map(|l| l.folder.text.as_str()),
        Some("/repos/beta")
    );
    assert!(
        rt.state.screen.launcher().is_some_and(|l| l.pending),
        "selecting an already-open recent row must open an independent occurrence"
    );
}

#[test]
fn popover_anchors_below_new_tab_button_dismisses_outside_and_gates_temporary_action() {
    let mut rt_without_temp = workspace_runtime(false);
    rt_without_temp.update(|s, tx| {
        assert!(open_with_return_focus(s, Some(NEW_TAB_KEY.into()), tx));
    });
    settle(&mut rt_without_temp);
    assert!(rt_without_temp.find(TEMPORARY_BUTTON).is_none());
    assert!(
        rt_without_temp.find("close").is_none(),
        "transient Recent tabs popover must not render a close button"
    );

    let new_tab_rect = rt_without_temp
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(NEW_TAB_KEY))
        .expect("new tab button rect")
        .rect;
    let popover_rect = rt_without_temp
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(DIALOG_KEY))
        .expect("popover rect")
        .rect;
    assert!(
        (popover_rect[0] - new_tab_rect[0]).abs() <= 2.0,
        "popover left ({}) should align with `+` left ({})",
        popover_rect[0],
        new_tab_rect[0]
    );
    assert!(
        popover_rect[1] >= new_tab_rect[1] + new_tab_rect[3] - 1.0
            && popover_rect[1] <= new_tab_rect[1] + new_tab_rect[3] + 16.0,
        "popover top ({}) should sit directly under `+` bottom ({})",
        popover_rect[1],
        new_tab_rect[1] + new_tab_rect[3]
    );

    // Clicking outside the popover dismisses it.
    rt_without_temp.pointer_down(1200.0, 600.0);
    rt_without_temp.pointer_up(1200.0, 600.0);
    settle(&mut rt_without_temp);
    assert!(!is_open(&rt_without_temp.state));

    // When backend advertises temporary-workspaces, the header hourglass button is shown and focusable.
    let mut rt_with_temp = workspace_runtime(true);
    rt_with_temp.update(|s, tx| {
        assert!(open(s, tx));
    });
    settle(&mut rt_with_temp);
    let temp_btn = rt_with_temp
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(TEMPORARY_BUTTON))
        .expect("temporary button");
    assert!(temp_btn.focusable);
}

#[test]
fn command_palette_omits_recent_tabs_matching_solid() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, tx| {
        tx.focus("command-palette-toggle", true);
        shell::command_palette::open(s, tx);
    });
    settle(&mut rt);
    assert!(rt.find("command-palette-item-recent-tabs").is_none());

    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!shell::command_palette::is_open(&rt.state));
    let focused = rt
        .elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key);
    assert_eq!(focused.as_deref(), Some("command-palette-toggle"));
}

#[test]
fn failed_open_restores_focus_and_auth_or_reconnect_dismisses_menu() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, tx| {
        while s
            .workspace
            .as_ref()
            .is_some_and(|ui| ui.tab_count() < workspace::MAX_TABS_LIMIT)
        {
            let i = s.workspace.as_ref().unwrap().tab_count();
            workspace::new_tab(s, tx);
            let filler = Project {
                id: format!("filler-{i}"),
                path: format!("/repos/filler-{i}"),
                temporary: false,
            };
            workspace::opened(s, &filler);
        }
        workspace::select_index(s, 0, tx);
        assert!(open_with_return_focus(s, Some(NEW_TAB_KEY.into()), tx));
    });
    settle(&mut rt);
    rt.update(|s, _| {
        set_query_for_test(s, "gamma");
    });
    settle(&mut rt);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(!is_open(&rt.state));
    assert_eq!(
        rt.state.screen.launcher().and_then(|l| l.error),
        Some("rune.open_error")
    );
    let focused = rt
        .elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key);
    assert_eq!(focused.as_deref(), Some(NEW_TAB_KEY));

    // Authentication expiration dismisses NewInstanceLauncher.
    rt.update(|s, tx| {
        assert!(open(s, tx));
    });
    settle(&mut rt);
    assert!(is_open(&rt.state));
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = true;
        }
    });
    settle(&mut rt);
    assert!(!is_open(&rt.state));

    // Connection generation bump dismisses NewInstanceLauncher.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = false;
        }
        assert!(open(s, tx));
    });
    settle(&mut rt);
    assert!(is_open(&rt.state));
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.connection_generation += 1;
        }
    });
    settle(&mut rt);
    assert!(!is_open(&rt.state));
}

#[test]
fn saved_server_tabs_and_projects_do_not_leak_into_local_new_instance_launcher() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, _| {
        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: Default::default(),
            file_wrap: None,
            tabs: vec![
                workspace::Tab::Workspace(workspace::Workspace {
                    backend_id: None,
                    server_id: None,
                    folder: "/repos/alpha".into(),
                    project_name: None,
                    temporary: false,
                    occurrence: 1,
                    workspace_id: None,
                    active_session_id: None,
                    drafts: Default::default(),
                    attachment_drafts: Default::default(),
                    attachment_parts: Default::default(),
                    view: Default::default(),
                }),
                workspace::Tab::Workspace(workspace::Workspace {
                    backend_id: Some("srv-1".into()),
                    server_id: Some("id-srv-1".into()),
                    folder: "/srv/remote-only".into(),
                    project_name: None,
                    temporary: false,
                    occurrence: 1,
                    workspace_id: None,
                    active_session_id: None,
                    drafts: Default::default(),
                    attachment_drafts: Default::default(),
                    attachment_parts: Default::default(),
                    view: Default::default(),
                }),
                workspace::Tab::Workspace(workspace::Workspace {
                    backend_id: Some("srv-1".into()),
                    server_id: Some("id-srv-1".into()),
                    folder: "/repos/gamma".into(),
                    project_name: None,
                    temporary: false,
                    occurrence: 1,
                    workspace_id: None,
                    active_session_id: None,
                    drafts: Default::default(),
                    attachment_drafts: Default::default(),
                    attachment_parts: Default::default(),
                    view: Default::default(),
                }),
            ],
            active: Some(0),
        });
        ui.fixture_ready();
        s.workspace = Some(ui);
        if let Some(l) = s.screen.launcher_mut() {
            // Simulate browsing a saved server whose live projects happen to include "/repos/gamma"
            // while the local host has no live project for "/repos/gamma".
            l.projects = vec![];
            let profile = codenomad_client::settings::servers::RemoteServerProfile {
                id: "srv-1".into(),
                name: "Remote".into(),
                base_url: "http://127.0.0.1:9999".into(),
                skip_tls_verify: false,
                tls_pin: None,
                ssh: None,
                extra: Default::default(),
            };
            let remote_backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
            crate::launcher::saved_server::activate(
                l,
                Some(crate::launcher::saved_server::Selection::fixture_connected(
                    profile,
                    remote_backend,
                    "id-srv-1".into(),
                )),
            );
            l.projects = vec![Project {
                id: "remote-gamma".into(),
                path: "/repos/gamma".into(),
                temporary: false,
            }];
        }
    });

    let entries = all_entries(&rt.state);
    assert!(
        entries.iter().all(|e| e.path != "/srv/remote-only"),
        "saved-server tab must not appear as a local entry in New Instance launcher"
    );
    let gamma = entries
        .iter()
        .find(|e| e.path == "/repos/gamma")
        .expect("local recent /repos/gamma should still appear");
    assert_eq!(
        gamma.open_tab_index, None,
        "saved-server tab at same path must not claim Open badge for local recent"
    );
    assert!(
        !gamma.open_elsewhere,
        "saved-server live project must not mark local recent as Open elsewhere"
    );
}

fn test_remote_profile(id: &str) -> codenomad_client::settings::servers::RemoteServerProfile {
    codenomad_client::settings::servers::RemoteServerProfile {
        id: id.into(),
        name: format!("Remote {id}"),
        base_url: "http://127.0.0.1:9999".into(),
        skip_tls_verify: false,
        tls_pin: None,
        ssh: None,
        extra: Default::default(),
    }
}

fn test_workspace(
    backend_id: Option<&str>,
    server_id: Option<&str>,
    folder: &str,
    temporary: bool,
) -> workspace::Workspace {
    workspace::Workspace {
        backend_id: backend_id.map(str::to_owned),
        server_id: server_id.map(str::to_owned),
        folder: folder.to_owned(),
        project_name: None,
        temporary,
        occurrence: 1,
        workspace_id: None,
        active_session_id: None,
        drafts: Default::default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    }
}

#[test]
fn home_server_projects_drive_open_elsewhere_and_temporary_filtering_while_browsing_saved_server() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, _| {
        crate::settings::fixture_state(
            s,
            serde_json::json!({
                "locale": "en",
                "recentFolders": [
                    { "path": "/repos/gamma", "lastAccessed": 1_700_000_000_003u64 },
                    { "path": "/tmp/temp-session", "lastAccessed": 1_700_000_000_002u64 },
                    { "path": "/repos/delta", "lastAccessed": 1_700_000_000_001u64 },
                    { "path": "/repos/remote-temp-collision", "lastAccessed": 1_700_000_000_000u64 }
                ]
            }),
        );
        if let Some(l) = s.screen.launcher_mut() {
            l.server_id = Some("home-srv".into());
            l.projects = vec![
                Project {
                    id: "home-gamma".into(),
                    path: "/repos/gamma".into(),
                    temporary: false,
                },
                Project {
                    id: "home-tmp".into(),
                    path: "/tmp/temp-session".into(),
                    temporary: true,
                },
            ];
            let remote_backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
            crate::launcher::saved_server::activate(
                l,
                Some(crate::launcher::saved_server::Selection::fixture_connected(
                    test_remote_profile("srv-1"),
                    remote_backend,
                    "id-srv-1".into(),
                )),
            );
            // Remote live projects must neither mark local recents open_elsewhere nor hide them.
            l.projects = vec![
                Project {
                    id: "remote-delta".into(),
                    path: "/repos/delta".into(),
                    temporary: false,
                },
                Project {
                    id: "remote-tmp".into(),
                    path: "/repos/remote-temp-collision".into(),
                    temporary: true,
                },
            ];
        }
    });

    let entries = all_entries(&rt.state);
    let gamma = entries
        .iter()
        .find(|e| e.path == "/repos/gamma")
        .expect("local /repos/gamma should appear");
    assert!(
        gamma.open_elsewhere,
        "populated home_server.projects should mark /repos/gamma open elsewhere while browsing saved server"
    );
    assert!(
        entries.iter().all(|e| e.path != "/tmp/temp-session"),
        "home_server temporary project should still be filtered while browsing saved server"
    );
    let delta = entries
        .iter()
        .find(|e| e.path == "/repos/delta")
        .expect("local /repos/delta should appear");
    assert!(
        !delta.open_elsewhere,
        "remote project at /repos/delta must not mark local recent open elsewhere"
    );
    assert!(
        entries
            .iter()
            .any(|e| e.path == "/repos/remote-temp-collision"),
        "remote temporary project must not filter local recent at same path"
    );
}

#[test]
fn select_entry_from_remote_browsing_blank_tab_reuses_tab_and_keeps_open_badge() {
    let mut rt = workspace_runtime(false);
    let mut blank_index = 0;
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.server_id = Some("home-srv".into());
        }
        workspace::new_tab(s, tx);
        blank_index = s.workspace.as_ref().unwrap().active_index();
        if let Some(l) = s.screen.launcher_mut() {
            let remote_backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
            crate::launcher::saved_server::activate(
                l,
                Some(crate::launcher::saved_server::Selection::fixture_connected(
                    test_remote_profile("srv-1"),
                    remote_backend,
                    "id-srv-1".into(),
                )),
            );
        }
        // Switch away and back so ui.entries[blank_index].selected_server is populated.
        workspace::select_index(s, 0, tx);
        workspace::select_index(s, blank_index, tx);
        assert!(
            s.screen
                .launcher()
                .is_some_and(|l| l.saved_server.is_some() && l.project.is_none())
        );
        let tabs_before = s.workspace.as_ref().unwrap().tab_count();
        assert!(open(s, tx));
        select_entry(s, "local:/repos/gamma", tx);
        assert_eq!(
            s.workspace.as_ref().unwrap().tab_count(),
            tabs_before,
            "selecting a local recent from a remote-browsing blank tab should reuse that blank tab"
        );
        assert_eq!(s.workspace.as_ref().unwrap().active_index(), blank_index);
        assert!(
            s.screen
                .launcher()
                .is_some_and(|l| l.saved_server.is_none() && l.pending),
            "blank tab should return to the primary host and start opening on it"
        );
        let gamma = Project {
            id: "project-gamma".into(),
            path: "/repos/gamma".into(),
            temporary: false,
        };
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = false;
            l.project = Some(gamma.clone());
        }
        workspace::opened(s, &gamma);
    });

    let open_workspaces: Vec<(usize, &str)> = rt
        .state
        .workspace
        .as_ref()
        .unwrap()
        .open_recent_workspaces()
        .map(|(i, w)| (i, w.folder.as_str()))
        .collect();
    assert!(
        open_workspaces.contains(&(blank_index, "/repos/gamma")),
        "reused blank tab must not keep stale selected_server and drop out of open_recent_workspaces: {open_workspaces:?}"
    );
    let entries = all_entries(&rt.state);
    let gamma = entries
        .iter()
        .find(|e| e.path == "/repos/gamma")
        .expect("/repos/gamma entry");
    assert_eq!(gamma.open_tab_index, Some(blank_index));
}

#[test]
fn select_entry_from_non_blank_saved_server_workspace_without_project_preserves_tab() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.server_id = Some("home-srv".into());
        }
        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: Default::default(),
            file_wrap: None,
            tabs: vec![
                Tab::Workspace(test_workspace(
                    Some("external"),
                    Some("home-srv"),
                    "/repos/alpha",
                    false,
                )),
                Tab::Workspace(test_workspace(
                    Some("srv-1"),
                    Some("id-srv-1"),
                    "/srv/remote-work",
                    false,
                )),
            ],
            active: Some(1),
        });
        ui.fixture_ready();
        s.workspace = Some(ui);
        if let Some(l) = s.screen.launcher_mut() {
            l.project = None;
            let remote_backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
            crate::launcher::saved_server::activate(
                l,
                Some(crate::launcher::saved_server::Selection::fixture_connected(
                    test_remote_profile("srv-1"),
                    remote_backend,
                    "id-srv-1".into(),
                )),
            );
        }
        assert!(open(s, tx));
        select_entry(s, "local:/repos/gamma", tx);
    });

    let ui = rt.state.workspace.as_ref().unwrap();
    assert_eq!(
        ui.tab_count(),
        3,
        "selecting a local recent from a non-blank saved-server workspace tab must open a new primary-host tab"
    );
    assert_eq!(ui.active_index(), 2);
    assert!(
        rt.state
            .screen
            .launcher()
            .is_some_and(|l| l.saved_server.is_none() && l.pending),
        "new tab should be on the primary host opening /repos/gamma"
    );
    let Tab::Workspace(saved_remote) = ui.fixture_tab_saved(1).expect("saved-server tab") else {
        panic!("tab 1 should remain a saved-server workspace tab");
    };
    assert_eq!(saved_remote.folder, "/srv/remote-work");
    assert_eq!(saved_remote.backend_id.as_deref(), Some("srv-1"));

    // Switching back to tab 1 must restore its saved-server binding intact.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = false;
        }
        workspace::select_index(s, 1, tx);
    });
    assert_eq!(
        rt.state
            .screen
            .launcher()
            .and_then(|l| l.saved_server.as_ref())
            .map(|sel| sel.profile.id.as_str()),
        Some("srv-1")
    );
}

#[test]
fn local_temporary_recent_folder_matches_only_primary_host_scope() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.server_id = Some("home-srv".into());
            l.projects.clear();
        }
        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: Default::default(),
            file_wrap: None,
            tabs: vec![
                Tab::Workspace(test_workspace(
                    Some("external"),
                    Some("home-srv"),
                    "/tmp/own-open",
                    true,
                )),
                Tab::Workspace(test_workspace(
                    Some("external"),
                    Some("other-srv"),
                    "/tmp/foreign-server",
                    true,
                )),
                Tab::Workspace(test_workspace(None, None, "/tmp/local-host", true)),
                Tab::Workspace(test_workspace(
                    Some("web"),
                    Some("home-srv"),
                    "/tmp/web-host",
                    true,
                )),
                Tab::Workspace(test_workspace(
                    Some("srv-1"),
                    Some("id-srv-1"),
                    "/tmp/saved-server",
                    true,
                )),
            ],
            active: Some(0),
        });
        ui.fixture_push_closed(
            test_workspace(Some("external"), Some("home-srv"), "/tmp/own-closed", true),
            true,
        );
        ui.fixture_ready();
        s.workspace = Some(ui);
    });

    let assert_matches = |s: &State| {
        assert!(workspace::local_temporary_recent_folder(s, "/tmp/own-open"));
        assert!(workspace::local_temporary_recent_folder(
            s,
            "/tmp/own-closed"
        ));
        assert!(!workspace::local_temporary_recent_folder(
            s,
            "/tmp/foreign-server"
        ));
        assert!(!workspace::local_temporary_recent_folder(
            s,
            "/tmp/local-host"
        ));
        assert!(!workspace::local_temporary_recent_folder(
            s,
            "/tmp/web-host"
        ));
        assert!(!workspace::local_temporary_recent_folder(
            s,
            "/tmp/saved-server"
        ));
    };

    // Directly on primary host.
    assert_matches(&rt.state);

    // While browsing a saved server (primary host scope resolved from home_server).
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            let remote_backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
            crate::launcher::saved_server::activate(
                l,
                Some(crate::launcher::saved_server::Selection::fixture_connected(
                    test_remote_profile("srv-1"),
                    remote_backend,
                    "id-srv-1".into(),
                )),
            );
        }
    });
    assert_matches(&rt.state);
}

#[test]
fn open_host_sidecars_excludes_remote_sidecars_and_marks_host_sidecar_open() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, tx| {
        s.screen.launcher_mut().unwrap().connection = Some(attested_backend(r#"["sidecars"]"#));
        assert!(open(s, tx));
        crate::settings::poll(s, tx);
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        rt.update(|s, tx| {
            crate::settings::poll(s, tx);
        });
        settle(&mut rt);
        // The list and the host's permission probe can settle in either order.
        if all_entries(&rt.state)
            .iter()
            .any(|entry| entry.kind == RecentKind::SideCar && entry.path == "docs")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out loading sidecars from mock server"
        );
        thread::yield_now();
    }

    let remote_docs = codenomad_client::sidecars::SideCar {
        id: "docs".into(),
        name: "Docs".into(),
        port: 3000,
        insecure: false,
        prefix_mode: codenomad_client::sidecars::PrefixMode::Strip,
        status: codenomad_client::sidecars::SideCarStatus::Running,
        created_at: String::new(),
        updated_at: String::new(),
    };
    rt.update(|s, tx| {
        let remote_backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
        assert!(workspace::open_remote_sidecar_in_tab(
            s,
            remote_docs,
            remote_backend,
            tx
        ));
    });
    assert!(
        rt.state
            .workspace
            .as_ref()
            .unwrap()
            .open_host_sidecars()
            .next()
            .is_none(),
        "remote SideCar tab must not be reported by open_host_sidecars"
    );
    let docs_before = all_entries(&rt.state)
        .into_iter()
        .find(|e| e.kind == RecentKind::SideCar && e.path == "docs")
        .expect("running host SideCar docs should appear");
    assert_eq!(docs_before.open_tab_index, None);

    let mut host_tab_index = 0;
    rt.update(|s, tx| {
        workspace::open_sidecar_tab(s, "docs", tx);
        host_tab_index = s.workspace.as_ref().unwrap().active_index();
    });
    let open_host: Vec<(usize, &str)> = rt
        .state
        .workspace
        .as_ref()
        .unwrap()
        .open_host_sidecars()
        .collect();
    assert_eq!(open_host, vec![(host_tab_index, "docs")]);
    let docs_after = all_entries(&rt.state)
        .into_iter()
        .find(|e| e.kind == RecentKind::SideCar && e.path == "docs")
        .expect("running host SideCar docs should appear");
    assert_eq!(docs_after.open_tab_index, Some(host_tab_index));
}
