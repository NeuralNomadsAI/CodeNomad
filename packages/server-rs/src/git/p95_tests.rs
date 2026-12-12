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
    let branch = raw_git(&f.root, &["symbolic-ref", "HEAD"]);
    let replace = |head: String, reference: &str, message: &str| {
        commit_amend(
            State(f.app.clone()),
            Route((f.id.clone(), "root".into(), head)),
            Json(Amend { message: message.into(), reference: reference.into() }),
        )
    };

    std::fs::write(f.root.join("a.txt"), "one\n").unwrap();
    let _ =
        stage(State(f.app.clone()), Route((f.id.clone(), "root".into())), Json(Paths { paths: vec!["a.txt".into()] }))
            .await
            .unwrap();
    raw_git(&f.root, &["commit", "-qm", "initial", "--date=@0 +0000"]);
    let first_sha = raw_git(&f.root, &["rev-parse", "HEAD"]);

    std::fs::write(f.root.join("a.txt"), "two\n").unwrap();
    let _ =
        stage(State(f.app.clone()), Route((f.id.clone(), "root".into())), Json(Paths { paths: vec!["a.txt".into()] }))
            .await
            .unwrap();
    let amended = replace(first_sha.clone(), &branch, "updated message").await.unwrap();
    assert_eq!(amended.0["ok"], true);
    let second_sha = amended.0["commitSha"].as_str().unwrap().to_owned();
    assert_ne!(first_sha, second_sha);
    assert_eq!(raw_git(&f.root, &["rev-list", "--count", "HEAD"]), "1");
    assert_eq!(raw_git(&f.root, &["log", "-1", "--format=%at"]), "0");
    assert_eq!(raw_git(&f.root, &["log", "-1", "--pretty=%s"]), "updated message");
    let err = replace(first_sha, &branch, "rewrite stale commit").await.unwrap_err();
    assert_eq!(err.0, Status::CONFLICT);
    raw_git(&f.root, &["checkout", "-qb", "same-head"]);
    let err = replace(second_sha.clone(), &branch, "wrong branch").await.unwrap_err();
    assert_eq!(err.1.0["code"], "git_head_changed");
    assert_eq!(raw_git(&f.root, &["rev-parse", "HEAD"]), second_sha);
    raw_git(&f.root, &["symbolic-ref", "HEAD", &branch]);

    let hooks = f.dir.join("empty-hooks");
    for name in [
        "pre-commit",
        "prepare-commit-msg",
        "commit-msg",
        "post-commit",
        "post-rewrite",
        "reference-transaction",
        "post-index-change",
    ] {
        let hook = hooks.join(name);
        std::fs::write(&hook, "#!/bin/sh\nprintf ran > user-amend-hook-ran\nexit 1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let replaced = replace(second_sha, &branch, "hook-free").await.unwrap().0;
    let previous = replaced["commitSha"].as_str().unwrap();
    assert!(!f.root.join("user-amend-hook-ran").exists());
    std::fs::remove_dir_all(&hooks).unwrap();
    let tree = raw_git(&f.root, &["write-tree"]);
    let newer = raw_git(&f.root, &["commit-tree", &tree, "-p", previous, "-m", "next commit"]);
    raw_git(&f.root, &["update-ref", &branch, &newer, previous]);
    std::fs::write(f.root.join(".git/shallow"), format!("{newer}\n")).unwrap();
    let err = replace(newer.clone(), &branch, "shallow amend").await.unwrap_err();
    assert_eq!(err.0, Status::CONFLICT);
    assert_eq!(err.1.0["error"], "Cannot replace a shallow boundary commit. Fetch more history first.");
    assert_eq!(raw_git(&f.root, &["rev-parse", "HEAD"]), newer);
    std::fs::remove_file(f.root.join(".git/shallow")).unwrap();

    raw_git(&f.root, &["checkout", "--detach", &newer]);
    let detached = replace(newer.clone(), "HEAD", "detached replacement").await.unwrap_err();
    assert_eq!(detached.0, Status::BAD_REQUEST);
    assert_eq!(detached.1.0["error"], "Replace requires a checked-out branch");
    let stale_branch = replace(newer.clone(), &branch, "stale branch target").await.unwrap_err();
    assert_eq!(stale_branch.1.0["code"], "git_head_changed");
    assert_eq!(raw_git(&f.root, &["rev-parse", &branch]), newer);
    assert_eq!(raw_git(&f.root, &["rev-parse", "HEAD"]), newer);
    raw_git(&f.root, &["symbolic-ref", "HEAD", &branch]);
    let stale_detached = replace(newer.clone(), "HEAD", "stale detached target").await.unwrap_err();
    assert_eq!(stale_detached.0, Status::BAD_REQUEST);
    assert_eq!(raw_git(&f.root, &["symbolic-ref", "HEAD"]), branch);
    raw_git(&f.root, &["update-ref", "-d", &branch, &newer]);
    let unborn = replace(newer.clone(), &branch, "unborn branch").await.unwrap_err();
    assert_eq!(unborn.0, Status::CONFLICT);
    assert_eq!(unborn.1.0["code"], "git_head_changed");

    let extra = format!(
        "tree {tree}\nparent {previous}\nauthor Fixture <fixture@invalid> 0 +0000\ncommitter Fixture <fixture@invalid> 0 +0000\nmergetag object {previous}\n type commit\n tag fixture\n\nAnnotated merge\n"
    );
    let output = user_command::execute_with_stdin(
        user_command::command(&f.root, &["hash-object", "-t", "commit", "-w", "--stdin"]),
        extra.into_bytes(),
    )
    .await
    .unwrap()
    .ok()
    .unwrap()
    .text();
    let tagged = output.trim();
    raw_git(&f.root, &["update-ref", &branch, tagged]);
    let err = replace(tagged.into(), &branch, "erase extra headers").await.unwrap_err();
    assert_eq!(err.0, Status::CONFLICT);
    assert_eq!(
        err.1.0["error"],
        "Cannot replace a commit with unsupported Git headers, such as a merge tag or signature"
    );
    assert_eq!(raw_git(&f.root, &["rev-parse", "HEAD"]), tagged);
}

#[tokio::test]
async fn staged_link_with_image_extension_preserves_the_regular_side_preview_limit() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-preview-image-link").await;
    std::fs::write(f.root.join("logo.png"), vec![0; files::MAX]).unwrap();
    std::fs::write(f.root.join("target"), "art/logo.png").unwrap();
    raw_git(&f.root, &["add", "logo.png"]);
    raw_git(&f.root, &["commit", "-qm", "regular image"]);
    let blob = raw_git(&f.root, &["hash-object", "-w", "target"]);
    raw_git(&f.root, &["update-index", "--cacheinfo", &format!("120000,{blob},logo.png")]);
    let diff = status_read::diff(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        axum::extract::Query(serde_json::from_value(json!({"path":"logo.png","scope":"staged"})).unwrap()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(diff["after"], "art/logo.png");
    assert_eq!(diff["isBinary"], false);
    assert!(diff.get("image").is_none());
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
    let published = scoped_commit::commit(&nested, Some(prefix), &f.app.data, "scoped commit", None).await.unwrap();
    assert_eq!(raw_git(&f.root, &["rev-parse", "HEAD"]), published);
    assert_eq!(raw_git(&f.root, &["show", "HEAD:pkg/file"]), "next scoped edit");
    let stale = scoped_commit::commit(&nested, Some(prefix), &f.app.data, "stale amend", Some((&old, &target)))
        .await
        .unwrap_err();
    assert_eq!(stale.1.0["code"], "git_head_changed");
    let amended =
        scoped_commit::commit(&nested, Some(prefix), &f.app.data, "scoped amend", Some((&published, &target)))
            .await
            .unwrap();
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

#[tokio::test]
async fn status_combines_diff_passes_and_skips_whitespace_pass_when_no_modified_files() {
    let _serial = test_git_serial().await;
    let f = setup_repo("p95-git-status-calls").await;
    std::fs::write(f.root.join("alpha.txt"), "hello world\nsecond line\n").unwrap();
    std::fs::write(f.root.join("beta.txt"), "one\ntwo\nthree\nfour\n").unwrap();
    raw_git(&f.root, &["add", "."]);
    raw_git(&f.root, &["commit", "--quiet", "-m", "init"]);

    // Warm the worktree inventory cache so we measure only `status_read::status`.
    let _ =
        status_read::status_with_limits(f.app.clone(), f.id.clone(), "root".into(), true, TWO_MIB, 64).await.unwrap();

    // 1. Clean repo with hide_whitespace=true: 3 git calls (cached diff, unstaged diff, ls-files),
    // reusing cached filter_disables and skipping --ignore-all-space because there are no modified files.
    let clean_timing = Arc::new(GitTiming::default());
    let clean_resp = with_timing(
        clean_timing.clone(),
        status_read::status_with_limits(f.app.clone(), f.id.clone(), "root".into(), true, TWO_MIB, 64),
    )
    .await
    .unwrap();
    let clean_body = axum::body::to_bytes(clean_resp.into_body(), TWO_MIB).await.unwrap();
    let clean_rows: Value = serde_json::from_slice(&clean_body).unwrap();
    assert_eq!(clean_rows, json!([]));
    assert_eq!(clean_timing.calls(), 3, "clean status should run 3 git commands (filter_disables cached)");

    // 2. Modified whitespace-only file + staged rename + real modified file + untracked file:
    // 4 git calls total (includes scoped --ignore-all-space, filter_disables cached), with exact flags.
    raw_git(&f.root, &["mv", "beta.txt", "beta_renamed.txt"]);
    std::fs::write(f.root.join("alpha.txt"), "hello   world\nsecond line\n").unwrap();
    std::fs::write(f.root.join("untracked.txt"), "a\nb\n").unwrap();
    let dirty_timing = Arc::new(GitTiming::default());
    let dirty_resp = with_timing(
        dirty_timing.clone(),
        status_read::status_with_limits(f.app.clone(), f.id.clone(), "root".into(), true, TWO_MIB, 64),
    )
    .await
    .unwrap();
    let dirty_body = axum::body::to_bytes(dirty_resp.into_body(), TWO_MIB).await.unwrap();
    let dirty_rows: Value = serde_json::from_slice(&dirty_body).unwrap();
    let rows = dirty_rows.as_array().unwrap();
    let alpha = rows.iter().find(|r| r["path"] == "alpha.txt").unwrap();
    assert_eq!(alpha["unstagedStatus"], "modified");
    assert_eq!(alpha["unstagedAdditions"], 1);
    assert_eq!(alpha["unstagedDeletions"], 1);
    assert_eq!(alpha["unstagedWhitespaceOnly"], true);
    let renamed = rows.iter().find(|r| r["path"] == "beta_renamed.txt").unwrap();
    assert_eq!(renamed["stagedStatus"], "renamed");
    assert_eq!(renamed["originalPath"], "beta.txt");
    let untracked = rows.iter().find(|r| r["path"] == "untracked.txt").unwrap();
    assert_eq!(untracked["unstagedStatus"], "untracked");
    assert_eq!(untracked["unstagedAdditions"], 2);
    assert_eq!(dirty_timing.calls(), 4, "dirty status with modified file should run 4 git commands");
}

#[tokio::test]
async fn status_falls_back_to_separate_passes_and_unscoped_whitespace_when_combined_truncates() {
    let _serial = test_git_serial().await;
    let f = setup_repo("p95-git-status-fallback").await;
    for i in 0..10 {
        std::fs::write(f.root.join(format!("f{i:02}.txt")), "hello world\n").unwrap();
        std::fs::write(f.root.join(format!("s{i:02}.txt")), "staged base\n").unwrap();
    }
    raw_git(&f.root, &["add", "."]);
    raw_git(&f.root, &["commit", "--quiet", "-m", "init"]);

    for i in 0..9 {
        std::fs::write(f.root.join(format!("f{i:02}.txt")), "hello world\nchanged\n").unwrap();
    }
    std::fs::write(f.root.join("f09.txt"), "hello   world\n").unwrap();

    // Warm the worktree inventory cache so GitTiming counts only status_read calls.
    let _ =
        status_read::status_with_limits(f.app.clone(), f.id.clone(), "root".into(), true, TWO_MIB, 64).await.unwrap();

    // 1. 10 unstaged files: `--raw` is ~410 B and `--numstat` is ~120 B (~530 B combined).
    // max_bytes=240 caps combined `--raw --numstat` at 480 B (truncating mid-`--numstat` after a
    // complete `--raw` section) while equivalent `--name-status` (~100 B) and `--numstat` (~120 B)
    // both fit within 240 B. Fallback runs only `--numstat` (6 calls total, <= dev's 7).
    let unstaged_timing = Arc::new(GitTiming::default());
    let resp = with_timing(
        unstaged_timing.clone(),
        status_read::status_with_limits(f.app.clone(), f.id.clone(), "root".into(), true, 240, 64),
    )
    .await
    .unwrap();
    assert_eq!(
        unstaged_timing.calls(),
        5,
        "unstaged combined truncation must reuse --raw and run only --numstat (5 calls with cached filter_disables)"
    );
    assert!(
        resp.headers().get(status_read::TRUNCATED_HEADER).is_none(),
        "when --raw completes within equivalent --name-status max_bytes and fallback --numstat fits, must not report truncation"
    );
    let body = axum::body::to_bytes(resp.into_body(), TWO_MIB).await.unwrap();
    let rows: Value = serde_json::from_slice(&body).unwrap();
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 10);
    for i in 0..9 {
        let path = format!("f{i:02}.txt");
        let row = rows.iter().find(|r| r["path"] == path).unwrap();
        assert_eq!(row["unstagedStatus"], "modified");
        assert_eq!(row["unstagedAdditions"], 1, "fallback must preserve line counts for {path}");
        assert_eq!(row["unstagedWhitespaceOnly"], false, "real edit {path} must not be marked whitespace-only");
    }
    let ws_only = rows.iter().find(|r| r["path"] == "f09.txt").unwrap();
    assert_eq!(ws_only["unstagedAdditions"], 1);
    assert_eq!(ws_only["unstagedDeletions"], 1);
    assert_eq!(ws_only["unstagedWhitespaceOnly"], true);

    // 2. When BOTH staged and unstaged combined passes truncate (max_bytes=240), total Git calls
    // must still stay <= dev's 7 (1 config + 2 staged + 2 unstaged + 1 ls-files + 1 whitespace).
    for i in 0..10 {
        std::fs::write(f.root.join(format!("s{i:02}.txt")), "staged base\nnext\n").unwrap();
    }
    raw_git(
        &f.root,
        &[
            "add", "s00.txt", "s01.txt", "s02.txt", "s03.txt", "s04.txt", "s05.txt", "s06.txt", "s07.txt", "s08.txt",
            "s09.txt",
        ],
    );
    let both_timing = Arc::new(GitTiming::default());
    let resp = with_timing(
        both_timing.clone(),
        status_read::status_with_limits(f.app.clone(), f.id.clone(), "root".into(), true, 240, 64),
    )
    .await
    .unwrap();
    assert_eq!(both_timing.calls(), 6, "both-sides fallback with cached filter_disables must run 6 Git commands");
    assert!(resp.headers().get(status_read::TRUNCATED_HEADER).is_none());
    let body = axum::body::to_bytes(resp.into_body(), TWO_MIB).await.unwrap();
    let rows: Value = serde_json::from_slice(&body).unwrap();
    let s09 = rows.as_array().unwrap().iter().find(|r| r["path"] == "s09.txt").unwrap();
    assert_eq!(s09["stagedStatus"], "modified");
    assert_eq!(s09["stagedAdditions"], 1);

    // 3. When combined truncates inside `--raw` itself (max_bytes=120 -> 240 B cap < ~410 B raw),
    // fallback still runs only `--numstat` (never exceeding dev's 7 calls) and reports truncation.
    let raw_trunc_timing = Arc::new(GitTiming::default());
    let resp = with_timing(
        raw_trunc_timing.clone(),
        status_read::status_with_limits(f.app.clone(), f.id.clone(), "root".into(), true, 120, 64),
    )
    .await
    .unwrap();
    assert!(raw_trunc_timing.calls() <= 7, "raw-truncation fallback must stay <= dev's 7 Git commands");
    assert_eq!(resp.headers().get(status_read::TRUNCATED_HEADER).and_then(|v| v.to_str().ok()), Some("1"));

    // 4. When `max_entries` truncates unstaged discovery, a file that enters `assemble_status`
    // via staged changes (f06.txt) and also has a real unstaged edit must still be checked by an
    // unscoped whitespace pass rather than omitted from a capped candidate list.
    raw_git(
        &f.root,
        &[
            "reset", "--quiet", "--", "s00.txt", "s01.txt", "s02.txt", "s03.txt", "s04.txt", "s05.txt", "s06.txt",
            "s07.txt", "s08.txt", "s09.txt",
        ],
    );
    raw_git(
        &f.root,
        &[
            "checkout", "--quiet", "--", "s00.txt", "s01.txt", "s02.txt", "s03.txt", "s04.txt", "s05.txt", "s06.txt",
            "s07.txt", "s08.txt", "s09.txt",
        ],
    );
    for i in 0..5 {
        std::fs::remove_file(f.root.join(format!("f{i:02}.txt"))).unwrap();
    }
    raw_git(&f.root, &["add", "f06.txt"]);
    std::fs::write(f.root.join("f06.txt"), "hello world\nchanged\nmore real work\n").unwrap();

    let resp =
        status_read::status_with_limits(f.app.clone(), f.id.clone(), "root".into(), true, TWO_MIB, 6).await.unwrap();
    assert_eq!(resp.headers().get(status_read::TRUNCATED_HEADER).and_then(|v| v.to_str().ok()), Some("1"));
    let body = axum::body::to_bytes(resp.into_body(), TWO_MIB).await.unwrap();
    let rows: Value = serde_json::from_slice(&body).unwrap();
    let f06 = rows.as_array().unwrap().iter().find(|r| r["path"] == "f06.txt").expect("staged+unstaged f06 in map");
    assert_eq!(f06["stagedStatus"], "modified");
    assert_eq!(f06["unstagedStatus"], "modified");
    assert_eq!(f06["unstagedAdditions"], 1);
    assert_eq!(
        f06["unstagedWhitespaceOnly"], false,
        "truncated unstaged candidate list must not misclassify a real edit as whitespace-only"
    );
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
async fn git_diff_parallel_covers_unstaged_staged_binary_and_untracked() {
    let _serial = test_git_serial().await;
    let f = setup_repo("p95-git-diff-parallel").await;

    std::fs::write(f.root.join(".gitattributes"), "*.dat binary\n").unwrap();
    std::fs::write(f.root.join("text.txt"), "base\n").unwrap();
    std::fs::write(f.root.join("attr.dat"), "old text\n").unwrap();
    raw_git(&f.root, &["add", ".gitattributes", "text.txt", "attr.dat"]);
    raw_git(&f.root, &["commit", "--quiet", "-m", "base"]);

    // Prepare staged + unstaged text edits, .gitattributes binary edits, untracked text/binary, and staged NUL binary.
    std::fs::write(f.root.join("text.txt"), "staged\n").unwrap();
    std::fs::write(f.root.join("attr.dat"), "staged attr\n").unwrap();
    std::fs::write(f.root.join("staged_bin.bin"), b"\x00\x01staged-binary\xff").unwrap();
    raw_git(&f.root, &["add", "text.txt", "attr.dat", "staged_bin.bin"]);
    std::fs::write(f.root.join("text.txt"), "worktree\n").unwrap();
    std::fs::write(f.root.join("attr.dat"), "worktree attr\n").unwrap();
    std::fs::write(f.root.join("untracked.txt"), "hello untracked\n").unwrap();
    std::fs::write(f.root.join("untracked_attr.dat"), "plain text with binary gitattribute\n").unwrap();
    std::fs::write(f.root.join("untracked.bin"), b"abc\0def").unwrap();

    let diff_call = |path: &str, scope: &str| {
        let app = f.app.clone();
        let id = f.id.clone();
        let query: status_read::DiffQuery = serde_json::from_value(json!({"path": path, "scope": scope})).unwrap();
        async move {
            status_read::diff(State(app), Route((id, "root".into())), axum::extract::Query(query)).await.unwrap().0
        }
    };

    // Unstaged text diff compares index (`staged\n`) to worktree (`worktree\n`); second call
    // reuses cached filter_disables and runs only diff --numstat + cat-file in parallel (2 calls).
    let unstaged_text = diff_call("text.txt", "unstaged").await;
    assert_eq!(unstaged_text["isBinary"], false);
    assert_eq!(unstaged_text["before"], "staged\n");
    assert_eq!(unstaged_text["after"], "worktree\n");

    let tracked_timing = Arc::new(GitTiming::default());
    let unstaged_text2 = with_timing(tracked_timing.clone(), diff_call("text.txt", "unstaged")).await;
    assert_eq!(unstaged_text2, unstaged_text);
    assert_eq!(tracked_timing.calls(), 2, "warm tracked unstaged diff must run only diff --numstat and cat-file");

    // Staged text diff compares HEAD (`base\n`) to index (`staged\n`).
    let staged_text = diff_call("text.txt", "staged").await;
    assert_eq!(staged_text["isBinary"], false);
    assert_eq!(staged_text["before"], "base\n");
    assert_eq!(staged_text["after"], "staged\n");

    // `.gitattributes` binary attribute is preserved on tracked unstaged, tracked staged, and untracked files.
    let unstaged_attr = diff_call("attr.dat", "unstaged").await;
    assert_eq!(unstaged_attr["isBinary"], true);
    assert_eq!(unstaged_attr["before"], "");
    assert_eq!(unstaged_attr["after"], "");

    let staged_attr = diff_call("attr.dat", "staged").await;
    assert_eq!(staged_attr["isBinary"], true);
    assert_eq!(staged_attr["before"], "");
    assert_eq!(staged_attr["after"], "");

    let untracked_attr = diff_call("untracked_attr.dat", "unstaged").await;
    assert_eq!(untracked_attr["isBinary"], true, "untracked file matching *.dat binary must honor .gitattributes");
    assert_eq!(untracked_attr["before"], "");
    assert_eq!(untracked_attr["after"], "");

    // Staged NUL binary returns isBinary: true.
    let staged_bin = diff_call("staged_bin.bin", "staged").await;
    assert_eq!(staged_bin["isBinary"], true);

    // Untracked text and untracked NUL binary preserve exact diff classification via git diff --no-index.
    let untracked_text = diff_call("untracked.txt", "unstaged").await;
    assert_eq!(untracked_text["isBinary"], false);
    assert_eq!(untracked_text["before"], "");
    assert_eq!(untracked_text["after"], "hello untracked\n");

    let untracked_bin = diff_call("untracked.bin", "unstaged").await;
    assert_eq!(untracked_bin["isBinary"], true);
    assert_eq!(untracked_bin["before"], "");
    assert_eq!(untracked_bin["after"], "");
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
