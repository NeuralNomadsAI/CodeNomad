use super::*;

#[test]
fn host_actions_recheck_the_captured_checkout_before_resolving_any_path() {
    crate::platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let owner = std::sync::Arc::new(());
        for workspace in [false, true] {
            let backend = http.backend.clone();
            let owner = std::sync::Arc::downgrade(&owner);
            let pending = tokio::spawn(async move {
                if workspace {
                    open_workspace(
                        backend,
                        "root".into(),
                        Some("/work/old".into()),
                        WorkspaceTarget::Folder,
                        owner,
                    )
                    .await
                } else {
                    open(
                        backend,
                        "root".into(),
                        "/work/old".into(),
                        "stale.txt".into(),
                        Target::Default,
                        owner,
                    )
                    .await
                }
            });
            let request = http.accept().await;
            assert!(request.header.starts_with("GET /api/workspaces/owned "));
            request
                .reply(200, serde_json::json!({ "path": "/work/new" }))
                .await;
            assert_eq!(pending.await.unwrap(), Err(OpenError::WorktreeChanged));
        }
    });
}

#[test]
fn selects_only_existing_relative_entries_in_an_absolute_checkout() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap();
    assert_eq!(resolve_root(&root).unwrap(), root);
    assert_eq!(
        resolve(&root, "Cargo.toml").unwrap().1,
        root.join("Cargo.toml")
    );
    for path in ["../Cargo.toml", "/Cargo.toml", "a\\b", "missing", "."] {
        assert!(resolve(&root, path).is_err(), "{path}");
    }
    #[cfg(windows)]
    assert!(resolve(&root, "Cargo.toml:stream").is_err());
    for bad_root in [
        PathBuf::from("relative/dir"),
        root.join("Cargo.toml"),
        root.join("nonexistent-dir-xyz"),
    ] {
        assert!(resolve_root(&bad_root).is_err());
    }
}

#[cfg(unix)]
#[test]
fn symlinks_must_stay_inside_the_physical_checkout() {
    let temp = std::env::temp_dir().join(format!("rune-open-checkout-{}", std::process::id()));
    let root = temp.join("checkout");
    std::fs::create_dir_all(&root).unwrap();
    let inside = root.join("inside:txt");
    let outside = temp.join("outside");
    std::fs::write(&inside, "").unwrap();
    std::fs::write(&outside, "").unwrap();
    assert_eq!(
        resolve(&root, "inside:txt").unwrap().1,
        inside.canonicalize().unwrap()
    );
    std::os::unix::fs::symlink(&inside, root.join("allowed")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("refused")).unwrap();
    assert_eq!(
        resolve(&root, "allowed").unwrap().1,
        inside.canonicalize().unwrap()
    );
    assert_eq!(
        resolve(&root, "refused").unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    std::fs::remove_dir_all(&temp).unwrap();
}

#[test]
fn checkout_refusals_map_to_localized_open_errors_without_raw_server_text() {
    let cases: [(codenomad_client::history::Error, OpenError, &str); 10] = [
        (
            Refusal::new(404, None, Some("Workspace not found".into())).into(),
            OpenError::CheckoutUnavailable,
            "gitPanel.error.checkoutUnavailable",
        ),
        (
            Refusal::new(403, None, Some("Access denied".into())).into(),
            OpenError::CheckoutUnavailable,
            "gitPanel.error.checkoutUnavailable",
        ),
        (
            Refusal::new(409, None, Some("Worktree deletion is in progress".into())).into(),
            OpenError::WorktreeChanged,
            "gitPanel.error.worktreeChanged",
        ),
        (
            Refusal::new(500, None, Some("Internal server error".into())).into(),
            OpenError::Failed,
            "settings.info.actions.failed",
        ),
        (
            Refusal::new(500, None, None).into(),
            OpenError::Failed,
            "settings.info.actions.failed",
        ),
        (
            "reqwest: error sending request for url (http://127.0.0.1:9999)".into(),
            OpenError::ConnectionFailed,
            "rune.failed",
        ),
        (
            GitError::CheckoutUnavailable.into(),
            OpenError::CheckoutUnavailable,
            "gitPanel.error.checkoutUnavailable",
        ),
        (
            GitError::InvalidRequest.into(),
            OpenError::Failed,
            "settings.info.actions.failed",
        ),
        (
            GitError::UnexpectedResponse.into(),
            OpenError::Failed,
            "settings.info.actions.failed",
        ),
        (
            GitError::OversizedContent.into(),
            OpenError::Failed,
            "settings.info.actions.failed",
        ),
    ];
    for (error, expected, key) in cases {
        let actual = checkout_error(&error);
        assert_eq!(actual, expected);
        for language in ["en", "fr"] {
            assert_eq!(
                actual.localized(language),
                rune_theme_codenomad::catalogue::format(language, key, &[])
            );
        }
        assert_ne!(actual.localized("en"), actual.localized("fr"));
    }
}
