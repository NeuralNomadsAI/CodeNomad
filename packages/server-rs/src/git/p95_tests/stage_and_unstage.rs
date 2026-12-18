#[cfg(unix)]
use super::super::TWO_MIB;
use super::super::{
    Paths, apply_paths_with,
    discard::{Discard, discard},
    run_with_stdin, stage, stage_scope, status_read, test_git_serial, unstage,
};
use super::{git_server_status, raw_git, setup_repo};
use axum::{
    Json,
    extract::{Path as Route, State},
};
#[cfg(unix)]
use serde_json::Value;
use serde_json::json;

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
async fn git_server_staging_a_replacement_preserves_unselected_index_entries() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-file-directory-collisions").await;
    let folder = f.root.join("folder");
    let file = f.root.join("file");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("child"), "base child\n").unwrap();
    std::fs::write(&file, "base file\n").unwrap();
    raw_git(&f.root, &["add", "."]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    std::fs::write(folder.join("child"), "only in child index\n").unwrap();
    std::fs::write(&file, "only in file index\n").unwrap();
    raw_git(&f.root, &["add", "."]);
    let index = raw_git(&f.root, &["ls-files", "-s"]);
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::write(&folder, "replacement file\n").unwrap();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    std::fs::write(file.join("child"), "replacement child\n").unwrap();

    let rows = git_server_status(&f).await;
    for path in ["folder", "file/child"] {
        assert!(rows.iter().any(|row| row["path"] == path && row["unstagedStatus"] == "untracked"));
        let result =
            stage(State(f.app.clone()), Route((f.id.clone(), "root".into())), Json(Paths { paths: vec![path.into()] }))
                .await;
        assert_eq!(raw_git(&f.root, &["ls-files", "-s"]), index, "staging {path} displaced an unselected blob");
        assert!(result.is_err(), "cannot stage {path} alone");
    }
}

#[tokio::test]
async fn review_files_stage_refuses_a_file_replaced_by_a_directory_before_add() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-stage-directory-race").await;
    let path = f.root.join("p");
    std::fs::write(&path, "selected").unwrap();
    let paths = vec!["p".to_owned()];
    stage_scope::check(&f.root, &paths, &[], true).await.unwrap();
    let result = apply_paths_with(
        &f.root,
        true,
        &paths,
        || {
            std::fs::remove_file(&path).unwrap();
            std::fs::create_dir(&path).unwrap();
            std::fs::write(path.join("child"), "unselected").unwrap();
            Ok(())
        },
        |_| {},
    )
    .await;
    assert_eq!(raw_git(&f.root, &["ls-files"]), "");
    assert!(result.is_err());
}

#[tokio::test]
async fn review_files_unstage_missing_path_preserves_its_indexed_child() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-unstage-directory").await;
    let path = f.root.join("p");
    std::fs::write(&path, "base").unwrap();
    raw_git(&f.root, &["add", "p"]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("child"), "only in index").unwrap();
    raw_git(&f.root, &["add", "p"]);
    std::fs::remove_dir_all(&path).unwrap();
    let index = raw_git(&f.root, &["ls-files", "-s"]);
    assert!(index.ends_with("\tp/child"));
    let result =
        unstage(State(f.app.clone()), Route((f.id.clone(), "root".into())), Json(Paths { paths: vec!["p".into()] }))
            .await;
    assert_eq!(raw_git(&f.root, &["ls-files", "-s"]), index);
    assert!(result.is_err());
}

#[tokio::test]
async fn settle_files_unstage_preserves_an_indexed_child_created_after_validation() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-unstage-directory-race").await;
    raw_git(&f.root, &["commit", "--allow-empty", "-qm", "base"]);
    let p = f.root.join("p");
    std::fs::write(&p, "selected").unwrap();
    raw_git(&f.root, &["add", "p"]);
    let (paths, raced) = (vec!["p".to_owned()], std::cell::Cell::new(false));
    stage_scope::check(&f.root, &paths, &[], false).await.unwrap();
    let race = || {
        if !raced.replace(true) {
            std::fs::remove_file(&p).unwrap();
            std::fs::create_dir(&p).unwrap();
            std::fs::write(p.join("child"), "only in index").unwrap();
            raw_git(&f.root, &["add", "p"]);
            std::fs::remove_dir_all(&p).unwrap();
        }
        Ok(())
    };
    let _result = apply_paths_with(&f.root, false, &paths, race, |_| {}).await;
    assert_eq!(raw_git(&f.root, &["ls-files"]), "p/child");
    assert_eq!(raw_git(&f.root, &["show", ":p/child"]), "only in index");
}

async fn unstage_selected_rename(from: &str, to: &str) {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-unstage-selected-rename").await;
    let write = |name: &str| {
        let file = f.root.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "renamed").unwrap();
    };
    write(from);
    raw_git(&f.root, &["add", "p"]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    std::fs::remove_file(f.root.join(from)).unwrap();
    if from == "p/child" {
        std::fs::remove_dir(f.root.join("p")).unwrap();
    }
    write(to);
    std::fs::write(f.root.join("other"), "unselected").unwrap();
    raw_git(&f.root, &["add", "-A"]);
    let rows = git_server_status(&f).await;
    let row = rows.iter().find(|r| r["path"] == to).unwrap();
    assert_eq!(row["stagedStatus"], "renamed");
    assert_eq!(row["originalPath"], from);
    let paths = vec![to.to_owned(), from.to_owned()];
    let _ = unstage(State(f.app.clone()), Route((f.id.clone(), "root".into())), Json(Paths { paths })).await.unwrap();
    assert_eq!(raw_git(&f.root, &["diff", "--cached", "--name-only"]), "other");
    assert_eq!(raw_git(&f.root, &["show", ":other"]), "unselected");
    assert_eq!(std::fs::read_to_string(f.root.join(to)).unwrap(), "renamed");
}

#[tokio::test]
async fn settle_files_unstage_selected_rename_from_child_to_parent() {
    unstage_selected_rename("p/child", "p").await;
}

#[tokio::test]
async fn settle_files_unstage_selected_rename_from_parent_to_child() {
    unstage_selected_rename("p", "p/child").await;
}

#[tokio::test]
async fn exact_files_unstage_does_not_reverse_a_concurrent_commit() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-unstage-concurrent-commit").await;
    let file = f.root.join("p");
    std::fs::write(&file, "base").unwrap();
    raw_git(&f.root, &["add", "p"]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    std::fs::write(&file, "committed concurrently").unwrap();
    raw_git(&f.root, &["add", "p"]);
    let committed = std::cell::Cell::new(false);
    let _result = apply_paths_with(
        &f.root,
        false,
        &["p".into()],
        || {
            if !committed.replace(true) {
                raw_git(&f.root, &["commit", "-qm", "concurrent"]);
            }
            Ok(())
        },
        |_| {},
    )
    .await;
    assert_eq!(raw_git(&f.root, &["show", "HEAD:p"]), "committed concurrently");
    assert_eq!(raw_git(&f.root, &["show", ":p"]), "committed concurrently");
}

#[tokio::test]
async fn exact_files_stage_resolves_an_unmerged_gitlink_to_its_checkout() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-stage-resolved-gitlink").await;
    let sub = f.root.join("submod");
    raw_git(&f.root, &["init", "-q", "submod"]);
    raw_git(&sub, &["config", "user.name", "Fixture"]);
    raw_git(&sub, &["config", "user.email", "fixture@invalid"]);
    raw_git(&sub, &["commit", "--allow-empty", "-qm", "resolved"]);
    let resolved = raw_git(&sub, &["rev-parse", "HEAD"]);
    let mut conflict = String::new();
    for stage in 1..=3 {
        let oid = stage.to_string().repeat(resolved.len());
        conflict.push_str(&format!("160000 {oid} {stage}\tsubmod\0"));
    }
    run_with_stdin(&f.root, &["update-index", "-z", "--index-info"], conflict.as_bytes(), 1024)
        .await
        .unwrap()
        .ok()
        .unwrap();
    assert_eq!(raw_git(&f.root, &["ls-files", "-u"]).lines().count(), 3);
    let paths = vec!["submod".into()];
    let _ = stage(State(f.app.clone()), Route((f.id.clone(), "root".into())), Json(Paths { paths })).await.unwrap();
    assert_eq!(raw_git(&f.root, &["ls-files", "-s"]), format!("160000 {resolved} 0\tsubmod"));
}

#[tokio::test]
async fn exact_files_stage_complete_replacement_accepts_parent_before_child() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-stage-parent-first").await;
    let folder = f.root.join("folder");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("child"), "old child").unwrap();
    raw_git(&f.root, &["add", "folder/child"]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::write(&folder, "replacement").unwrap();
    let paths = vec!["folder".into(), "folder/child".into()];
    let _ = stage(State(f.app.clone()), Route((f.id.clone(), "root".into())), Json(Paths { paths })).await.unwrap();
    assert_eq!(raw_git(&f.root, &["ls-files"]), "folder");
    assert_eq!(raw_git(&f.root, &["show", ":folder"]), "replacement");
}

#[tokio::test]
async fn exact_files_bulk_unstage_creates_a_missing_index_for_only_the_selection() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-unstage-no-checkout").await;
    let paths: Vec<_> = (0..160).map(|i| format!("item-{i:03}-{}", "x".repeat(72))).collect();
    assert!(paths.iter().map(String::len).sum::<usize>() > 12000);
    for path in &paths {
        std::fs::write(f.root.join(path), "selected").unwrap();
    }
    std::fs::write(f.root.join("other"), "unselected").unwrap();
    raw_git(&f.root, &["add", "."]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    // Same starting state as a --no-checkout clone: HEAD, no files and no index.
    for path in &paths {
        std::fs::remove_file(f.root.join(path)).unwrap();
    }
    std::fs::remove_file(f.root.join("other")).unwrap();
    std::fs::remove_file(f.root.join(".git/index")).unwrap();
    let expected = paths.join("\n");
    let _ = unstage(State(f.app.clone()), Route((f.id.clone(), "root".into())), Json(Paths { paths })).await.unwrap();
    assert_eq!(raw_git(&f.root, &["ls-files"]), expected);
    assert_eq!(raw_git(&f.root, &["diff", "--cached", "--name-only"]), "other");
}

#[tokio::test]
async fn delta_files_stage_selected_child_ignores_untracked_sibling() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-stage-selected-child").await;
    let p = f.root.join("p");
    std::fs::write(&p, "old file").unwrap();
    raw_git(&f.root, &["add", "p"]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    std::fs::remove_file(&p).unwrap();
    std::fs::create_dir(&p).unwrap();
    std::fs::write(p.join("child"), "selected").unwrap();
    std::fs::write(p.join("other"), "untracked").unwrap();
    let paths = vec!["p/child".into(), "p".into()];
    let _ = stage(State(f.app.clone()), Route((f.id.clone(), "root".into())), Json(Paths { paths })).await.unwrap();
    assert_eq!(raw_git(&f.root, &["ls-files"]), "p/child");
    assert_eq!(raw_git(&f.root, &["show", ":p/child"]), "selected");
    assert_eq!(raw_git(&f.root, &["ls-files", "--others"]), "p/other");
}

#[tokio::test]
async fn delta_files_unstage_private_copy_preserves_other_blobs() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-unstage-no-hard-links").await;
    std::fs::write(f.root.join("p"), "base").unwrap();
    raw_git(&f.root, &["add", "p"]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    std::fs::write(f.root.join("p"), "selected").unwrap();
    std::fs::write(f.root.join("other"), "index only").unwrap();
    raw_git(&f.root, &["add", "."]);
    std::fs::remove_file(f.root.join("other")).unwrap();
    let paths = ["p".to_owned()];
    apply_paths_with(&f.root, false, &paths, || Ok(()), |_| {}).await.unwrap();
    assert_eq!(raw_git(&f.root, &["show", ":p"]), "base");
    assert_eq!(raw_git(&f.root, &["show", ":other"]), "index only");
    assert_eq!(std::fs::read_to_string(f.root.join("p")).unwrap(), "selected");
    assert!(!f.root.join(".git/index.lock").exists());
}
