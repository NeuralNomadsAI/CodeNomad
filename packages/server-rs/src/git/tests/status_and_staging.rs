use super::*;

#[tokio::test]
async fn nested_workspace_status_previews_and_actions_address_the_same_file() {
    let _serial = test_git_serial().await;
    let dir = crate::shared::test_dir("git-nested-paths");
    let repo = dir.join("repo");
    let opened = repo.join("pkg");
    let primary = opened.join("item.txt");
    let duplicate = opened.join("pkg/item.txt");
    std::fs::create_dir_all(duplicate.parent().unwrap()).unwrap();
    raw_git(&repo, &["init", "-q"]);
    raw_git(&repo, &["config", "user.name", "test"]);
    raw_git(&repo, &["config", "user.email", "test@example.com"]);
    raw_git(&repo, &["config", "core.autocrlf", "false"]);
    std::fs::write(&primary, "primary\n").unwrap();
    std::fs::write(&duplicate, "duplicate\n").unwrap();
    std::fs::write(repo.join("outside.txt"), "outside\n").unwrap();
    raw_git(&repo, &["add", "."]);
    raw_git(&repo, &["commit", "-qm", "initial"]);
    let head = String::from_utf8(raw_git(&repo, &["rev-parse", "HEAD"])).unwrap();
    let (app, id, _guard) = build_git_fixture("nested", &repo).await;
    {
        let mut inner = app.inner.lock().unwrap();
        let w = &mut inner.workspaces[0];
        w.path = dunce::canonicalize(&opened).unwrap();
        w.location = json!({"directory": w.path});
    }
    std::fs::write(&primary, "edited primary\n").unwrap();
    std::fs::write(&duplicate, "edited duplicate\n").unwrap();
    std::fs::write(repo.join("outside.txt"), "edited outside\n").unwrap();
    let route = || Route((id.clone(), "root".into()));
    raw_git(&repo, &["add", "outside.txt"]);
    let refusal =
        commit(State(app.clone()), route(), Json(Commit { message: "invisible stage".into() })).await.unwrap_err();
    assert_eq!(refusal.0, Status::CONFLICT);
    assert_eq!(raw_git(&repo, &["rev-parse", "HEAD"]), head.as_bytes());
    raw_git(&repo, &["restore", "--staged", "--", "outside.txt"]);
    let (_, status) = response_json(
        status_read::status_with_limits(app.clone(), id.clone(), "root".into(), false, TWO_MIB, 10).await.unwrap(),
    )
    .await;
    let paths: Vec<_> = status.as_array().unwrap().iter().map(|row| row["path"].as_str().unwrap()).collect();
    assert_eq!(paths, ["item.txt", "pkg/item.txt"]);
    let _ = stage(State(app.clone()), route(), Json(Paths { paths: vec![paths[0].into()] })).await.unwrap();
    assert_eq!(raw_git(&repo, &["diff", "--cached", "--name-only"]), b"pkg/item.txt\n");
    let diff = status_read::diff(
        State(app.clone()),
        route(),
        axum::extract::Query(serde_json::from_value(json!({"path": paths[0], "scope": "staged"})).unwrap()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(diff["before"], "primary\n");
    assert_eq!(diff["after"], "edited primary\n");
    let _ = discard::confirmed_discard(
        State(app.clone()),
        route(),
        Json(discard::ConfirmedDiscard {
            discard: discard::Discard { paths: vec![paths[0].into()], staged: true },
            also_unstaged: Vec::new(),
        }),
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read_to_string(primary).unwrap(), "primary\n");
    assert_eq!(std::fs::read_to_string(duplicate).unwrap(), "edited duplicate\n");
    let preview = history::commit_details(
        State(app),
        Route((id, "root".into(), head.trim().into())),
        axum::extract::Query(serde_json::from_value(json!({"path": "pkg/item.txt"})).unwrap()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(preview["after"], "primary\n");
}

#[tokio::test]
async fn common_repos_with_include_if_worktree_config_partial_clone_and_alternates_read_cleanly() {
    let _serial = test_git_serial().await;
    let dir = crate::shared::test_dir("git-m4-common-repos");
    let origin_dir = dir.join("origin");
    let clone_dir = dir.join("shared-clone");
    let included = dir.join("conditional.gitconfig");
    let marker = dir.join("filter-executed");
    let gpg_marker = dir.join("gpg-executed");
    std::fs::create_dir_all(&origin_dir).unwrap();

    raw_git(&origin_dir, &["init", "-q"]);
    raw_git(&origin_dir, &["config", "user.name", "test"]);
    raw_git(&origin_dir, &["config", "user.email", "test@example.com"]);
    std::fs::write(origin_dir.join("file.txt"), "hello\n").unwrap();
    std::fs::write(origin_dir.join(".gitattributes"), "*.txt filter=cond -text\n").unwrap();
    raw_git(&origin_dir, &["add", "."]);
    raw_git(&origin_dir, &["commit", "-q", "-m", "initial"]);

    // Create a commit with a synthetic `gpgsig` header so `log.showSignature=true` would invoke `gpg.program`.
    let tree_oid = String::from_utf8(raw_git(&origin_dir, &["rev-parse", "HEAD^{tree}"])).unwrap().trim().to_owned();
    let parent_oid = String::from_utf8(raw_git(&origin_dir, &["rev-parse", "HEAD"])).unwrap().trim().to_owned();
    let signed_commit_raw = format!(
        "tree {tree_oid}\nparent {parent_oid}\nauthor test <test@example.com> 1700000000 +0000\ncommitter test <test@example.com> 1700000000 +0000\ngpgsig -----BEGIN PGP SIGNATURE-----\n \n fake\n -----END PGP SIGNATURE-----\n\nsigned commit\n"
    );
    let mut hash_cmd = std::process::Command::new("git");
    hash_cmd
        .arg("-C")
        .arg(&origin_dir)
        .args(["hash-object", "-t", "commit", "-w", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = hash_cmd.spawn().unwrap();
    std::io::Write::write_all(child.stdin.as_mut().unwrap(), signed_commit_raw.as_bytes()).unwrap();
    let hash_out = child.wait_with_output().unwrap();
    assert!(hash_out.status.success(), "{}", String::from_utf8_lossy(&hash_out.stderr));
    let signed_oid = String::from_utf8(hash_out.stdout).unwrap().trim().to_owned();
    raw_git(&origin_dir, &["reset", "--hard", "-q", &signed_oid]);

    // Clone with `--shared` to create `.git/objects/info/alternates`.
    raw_git(&dir, &["clone", "--quiet", "--shared", origin_dir.to_str().unwrap(), clone_dir.to_str().unwrap()]);
    assert!(clone_dir.join(".git/objects/info/alternates").is_file(), "shared clone must create alternates");

    // Add an extra commit ONLY in `origin_dir` after cloning: present in alternates, unreachable from `clone_dir`.
    std::fs::write(origin_dir.join("secret.txt"), "origin-only\n").unwrap();
    raw_git(&origin_dir, &["add", "secret.txt"]);
    raw_git(&origin_dir, &["commit", "-q", "-m", "origin-only"]);
    let origin_only_oid = String::from_utf8(raw_git(&origin_dir, &["rev-parse", "HEAD"])).unwrap().trim().to_owned();

    // Configure `includeIf` (with `filter` + `log.showSignature` + executable `gpg.program`),
    // `extensions.worktreeConfig`, `config.worktree` filter, and partial clone promisor.
    let marker_posix = marker.to_string_lossy().replace('\\', "/");
    #[cfg(windows)]
    let fake_gpg = {
        let script = dir.join("fake-gpg.cmd");
        std::fs::write(&script, format!("@echo off\r\necho ran > \"{}\"\r\nexit /b 1\r\n", gpg_marker.display()))
            .unwrap();
        script
    };
    #[cfg(not(windows))]
    let fake_gpg = {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("fake-gpg.sh");
        std::fs::write(&script, format!("#!/bin/sh\ntouch \"{}\"\nexit 1\n", gpg_marker.display())).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    };
    let fake_gpg_posix = fake_gpg.to_string_lossy().replace('\\', "/");
    std::fs::write(
        &included,
        format!(
            "[filter \"cond\"]\n\tclean = sh -c 'touch \"{marker_posix}\" && cat'\n\trequired = true\n[log]\n\tshowSignature = true\n[gpg]\n\tprogram = {fake_gpg_posix}\n"
        ),
    )
    .unwrap();
    let clone_posix = clone_dir.to_string_lossy().replace('\\', "/");
    raw_git(
        &clone_dir,
        &["config", &format!("includeIf.gitdir:{clone_posix}/.path"), &included.to_string_lossy().replace('\\', "/")],
    );
    raw_git(&clone_dir, &["config", "extensions.worktreeConfig", "true"]);
    raw_git(
        &clone_dir,
        &["config", "--worktree", "filter.wt.clean", &format!("sh -c 'touch \"{marker_posix}\" && cat'")],
    );
    raw_git(&clone_dir, &["config", "extensions.partialClone", "origin"]);
    raw_git(&clone_dir, &["config", "remote.origin.promisor", "true"]);
    raw_git(&clone_dir, &["config", "user.name", "test"]);
    raw_git(&clone_dir, &["config", "user.email", "test@example.com"]);

    // Positive control for the `includeIf` filter driver via plain `git add`.
    std::fs::write(clone_dir.join("rebased.txt"), "mid\n").unwrap();
    raw_git(&clone_dir, &["add", "rebased.txt"]);
    assert!(marker.exists(), "positive control: plain git add must execute includeIf filter");
    let mid_tree = String::from_utf8(raw_git(&clone_dir, &["write-tree"])).unwrap().trim().to_owned();
    let clone_base_oid = String::from_utf8(raw_git(&clone_dir, &["rev-parse", "HEAD"])).unwrap().trim().to_owned();
    // Create `clone_mid_oid` + `clone_rebased_oid` with `commit-tree` and advance HEAD directly to
    // `clone_rebased_oid`, then reset back: `clone_mid_oid` never enters `HEAD` reflog directly and
    // is reachable ONLY as an ancestor of `clone_rebased_oid` in the `HEAD` reflog.
    let clone_mid_oid = String::from_utf8(raw_git(
        &clone_dir,
        &["commit-tree", &mid_tree, "-p", &clone_base_oid, "-m", "mid-not-in-reflog"],
    ))
    .unwrap()
    .trim()
    .to_owned();
    let clone_rebased_oid = String::from_utf8(raw_git(
        &clone_dir,
        &["commit-tree", &mid_tree, "-p", &clone_mid_oid, "-m", "tip-in-reflog"],
    ))
    .unwrap()
    .trim()
    .to_owned();
    raw_git(&clone_dir, &["reset", "--hard", "-q", &clone_rebased_oid]);
    raw_git(&clone_dir, &["reset", "--hard", "-q", &clone_base_oid]);
    let reflog_entries =
        String::from_utf8(raw_git(&clone_dir, &["log", "--no-show-signature", "-g", "--format=%H", "HEAD"])).unwrap();
    assert!(
        !reflog_entries.lines().any(|line| line.trim() == clone_mid_oid),
        "clone_mid_oid must not be a direct HEAD reflog entry"
    );
    let _ = std::fs::remove_file(&marker);

    std::fs::write(clone_dir.join("file.txt"), "hello updated\n").unwrap();

    let (app, id_str, _guard) = build_git_fixture("m4-common", &clone_dir).await;
    let (_, status) = response_json(
        status_read::status(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
        )
        .await
        .unwrap(),
    )
    .await;
    assert!(
        status.as_array().unwrap().iter().any(|r| r["path"] == "file.txt" && r["unstagedStatus"] == "modified"),
        "status must report modified file.txt: {status}"
    );
    let diff = status_read::diff(
        State(app.clone()),
        Route((id_str.clone(), "root".into())),
        axum::extract::Query(serde_json::from_value(json!({"path": "file.txt", "scope": "unstaged"})).unwrap()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(diff["before"], "hello\n");
    assert_eq!(diff["after"], "hello updated\n");
    let hist = history::history(
        State(app.clone()),
        Route((id_str.clone(), "root".into())),
        axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(hist["commits"].as_array().unwrap().len(), 2);
    let details = history::commit_details(
        State(app.clone()),
        Route((id_str.clone(), "root".into(), signed_oid.clone())),
        axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(details["id"], signed_oid);

    // Pinned pagination anchor AND intermediate ancestor commits from this clone's HEAD reflog stay readable.
    let rebased_hist = history::history(
        State(app.clone()),
        Route((id_str.clone(), "root".into())),
        axum::extract::Query(serde_json::from_value(json!({"head": clone_rebased_oid})).unwrap()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(rebased_hist["head"], clone_rebased_oid);
    let mid_details = history::commit_details(
        State(app.clone()),
        Route((id_str.clone(), "root".into(), clone_mid_oid.clone())),
        axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(mid_details["id"], clone_mid_oid);

    // Unreachable commit present only in alternate object store must be rejected on both history routes.
    let alt_hist = history::history(
        State(app.clone()),
        Route((id_str.clone(), "root".into())),
        axum::extract::Query(serde_json::from_value(json!({"head": origin_only_oid})).unwrap()),
    )
    .await
    .unwrap_err();
    assert_eq!(alt_hist.0, Status::BAD_REQUEST, "unreachable alternate head must be rejected");
    let alt_details = history::commit_details(
        State(app.clone()),
        Route((id_str, "root".into(), origin_only_oid)),
        axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
    )
    .await
    .unwrap_err();
    assert_eq!(alt_details.0, Status::BAD_REQUEST, "unreachable alternate commit must be rejected");

    assert!(!marker.exists(), "passive Git reads must never execute included or worktree filter drivers");
    assert!(!gpg_marker.exists(), "passive Git history reads must never invoke gpg.program via log.showSignature");

    // Positive control: plain `git log` in `clone_dir` DOES execute `fake_gpg` via included `log.showSignature=true`.
    let control =
        std::process::Command::new("git").arg("-C").arg(&clone_dir).args(["log", "-n", "1"]).output().unwrap();
    assert!(control.status.success(), "{}", String::from_utf8_lossy(&control.stderr));
    assert!(gpg_marker.exists(), "positive control must confirm included log.showSignature invokes fake-gpg");

    // Non-alternates repo: pinned pagination anchor after reset (even with reflog expired) stays readable like TS.
    std::fs::write(origin_dir.join("detached.txt"), "v1\n").unwrap();
    raw_git(&origin_dir, &["add", "detached.txt"]);
    raw_git(&origin_dir, &["commit", "-q", "-m", "to-be-rebased"]);
    let origin_rebased_oid = String::from_utf8(raw_git(&origin_dir, &["rev-parse", "HEAD"])).unwrap().trim().to_owned();
    raw_git(&origin_dir, &["reset", "--hard", "-q", "HEAD~1"]);
    raw_git(&origin_dir, &["reflog", "expire", "--expire=now", "--all"]);
    let (origin_app, origin_id, _origin_guard) = build_git_fixture("m4-origin", &origin_dir).await;
    let origin_page = history::history(
        State(origin_app),
        Route((origin_id, "root".into())),
        axum::extract::Query(serde_json::from_value(json!({"head": origin_rebased_oid})).unwrap()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(origin_page["head"], origin_rebased_oid);
}

#[tokio::test]
async fn staging_invalidates_the_browsed_directory_in_another_occurrence() {
    let _serial = test_git_serial().await;
    let dir = crate::shared::test_dir("git-stage-invalidation");
    let repo = dir.join("repo");
    let nested = repo.join("pkg");
    std::fs::create_dir_all(&nested).unwrap();
    raw_git(&repo, &["init", "-q"]);
    std::fs::write(nested.join("item.txt"), "file\n").unwrap();
    let (app, id, _guard) = build_git_fixture("stage-invalidation", &repo).await;
    let nested = dunce::canonicalize(nested).unwrap();
    let second_id = Uuid::new_v4();
    let duplicate_id = Uuid::new_v4();
    {
        let mut store = app.inner.lock().unwrap();
        let mut second = store.workspaces[0].clone();
        let mut duplicate = second.clone();
        duplicate.id = duplicate_id;
        second.id = second_id;
        second.path = nested.clone();
        second.location = json!({"directory": nested});
        store.workspaces.push(second);
        store.workspaces.push(duplicate);
    }
    status_read::status_with_limits(app.clone(), second_id.to_string(), "root".into(), false, TWO_MIB, 10)
        .await
        .unwrap();
    let stream = app.events.subscribe();
    std::fs::write(repo.join(".gitattributes"), "*.txt filter=held\n").unwrap();
    raw_git(&repo, &["config", "filter.held.required", "true"]);
    raw_git(
        &repo,
        &[
            "config",
            "filter.held.clean",
            "sh -c 'touch .git/stage-started; while ! test -f .git/stage-release; do sleep 0.02; done; cat'",
        ],
    );
    let stage_task = tokio::spawn(stage(
        State(app.clone()),
        Route((id.clone(), "root".into())),
        Json(Paths { paths: vec!["pkg/item.txt".into()] }),
    ));
    let started = tokio::time::timeout(Duration::from_secs(30), async {
        while !repo.join(".git/stage-started").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    if started.is_ok() {
        let mut store = app.inner.lock().unwrap();
        let index = store.workspaces.iter().position(|workspace| workspace.id.to_string() == id).unwrap();
        app.remove(&mut store, index, true);
    }
    std::fs::write(repo.join(".git/stage-release"), "").unwrap();
    started.expect("Git add entered the admitted clean filter");
    let _ = stage_task.await.unwrap().unwrap();
    let mut received = false;
    let mut received_without_inventory = false;
    while let crate::events::Next::Frame(frame) = app.events.pop(&stream) {
        let event: Value = serde_json::from_str(&frame).unwrap();
        if event["type"] == "workspace.filesChanged" && event["workspaceId"] == second_id.to_string() {
            assert_eq!(event["changes"][0]["directory"], json!(nested));
            received = true;
        }
        if event["type"] == "workspace.filesChanged" && event["workspaceId"] == duplicate_id.to_string() {
            assert_eq!(event["changes"][0]["directory"], json!(dunce::canonicalize(&repo).unwrap()));
            received_without_inventory = true;
        }
    }
    assert!(received, "the second occurrence must receive a checkout invalidation");
    assert!(received_without_inventory, "identical folders need no cached projection");
}

#[tokio::test]
async fn stage_and_unstage_handle_more_than_256_paths_above_16kb() {
    let _serial = test_git_serial().await;
    let dir = crate::shared::test_dir("git-m13-many-paths");
    let repo_dir = dir.join("repo");
    let nested = repo_dir.join("deeply_nested_directory_segment_for_path_budget_testing");
    std::fs::create_dir_all(&nested).unwrap();
    raw_git(&repo_dir, &["init", "-q"]);
    raw_git(&repo_dir, &["config", "user.name", "test"]);
    raw_git(&repo_dir, &["config", "user.email", "test@example.com"]);

    let mut file_paths = Vec::with_capacity(320);
    for i in 0..320 {
        let rel = format!("deeply_nested_directory_segment_for_path_budget_testing/item_{i:04}.txt");
        std::fs::write(repo_dir.join(&rel), format!("v1-{i}\n")).unwrap();
        file_paths.push(rel);
    }
    assert!(file_paths.len() > 256);
    assert!(file_paths.iter().map(String::len).sum::<usize>() > 16_000);

    let (app, id_str, _guard) = build_git_fixture("m13-many", &repo_dir).await;

    // 1. Stage > 256 paths (> 16 KiB total) without HEAD.
    assert_eq!(
        stage(State(app.clone()), Route((id_str.clone(), "root".into())), Json(Paths { paths: file_paths.clone() }),)
            .await
            .unwrap()
            .0["ok"],
        true
    );
    let staged = String::from_utf8(raw_git(&repo_dir, &["ls-files", "--cached"])).unwrap();
    assert_eq!(staged.lines().count(), 320);

    // 2. Unstage > 256 paths without HEAD (`git rm --cached --pathspec-from-file=-`).
    assert_eq!(
        unstage(State(app.clone()), Route((id_str.clone(), "root".into())), Json(Paths { paths: file_paths.clone() }),)
            .await
            .unwrap()
            .0["ok"],
        true
    );
    assert!(raw_git(&repo_dir, &["ls-files", "--cached"]).is_empty());

    // 3. Re-stage, commit, modify all 320, re-stage, and unstage with HEAD across command batches.
    assert_eq!(
        stage(State(app.clone()), Route((id_str.clone(), "root".into())), Json(Paths { paths: file_paths.clone() }))
            .await
            .unwrap()
            .0["ok"],
        true
    );
    assert_eq!(
        commit(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            Json(Commit { message: "add 320 files".into() }),
        )
        .await
        .unwrap()
        .0["ok"],
        true
    );
    for (i, rel) in file_paths.iter().enumerate() {
        std::fs::write(repo_dir.join(rel), format!("v2-{i}\n")).unwrap();
    }
    assert_eq!(
        stage(State(app.clone()), Route((id_str.clone(), "root".into())), Json(Paths { paths: file_paths.clone() }))
            .await
            .unwrap()
            .0["ok"],
        true
    );
    let staged_diff = String::from_utf8(raw_git(&repo_dir, &["diff", "--cached", "--name-only"])).unwrap();
    assert_eq!(staged_diff.lines().count(), 320);

    assert_eq!(
        unstage(State(app.clone()), Route((id_str, "root".into())), Json(Paths { paths: file_paths })).await.unwrap().0
            ["ok"],
        true
    );
    let staged_after = String::from_utf8(raw_git(&repo_dir, &["diff", "--cached", "--name-only"])).unwrap();
    assert!(staged_after.is_empty(), "all 320 modified files must be unstaged");
}

#[tokio::test]
async fn bounded_status_signals_entry_and_byte_truncation_without_failing() {
    let _serial = test_git_serial().await;
    let dir = crate::shared::test_dir("git-m9-bounded-status");
    let repo_dir = dir.join("repo");
    std::fs::create_dir_all(&repo_dir).unwrap();
    raw_git(&repo_dir, &["init", "-q"]);
    raw_git(&repo_dir, &["config", "user.name", "test"]);
    raw_git(&repo_dir, &["config", "user.email", "test@example.com"]);
    std::fs::write(repo_dir.join("base.txt"), "v1\n").unwrap();
    raw_git(&repo_dir, &["add", "base.txt"]);
    raw_git(&repo_dir, &["commit", "-q", "-m", "initial"]);

    std::fs::write(repo_dir.join("base.txt"), "v2\n").unwrap();
    raw_git(&repo_dir, &["add", "base.txt"]);
    for i in 0..8 {
        std::fs::write(repo_dir.join(format!("extra_untracked_file_{i:02}.txt")), format!("line-{i}\n")).unwrap();
    }
    let (app, id_str, _guard) = build_git_fixture("m9-bounded", &repo_dir).await;

    // 1. Below limits: full array, no truncation header.
    let (headers_full, rows_full) = response_json(
        status_read::status(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
        )
        .await
        .unwrap(),
    )
    .await;
    assert!(headers_full.get(status_read::TRUNCATED_HEADER).is_none());
    assert_eq!(rows_full.as_array().unwrap().len(), 9);

    // 2. Entry cap exceeded: returns 200 with bounded array + truncation headers.
    let (headers_entries, rows_entries) = response_json(
        status_read::status_with_limits(app.clone(), id_str.clone(), "root".into(), false, TWO_MIB, 3).await.unwrap(),
    )
    .await;
    assert_eq!(headers_entries.get(status_read::TRUNCATED_HEADER).and_then(|v| v.to_str().ok()), Some("1"));
    assert_eq!(headers_entries.get(status_read::LIMIT_HEADER).and_then(|v| v.to_str().ok()), Some("3"));
    let arr_entries = rows_entries.as_array().unwrap();
    assert_eq!(arr_entries.len(), 3);
    assert!(
        arr_entries.iter().any(|r| r["path"] == "base.txt" && r["stagedStatus"] == "modified"),
        "staged entry must be preserved within entry cap: {rows_entries}"
    );

    // 3. Byte cap exceeded: returns 200 with complete NUL-bounded records + truncation header.
    let (headers_bytes, rows_bytes) = response_json(
        status_read::status_with_limits(app.clone(), id_str, "root".into(), false, 40, status_read::MAX_STATUS_ENTRIES)
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(headers_bytes.get(status_read::TRUNCATED_HEADER).and_then(|v| v.to_str().ok()), Some("1"));
    let arr_bytes = rows_bytes.as_array().unwrap();
    assert!(!arr_bytes.is_empty(), "bounded byte prefix must still return complete entries");
    assert!(
        arr_bytes.iter().all(|r| {
            r["path"].as_str().is_some_and(|p| p == "base.txt" || p.ends_with(".txt"))
                && (r["stagedStatus"].is_string() || r["unstagedStatus"].is_string())
        }),
        "no truncated half-filenames or status-less phantom rows may be emitted: {rows_bytes}"
    );
}

fn raw_git_with_stdin(dir: &Path, args: &[&str], stdin: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut cmd = StdCommand::new("git");
    cmd.arg("-C").arg(dir).args(args);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().to_ascii_uppercase().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    let mut child = cmd
        .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// Real product-limit coverage at `MAX_STATUS_ENTRIES` (8 192 complete vs 8 193 truncated),
/// distinct from the reduced-limit test above (`max_entries = 3`, `max_bytes = 40`).
#[tokio::test]
async fn status_respects_real_8192_entry_cap_and_flags_8193_as_truncated() {
    let _serial = test_git_serial().await;
    let dir = crate::shared::test_dir("git-real-8192-limit");
    let repo_dir = dir.join("repo");
    std::fs::create_dir_all(&repo_dir).unwrap();
    raw_git(&repo_dir, &["init", "-q"]);
    raw_git(&repo_dir, &["config", "user.name", "test"]);
    raw_git(&repo_dir, &["config", "user.email", "test@example.com"]);
    std::fs::write(repo_dir.join("base.txt"), "v1\n").unwrap();
    raw_git(&repo_dir, &["add", "base.txt"]);
    raw_git(&repo_dir, &["commit", "-q", "-m", "initial"]);

    let blob = String::from_utf8(raw_git_with_stdin(&repo_dir, &["hash-object", "-w", "--stdin"], b"")).unwrap();
    let blob = blob.trim();
    let mut index_entries = String::with_capacity(status_read::MAX_STATUS_ENTRIES * 64);
    for i in 0..status_read::MAX_STATUS_ENTRIES {
        use std::fmt::Write as _;
        let _ = writeln!(index_entries, "100644 {blob}\tf{i:04}.txt");
    }
    raw_git_with_stdin(&repo_dir, &["update-index", "--index-info"], index_entries.as_bytes());
    let (app, id_str, _guard) = build_git_fixture("real-8192", &repo_dir).await;

    let read_status = || async {
        let resp = status_read::status(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
        )
        .await
        .unwrap();
        assert_eq!(resp.status(), Status::OK);
        let headers = resp.headers().clone();
        let bytes = axum::body::to_bytes(resp.into_body(), 8 * 1024 * 1024).await.unwrap();
        (headers, serde_json::from_slice::<Value>(&bytes).unwrap())
    };

    // 1. Exact product limit (8 192): complete, no truncation headers.
    let (headers_exact, rows_exact) = read_status().await;
    assert!(headers_exact.get(status_read::TRUNCATED_HEADER).is_none());
    assert!(headers_exact.get(status_read::LIMIT_HEADER).is_none());
    assert_eq!(rows_exact.as_array().unwrap().len(), status_read::MAX_STATUS_ENTRIES);

    // 2. Limit + 1 (8 193): truncated, bounded at 8 192 with truncation headers.
    let extra = format!("100644 {blob}\tf8192.txt\n");
    raw_git_with_stdin(&repo_dir, &["update-index", "--index-info"], extra.as_bytes());
    let (headers_over, rows_over) = read_status().await;
    assert_eq!(headers_over.get(status_read::TRUNCATED_HEADER).and_then(|v| v.to_str().ok()), Some("1"));
    assert_eq!(headers_over.get(status_read::LIMIT_HEADER).and_then(|v| v.to_str().ok()), Some("8192"));
    let over = rows_over.as_array().unwrap();
    assert_eq!(over.len(), status_read::MAX_STATUS_ENTRIES);
    assert!(over.iter().all(|r| r["stagedStatus"].is_string() || r["unstagedStatus"].is_string()));

    // 3. Removing the 8 193rd entry restores complete status with no truncation header.
    raw_git(&repo_dir, &["update-index", "--force-remove", "f8192.txt"]);
    let (headers_back, rows_back) = read_status().await;
    assert!(headers_back.get(status_read::TRUNCATED_HEADER).is_none());
    assert_eq!(rows_back.as_array().unwrap().len(), status_read::MAX_STATUS_ENTRIES);
}

#[tokio::test]
async fn stage_and_unstage_admit_gitlink_submodules_and_refuse_ordinary_directories() {
    let _serial = test_git_serial().await;
    let dir = crate::shared::test_dir("git-m10-gitlinks");
    let repo_dir = dir.join("repo");
    let sub_top = repo_dir.join("submod");
    let sub_nested = repo_dir.join("vendor").join("submod");
    let plain_dir = repo_dir.join("plain-dir");
    std::fs::create_dir_all(&sub_top).unwrap();
    std::fs::create_dir_all(&sub_nested).unwrap();
    std::fs::create_dir_all(&plain_dir).unwrap();

    let init_sub = |path: &Path, tag: &str| -> String {
        raw_git(path, &["init", "-q"]);
        raw_git(path, &["config", "user.name", "test"]);
        raw_git(path, &["config", "user.email", "test@example.com"]);
        std::fs::write(path.join("s.txt"), format!("{tag}-1\n")).unwrap();
        raw_git(path, &["add", "s.txt"]);
        raw_git(path, &["commit", "-q", "-m", "sub v1"]);
        String::from_utf8(raw_git(path, &["rev-parse", "HEAD"])).unwrap().trim().to_owned()
    };
    let top_v1 = init_sub(&sub_top, "top");
    let nested_v1 = init_sub(&sub_nested, "nested");

    raw_git(&repo_dir, &["init", "-q"]);
    raw_git(&repo_dir, &["config", "user.name", "test"]);
    raw_git(&repo_dir, &["config", "user.email", "test@example.com"]);
    std::fs::write(repo_dir.join("note.txt"), "v1\n").unwrap();
    std::fs::write(plain_dir.join("child.txt"), "plain\n").unwrap();
    raw_git(&repo_dir, &["add", "note.txt", "plain-dir/child.txt"]);
    raw_git(&repo_dir, &["update-index", "--add", "--cacheinfo", &format!("160000,{top_v1},submod")]);
    raw_git(&repo_dir, &["update-index", "--add", "--cacheinfo", &format!("160000,{nested_v1},vendor/submod")]);

    let (app, id_str, _guard) = build_git_fixture("m10-gitlinks", &repo_dir).await;
    let advance_sub = |path: &Path, tag: &str| -> String {
        std::fs::write(path.join("s.txt"), format!("{tag}\n")).unwrap();
        raw_git(path, &["add", "s.txt"]);
        raw_git(path, &["commit", "-q", "-m", tag]);
        String::from_utf8(raw_git(path, &["rev-parse", "HEAD"])).unwrap().trim().to_owned()
    };
    let index_oid = |rel: &str| -> String {
        let line = String::from_utf8(raw_git(&repo_dir, &["ls-files", "--stage", "--", rel])).unwrap();
        line.split_whitespace().nth(1).unwrap().to_owned()
    };

    // 1. Unborn HEAD: staging a tracked 160000 index gitlink updates its OID cleanly.
    let top_v1 = advance_sub(&sub_top, "top-1b");
    assert_eq!(
        stage(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            Json(Paths { paths: vec!["submod".into()] }),
        )
        .await
        .unwrap()
        .0["ok"],
        true
    );
    assert_eq!(index_oid("submod"), top_v1);

    // Create initial commit so both gitlinks are in HEAD.
    raw_git(&repo_dir, &["commit", "-q", "-m", "initial with gitlinks"]);

    // Advance both submodules and modify note.txt.
    let top_v2 = advance_sub(&sub_top, "top-2");
    let nested_v2 = advance_sub(&sub_nested, "nested-2");
    std::fs::write(repo_dir.join("note.txt"), "v2\n").unwrap();

    // 2. Ordinary directory and parent folder of a nested gitlink remain refused without staging batch siblings.
    for bad_dir in ["plain-dir", "vendor"] {
        let err = stage(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            Json(Paths { paths: vec!["note.txt".into(), bad_dir.into()] }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, Status::BAD_REQUEST, "{bad_dir} must be refused");
        assert_eq!(err.1.0["error"], "Staging requires individual files");
    }
    assert!(
        raw_git(&repo_dir, &["diff", "--cached", "--name-only"]).is_empty(),
        "refused batch must not stage sibling note.txt"
    );
    for git_path in [".git", "vendor/.git"] {
        let err = stage(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            Json(Paths { paths: vec![git_path.into()] }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, Status::BAD_REQUEST, "{git_path} must be refused");
    }

    // 3. Batch stage admitting top-level + nested 160000 gitlinks alongside a regular file.
    assert_eq!(
        stage(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            Json(Paths { paths: vec!["submod".into(), "vendor/submod".into(), "note.txt".into()] }),
        )
        .await
        .unwrap()
        .0["ok"],
        true
    );
    assert_eq!(index_oid("submod"), top_v2);
    assert_eq!(index_oid("vendor/submod"), nested_v2);

    // 4. Batch unstage restores both gitlinks and note.txt to HEAD.
    assert_eq!(
        unstage(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            Json(Paths { paths: vec!["submod".into(), "vendor/submod".into(), "note.txt".into()] }),
        )
        .await
        .unwrap()
        .0["ok"],
        true
    );
    assert_eq!(index_oid("submod"), top_v1);
    assert_eq!(index_oid("vendor/submod"), nested_v1);
    assert!(raw_git(&repo_dir, &["diff", "--cached", "--name-only"]).is_empty());

    // 5. Gitlink removed from index and turned into an ordinary directory (no `.git`) is refused
    //    on `stage` even while `HEAD` still holds 160000, while `unstage` still restores the HEAD gitlink.
    raw_git(&repo_dir, &["rm", "--cached", "-f", "--quiet", "--", "vendor/submod"]);
    assert!(raw_git(&repo_dir, &["ls-files", "--stage", "--", "vendor/submod"]).is_empty());
    std::fs::remove_dir_all(sub_nested.join(".git")).unwrap();
    std::fs::write(sub_nested.join("ordinary.txt"), "plain-file\n").unwrap();
    let converted_err = stage(
        State(app.clone()),
        Route((id_str.clone(), "root".into())),
        Json(Paths { paths: vec!["note.txt".into(), "vendor/submod".into()] }),
    )
    .await
    .unwrap_err();
    assert_eq!(converted_err.0, Status::BAD_REQUEST);
    assert_eq!(converted_err.1.0["error"], "Staging requires individual files");
    assert!(
        raw_git(&repo_dir, &["ls-files", "--stage", "--", "vendor/submod"]).is_empty(),
        "converted ordinary directory must not be recursively staged"
    );
    assert_eq!(
        unstage(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            Json(Paths { paths: vec!["vendor/submod".into()] }),
        )
        .await
        .unwrap()
        .0["ok"],
        true
    );
    assert_eq!(index_oid("vendor/submod"), nested_v1);

    // 6. Unstage an index-only gitlink.
    let sub_extra = repo_dir.join("extra-sub");
    std::fs::create_dir_all(&sub_extra).unwrap();
    let extra_v1 = init_sub(&sub_extra, "extra");
    raw_git(&repo_dir, &["update-index", "--add", "--cacheinfo", &format!("160000,{extra_v1},extra-sub")]);
    assert_eq!(index_oid("extra-sub"), extra_v1);
    assert_eq!(
        unstage(State(app.clone()), Route((id_str, "root".into())), Json(Paths { paths: vec!["extra-sub".into()] }),)
            .await
            .unwrap()
            .0["ok"],
        true
    );
    assert!(raw_git(&repo_dir, &["ls-files", "--stage", "--", "extra-sub"]).is_empty());
}
