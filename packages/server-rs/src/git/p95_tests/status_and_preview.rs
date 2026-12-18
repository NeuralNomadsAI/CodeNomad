use super::super::{GitTiming, SLOTS, TWO_MIB, status_read, test_git_serial, with_timing};
use super::{git_server_preview, git_server_status, raw_git, setup_repo};
use crate::files;
use axum::extract::{Path as Route, State};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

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
async fn git_server_staged_copy_uses_its_own_binary_classification() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-copy-numstat").await;
    std::fs::write(f.root.join("a.txt"), "original\n").unwrap();
    raw_git(&f.root, &["add", "."]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    std::fs::copy(f.root.join("a.txt"), f.root.join("z.txt")).unwrap();
    std::fs::write(f.root.join("a.txt"), b"\0binary").unwrap();
    raw_git(&f.root, &["add", "."]);
    let rows = git_server_status(&f).await;
    let copy = rows.iter().find(|row| row["path"] == "z.txt").unwrap();
    assert_eq!(copy["stagedStatus"], "copied");
    let diff = git_server_preview(&f, copy, "staged").await;
    assert_eq!(diff["isBinary"], false);
    assert_eq!(diff["before"], "original\n");
    assert_eq!(diff["after"], "original\n");
}

#[tokio::test]
async fn git_server_unstaged_rename_compares_against_the_source() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-intent-rename").await;
    std::fs::write(f.root.join("old.txt"), "original\n").unwrap();
    raw_git(&f.root, &["add", "."]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    std::fs::rename(f.root.join("old.txt"), f.root.join("new.txt")).unwrap();
    raw_git(&f.root, &["add", "-N", "new.txt"]);
    let rows = git_server_status(&f).await;
    let renamed = rows.iter().find(|row| row["path"] == "new.txt").unwrap();
    assert_eq!(renamed["unstagedStatus"], "renamed");
    assert_eq!(renamed["originalPath"], "old.txt");
    let diff = git_server_preview(&f, renamed, "unstaged").await;
    assert_eq!(diff["before"], "original\n");
    assert_eq!(diff["after"], "original\n");
}

#[tokio::test]
async fn git_server_staged_gitlink_shows_both_submodule_revisions() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-gitlink-preview").await;
    let old = "1".repeat(40);
    let new = "2".repeat(40);
    raw_git(&f.root, &["update-index", "--add", "--cacheinfo", &format!("160000,{old},submod")]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    raw_git(&f.root, &["update-index", "--cacheinfo", &format!("160000,{new},submod")]);
    let rows = git_server_status(&f).await;
    let row = rows.iter().find(|row| row["path"] == "submod").unwrap();
    assert_eq!(row["stagedStatus"], "modified");
    let diff = git_server_preview(&f, row, "staged").await;
    assert_eq!(diff["before"], format!("Subproject commit {old}\n"));
    assert_eq!(diff["after"], format!("Subproject commit {new}\n"));
}

#[tokio::test]
async fn git_server_whitespace_filter_keeps_a_changed_symlink_target() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-link-whitespace").await;
    // Git represents symlinks as regular files containing the target when core.symlinks=false.
    raw_git(&f.root, &["config", "core.symlinks", "false"]);
    std::fs::write(f.root.join("link"), "a b").unwrap();
    let blob = raw_git(&f.root, &["hash-object", "-w", "link"]);
    raw_git(&f.root, &["update-index", "--add", "--cacheinfo", &format!("120000,{blob},link")]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    std::fs::write(f.root.join("link"), "ab").unwrap();
    let rows = git_server_status(&f).await;
    let row = rows.iter().find(|row| row["path"] == "link").unwrap();
    assert_eq!(row["unstagedStatus"], "modified");
    assert_ne!(row["unstagedWhitespaceOnly"], true, "the link now addresses a different path");
}

#[tokio::test]
async fn review_files_unstaged_gitlink_shows_the_checked_out_revision() {
    let _serial = test_git_serial().await;
    let f = setup_repo("git-unstaged-gitlink").await;
    let sub = f.root.join("submod");
    raw_git(&f.root, &["init", "-q", "submod"]);
    raw_git(&sub, &["config", "user.name", "Fixture"]);
    raw_git(&sub, &["config", "user.email", "fixture@invalid"]);
    raw_git(&sub, &["commit", "--allow-empty", "-qm", "initial"]);
    let old = raw_git(&sub, &["rev-parse", "HEAD"]);
    raw_git(&f.root, &["add", "submod"]);
    raw_git(&f.root, &["commit", "-qm", "base"]);
    raw_git(&sub, &["commit", "--allow-empty", "-qm", "advanced"]);
    let new = raw_git(&sub, &["rev-parse", "HEAD"]);
    let rows = git_server_status(&f).await;
    let row = rows.iter().find(|row| row["path"] == "submod").unwrap();
    assert_eq!(row["unstagedStatus"], "modified");
    let diff = git_server_preview(&f, row, "unstaged").await;
    assert_eq!(diff["before"], format!("Subproject commit {old}\n"));
    assert_eq!(diff["after"], format!("Subproject commit {new}\n"));
}

#[tokio::test]
async fn git_diff_parallel_covers_unstaged_staged_binary_and_untracked() {
    let _serial = test_git_serial().await;
    let f = setup_repo("p95-git-diff-parallel").await;
    raw_git(&f.root, &["config", "--local", "filter.preview.required", "false"]);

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

    // Staged text diff compares HEAD (`base\n`) to index (`staged\n`).
    let staged_text = diff_call("text.txt", "staged").await;
    assert_eq!(staged_text["isBinary"], false);
    assert_eq!(staged_text["before"], "base\n");
    assert_eq!(staged_text["after"], "staged\n");

    for (scope, expected) in [("unstaged", unstaged_text), ("staged", staged_text)] {
        let trace = Arc::new(std::sync::Mutex::new(Vec::new()));
        let timing = Arc::new(GitTiming::default());
        let diff = crate::worktrees::fence_test_trace::REQUEST
            .scope(("preview", trace.clone()), with_timing(timing.clone(), diff_call("text.txt", scope)))
            .await;
        assert_eq!(diff, expected);
        assert_eq!(timing.calls(), 2, "warm {scope} preview needs just diff and cat-file");
        let events = trace.lock().unwrap().clone();
        // Filter overrides can put -c before diff. Both commands must start before the first release.
        let release = events.iter().position(|e| e == "preview git semaphore released").unwrap();
        let starts = events[..release].iter().filter(|e| e.starts_with("preview git command ")).count();
        assert_eq!(starts, 2, "{scope}: {events:?}");

        // A single free slot must suffice, including when both staged blobs differ.
        let _busy = SLOTS.acquire_many(3).await.unwrap();
        let serial = tokio::time::timeout(Duration::from_secs(5), diff_call("text.txt", scope)).await.unwrap();
        assert_eq!(serial, expected);
    }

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
