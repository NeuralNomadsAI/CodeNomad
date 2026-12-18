use super::*;

#[tokio::test]
async fn filtered_session_lists_preserve_global_and_project_scope_across_pages_and_block_cross_workspace_handles() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-continuations").await;
    let root = h.root.to_string_lossy().into_owned();

    // 1. Multi-page `project=global&directory=<root>`: OpenCode 2.4.2 native cursor drops
    // `project: "global"`, so the proxy must preserve it across pages via `cn_sl_` handles.
    let (status, headers, page1) = h
        .get_for(
            &h.ws,
            &format!("/api/session?project=global&directory={}&order=desc&limit=1", enc(&root)),
            true,
            Some("pages"),
        )
        .await;
    assert_eq!(status, Status::OK);
    assert_eq!(headers.get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));
    assert_eq!(row_ids(&page1), vec!["ses_owned_global_1"]);
    let next1 = page1["cursor"]["next"].as_str().unwrap().to_owned();
    assert!(is_cn_sl_handle(&next1), "expected cn_sl_ handle, got {next1}");

    // Cross-workspace `cn_sl_` handle replay must fail with 403.
    let (cross_status, _, _) =
        h.get_for(&h.other_ws, &format!("/api/session?cursor={next1}"), true, Some("pages")).await;
    assert_eq!(cross_status, Status::FORBIDDEN);

    // Page 2 continues working even without Git (root `project=global` has `requires_git = false`).
    let (status, _, page2) =
        h.get_for(&h.ws, &format!("/api/session?cursor={next1}&limit=5"), false, Some("pages")).await;
    assert_eq!(status, Status::OK);
    assert_eq!(row_ids(&page2), vec!["ses_owned_global_2"]);
    let expected_native = cursor(json!({
        "directory": root,
        "anchor": {"id": "ses_owned_global_1", "time": 1, "direction": "next"}
    }));
    let page2_upstream =
        reqwest::Url::parse(&format!("http://127.0.0.1/api/session?{}", h.last_query().unwrap())).unwrap();
    assert_eq!(
        page2_upstream.query_pairs().find(|(k, _)| k == "cursor").map(|(_, v)| v.into_owned()).as_deref(),
        Some(expected_native.as_str())
    );
    let prev2 = page2["cursor"]["previous"].as_str().unwrap();
    let next2 = page2["cursor"]["next"].as_str().unwrap();
    assert!(is_cn_sl_handle(prev2));
    assert!(is_cn_sl_handle(next2));

    let (status, _, terminal) = h.get_for(&h.ws, &format!("/api/session?cursor={next2}"), false, Some("pages")).await;
    assert_eq!(status, Status::OK);
    assert_eq!(terminal, json!({"data": [], "cursor": {"previous": null, "next": null}}));

    // 2. Plain directory listing is NOT filtered to global and keeps native cursors unwrapped.
    let (status, _, plain) =
        h.get_for(&h.ws, &format!("/api/session?directory={}&limit=2", enc(&root)), true, Some("pages")).await;
    assert_eq!(status, Status::OK);
    assert_eq!(row_ids(&plain), vec!["ses_owned_global_1", "ses_owned_project_1"]);
    assert_eq!(plain["cursor"]["next"].as_str(), Some(expected_native.as_str()));

    // 3. Project-scoped multi-page listing filters out foreign-clone rows and wraps cursors.
    let (status, _, proj1) = h.get_for(&h.ws, "/api/session?project=proj_owned&limit=2", true, Some("pages")).await;
    assert_eq!(status, Status::OK);
    assert_eq!(row_ids(&proj1), vec!["ses_owned_project_1", "ses_owned_wt_1"]);
    let proj_next = proj1["cursor"]["next"].as_str().unwrap().to_owned();
    assert!(is_cn_sl_handle(&proj_next));
    let (cross_status, _, _) =
        h.get_for(&h.other_ws, &format!("/api/session?cursor={proj_next}"), true, Some("pages")).await;
    assert_eq!(cross_status, Status::FORBIDDEN);

    let (status, _, proj2) =
        h.get_for(&h.ws, &format!("/api/session?cursor={proj_next}&limit=2"), true, Some("pages")).await;
    assert_eq!(status, Status::OK);
    assert_eq!(row_ids(&proj2), vec!["ses_owned_project_2"]);
    let proj_prev = proj2["cursor"]["previous"].as_str().unwrap().to_owned();
    assert!(is_cn_sl_handle(&proj_prev));
    let (status, _, prev_page) =
        h.get_for(&h.ws, &format!("/api/session?cursor={proj_prev}&limit=1"), true, Some("pages")).await;
    assert_eq!(status, Status::OK);
    assert!(row_ids(&prev_page).is_empty());
    assert!(is_cn_sl_handle(prev_page["cursor"]["previous"].as_str().unwrap()));

    // 4. Mixed `project=proj_owned&directory=<root>` keeps only matching directory across pages.
    let (status, _, mixed1) = h
        .get_for(
            &h.ws,
            &format!("/api/session?project=proj_owned&directory={}&limit=1", enc(&root)),
            true,
            Some("pages"),
        )
        .await;
    assert_eq!(status, Status::OK);
    assert_eq!(row_ids(&mixed1), vec!["ses_owned_project_1"]);
    let mixed_next = mixed1["cursor"]["next"].as_str().unwrap().to_owned();
    let (status, _, mixed2) = h.get_for(&h.ws, &format!("/api/session?cursor={mixed_next}"), true, Some("pages")).await;
    assert_eq!(status, Status::OK);
    assert!(row_ids(&mixed2).is_empty(), "linked worktree row must be filtered out of root-scoped mixed continuation");
}

#[tokio::test]
async fn filtered_session_lists_sanitize_malformed_and_error_upstream_responses() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-sanitize").await;
    let root = h.root.to_string_lossy().into_owned();
    let url = format!("/api/session?project=global&directory={}", enc(&root));

    for shape in ["text", "malformed", "array", "no-cursor", "bad-cursor", "error"] {
        let (status, headers, body) = h.get_for(&h.ws, &url, true, Some(shape)).await;
        assert_eq!(status, Status::BAD_GATEWAY, "{shape}");
        assert_eq!(headers.get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));
        assert_eq!(body, json!({"error": "Invalid upstream session list response"}), "{shape}");
    }

    let (status, headers, body) = h.get_for(&h.ws, &url, true, Some("native-error")).await;
    assert_eq!(status, Status::BAD_REQUEST);
    assert_eq!(headers.get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));
    assert_eq!(body, json!({"_tag": "InvalidCursorError", "message": "Invalid session list cursor"}));

    let (status, headers, body) = h.get_for(&h.ws, &url, true, Some("unauthorized-error")).await;
    assert_eq!(status, Status::UNAUTHORIZED);
    assert_eq!(headers.get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));
    assert_eq!(body, json!({"_tag": "UnauthorizedError", "message": "Unauthorized"}));
}
