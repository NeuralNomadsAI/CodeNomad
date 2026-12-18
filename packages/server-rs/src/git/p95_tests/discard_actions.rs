use super::super::{
    discard::{self, Discard, discard},
    routes, test_git_serial,
};
use super::{raw_git, setup_repo};
use axum::{
    Json,
    extract::{Path as Route, State},
    http::StatusCode as Status,
};
use serde_json::{Value, json};

#[tokio::test]
async fn staged_discard_rejects_obstructing_parents_and_unconfirmed_edits() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-discard-guards").await;
    let dir = f.root.join("dir");
    let file = f.root.join("file");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("tracked"), "tracked\n").unwrap();
    std::fs::write(&file, "base\n").unwrap();
    raw_git(&f.root, &["add", "."]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    raw_git(&f.root, &["rm", "dir/tracked"]);
    if dir.is_dir() {
        std::fs::remove_dir(&dir).unwrap();
    }
    std::fs::write(&dir, "unrelated obstruction\n").unwrap();
    std::fs::write(&file, "staged\n").unwrap();
    raw_git(&f.root, &["add", "file"]);
    std::fs::write(&file, "new edit\n").unwrap();
    for (path, message) in [
        ("dir/tracked", "Cannot discard: a parent path is not a directory"),
        ("file", "Changes no longer match the discard confirmation"),
    ] {
        let err = discard::confirmed_discard(
            State(f.app.clone()),
            Route((f.id.clone(), "root".into())),
            Json(discard::ConfirmedDiscard {
                discard: Discard { paths: vec![path.into()], staged: true },
                also_unstaged: Vec::new(),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, Status::CONFLICT);
        assert_eq!(err.1.0["error"], message);
    }
    assert_eq!(std::fs::read_to_string(dir).unwrap(), "unrelated obstruction\n");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "new edit\n");
    assert_eq!(raw_git(&f.root, &["show", ":file"]), "staged");
}

#[tokio::test]
async fn confirmed_discard_rejects_ignored_recreations_and_restores_disclosed_edits() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-confirmed-discard").await;
    std::fs::write(f.root.join(".gitignore"), "/ignored.txt\n").unwrap();
    std::fs::write(f.root.join("ignored.txt"), "committed ignored path\n").unwrap();
    std::fs::write(f.root.join("edited.txt"), "base\n").unwrap();
    raw_git(&f.root, &["add", "-f", ".gitignore", "ignored.txt", "edited.txt"]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    raw_git(&f.root, &["rm", "ignored.txt"]);
    std::fs::write(f.root.join("ignored.txt"), "recreated privately\n").unwrap();
    std::fs::write(f.root.join("edited.txt"), "staged\n").unwrap();
    raw_git(&f.root, &["add", "edited.txt"]);
    std::fs::write(f.root.join("edited.txt"), "  staged\n").unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = listener.local_addr().unwrap();
    let router = routes().with_state(f.app.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = reqwest::Client::new();
    let route = format!("http://{base}/api/workspaces/{}/worktrees/root/git-discard/confirmed", f.id);
    let refused = client
        .post(&route)
        .json(&json!({"paths":["ignored.txt"],"staged":true,"alsoUnstaged":[]}))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), Status::CONFLICT);
    assert_eq!(
        refused.json::<Value>().await.unwrap()["error"],
        "Cannot discard a staged deletion: a worktree entry exists at that path"
    );
    assert_eq!(std::fs::read_to_string(f.root.join("ignored.txt")).unwrap(), "recreated privately\n");
    let status: Vec<Value> = client
        .get(format!("http://{base}/api/workspaces/{}/worktrees/root/git-status?hideWhitespace=1", f.id))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(status.iter().any(|row| row["path"] == "edited.txt" && row["unstagedWhitespaceOnly"] == true));
    let confirmed = client
        .post(&route)
        .json(&json!({"paths":["edited.txt"],"staged":true,"alsoUnstaged":["edited.txt"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(confirmed.status(), Status::OK);
    assert_eq!(std::fs::read_to_string(f.root.join("edited.txt")).unwrap(), "base\n");
    assert_eq!(raw_git(&f.root, &["show", ":edited.txt"]), "base");
    server.abort();
}

#[tokio::test]
async fn discard_restores_unstaged_removes_untracked_handles_staged_and_rejects_directories() {
    let _serial = test_git_serial().await;
    let f = setup_repo("p95-git-discard").await;

    std::fs::write(f.root.join("tracked.txt"), "v1\n").unwrap();
    std::fs::create_dir(f.root.join("sub")).unwrap();
    std::fs::write(f.root.join("sub/nested.txt"), "keep\n").unwrap();
    raw_git(&f.root, &["add", "tracked.txt", "sub/nested.txt"]);
    raw_git(&f.root, &["commit", "--quiet", "-m", "init"]);

    // Stage v2 and write v3 unstaged; unstaged discard restores v2 without losing staged v2.
    std::fs::write(f.root.join("tracked.txt"), "v2\n").unwrap();
    raw_git(&f.root, &["add", "tracked.txt"]);
    std::fs::write(f.root.join("tracked.txt"), "v3\n").unwrap();
    std::fs::write(f.root.join("scratch.txt"), "temp\n").unwrap();

    let res = discard(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        Json(Discard { paths: vec!["tracked.txt".into(), "scratch.txt".into()], staged: false }),
    )
    .await
    .unwrap();
    assert_eq!(res.0["ok"], true);
    assert_eq!(std::fs::read_to_string(f.root.join("tracked.txt")).unwrap(), "v2\n");
    assert!(!f.root.join("scratch.txt").exists());

    // Discarding with staged=true restores tracked.txt all the way back to HEAD (v1) and removes staged new file.
    std::fs::write(f.root.join("new_staged.txt"), "staged\n").unwrap();
    raw_git(&f.root, &["add", "new_staged.txt"]);
    let res = discard(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        Json(Discard { paths: vec!["tracked.txt".into(), "new_staged.txt".into()], staged: true }),
    )
    .await
    .unwrap();
    assert_eq!(res.0["ok"], true);
    assert_eq!(std::fs::read_to_string(f.root.join("tracked.txt")).unwrap(), "v1\n");
    assert!(!f.root.join("new_staged.txt").exists());
    assert_eq!(raw_git(&f.root, &["status", "--porcelain"]), "");

    // Directories are refused.
    let err = discard(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        Json(Discard { paths: vec!["sub".into()], staged: false }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.0, Status::BAD_REQUEST);

    // Non-existent / clean unknown path is refused.
    let err = discard(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        Json(Discard { paths: vec!["does-not-exist.txt".into()], staged: false }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.0, Status::BAD_REQUEST);

    // Leading/trailing whitespace is refused rather than silently trimmed.
    std::fs::write(f.root.join("tracked.txt"), "dirty\n").unwrap();
    let err = discard(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        Json(Discard { paths: vec![" tracked.txt".into()], staged: false }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.0, Status::BAD_REQUEST);
    assert_eq!(std::fs::read_to_string(f.root.join("tracked.txt")).unwrap(), "dirty\n");
    raw_git(&f.root, &["checkout", "--", "tracked.txt"]);

    // Ignored files cannot be discarded.
    std::fs::write(f.root.join(".gitignore"), "ignored.log\n").unwrap();
    std::fs::write(f.root.join("ignored.log"), "keep-me\n").unwrap();
    let err = discard(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        Json(Discard { paths: vec!["ignored.log".into()], staged: false }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.0, Status::BAD_REQUEST);
    assert!(f.root.join("ignored.log").exists());

    // Dash-prefixed filename is handled literally (not as a git option).
    std::fs::write(f.root.join("-weird.txt"), "temp\n").unwrap();
    let res = discard(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        Json(Discard { paths: vec!["-weird.txt".into()], staged: false }),
    )
    .await
    .unwrap();
    assert_eq!(res.0["ok"], true);
    assert!(!f.root.join("-weird.txt").exists());

    // Staged deletion with staged=false is refused and does not resurrect the file from HEAD.
    raw_git(&f.root, &["rm", "--quiet", "tracked.txt"]);
    let err = discard(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        Json(Discard { paths: vec!["tracked.txt".into()], staged: false }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.0, Status::BAD_REQUEST);
    assert!(!f.root.join("tracked.txt").exists());
    // Staged deletion with staged=true restores from HEAD cleanly.
    let res = discard(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        Json(Discard { paths: vec!["tracked.txt".into()], staged: true }),
    )
    .await
    .unwrap();
    assert_eq!(res.0["ok"], true);
    assert_eq!(std::fs::read_to_string(f.root.join("tracked.txt")).unwrap(), "v1\n");

    // Worktree deletion fence returns 409 Conflict.
    let key = crate::worktrees::fence::identity(&f.root);
    let _fence_guard = crate::worktrees::fence::block(std::slice::from_ref(&key)).await.unwrap();
    let err = discard(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        Json(Discard { paths: vec!["tracked.txt".into()], staged: false }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.0, Status::CONFLICT);
}

#[tokio::test]
async fn discard_refuses_staged_submodule_without_deleting_nested_work_and_handles_unborn_head() {
    let _serial = test_git_serial().await;
    let f = setup_repo("p95-git-discard-submodule-unborn").await;

    // Unborn HEAD: staged-added and untracked files can both be discarded safely.
    std::fs::write(f.root.join("first_staged.txt"), "draft\n").unwrap();
    raw_git(&f.root, &["add", "first_staged.txt"]);
    std::fs::write(f.root.join("first_untracked.txt"), "tmp\n").unwrap();
    let res = discard(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        Json(Discard { paths: vec!["first_staged.txt".into(), "first_untracked.txt".into()], staged: true }),
    )
    .await
    .unwrap();
    assert_eq!(res.0["ok"], true);
    assert!(!f.root.join("first_staged.txt").exists());
    assert!(!f.root.join("first_untracked.txt").exists());

    // Create a nested git repo (gitlink) with uncommitted work and stage it in the superproject.
    let nested = f.root.join("nested-sub");
    std::fs::create_dir(&nested).unwrap();
    raw_git(&nested, &["init", "--quiet"]);
    raw_git(&nested, &["config", "user.name", "Fixture"]);
    raw_git(&nested, &["config", "user.email", "fixture@invalid"]);
    raw_git(&nested, &["config", "commit.gpgSign", "false"]);
    std::fs::write(nested.join("base.txt"), "committed\n").unwrap();
    raw_git(&nested, &["add", "base.txt"]);
    raw_git(&nested, &["commit", "--quiet", "-m", "sub init"]);
    std::fs::write(nested.join("wip.txt"), "uncommitted work\n").unwrap();
    raw_git(&f.root, &["add", "nested-sub"]);

    // Discarding the staged gitlink must be refused and leave uncommitted work untouched.
    let err = discard(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        Json(Discard { paths: vec!["nested-sub".into()], staged: true }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.0, Status::BAD_REQUEST);
    assert_eq!(std::fs::read_to_string(nested.join("wip.txt")).unwrap(), "uncommitted work\n");
}
