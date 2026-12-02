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

#[test]
fn local_disk_paths_exclude_network_shares_and_devices() {
    assert!(!is_local_disk_path(Path::new("relative")));
    #[cfg(windows)]
    {
        assert!(is_local_disk_path(Path::new(r"C:\x")));
        assert!(is_local_disk_path(Path::new("C:/x")));
        for path in [
            r"\\host\share\x",
            r"/\host\share\x",
            "//host/share",
            r"\\?\C:\x",
            r"\\.\pipe\x",
            r"\x",
            "C:x",
        ] {
            assert!(!is_local_disk_path(Path::new(path)), "{path}");
        }
    }
    #[cfg(not(windows))]
    {
        assert!(is_local_disk_path(Path::new("/home/x")));
        assert!(!is_local_disk_path(Path::new("//host/x")));
    }
}

#[test]
fn open_local_path_keeps_text_and_images_and_opens_folders_and_binary_files() {
    let dir = std::env::temp_dir().join(format!(
        "codenomad-local-open-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    std::fs::create_dir_all(dir.join("album.png")).unwrap();
    let notes = dir.join("notes.txt");
    std::fs::write(&notes, "héllo").unwrap();
    let mut boundary_utf8 = "a".repeat(8191).into_bytes();
    boundary_utf8.extend_from_slice("é".as_bytes());
    let long = dir.join("long.txt");
    std::fs::write(&long, boundary_utf8).unwrap();
    let clip = dir.join("clip.mp4");
    std::fs::write(&clip, [0, 0, 0, 24, 102, 116]).unwrap();
    let shot = dir.join("shot.png");
    std::fs::write(&shot, [0x89, b'P', b'N', b'G', 0, 0]).unwrap();
    let missing = dir.join("missing");

    assert!(looks_like_text(&notes).unwrap());
    assert!(looks_like_text(&long).unwrap());
    assert!(!looks_like_text(&clip).unwrap());
    assert!(looks_like_text(&missing).is_err());

    let launched = std::cell::RefCell::new(Vec::new());
    let run = |path: &str, keep: LocalPathKeep| {
        open_local_path_with(path, keep, |selected| {
            launched.borrow_mut().push(selected.to_path_buf());
            Ok(())
        })
    };

    // Text files stay kept under Text, but open under None.
    assert_eq!(
        run(notes.to_str().unwrap(), LocalPathKeep::Text),
        Ok(LocalPathResult::Kept)
    );
    assert_eq!(
        run(long.to_str().unwrap(), LocalPathKeep::Text),
        Ok(LocalPathResult::Kept)
    );
    assert!(launched.borrow().is_empty());
    assert_eq!(
        run(notes.to_str().unwrap(), LocalPathKeep::None),
        Ok(LocalPathResult::Opened)
    );
    assert_eq!(launched.borrow().len(), 1);

    // Binary/media files open under Text, but images stay kept under Files unless they are folders.
    assert_eq!(
        run(clip.to_str().unwrap(), LocalPathKeep::Text),
        Ok(LocalPathResult::Opened)
    );
    assert_eq!(
        run(shot.to_str().unwrap(), LocalPathKeep::Files),
        Ok(LocalPathResult::Kept)
    );
    assert_eq!(
        run(
            dir.join("album.png").to_str().unwrap(),
            LocalPathKeep::Files
        ),
        Ok(LocalPathResult::Opened)
    );
    assert_eq!(
        run(dir.join("docs").to_str().unwrap(), LocalPathKeep::Text),
        Ok(LocalPathResult::Opened)
    );
    assert_eq!(launched.borrow().len(), 4);

    // Missing paths report Missing without launching.
    assert_eq!(
        run(missing.to_str().unwrap(), LocalPathKeep::Text),
        Ok(LocalPathResult::Missing)
    );
    assert_eq!(
        run(missing.to_str().unwrap(), LocalPathKeep::None),
        Ok(LocalPathResult::Missing)
    );
    assert_eq!(launched.borrow().len(), 4);

    // Non-local paths (UNC / relative) are kept when keep != None, rejected when keep == None.
    assert_eq!(
        run(r"\\host\share\x", LocalPathKeep::Text),
        Ok(LocalPathResult::Kept)
    );
    assert!(run(r"\\host\share\x", LocalPathKeep::None).is_err());
    assert!(run("relative", LocalPathKeep::None).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn canonicalized_unc_and_device_paths_are_rejected() {
    #[cfg(windows)]
    {
        for ok in [r"\\?\C:\repo\doc.pdf", r"C:\repo\doc.pdf"] {
            assert!(is_canonical_local_disk_path(Path::new(ok)), "{ok}");
        }
        for bad in [
            r"\\?\UNC\attacker\share\doc.pdf",
            r"\\attacker\share\doc.pdf",
            r"\\.\CON",
            r"\\.\NUL",
            r"\\.\PhysicalDrive0",
            r"\\?\Volume{00000000-0000-0000-0000-000000000000}\doc.pdf",
            r"relative\doc.pdf",
        ] {
            assert!(!is_canonical_local_disk_path(Path::new(bad)), "{bad}");
        }
    }
    #[cfg(not(windows))]
    {
        assert!(is_canonical_local_disk_path(Path::new("/home/x/doc.pdf")));
        assert!(!is_canonical_local_disk_path(Path::new(
            "//host/share/doc.pdf"
        )));
        assert!(!is_canonical_local_disk_path(Path::new("relative/doc.pdf")));
    }

    let launched = std::cell::Cell::new(false);
    #[cfg(windows)]
    let (input, escaped_targets): (&str, &[&str]) = (
        r"C:\repo\doc.pdf",
        &[r"\\?\UNC\attacker\share\doc.pdf", r"\\.\CON"],
    );
    #[cfg(not(windows))]
    let (input, escaped_targets): (&str, &[&str]) =
        ("/repo/doc.pdf", &["//attacker/share/doc.pdf"]);

    for escaped in escaped_targets {
        assert_eq!(
            open_local_path_using(
                input,
                LocalPathKeep::Text,
                |_| Ok(PathBuf::from(escaped)),
                |_| {
                    launched.set(true);
                    Ok(())
                },
            ),
            Ok(LocalPathResult::Kept),
            "{escaped}"
        );
        assert!(
            open_local_path_using(
                input,
                LocalPathKeep::None,
                |_| Ok(PathBuf::from(escaped)),
                |_| {
                    launched.set(true);
                    Ok(())
                },
            )
            .is_err(),
            "{escaped}"
        );
    }
    assert!(!launched.get());

    #[cfg(windows)]
    {
        let nul_path = r"C:\Windows\NUL";
        assert_ne!(
            open_local_path_with(nul_path, LocalPathKeep::Text, |_| {
                launched.set(true);
                Ok(())
            }),
            Ok(LocalPathResult::Opened)
        );
        assert!(
            open_local_path_with(nul_path, LocalPathKeep::None, |_| {
                launched.set(true);
                Ok(())
            })
            .is_err()
        );
        assert!(!launched.get());
    }
}

#[cfg(unix)]
#[test]
fn special_files_are_never_read_or_opened() {
    let dir = std::env::temp_dir().join(format!("codenomad-local-fifo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let fifo = dir.join("pipe");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let fifo = fifo.to_str().unwrap();
    assert_eq!(
        open_local_path_with(fifo, LocalPathKeep::Text, |_| Ok(())),
        Ok(LocalPathResult::Kept)
    );
    assert!(open_local_path_with(fifo, LocalPathKeep::None, |_| Ok(())).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
