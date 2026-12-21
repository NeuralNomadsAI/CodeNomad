use super::{
    targets::{EntryId, Group, resolve_selection, visible_entries},
    tests::{click, runtime, search_active_descendant, send_key, settle},
    visible_commands,
};
use crate::{
    Phase, State,
    backend::Backend,
    catalog::{Project, Session},
    gallery::shell::fixture,
    init, settings, strings, workspace,
};
use rune::{Key, Mods, TextEdit, Tx};

fn connected_palette_state() -> (State, Backend) {
    let mut s = init();
    fixture(&mut s);
    let conn = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let proj_a = Project {
        id: "proj-alpha".into(),
        path: "/work/alpha".into(),
        temporary: false,
    };
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(conn.clone());
        l.server_id = Some("srv-local".into());
        l.project = Some(proj_a.clone());
        l.sessions = vec![
            Session {
                id: "ses_alpha_9001".into(),
                title: "Release Notes".into(),
            },
            Session {
                id: "ses_alpha_9002".into(),
                title: "Bug Triage".into(),
            },
        ];
    }
    s.phase = Phase::Ready;
    workspace::opened(&mut s, &proj_a);
    workspace::bound(
        &mut s,
        &Backend {
            workspace: proj_a.id.clone(),
            session: "ses_alpha_9001".into(),
            ..conn.clone()
        },
    );

    let mut tx = Tx::default();
    workspace::new_tab(&mut s, &mut tx);
    let proj_b = Project {
        id: "proj-beta".into(),
        path: "/work/open-settings".into(),
        temporary: false,
    };
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(conn.clone());
        l.server_id = Some("srv-local".into());
        l.project = Some(proj_b.clone());
        l.sessions = vec![
            Session {
                id: "ses_beta_7001".into(),
                title: "Right panel".into(),
            },
            Session {
                id: "ses_beta_7002".into(),
                title: "Deployment Checklist".into(),
            },
        ];
    }
    s.phase = Phase::Ready;
    workspace::opened(&mut s, &proj_b);
    workspace::bound(
        &mut s,
        &Backend {
            workspace: proj_b.id.clone(),
            session: "ses_beta_7001".into(),
            ..conn.clone()
        },
    );
    workspace::select(&mut s, "tab-0", &mut tx);
    (s, conn)
}

#[test]
fn empty_query_keeps_commands_only_and_non_empty_query_adds_localized_sessions_group() {
    let (mut s, _) = connected_palette_state();
    strings::with_locale("en", || {
        s.command_palette.query_for_test("");
        let empty_entries = visible_entries(&s);
        let empty_commands = visible_commands(&s);
        assert!(
            empty_entries
                .iter()
                .all(|item| matches!(item.id, EntryId::Command(_)))
        );
        assert_eq!(
            empty_entries
                .iter()
                .map(|item| match item.id {
                    EntryId::Command(id) => id,
                    EntryId::Session(_) => unreachable!(),
                })
                .collect::<Vec<_>>(),
            empty_commands
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>()
        );

        s.command_palette.query_for_test("   ");
        assert!(
            visible_entries(&s)
                .iter()
                .all(|item| matches!(item.id, EntryId::Command(_)))
        );

        s.command_palette.query_for_test("Deployment");
        let entries = visible_entries(&s);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].group, Group::Sessions);
        assert_eq!(entries[0].label.as_ref(), "Deployment Checklist");
        assert_eq!(entries[0].description.as_deref(), Some("open-settings"));

        s.command_palette.query_for_test("zzzz-no-match-999");
        assert!(visible_entries(&s).is_empty());
    });

    for loc in [
        "en", "de", "es", "fr", "he", "ja", "ne", "ru", "tr", "zh-Hans",
    ] {
        strings::with_locale(loc, || {
            let sessions_heading = Group::Sessions.label();
            let session_cmd_heading = super::commands::Category::Session.label();
            assert!(!sessions_heading.is_empty());
            assert_ne!(
                sessions_heading, session_cmd_heading,
                "locale {loc} must distinguish sessions target group from session commands"
            );
        });
    }
}

#[test]
fn session_id_query_prioritizes_exact_ses_match_without_breaking_command_search() {
    let (mut s, _) = connected_palette_state();
    strings::with_locale("en", || {
        s.command_palette.query_for_test("ses");
        let entries = visible_entries(&s);
        assert!(
            matches!(entries.first().map(|e| &e.id), Some(EntryId::Command(_))),
            "plain 'ses' query must keep session commands ahead of session IDs"
        );

        s.command_palette.query_for_test("ses_beta_7002");
        let exact = visible_entries(&s);
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].group, Group::Sessions);
        match &exact[0].id {
            EntryId::Session(target) => {
                assert_eq!(target.tab_key(), "tab-1");
                assert_eq!(target.session_id(), "ses_beta_7002");
            }
            EntryId::Command(_) => panic!("expected session target"),
        }
        assert!(
            exact[0]
                .description
                .as_deref()
                .is_some_and(|d| d.contains("ses_beta_7002"))
        );
    });
}

#[test]
fn folder_or_session_title_matching_command_never_runs_as_command() {
    let (s, _) = connected_palette_state();
    let mut rt = runtime(s);
    let wanted_before = rt.state.shell.wanted;
    rt.update(super::open);
    settle(&mut rt);

    rt.state.command_palette.query_for_test("Right panel");
    settle(&mut rt);

    let entries = strings::with_locale("en", || visible_entries(&rt.state));
    let cmd_idx = entries
        .iter()
        .position(|e| e.id == EntryId::Command("toggle-right-panel"))
        .expect("toggle-right-panel command");
    let ses_idx = entries
        .iter()
        .position(|e| {
            matches!(
                &e.id,
                EntryId::Session(t) if t.tab_key() == "tab-1" && t.session_id() == "ses_beta_7001"
            )
        })
        .expect("Right panel session target");
    assert_ne!(cmd_idx, ses_idx);

    // Step across the single unified list to the session row and check activeDescendant.
    for _ in 0..ses_idx {
        send_key(&mut rt, Key::Down, Mods::default());
    }
    let selected_target = rt
        .state
        .command_palette
        .selected_session_target()
        .cloned()
        .expect("session target selected");
    assert_eq!(selected_target.session_id(), "ses_beta_7001");
    assert_eq!(
        search_active_descendant(&rt).as_deref(),
        Some(entries[ses_idx].row_key().as_str())
    );

    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(!super::is_open(&rt.state));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-1");
    assert_eq!(
        rt.state.shell.wanted, wanted_before,
        "selecting a session titled 'Right panel' must not run toggle-right-panel"
    );
}

#[test]
fn disappeared_explicit_selection_stays_inert_without_fallback() {
    let (s, conn) = connected_palette_state();
    let mut rt = runtime(s);
    let wanted_before = rt.state.shell.wanted;
    rt.update(super::open);
    settle(&mut rt);

    rt.state.command_palette.query_for_test("Right panel");
    settle(&mut rt);

    let entries = strings::with_locale("en", || visible_entries(&rt.state));
    let ses_idx = entries
        .iter()
        .position(|e| matches!(&e.id, EntryId::Session(t) if t.session_id() == "ses_beta_7001"))
        .expect("session row");
    for _ in 0..ses_idx {
        send_key(&mut rt, Key::Down, Mods::default());
    }
    assert!(rt.state.command_palette.selected_session_target().is_some());

    // Archive the selected session while toggle-right-panel still matches the query.
    conn.client
        .set_session_archived_flag("proj-beta", "ses_beta_7001", true);
    settle(&mut rt);

    let remaining = strings::with_locale("en", || visible_entries(&rt.state));
    assert!(
        remaining
            .iter()
            .any(|e| e.id == EntryId::Command("toggle-right-panel"))
    );
    assert_eq!(
        resolve_selection(&remaining, rt.state.command_palette.selected.as_ref()),
        None
    );

    let ticket = rt.state.notifications.navigation_ticket();
    send_key(&mut rt, Key::Enter, Mods::default());
    // Must stay inert: palette remains open, no fallback to toggle-right-panel, ticket unchanged.
    assert!(super::is_open(&rt.state));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-0");
    assert_eq!(rt.state.shell.wanted, wanted_before);
    assert_eq!(rt.state.notifications.navigation_ticket(), ticket);

    // ArrowDown recovers cleanly into the remaining list.
    send_key(&mut rt, Key::Down, Mods::default());
    assert_eq!(
        rt.state.command_palette.selected_command_id(),
        Some("toggle-right-panel")
    );
}

#[test]
fn pointer_click_preserves_draft_and_unsaved_file_and_confirmation_blocks_activation() {
    let (mut s, conn) = connected_palette_state();
    s.draft = TextEdit::new("keep my draft");
    let mut b = conn.clone();
    b.workspace = "proj-alpha".into();
    b.session = "ses_alpha_9001".into();
    let mut files = crate::files::Ui::new(b, "/project".into(), s.reads.clone(), s.wake.clone());
    files.activate(true);
    files.online(true);
    files.reader.open("/project".into(), "dirty.rs".into());
    files.document.fixture_mark_dirty("orig", "edited");
    s.files = Some(files);

    let mut rt = runtime(s);
    rt.update(super::open);
    settle(&mut rt);
    assert!(super::is_open(&rt.state));
    rt.state.command_palette.query_for_test("Deployment");
    settle(&mut rt);

    // Open a file discard confirmation while the palette is open -> row disables and Enter is inert.
    let scope = rt.state.files.as_ref().unwrap().document.scope();
    rt.state.files.as_mut().unwrap().refresh_document(scope);
    assert!(
        rt.state
            .files
            .as_ref()
            .unwrap()
            .document
            .confirmation()
            .is_some()
    );
    settle(&mut rt);

    let entries = strings::with_locale("en", || visible_entries(&rt.state));
    assert_eq!(entries.len(), 1);
    assert!(entries[0].disabled);

    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(super::is_open(&rt.state));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-0");

    // Dismiss confirmation (keep dirty edits), then click the session row to switch tabs.
    let confirm_id = rt
        .state
        .files
        .as_ref()
        .unwrap()
        .document
        .confirmation()
        .unwrap()
        .id;
    rt.state
        .files
        .as_mut()
        .unwrap()
        .confirm_document(confirm_id, false);
    settle(&mut rt);

    let row_key = entries[0].row_key();
    click(&mut rt, &row_key);
    assert!(!super::is_open(&rt.state));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-1");

    // Returning to tab-0 keeps both the composer draft and the unsaved file edits.
    rt.update(|s, tx| workspace::select(s, "tab-0", tx));
    assert_eq!(rt.state.draft.text, "keep my draft");
    assert!(
        rt.state
            .files
            .as_ref()
            .unwrap()
            .document
            .has_unsaved_edits()
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn reused_session_id_across_two_servers_disambiguates_and_revocation_hides_target() {
    use codenomad_client::settings::servers::{RemoteServerProfile, admit_profile};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let deny_remote = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let deny_flag = deny_remote.clone();
    let thread = std::thread::spawn(move || {
        let authority = "c".repeat(43);
        let home_meta = r#"{"serverId":"srv-home","apiContract":1,"serverVersion":"2.0.0-dev","localRequest":true,"serversUsable":true,"serversManageable":true,"capabilities":[]}"#;
        let remote_meta = r#"{"serverId":"srv-remote-2","apiContract":1,"serverVersion":"2.0.0-dev","capabilities":[]}"#;
        while !stop_flag.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("");
            let (status, extra, body) = if path.starts_with("/api/backends/") {
                if deny_flag.load(Ordering::SeqCst) {
                    ("401 Unauthorized", String::new(), r#"{"error":"revoked"}"#)
                } else {
                    (
                        "200 OK",
                        format!("X-CodeNomad-Backend-Authority: {authority}\r\n"),
                        remote_meta,
                    )
                }
            } else if path.starts_with("/api/meta") {
                ("200 OK", String::new(), home_meta)
            } else {
                ("200 OK", String::new(), "{}")
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });

    let base = format!("http://{addr}/");
    let home = Backend::unauthenticated(&base).unwrap();
    let profile = RemoteServerProfile {
        id: "srv-studio".into(),
        name: "Studio".into(),
        base_url: base.clone(),
        skip_tls_verify: false,
        tls_pin: None,
        ssh: None,
        extra: Default::default(),
    };
    let relayed = crate::platform::block_on(async {
        home.attest_server().await.expect("attest home");
        admit_profile(&home, &profile).await.expect("admit remote")
    });

    let mut s = init();
    fixture(&mut s);
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    settings::fixture_state(
        &mut s,
        serde_json::json!({ "remoteServers": [profile.clone()] }),
    );

    let proj_home = Project {
        id: "proj-home".into(),
        path: "/repo".into(),
        temporary: false,
    };
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(home.clone());
        l.server_id = Some("srv-home".into());
        l.version_meta = Some(crate::launcher::VersionMeta::fixture_local_servers());
        l.project = Some(proj_home.clone());
        l.sessions = vec![Session {
            id: "ses_shared_42".into(),
            title: "Deploy".into(),
        }];
    }
    s.phase = Phase::Ready;
    workspace::opened(&mut s, &proj_home);
    workspace::bound(
        &mut s,
        &Backend {
            workspace: proj_home.id.clone(),
            session: "ses_shared_42".into(),
            ..home.clone()
        },
    );

    let mut tx = Tx::default();
    workspace::new_tab(&mut s, &mut tx);
    let proj_remote = Project {
        id: "proj-remote".into(),
        path: "/repo".into(),
        temporary: false,
    };
    if let Some(l) = s.screen.launcher_mut() {
        crate::launcher::saved_server::activate(
            l,
            Some(crate::launcher::saved_server::Selection::fixture_connected(
                profile,
                relayed.clone(),
                "srv-remote-2".into(),
            )),
        );
        l.project = Some(proj_remote.clone());
        l.sessions = vec![Session {
            id: "ses_shared_42".into(),
            title: "Deploy".into(),
        }];
    }
    s.phase = Phase::Ready;
    workspace::opened(&mut s, &proj_remote);
    workspace::bound(
        &mut s,
        &Backend {
            workspace: proj_remote.id.clone(),
            session: "ses_shared_42".into(),
            ..relayed.clone()
        },
    );
    workspace::select(&mut s, "tab-0", &mut tx);

    let mut rt = runtime(s);
    rt.update(super::open);
    settle(&mut rt);
    rt.state.command_palette.query_for_test("ses_shared_42");
    settle(&mut rt);

    let entries = strings::with_locale("en", || visible_entries(&rt.state));
    assert_eq!(entries.len(), 2);
    assert_ne!(entries[0].row_key(), entries[1].row_key());
    let studio_idx = entries
        .iter()
        .position(|e| {
            e.description
                .as_deref()
                .is_some_and(|d| d.contains("Studio"))
        })
        .expect("Studio session row");
    assert!(
        entries[studio_idx]
            .description
            .as_deref()
            .is_some_and(|d| d.contains("ses_shared_42"))
    );

    // Select the Studio row and revoke remote attestation before Enter -> inert, no fallback to local tab.
    for _ in 0..studio_idx {
        send_key(&mut rt, Key::Down, Mods::default());
    }
    assert_eq!(
        rt.state
            .command_palette
            .selected_session_target()
            .map(workspace::SessionTarget::tab_key),
        Some("tab-1")
    );

    deny_remote.store(true, Ordering::SeqCst);
    assert!(crate::platform::block_on(relayed.attest_server()).is_err());
    settle(&mut rt);

    let after_revoke = strings::with_locale("en", || visible_entries(&rt.state));
    assert_eq!(after_revoke.len(), 1);
    assert_eq!(
        resolve_selection(&after_revoke, rt.state.command_palette.selected.as_ref()),
        None
    );

    let ticket = rt.state.notifications.navigation_ticket();
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(super::is_open(&rt.state));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-0");
    assert_eq!(rt.state.notifications.navigation_ticket(), ticket);

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = thread.join();
}
