use super::{
    commands,
    targets::{EntryId, Group, MAX_SESSION_RESULTS, resolve_selection, visible_entries},
    tests::{click, runtime, search_active_descendant, send_key, settle},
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
    s.show_chat();
    workspace::select(&mut s, "tab-0", &mut tx);
    (s, conn)
}

#[test]
fn empty_query_keeps_commands_only_and_non_empty_query_adds_localized_sessions_group() {
    let (mut s, _) = connected_palette_state();
    strings::with_locale("en", || {
        s.command_palette.query_for_test("");
        let empty_entries = visible_entries(&s);
        let mut expected_commands = commands::collect(&s);
        expected_commands.sort_by_key(|item| item.category);
        assert!(
            empty_entries
                .iter()
                .all(|item| matches!(item.id, EntryId::Command(_)))
        );
        assert_eq!(
            empty_entries
                .iter()
                .filter_map(|item| item.command_id())
                .collect::<Vec<_>>(),
            expected_commands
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
            EntryId::Command(_) | EntryId::File(_) => panic!("expected session target"),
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

    rt.paste("Right panel");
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

    rt.paste("Right panel");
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
        resolve_selection(&remaining, &rt.state.command_palette.selected),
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
    rt.paste("Deployment");
    settle(&mut rt);

    // Open a file discard confirmation while the palette is open -> row disables and Enter is inert.
    rt.update(|s, _| {
        let files = s.files.as_mut().unwrap();
        let scope = files.document.scope();
        files.refresh_document(scope);
    });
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
    rt.update(|s, _| {
        s.files
            .as_mut()
            .unwrap()
            .confirm_document(confirm_id, false);
    });
    settle(&mut rt);
    assert!(
        strings::with_locale("en", || visible_entries(&rt.state))
            .first()
            .is_some_and(|entry| !entry.disabled)
    );

    let row_key = entries[0].row_key();
    click(&mut rt, &row_key);
    assert!(!super::is_open(&rt.state));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-1");

    // Returning to tab-0 keeps both the composer draft and the unsaved file edits.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            assert!(l.pending);
            l.clear_pending_for_test();
        }
        workspace::select(s, "tab-0", tx);
    });
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-0");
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
    s.show_chat();
    workspace::select(&mut s, "tab-0", &mut tx);

    let mut rt = runtime(s);
    rt.update(super::open);
    settle(&mut rt);
    rt.paste("ses_shared_42");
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
        resolve_selection(&after_revoke, &rt.state.command_palette.selected),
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

#[test]
fn session_results_cap_at_100_preserve_exact_matches_ties_and_all_commands() {
    let (mut s, conn) = connected_palette_state();
    // Populate 65 matching sessions on tab-0 and 65 on tab-1 (130 total), with an exact match last.
    if let Some(l) = s.screen.launcher_mut() {
        l.sessions = (0..65)
            .map(|i| Session {
                id: format!("ses_cap_a_{i:03}"),
                title: format!("Settings Sync A{i:03}"),
            })
            .collect();
    }
    let mut tx = Tx::default();
    workspace::select(&mut s, "tab-1", &mut tx);
    if let Some(l) = s.screen.launcher_mut() {
        let mut rows: Vec<Session> = (0..64)
            .map(|i| Session {
                id: format!("ses_cap_b_{i:03}"),
                title: format!("Settings Sync B{i:03}"),
            })
            .collect();
        rows.push(Session {
            id: "ses_cap_exact_last".into(),
            title: "Settings".into(),
        });
        l.sessions = rows;
    }
    let _ = conn;
    workspace::select(&mut s, "tab-0", &mut tx);

    strings::with_locale("en", || {
        s.command_palette.query_for_test("Settings");
        let entries = visible_entries(&s);
        let session_rows: Vec<_> = entries
            .iter()
            .filter(|e| e.group == Group::Sessions)
            .collect();
        let command_rows: Vec<_> = entries
            .iter()
            .filter(|e| matches!(e.id, EntryId::Command(_)))
            .collect();

        assert_eq!(session_rows.len(), MAX_SESSION_RESULTS);
        // Exact match from the very end of tab-1 ranks #1 in Sessions despite 129 earlier matches.
        assert!(matches!(
            &session_rows[0].id,
            EntryId::Session(t) if t.tab_key() == "tab-1" && t.session_id() == "ses_cap_exact_last"
        ));
        // Equal-rank prefix matches preserve canonical order (active tab-0 before tab-1).
        assert!(matches!(
            &session_rows[1].id,
            EntryId::Session(t) if t.tab_key() == "tab-0" && t.session_id() == "ses_cap_a_000"
        ));
        assert!(matches!(
            &session_rows[65].id,
            EntryId::Session(t) if t.tab_key() == "tab-0" && t.session_id() == "ses_cap_a_064"
        ));
        assert!(matches!(
            &session_rows[66].id,
            EntryId::Session(t) if t.tab_key() == "tab-1" && t.session_id() == "ses_cap_b_000"
        ));
        // Commands are never truncated by the session cap.
        assert!(
            command_rows
                .iter()
                .any(|c| c.command_id() == Some("open-settings"))
        );
        assert!(
            command_rows
                .iter()
                .any(|c| c.command_id() == Some("open-notification-settings"))
        );
    });
}

#[test]
fn homonym_sessions_append_id_while_unique_sessions_omit_id() {
    let (mut s, _) = connected_palette_state();
    if let Some(l) = s.screen.launcher_mut() {
        l.sessions = vec![
            Session {
                id: "ses_hom_01".into(),
                title: "Audit Review".into(),
            },
            Session {
                id: "ses_hom_02".into(),
                title: "Audit Review".into(),
            },
            Session {
                id: "ses_unique_03".into(),
                title: "Audit Unique".into(),
            },
        ];
    }
    strings::with_locale("en", || {
        s.command_palette.query_for_test("Audit");
        let entries = visible_entries(&s);
        assert_eq!(entries.len(), 3);
        let hom1 = entries
            .iter()
            .find(|e| matches!(&e.id, EntryId::Session(t) if t.session_id() == "ses_hom_01"))
            .unwrap();
        let hom2 = entries
            .iter()
            .find(|e| matches!(&e.id, EntryId::Session(t) if t.session_id() == "ses_hom_02"))
            .unwrap();
        let uniq = entries
            .iter()
            .find(|e| matches!(&e.id, EntryId::Session(t) if t.session_id() == "ses_unique_03"))
            .unwrap();
        assert_eq!(hom1.description.as_deref(), Some("alpha · ses_hom_01"));
        assert_eq!(hom2.description.as_deref(), Some("alpha · ses_hom_02"));
        assert_eq!(uniq.description.as_deref(), Some("alpha"));
    });
}

#[test]
fn async_changes_under_pinned_default_selection_never_redirect_enter() {
    let (mut s, conn) = connected_palette_state();
    if let Some(l) = s.screen.launcher_mut() {
        l.sessions = vec![
            Session {
                id: "ses_alpha_9001".into(),
                title: "Deploy Alpha".into(),
            },
            Session {
                id: "ses_alpha_9002".into(),
                title: "Deploy Gamma".into(),
            },
        ];
    }
    let mut rt = runtime(s);
    rt.update(super::open);
    settle(&mut rt);

    // 1. Typing pins default selection to the top visible match without arrow navigation.
    rt.paste("Deploy");
    settle(&mut rt);
    assert_eq!(
        rt.state
            .command_palette
            .selected_session_target()
            .map(workspace::SessionTarget::session_id),
        Some("ses_alpha_9001")
    );

    // Archiving the pinned default match while other "Deploy" rows remain keeps Enter inert.
    conn.client
        .set_session_archived_flag("proj-alpha", "ses_alpha_9001", true);
    settle(&mut rt);
    let ticket = rt.state.notifications.navigation_ticket();
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(super::is_open(&rt.state));
    assert_eq!(rt.state.notifications.navigation_ticket(), ticket);

    // 2. Unarchive and re-type: pinning ses_alpha_9001 then inserting an exact "Deploy" match
    //    above it must keep Enter pinned to ses_alpha_9001 rather than hijacking to the new row.
    conn.client
        .set_session_archived_flag("proj-alpha", "ses_alpha_9001", false);
    rt.update(super::close);
    rt.update(super::open);
    settle(&mut rt);
    rt.paste("Deploy");
    settle(&mut rt);
    assert_eq!(
        rt.state
            .command_palette
            .selected_session_target()
            .map(workspace::SessionTarget::session_id),
        Some("ses_alpha_9001")
    );
    if let Some(l) = rt.state.screen.launcher_mut() {
        l.sessions.push(Session {
            id: "ses_alpha_exact".into(),
            title: "Deploy".into(),
        });
    }
    settle(&mut rt);
    let entries = strings::with_locale("en", || visible_entries(&rt.state));
    assert!(matches!(
        &entries[0].id,
        EntryId::Session(t) if t.session_id() == "ses_alpha_exact"
    ));
    let pinned_idx = resolve_selection(&entries, &rt.state.command_palette.selected);
    assert!(pinned_idx.is_some_and(|i| matches!(
        &entries[i].id,
        EntryId::Session(t) if t.session_id() == "ses_alpha_9001"
    )));

    // 3. An empty search result stays inert if an async session arrives matching the query.
    rt.update(super::close);
    rt.update(super::open);
    settle(&mut rt);
    rt.paste("AsyncArrival");
    settle(&mut rt);
    assert_eq!(search_active_descendant(&rt), None);
    if let Some(l) = rt.state.screen.launcher_mut() {
        l.sessions.push(Session {
            id: "ses_async_01".into(),
            title: "AsyncArrival".into(),
        });
    }
    settle(&mut rt);
    let ticket_empty = rt.state.notifications.navigation_ticket();
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(super::is_open(&rt.state));
    assert_eq!(rt.state.notifications.navigation_ticket(), ticket_empty);
}

#[test]
fn duplicate_child_row_emits_once_so_keyboard_navigation_never_stalls() {
    use codenomad_client::http::ChildSession;

    let (mut s, conn) = connected_palette_state();
    conn.client.record_session_children(
        "proj-alpha",
        vec![ChildSession {
            id: "ses_alpha_child_dup".into(),
            title: "Dup Thread Child".into(),
            parent_id: "ses_alpha_9001".into(),
            updated: 50,
        }],
    );
    if let Some(l) = s.screen.launcher_mut() {
        l.sessions = vec![
            Session {
                id: "ses_alpha_9001".into(),
                title: "Dup Thread Root".into(),
            },
            // Child also appears in sessions list; must still emit once.
            Session {
                id: "ses_alpha_child_dup".into(),
                title: "Dup Thread Child".into(),
            },
        ];
    }

    let mut rt = runtime(s);
    rt.update(super::open);
    settle(&mut rt);
    rt.paste("Dup Thread");
    settle(&mut rt);

    let entries = strings::with_locale("en", || visible_entries(&rt.state));
    assert_eq!(entries.len(), 2);
    let first_sid = rt
        .state
        .command_palette
        .selected_session_target()
        .map(|t| t.session_id().to_owned())
        .expect("first session pinned");
    send_key(&mut rt, Key::Down, Mods::default());
    let second_sid = rt
        .state
        .command_palette
        .selected_session_target()
        .map(|t| t.session_id().to_owned())
        .expect("second session selected");
    assert_ne!(first_sid, second_sid);
    send_key(&mut rt, Key::Down, Mods::default());
    let wrapped_sid = rt
        .state
        .command_palette
        .selected_session_target()
        .map(|t| t.session_id().to_owned())
        .expect("wrapped to first session");
    assert_eq!(wrapped_sid, first_sid);
}
