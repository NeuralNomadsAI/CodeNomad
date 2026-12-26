use super::*;

#[test]
fn create_worktree_while_agent_running_does_not_move_session() {
    let (base, seen, _handle) = mock_router(
        |line| {
            if line.starts_with("POST ") && line.contains("/worktrees ") {
                (
                    "201 Created",
                    r#"{"slug":"wt-busy","directory":"/repo/.codenomad/worktrees/wt-busy","branch":"wt-busy"}"#.into(),
                )
            } else if line.contains("/worktrees") {
                (
                    "200 OK",
                    r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[{"slug":"root","branch":"main","directory":"/repo"},{"slug":"wt-busy","branch":"wt-busy","directory":"/repo/.codenomad/worktrees/wt-busy"}]}"#.into(),
                )
            } else {
                ("200 OK", r#"{"sessions":[]}"#.into())
            }
        },
        16,
    );
    let mut s = ready_state_with_server(&base, sample_trees());
    let woken = wire_wake(&mut s);
    s.agent.as_mut().unwrap().running = true;
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
    rt.poll = Some(|s, _now, tx| crate::shell::poll(s, tx));
    settle(&mut rt);

    rt.update(|s, tx| {
        assert!(open_create(s, None, tx));
        s.shell.worktree_dialogs.create.as_mut().unwrap().input = TextEdit::new("wt-busy");
        submit_create(s, tx);
    });
    wait_frame(&mut rt, &woken, "create dialog", |s| !is_open(s));
    let requests = seen.lock().unwrap().clone();
    assert!(
        requests
            .iter()
            .any(|req| req.starts_with("POST /api/workspaces/") && req.contains("/worktrees ")),
        "expected POST worktrees, got {requests:?}"
    );
    assert!(
        !requests
            .iter()
            .any(|req| req.contains("/sessions/") && req.contains("/worktree ")),
        "must not bypass can_place() and move a running session: {requests:?}"
    );
}

#[test]
fn review_window_rebound_family_stays_blocked_through_move_and_reconciliation() {
    use crate::files::test_http::{Http, Request, wait};

    async fn serve_until(http: &Http, moved: &std::cell::Cell<bool>, route: &str) -> Request {
        loop {
            let request = http.accept().await;
            let line = request.header.lines().next().unwrap();
            if line.contains(route) {
                return request;
            }
            let body = creation_reply(line, moved);
            let status = if line.starts_with("POST ") && line.contains("/worktrees ") {
                201
            } else {
                200
            };
            let _ = request.try_reply(status, body).await;
        }
    }

    crate::platform::block_on(async {
        let http = Http::new().await;
        let moved = std::cell::Cell::new(false);
        let mut s = ready_state_with_server(&http.backend.base, sample_trees());
        let mut tx = Tx::default();
        assert!(open_create(&mut s, None, &mut tx));
        s.shell.worktree_dialogs.create.as_mut().unwrap().input = TextEdit::new("wt-new");
        let (done, reply) = bounded(1);
        let wake = std::mem::replace(
            &mut s.wake,
            Arc::new(move || {
                let _ = done.try_send(());
            }),
        );
        submit_create(&mut s, &mut tx);
        s.wake = wake;
        let post = wait(serve_until(&http, &moved, "/sessions/ses-1/worktree ")).await;
        let receipt = creation_reply(&post.header, &moved);
        let (events, incoming) = bounded(1);
        s.incoming = Some(incoming);
        events
            .try_send(crate::transport::Event::Workspace(
                WorkspaceEvent::SessionMoved {
                    workspace_id: "header-windows".into(),
                    session_id: "ses-1".into(),
                },
            ))
            .unwrap();
        assert!(crate::chat::events::poll_chat(&mut s, 1));
        let (l_wake, l_notify) = crate::files::test_http::wake_signal();
        s.screen.launcher_mut().unwrap().wake = l_wake;
        launcher::poll(&mut s, &mut tx);
        let rebind = wait(serve_until(&http, &moved, "/instance/api/session/ses-1 ")).await;
        let bound = creation_reply(&rebind.header, &moved);
        rebind.reply(200, bound).await;
        crate::files::test_http::settle_until(&l_notify, "launcher rebind", || {
            launcher::poll(&mut s, &mut tx);
            !s.screen.launcher().unwrap().pending
        })
        .await;
        assert_eq!(crate::git::placement(&s), Some("wt-new"));
        poll(&mut s, &mut tx);
        // The new reader and agent are ready before the move POST answers.
        s.phase = crate::Phase::Ready;
        s.reader = None;
        if let Some(agent) = &mut s.agent {
            agent.fixture_ready();
        }
        let (commands, _sent) = bounded(1);
        s.commands = Some(commands);
        s.incoming = None;
        s.draft = TextEdit::new("Follow-up");
        let blocked_during_post = !crate::composer::can_send(&s);
        post.reply(200, receipt).await;
        let inventory = wait(serve_until(
            &http,
            &moved,
            "/instance/api/session?project=proj-1",
        ))
        .await;
        poll(&mut s, &mut tx);
        let blocked_during_reconciliation = !crate::composer::can_send(&s);
        let mut child = s.transcript_display.messages.backend().unwrap().clone();
        child.session = "ses-child".into();
        workspace::bound(&mut s, &child);
        crate::git::connected_placed(&mut s, &child, "wt-new");
        s.draft = TextEdit::new("Follow-up in child");
        let child_blocked = !crate::composer::can_send(&s);
        let family = creation_reply(&inventory.header, &moved);
        inventory.reply(200, family).await;
        let placement = wait(serve_until(&http, &moved, "/instance/api/session/ses-1 ")).await;
        let bound = creation_reply(&placement.header, &moved);
        placement.reply(200, bound).await;
        let activity = wait(serve_until(&http, &moved, "/session/active?")).await;
        activity.reply(200, serde_json::json!({"data":{}})).await;
        wait(reply.recv()).await.unwrap();
        poll(&mut s, &mut tx);
        assert!(
            crate::composer::can_send(&s),
            "verified move must release the composer"
        );
        assert!(
            blocked_during_post,
            "rebind admitted a prompt before the move POST answered"
        );
        assert!(
            blocked_during_reconciliation,
            "rebind admitted a prompt during reconciliation"
        );
        assert!(
            child_blocked,
            "a child accepted a prompt during reconciliation"
        );
    });
}

#[test]
fn convergence_placement_child_only_in_post() {
    check_extended_move("ses-receipt", false, false);
}

#[test]
fn convergence_placement_child_only_in_reconciliation() {
    check_extended_move("ses-late", false, false);
}

#[test]
fn convergence_placement_shared_by_attested_profiles() {
    check_extended_move("ses-child", true, false);
}

#[test]
fn final_window_revoked_before_placement_hold_recovers_only_on_original_server() {
    check_extended_move("ses-child", true, true);
}

#[test]
fn final_window_ordinary_move_keeps_origin_across_revocation_and_owner_switch() {
    ordinary_move_across_outage(false);
}

#[test]
fn final_window_ordinary_move_after_stream_drop_cannot_escape_its_hold() {
    ordinary_move_across_outage(true);
}

fn ordinary_move_across_outage(drop_first: bool) {
    let (sent, posted) = std::sync::mpsc::channel();
    let moved = std::cell::Cell::new(false);
    let deny = Arc::new(AtomicBool::new(false));
    let revoked = deny.clone();
    let (base, _, _guard) = mock_router(
        move |line| {
            if line.contains("/api/meta") {
                if revoked.load(Ordering::SeqCst) {
                    return ("401 Unauthorized", "{}".into());
                }
                return (
                    "200 OK",
                    r#"{"serverId":"server-a","apiContract":1}"#.into(),
                );
            }
            if line.contains("/sessions/ses-1/worktree ") {
                sent.send(()).unwrap();
                return ("200 OK", "{".into());
            }
            if line.contains("/api/events") {
                return ("200 OK", ": connected\n\n".into());
            }
            ("200 OK", creation_reply(line, &moved).to_string())
        },
        12,
    );
    let mut trees = sample_trees();
    trees[1].slug = "wt-new".into();
    let mut s = ready_state_with_server(&base, trees);
    let woken = wire_wake(&mut s);
    let (original, _, _) = active_scope(&s).unwrap();
    platform::block_on(original.attest_server()).unwrap();
    if drop_first {
        platform::block_on(async {
            let (out, events) = bounded(8);
            codenomad_client::stream::start(original.clone(), 1, out, Default::default());
            crate::files::test_http::wait(async {
                while !matches!(
                    events.recv().await.unwrap(),
                    codenomad_client::recovery::Input::Closed(1)
                ) {}
            })
            .await;
        });
        assert!(original.client.has_unattested_stream_drop());
        assert!(original.client.attestation_revoked());
        assert_eq!(original.client.server_identity(), Some("server-a"));
    }
    launcher::place(&mut s, "wt-new".into());
    if drop_first && !s.screen.launcher().unwrap().pending {
        assert!(posted.try_recv().is_err());
        return;
    }
    posted.recv_timeout(Duration::from_secs(30)).unwrap();
    deny.store(true, Ordering::SeqCst);
    assert!(platform::block_on(original.attest_server()).is_err());
    assert!(original.client.attestation_revoked());
    let mut other = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    other.workspace = original.workspace.clone();
    other.session = original.session.clone();
    crate::git::connected(&mut s, &other);
    let mut tx = Tx::default();
    crate::files::test_http::wait_woken(&woken, Duration::from_secs(30), "placement move", || {
        launcher::poll(&mut s, &mut tx);
        !s.screen.launcher().unwrap().pending
    });
    assert!(!crate::git::placement_unconfirmed(&s));
    crate::git::connected(&mut s, &original);
    let protected_before_reattestation = crate::git::placement_unconfirmed(&s);
    deny.store(false, Ordering::SeqCst);
    platform::block_on(original.attest_server()).unwrap();
    crate::git::connected(&mut s, &original);
    let hold = crate::git::placement_hold(&s).expect("reattestation lost the ordinary move hold");
    assert!(hold.members.contains("ses-child"));
    assert!(
        protected_before_reattestation,
        "ordinary move unprotected during outage"
    );
}

fn check_extended_move(child: &str, alias: bool, revoke_before_hold: bool) {
    use serde_json::json;
    let (entered, waiting) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let revoke = Arc::new(AtomicBool::new(false));
    let revoked = revoke.clone();
    let moved = std::cell::Cell::new(false);
    let at_receipt = child == "ses-receipt";
    let (base, _, _guard) = mock_router(
        move |line| {
            let mut body = creation_reply(line, &moved);
            let inventory = line.contains("/instance/api/session?project=proj-1") && moved.get();
            let activity = line.contains("/session/active?") && moved.get();
            if line.contains("/api/meta") {
                if revoked.load(Ordering::SeqCst) {
                    return ("401 Unauthorized", "{}".into());
                }
                body = json!({"serverId":"server-a","apiContract":1,"capabilities":[]});
            } else if line.contains("/sessions/ses-1/worktree ") {
                body["sessionIds"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!("ses-receipt"));
            } else if inventory {
                body["data"].as_array_mut().unwrap().push(json!({
                    "id":"ses-late","parentID":"ses-1",
                    "location":{"directory":"/repo/.codenomad/worktrees/wt-new"}
                }));
            }
            if (at_receipt && inventory) || (!at_receipt && activity) {
                entered.send(()).unwrap();
                let _ = resume.recv_timeout(Duration::from_secs(30));
            }
            if activity {
                return ("503 Unavailable", "{}".into());
            }
            let status = if line.starts_with("POST ") && line.contains("/worktrees ") {
                "201 Created"
            } else {
                "200 OK"
            };
            (status, body.to_string())
        },
        16,
    );
    let mut s = ready_state_with_server(&base, sample_trees());
    let (mut original, _, _) = active_scope(&s).unwrap();
    original.session = child.into();
    let profile = |id: &'static str| {
        let attested = std::cell::Cell::new(false);
        let (base, _, guard) = mock_router(
            move |line| {
                if line.contains("/api/meta") && attested.replace(true) {
                    attested.set(false);
                    return ("401 Unauthorized", "{}".into());
                }
                (
                    "200 OK",
                    json!({"serverId":id,"apiContract":1,"capabilities":[]}).to_string(),
                )
            },
            1,
        );
        let mut backend = Backend::unauthenticated(&base).unwrap();
        backend.workspace = "another-occurrence".into();
        backend.session = child.into();
        assert_eq!(platform::block_on(backend.attest_server()).unwrap(), id);
        (backend, guard)
    };
    let profiles = alias.then(|| {
        assert_eq!(
            platform::block_on(original.attest_server()).unwrap(),
            "server-a"
        );
        (profile("server-a"), profile("server-b"))
    });
    let mut tx = Tx::default();
    assert!(open_create(&mut s, None, &mut tx));
    s.shell.worktree_dialogs.create.as_mut().unwrap().input = TextEdit::new("wt-new");
    let (done, reply) = std::sync::mpsc::channel();
    let wake = std::mem::replace(
        &mut s.wake,
        Arc::new(move || {
            let _ = done.send(());
        }),
    );
    submit_create(&mut s, &mut tx);
    s.wake = wake;
    waiting.recv_timeout(Duration::from_secs(30)).unwrap();
    s.renew_scope();
    poll(&mut s, &mut tx);
    let blocked = |s: &mut State| {
        if let Some(((same, _), (other, _))) = &profiles {
            crate::git::connected(s, other);
            assert!(
                !crate::git::placement_unconfirmed(s),
                "unrelated server blocked"
            );
            crate::git::connected(s, same);
        } else {
            crate::git::connected(s, &original);
        }
        crate::git::placement_unconfirmed(s)
    };
    let during = blocked(&mut s);
    release.send(()).unwrap();
    reply.recv_timeout(Duration::from_secs(30)).unwrap();
    if revoke_before_hold {
        revoke.store(true, Ordering::SeqCst);
        assert!(platform::block_on(original.attest_server()).is_err());
        assert!(original.client.attestation_revoked());
        crate::git::connected(&mut s, &original);
    }
    let in_flight = crate::git::placement_unconfirmed(&s);
    poll(&mut s, &mut tx);
    if revoke_before_hold {
        let deposited = crate::git::placement_unconfirmed(&s);
        revoke.store(false, Ordering::SeqCst);
        assert_eq!(
            platform::block_on(original.attest_server()).unwrap(),
            "server-a"
        );
        let (_, (other, _)) = profiles.as_ref().unwrap();
        crate::git::connected(&mut s, other);
        assert!(!crate::git::placement_unconfirmed(&s));
        crate::git::connected(&mut s, &original);
        assert!(
            crate::git::placement_hold(&s).is_some_and(|hold| {
                hold.members.contains("ses-1") && hold.members.contains(child)
            }),
            "reattestation lost the original family hold"
        );
        assert_eq!(
            (in_flight, deposited),
            (true, true),
            "original connection during outage: in flight, then deposited"
        );
    }
    let after = blocked(&mut s);
    assert_eq!(
        (during, after),
        (true, true),
        "{child}: in flight, then failed activity read"
    );
    let hold = crate::git::placement_hold(&s).unwrap();
    if let Some(((same, _), (other, _))) = &profiles {
        assert!(platform::block_on(same.attest_server()).is_err());
        assert!(same.client.attestation_revoked());
        assert!(crate::git::placement_hold(&s).is_none());
        crate::git::release_placement(&mut s, &same.base, &hold);
        assert_eq!(
            platform::block_on(same.attest_server()).unwrap(),
            "server-a"
        );
        assert!(crate::git::placement_hold(&s).is_some());
        let mut independent = original.clone();
        independent.session = "ses-independent".into();
        s.git.hold_placement_for(
            launcher::placement::server(&independent),
            crate::git::PlacementHold {
                members: HashSet::from([independent.session.clone()]),
            },
        );
        s.git
            .hold_placement_for(launcher::placement::server(other), hold.clone());
        crate::git::release_placement(&mut s, &same.base, &hold);
        for backend in [same, &original] {
            crate::git::connected(&mut s, backend);
            assert!(!crate::git::placement_unconfirmed(&s));
        }
        for backend in [other, &independent] {
            crate::git::connected(&mut s, backend);
            assert!(crate::git::placement_unconfirmed(&s));
        }
    }
}

/// Moves `ses-1` once its event stream has ended; `/api/meta` then answers `server`. Until it is
/// asked, the conversation reads as still at its old place.
fn move_after_the_stream_ended(server: &'static str) -> launcher::placement::Placement {
    let moved = std::cell::Cell::new(false);
    let ended = Arc::new(AtomicBool::new(false));
    let answers_as_server = ended.clone();
    let identified = std::cell::Cell::new(false);
    let (base, _, _guard) = mock_router(
        move |line| {
            if line.contains("/api/meta") {
                let id = if answers_as_server.load(Ordering::SeqCst) {
                    identified.set(true);
                    server
                } else {
                    "server-a"
                };
                let meta = serde_json::json!({"serverId":id,"apiContract":1});
                return ("200 OK", meta.to_string());
            }
            if line.contains("/api/events") {
                return ("200 OK", ": connected\n\n".into());
            }
            let stale = !identified.get() && line.starts_with("GET ");
            let place = if stale {
                &std::cell::Cell::new(false)
            } else {
                &moved
            };
            ("200 OK", creation_reply(line, place).to_string())
        },
        16,
    );
    let s = ready_state_with_server(&base, sample_trees());
    let (backend, project, _) = active_scope(&s).unwrap();
    platform::block_on(async {
        backend.attest_server().await.unwrap();
        let (out, events) = bounded(8);
        codenomad_client::stream::start(backend.clone(), 1, out, Default::default());
        crate::files::test_http::wait(async {
            while !matches!(
                events.recv().await.unwrap(),
                codenomad_client::recovery::Input::Closed(1)
            ) {}
        })
        .await;
        assert!(backend.client.has_unattested_stream_drop());
        ended.store(true, Ordering::SeqCst);
        let origin = launcher::placement::server(&backend);
        launcher::placement::move_family(
            origin,
            &backend,
            &project,
            "ses-1",
            "root",
            "wt-new",
            |_| {},
        )
        .await
        .unwrap()
    })
}

#[test]
fn a_move_that_ended_its_event_stream_is_confirmed_by_the_same_server_alone() {
    use launcher::placement::Placement;
    assert!(matches!(
        move_after_the_stream_ended("server-a"),
        Placement::Verified { confirmed: true, actual, .. } if actual == "wt-new"
    ));
    assert!(matches!(
        move_after_the_stream_ended("server-b"),
        Placement::Held(..)
    ));
}

#[test]
fn projects_create_uncertain_move_holds_session_until_retried() {
    check_uncertain_move(false);
}

#[test]
fn projects_session_moved_before_reply_keeps_its_hold_until_retried() {
    check_uncertain_move(true);
}

fn check_uncertain_move(rebind: bool) {
    let (entered, moving) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let moved = std::cell::Cell::new(false);
    let (base, seen, _guard) = mock_router(
        move |line| {
            if line.starts_with("POST ") && line.contains("/worktrees ") {
                (
                    "201 Created",
                    r#"{"slug":"wt-new","directory":"/repo/wt-new"}"#.into(),
                )
            } else if line.starts_with("POST ") && line.contains("/worktree ") {
                if !rebind {
                    return ("502 Bad Gateway", r#"{"error":"not verified"}"#.into());
                }
                moved.set(true);
                entered.send(()).unwrap();
                let _ = resume.recv_timeout(Duration::from_secs(30));
                // The move reached the server, but its acknowledgement was truncated.
                ("200 OK", "{".into())
            } else if line.contains("/instance/api/location?") {
                (
                    "200 OK",
                    r#"{"data":{"directory":"/repo","project":{"id":"proj-1"}}}"#.into(),
                )
            } else if line.contains("/instance/api/session/ses-1 ") && moved.get() {
                ("200 OK", r#"{"data":{"id":"ses-1","title":"Moved","location":{"directory":"/repo/wt-new"},"listWorktreeSlug":"wt-new"}}"#.into())
            } else if line.contains("/instance/api/session/ses-1 ") {
                ("200 OK", r#"{"data":{"id":"ses-1","title":"Root","location":{"directory":"/repo"},"listWorktreeSlug":"root"}}"#.into())
            } else if line.contains("/instance/api/session?project=proj-1") {
                ("200 OK", r#"{"data":[{"id":"ses-1","location":{"directory":"/repo"}},{"id":"ses-unrelated","location":{"directory":"/repo"}}],"cursor":{"next":"next-page"}}"#.into())
            } else if line.contains("/instance/api/session?cursor=next-page") {
                ("200 OK", r#"{"data":[{"id":"ses-unseen","parentID":"ses-1","location":{"directory":"/repo"}}],"cursor":{}}"#.into())
            } else if line.contains("/instance/api/session?directory=") {
                ("200 OK", r#"{"data":[{"id":"ses-1","title":"Root","location":{"directory":"/repo"}}],"cursor":{}}"#.into())
            } else if line.contains("/session/active?") {
                ("200 OK", r#"{"data":{}}"#.into())
            } else if line.contains("/worktrees") {
                ("200 OK", r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[{"slug":"root","directory":"/repo"},{"slug":"wt-new","directory":"/repo/wt-new"}]}"#.into())
            } else {
                ("200 OK", "{}".into())
            }
        },
        16,
    );
    let mut s = ready_state_with_server(&base, sample_trees());
    let (l_wake, l_woken) = crate::files::test_http::wake_channel();
    s.screen.launcher_mut().unwrap().wake = l_wake;
    let wait_launcher = |s: &mut State, tx: &mut Tx, label: &str| {
        crate::files::test_http::wait_woken(&l_woken, Duration::from_secs(30), label, || {
            launcher::poll(s, tx);
            !s.screen.launcher().unwrap().pending
        });
    };
    let mut tx = Tx::default();
    assert!(crate::git::can_place(&s));
    assert!(open_create(&mut s, None, &mut tx));
    s.shell.worktree_dialogs.create.as_mut().unwrap().input = TextEdit::new("wt-new");
    let (done, reply) = std::sync::mpsc::channel();
    let wake = std::mem::replace(
        &mut s.wake,
        Arc::new(move || {
            let _ = done.send(());
        }),
    );
    submit_create(&mut s, &mut tx);
    s.wake = wake;
    if rebind {
        moving.recv_timeout(Duration::from_secs(30)).unwrap();
        let original = s.screen.launcher().unwrap().connection.clone().unwrap();
        let scope = s.input_scope.clone();
        let (events, incoming) = bounded(1);
        s.incoming = Some(incoming);
        events
            .try_send(crate::transport::Event::Workspace(
                WorkspaceEvent::SessionMoved {
                    workspace_id: original.workspace.clone(),
                    session_id: original.session.clone(),
                },
            ))
            .unwrap();
        assert!(crate::chat::events::poll_chat(&mut s, 1));
        assert_eq!(
            s.screen.launcher().unwrap().rebind_after_send.as_deref(),
            Some("ses-1")
        );
        launcher::poll(&mut s, &mut tx);
        assert!(s.screen.launcher().unwrap().pending);
        release.send(()).unwrap();
        wait_launcher(&mut s, &mut tx, "rebind");
        assert!(!s.current_scope(&scope));
        assert_eq!(crate::git::placement(&s), Some("wt-new"));
        // The launcher has rebound before the dialog consumes the move receipt.
        reply.recv_timeout(Duration::from_secs(30)).unwrap();
        let mut other = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        other.workspace = original.workspace.clone();
        other.session = original.session.clone();
        s.screen.launcher_mut().unwrap().connection = Some(other.clone());
        crate::git::connected(&mut s, &other);
        poll(&mut s, &mut tx);
        assert!(
            !crate::git::placement_unconfirmed(&s),
            "hold leaked to another backend"
        );
        s.screen.launcher_mut().unwrap().connection = Some(original.clone());
        crate::git::connected_placed(&mut s, &original, "wt-new");
    }
    crate::files::test_http::wait_woken(
        &reply,
        Duration::from_secs(30),
        "worktree creation",
        || {
            poll(&mut s, &mut tx);
            !s.shell
                .worktree_dialogs
                .create
                .as_ref()
                .is_some_and(|d| d.submitting)
        },
    );
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .any(|r| r.starts_with("POST ") && r.contains("/sessions/ses-1/worktree "))
    );
    assert!(crate::git::placement_unconfirmed(&s));
    let hold = crate::git::placement_hold(&s).unwrap();
    assert_eq!(
        hold.members,
        std::collections::HashSet::from(["ses-1".to_owned(), "ses-unseen".to_owned()])
    );
    // The creation dialog refreshes the session list. Retry is disabled until it finishes.
    wait_launcher(&mut s, &mut tx, "session list after creation");
    launcher::placement::retry(&mut s);
    assert!(s.screen.launcher().unwrap().pending, "Retry did not start");
    wait_launcher(&mut s, &mut tx, "retry");
    assert!(!crate::git::placement_unconfirmed(&s));
    assert_eq!(
        crate::git::placement(&s),
        Some(if rebind { "wt-new" } else { "root" })
    );
    let requests = seen.lock().unwrap();
    let mut moves = requests
        .iter()
        .enumerate()
        .filter(|(_, req)| req.starts_with("POST ") && req.contains("/sessions/ses-1/worktree "));
    let (first_move, _) = moves.next().unwrap();
    assert!(moves.next().is_none(), "must not replay an uncertain move");
    assert!(
        requests[..first_move]
            .iter()
            .any(|req| req.contains("/instance/api/session?cursor=next-page")),
        "the family inventory must complete before placement"
    );
}
