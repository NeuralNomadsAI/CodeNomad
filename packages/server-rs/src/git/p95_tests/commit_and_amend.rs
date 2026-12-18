use super::super::{
    Amend, Commit, Paths, apply_paths_with, commit, commit_amend, index_lock::IndexLock, scoped_commit, stage,
    test_git_serial, unstage, user_command, work_items,
};
use super::{SNAPSHOT_PAUSE, raw_git, setup_repo};
use axum::{
    Json,
    extract::{Path as Route, State},
    http::StatusCode as Status,
};
use serde_json::json;
use std::{path::Path, sync::Arc, time::Duration};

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
    let check = async |base: &str| {
        let index = IndexLock::snapshot(&nested).await?;
        scoped_commit::checked_tree(&nested, Some(prefix), base, false, &index).await
    };
    let snapshot = check(&old).await.unwrap();
    raw_git(&f.root, &["config", "diff.ignoreSubmodules", "all"]);
    raw_git(&f.root, &["update-index", "--add", "--cacheinfo", &format!("160000,{old},outside-link")]);
    let err = check(&old).await.unwrap_err();
    assert_eq!(err.0, Status::CONFLICT);
    let commit = raw_git(&f.root, &["commit-tree", &snapshot, "-p", &old, "-m", "scoped"]);
    let publish = async || {
        let index = IndexLock::snapshot(&nested).await?;
        scoped_commit::publish(&nested, &target, &old, &commit, false, index).await
    };
    publish().await.unwrap();
    assert_eq!(raw_git(&f.root, &["diff-tree", "--no-commit-id", "-r", "--name-only", "HEAD"]), "pkg/file");
    let err = publish().await.unwrap_err();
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
    let err = check(&amended).await.unwrap_err();
    assert_eq!(err.0, Status::CONFLICT);
}

#[tokio::test]
async fn delta_files_scoped_commit_cannot_publish_inside_unstage_final_check() {
    use crate::worktrees::fence_test_trace::Pause;
    use tokio::sync::Semaphore;

    let _serial = test_git_serial().await;
    let f = setup_repo("git-scoped-publication-race").await;
    let pkg = f.root.join("pkg");
    std::fs::create_dir(&pkg).unwrap();
    std::fs::write(pkg.join("file"), "base").unwrap();
    raw_git(&f.root, &["add", "pkg/file"]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    std::fs::write(pkg.join("file"), "scoped change").unwrap();
    raw_git(&f.root, &["add", "pkg/file"]);

    // The root unstage has verified HEAD and still holds index.lock.
    let pause = Arc::new(Pause { reached: Semaphore::new(0), release: Semaphore::new(0) });
    let paths = ["pkg/file".to_owned()];
    let restore =
        unstage::BEFORE_PUBLISH.scope(pause.clone(), apply_paths_with(&f.root, false, &paths, || Ok(()), |_| {}));
    let publish = async {
        pause.reached.acquire().await.unwrap().forget();
        assert!(f.root.join(".git/index.lock").exists());
        let result = scoped_commit::commit(&pkg, Some(Path::new("pkg")), &f.app.data, "scoped", None).await;
        pause.release.add_permits(1);
        result
    };
    let (restored, published) =
        tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(restore, publish) }).await.unwrap();
    restored.unwrap();
    assert_eq!(published.unwrap_err().0, Status::CONFLICT);
    assert_eq!(raw_git(&f.root, &["show", ":pkg/file"]), raw_git(&f.root, &["show", "HEAD:pkg/file"]));
}

#[tokio::test]
async fn snapshot_files_scoped_commit_protects_the_checked_tree_until_publication() {
    use crate::worktrees::fence_test_trace::Pause;
    use tokio::sync::Semaphore;

    let _serial = test_git_serial().await;
    let f = setup_repo("git-scoped-snapshot-race").await;
    let pkg = f.root.join("pkg");
    std::fs::create_dir(&pkg).unwrap();
    std::fs::write(pkg.join("file"), "base").unwrap();
    raw_git(&f.root, &["add", "pkg/file"]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    std::fs::write(pkg.join("file"), "captured").unwrap();
    raw_git(&f.root, &["add", "pkg/file"]);
    std::fs::write(pkg.join("hook"), "from pre-commit").unwrap();
    for (name, script) in
        [("pre-commit", "git add pkg/hook"), ("post-commit", "git add pkg/hook && printf done > post-commit-ran")]
    {
        let hook = f.dir.join("empty-hooks").join(name);
        std::fs::write(&hook, format!("#!/bin/sh\n{script}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    {
        let mut inner = f.app.inner.lock().unwrap();
        let w = &mut inner.workspaces[0];
        w.path = pkg.clone();
        w.location = json!({"directory": w.path});
    }
    let pause = Arc::new(Pause { reached: Semaphore::new(0), release: Semaphore::new(0) });
    *SNAPSHOT_PAUSE.lock().unwrap() = Some((pkg, pause.clone()));
    let route = || Route((f.id.clone(), "root".into()));
    let committing = commit(State(f.app.clone()), route(), Json(Commit { message: "scoped".into() }));
    let unstaging = async {
        pause.reached.acquire().await.unwrap().forget();
        let paths = vec!["file".into()];
        let result = unstage(State(f.app.clone()), route(), Json(Paths { paths })).await;
        pause.release.add_permits(1);
        result
    };
    let (_, unstaged) = tokio::time::timeout(Duration::from_secs(15), async {
        tokio::try_join!(committing, async { Ok(unstaging.await) })
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(raw_git(&f.root, &["show", "HEAD:pkg/file"]), "captured");
    assert_eq!(raw_git(&f.root, &["show", ":pkg/file"]), "captured");
    assert_eq!(unstaged.unwrap_err().0, Status::CONFLICT);
    assert_eq!(raw_git(&f.root, &["show", "HEAD:pkg/hook"]), "from pre-commit");
    assert_eq!(std::fs::read_to_string(f.root.join("post-commit-ran")).unwrap(), "done");
    assert!(!f.root.join(".git/index.lock").exists());
}

#[tokio::test]
async fn git_server_work_item_list_excludes_a_recreated_unrelated_branch() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-work-item-recreated").await;
    raw_git(&f.root, &["commit", "--allow-empty", "-qm", "base"]);
    raw_git(&f.root, &["remote", "add", "origin", "https://github.com/team/project.git"]);
    let target: work_items::Target =
        serde_json::from_value(json!({"kind":"issue","number":42,"repository":"github.com/team/project"})).unwrap();
    target.ensure_branch(&f.root, || async { Ok(()) }).await.unwrap();
    assert_eq!(work_items::linked_branches(&f.root).await.unwrap().1.len(), 1);

    // Removing only the ref leaves the old branch configuration behind.
    raw_git(&f.root, &["update-ref", "-d", "refs/heads/issue-42"]);
    raw_git(&f.root, &["branch", "issue-42"]);
    assert_eq!(target.revision(&f.root).await.unwrap_err().0, Status::CONFLICT);
    assert!(work_items::linked_branches(&f.root).await.unwrap().1.is_empty());

    // Both names point at the same commit, but only the second one has its original reflog.
    let other: work_items::Target =
        serde_json::from_value(json!({"kind":"issue","number":43,"repository":"github.com/team/project"})).unwrap();
    other.ensure_branch(&f.root, || async { Ok(()) }).await.unwrap();
    let (_, links) = work_items::linked_branches(&f.root).await.unwrap();
    assert_eq!(links, [json!({"kind":"issue","number":43,"branch":"issue-43"})]);
}
