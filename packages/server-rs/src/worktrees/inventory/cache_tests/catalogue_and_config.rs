use super::*;

#[tokio::test]
async fn many_siblings_use_filesystem_identity_and_configured_roots_use_git() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("many-sibling-layouts").await;
    for i in 0..32 {
        h.add_linked(&format!("sibling-{i}")).await;
    }
    let (catalogue, probes, elapsed) = measured_catalogue(&h).await.unwrap();
    assert_eq!(catalogue.trees.len(), 33);
    assert_eq!(probes, 1, "only the opened checkout may use rev-parse");
    eprintln!("32 linked worktrees: registered catalogue {elapsed:?}; {probes} rev-parse");

    git_ok(&h.root, &["config", "extensions.worktreeConfig", "true"]).await;
    let configured = h._dir.0.join("sibling-0");
    git_ok(&configured, &["config", "--worktree", "fixture.local", "true"]).await;
    let (catalogue, probes, elapsed) = measured_catalogue(&h).await.unwrap();
    assert_eq!(catalogue.trees.len(), 33);
    assert_eq!(probes, 2, "only the opened and specially configured checkouts may use rev-parse");
    eprintln!("32 linked worktrees, one config.worktree: registered catalogue {elapsed:?}; {probes} rev-parse");

    let root = h.root.to_str().unwrap();
    git_ok(&h.root, &["config", "--worktree", "core.worktree", root]).await;
    let (_, probes, _) = measured_catalogue(&h).await.unwrap();
    assert_eq!(probes, 33, "core.worktree requires Git's effective root for every candidate");
    git_ok(&h.root, &["config", "--worktree", "--unset", "core.worktree"]).await;

    git_ok(&h.root, &["config", "includeIf.gitdir:nowhere.path", "unused-config"]).await;
    let (_, probes, elapsed) = measured_catalogue(&h).await.unwrap();
    assert_eq!(probes, 33, "a conditional include requires a proof in each checkout's context");
    eprintln!("32 linked worktrees with conditional include: registered catalogue {elapsed:?}; {probes} rev-parse");

    git_ok(&h.root, &["config", "--unset", "includeIf.gitdir:nowhere.path"]).await;
    std::fs::remove_file(configured.join(".git")).unwrap();
    let (catalogue, probes, _) = measured_catalogue(&h).await.unwrap();
    assert_eq!(catalogue.trees.len(), 32, "a disappeared Git layout is omitted");
    assert_eq!(probes, 1);
}

#[tokio::test]
#[ignore = "manual timing on a 204-checkout repository"]
async fn catalogue_scaling_204() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("catalogue-scaling").await;
    for i in 0..203 {
        h.add_linked(&format!("sibling-{i}")).await;
    }
    git_ok(&h.root, &["config", "extensions.worktreeConfig", "true"]).await;
    for i in 0..2 {
        git_ok(&h._dir.0.join(format!("sibling-{i}")), &["config", "--worktree", "fixture.local", "true"]).await;
    }
    let (catalogue, probes, elapsed) = measured_catalogue(&h).await.unwrap();
    assert_eq!(catalogue.trees.len(), 204);
    eprintln!("204 checkouts, two config.worktree files: registered catalogue {elapsed:?}; {probes} rev-parse");
    assert_eq!(probes, 3);
}

#[tokio::test]
async fn locked_worktree_is_not_offered_for_removal() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("locked-inventory").await;
    let linked = h.add_linked("locked").await;
    git_ok(&h.root, &["worktree", "lock", "--reason", "in use", linked.to_str().unwrap()]).await;
    let inventory = h.list_json(Some("true")).await;
    let tree = &inventory["worktrees"][1];
    assert_eq!(tree["registeredDirectory"], json!(linked));
    assert_eq!(tree["removable"], false);
}

#[tokio::test]
async fn shared_config_changed_during_registered_scan_rejects_publication() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("registered-config-race").await;
    h.add_linked("sibling").await;
    h.native.post_get_gate.arm_once();
    let (app, ws) = (h.app.clone(), h.ws.clone());
    let read = tokio::spawn(async move { http_read(&app, &ws, ReadMode::Registered).await });
    h.native.post_get_gate.wait_entered().await;
    git_ok(&h.root, &["config", "fixture.changed", "true"]).await;
    h.native.post_get_gate.open();
    let error = read.await.unwrap().err().unwrap();
    assert_eq!(error.1.0["error"], super::super::super::CONFIG_CHANGED_ERROR);
}

#[tokio::test]
async fn unchanged_config_skips_second_git_config_probe_and_detects_edits() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("config-stamp-skip").await;
    h.add_linked("sibling").await;

    // 1. When no config file changes during the scan (and no un-prestamped `include.path` is
    //    present), only one `git config` subprocess may run.
    let trace = Arc::new(Mutex::new(Vec::new()));
    let endpoint = h.app.native.endpoint().unwrap();
    let cat = REQUEST
        .scope(
            ("cfg-scan", trace.clone()),
            catalogue_in_at(&h.app, &h.ws, CatalogueRead::Listed, true, Some(&endpoint), Duration::from_secs(12), None),
        )
        .await
        .unwrap();
    assert_eq!(cat.trees.len(), 2);
    let config_calls = trace.lock().unwrap().iter().filter(|line| *line == "cfg-scan git command config").count();
    assert_eq!(config_calls, 1, "unchanged config files must avoid a second `git config` spawn");

    // 2. Adding an `include.path` file outside `base_paths` fails closed on the stamp fast-path
    //    (running 2 `git config` probes to avoid any TOCTOU window), and editing it mid-scan
    //    rejects publication with CONFIG_CHANGED_ERROR.
    let included = h._dir.0.join("included.gitconfig");
    std::fs::write(&included, "[user]\n\tname = Included\n").unwrap();
    git_ok(&h.root, &["config", "include.path", &included.to_string_lossy().replace('\\', "/")]).await;
    let trace_inc = Arc::new(Mutex::new(Vec::new()));
    let cat_inc = REQUEST
        .scope(
            ("cfg-inc", trace_inc.clone()),
            catalogue_in_at(&h.app, &h.ws, CatalogueRead::Listed, true, Some(&endpoint), Duration::from_secs(12), None),
        )
        .await
        .unwrap();
    assert_eq!(cat_inc.trees.len(), 2);
    let inc_calls = trace_inc.lock().unwrap().iter().filter(|line| *line == "cfg-inc git command config").count();
    assert_eq!(inc_calls, 2, "un-prestamped include.path target must fail closed to a second `git config` check");

    h.native.post_get_gate.arm_once();
    let (a1, w1) = (h.app.clone(), h.ws.clone());
    let read1 = tokio::spawn(async move { http_read(&a1, &w1, ReadMode::Registered).await });
    h.native.post_get_gate.wait_entered().await;
    std::fs::write(&included, "[user]\n\tname = Changed\n").unwrap();
    h.native.post_get_gate.open();
    let err1 = read1.await.unwrap().err().unwrap();
    assert_eq!(err1.1.0["error"], super::super::super::CONFIG_CHANGED_ERROR);

    // 3. Creating a previously absent `include.path` file mid-scan must reject publication.
    let absent = h._dir.0.join("created-midscan.gitconfig");
    git_ok(&h.root, &["config", "--add", "include.path", &absent.to_string_lossy().replace('\\', "/")]).await;
    h.native.post_get_gate.arm_once();
    let (a2, w2) = (h.app.clone(), h.ws.clone());
    let read2 = tokio::spawn(async move { http_read(&a2, &w2, ReadMode::Registered).await });
    h.native.post_get_gate.wait_entered().await;
    std::fs::write(&absent, "[user]\n\tname = Appeared\n").unwrap();
    h.native.post_get_gate.open();
    let err2 = read2.await.unwrap().err().unwrap();
    assert_eq!(err2.1.0["error"], super::super::super::CONFIG_CHANGED_ERROR);

    // 4. An unmatched `includeIf` target keeps the single `git config` fast-path (removing the
    //    `include.path` entries first) AND editing it mid-scan rejects with CONFIG_CHANGED_ERROR.
    git_ok(&h.root, &["config", "--unset-all", "include.path"]).await;
    let cond = h._dir.0.join("cond.gitconfig");
    std::fs::write(&cond, "[user]\n\temail = before@example.invalid\n").unwrap();
    git_ok(&h.root, &["config", "includeIf.gitdir:nowhere.path", &cond.to_string_lossy().replace('\\', "/")]).await;
    let trace_cond = Arc::new(Mutex::new(Vec::new()));
    let _ = REQUEST
        .scope(
            ("cfg-cond", trace_cond.clone()),
            catalogue_in_at(&h.app, &h.ws, CatalogueRead::Listed, true, Some(&endpoint), Duration::from_secs(12), None),
        )
        .await
        .unwrap();
    let cond_calls = trace_cond.lock().unwrap().iter().filter(|line| *line == "cfg-cond git command config").count();
    assert_eq!(cond_calls, 1, "unmatched includeIf target verified via include_if_files keeps single git config");

    h.native.post_get_gate.arm_once();
    let (a3, w3) = (h.app.clone(), h.ws.clone());
    let read3 = tokio::spawn(async move { http_read(&a3, &w3, ReadMode::Registered).await });
    h.native.post_get_gate.wait_entered().await;
    std::fs::write(&cond, "[core]\n\tworktree = elsewhere\n").unwrap();
    h.native.post_get_gate.open();
    let err3 = read3.await.unwrap().err().unwrap();
    assert_eq!(err3.1.0["error"], super::super::super::CONFIG_CHANGED_ERROR);
}

#[tokio::test]
async fn include_if_without_topology_keys_keeps_filesystem_verifier_and_fails_closed() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("include-if-narrow").await;
    for i in 0..4 {
        h.add_linked(&format!("sibling-{i}")).await;
    }
    let profile = h._dir.0.join("work-profile.gitconfig");
    let profile_str = profile.to_string_lossy().replace('\\', "/");
    git_ok(&h.root, &["config", "includeIf.gitdir:nowhere.path", &profile_str]).await;

    // 1. User-only profile (no topology keys) keeps RootVerifier::Filesystem (1 rev-parse total).
    std::fs::write(
        &profile,
        "[user]\n\temail = work@example.invalid\n\tsigningkey = ABC123\n[core]\n\tautocrlf = false\n\tbare = false\n",
    )
    .unwrap();
    let (cat, probes, _) = measured_catalogue(&h).await.unwrap();
    assert_eq!(cat.trees.len(), 5);
    assert_eq!(probes, 1, "includeIf without topology keys must keep filesystem verification");

    // 2. Topology keys, nested includes, extensions, malformed syntax, and missing files must
    //    all fail closed to RootVerifier::Git (1 + 4 = 5 rev-parse probes).
    let root_str = h.root.to_string_lossy().replace('\\', "/");
    for (label, content) in [
        ("core.worktree", format!("[core]\n\tworktree = {root_str}\n")),
        ("inline core.worktree", format!("[core] worktree = {root_str}\n")),
        ("core.bare true", "[core]\n\tbare = true\n".into()),
        ("core.bare valueless", "[core]\n\tbare\n".into()),
        ("extensions.worktreeConfig", "[extensions]\n\tworktreeConfig = true\n".into()),
        ("nested include", "[include]\n\tpath = other.gitconfig\n".into()),
        ("nested includeIf", "[includeIf \"gitdir:foo/\"]\n\tpath = other.gitconfig\n".into()),
        ("malformed syntax", "[user]\n\temail = \"unclosed\n".into()),
    ] {
        std::fs::write(&profile, content).unwrap();
        let (_, probes, _) = measured_catalogue(&h).await.unwrap();
        assert_eq!(probes, 5, "includeIf case `{label}` must fail closed to RootVerifier::Git");
    }

    // 3. Missing includeIf target file fails closed to RootVerifier::Git.
    std::fs::remove_file(&profile).unwrap();
    let (_, probes, _) = measured_catalogue(&h).await.unwrap();
    assert_eq!(probes, 5, "missing includeIf target file must fail closed to RootVerifier::Git");
}

#[tokio::test]
async fn cold_fresh_scan_overlaps_location_refresh_and_worktree_list() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("cold-fresh-overlap").await;
    h.add_linked("sibling").await;

    let first = http_read(&h.app, &h.ws, ReadMode::Fresh).await.unwrap();
    assert_eq!(first.git_probed, Some(true));
    let cat1 = first.snapshot.catalogue().expect("cold fresh scan must return Git catalogue");
    assert_eq!(cat1.trees.len(), 2);
    assert_eq!(h.refreshes(), 1);
    assert_eq!(h.gets(), 1);

    let second = h.list_json(Some("true")).await;
    assert_eq!(second["worktrees"].as_array().unwrap().len(), 2);
    assert_eq!(h.refreshes(), 2);
    assert_eq!(h.gets(), 2);

    let make_ws = |dir: PathBuf| {
        let canon = dunce::canonicalize(&dir).unwrap();
        let id = Uuid::new_v4();
        let ws = Workspace {
            id,
            request_id: None,
            path: canon.clone(),
            name: None,
            status: "running",
            proxy_path: format!("/workspaces/{id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({"directory": canon}),
            temporary: None,
        };
        h.app.inner.lock().unwrap().workspaces.push(ws.clone());
        ws
    };

    // NonGit workspace must never emit POST /api/worktree/refresh and marks git_probed = Some(true).
    let non_git_dir = h._dir.0.join("plain-non-git");
    std::fs::create_dir_all(&non_git_dir).unwrap();
    let non_git_ws = make_ws(non_git_dir);
    let non_git_hit = http_read(&h.app, &non_git_ws, ReadMode::Fresh).await.unwrap();
    assert!(matches!(non_git_hit.snapshot, HttpSnapshot::NonGit));
    assert_eq!(non_git_hit.git_probed, Some(true));
    assert_eq!(h.refreshes(), 2, "NonGit scan must never trigger POST /api/worktree/refresh");

    // FallbackNonGit (broken `.git` file) must leave git_probed = None and never trigger refresh.
    let broken_dir = h._dir.0.join("broken-gitfile");
    std::fs::create_dir_all(&broken_dir).unwrap();
    std::fs::write(broken_dir.join(".git"), "not-a-gitdir-header\n").unwrap();
    let broken_ws = make_ws(broken_dir);
    let broken_hit = http_read(&h.app, &broken_ws, ReadMode::Fresh).await.unwrap();
    assert!(matches!(broken_hit.snapshot, HttpSnapshot::NonGit));
    assert_eq!(broken_hit.git_probed, None, "FallbackNonGit must not claim host Git availability was proved");
    assert_eq!(h.refreshes(), 2, "FallbackNonGit scan must never trigger POST /api/worktree/refresh");

    // Conflicting Git checkout (different repo than /api/location's project root) must fail
    // with 409 Conflict without ever triggering POST /api/worktree/refresh.
    let conflict_dir = h._dir.0.join("conflict-repo");
    std::fs::create_dir_all(&conflict_dir).unwrap();
    git_ok(&conflict_dir, &["init", "--quiet"]).await;
    let conflict_ws = make_ws(conflict_dir);
    let conflict_err = http_read(&h.app, &conflict_ws, ReadMode::Fresh).await.err().unwrap();
    assert_eq!(conflict_err.0, Status::CONFLICT);
    assert_eq!(h.refreshes(), 2, "conflicting checkout must never trigger speculative POST /api/worktree/refresh");
}
