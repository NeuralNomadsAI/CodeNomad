use super::super::list::{is_dot_git_link, list, needs_link_guard};
use super::super::{Input, browse, preview, watch};
use crate::Workspace;
use axum::{
    extract::{Path as Route, Query, State},
    http::StatusCode as Status,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[tokio::test]
async fn lists_and_sorts_directories_with_more_than_4096_entries() {
    use crate::{App, auth, opencode, settings};
    use std::{sync::Arc, time::Duration};
    use uuid::Uuid;

    struct CleanupDir(PathBuf);
    impl Drop for CleanupDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let dir = crate::shared::test_dir("files-large-dir");
    let _cleanup = CleanupDir(dir.clone());
    let root = dir.join("workspace");
    let generated = root.join("generated");
    std::fs::create_dir_all(&generated).unwrap();
    let count = 4097usize;
    for i in (0..count).rev() {
        std::fs::File::create(generated.join(format!("item-{i:04}.txt"))).unwrap();
    }
    let root = dunce::canonicalize(&root).unwrap();
    let auth = auth::Auth::new(auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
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
    let native = opencode::Native::test_connection(([127, 0, 0, 1], 9).into());
    let app = Arc::new(App::new(
        auth,
        0,
        dir.clone(),
        root.clone(),
        false,
        settings,
        Value::Null,
        native,
        PathBuf::new(),
        None,
        watch::Watches::new(tx),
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

    let expected: Vec<String> = (0..count).map(|i| format!("item-{i:04}.txt")).collect();

    let listed = list(
        State(app.clone()),
        Route(id.to_string()),
        Query(Input { path: Some("generated".into()), directory: None, worktree: None }),
    )
    .await
    .unwrap()
    .0;
    let listed_names: Vec<&str> = listed.as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(listed_names, expected);

    let browsed = browse::browse_restricted_for_test(&app, Some(PathBuf::from("generated")), true).await.unwrap().0;
    let browse_names: Vec<&str> =
        browsed["entries"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(browse_names, expected);

    let unrestricted = browse::browse_unrestricted_for_test(generated.to_str().unwrap(), true).await.unwrap();
    let unrestricted_names: Vec<&str> = unrestricted.iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(unrestricted_names, expected);
}

#[tokio::test]
async fn lists_direct_dot_git_entry_at_root_while_blocking_reads_and_nested_listing() {
    use std::sync::Arc;
    let dir = crate::shared::test_dir("files-fi1-dot-git");
    let root_dir = dunce::canonicalize(&dir).unwrap();
    let ws_dir = root_dir.join("repo");
    std::fs::create_dir_all(ws_dir.join(".codenomad")).unwrap();
    std::fs::create_dir_all(ws_dir.join(".git")).unwrap();
    std::fs::write(ws_dir.join(".git").join("config"), "[core]\n").unwrap();
    std::fs::create_dir_all(ws_dir.join(".github")).unwrap();
    std::fs::create_dir_all(ws_dir.join("sub").join(".git")).unwrap();

    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "codenomad".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: std::time::Duration::from_secs(60),
        absolute: std::time::Duration::from_secs(60),
    })
    .unwrap();
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let app = Arc::new(crate::App::new(
        auth,
        0,
        root_dir.clone(),
        root_dir.clone(),
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
        PathBuf::new(),
        None,
        watch::Watches::new(tx),
    ));
    let id = uuid::Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id,
        request_id: None,
        path: ws_dir.clone(),
        name: None,
        status: "running",
        proxy_path: format!("/workspaces/{id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": ws_dir }),
        temporary: None,
    });

    let listed = list(
        State(app.clone()),
        Route(id.to_string()),
        Query(Input { path: Some(".".into()), directory: None, worktree: None }),
    )
    .await
    .unwrap()
    .0;
    let names: Vec<&str> = listed.as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec![".codenomad", ".git", ".github", "sub"]);
    assert_eq!(listed.as_array().unwrap()[1]["type"], "directory");

    // Linked worktree `.git` file at root is also listed.
    std::fs::remove_dir_all(ws_dir.join(".git")).unwrap();
    std::fs::write(ws_dir.join(".git"), "gitdir: ../main/.git/worktrees/wt\n").unwrap();
    let worktree_listed = list(
        State(app.clone()),
        Route(id.to_string()),
        Query(Input { path: Some(".".into()), directory: None, worktree: None }),
    )
    .await
    .unwrap()
    .0;
    let dot_git_row = worktree_listed.as_array().unwrap().iter().find(|r| r["name"] == ".git").unwrap();
    assert_eq!(dot_git_row["type"], "file");

    // A symlink or Windows junction named `.git` at root is never admitted.
    std::fs::remove_file(ws_dir.join(".git")).unwrap();
    let outside = root_dir.join("outside-git");
    std::fs::create_dir_all(&outside).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, ws_dir.join(".git")).unwrap();
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(ws_dir.join(".git"))
            .arg(&outside)
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed");
    }
    let junction_listed = list(
        State(app.clone()),
        Route(id.to_string()),
        Query(Input { path: Some(".".into()), directory: None, worktree: None }),
    )
    .await
    .unwrap()
    .0;
    assert!(
        !junction_listed
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(".git"))),
        "symlink/junction .git must never be listed"
    );
    #[cfg(unix)]
    std::fs::remove_file(ws_dir.join(".git")).unwrap();
    #[cfg(windows)]
    std::fs::remove_dir(ws_dir.join(".git")).unwrap();

    // Case-insensitive `.GIT` at root on Windows/macOS is listed, while nested/reads stay blocked.
    #[cfg(any(windows, target_os = "macos"))]
    {
        std::fs::create_dir_all(ws_dir.join(".GIT")).unwrap();
        let upper_listed = list(
            State(app.clone()),
            Route(id.to_string()),
            Query(Input { path: Some(".".into()), directory: None, worktree: None }),
        )
        .await
        .unwrap()
        .0;
        assert!(upper_listed.as_array().unwrap().iter().any(|r| r["name"] == ".GIT"));
        let upper_inside = list(
            State(app.clone()),
            Route(id.to_string()),
            Query(Input { path: Some(".GIT".into()), directory: None, worktree: None }),
        )
        .await
        .unwrap_err();
        assert_eq!(upper_inside.0, Status::BAD_REQUEST);
        std::fs::remove_dir_all(ws_dir.join(".GIT")).unwrap();
    }

    // Nested `.git` stays hidden and direct reads/traversals into `.git` stay blocked.
    let sub_listed = list(
        State(app.clone()),
        Route(id.to_string()),
        Query(Input { path: Some("sub".into()), directory: None, worktree: None }),
    )
    .await
    .unwrap()
    .0;
    assert!(sub_listed.as_array().unwrap().is_empty());

    let inside_git = list(
        State(app.clone()),
        Route(id.to_string()),
        Query(Input { path: Some(".git".into()), directory: None, worktree: None }),
    )
    .await
    .unwrap_err();
    assert_eq!(inside_git.0, Status::BAD_REQUEST);

    let git_preview = preview(
        State(app.clone()),
        Route(id.to_string()),
        Query(Input { path: Some(".git".into()), directory: None, worktree: None }),
    )
    .await
    .unwrap_err();
    assert_eq!(git_preview.0, Status::BAD_REQUEST);

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn list_skips_links_into_git_and_dangling_links_while_following_external_links() {
    use std::sync::Arc;
    let dir = crate::shared::test_dir("files-list-links");
    let root_dir = dunce::canonicalize(&dir).unwrap();
    let ws_dir = root_dir.join("repo");
    let outside = root_dir.join("outside");
    let gone = root_dir.join("gone");
    std::fs::create_dir_all(ws_dir.join(".git").join("hooks")).unwrap();
    std::fs::create_dir_all(ws_dir.join("regular_dir")).unwrap();
    std::fs::write(ws_dir.join("hello.txt"), "hello\n").unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("outside.txt"), "external\n").unwrap();
    std::fs::create_dir_all(&gone).unwrap();

    let make_dir_link = |target: &Path, link: &Path| {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let out = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .creation_flags(0x0800_0000)
                .output()
                .unwrap();
            assert!(out.status.success(), "mklink /J failed: {:?}", out);
        }
    };
    make_dir_link(&ws_dir.join(".git"), &ws_dir.join("git-alias"));
    make_dir_link(&ws_dir.join(".git").join("hooks"), &ws_dir.join("hooks-alias"));
    make_dir_link(&outside, &ws_dir.join("external-dir"));
    make_dir_link(&ws_dir, &ws_dir.join("self-dir"));
    make_dir_link(&gone, &ws_dir.join("dangling-dir"));
    std::fs::remove_dir(&gone).unwrap();

    // File symlinks: into .git/config, to an external file, dangling, and a symlink loop.
    std::fs::write(ws_dir.join(".git").join("config"), "[core]\n").unwrap();
    let make_file_symlink = |target: &Path, link: &Path| -> bool {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).unwrap();
            true
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(target, link).is_ok()
        }
    };
    let has_file_symlinks = make_file_symlink(&ws_dir.join(".git").join("config"), &ws_dir.join("git-cfg-link"));
    if has_file_symlinks {
        assert!(make_file_symlink(&outside.join("outside.txt"), &ws_dir.join("external-file")));
        assert!(make_file_symlink(&root_dir.join("missing.txt"), &ws_dir.join("dangling-file")));
        assert!(make_file_symlink(Path::new("loop-b"), &ws_dir.join("loop-a")));
        assert!(make_file_symlink(Path::new("loop-a"), &ws_dir.join("loop-b")));
    }

    // Unix FIFO must be skipped cleanly without opening or blocking.
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let fifo = CString::new(ws_dir.join("pipe.fifo").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    }

    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "codenomad".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: std::time::Duration::from_secs(60),
        absolute: std::time::Duration::from_secs(60),
    })
    .unwrap();
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let app = Arc::new(crate::App::new(
        auth,
        0,
        root_dir.clone(),
        root_dir.clone(),
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
        PathBuf::new(),
        None,
        watch::Watches::new(tx),
    ));
    let id = uuid::Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id,
        request_id: None,
        path: ws_dir.clone(),
        name: None,
        status: "running",
        proxy_path: format!("/workspaces/{id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": ws_dir }),
        temporary: None,
    });

    let listed = list(
        State(app.clone()),
        Route(id.to_string()),
        Query(Input { path: Some(".".into()), directory: None, worktree: None }),
    )
    .await
    .unwrap()
    .0;
    let rows = listed.as_array().unwrap();
    let names: Vec<&str> = rows.iter().map(|r| r["name"].as_str().unwrap()).collect();
    let mut expected = vec![".git", "external-dir", "hello.txt", "regular_dir", "self-dir"];
    if has_file_symlinks {
        expected.push("external-file");
        expected.sort();
    }
    assert_eq!(names, expected);
    let hello = rows.iter().find(|r| r["name"] == "hello.txt").unwrap();
    assert_eq!(hello["type"], "file");
    assert_eq!(hello["size"], 6);
    if has_file_symlinks {
        let ext_file = rows.iter().find(|r| r["name"] == "external-file").unwrap();
        assert_eq!(ext_file["type"], "file");
        assert_eq!(ext_file["size"], 9);
    }
    let ext = rows.iter().find(|r| r["name"] == "external-dir").unwrap();
    assert_eq!(ext["type"], "directory");
    assert!(!ext["directoryIdentity"].as_str().unwrap_or_default().is_empty());
    let reg = rows.iter().find(|r| r["name"] == "regular_dir").unwrap();
    assert_eq!(reg["type"], "directory");
    assert!(!reg["directoryIdentity"].as_str().unwrap_or_default().is_empty());

    // Listing via a self-pointing directory link must not expose `.git`.
    let self_children = list(
        State(app.clone()),
        Route(id.to_string()),
        Query(Input { path: Some("self-dir".into()), directory: None, worktree: None }),
    )
    .await
    .unwrap()
    .0;
    assert!(
        !self_children
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(".git"))),
        "self-pointing directory link must not expose .git"
    );

    let ext_children = list(
        State(app.clone()),
        Route(id.to_string()),
        Query(Input { path: Some("external-dir".into()), directory: None, worktree: None }),
    )
    .await
    .unwrap()
    .0;
    let ext_names: Vec<&str> = ext_children.as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(ext_names, vec!["outside.txt"]);

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dot_git_link_and_guard_decisions_cover_all_reparse_point_kinds() {
    // Plain entries never probe read_link and skip per-entry canonicalization.
    assert!(!is_dot_git_link(false, false, || panic!("must not call read_link for plain entries")));
    assert!(!needs_link_guard(false, false));
    // Symlinks are rejected as root `.git` and always guarded otherwise.
    assert!(is_dot_git_link(true, true, || panic!("must not call read_link when is_symlink is true")));
    assert!(needs_link_guard(true, false));
    assert!(needs_link_guard(true, true));
    // Windows junctions have FILE_ATTRIBUTE_REPARSE_POINT and read_link succeeds.
    assert!(is_dot_git_link(false, true, || true));
    assert!(needs_link_guard(false, true));
    // Non-link Windows reparse points (OneDrive/Cloud Files, WOF/CompactOS, dedup, ProjFS)
    // stay admitted as root `.git` when read_link fails, while non-`.git` reparse points
    // (including undecodable bind links, WCI, NFS, SMB/DFS) still run links::guard_path.
    assert!(!is_dot_git_link(false, true, || false));
    assert!(needs_link_guard(false, true));
}
