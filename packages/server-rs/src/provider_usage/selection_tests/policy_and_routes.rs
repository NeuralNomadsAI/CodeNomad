use super::*;

#[tokio::test]
async fn audit_prefs_auto_select_needs_two_usable_connections() {
    let _git = crate::git::test_git_serial().await;
    let h = setup_harness(
        "openai",
        "openai",
        vec![codex_entry("one", true, "default"), codex_entry("two", false, "other")],
    )
    .await;
    h.state.lock().unwrap().needs_auth.insert("two".into());
    let uri = format!("/api/workspaces/{}/provider-accounts/openai", h.workspace_id);
    let (status, _, _) = send_route(
        h.app.clone(),
        h.principal.clone(),
        Method::PUT,
        &uri,
        Some(json!({"directory": h.directory, "enabled": true})),
    )
    .await;
    assert_eq!(status, Status::CONFLICT);
}

#[tokio::test]
async fn provider_accounts_get_and_put_enforce_ownership_policy_fence_and_redaction() {
    let _git = crate::git::test_git_serial().await;
    let h = setup_harness(
        "openai",
        "openai",
        vec![codex_entry("one", true, "default"), codex_entry("two", false, "Team alias")],
    )
    .await;
    let base = format!("/api/workspaces/{}/provider-accounts", h.workspace_id);
    let encoded_dir = super::super::plans::encode(&h.directory);

    // 1. Foreign directory rejected with 403 and zero native reads.
    let (status, cc, _) = send_route(
        Arc::clone(&h.app),
        h.principal.clone(),
        Method::GET,
        &format!("{base}/openai?directory=%2Fforeign-nowhere"),
        None,
    )
    .await;
    assert_eq!(status, Status::FORBIDDEN);
    assert_eq!(cc, "no-store");
    assert!(h.state.lock().unwrap().calls.iter().all(|c| !c.contains("/api/credential")));

    // 2. GET returns redacted logins (default enriched, alias preserved, no secrets).
    let (status, cc, body) = send_route(
        Arc::clone(&h.app),
        h.principal.clone(),
        Method::GET,
        &format!("{base}/openai?directory={encoded_dir}"),
        None,
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(cc, "no-store");
    assert_eq!(body, json!({"supported": true, "enabled": false, "logins": {"one": "one@example.com"}}));
    let raw = body.to_string();
    for forbidden in ["secret-", "acct-", "refresh", "expires"] {
        assert!(!raw.contains(forbidden), "leaked {forbidden}");
    }

    // 3. Invalid PUT body returns 400 with no-store.
    let (status, cc, _) = send_route(
        Arc::clone(&h.app),
        h.principal.clone(),
        Method::PUT,
        &format!("{base}/openai"),
        Some(json!({"directory": h.directory, "enabled": "yes"})),
    )
    .await;
    assert_eq!(status, Status::BAD_REQUEST);
    assert_eq!(cc, "no-store");

    // 4. PUT persists {providerAccounts.autoSelect.openai = true} in config.yaml.
    let (status, cc, body) = send_route(
        Arc::clone(&h.app),
        h.principal.clone(),
        Method::PUT,
        &format!("{base}/openai"),
        Some(json!({"directory": h.directory, "enabled": true})),
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(cc, "no-store");
    assert_eq!(body["enabled"], true);
    let stored = h.app.settings.owner(crate::settings::Kind::Config, "providerAccounts");
    assert_eq!(stored["autoSelect"]["openai"], true);

    // 5. Unregistered integration refuses PUT (both true and false) with 409 without touching config.
    for enabled in [true, false] {
        let (status, cc, _) = send_route(
            Arc::clone(&h.app),
            h.principal.clone(),
            Method::PUT,
            &format!("{base}/deepinfra"),
            Some(json!({"directory": h.directory, "enabled": enabled})),
        )
        .await;
        assert_eq!(status, Status::CONFLICT);
        assert_eq!(cc, "no-store");
    }
    assert!(
        h.app.settings.owner(crate::settings::Kind::Config, "providerAccounts")["autoSelect"]
            .get("deepinfra")
            .is_none()
    );

    // 6. Single eligible account refuses enabled:true with 409, allows enabled:false with 200.
    h.state.lock().unwrap().entries.truncate(1);
    let (status, _, _) = send_route(
        Arc::clone(&h.app),
        h.principal.clone(),
        Method::PUT,
        &format!("{base}/openai"),
        Some(json!({"directory": h.directory, "enabled": true})),
    )
    .await;
    assert_eq!(status, Status::CONFLICT);
    let (status, _, body) = send_route(
        Arc::clone(&h.app),
        h.principal.clone(),
        Method::PUT,
        &format!("{base}/openai"),
        Some(json!({"directory": h.directory, "enabled": false})),
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["enabled"], false);

    // 6b. Non-Git workspace subfolder is accepted consistently by both GET and PUT.
    let subfolder = PathBuf::from(&h.directory).join("nested-sub");
    std::fs::create_dir_all(&subfolder).unwrap();
    let subfolder_str = dunce::canonicalize(&subfolder).unwrap().to_string_lossy().into_owned();
    let subfolder_encoded =
        percent_encoding::utf8_percent_encode(&subfolder_str, percent_encoding::NON_ALPHANUMERIC).to_string();
    let (status, cc, body) = send_route(
        Arc::clone(&h.app),
        h.principal.clone(),
        Method::GET,
        &format!("{base}/openai?directory={subfolder_encoded}"),
        None,
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(cc, "no-store");
    assert_eq!(body["supported"], false);
    let (status, cc, body) = send_route(
        Arc::clone(&h.app),
        h.principal.clone(),
        Method::PUT,
        &format!("{base}/openai"),
        Some(json!({"directory": subfolder_str, "enabled": false})),
    )
    .await;
    assert_eq!(status, Status::OK);
    assert_eq!(cc, "no-store");
    assert_eq!(body["enabled"], false);

    // 7. Worktree deletion fence returns 409 on PUT.
    let key = crate::worktrees::fence::identity(&dunce::canonicalize(&h.directory).unwrap());
    let delete_guard = crate::worktrees::fence::block(&[key]).await.unwrap();
    let (status, cc, _) = send_route(
        Arc::clone(&h.app),
        h.principal.clone(),
        Method::PUT,
        &format!("{base}/openai"),
        Some(json!({"directory": h.directory, "enabled": false})),
    )
    .await;
    assert_eq!(status, Status::CONFLICT);
    assert_eq!(cc, "no-store");
    drop(delete_guard);

    // 8. Native failure returns 503 with redacted error and does not mutate policy.
    h.state.lock().unwrap().fail_native = true;
    let (status, cc, body) = send_route(
        Arc::clone(&h.app),
        h.principal.clone(),
        Method::PUT,
        &format!("{base}/openai"),
        Some(json!({"directory": h.directory, "enabled": true})),
    )
    .await;
    assert_eq!(status, Status::SERVICE_UNAVAILABLE);
    assert_eq!(cc, "no-store");
    assert!(!body.to_string().contains("secret-upstream-detail"));
}

#[tokio::test]
async fn patch_owner_checked_aborts_before_rename_when_check_fails_after_sync() {
    let h = setup_harness("openai", "openai", vec![codex_entry("one", true, "default")]).await;
    let mut calls = 0usize;
    let mut committed = false;
    let result = crate::settings::patch_owner_checked(
        &h.app,
        crate::settings::Kind::Config,
        "providerAccounts",
        json!({"autoSelect": {"openai": true}}),
        |_, _| {
            calls += 1;
            if calls == 1 { Ok(()) } else { Err(crate::settings::Failure::Conflict) }
        },
        || {
            committed = true;
        },
    );
    assert!(result.is_err());
    assert_eq!(calls, 2, "check must run both before temp write and after sync_all right before rename");
    assert!(!committed, "on_committed must not run when pre-rename check fails");
    assert!(!h._dir.0.join("config.yaml").exists(), "aborted rename must not create config.yaml");
    let leftovers: Vec<_> = std::fs::read_dir(&h._dir.0)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "aborted rename must clean up its temporary file");
}

#[tokio::test]
async fn put_provider_accounts_aborts_cleanly_when_cancelled_while_waiting_for_settings_lock() {
    // `write_policy` invokes `worktrees::ownership::resolve` (spawning `git rev-parse` under the
    // 2-slot global `git::SLOTS` semaphore). Serialize against other heavy Git tests so peak
    // suite load never starves this test before it reaches the settings write lock.
    let _git = crate::git::test_git_serial().await;
    let h = setup_harness(
        "openai",
        "openai",
        vec![codex_entry("one", true, "default"), codex_entry("two", false, "default")],
    )
    .await;
    let cancel = CancellationToken::new();
    let principal = Principal(cancel.clone());
    let base = format!("/api/workspaces/{}/provider-accounts", h.workspace_id);

    // Hold the settings write lock in a blocking task so the PUT handler parks on settings.write.
    let (enter_rx, exit_rx) = h.app.settings.arm_write_hooks();
    let app_lock = Arc::clone(&h.app);
    let (locked_tx, locked_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let lock_task = tokio::task::spawn_blocking(move || {
        let _guard = app_lock.settings.lock_write_for_test();
        let _ = locked_tx.send(());
        let _ = release_rx.blocking_recv();
    });
    locked_rx.await.unwrap();

    let app_req = Arc::clone(&h.app);
    let dir_req = h.directory.clone();
    let mut req_task = tokio::spawn(async move {
        send_route(
            app_req,
            principal,
            Method::PUT,
            &format!("{base}/openai"),
            Some(json!({"directory": dir_req, "enabled": true})),
        )
        .await
    });

    // Wait causally until the PUT worker reaches `patch_checked_committed`, failing immediately if
    // `req_task` exits early and allowing headroom beyond `put_route`'s 15s deadline under heavy
    // CPU/disk load without masking real deadlocks.
    tokio::select! {
        entered = tokio::time::timeout(Duration::from_secs(20), enter_rx) => {
            entered.expect("PUT worker must reach settings.write lock").unwrap();
        }
        early = &mut req_task => {
            let _ = release_tx.send(());
            let _ = lock_task.await;
            panic!("PUT request exited before reaching settings.write lock: {:?}", early);
        }
    }
    cancel.cancel();
    let _ = release_tx.send(());
    lock_task.await.unwrap();
    tokio::time::timeout(Duration::from_secs(15), exit_rx)
        .await
        .expect("PUT worker must finish cleanly after release")
        .unwrap();

    let (status, cc, _) = req_task.await.unwrap();
    assert_eq!(status, Status::UNAUTHORIZED);
    assert_eq!(cc, "no-store");
    assert!(!h._dir.0.join("config.yaml").exists(), "cancelled PUT must not commit config.yaml");
}
