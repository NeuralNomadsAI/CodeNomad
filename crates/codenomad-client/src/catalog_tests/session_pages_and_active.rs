use super::{Server, reply, run};
use crate::backend::Backend;
use serde_json::json;

#[test]
fn malformed_catalogue_data_is_not_a_terminal_session_page() {
    run(async {
        let route = "GET /workspaces/workspace/instance/api/session?directory=%2Ftrial&parentID=null&limit=200&order=desc";
        let server = Server::start(vec![
            reply(route, None, 200, json!({"data":[], "cursor":[]})),
            reply(
                route,
                None,
                200,
                json!({"data":[{"id":"ses_a","location":{"directory":"/trial"},"parentID":false}]}),
            ),
            reply(route, None, 200, json!({"data":[], "cursor":{}})),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        assert!(backend.sessions(&project, None).await.is_err());
        assert!(backend.sessions(&project, None).await.is_err());
        assert!(
            backend
                .sessions(&project, None)
                .await
                .unwrap()
                .next
                .is_none()
        );
    });
}

#[test]
fn sessions_requests_root_only_desc_and_cursor_limit_continuations() {
    run(async {
        let server = Server::start(vec![
            reply(
                "GET /workspaces/workspace/instance/api/session?directory=%2Ftrial&parentID=null&limit=200&order=desc",
                None,
                200,
                json!({
                    "data": [
                        {
                            "id": "ses_arch_mission",
                            "title": "Mission · Sync serveur Rust · dev",
                            "parentID": null,
                            "location": {"directory": "/trial"},
                            "time": {"created": 10, "updated": 300, "archived": 350}
                        },
                        {
                            "id": "ses_active_mission",
                            "title": "Mission · Sync serveur Rust · dev",
                            "parentID": null,
                            "location": {"directory": "/trial"},
                            "time": {"created": 10, "updated": 290}
                        }
                    ],
                    "cursor": {"next": "page-2-cursor"}
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?cursor=page-2-cursor&limit=200",
                None,
                200,
                json!({
                    "data": [
                        {
                            "id": "ses_backlog",
                            "title": "backlog",
                            "parentID": null,
                            "location": {"directory": "/trial"},
                            "time": {"created": 1, "updated": 100}
                        }
                    ],
                    "cursor": {}
                }),
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        let page1 = backend.sessions(&project, None).await.unwrap();
        assert_eq!(page1.rows.len(), 2);
        assert_eq!(page1.next.as_deref(), Some("page-2-cursor"));
        assert!(backend.is_session_archived(&project, "ses_arch_mission"));
        assert!(!backend.is_session_archived(&project, "ses_active_mission"));

        let page2 = backend
            .sessions(&project, page1.next.as_deref())
            .await
            .unwrap();
        assert_eq!(page2.rows.len(), 1);
        assert_eq!(page2.rows[0].id, "ses_backlog");
        assert!(page2.next.is_none());
        assert!(!backend.is_session_archived(&project, "ses_backlog"));
    });
}

#[test]
fn all_member_directory_pages_record_children_across_rootless_and_continuation_pages() {
    run(async {
        let server = Server::start(vec![
            reply(
                "GET /workspaces/workspace/instance/api/session?directory=%2Ftrial&limit=200&order=desc",
                None,
                200,
                json!({
                    "data": [
                        {
                            "id": "ses_child_new",
                            "title": "Recent child",
                            "parentID": "ses_root",
                            "location": {"directory": "/trial"},
                            "time": {"created": 20, "updated": 400}
                        },
                        {
                            "id": "ses_cn_schedule_ignore",
                            "title": "Scheduled",
                            "parentID": "ses_root",
                            "location": {"directory": "/trial"},
                            "time": {"created": 21, "updated": 399}
                        }
                    ],
                    "cursor": {"next": "page-2"}
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?cursor=page-2&limit=200",
                None,
                200,
                json!({
                    "data": [
                        {
                            "id": "ses_root",
                            "title": "Main task",
                            "parentID": null,
                            "location": {"directory": "/trial"},
                            "time": {"created": 10, "updated": 300}
                        },
                        {
                            "id": "ses_fork",
                            "fork": {"sessionID": "ses_root", "boundary": {"type": "through", "messageID": "msg_answer"}},
                            "location": {"directory": "/trial"},
                            "time": {"created": 15, "updated": 250}
                        },
                        {
                            "id": "ses_child_old",
                            "title": "Older child",
                            "parentID": "ses_root",
                            "location": {"directory": "/trial"},
                            "time": {"created": 11, "updated": 200}
                        }
                    ],
                    "cursor": {}
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session?directory=%2Ftrial&limit=200&order=desc",
                None,
                200,
                json!({
                    "data": [
                        {
                            "id": "ses_foreign_child",
                            "title": "Foreign",
                            "parentID": "ses_root",
                            "location": {"directory": "/elsewhere"},
                            "time": {"created": 30, "updated": 500}
                        }
                    ],
                    "cursor": {}
                }),
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        // Rootless page 1 keeps cursor open and records its child immediately.
        let page1 = backend
            .session_page_with_mode(&project, "/trial", None, false)
            .await
            .unwrap();
        assert!(page1.rows.is_empty());
        assert_eq!(page1.next.as_deref(), Some("page-2"));
        let children1 = backend.session_children(&project, "ses_root");
        assert_eq!(
            children1.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            vec!["ses_child_new"]
        );

        // The source and its fork are both roots. Only parentID attaches a child.
        let page2 = backend
            .session_page_with_mode(&project, "/trial", page1.next.as_deref(), false)
            .await
            .unwrap();
        assert_eq!(
            page2.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["ses_root", "ses_fork"]
        );
        assert!(page2.next.is_none());
        let children2 = backend.session_children(&project, "ses_root");
        assert_eq!(
            children2.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            vec!["ses_child_new", "ses_child_old"]
        );

        // Foreign directory members are rejected without polluting session_children.
        assert!(
            backend
                .session_page_with_mode(&project, "/trial", None, false)
                .await
                .is_err()
        );
        let children_after_err = backend.session_children(&project, "ses_root");
        assert_eq!(
            children_after_err
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            vec!["ses_child_new", "ses_child_old"]
        );
    });
}

#[test]
fn active_sessions_reads_running_ids_and_excludes_schedule_carriers() {
    run(async {
        let server = Server::start(vec![
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_android": {},
                        "ses_cn_schedule_carrier": {}
                    },
                    "nextCursor": "opaque-tok-1"
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1&after=opaque-tok-1",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_m12": { "type": "running" }
                    }
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_early": {}
                    },
                    "incomplete": true,
                    "nextCursor": "opaque-tok-2"
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1&after=opaque-tok-2",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_late": {}
                    }
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_page1": {}
                    },
                    "nextCursor": "opaque-tok-3"
                }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1&after=opaque-tok-3",
                None,
                503,
                json!({ "error": "temporary" }),
            ),
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1&after=opaque-tok-3",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_page2": {}
                    }
                }),
            ),
            // Unacknowledged response (e.g. TS proxy that ignores `?paginated=1`) stays positive-only.
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1",
                None,
                200,
                json!({
                    "data": {
                        "ses_legacy_proxy": {}
                    }
                }),
            ),
            // Malformed `nextCursor` (empty string) must never look terminal/complete.
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_empty_cursor": {}
                    },
                    "nextCursor": ""
                }),
            ),
            // Malformed `nextCursor` (wrong type) must never look terminal/complete.
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_bad_cursor_type": {}
                    },
                    "nextCursor": 123
                }),
            ),
            // Malformed `incomplete` field must never look complete.
            reply(
                "GET /workspaces/workspace/instance/api/session/active?paginated=1",
                None,
                200,
                json!({
                    "paginated": true,
                    "data": {
                        "ses_bad_incomplete": {}
                    },
                    "incomplete": "yes"
                }),
            ),
        ]);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let project = crate::catalog::Project {
            id: "workspace".into(),
            path: "/trial".into(),
            temporary: false,
        };
        let active = backend.active_sessions(&project).await.unwrap();
        assert!(active.complete);
        assert!(active.next_cursor.is_none());
        assert!(!active.had_unresolved);
        assert!(active.ids.contains("ses_m12"));
        assert!(active.ids.contains("ses_android"));
        assert!(!active.ids.contains("ses_cn_schedule_carrier"));
        assert_eq!(active.ids.len(), 2);

        let partial = backend.active_sessions(&project).await.unwrap();
        assert!(
            !partial.complete,
            "unresolved ownership on an early page must not be erased by a clean final page"
        );
        assert!(partial.had_unresolved);
        assert!(partial.next_cursor.is_none());
        assert!(partial.ids.contains("ses_early"));
        assert!(partial.ids.contains("ses_late"));
        assert_eq!(partial.ids.len(), 2);

        // When a later page fails transiently, preserve its cursor so the caller resumes
        // instead of restarting from page 1.
        let interrupted = backend.active_sessions(&project).await.unwrap();
        assert!(!interrupted.complete);
        assert!(!interrupted.had_unresolved);
        assert_eq!(interrupted.next_cursor.as_deref(), Some("opaque-tok-3"));
        assert!(interrupted.ids.contains("ses_page1"));

        let resumed = backend
            .active_sessions_from(&project, interrupted.next_cursor.as_deref())
            .await
            .unwrap();
        assert!(resumed.complete);
        assert!(resumed.next_cursor.is_none());
        assert!(resumed.ids.contains("ses_page2"));

        let unacked = backend.active_sessions(&project).await.unwrap();
        assert!(
            !unacked.complete,
            "unacknowledged proxy response must stay positive-only"
        );
        assert!(unacked.had_unresolved);
        assert!(unacked.next_cursor.is_none());
        assert!(unacked.ids.contains("ses_legacy_proxy"));

        let empty_cursor = backend.active_sessions(&project).await.unwrap();
        assert!(
            !empty_cursor.complete,
            "empty nextCursor must not look terminal"
        );
        assert!(empty_cursor.had_unresolved);
        assert!(empty_cursor.next_cursor.is_none());
        assert!(empty_cursor.ids.contains("ses_empty_cursor"));

        let bad_cursor = backend.active_sessions(&project).await.unwrap();
        assert!(
            !bad_cursor.complete,
            "non-string nextCursor must not look terminal"
        );
        assert!(bad_cursor.had_unresolved);
        assert!(bad_cursor.next_cursor.is_none());
        assert!(bad_cursor.ids.contains("ses_bad_cursor_type"));

        let bad_incomplete = backend.active_sessions(&project).await.unwrap();
        assert!(
            !bad_incomplete.complete,
            "non-boolean incomplete must not look complete"
        );
        assert!(bad_incomplete.had_unresolved);
        assert!(bad_incomplete.next_cursor.is_none());
        assert!(bad_incomplete.ids.contains("ses_bad_incomplete"));
    });
}
