use super::{Server, reply, run};
use crate::backend::Backend;
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

#[test]
fn server_search_follows_scoped_worktree_cursors_and_binds_the_exact_match() {
    run(async {
        let inventory = json!({"worktrees":[
            {"directory":"/trial"},
            {"directory":"/alias", "serviceDirectory":"/linked"},
            {"directory":"/missing","nestedFolderMissing":true}
        ]});
        let session = json!({
            "id": "later", "title": "Off page", "parentID": "not-a-match",
            "location": { "directory": "/linked" }, "listWorktreeSlug": "linked",
            "time": { "archived": 42, "updated": 42 }
        });
        let server = Server::start(vec![
            reply(
                "GET /api/workspaces/workspace/worktrees",
                None,
                200,
                inventory.clone(),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?directory=%2Ftrial&limit=200&order=desc&search=Off+page",
                None,
                200,
                json!({"data":[],"cursor":{}}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?directory=%2Flinked&limit=200&order=desc&search=Off+page",
                None,
                200,
                json!({"data":[],"cursor":{"next":"private-scope"}}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?cursor=private-scope&limit=200&directory=%2Flinked",
                None,
                200,
                json!({"data":[session.clone()],"cursor":{}}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/later",
                None,
                200,
                json!({"data":session}),
            ),
            reply(
                "GET /api/workspaces/workspace/worktrees",
                None,
                200,
                inventory.clone(),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?directory=%2Flinked&limit=200&order=desc&search=Scoped",
                None,
                200,
                json!({"data":[],"cursor":{}}),
            ),
            reply(
                "GET /api/workspaces/workspace/worktrees",
                None,
                200,
                inventory,
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?directory=%2Flinked&limit=200&order=desc&archived=true",
                None,
                200,
                json!({"data":[],"cursor":{"next":"archive-page"}}),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?cursor=archive-page&limit=200&directory=%2Flinked",
                None,
                200,
                json!({"data":[session],"cursor":{}}),
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        let archive_read = backend.client.begin_session_archive_read();
        let results = backend
            .filter_sessions(&project, Some("Off page"), None, None, None)
            .await
            .unwrap()
            .rows;
        assert_eq!(results.len(), 1);
        let found = &results[0];
        assert_eq!(found.session.id, "later");
        assert_eq!(found.parent.as_deref(), Some("not-a-match"));
        assert!(!backend.is_session_archived(&project, "later"));
        backend.publish_session_search(&project.id, &results, &archive_read);
        assert!(backend.is_session_archived(&project, "later"));
        backend
            .client
            .set_session_archived_flag(&project.id, "later", false);
        backend.publish_session_search(&project.id, &results, &archive_read);
        assert!(!backend.is_session_archived(&project, "later"));
        let (bound, info, slug) = backend
            .bind_session_placed(&project, &found.session.id, false)
            .await
            .unwrap();
        assert_eq!(bound.session, info.id);
        assert_eq!(slug, "linked");
        assert_eq!(bound.session_directory.as_deref(), Some("/linked"));
        assert!(
            backend
                .filter_sessions(&project, Some("Scoped"), Some("/linked"), None, None)
                .await
                .unwrap()
                .rows
                .is_empty()
        );
        let unfiltered = backend
            .filter_sessions(&project, None, Some("/linked"), Some(true), None)
            .await
            .unwrap()
            .rows;
        assert_eq!(unfiltered[0].session.id, "later");
        assert!(unfiltered[0].archived);
        assert_eq!(unfiltered[0].parent.as_deref(), Some("not-a-match"));
    });
}

#[test]
fn archive_search_continuation_returns_earlier_pages_and_advances_the_same_scope() {
    run(async {
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        let mut replies = vec![reply(
            "GET /api/workspaces/workspace/worktrees",
            None,
            200,
            json!({"worktrees":[]}),
        )];
        for index in 0..11 {
            let request = if index == 0 {
                "GET /workspaces/workspace/instance/api/session?directory=%2Ftrial&limit=200&order=desc&archived=true".to_owned()
            } else {
                format!(
                    "GET /workspaces/workspace/instance/api/session?cursor=cursor-{index}&limit=200"
                )
            };
            replies.push(reply(
                &request,
                None,
                200,
                json!({
                    "data": [{"id":format!("archive-{index}"),"location":{"directory":"/trial"},"time":{"archived":42}}],
                    "cursor": {"next": (index < 10).then(|| format!("cursor-{}", index + 1))}
                }),
            ));
        }
        let server = Server::start(replies);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let first = backend
            .filter_sessions(&project, None, Some("/trial"), Some(true), None)
            .await
            .unwrap();
        assert_eq!(first.rows.len(), 10);
        assert!(first.next.is_some());
        let last = backend
            .filter_sessions(&project, None, Some("/trial"), Some(true), first.next)
            .await
            .unwrap();
        assert_eq!(last.rows.len(), 1);
        assert_eq!(last.rows[0].session.id, "archive-10");
        assert!(last.next.is_none());
    });
}

#[test]
fn filter_sessions_handles_over_128_worktrees_and_verifies_403_before_skipping() {
    run(async {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let scanned_dirs = Arc::new(AtomicUsize::new(0));
        let scanned_srv = scanned_dirs.clone();
        let cached_wt_calls = Arc::new(AtomicUsize::new(0));
        let cached_wt_srv = cached_wt_calls.clone();
        let fresh_wt_calls = Arc::new(AtomicUsize::new(0));
        let fresh_wt_srv = fresh_wt_calls.clone();
        let fresh_mode = Arc::new(AtomicUsize::new(0)); // 0=removed+git, 1=still_listed+git, 2=missing_git
        let fresh_mode_srv = fresh_mode.clone();
        let worker = thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut socket) = incoming else {
                    break;
                };
                let _ = socket.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 8192];
                let n = socket.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let head = String::from_utf8_lossy(&buf[..n]);
                let first = head.lines().next().unwrap_or("");
                let (status, body) = if first
                    .starts_with("GET /api/workspaces/workspace/worktrees?fresh=true ")
                {
                    fresh_wt_srv.fetch_add(1, Ordering::SeqCst);
                    match fresh_mode_srv.load(Ordering::SeqCst) {
                        2 => (
                            "200 OK",
                            json!({
                                "gitAvailable": false,
                                "worktrees": [{"directory": "/repo", "directoryOnly": true}]
                            })
                            .to_string(),
                        ),
                        mode => {
                            let mut trees = vec![json!({"directory": "/repo"})];
                            for i in 1..220 {
                                if i == 50 && mode == 0 {
                                    continue;
                                }
                                trees.push(json!({"directory": format!("/repo/.wt/{i}")}));
                            }
                            (
                                "200 OK",
                                json!({"isGitRepo": true, "worktrees": trees}).to_string(),
                            )
                        }
                    }
                } else if first.starts_with("GET /api/workspaces/workspace/worktrees ") {
                    // Cached display read ALWAYS still includes `/repo/.wt/50` to prove 403
                    // confirmation must issue `?fresh=true` instead of reusing the display cache.
                    cached_wt_srv.fetch_add(1, Ordering::SeqCst);
                    let mut trees = vec![json!({"directory": "/repo"})];
                    for i in 1..220 {
                        trees.push(json!({"directory": format!("/repo/.wt/{i}")}));
                    }
                    (
                        "200 OK",
                        json!({"isGitRepo": true, "worktrees": trees}).to_string(),
                    )
                } else if first.starts_with("GET /workspaces/workspace/instance/api/location?") {
                    // A repository without a commit has no project: folders are read one by one.
                    (
                        "200 OK",
                        json!({"directory": "/repo", "project": {"id": "global"}}).to_string(),
                    )
                } else if first.starts_with("GET /workspaces/workspace/instance/api/session?") {
                    scanned_srv.fetch_add(1, Ordering::SeqCst);
                    if first.contains("directory=%2Frepo%2F.wt%2F50&") {
                        (
                            "403 Forbidden",
                            json!({"error": "Location unavailable"}).to_string(),
                        )
                    } else if first.contains("directory=%2Frepo%2F.wt%2F180&") {
                        (
                            "200 OK",
                            json!({
                                "data": [{
                                    "id": "ses_m12",
                                    "title": "M#12",
                                    "location": {"directory": "/repo/.wt/180"},
                                    "time": {"updated": 100}
                                }],
                                "cursor": {}
                            })
                            .to_string(),
                        )
                    } else {
                        ("200 OK", json!({"data": [], "cursor": {}}).to_string())
                    }
                } else {
                    ("404 Not Found", json!({"error": "unexpected"}).to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes());
            }
        });

        let backend = Backend::connect(&format!("http://{addr}"), "")
            .await
            .unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/repo".into(),
            temporary: false,
        };
        // 1. Genuinely removed linked worktree (absent on authoritative `isGitRepo: true` `?fresh=true`) is skipped.
        let page = backend
            .filter_sessions(&project, Some("M#12"), None, None, None)
            .await
            .expect("220 worktrees must not be rejected");
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0].session.id, "ses_m12");
        assert!(page.next.is_none());
        assert_eq!(scanned_dirs.load(Ordering::SeqCst), 220);
        assert_eq!(cached_wt_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            fresh_wt_calls.load(Ordering::SeqCst),
            1,
            "403 confirmation must issue an authoritative ?fresh=true worktree read"
        );

        // 2. If a 403 worktree is STILL present in `?fresh=true` inventory, fail instead of silently skipping.
        fresh_mode.store(1, Ordering::SeqCst);
        let err = backend
            .filter_sessions(&project, Some("M#12"), None, None, None)
            .await
            .err()
            .expect(
                "403 on still-owned worktree must fail search rather than silently dropping it",
            );
        assert!(err.is::<crate::catalog::LocationUnavailable>());
        assert_eq!(fresh_wt_calls.load(Ordering::SeqCst), 2);

        // 3. If `?fresh=true` returns an inconclusive non-Git/missing-Git response, preserve the 403.
        fresh_mode.store(2, Ordering::SeqCst);
        let err = backend
            .filter_sessions(&project, Some("M#12"), None, None, None)
            .await
            .err()
            .expect("inconclusive gitAvailable=false inventory must not swallow a 403");
        assert!(err.is::<crate::catalog::LocationUnavailable>());
        assert_eq!(fresh_wt_calls.load(Ordering::SeqCst), 3);

        stop.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(addr);
        let _ = worker.join();
    });
}

#[test]
fn a_git_project_is_searched_in_one_read_with_its_subfolders() {
    run(async {
        let inventory = json!({"isGitRepo": true, "worktrees":[
            {"slug":"root", "directory":"/repo"},
            {"slug":"a", "directory":"/repo/.wt/a"}
        ]});
        let location = json!({"directory":"/repo", "project":{"id":"prj"}});
        let row = |id: &str, directory: &str| json!({"id": id, "title": "x", "location": {"directory": directory}, "time": {"updated": 1}});
        let start = |unfiled: &str, first: &str| {
            vec![
                reply(
                    "GET /api/workspaces/workspace/worktrees",
                    None,
                    200,
                    inventory.clone(),
                ),
                reply(
                    "GET /workspaces/workspace/instance/api/location?location%5Bdirectory%5D=%2Frepo",
                    None,
                    200,
                    location.clone(),
                ),
                reply(
                    &format!(
                        "GET /workspaces/workspace/instance/api/session?project=global&directory={unfiled}&limit=200&order=desc&search=x"
                    ),
                    None,
                    200,
                    json!({"data":[],"cursor":{}}),
                ),
                reply(
                    "GET /workspaces/workspace/instance/api/session?project=prj&limit=200&order=desc&search=x",
                    None,
                    200,
                    serde_json::from_str(first).unwrap(),
                ),
            ]
        };
        let first = json!({"data":[row("sub", "/repo/pkg"), row("other", "/clone/pkg")],
            "cursor":{"next":"p2"}});
        let mut replies = start("%2Frepo", &first.to_string());
        replies.push(reply(
            "GET /workspaces/workspace/instance/api/session?cursor=p2&limit=200",
            None,
            200,
            json!({"data":[row("later", "/repo/.wt/a/pkg")],"cursor":{}}),
        ));
        let filtered = json!({"data":[row("sub", "/repo/pkg"), row("later", "/repo/.wt/a/pkg")],
            "cursor":{}});
        replies.extend(start("%2Frepo%2F.wt%2Fa", &filtered.to_string()));
        let server = Server::start(replies);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let ids = |page: &crate::catalog::FilterPage| {
            page.rows
                .iter()
                .map(|row| row.session.id.clone())
                .collect::<Vec<_>>()
        };
        // Both pages of one project read; another project's folder is left out.
        let all = backend
            .filter_sessions(&project, Some("x"), None, None, None)
            .await
            .unwrap();
        assert_eq!(ids(&all), ["sub", "later"]);
        assert!(all.next.is_none());
        // A nested worktree holds its own folders, not the checkout around it.
        let worktree = backend
            .filter_sessions(&project, Some("x"), Some("/repo/.wt/a"), None, None)
            .await
            .unwrap();
        assert_eq!(ids(&worktree), ["later"]);
    });
}
