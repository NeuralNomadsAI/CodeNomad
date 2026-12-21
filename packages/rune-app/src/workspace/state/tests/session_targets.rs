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
    tabs::new_tab(&mut s, &mut tx);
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
    tabs::select(&mut s, "tab-0", &mut tx);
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
            id: "local-draft-1".into(),
            title: "Local Draft".into(),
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
    tabs::new_tab(&mut s, &mut tx);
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
    tabs::select(&mut s, "tab-0", &mut tx);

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
    tabs::new_tab(&mut s, &mut tx);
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
    tabs::select(&mut s, "tab-0", &mut tx);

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
    tabs::select(&mut s, "tab-0", &mut tx);
    assert_eq!(s.draft.text, "unsent draft on tab-0");
    assert!(s.files.as_ref().unwrap().document.has_unsaved_edits());

    // Filling pending_drafts to MAX_DRAFTS with an active unconfirmed lock blocks changing sessions on tab-0.
    s.composer
        .restore_unconfirmed(crate::composer::UnconfirmedPrompt::locked(
            "msg_lock".into(),
        ));
    {
        let ui = s.workspace.as_mut().unwrap();
        for i in 0..crate::workspace::MAX_DRAFTS {
            ui.entries[0]
                .pending_drafts
                .insert(format!("ses_other_{i}"));
        }
    }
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
    tabs::new_tab(&mut s, &mut tx);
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
    tabs::select(&mut s, "tab-0", &mut tx);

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
    tabs::select(&mut s, "tab-0", &mut tx);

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
