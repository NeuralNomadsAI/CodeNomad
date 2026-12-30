#[cfg(windows)]
use super::git_discovery::parse_ceiling_directories;
use super::git_discovery::{
    read_common_directory, shares_common_directory, shares_common_directory_strict, strict_common_directory,
};
use super::*;

#[test]
fn missing_components_resolve_under_their_real_ancestor() {
    let base = dunce::canonicalize(std::env::temp_dir()).unwrap();
    let virtual_path = base.join("depth-owner-missing").join("a").join("b");
    let _ = std::fs::remove_dir_all(base.join("depth-owner-missing"));
    assert_eq!(resolve_directory(&virtual_path.to_string_lossy()), Some(virtual_path.clone()));
    assert_eq!(resolve_directory(&format!("  {}  ", base.to_string_lossy())), Some(base.clone()));
    assert_eq!(resolve_directory("   "), None);
    assert!(within(&base, &virtual_path) && within(&base, &base) && !within(&virtual_path, &base));
}

#[cfg(windows)]
#[tokio::test]
async fn a_junction_to_a_foreign_folder_shares_no_common_directory() {
    let base = crate::shared::test_dir("depth-owner");
    let (repo, foreign) = (base.join("repo"), base.join("foreign"));
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&foreign).unwrap();
    let init = crate::git::run(&repo, &["init", "--quiet"], 4096).await.unwrap();
    assert_eq!(init.code, 0);
    let link = repo.join("link");
    let made =
        std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&foreign).output().unwrap();
    assert!(made.status.success());
    let real = dunce::canonicalize(&link).unwrap();
    assert_eq!(real, foreign);
    assert!(!within(&repo, &real));
    assert_eq!(shares_common_directory(&repo, &real).await, Ok(false));
    assert_eq!(shares_common_directory(&repo, &repo).await, Ok(true));
    std::fs::write(foreign.join(".git"), "gitdir: missing").unwrap();
    assert_eq!(shares_common_directory(&repo, &real).await, Err(()));
    std::fs::remove_dir(&link).unwrap();
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn resolve_media_path_normalizes_parent_segments_within_scope() {
    let base = crate::shared::test_dir("media-norm");
    let scope = dunce::canonicalize(&base).unwrap();
    let sub_a = scope.join("a");
    let sub_b = scope.join("b");
    std::fs::create_dir_all(&sub_a).unwrap();
    std::fs::create_dir_all(&sub_b).unwrap();
    let with_dotdot =
        format!("{}{}..{}b", sub_a.to_string_lossy(), std::path::MAIN_SEPARATOR, std::path::MAIN_SEPARATOR);
    let (resolved, anchor) =
        resolve_media_path(&scope, Some(&scope), &with_dotdot).expect("normalized subfolder resolves");
    assert_eq!(resolved, sub_b);
    assert_eq!(anchor, sub_b);
    let escaping =
        format!("{}{}..{}outside", scope.to_string_lossy(), std::path::MAIN_SEPARATOR, std::path::MAIN_SEPARATOR);
    assert!(resolve_media_path(&scope, Some(&scope), &escaping).is_none());
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn strict_common_directory_rejects_incomplete_nested_git_dir() {
    let base = crate::shared::test_dir("strict-incomplete-git");
    let repo = base.join("repo");
    let sub = repo.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let init = crate::git::run(&repo, &["init", "--quiet"], 4096).await.unwrap();
    assert_eq!(init.code, 0);
    assert_eq!(shares_common_directory_strict(&repo, &sub).await, Ok(true));
    std::fs::create_dir_all(sub.join(".git")).unwrap();
    assert_eq!(shares_common_directory_strict(&repo, &sub).await, Err(()));
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn non_git_directory_returns_none_without_spawning_git() {
    use crate::worktrees::fence_test_trace::{REQUEST, Trace};
    let base = crate::shared::test_dir("non-git-no-spawn");
    let repo = base.join("repo");
    let plain = base.join("plain folder");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&plain).unwrap();
    let init = crate::git::run(&repo, &["init", "--quiet"], 4096).await.unwrap();
    assert_eq!(init.code, 0);

    let trace = Trace::default();
    let (plain_common, shared) = REQUEST
        .scope(("probe", trace.clone()), async {
            let plain_common = read_common_directory(&plain).await;
            let shared = shares_common_directory(&repo, &plain).await;
            (plain_common, shared)
        })
        .await;
    assert_eq!(plain_common, Ok(None));
    assert_eq!(shared, Ok(false));
    assert!(
        trace.lock().unwrap().iter().all(|entry| !entry.contains("git command")),
        "verified non-Git directory must not spawn git, got: {:?}",
        trace.lock().unwrap()
    );

    // An ambiguous `.git` pointer still falls back to `git rev-parse`.
    std::fs::write(plain.join(".git"), "gitdir: missing").unwrap();
    let fallback_trace = Trace::default();
    let ambiguous = REQUEST.scope(("fallback", fallback_trace.clone()), read_common_directory(&plain)).await;
    assert_eq!(ambiguous, Err(()));
    assert!(
        fallback_trace.lock().unwrap().iter().any(|entry| entry.contains("git command rev-parse")),
        "ambiguous layout must fall back to git rev-parse, got: {:?}",
        fallback_trace.lock().unwrap()
    );
    let _ = std::fs::remove_dir_all(&base);
}

const FALLBACK_ROOT: &str = "CNRS_TEST_WORKTREE_FALLBACK_ROOT";

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture_git(root: &Path, directory: &Path, args: &[&str]) -> tokio::process::Command {
    let mut command = crate::git::command(directory, args);
    command.current_dir(root).env("GIT_CONFIG_GLOBAL", root.join("gitconfig")).env("GIT_CONFIG_NOSYSTEM", "1");
    command
}

async fn run_fallback_child(test: &str, variable: &str, value: impl FnOnce(&Path) -> PathBuf) {
    let scratch = Scratch(crate::shared::test_dir("worktree-fallback"));
    let root = &scratch.0;
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join("nested")).unwrap();
    std::fs::create_dir(root.join("empty-bin")).unwrap();
    std::fs::write(root.join("gitconfig"), "").unwrap();
    for args in [
        &["init", "--quiet", "--template="][..],
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "fixture",
        ],
        &["worktree", "add", "--detach", root.join("linked").to_str().unwrap(), "HEAD"],
    ] {
        let output = fixture_git(root, &repo, args).output().await.unwrap();
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    }
    // Apply each environment to one re-executed test; concurrent tests keep their own Git settings.
    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", &format!("worktrees::ownership::tests::{test}")]).current_dir(root).kill_on_drop(true);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().to_ascii_uppercase().starts_with("GIT_") {
            child.env_remove(key);
        }
    }
    child
        .env(FALLBACK_ROOT, root)
        .env("GIT_CONFIG_GLOBAL", root.join("gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(variable, value(root));
    #[cfg(windows)]
    child.creation_flags(0x0800_0000);
    let output = crate::shared::test_child_output(&mut child).await.unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn git_fallback_dubious_ownership_keeps_filesystem_linked_identity() {
    let Some(root) = std::env::var_os(FALLBACK_ROOT).map(PathBuf::from) else {
        run_fallback_child(
            "git_fallback_dubious_ownership_keeps_filesystem_linked_identity",
            "CNRS_TEST_DUBIOUS_CHECKOUT_ROOT",
            Path::to_path_buf,
        )
        .await;
        return;
    };
    let repo = root.join("repo");
    let linked = root.join("linked");
    let output = crate::git::command(&repo, &["rev-parse", "--show-toplevel"]).output().await.unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("dubious ownership"));
    assert_eq!(shares_common_directory_strict(&repo, &linked).await, Ok(true));
    crate::worktrees::root_probe_tests::assert_warm_git_fallback(
        &root,
        &repo,
        &repo.join("nested"),
        &linked,
        true,
        crate::worktrees::EventOwnership::Unavailable,
    )
    .await;
}

async fn git_common_dir(dir: &Path) -> Option<PathBuf> {
    let output =
        crate::git::run(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"], 16 * 1024).await.unwrap();
    if output.not_a_repository() {
        return None;
    }
    let text = output.ok().unwrap().text();
    Some(dunce::canonicalize(Path::new(text.trim())).unwrap())
}

#[tokio::test]
async fn git_ceiling_fast_path_matches_git_rev_parse_above_repo() {
    let Some(root) = std::env::var_os(FALLBACK_ROOT).map(PathBuf::from) else {
        run_fallback_child(
            "git_ceiling_fast_path_matches_git_rev_parse_above_repo",
            "GIT_CEILING_DIRECTORIES",
            Path::to_path_buf,
        )
        .await;
        return;
    };
    let repo = root.join("repo");
    let sub = repo.join("nested");
    let linked = root.join("linked");
    let linked_sub = linked.join("sub");
    let outside = root.join("outside");
    std::fs::create_dir(&linked_sub).unwrap();
    std::fs::create_dir(&outside).unwrap();

    assert!(crate::worktrees::inventory::root_verifier_uses_filesystem(""));
    assert!(!crate::worktrees::inventory::root_verifier_uses_filesystem("core.worktree\n/elsewhere\0"));
    for dir in [&repo, &linked, &sub, &linked_sub, &outside] {
        let expected = git_common_dir(dir).await;
        let trace = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let actual = crate::worktrees::fence_test_trace::REQUEST
            .scope(("ceiling-above", trace.clone()), read_common_directory(dir))
            .await
            .unwrap();
        assert_eq!(actual, expected, "dir={}", dir.display());
        assert!(
            trace.lock().unwrap().iter().all(|entry| !entry.contains("git command")),
            "fast path must not spawn Git for {}",
            dir.display()
        );
        assert_eq!(strict_common_directory(dir).await, Ok(expected));
    }
    assert_eq!(shares_common_directory_strict(&repo, &linked).await, Ok(true));
}

#[tokio::test]
async fn git_ceiling_fast_path_stops_at_ceiling_and_keeps_direct_roots() {
    let Some(root) = std::env::var_os(FALLBACK_ROOT).map(PathBuf::from) else {
        run_fallback_child(
            "git_ceiling_fast_path_stops_at_ceiling_and_keeps_direct_roots",
            "GIT_CEILING_DIRECTORIES",
            |root| root.join("repo"),
        )
        .await;
        return;
    };
    let repo = root.join("repo");
    let nested = repo.join("nested");
    let deep = nested.join("deep");
    let linked = root.join("linked");
    std::fs::create_dir(&deep).unwrap();

    assert!(crate::worktrees::inventory::root_verifier_uses_filesystem(""));
    assert!(!crate::worktrees::inventory::root_verifier_uses_filesystem("core.worktree\n/elsewhere\0"));
    // Root with `.git` directly (even when equal to the ceiling) and linked worktree
    // keep their Git common dir; descendants whose parent repo sits at/above the ceiling
    // stop at the ceiling and report non-Git (`Ok(None)`), matching `git rev-parse`.
    for dir in [&repo, &linked, &nested, &deep] {
        let expected = git_common_dir(dir).await;
        let trace = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let actual = crate::worktrees::fence_test_trace::REQUEST
            .scope(("ceiling-at-repo", trace.clone()), read_common_directory(dir))
            .await
            .unwrap();
        assert_eq!(actual, expected, "dir={}", dir.display());
        assert!(
            trace.lock().unwrap().iter().all(|entry| !entry.contains("git command")),
            "fast path must not spawn Git for {}",
            dir.display()
        );
        assert_eq!(strict_common_directory(dir).await, Ok(expected));
    }
    assert!(git_common_dir(&nested).await.is_none());
    assert!(git_common_dir(&deep).await.is_none());
    assert_eq!(shares_common_directory_strict(&repo, &linked).await, Ok(true));
    assert_eq!(shares_common_directory_strict(&repo, &nested).await, Ok(false));
}

async fn assert_ceiling_falls_back_to_git(dir: &Path, tag: &'static str) {
    assert_eq!(strict_common_directory(dir).await, Err(()), "expected fallback for {}", dir.display());
    let expected = git_common_dir(dir).await;
    let trace = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let actual = crate::worktrees::fence_test_trace::REQUEST
        .scope((tag, trace.clone()), read_common_directory(dir))
        .await
        .unwrap();
    assert_eq!(actual, expected, "fallback answer must match git rev-parse for {}", dir.display());
    assert!(
        trace.lock().unwrap().iter().any(|entry| entry.contains("git command rev-parse")),
        "expected git rev-parse fallback for {}",
        dir.display()
    );
}

#[tokio::test]
async fn git_ceiling_fallback_empty_entry_uses_git_rev_parse() {
    let Some(root) = std::env::var_os(FALLBACK_ROOT).map(PathBuf::from) else {
        let sep = if cfg!(windows) { ';' } else { ':' };
        run_fallback_child("git_ceiling_fallback_empty_entry_uses_git_rev_parse", "GIT_CEILING_DIRECTORIES", |root| {
            PathBuf::from(format!("{sep}{}", root.join("repo").display()))
        })
        .await;
        return;
    };
    let nested = root.join("repo").join("nested");
    assert_ceiling_falls_back_to_git(&nested, "ceiling-empty").await;
}

#[tokio::test]
async fn git_ceiling_fallback_rooted_or_relative_entry_uses_git_rev_parse() {
    let Some(root) = std::env::var_os(FALLBACK_ROOT).map(PathBuf::from) else {
        run_fallback_child(
            "git_ceiling_fallback_rooted_or_relative_entry_uses_git_rev_parse",
            "GIT_CEILING_DIRECTORIES",
            |root| {
                let repo = root.join("repo");
                #[cfg(windows)]
                {
                    let s = repo.to_string_lossy();
                    let rooted =
                        s.strip_prefix(|c: char| c.is_ascii_alphabetic()).and_then(|rest| rest.strip_prefix(':'));
                    PathBuf::from(rooted.expect("drive-prefixed test root"))
                }
                #[cfg(not(windows))]
                {
                    let _ = repo;
                    PathBuf::from("repo")
                }
            },
        )
        .await;
        return;
    };
    let nested = root.join("repo").join("nested");
    assert_ceiling_falls_back_to_git(&nested, "ceiling-rooted").await;
}

#[cfg(windows)]
#[tokio::test]
async fn git_ceiling_fallback_drive_relative_entry_uses_git_rev_parse() {
    let Some(root) = std::env::var_os(FALLBACK_ROOT).map(PathBuf::from) else {
        run_fallback_child(
            "git_ceiling_fallback_drive_relative_entry_uses_git_rev_parse",
            "GIT_CEILING_DIRECTORIES",
            |root| {
                let drive = root.to_string_lossy().chars().next().expect("drive letter");
                PathBuf::from(format!("{drive}:repo"))
            },
        )
        .await;
        return;
    };
    let nested = root.join("repo").join("nested");
    assert_ceiling_falls_back_to_git(&nested, "ceiling-drive-rel").await;
}

#[tokio::test]
async fn git_ceiling_fallback_canonicalization_failure_uses_git_rev_parse() {
    let Some(root) = std::env::var_os(FALLBACK_ROOT).map(PathBuf::from) else {
        run_fallback_child(
            "git_ceiling_fallback_canonicalization_failure_uses_git_rev_parse",
            "GIT_CEILING_DIRECTORIES",
            |root| root.join("missing-ceiling"),
        )
        .await;
        return;
    };
    let nested = root.join("repo").join("nested");
    assert_ceiling_falls_back_to_git(&nested, "ceiling-missing").await;
}

#[cfg(windows)]
#[tokio::test]
async fn git_ceiling_fallback_verbatim_target_uses_git_rev_parse() {
    let Some(root) = std::env::var_os(FALLBACK_ROOT).map(PathBuf::from) else {
        run_fallback_child(
            "git_ceiling_fallback_verbatim_target_uses_git_rev_parse",
            "GIT_CEILING_DIRECTORIES",
            |root| root.join("repo"),
        )
        .await;
        return;
    };
    assert_eq!(parse_ceiling_directories(Path::new(r"\\?\C:\repo\nested")), Err(()));
    let mut long_dir = PathBuf::from(format!(r"\\?\{}", root.join("repo").join("nested").display()));
    for segment in ["a".repeat(60), "b".repeat(60), "c".repeat(60), "d".repeat(60)] {
        long_dir.push(segment);
    }
    std::fs::create_dir_all(&long_dir).unwrap();
    let canonical = dunce::canonicalize(&long_dir).unwrap();
    assert!(canonical.to_string_lossy().starts_with(r"\\?\"), "expected verbatim canonical path: {canonical:?}");
    assert_eq!(strict_common_directory(&canonical).await, Err(()));
    let trace = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let _ = crate::worktrees::fence_test_trace::REQUEST
        .scope(("ceiling-verbatim", trace.clone()), read_common_directory(&canonical))
        .await;
    assert!(
        trace.lock().unwrap().iter().any(|entry| entry.contains("git command rev-parse")),
        "expected git rev-parse fallback for verbatim target"
    );
    let _ = std::fs::remove_dir_all(PathBuf::from(format!(r"\\?\{}", root.join("repo").join("nested").display())));
}

#[tokio::test]
async fn git_fallback_ambiguous_ceiling_refuses_a_filesystem_ownership_proof() {
    let Some(root) = std::env::var_os(FALLBACK_ROOT).map(PathBuf::from) else {
        run_fallback_child(
            "git_fallback_ambiguous_ceiling_refuses_a_filesystem_ownership_proof",
            "GIT_CEILING_DIRECTORIES",
            |root| root.join("repo").join("nested").join(".."),
        )
        .await;
        return;
    };
    let repo = root.join("repo");
    let nested = repo.join("nested");
    let output = crate::git::run(&nested, &["rev-parse", "--show-toplevel"], 4096).await.unwrap();
    assert!(output.not_a_repository(), "Git discovery must stop before reaching the parent checkout");
    assert_eq!(strict_common_directory(&nested).await, Err(()));
    let linked = root.join("linked");
    // Direct `.git` roots still keep their fast path even under an unnormalized ceiling.
    assert_eq!(shares_common_directory_strict(&repo, &linked).await, Ok(true));
    let inside = nested.join("child");
    std::fs::create_dir(&inside).unwrap();
    crate::worktrees::root_probe_tests::assert_warm_git_fallback(
        &root,
        &nested,
        &inside,
        &linked,
        true,
        crate::worktrees::EventOwnership::NotOwned,
    )
    .await;
}

#[tokio::test]
async fn git_fallback_missing_executable_keeps_filesystem_linked_identity() {
    let Some(root) = std::env::var_os(FALLBACK_ROOT).map(PathBuf::from) else {
        run_fallback_child("git_fallback_missing_executable_keeps_filesystem_linked_identity", "PATH", |root| {
            root.join("empty-bin")
        })
        .await;
        return;
    };
    let repo = root.join("repo");
    let linked = root.join("linked");
    let error = crate::git::run(&linked, &["rev-parse", "--show-toplevel"], 4096).await.err().unwrap();
    assert!(crate::git::is_missing_git(&error));
    let common = dunce::canonicalize(repo.join(".git")).unwrap();
    assert_eq!(strict_common_directory(&linked).await, Ok(Some(common)));
    assert_eq!(shares_common_directory_strict(&repo, &linked).await, Ok(true));
    assert_eq!(shares_common_directory_strict(&repo, &root.join("empty-bin")).await, Ok(false));
    crate::worktrees::root_probe_tests::assert_warm_git_fallback(
        &root,
        &repo,
        &repo.join("nested"),
        &linked,
        false,
        crate::worktrees::EventOwnership::NotOwned,
    )
    .await;
}

#[test]
#[cfg(windows)]
fn network_path_guard_admits_same_unc_share_and_rejects_foreign_targets() {
    let unc = Path::new(r"\\Truenas02\2026\project");
    let local = Path::new(r"C:\Work\repo");
    let ok = |anchor: &Path, raw: &str| reject_network_path_against(Some(anchor), raw, Path::new(raw)).is_ok();
    assert!(ok(unc, r"\\Truenas02\2026\project\sub"));
    assert!(ok(unc, r"\\truenas02\2026\other"));
    assert!(!ok(unc, r"\\Truenas02\2025\project"));
    assert!(!ok(unc, r"\\attacker\share\probe"));
    assert!(!ok(unc, r"//Truenas02/2026/project"));
    assert!(!ok(unc, r"\\.\pipe\probe"));
    assert!(!ok(local, r"\\Truenas02\2026\project"));
    assert_eq!(resolve_media_path_checked(Path::new(""), None, r"\\Truenas02\2026\project"), Ok(None));
    assert_eq!(resolve_media_path_checked(Path::new(""), Some(local), r"\\Truenas02\2026\project"), Ok(None));
    assert_eq!(resolve_media_path_checked(Path::new(""), Some(unc), r"\\attacker\share\probe"), Ok(None));
}

#[test]
fn resolve_media_path_checked_defers_canonicalize_without_changing_nested_dotdot_or_missing_tail() {
    let base = crate::shared::test_dir("media-deferred-canon");
    let scope = dunce::canonicalize(&base).unwrap();
    let nested = scope.join("a").join("b").join("c");
    let sibling = scope.join("a").join("d");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir_all(&sibling).unwrap();

    assert_eq!(
        resolve_media_path_checked(&scope, Some(&scope), &nested.to_string_lossy()),
        Ok(Some((nested.clone(), nested.clone())))
    );
    let via_dotdot = nested.join("..").join("..").join("d");
    assert_eq!(
        resolve_media_path_checked(&scope, Some(&scope), &via_dotdot.to_string_lossy()),
        Ok(Some((sibling.clone(), sibling.clone())))
    );
    let missing_tail = nested.join("future").join("leaf");
    assert_eq!(
        resolve_media_path_checked(&scope, Some(&scope), &missing_tail.to_string_lossy()),
        Ok(Some((missing_tail, nested.clone())))
    );
    let missing_then_dotdot = nested.join("missing").join("..").join("..").join("..").join("d");
    assert_eq!(
        resolve_media_path_checked(&scope, Some(&scope), &missing_then_dotdot.to_string_lossy()),
        Ok(Some((sibling.clone(), sibling)))
    );
    let _ = std::fs::remove_dir_all(&base);
}
