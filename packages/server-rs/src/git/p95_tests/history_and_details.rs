use super::super::{GitTiming, TWO_MIB, history, test_git_serial, with_timing};
#[cfg(unix)]
use super::raw_git_with_stdin;
use super::{raw_git, setup_repo};
use axum::{
    extract::{Path as Route, State},
    http::StatusCode as Status,
};
use serde_json::{Value, json};
use std::sync::Arc;

#[cfg(unix)]
#[tokio::test]
async fn malformed_history_path_never_aliases_a_utf8_filename() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-history-invalid-path").await;
    std::fs::write(f.root.join("bad-\u{fffd}"), "different file\n").unwrap();
    raw_git(&f.root, &["add", "."]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    let parent = raw_git(&f.root, &["rev-parse", "HEAD"]);
    // Build the non-UTF-8 tree entry directly in Git's object database so the test works on
    // UTF-8-enforcing filesystems such as macOS APFS while exercising the same Git history path.
    let mut tree_input = raw_git(&f.root, &["ls-tree", "-z", &parent]).into_bytes();
    if !tree_input.is_empty() && !tree_input.ends_with(&[0]) {
        tree_input.push(0);
    }
    let blob = raw_git_with_stdin(&f.root, &["hash-object", "-w", "--stdin"], b"invalid filename\n");
    tree_input.extend_from_slice(format!("100644 blob {blob}\t").as_bytes());
    tree_input.extend_from_slice(b"bad-\xff\0");
    let tree = raw_git_with_stdin(&f.root, &["mktree", "-z"], &tree_input);
    let id = raw_git_with_stdin(&f.root, &["commit-tree", &tree, "-p", &parent, "-m", "invalid name"], b"");
    raw_git(&f.root, &["update-ref", "HEAD", &id]);
    let err = history::commit_details(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into(), id)),
        axum::extract::Query(serde_json::from_value(json!({"path":"bad-\u{fffd}"})).unwrap()),
    )
    .await
    .unwrap_err();
    assert_eq!(err.1.0["error"], "Git returned a filename that cannot be represented as UTF-8");
}

#[tokio::test]
async fn history_and_commit_details_reuse_verified_common_dir_and_raw_diff_tree() {
    let _serial = test_git_serial().await;
    let f = setup_repo("p95-git-history-calls").await;
    std::fs::write(f.root.join("note.txt"), "v1\n").unwrap();
    raw_git(&f.root, &["add", "note.txt"]);
    raw_git(&f.root, &["commit", "--quiet", "-m", "first"]);
    std::fs::write(f.root.join("note.txt"), "v2\n").unwrap();
    raw_git(&f.root, &["add", "note.txt"]);
    raw_git(&f.root, &["commit", "--quiet", "-m", "second"]);
    let second = raw_git(&f.root, &["rev-parse", "HEAD"]);
    raw_git(&f.root, &["mv", "note.txt", "renamed.txt"]);
    raw_git(&f.root, &["commit", "--quiet", "-m", "rename"]);
    let third = raw_git(&f.root, &["rev-parse", "HEAD"]);

    // Warm the worktree inventory cache.
    let _ = history::history(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
    )
    .await
    .unwrap();

    // 1. Paginated history read with explicit head: 3 git calls (verify, branch, log),
    // never spawning rev-parse --git-common-dir twice.
    let page_timing = Arc::new(GitTiming::default());
    let page = with_timing(
        page_timing.clone(),
        history::history(
            State(f.app.clone()),
            Route((f.id.clone(), "root".into())),
            axum::extract::Query(serde_json::from_value(json!({"head": third, "offset": 1})).unwrap()),
        ),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(page["commits"].as_array().unwrap().len(), 2);
    assert_eq!(page["commits"][0]["subject"], "second");
    assert_eq!(page_timing.calls(), 3, "paginated history should run 3 git calls, not 5");

    // 2. Commit summary (no path): 3 git calls (verify, show, diff-tree --name-status).
    let summary_timing = Arc::new(GitTiming::default());
    let summary = with_timing(
        summary_timing.clone(),
        history::commit_details(
            State(f.app.clone()),
            Route((f.id.clone(), "root".into(), second.clone())),
            axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
        ),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(summary["files"], json!([{"path": "note.txt", "originalPath": null, "status": "M"}]));
    assert_eq!(summary_timing.calls(), 3, "commit summary should run 3 git calls, not 5");

    // 3. Commit file diff (modified): 5 git calls (verify, show, diff-tree --raw, cat-file before & after),
    // eliminating 2x rev-parse --git-common-dir and 2x ls-tree.
    let diff_timing = Arc::new(GitTiming::default());
    let diff = with_timing(
        diff_timing.clone(),
        history::commit_details(
            State(f.app.clone()),
            Route((f.id.clone(), "root".into(), second.clone())),
            axum::extract::Query(serde_json::from_value(json!({"path": "note.txt"})).unwrap()),
        ),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(diff["before"], "v1\n");
    assert_eq!(diff["after"], "v2\n");
    assert_eq!(diff_timing.calls(), 5, "commit file diff should run 5 git calls, not 9");

    // 4. Pure rename (R100, identical mode & oid): 4 git calls (reads the shared blob once).
    let rename_timing = Arc::new(GitTiming::default());
    let rename = with_timing(
        rename_timing.clone(),
        history::commit_details(
            State(f.app.clone()),
            Route((f.id.clone(), "root".into(), third.clone())),
            axum::extract::Query(serde_json::from_value(json!({"path": "renamed.txt"})).unwrap()),
        ),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(rename["before"], "v2\n");
    assert_eq!(rename["after"], "v2\n");
    assert_eq!(rename_timing.calls(), 4, "pure rename should read the shared blob once (4 git calls)");

    // 5. Large-commit fallback: when `--raw --full-index` truncates at `raw_diff_cap`, falls back
    // to `--name-status` + `ls-tree`/`cat-file` and preserves exact diff contents.
    let fallback = history::commit_details_with_cap(
        f.app.clone(),
        f.id.clone(),
        "root".into(),
        second.clone(),
        Some("note.txt".into()),
        32,
    )
    .await
    .unwrap()
    .0;
    assert_eq!(fallback["before"], "v1\n");
    assert_eq!(fallback["after"], "v2\n");

    // 6. Alternates security check: adding objects/info/alternates immediately engages reachability
    // enforcement via tree.common_dir() and rejects an unreachable commit from an alternate store.
    let alt_repo = f.dir.join("alt-source");
    std::fs::create_dir_all(&alt_repo).unwrap();
    raw_git(&alt_repo, &["init", "-b", "main"]);
    raw_git(&alt_repo, &["config", "user.email", "alt@example.com"]);
    raw_git(&alt_repo, &["config", "user.name", "Alt"]);
    std::fs::write(alt_repo.join("secret.txt"), "foreign\n").unwrap();
    raw_git(&alt_repo, &["add", "secret.txt"]);
    raw_git(&alt_repo, &["commit", "--quiet", "-m", "foreign"]);
    let foreign_commit = raw_git(&alt_repo, &["rev-parse", "HEAD"]);
    let alt_objects = dunce::canonicalize(alt_repo.join(".git").join("objects")).unwrap();
    std::fs::create_dir_all(f.root.join(".git/objects/info")).unwrap();
    std::fs::write(
        f.root.join(".git/objects/info/alternates"),
        format!("{}\n", alt_objects.to_string_lossy().replace('\\', "/")),
    )
    .unwrap();
    let err = history::commit_details(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into(), foreign_commit)),
        axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
    )
    .await
    .unwrap_err();
    assert_eq!(err.0, Status::BAD_REQUEST);
    let reachable = history::commit_details(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into(), second)),
        axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(reachable["files"][0]["path"], "note.txt");
}

#[tokio::test]
async fn git_server_history_shows_image_named_symlinks_as_target_text() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-link-history").await;
    std::fs::write(f.root.join("target"), "art/logo.png").unwrap();
    let blob = raw_git(&f.root, &["hash-object", "-w", "target"]);
    raw_git(&f.root, &["update-index", "--add", "--cacheinfo", &format!("120000,{blob},logo.png")]);
    raw_git(&f.root, &["commit", "-qm", "link"]);
    let head = raw_git(&f.root, &["rev-parse", "HEAD"]);
    for cap in [TWO_MIB, 32] {
        let diff = history::commit_details_with_cap(
            f.app.clone(),
            f.id.clone(),
            "root".into(),
            head.clone(),
            Some("logo.png".into()),
            cap,
        )
        .await
        .unwrap()
        .0;
        assert_eq!(diff["after"], "art/logo.png", "raw diff cap {cap}");
        assert!(diff.get("image").is_none());
    }
}

#[tokio::test]
async fn git_history_single_wave_handles_normal_and_unborn_head() {
    let _serial = test_git_serial().await;
    let f = setup_repo("p95-git-history-single-wave").await;

    // 1. Unborn HEAD returns head: null, empty commits, hasMore: false, and current branch name.
    let unborn = history::history(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(unborn["head"], Value::Null);
    assert_eq!(unborn["commits"], json!([]));
    assert_eq!(unborn["hasMore"], false);
    assert!(unborn["branch"].as_str().is_some_and(|b| !b.is_empty()));

    // 2. Normal repo with head=None, offset=0 resolves head from the first log commit in 1 wave (2 git calls).
    std::fs::write(f.root.join("a.txt"), "one\n").unwrap();
    raw_git(&f.root, &["add", "a.txt"]);
    raw_git(&f.root, &["commit", "--quiet", "-m", "first"]);
    std::fs::write(f.root.join("a.txt"), "two\n").unwrap();
    raw_git(&f.root, &["add", "a.txt"]);
    raw_git(&f.root, &["commit", "--quiet", "-m", "second"]);
    let expected_head = raw_git(&f.root, &["rev-parse", "HEAD"]);

    let timing = Arc::new(GitTiming::default());
    let trace = Arc::new(std::sync::Mutex::new(Vec::new()));
    let page = crate::worktrees::fence_test_trace::REQUEST
        .scope(
            ("hist-wave", trace.clone()),
            with_timing(
                timing.clone(),
                history::history(
                    State(f.app.clone()),
                    Route((f.id.clone(), "root".into())),
                    axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
                ),
            ),
        )
        .await
        .unwrap()
        .0;
    assert_eq!(page["head"], expected_head);
    assert_eq!(page["hasMore"], false);
    let commits = page["commits"].as_array().unwrap();
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0]["id"], expected_head);
    assert_eq!(commits[0]["subject"], "second");
    assert_eq!(commits[1]["subject"], "first");
    assert_eq!(timing.calls(), 2, "initial git-history page must run only log + branch (no rev-parse)");
    assert!(
        !trace.lock().unwrap().iter().any(|line| line == "hist-wave git command rev-parse"),
        "initial git-history page must not spawn rev-parse HEAD"
    );
}
