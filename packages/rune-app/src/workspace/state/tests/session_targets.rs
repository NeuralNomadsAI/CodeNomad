use super::super::drafts::unconfirmed_drafts_full;
use super::*;
use crate::catalog::Session;
use codenomad_client::http::ChildSession;
use std::collections::HashSet;

fn collect_targets(
    s: &State,
) -> Vec<(String, String, String, Option<String>, bool, SessionTarget)> {
    let mut out = Vec::new();
    visit_loaded_session_targets(s, |c| {
        out.push((
            c.session_id.to_owned(),
            c.title.to_owned(),
            c.project_label.to_owned(),
            c.server_label.map(str::to_owned),
            c.can_open,
            c.target(),
        ));
    });
    out
}

fn setup_connected_tab(
    s: &mut State,
    conn: &Backend,
    project: Project,
    sessions: Vec<Session>,
    active_sid: &str,
) {
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(conn.clone());
        l.project = Some(project.clone());
        l.sessions = sessions;
    }
    s.phase = Phase::Ready;
    opened(s, &project);
    let mut b = conn.clone();
    b.workspace = project.id.clone();
    b.session = active_sid.into();
    bound(s, &b);
    s.show_chat();
}

fn two_tab_state() -> (State, Backend) {
    let mut s = draft_state();
    let conn = s.screen.launcher().unwrap().connection.clone().unwrap();
    setup_connected_tab(
        &mut s,
        &conn,
        Project {
            id: "proj-a".into(),
            path: "/repo-a".into(),
            temporary: false,
        },
        vec![
            Session {
                id: "ses_alpha_01".into(),
                title: "Alpha Root".into(),
            },
            Session {
                id: "ses_alpha_02".into(),
                title: "Alpha Second".into(),
            },
        ],
        "ses_alpha_01",
    );
    let mut tx = Tx::default();
    new_tab(&mut s, &mut tx);
    setup_connected_tab(
        &mut s,
        &conn,
        Project {
            id: "proj-b".into(),
            path: "/repo-b".into(),
            temporary: false,
        },
        vec![Session {
            id: "ses_beta_01".into(),
            title: "Beta Root".into(),
        }],
        "ses_beta_01",
    );
    select(&mut s, "tab-0", &mut tx);
    (s, conn)
}

fn dirty_files_ui(
    s: &State,
    conn: &Backend,
    workspace_id: &str,
    session_id: &str,
) -> crate::files::Ui {
    let mut b = conn.clone();
    b.workspace = workspace_id.into();
    b.session = session_id.into();
    let mut ui = crate::files::Ui::new(b, "/project".into(), s.reads.clone(), s.wake.clone());
    ui.activate(true);
    ui.online(true);
    ui.reader.open("/project".into(), "dirty.rs".into());
    ui.document.fixture_mark_dirty("original", "edited");
    ui
}

#[test]
fn collects_active_and_inactive_loaded_sessions_and_excludes_inadmissible_entries() {
    let (mut s, conn) = two_tab_state();
    let proj_a = Project {
        id: "proj-a".into(),
        path: "/repo-a".into(),
        temporary: false,
    };

    // Add child, archived root + child, internal schedule, local draft, and pending-deleted rows.
    conn.client.record_session_children(
        &proj_a.id,
        vec![
            ChildSession {
                id: "ses_alpha_child_01".into(),
                title: "Alpha Child".into(),
                parent_id: "ses_alpha_01".into(),
                updated: 10,
            },
            ChildSession {
                id: "ses_archived_child_01".into(),
                title: "Archived Child".into(),
                parent_id: "ses_archived_01".into(),
                updated: 11,
            },
        ],
    );
    conn.client
        .set_session_archived_flag(&proj_a.id, "ses_archived_01", true);

    if let Some(l) = s.screen.launcher_mut() {
        l.sessions.push(Session {
            id: "ses_archived_01".into(),
            title: "Archived Root".into(),
        });
        l.sessions.push(Session {
            id: "ses_cn_schedule_99".into(),
            title: "Internal Schedule".into(),
        });
        l.sessions.push(Session {
            id: crate::workspace::NO_SESSION_DRAFT_ID.into(),
            title: "Local Draft".into(),
        });
        l.sessions.push(Session {
            id: format!(
                "{}01234567-89ab-cdef-0123-456789abcdef",
                crate::workspace::RECOVERED_DRAFT_PREFIX
            ),
            title: "Recovered Local Draft".into(),
        });
        l.sessions.push(Session {
            id: "ses_deleting_01".into(),
            title: "Deleting Session".into(),
        });
    }
    s.workspace.as_mut().unwrap().entries[0]
        .pending_deleted
        .insert("ses_deleting_01".into());

    // Append blank, unrestored (cache = None), background_only, and stopped inactive tabs.
    let ui = s.workspace.as_mut().unwrap();
    ui.entries.push(entry("tab-blank".into(), Tab::Blank));

    let mut unrestored = entry(
        "tab-unrestored".into(),
        Tab::Workspace(workspace("ses_u", "")),
    );
    unrestored.project = Some(Project {
        id: "proj-u".into(),
        path: "/fixture".into(),
        temporary: false,
    });
    unrestored.binding = Some(conn.clone());
    unrestored.sessions.push(Session {
        id: "ses_u".into(),
        title: "Unrestored".into(),
    });
    ui.entries.push(unrestored);

    let mut bg = entry("tab-bg".into(), Tab::Workspace(workspace("ses_bg", "")));
    bg.project = Some(Project {
        id: "proj-bg".into(),
        path: "/fixture".into(),
        temporary: false,
    });
    bg.binding = Some(conn.clone());
    bg.background_only = true;
    let mut bg_state = init();
    bg.cache = Some(Cache::take(&mut bg_state));
    bg.sessions.push(Session {
        id: "ses_bg".into(),
        title: "Background".into(),
    });
    ui.entries.push(bg);

    let mut stopped_state = init();
    let mut stopped_files = crate::files::Ui::new(
        Backend {
            workspace: "proj-stop".into(),
            session: "ses_stop".into(),
            ..conn.clone()
        },
        "/fixture".into(),
        stopped_state.reads.clone(),
        stopped_state.wake.clone(),
    );
    stopped_files.stopped = true;
    stopped_state.files = Some(stopped_files);
    let mut stopped = entry(
        "tab-stopped".into(),
        Tab::Workspace(workspace("ses_stop", "")),
    );
    stopped.project = Some(Project {
        id: "proj-stop".into(),
        path: "/fixture".into(),
        temporary: false,
    });
    stopped.binding = Some(conn.clone());
    stopped.cache = Some(Cache::take(&mut stopped_state));
    stopped.sessions.push(Session {
        id: "ses_stop".into(),
        title: "Stopped".into(),
    });
    ui.entries.push(stopped);

    let found = collect_targets(&s);
    let ids: Vec<&str> = found.iter().map(|(id, ..)| id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "ses_alpha_01",
            "ses_alpha_child_01",
            "ses_alpha_02",
            "ses_beta_01",
        ]
    );
    assert!(found.iter().all(|(_, _, _, _, can_open, _)| *can_open));
}

#[test]
fn placement_excludes_nested_open_tab_and_unowned_directories() {
    let mut s = draft_state();
    let conn = s.screen.launcher().unwrap().connection.clone().unwrap();
    let parent_project = Project {
        id: "proj-parent".into(),
        path: "/repo".into(),
        temporary: false,
    };
    let sub_project = Project {
        id: "proj-sub".into(),
        path: "/repo/sub".into(),
        temporary: false,
    };
    conn.client.record_session_meta(
        &parent_project.id,
        vec![
            ("ses_root_ok".into(), "/repo".into(), 10),
            ("ses_nested_sub".into(), "/repo/sub".into(), 11),
            ("ses_foreign".into(), "/elsewhere".into(), 12),
            ("ses_parent_via_child".into(), "/elsewhere".into(), 13),
            ("ses_child_in_repo".into(), "/repo".into(), 14),
        ],
    );
    conn.client.record_session_children(
        &parent_project.id,
        vec![ChildSession {
            id: "ses_child_in_repo".into(),
            title: "Owned Child".into(),
            parent_id: "ses_parent_via_child".into(),
            updated: 14,
        }],
    );
    conn.client.record_session_meta(
        &sub_project.id,
        vec![("ses_sub_ok".into(), "/repo/sub".into(), 20)],
    );

    setup_connected_tab(
        &mut s,
        &conn,
        parent_project.clone(),
        vec![
            Session {
                id: "ses_root_ok".into(),
                title: "Root Ok".into(),
            },
            Session {
                id: "ses_nested_sub".into(),
                title: "Nested Sub".into(),
            },
            Session {
                id: "ses_foreign".into(),
                title: "Foreign".into(),
            },
            Session {
                id: "ses_parent_via_child".into(),
                title: "Parent Via Child".into(),
            },
        ],
        "ses_root_ok",
    );
    let mut tx = Tx::default();
    new_tab(&mut s, &mut tx);
    setup_connected_tab(
        &mut s,
        &conn,
        sub_project.clone(),
        vec![Session {
            id: "ses_sub_ok".into(),
            title: "Sub Ok".into(),
        }],
        "ses_sub_ok",
    );
    select(&mut s, "tab-0", &mut tx);

    let ui = s.workspace.as_mut().unwrap();
    ui.entries[0].owned_directories = Some((
        parent_project.id.clone(),
        HashSet::from([catalogue::families::exact_key("/repo").unwrap()]),
    ));
    ui.entries[1].owned_directories = Some((
        sub_project.id.clone(),
        HashSet::from([catalogue::families::exact_key("/repo/sub").unwrap()]),
    ));

    let found = collect_targets(&s);
    let pairs: Vec<(&str, &str)> = found
        .iter()
        .map(|(id, _, _, _, _, target)| (target.tab_key(), id.as_str()))
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("tab-0", "ses_root_ok"),
            ("tab-0", "ses_parent_via_child"),
            ("tab-0", "ses_child_in_repo"),
            ("tab-1", "ses_sub_ok"),
        ]
    );
}

#[test]
fn a_move_can_use_a_listed_checkout_but_not_an_ancestor_or_an_old_listing() {
    let (mut s, conn) = two_tab_state();
    let target = |s: &State, id, dir| {
        s.workspace
            .as_ref()
            .unwrap()
            .moved_session_backend(s, &conn, id, Some(dir))
            .map(|b| b.workspace)
    };
    let other = Some("proj-b".to_owned());
    assert_eq!(target(&s, "ses_new", "/repo-b"), other);
    assert_eq!(target(&s, "ses_new", "/repo-b/separate"), None);
    conn.client
        .record_session_meta("proj-b", [("ses_beta_01".into(), "/repo-b".into(), 10)]);
    assert_eq!(target(&s, "ses_beta_01", "/checkout"), None);
    conn.client
        .record_session_meta("proj-b", [("ses_beta_01".into(), "/checkout".into(), 11)]);
    assert_eq!(target(&s, "ses_beta_01", "/checkout"), other);
    let dirs = HashSet::from([catalogue::families::exact_key("/checkout").unwrap()]);
    s.workspace.as_mut().unwrap().entries[1].owned_directories = Some(("proj-b".into(), dirs));
    assert_eq!(target(&s, "ses_new", "/checkout"), other);
    let another = Backend::unauthenticated("http://127.0.0.1:8081/").unwrap();
    assert!(
        s.workspace
            .as_ref()
            .unwrap()
            .moved_session_backend(&s, &another, "ses_new", Some("/checkout"))
            .is_none()
    );
}

#[test]
fn both_move_orders_keep_the_tab_that_can_refresh_the_checkout() {
    use codenomad_client::stream::{SessionActivityHint, SessionActivityKind};
    let (mut s, _) = two_tab_state();
    let l = s.screen.launcher_mut().unwrap();
    for order in [["proj-a", "proj-b"], ["proj-b", "proj-a"]] {
        l.move_destination = None;
        l.moved_session = None;
        for workspace in order {
            l.note_move(&SessionActivityHint {
                workspace: workspace.into(),
                session: "ses_alpha_01".into(),
                kind: SessionActivityKind::Moved,
                directory: Some("/checkout".into()),
                observed: 1,
                updated: None,
            });
        }
        l.moved_session = Some("ses_alpha_01".into());
        assert_eq!(l.moved_hint(), Some(("proj-b", "/checkout")));
        l.moved_session = Some("ses_alpha_02".into());
        assert_eq!(l.moved_hint(), None);
    }
}

#[test]
fn duplicate_occurrences_preserve_tab_identity_drafts_unsaved_files_and_ticket() {
    let mut s = draft_state();
    let conn = s.screen.launcher().unwrap().connection.clone().unwrap();
    setup_connected_tab(
        &mut s,
        &conn,
        Project {
            id: "proj-occ-0".into(),
            path: "/fixture".into(),
            temporary: false,
        },
        vec![Session {
            id: "ses_dup_01".into(),
            title: "Same Session".into(),
        }],
        "ses_dup_01",
    );
    let mut tx = Tx::default();
    new_tab(&mut s, &mut tx);
    setup_connected_tab(
        &mut s,
        &conn,
        Project {
            id: "proj-occ-1".into(),
            path: "/fixture".into(),
            temporary: false,
        },
        vec![Session {
            id: "ses_dup_01".into(),
            title: "Same Session".into(),
        }],
        "ses_dup_01",
    );
    select(&mut s, "tab-0", &mut tx);

    let ui = s.workspace.as_ref().unwrap();
    for destination in [None, Some("/other")] {
        assert!(
            ui.moved_session_backend(&s, &conn, "ses_dup_01", destination)
                .is_none()
        );
    }

    // Put a composer draft and an unsaved file editor on tab-0.
    s.draft = TextEdit::new("unsent draft on tab-0");
    s.files = Some(dirty_files_ui(&s, &conn, "proj-occ-0", "ses_dup_01"));

    let found = collect_targets(&s);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].2, "fixture #1");
    assert_eq!(found[1].2, "fixture #2");
    assert_ne!(found[0].5, found[1].5);

    // Re-revealing the already-active session keeps the dirty file open.
    let tab0_target = found[0].5.clone();
    let ticket_before = s.notifications.navigation_ticket();
    assert!(open_session_target(&mut s, &tab0_target, &mut tx));
    assert_ne!(s.notifications.navigation_ticket(), ticket_before);
    assert!(s.files.as_ref().unwrap().has_preview());
    assert!(s.files.as_ref().unwrap().document.has_unsaved_edits());

    // Navigating to tab-1's occurrence of ses_dup_01 routes to tab-1 and preserves tab-0 draft + dirty file.
    let tab1_target = found[1].5.clone();
    let ticket_mid = s.notifications.navigation_ticket();
    assert!(open_session_target(&mut s, &tab1_target, &mut tx));
    assert_ne!(s.notifications.navigation_ticket(), ticket_mid);
    assert_eq!(s.workspace.as_ref().unwrap().active_key(), "tab-1");

    // Switching back to tab-0 restores the draft and unsaved file intact.
    select(&mut s, "tab-0", &mut tx);
    assert_eq!(s.workspace.as_ref().unwrap().active_key(), "tab-0");
    assert_eq!(s.draft.text, "unsent draft on tab-0");
    assert!(s.files.as_ref().unwrap().document.has_unsaved_edits());

    // Filling MAX_DRAFTS real unconfirmed live_drafts locks blocks changing sessions on tab-0.
    let mut lock_backend = conn.clone();
    lock_backend.workspace = "proj-occ-0".into();
    for i in 0..crate::workspace::MAX_DRAFTS {
        lock_backend.session = format!("ses_lock_{i}");
        let _ = bound(&mut s, &lock_backend);
        s.draft = TextEdit::new("");
        s.composer
            .restore_unconfirmed(crate::composer::UnconfirmedPrompt::locked(format!(
                "msg_lock_{i}"
            )));
        capture(&mut s);
    }
    lock_backend.session = "ses_dup_01".into();
    let _ = bound(&mut s, &lock_backend);
    s.draft = TextEdit::new("unsent draft on tab-0");
    s.composer
        .restore_unconfirmed(crate::composer::UnconfirmedPrompt::locked(
            "msg_lock_active".into(),
        ));
    assert!(unconfirmed_drafts_full(&s));
    if let Some(l) = s.screen.launcher_mut() {
        l.sessions.push(Session {
            id: "ses_other_target".into(),
            title: "Other".into(),
        });
    }
    let after_full = collect_targets(&s);
    let active_row = after_full
        .iter()
        .find(|(id, _, _, _, _, t)| id == "ses_dup_01" && t.tab_key() == "tab-0")
        .unwrap();
    let blocked_row = after_full
        .iter()
        .find(|(id, ..)| id == "ses_other_target")
        .unwrap();
    assert!(active_row.4);
    assert!(!blocked_row.4);
    assert!(!open_session_target(&mut s, &blocked_row.5, &mut tx));
}

#[test]
fn revalidates_at_activation_and_blocks_on_auth_or_file_confirmation() {
    let (mut s, conn) = two_tab_state();
    let found = collect_targets(&s);
    let beta_target = found
        .iter()
        .find(|(id, ..)| id == "ses_beta_01")
        .unwrap()
        .5
        .clone();
    assert!(can_open_session_target(&s, &beta_target));

    // Open a file discard confirmation on tab-0 -> blocks navigation and keeps ticket intact.
    let mut files = dirty_files_ui(&s, &conn, "proj-a", "ses_alpha_01");
    let scope = files.document.scope();
    files.refresh_document(scope);
    assert!(files.document.confirmation().is_some());
    s.files = Some(files);

    let mut tx = Tx::default();
    let ticket = s.notifications.navigation_ticket();
    assert!(!can_open_session_target(&s, &beta_target));
    assert!(!open_session_target(&mut s, &beta_target, &mut tx));
    assert_eq!(s.notifications.navigation_ticket(), ticket);
    assert_eq!(s.workspace.as_ref().unwrap().active_key(), "tab-0");
    s.files = None;

    // Auth required blocks both enumeration and previously captured targets.
    s.screen.launcher_mut().unwrap().authentication_required = true;
    assert!(collect_targets(&s).is_empty());
    assert!(!open_session_target(&mut s, &beta_target, &mut tx));
    assert_eq!(s.notifications.navigation_ticket(), ticket);
    s.screen.launcher_mut().unwrap().authentication_required = false;

    // Archiving the target after capture refuses activation without advancing navigation_ticket.
    conn.client
        .set_session_archived_flag("proj-b", "ses_beta_01", true);
    assert!(!can_open_session_target(&s, &beta_target));
    assert!(!open_session_target(&mut s, &beta_target, &mut tx));
    assert_eq!(s.notifications.navigation_ticket(), ticket);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn distinct_servers_isolate_reused_session_ids_and_revoked_attestation() {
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
        let authority = "b".repeat(43);
        let home_meta = r#"{"serverId":"srv-home","apiContract":1,"serverVersion":"2.0.0-dev","localRequest":true,"serversUsable":true,"serversManageable":true,"capabilities":[]}"#;
        let remote_meta = r#"{"serverId":"srv-remote-1","apiContract":1,"serverVersion":"2.0.0-dev","capabilities":[]}"#;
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
    let mut ui = Ui::new();
    ui.ready = true;
    let mut l = crate::launcher::Launcher::fixture();
    l.connection = Some(home.clone());
    l.server_id = Some("srv-home".into());
    l.version_meta = Some(crate::launcher::VersionMeta::fixture_local_servers());
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(l)),
    };
    s.workspace = Some(ui);
    crate::settings::fixture_state(
        &mut s,
        serde_json::json!({ "remoteServers": [profile.clone()] }),
    );

    setup_connected_tab(
        &mut s,
        &home,
        Project {
            id: "proj-home".into(),
            path: "/repo".into(),
            temporary: false,
        },
        vec![Session {
            id: "ses_shared_01".into(),
            title: "Shared Home".into(),
        }],
        "ses_shared_01",
    );

    let mut tx = Tx::default();
    new_tab(&mut s, &mut tx);
    {
        let l = s.screen.launcher_mut().unwrap();
        crate::launcher::saved_server::activate(
            l,
            Some(crate::launcher::saved_server::Selection::fixture_connected(
                profile,
                relayed.clone(),
                "srv-remote-1".into(),
            )),
        );
    }
    setup_connected_tab(
        &mut s,
        &relayed,
        Project {
            id: "proj-remote".into(),
            path: "/repo".into(),
            temporary: false,
        },
        vec![Session {
            id: "ses_shared_01".into(),
            title: "Shared Studio".into(),
        }],
        "ses_shared_01",
    );
    select(&mut s, "tab-0", &mut tx);

    let found = collect_targets(&s);
    assert_eq!(found.len(), 2);
    let home_row = found
        .iter()
        .find(|(_, _, _, srv, ..)| srv.is_none())
        .unwrap();
    let remote_row = found
        .iter()
        .find(|(_, _, _, srv, ..)| srv.as_deref() == Some("Studio"))
        .unwrap();
    assert_eq!(home_row.0, "ses_shared_01");
    assert_eq!(remote_row.0, "ses_shared_01");
    assert_ne!(home_row.5, remote_row.5);

    // Activating the Studio target switches to tab-1, not tab-0.
    let remote_target = remote_row.5.clone();
    assert!(open_session_target(&mut s, &remote_target, &mut tx));
    assert_eq!(s.workspace.as_ref().unwrap().active_key(), "tab-1");
    select(&mut s, "tab-0", &mut tx);
    assert_eq!(s.workspace.as_ref().unwrap().active_key(), "tab-0");

    // Disabling multiBackend hides the remote server's sessions and refuses its target.
    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": false } }),
    );
    assert_eq!(collect_targets(&s).len(), 1);
    assert!(!open_session_target(&mut s, &remote_target, &mut tx));

    // Re-enabling multiBackend restores it, then revoking remote attestation removes and blocks it.
    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({ "settings": { "multiBackend": true } }),
    );
    assert_eq!(collect_targets(&s).len(), 2);

    deny_remote.store(true, Ordering::SeqCst);
    assert!(crate::platform::block_on(relayed.attest_server()).is_err());
    assert!(relayed.client.attestation_revoked());
    assert_eq!(collect_targets(&s).len(), 1);
    assert!(!open_session_target(&mut s, &remote_target, &mut tx));

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = thread.join();
}

#[test]
fn deduplicates_child_listed_as_root_and_refuses_orphaned_or_blocked_ancestors() {
    let mut s = draft_state();
    let conn = s.screen.launcher().unwrap().connection.clone().unwrap();
    let parent_project = Project {
        id: "proj-parent".into(),
        path: "/repo".into(),
        temporary: false,
    };
    let sub_project = Project {
        id: "proj-sub".into(),
        path: "/repo/sub".into(),
        temporary: false,
    };

    conn.client.record_session_meta(
        &parent_project.id,
        vec![
            ("ses_root_ok".into(), "/repo".into(), 10),
            ("ses_child_dup".into(), "/repo".into(), 11),
            ("ses_nested_root".into(), "/repo/sub".into(), 12),
            ("ses_nested_child".into(), "/repo".into(), 13),
            ("ses_foreign_root".into(), "/elsewhere".into(), 14),
            ("ses_foreign_child".into(), "/elsewhere".into(), 15),
            ("ses_archived_parent".into(), "/repo".into(), 16),
            ("ses_child_of_archived".into(), "/repo".into(), 17),
            ("ses_deleting_parent".into(), "/repo".into(), 18),
            ("ses_child_of_deleting".into(), "/repo".into(), 19),
            ("ses_child_of_schedule".into(), "/repo".into(), 20),
            ("ses_child_of_missing_root".into(), "/repo".into(), 21),
        ],
    );
    conn.client.record_session_children(
        &parent_project.id,
        vec![
            ChildSession {
                id: "ses_child_dup".into(),
                title: "Duplicate Child".into(),
                parent_id: "ses_root_ok".into(),
                updated: 11,
            },
            ChildSession {
                id: "ses_nested_child".into(),
                title: "Child Of Nested Root".into(),
                parent_id: "ses_nested_root".into(),
                updated: 13,
            },
            ChildSession {
                id: "ses_foreign_child".into(),
                title: "Child Of Foreign Root".into(),
                parent_id: "ses_foreign_root".into(),
                updated: 15,
            },
            ChildSession {
                id: "ses_child_of_archived".into(),
                title: "Child Of Archived".into(),
                parent_id: "ses_archived_parent".into(),
                updated: 17,
            },
            ChildSession {
                id: "ses_child_of_deleting".into(),
                title: "Child Of Deleting".into(),
                parent_id: "ses_deleting_parent".into(),
                updated: 19,
            },
            ChildSession {
                id: "ses_child_of_schedule".into(),
                title: "Child Of Schedule".into(),
                parent_id: "ses_cn_schedule_77".into(),
                updated: 20,
            },
            ChildSession {
                id: "ses_child_of_missing_root".into(),
                title: "Child Of Missing Root".into(),
                parent_id: "ses_unloaded_root".into(),
                updated: 21,
            },
        ],
    );
    conn.client
        .set_session_archived_flag(&parent_project.id, "ses_archived_parent", true);

    setup_connected_tab(
        &mut s,
        &conn,
        parent_project.clone(),
        vec![
            // Listed BEFORE its root to verify parent detection and single emission.
            Session {
                id: "ses_child_dup".into(),
                title: "Duplicate Child".into(),
            },
            Session {
                id: "ses_root_ok".into(),
                title: "Root Ok".into(),
            },
            Session {
                id: "ses_nested_root".into(),
                title: "Nested Root".into(),
            },
            Session {
                id: "ses_foreign_root".into(),
                title: "Foreign Root".into(),
            },
            Session {
                id: "ses_archived_parent".into(),
                title: "Archived Parent".into(),
            },
            Session {
                id: "ses_deleting_parent".into(),
                title: "Deleting Parent".into(),
            },
        ],
        "ses_root_ok",
    );
    if let Some(l) = s.screen.launcher_mut() {
        l.linked.rows = vec![
            // Preserved child rows that must either deduplicate or be refused.
            Session {
                id: "ses_child_dup".into(),
                title: "Duplicate Child".into(),
            },
            Session {
                id: "ses_nested_child".into(),
                title: "Child Of Nested Root".into(),
            },
            Session {
                id: "ses_child_of_archived".into(),
                title: "Child Of Archived".into(),
            },
            Session {
                id: "ses_child_of_deleting".into(),
                title: "Child Of Deleting".into(),
            },
            Session {
                id: "ses_child_of_schedule".into(),
                title: "Child Of Schedule".into(),
            },
            Session {
                id: "ses_child_of_missing_root".into(),
                title: "Child Of Missing Root".into(),
            },
        ];
    }

    let mut tx = Tx::default();
    new_tab(&mut s, &mut tx);
    setup_connected_tab(
        &mut s,
        &conn,
        sub_project.clone(),
        vec![Session {
            id: "ses_sub_ok".into(),
            title: "Sub Ok".into(),
        }],
        "ses_sub_ok",
    );
    select(&mut s, "tab-0", &mut tx);

    let ui = s.workspace.as_mut().unwrap();
    ui.entries[0]
        .pending_deleted
        .insert("ses_deleting_parent".into());
    ui.entries[0].owned_directories = Some((
        parent_project.id.clone(),
        HashSet::from([catalogue::families::exact_key("/repo").unwrap()]),
    ));
    ui.entries[1].owned_directories = Some((
        sub_project.id.clone(),
        HashSet::from([catalogue::families::exact_key("/repo/sub").unwrap()]),
    ));

    let found = collect_targets(&s);
    let pairs: Vec<(&str, &str)> = found
        .iter()
        .map(|(id, _, _, _, _, target)| (target.tab_key(), id.as_str()))
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("tab-0", "ses_child_dup"),
            ("tab-0", "ses_root_ok"),
            ("tab-1", "ses_sub_ok"),
        ]
    );
}

#[test]
fn detached_clean_file_window_survives_active_session_reveal_and_clean_docked_closes() {
    let (mut s, conn) = two_tab_state();
    let active_target = collect_targets(&s)
        .into_iter()
        .find(|(id, ..)| id == "ses_alpha_01")
        .unwrap()
        .5;

    let mut b = conn.clone();
    b.workspace = "proj-a".into();
    b.session = "ses_alpha_01".into();

    // 1. Clean detached file window must stay detached and open when revealing the active session.
    let mut detached_ui =
        crate::files::Ui::new(b.clone(), "/repo-a".into(), s.reads.clone(), s.wake.clone());
    detached_ui.activate(true);
    detached_ui.online(true);
    detached_ui.reader.open("/repo-a".into(), "clean.rs".into());
    detached_ui.fixture_set_detached(true);
    s.files = Some(detached_ui);

    let mut tx = Tx::default();
    assert!(open_session_target(&mut s, &active_target, &mut tx));
    let files = s.files.as_ref().unwrap();
    assert!(files.is_detached());
    assert!(files.reader.target().is_some());

    // 2. Clean docked preview closes cleanly when revealing the active session.
    let mut docked_ui = crate::files::Ui::new(b, "/repo-a".into(), s.reads.clone(), s.wake.clone());
    docked_ui.activate(true);
    docked_ui.online(true);
    docked_ui.reader.open("/repo-a".into(), "clean.rs".into());
    assert!(docked_ui.has_preview());
    s.files = Some(docked_ui);

    assert!(open_session_target(&mut s, &active_target, &mut tx));
    assert!(!s.files.as_ref().unwrap().has_preview());
    assert!(s.files.as_ref().unwrap().reader.target().is_none());
}
