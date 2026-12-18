use super::{LinkedReply, Location, MAX_BROWSED_SESSIONS, Pages, load, poll};
use crate::catalog::Session;
use codenomad_client::bounded;
use std::collections::HashSet;

#[test]
fn an_overflowing_page_preserves_the_retained_rows_and_its_cursor() {
    let mut pages = Pages::default();
    pages.remaining.push_back(Location {
        cursor: Some("opaque".into()),
        ..Default::default()
    });
    let rows = (0..=MAX_BROWSED_SESSIONS)
        .map(|id| Session {
            id: id.to_string(),
            title: String::new(),
        })
        .collect();
    assert!(!pages.keep(rows, &mut HashSet::new()));
    assert_eq!(pages.rows.len(), MAX_BROWSED_SESSIONS);
    assert_eq!(pages.remaining[0].cursor.as_deref(), Some("opaque"));
}

#[test]
fn capped_error_free_refresh_clears_linked_creation_uncertain() {
    let mut s = crate::init();
    s.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
    let deleted = Session {
        id: "existing".into(),
        title: "Existing".into(),
    };
    {
        let l = s.screen.launcher_mut().unwrap();
        l.linked.rows.push(deleted);
        let mut stale = Pages::default();
        stale.remaining.push_back(Location {
            directory: "/wt-other".into(),
            cursor: Some("stale".into()),
            ..Default::default()
        });
        l.linked.pages = Some(stale);
        l.linked.mark_reload();
        assert!(
            l.linked.rows.len() == 1 && l.linked.rows[0].id == "existing",
            "mark_reload must retain previous display snapshot"
        );
        assert!(
            l.linked.pages.is_none(),
            "mark_reload must discard stale pagination cursors"
        );
        assert!(l.linked.force_reload);
    }
    let (cancel, _cancelled) = bounded(1);
    let (out, input) = bounded(1);
    {
        let l = s.screen.launcher_mut().unwrap();
        l.creation_uncertain = true;
        l.creation_uncertain_linked = Some("/wt-target".into());
        l.error = Some("rune.create_error");
        l.linked.force_reload = false;
        let conn_gen = l.connection_generation;
        l.linked.job = Some((String::new(), conn_gen, cancel, input));
    }
    let mut pages = Pages::default();
    pages.rows.push(Session {
        id: "fresh".into(),
        title: "Fresh".into(),
    });
    pages.remaining.push_back(Location {
        directory: "/wt-target".into(),
        cursor: Some("next".into()),
        ..Default::default()
    });
    // Partial refresh before verifying the target worktree keeps creation locked, preserves
    // retained rows in the display snapshot, and keeps the pagination accumulator clean.
    assert!(
        out.try_send(Ok(LinkedReply {
            pages: pages.clone(),
            complete: false,
            target_verified: false,
            unauthorized: false,
        }))
        .is_ok()
    );
    assert!(poll(&mut s));
    let l = s.screen.launcher().unwrap();
    assert!(l.creation_uncertain);
    assert!(l.creation_uncertain_linked.is_some());
    assert!(
        l.linked.rows.iter().any(|row| row.id == "existing"),
        "partial refresh must preserve previously retained display rows"
    );
    assert!(
        l.linked
            .pages
            .as_ref()
            .is_some_and(|p| p.rows.iter().all(|row| row.id != "existing")),
        "pagination accumulator must stay uncontaminated by retained display rows"
    );

    // Once the target worktree's first page is verified, creation unlocks even if capped overall.
    let (cancel, _cancelled) = bounded(1);
    let (out, input) = bounded(1);
    let conn_gen = s.screen.launcher().unwrap().connection_generation;
    s.screen.launcher_mut().unwrap().linked.job = Some((String::new(), conn_gen, cancel, input));
    assert!(
        out.try_send(Ok(LinkedReply {
            pages: pages.clone(),
            complete: false,
            target_verified: true,
            unauthorized: false,
        }))
        .is_ok()
    );
    assert!(poll(&mut s));
    let l = s.screen.launcher().unwrap();
    assert!(!l.creation_uncertain);
    assert!(l.creation_uncertain_linked.is_none());
    assert_eq!(l.error, None);
    assert!(l.linked.failed);

    // Completing the resumed pagination replaces the display snapshot, purging deleted rows.
    let (cancel, _cancelled) = bounded(1);
    let (out, input) = bounded(1);
    let conn_gen = s.screen.launcher().unwrap().connection_generation;
    s.screen.launcher_mut().unwrap().linked.job = Some((String::new(), conn_gen, cancel, input));
    let mut completed = pages;
    completed.remaining.clear();
    assert!(
        out.try_send(Ok(LinkedReply {
            pages: completed,
            complete: true,
            target_verified: true,
            unauthorized: false,
        }))
        .is_ok()
    );
    assert!(poll(&mut s));
    let l = s.screen.launcher().unwrap();
    assert!(!l.linked.failed);
    assert_eq!(
        l.linked
            .rows
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        vec!["fresh"]
    );
}

#[test]
fn full_cache_does_not_verify_target_first_page() {
    let mut pages = Pages::default();
    let mut ids = HashSet::new();
    let filler: Vec<Session> = (0..MAX_BROWSED_SESSIONS)
        .map(|id| Session {
            id: format!("old-{id}"),
            title: String::new(),
        })
        .collect();
    assert!(pages.keep(filler, &mut ids));
    let target_rows = vec![Session {
        id: "target-new".into(),
        title: "New".into(),
    }];
    // Even with non-empty pages.rows, a full cache cannot admit the target page.
    assert!(!pages.keep(target_rows, &mut ids));
    assert_eq!(pages.rows.len(), MAX_BROWSED_SESSIONS);
    assert!(pages.rows.iter().all(|row| row.id != "target-new"));
}

#[test]
fn stale_connection_or_auth_required_fences_cancels_and_recovers_linked_poll() {
    let mut s = crate::init();
    s.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
    let mut stale_pages = Pages::default();
    stale_pages.rows.push(Session {
        id: "stale-linked".into(),
        title: "Stale".into(),
    });

    // In-flight job with older connection_generation is cancelled immediately while Empty
    // and schedules a clean reload on recovery.
    let (cancel, cancelled) = bounded(1);
    let (_out, input) = bounded(1);
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection_generation = 2;
        l.linked.job = Some((String::new(), 1, cancel, input));
    }
    assert!(poll(&mut s));
    assert!(
        matches!(
            cancelled.try_recv(),
            Err(codenomad_client::TryRecvError::Closed)
        ),
        "fenced job must drop its cancel sender immediately without waiting for completion"
    );
    let l = s.screen.launcher().unwrap();
    assert!(!l.linked.pending());
    assert!(l.linked.rows.is_empty());
    assert!(
        l.linked.force_reload,
        "fenced empty-pages job must schedule reload instead of stranding"
    );

    // With partial remaining pages, fencing by authentication_required preserves cursor resume
    // via `failed = true` and drops any ready reply.
    let (cancel, cancelled) = bounded(1);
    let (out, input) = bounded(1);
    {
        let l = s.screen.launcher_mut().unwrap();
        l.linked.force_reload = false;
        let mut partial = Pages::default();
        partial.remaining.push_back(Location {
            directory: "/wt-a".into(),
            cursor: Some("cur-1".into()),
            ..Default::default()
        });
        l.linked.pages = Some(partial);
        l.authentication_required = true;
        let conn_gen = l.connection_generation;
        l.linked.job = Some((String::new(), conn_gen, cancel, input));
    }
    assert!(
        out.try_send(Ok(LinkedReply {
            pages: stale_pages,
            complete: true,
            target_verified: true,
            unauthorized: false,
        }))
        .is_ok()
    );
    assert!(poll(&mut s));
    assert!(matches!(
        cancelled.try_recv(),
        Err(codenomad_client::TryRecvError::Closed)
    ));
    let l = s.screen.launcher().unwrap();
    assert!(!l.linked.pending());
    assert!(l.linked.rows.is_empty());
    assert!(
        l.linked.failed,
        "partial linked job must keep Retry/resume armed"
    );

    // TryRecvError::Closed unwedges `pending()` and surfaces Retry.
    let (cancel, _cancelled) = bounded(1);
    let (out, input) = bounded(1);
    drop(out);
    {
        let l = s.screen.launcher_mut().unwrap();
        l.authentication_required = false;
        l.linked.failed = false;
        let conn_gen = l.connection_generation;
        l.linked.job = Some((String::new(), conn_gen, cancel, input));
    }
    assert!(poll(&mut s));
    let l = s.screen.launcher().unwrap();
    assert!(!l.linked.pending());
    assert!(l.linked.failed);
}

#[test]
fn linked_session_page_401_breaks_immediately_and_preserves_cursor() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let session_hits = Arc::new(AtomicUsize::new(0));
    let hits = Arc::clone(&session_hits);
    let server = std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first = req.lines().next().unwrap_or("");
            if first.contains("/worktrees") {
                let body = r#"{"isGitRepo":true,"worktrees":[{"directory":"/repo"},{"directory":"/wt-a"},{"directory":"/wt-b"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            } else if first.contains("/instance/api/session") {
                let hit = hits.fetch_add(1, Ordering::SeqCst);
                let body = r#"{"error":"unauthorized"}"#;
                let resp = format!(
                    "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                if hit >= 1 {
                    break;
                }
            }
        }
    });

    let base = format!("http://{addr}/");
    let backend = crate::backend::Backend::unauthenticated(&base).unwrap();
    let project = crate::catalog::Project {
        id: "ws-401".into(),
        path: "/repo".into(),
        temporary: false,
    };

    // 1) Normal linked worktree 401 breaks before hitting /wt-b and preserves /wt-a.
    let mut s = crate::init();
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.connection = Some(backend.clone());
    launcher.project = Some(project.clone());
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    load(&mut s);
    let (_cancel, rx) = {
        let l = s.screen.launcher_mut().unwrap();
        let (_, _, cancel, rx) = l.linked.job.take().unwrap();
        (cancel, rx)
    };
    let reply = loop {
        match rx.try_recv() {
            Ok(res) => break res.expect("page 401 returns LinkedReply with unauthorized"),
            Err(codenomad_client::TryRecvError::Empty) => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(codenomad_client::TryRecvError::Closed) => panic!("linked job closed"),
        }
    };
    assert!(reply.unauthorized);
    assert!(!reply.complete);
    assert_eq!(reply.pages.remaining[0].directory, "/wt-a");
    assert_eq!(session_hits.load(Ordering::SeqCst), 1);

    // 2) Synthetic target 401 also breaks immediately with unauthorized=true and preserves target.
    let mut s2 = crate::init();
    let mut launcher2 = crate::launcher::Launcher::fixture();
    launcher2.connection = Some(backend);
    launcher2.project = Some(project);
    launcher2.creation_uncertain_linked = Some("/wt-synthetic".into());
    s2.screen = crate::Screen::Launcher(Box::new(launcher2));
    load(&mut s2);
    let (_cancel2, rx2) = {
        let l = s2.screen.launcher_mut().unwrap();
        let (_, _, cancel, rx) = l.linked.job.take().unwrap();
        (cancel, rx)
    };
    let reply2 = loop {
        match rx2.try_recv() {
            Ok(res) => break res.expect("synthetic target 401 returns LinkedReply"),
            Err(codenomad_client::TryRecvError::Empty) => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(codenomad_client::TryRecvError::Closed) => panic!("linked job closed"),
        }
    };
    assert!(reply2.unauthorized);
    assert!(!reply2.complete);
    assert!(!reply2.target_verified);
    assert_eq!(reply2.pages.remaining[0].directory, "/wt-synthetic");
    assert_eq!(session_hits.load(Ordering::SeqCst), 2);
    let _ = server.join();
}

#[test]
fn chat_screen_reloads_linked_when_sidebar_visible() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let mut rt = rune::Runtime::new(
        state,
        crate::view,
        (1200.0, 800.0),
        rune::Env::new(false, 1.0),
    );
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|s, _tx| {
        let mut launcher = crate::launcher::Launcher::fixture();
        launcher.connection =
            Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
        launcher.project = Some(crate::catalog::Project {
            id: "ws-chat".into(),
            path: "/repo".into(),
            temporary: false,
        });
        launcher.linked.force_reload = true;
        s.screen = crate::Screen::Chat {
            launcher: Some(Box::new(launcher)),
        };

        // Hidden sidebar on Screen::Chat defers linked reload.
        s.shell.wanted = [Some([false, false]); 2];
        assert!(!s.shell.visible(0));
        assert!(!poll(s));
        assert!(!s.screen.launcher().unwrap().linked.pending());

        // Visible sidebar on Screen::Chat launches the reload.
        s.shell.wanted = [Some([true, false]); 2];
        assert!(s.shell.visible(0));
        assert!(poll(s));
        assert!(s.screen.launcher().unwrap().linked.pending());
        // Drop job cleanly so background task cancels immediately.
        s.screen.launcher_mut().unwrap().linked.job = None;
    });
}
