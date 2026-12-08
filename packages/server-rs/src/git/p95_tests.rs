//! Integration tests for `git-discard` and `git-commit-amend`.
use super::{
    discard::{Discard, discard},
    *,
};
use crate::{App, Workspace, auth, files, opencode, settings};
use axum::{
    Router,
    extract::Request,
    response::{IntoResponse, Response},
    routing::any,
};
use std::{path::PathBuf, sync::Arc, time::Duration};
use uuid::Uuid;

fn raw_git(dir: &Path, args: &[&str]) -> String {
    let mut cmd = std::process::Command::new("git");
    cmd.current_dir(dir).args(args);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().to_ascii_uppercase().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    let out = cmd
        .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

async fn fake_native(State(root): State<PathBuf>, req: Request) -> Response {
    match req.uri().path() {
        "/api/location" => Json(json!({
            "directory": root,
            "project": {"id": "proj_git_p95", "directory": root, "canonical": root}
        }))
        .into_response(),
        "/api/worktree" => Json(json!([{"directory": root}])).into_response(),
        "/api/worktree/refresh" => Status::NO_CONTENT.into_response(),
        _ => Status::NOT_FOUND.into_response(),
    }
}

struct RepoFixture {
    dir: PathBuf,
    root: PathBuf,
    app: Shared,
    id: String,
    http: tokio::task::JoinHandle<()>,
}

impl Drop for RepoFixture {
    fn drop(&mut self) {
        self.http.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn setup_repo(label: &str) -> RepoFixture {
    let dir = crate::shared::test_dir(label);
    let repo = dir.join("repo");
    let empty_hooks = dir.join("empty-hooks");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&empty_hooks).unwrap();
    raw_git(&repo, &["init", "--quiet"]);
    raw_git(&repo, &["config", "user.name", "Fixture"]);
    raw_git(&repo, &["config", "user.email", "fixture@invalid"]);
    raw_git(&repo, &["config", "commit.gpgSign", "false"]);
    raw_git(&repo, &["config", "core.autocrlf", "false"]);
    raw_git(&repo, &["config", "core.hooksPath", empty_hooks.to_str().unwrap()]);
    let root = dunce::canonicalize(&repo).unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native = opencode::Native::test_connection(listener.local_addr().unwrap());
    let stub_root = root.clone();
    let http = tokio::spawn(async move {
        axum::serve(listener, Router::new().fallback(any(fake_native)).with_state(stub_root)).await.unwrap();
    });

    let auth = auth::Auth::new(auth::Settings {
        username: "opencode".into(),
        password: None,
        file: None,
        cookie: "cn".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let settings =
        settings::Settings::new(settings::document::Location::resolve(dir.join("config.yaml").to_str().unwrap()));
    let app = Arc::new(App::new(
        auth,
        0,
        dir.clone(),
        dir.clone(),
        false,
        settings,
        Value::Null,
        native,
        PathBuf::new(),
        None,
        files::watch::Watches::new(tx),
    ));
    let id = Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id,
        request_id: None,
        path: root.clone(),
        name: None,
        status: "running",
        proxy_path: format!("/workspaces/{id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({"directory": root}),
        temporary: None,
    });
    RepoFixture { dir, root, app, id: id.to_string(), http }
}

#[tokio::test]
async fn git_actions_preserve_a_filename_with_leading_space() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-spaced-paths").await;
    let primary = f.root.join(" file.txt");
    let other = f.root.join("file.txt");
    std::fs::write(&primary, "spaced\n").unwrap();
    std::fs::write(&other, "plain\n").unwrap();
    let route = || Route((f.id.clone(), "root".into()));
    let diff = status_read::diff(
        State(f.app.clone()),
        route(),
        axum::extract::Query(serde_json::from_value(json!({"path": " file.txt", "scope": "unstaged"})).unwrap()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(diff["after"], "spaced\n");
    let _ = stage(State(f.app.clone()), route(), Json(Paths { paths: vec![" file.txt".into()] })).await.unwrap();
    assert_eq!(raw_git(&f.root, &["show", ": file.txt"]), "spaced");
    let _ = discard(State(f.app.clone()), route(), Json(Discard { paths: vec![" file.txt".into()], staged: true }))
        .await
        .unwrap();
    assert!(!primary.exists());
    assert_eq!(std::fs::read_to_string(other).unwrap(), "plain\n");
}

#[cfg(unix)]
#[tokio::test]
async fn type_change_preview_reads_the_link_that_git_stages() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-preview-link").await;
    let item = f.root.join("item.txt");
    std::fs::write(&item, "tracked file\n").unwrap();
    std::fs::write(f.root.join("target.txt"), "target contents\n").unwrap();
    raw_git(&f.root, &["add", "."]);
    raw_git(&f.root, &["commit", "-qm", "regular file"]);
    std::fs::remove_file(&item).unwrap();
    std::os::unix::fs::symlink("target.txt", &item).unwrap();
    let diff = status_read::diff(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        axum::extract::Query(serde_json::from_value(json!({"path":"item.txt","scope":"unstaged"})).unwrap()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(diff["before"], "tracked file\n");
    assert_eq!(diff["after"], "target.txt");
    raw_git(&f.root, &["add", "item.txt"]);
    assert_eq!(raw_git(&f.root, &["show", ":item.txt"]), "target.txt");
}

#[tokio::test]
async fn commit_amend_updates_head_and_rejects_unborn_repo() {
    let _serial = test_git_serial().await;
    let f = setup_repo("p95-git-amend").await;

    // Amending with no commits yet must fail with 400.
    std::fs::write(f.root.join("a.txt"), "one\n").unwrap();
    let _ =
        stage(State(f.app.clone()), Route((f.id.clone(), "root".into())), Json(Paths { paths: vec!["a.txt".into()] }))
            .await
            .unwrap();
    let err = commit_amend(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into(), "a".repeat(40))),
        Json(Commit { message: "amended".into() }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.0, Status::BAD_REQUEST);

    // Create initial commit, then amend it with additional staged change.
    let first =
        commit(State(f.app.clone()), Route((f.id.clone(), "root".into())), Json(Commit { message: "initial".into() }))
            .await
            .unwrap();
    let first_sha = first.0["commitSha"].as_str().unwrap().to_owned();

    std::fs::write(f.root.join("a.txt"), "two\n").unwrap();
    let _ =
        stage(State(f.app.clone()), Route((f.id.clone(), "root".into())), Json(Paths { paths: vec!["a.txt".into()] }))
            .await
            .unwrap();
    let amended = commit_amend(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into(), first_sha.clone())),
        Json(Commit { message: "updated message".into() }),
    )
    .await
    .unwrap();
    assert_eq!(amended.0["ok"], true);
    let second_sha = amended.0["commitSha"].as_str().unwrap().to_owned();
    assert_ne!(first_sha, second_sha);
    assert_eq!(raw_git(&f.root, &["rev-list", "--count", "HEAD"]), "1");
    assert_eq!(raw_git(&f.root, &["log", "-1", "--pretty=%s"]), "updated message");
    let hooks = f.dir.join("empty-hooks");
    let user_hook = hooks.join("pre-commit");
    std::fs::write(&user_hook, "#!/bin/sh\nprintf ran > user-amend-hook-ran\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&user_hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let err = commit_amend(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into(), first_sha)),
        Json(Commit { message: "rewrite stale commit".into() }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.0, Status::CONFLICT);
    assert_eq!(std::fs::read_to_string(f.root.join("user-amend-hook-ran")).unwrap(), "ran");
    assert_eq!(raw_git(&f.root, &["rev-parse", "HEAD"]), second_sha);
    let tree = raw_git(&f.root, &["write-tree"]);
    let newer = raw_git(&f.root, &["commit-tree", &tree, "-p", &second_sha, "-m", "concurrent commit"]);
    std::fs::write(&user_hook, format!("#!/bin/sh\ngit update-ref HEAD {newer} {second_sha}\n")).unwrap();
    let err = commit_amend(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into(), second_sha)),
        Json(Commit { message: "rewrite while HEAD moves".into() }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.0, Status::CONFLICT);
    assert_eq!(err.1.0["code"], "git_head_changed");
    assert_eq!(raw_git(&f.root, &["rev-parse", "HEAD"]), newer);
}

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
async fn scoped_commit_checks_the_published_tree_and_rejects_a_moved_ref() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-scoped-snapshot").await;
    let prefix = Path::new("pkg");
    std::fs::create_dir(f.root.join(prefix)).unwrap();
    std::fs::write(f.root.join("pkg/file"), "base\n").unwrap();
    std::fs::write(f.root.join("outside-type"), "link-target").unwrap();
    raw_git(&f.root, &["add", "."]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    let old = raw_git(&f.root, &["rev-parse", "HEAD"]);
    let target = raw_git(&f.root, &["symbolic-ref", "HEAD"]);
    let nested = f.root.join(prefix);
    std::fs::write(nested.join("file"), "scoped\n").unwrap();
    raw_git(&f.root, &["add", "pkg/file"]);
    let snapshot = scoped_commit::checked_tree(&nested, prefix, &old, false).await.unwrap();
    raw_git(&f.root, &["config", "diff.ignoreSubmodules", "all"]);
    raw_git(&f.root, &["update-index", "--add", "--cacheinfo", &format!("160000,{old},outside-link")]);
    let err = scoped_commit::checked_tree(&nested, prefix, &old, false).await.unwrap_err();
    assert_eq!(err.0, Status::CONFLICT);
    let commit = raw_git(&f.root, &["commit-tree", &snapshot, "-p", &old, "-m", "scoped"]);
    scoped_commit::publish(&nested, &target, &old, &commit, false).await.unwrap();
    assert_eq!(raw_git(&f.root, &["diff-tree", "--no-commit-id", "-r", "--name-only", "HEAD"]), "pkg/file");
    let err = scoped_commit::publish(&nested, &target, &old, &commit, false).await.unwrap_err();
    assert_eq!(err.1.0["code"], "git_head_changed");
    assert_eq!(raw_git(&f.root, &["rev-parse", "HEAD"]), commit);

    raw_git(&f.root, &["update-index", "--force-remove", "--", "outside-link"]);
    std::fs::write(nested.join("file"), "next scoped edit\n").unwrap();
    raw_git(&f.root, &["add", "pkg/file"]);
    let published = scoped_commit::commit(&nested, prefix, &f.app.data, "scoped commit", false, None).await.unwrap();
    assert_eq!(raw_git(&f.root, &["rev-parse", "HEAD"]), published);
    assert_eq!(raw_git(&f.root, &["show", "HEAD:pkg/file"]), "next scoped edit");
    let stale = scoped_commit::commit(&nested, prefix, &f.app.data, "stale amend", true, Some(&old)).await.unwrap_err();
    assert_eq!(stale.1.0["code"], "git_head_changed");
    let amended =
        scoped_commit::commit(&nested, prefix, &f.app.data, "scoped amend", true, Some(&published)).await.unwrap();
    assert_eq!(raw_git(&f.root, &["rev-parse", "HEAD"]), amended);
    assert_eq!(raw_git(&f.root, &["rev-parse", "HEAD^"]), commit);

    let blob = raw_git(&f.root, &["rev-parse", "HEAD:outside-type"]);
    raw_git(&f.root, &["update-index", "--cacheinfo", &format!("120000,{blob},outside-type")]);
    assert_eq!(raw_git(&f.root, &["diff", "--cached", "--name-status", "--", "outside-type"]), "T\toutside-type");
    let err = scoped_commit::checked_tree(&nested, prefix, &amended, false).await.unwrap_err();
    assert_eq!(err.0, Status::CONFLICT);
}

#[cfg(unix)]
#[tokio::test]
async fn malformed_history_path_never_aliases_a_utf8_filename() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let _serial = test_git_serial().await;
    let f = setup_repo("git-history-invalid-path").await;
    std::fs::write(f.root.join("bad-\u{fffd}"), "different file\n").unwrap();
    raw_git(&f.root, &["add", "."]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    std::fs::write(f.root.join(OsStr::from_bytes(b"bad-\xff")), "invalid filename\n").unwrap();
    raw_git(&f.root, &["add", "."]);
    raw_git(&f.root, &["commit", "-qm", "invalid name"]);
    let id = raw_git(&f.root, &["rev-parse", "HEAD"]);
    let err = history::commit_details(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into(), id)),
        axum::extract::Query(serde_json::from_value(json!({"path":"bad-\u{fffd}"})).unwrap()),
    )
    .await
    .unwrap_err();
    assert_eq!(err.1.0["error"], "Git returned a filename that cannot be represented as UTF-8");
}

#[cfg(unix)]
#[tokio::test]
async fn git_status_and_stage_distinguish_backslashes_from_slashes() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-backslash").await;
    let literal = r" lead\item.txt";
    let nested = " lead/item.txt";
    std::fs::create_dir(f.root.join(" lead")).unwrap();
    std::fs::write(f.root.join(literal), "literal\n").unwrap();
    std::fs::write(f.root.join(nested), "nested\n").unwrap();
    let response =
        status_read::status_with_limits(f.app.clone(), f.id.clone(), "root".into(), false, TWO_MIB, 10).await.unwrap();
    let body = axum::body::to_bytes(response.into_body(), TWO_MIB).await.unwrap();
    let rows: Vec<Value> = serde_json::from_slice(&body).unwrap();
    assert!(rows.iter().any(|row| row["path"] == literal));
    assert!(rows.iter().any(|row| row["path"] == nested));
    let _ =
        stage(State(f.app.clone()), Route((f.id.clone(), "root".into())), Json(Paths { paths: vec![literal.into()] }))
            .await
            .unwrap();
    assert_eq!(raw_git(&f.root, &["show", &format!(":{literal}")]), "literal");
    assert!(raw_git(&f.root, &["ls-files", "-s", "-z"]).ends_with(&format!("\t{literal}\0")));
}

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
async fn scoped_commit_checks_the_published_tree_and_rejects_a_moved_ref() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-scoped-snapshot").await;
    let prefix = Path::new("pkg");
    std::fs::create_dir(f.root.join(prefix)).unwrap();
    std::fs::write(f.root.join("pkg/file"), "base\n").unwrap();
    raw_git(&f.root, &["add", "."]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    let old = raw_git(&f.root, &["rev-parse", "HEAD"]);
    let target = raw_git(&f.root, &["symbolic-ref", "HEAD"]);
    let nested = f.root.join(prefix);
    std::fs::write(nested.join("file"), "scoped\n").unwrap();
    raw_git(&f.root, &["add", "pkg/file"]);
    let snapshot = scoped_commit::checked_tree(&nested, prefix, &old, false).await.unwrap();
    raw_git(&f.root, &["config", "diff.ignoreSubmodules", "all"]);
    raw_git(&f.root, &["update-index", "--add", "--cacheinfo", &format!("160000,{old},outside-link")]);
    let err = scoped_commit::checked_tree(&nested, prefix, &old, false).await.unwrap_err();
    assert_eq!(err.0, Status::CONFLICT);
    let commit = raw_git(&f.root, &["commit-tree", &snapshot, "-p", &old, "-m", "scoped"]);
    scoped_commit::publish(&nested, &target, &old, &commit, false).await.unwrap();
    assert_eq!(raw_git(&f.root, &["diff-tree", "--no-commit-id", "-r", "--name-only", "HEAD"]), "pkg/file");
    let err = scoped_commit::publish(&nested, &target, &old, &commit, false).await.unwrap_err();
    assert_eq!(err.1.0["code"], "git_head_changed");
    assert_eq!(raw_git(&f.root, &["rev-parse", "HEAD"]), commit);

    raw_git(&f.root, &["update-index", "--force-remove", "--", "outside-link"]);
    std::fs::write(nested.join("file"), "next scoped edit\n").unwrap();
    raw_git(&f.root, &["add", "pkg/file"]);
    let published = scoped_commit::commit(&nested, prefix, &f.app.data, "scoped commit", false, None).await.unwrap();
    assert_eq!(raw_git(&f.root, &["rev-parse", "HEAD"]), published);
    assert_eq!(raw_git(&f.root, &["show", "HEAD:pkg/file"]), "next scoped edit");
}

#[cfg(unix)]
#[tokio::test]
async fn malformed_history_path_never_aliases_a_utf8_filename() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let _serial = test_git_serial().await;
    let f = setup_repo("git-history-invalid-path").await;
    std::fs::write(f.root.join("bad-\u{fffd}"), "different file\n").unwrap();
    raw_git(&f.root, &["add", "."]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    std::fs::write(f.root.join(OsStr::from_bytes(b"bad-\xff")), "invalid filename\n").unwrap();
    raw_git(&f.root, &["add", "."]);
    raw_git(&f.root, &["commit", "-qm", "invalid name"]);
    let id = raw_git(&f.root, &["rev-parse", "HEAD"]);
    let err = history::commit_details(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into(), id)),
        axum::extract::Query(serde_json::from_value(json!({"path":"bad-\u{fffd}"})).unwrap()),
    )
    .await
    .unwrap_err();
    assert_eq!(err.1.0["error"], "Git returned a filename that cannot be represented as UTF-8");
}

#[cfg(unix)]
#[tokio::test]
async fn git_status_and_stage_distinguish_backslashes_from_slashes() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-backslash").await;
    let literal = r" lead\item.txt";
    let nested = " lead/item.txt";
    std::fs::create_dir(f.root.join(" lead")).unwrap();
    std::fs::write(f.root.join(literal), "literal\n").unwrap();
    std::fs::write(f.root.join(nested), "nested\n").unwrap();
    let response =
        status_read::status_with_limits(f.app.clone(), f.id.clone(), "root".into(), false, TWO_MIB, 10).await.unwrap();
    let body = axum::body::to_bytes(response.into_body(), TWO_MIB).await.unwrap();
    let rows: Vec<Value> = serde_json::from_slice(&body).unwrap();
    assert!(rows.iter().any(|row| row["path"] == literal));
    assert!(rows.iter().any(|row| row["path"] == nested));
    let _ =
        stage(State(f.app.clone()), Route((f.id.clone(), "root".into())), Json(Paths { paths: vec![literal.into()] }))
            .await
            .unwrap();
    assert_eq!(raw_git(&f.root, &["show", &format!(":{literal}")]), "literal");
    assert!(raw_git(&f.root, &["ls-files", "-s", "-z"]).ends_with(&format!("\t{literal}\0")));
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
