use super::*;

#[tokio::test]
async fn bracket_only_location_directory_is_rejected_with_400() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-bracket-only").await;
    let root = h.root.to_string_lossy().into_owned();
    let linked = h.linked.to_string_lossy().into_owned();
    let foreign = h.foreign.to_string_lossy().into_owned();

    // Bracket-only `location[directory]` without `project` or `cursor` must fail with 400
    // (never admitted or rewritten into `directory`).
    for suffix in [
        format!("/api/session?location%5Bdirectory%5D={}", enc(&root)),
        format!("/api/session?location%5Bdirectory%5D={}", enc(&linked)),
        format!("/api/session?location%5Bdirectory%5D={}", enc(&foreign)),
        format!("/api/session?directory={}&location%5Bdirectory%5D={}", enc(&root), enc(&root)),
    ] {
        let (status, _) = h.get(&suffix, true).await;
        assert_eq!(status, Status::BAD_REQUEST, "{suffix}");
    }
    assert_eq!(h.query_count(), 0, "rejected bracket-only requests must not hit upstream");

    // `project=global` with bracket-only `location[directory]` or `subpath` stays 403.
    for suffix in [
        format!("/api/session?project=global&location%5Bdirectory%5D={}", enc(&root)),
        "/api/session?project=global".into(),
        "/api/session?project=global&subpath=repo".into(),
        format!("/api/session?project=global&directory={}&subpath=sub", enc(&root)),
    ] {
        let (status, _) = h.get(&suffix, true).await;
        assert_eq!(status, Status::FORBIDDEN, "{suffix}");
    }
    assert_eq!(h.query_count(), 0);

    // Trailing-slash session list injects native `directory` rather than `location[directory]`.
    let (status, _) = h.get("/api/session/", true).await;
    assert_eq!(status, Status::OK);
    let trailing_url =
        reqwest::Url::parse(&format!("http://127.0.0.1/api/session?{}", h.last_query().unwrap())).unwrap();
    let pairs: Vec<_> = trailing_url.query_pairs().into_owned().collect();
    assert!(pairs.iter().any(|(k, v)| k == "directory" && v == &root), "{pairs:?}");
    assert!(!pairs.iter().any(|(k, _)| k == "location[directory]"), "{pairs:?}");
}

#[tokio::test]
async fn cold_cache_git_loss_narrows_owned_project_and_rejects_foreign_project() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-cold-git-loss").await;
    let root = h.root.to_string_lossy().into_owned();
    let linked = h.linked.to_string_lossy().into_owned();

    assert!(!crate::worktrees::is_inventory_warm(&h.app, &h.ws), "inventory cache must start cold");

    // Non-root directory lists on a cold cache with Git unavailable must fail with 403
    // before admission (never hitting owns_checked / MissingGit -> 502).
    for suffix in [
        format!("/api/session?directory={}", enc(&linked)),
        format!("/api/session?project=global&directory={}", enc(&linked)),
        format!("/api/session?project=proj_owned&directory={}", enc(&linked)),
    ] {
        let (status, _) = h.get(&suffix, false).await;
        assert_eq!(status, Status::FORBIDDEN, "cold-cache non-root must return 403: {suffix}");
    }
    assert_eq!(h.query_count(), 0);
    assert_eq!(h.project_request_count(), 0);
    assert!(!crate::worktrees::is_inventory_warm(&h.app, &h.ws), "admission must not warm inventory on cold Git loss");

    // Forbidden `project=global` forms with Git unavailable (even when `/api/project` includes
    // `{"id": "global", "canonical": root}`) must fail with 403 and zero upstream requests.
    for suffix in [
        "/api/session?project=global".into(),
        format!("/api/session?project=global&location%5Bdirectory%5D={}", enc(&root)),
        "/api/session?project=global&subpath=.".into(),
        format!("/api/session?project=global&directory={}&subpath=.", enc(&root)),
        format!("/api/session?project=global&directory={}&subpath=", enc(&root)),
    ] {
        let (status, _) = h.get(&suffix, false).await;
        assert_eq!(status, Status::FORBIDDEN, "forbidden project=global must return 403: {suffix}");
    }
    assert_eq!(h.query_count(), 0);
    assert_eq!(h.project_request_count(), 0, "forbidden project=global must never query /api/project");

    // No prior warm Git scan: owned project narrows cleanly on cold Git loss.
    let (status, _) = h.get("/api/session?project=proj_owned&limit=25", false).await;
    assert_eq!(status, Status::OK);
    let narrowed_url =
        reqwest::Url::parse(&format!("http://127.0.0.1/api/session?{}", h.last_query().unwrap())).unwrap();
    let pairs: Vec<_> = narrowed_url.query_pairs().into_owned().collect();
    assert!(!pairs.iter().any(|(k, _)| k == "project"), "must drop project: {pairs:?}");
    assert!(pairs.iter().any(|(k, v)| k == "directory" && v == &root), "must target exact root: {pairs:?}");
    assert!(pairs.iter().any(|(k, v)| k == "limit" && v == "25"), "must preserve pagination params: {pairs:?}");

    // Owned project with exact-root directory also narrows cleanly on cold Git loss.
    let (status, _) = h.get(&format!("/api/session?project=proj_owned&directory={}", enc(&root)), false).await;
    assert_eq!(status, Status::OK);

    // Foreign project is rejected on cold Git loss.
    let before = h.query_count();
    let (status, _) = h.get("/api/session?project=proj_foreign", false).await;
    assert_eq!(status, Status::FORBIDDEN);
    assert_eq!(h.query_count(), before);
}

#[tokio::test]
async fn cached_worktrees_and_cursors_do_not_survive_git_loss() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-git-loss").await;
    let root = h.root.to_string_lossy().into_owned();
    let linked = h.linked.to_string_lossy().into_owned();
    let foreign = h.foreign.to_string_lossy().into_owned();

    // Warm the 10-second worktree inventory cache with Git available.
    let (status, _) = h.get(&format!("/api/session?directory={}", enc(&linked)), true).await;
    assert_eq!(status, Status::OK);
    let (status, _) = h.get(&format!("/api/session?project=global&directory={}", enc(&linked)), true).await;
    assert_eq!(status, Status::OK);
    let (status, _, proj_page1) = h.get_for(&h.ws, "/api/session?project=proj_owned", true, Some("pages")).await;
    assert_eq!(status, Status::OK);
    let proj_cn_sl = proj_page1["cursor"]["next"].as_str().unwrap().to_owned();
    assert!(is_cn_sl_handle(&proj_cn_sl));

    let wt_global_cursor = cursor(json!({
        "project": "global",
        "directory": linked,
        "anchor": {"id": "ses_1", "time": 1, "direction": "next"}
    }));
    let wt_dir_cursor = cursor(json!({
        "directory": linked,
        "anchor": {"id": "ses_1", "time": 1, "direction": "next"}
    }));
    let root_global_cursor = cursor(json!({
        "project": "global",
        "directory": root,
        "anchor": {"id": "ses_1", "time": 1, "direction": "next"}
    }));
    let root_dir_cursor = cursor(json!({
        "directory": root,
        "anchor": {"id": "ses_1", "time": 1, "direction": "next"}
    }));
    let proj_cursor = cursor(json!({
        "project": "proj_owned",
        "anchor": {"id": "ses_1", "time": 1, "direction": "next"}
    }));

    // With Git available, worktree cursor succeeds and strips caller-supplied foreign `directory`.
    let (status, _) = h.get(&format!("/api/session?cursor={wt_global_cursor}&directory={}", enc(&foreign)), true).await;
    assert_eq!(status, Status::OK);
    assert_eq!(h.last_query().as_deref(), Some(format!("cursor={wt_global_cursor}").as_str()));

    // Whitespace-padded cursor directories are rejected even with Git available.
    for padded in [
        cursor(
            json!({"project":"global","directory":format!("{root} "),"anchor":{"id":"ses_1","time":1,"direction":"next"}}),
        ),
        cursor(json!({"directory":format!("{root} "),"anchor":{"id":"ses_1","time":1,"direction":"next"}})),
        cursor(json!({"directory":format!("{linked} "),"anchor":{"id":"ses_1","time":1,"direction":"next"}})),
    ] {
        let (status, _) = h.get(&format!("/api/session?cursor={padded}"), true).await;
        assert_eq!(status, Status::FORBIDDEN, "padded cursor must be rejected");
    }

    let queries_before_git_loss = h.query_count();

    // Lose Git while the worktree cache is still warm: all non-root directory lists and
    // non-root / project / `cn_sl_` cursors MUST fail with 403 without dispatching upstream.
    for suffix in [
        format!("/api/session?directory={}", enc(&linked)),
        format!("/api/session?project=global&directory={}", enc(&linked)),
        format!("/api/session?project=proj_owned&directory={}", enc(&linked)),
        format!("/api/session?cursor={proj_cursor}"),
        format!("/api/session?cursor={proj_cn_sl}"),
        format!("/api/session?cursor={wt_global_cursor}"),
        format!("/api/session?cursor={wt_dir_cursor}"),
    ] {
        let (status, _) = h.get(&suffix, false).await;
        assert_eq!(status, Status::FORBIDDEN, "must reject after Git loss: {suffix}");
    }
    assert_eq!(h.query_count(), queries_before_git_loss, "rejected requests must not hit upstream");

    // Exact-root directory lists and cursors continue working without Git.
    for suffix in [
        format!("/api/session?directory={}", enc(&root)),
        format!("/api/session?project=global&directory={}", enc(&root)),
        format!("/api/session?cursor={root_global_cursor}"),
        format!("/api/session?cursor={root_dir_cursor}"),
    ] {
        let (status, _) = h.get(&suffix, false).await;
        assert_eq!(status, Status::OK, "exact root must remain allowed after Git loss: {suffix}");
    }
    assert_eq!(h.query_count(), queries_before_git_loss + 4);
}

#[tokio::test]
async fn malformed_queries_and_root_aliases_validate_before_admission() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-intake-order").await;
    let root = h.root.to_string_lossy().into_owned();
    let linked = h.linked.to_string_lossy().into_owned();
    let foreign = h.foreign.to_string_lossy().into_owned();

    assert!(!crate::worktrees::is_inventory_warm(&h.app, &h.ws), "inventory cache must start cold");

    // Malformed `project`/`subpath` with non-root or foreign `directory` must fail with 400
    // before Git probing or worktree admission, regardless of Git availability.
    for dir in [&linked, &foreign] {
        let encoded = enc(dir);
        for git_available in [false, true] {
            for suffix in [
                format!("/api/session?subpath=foo&directory={encoded}"),
                format!("/api/session?project=&directory={encoded}"),
                format!("/api/session?project=a&project=b&directory={encoded}"),
                format!("/api/session?project=proj_owned&subpath=..%2Fescape&directory={encoded}"),
                format!("/api/session?project=proj_owned&subpath=a&subpath=b&directory={encoded}"),
            ] {
                let (status, _) = h.get(&suffix, git_available).await;
                assert_eq!(status, Status::BAD_REQUEST, "git={git_available} {suffix}");
            }
        }
    }

    // Statically forbidden `project=global` with non-root directory must fail with 403
    // before Git probing or worktree admission, regardless of Git availability.
    for git_available in [false, true] {
        for suffix in [
            format!("/api/session?project=global&location%5Bdirectory%5D={}", enc(&linked)),
            format!("/api/session?project=global&directory={}&subpath=.", enc(&linked)),
            format!("/api/session?project=global&location%5Bdirectory%5D={}", enc(&foreign)),
        ] {
            let (status, _) = h.get(&suffix, git_available).await;
            assert_eq!(status, Status::FORBIDDEN, "git={git_available} {suffix}");
        }
    }

    // Canonical root aliases (`req_dir != req.opened`, e.g. trailing slash or Windows `/`
    // separator) must not bypass the cold-cache Git-loss gate into `owns_proof` (`MissingGit -> 502`).
    let mut root_aliases = vec![format!("{root}/"), format!("{root}/.")];
    let slash_alias = root.replace('\\', "/");
    if slash_alias != root {
        root_aliases.push(slash_alias);
    }
    for alias in root_aliases {
        let encoded = enc(&alias);
        for suffix in [
            format!("/api/session?directory={encoded}"),
            format!("/api/session?project=global&directory={encoded}"),
            format!("/api/session?project=proj_owned&directory={encoded}"),
        ] {
            let (status, _) = h.get(&suffix, false).await;
            assert_eq!(status, Status::FORBIDDEN, "cold-cache root alias must return 403: {suffix}");
        }
    }

    assert!(!crate::worktrees::is_inventory_warm(&h.app, &h.ws), "rejected queries must leave inventory cold");
    assert_eq!(h.query_count(), 0);
    assert_eq!(h.project_request_count(), 0);
}
