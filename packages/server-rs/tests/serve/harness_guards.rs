use super::*;

#[test]
fn test_root_isolation_guard_rejects_home_and_allows_windows_temp_children() {
    let home = Path::new("/users/dev");
    let temp = Path::new("/users/dev/AppData/Local/Temp");
    let nested_temp = Path::new("/users/dev/AppData/Local/Temp/session-2");
    assert!(is_isolated_test_root(Path::new("/tmp/cnrs-1"), Some(home), Some(Path::new("/tmp")), false));
    assert!(!is_isolated_test_root(home, Some(home), Some(temp), true));
    assert!(!is_isolated_test_root(temp, Some(home), Some(temp), true));
    assert!(!is_isolated_test_root(Path::new("/users/dev/.config/codenomad"), Some(home), Some(temp), true));
    assert!(!is_isolated_test_root(
        Path::new("/users/dev/AppData/Local/CodeNomad/cnrs-1"),
        Some(home),
        Some(Path::new("/users/dev/AppData/Local/CodeNomad")),
        true,
    ));
    assert!(is_isolated_test_root(Path::new("/users/dev/AppData/Local/Temp/cnrs-1"), Some(home), Some(temp), true));
    assert!(is_isolated_test_root(
        Path::new("/users/dev/AppData/Local/Temp/session-2/cnrs-1"),
        Some(home),
        Some(nested_temp),
        true,
    ));
    assert!(!is_isolated_test_root(Path::new("/users/dev/AppData/Local/Temp/cnrs-1"), Some(home), Some(temp), false));
    assert!(!is_isolated_test_root(Path::new("/tmp/cnrs-1"), None, Some(Path::new("/tmp")), false));
}

#[test]
fn scratch_base_skips_cargo_target_tmpdir_inside_git_checkout() {
    let root = scratch("scratch-base");
    let home = root.join("home");
    let home_temp = home.join("AppData/Local/Temp");
    let outside_temp = root.join("temp");
    let clean_cargo_tmp = root.join("target/tmp");
    let git_repo = root.join("repo");
    let git_cargo_tmp = git_repo.join("packages/server-rs/target/tmp");
    let worktree = root.join("worktree");
    let worktree_cargo_tmp = worktree.join("target/tmp");
    for dir in
        [&home_temp, &outside_temp, &clean_cargo_tmp, &git_repo.join(".git"), &git_cargo_tmp, &worktree_cargo_tmp]
    {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(worktree.join(".git"), "gitdir: ../repo/.git/worktrees/wt\n").unwrap();
    let canonical_home = dunce::canonicalize(&home).unwrap();

    assert_eq!(choose_scratch_base(&outside_temp, Some(&canonical_home), Some(&clean_cargo_tmp)), outside_temp);
    assert_eq!(choose_scratch_base(&home_temp, Some(&canonical_home), Some(&clean_cargo_tmp)), clean_cargo_tmp);
    assert_eq!(choose_scratch_base(&git_cargo_tmp, Some(&canonical_home), Some(&clean_cargo_tmp)), clean_cargo_tmp);
    assert_eq!(choose_scratch_base(&home_temp, Some(&canonical_home), Some(&git_cargo_tmp)), home_temp);
    assert_eq!(choose_scratch_base(&home_temp, Some(&canonical_home), Some(&worktree_cargo_tmp)), home_temp);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn local_serve_command_guard_rejects_non_loopback_hosts_and_env() {
    let ok = |configure: &dyn Fn(&mut std::process::Command)| {
        let mut cmd = std::process::Command::new("codenomad-rs");
        configure(&mut cmd);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || assert_loopback_command(&cmd))).is_ok()
    };
    assert!(ok(&|c| {
        c.args(["serve", "--host", "127.0.0.1", "--host=[::1]", "--host=LOCALHOST"]);
        c.env("CLI_HOST", "::ffff:127.0.0.1").env("CNRS_HTTPS_BIND", "127.0.0.1:0");
    }));
    assert!(!ok(&|c| {
        c.args(["serve", "--host", "0.0.0.0"]);
    }));
    assert!(!ok(&|c| {
        c.args(["serve", "--host=::"]);
    }));
    assert!(!ok(&|c| {
        c.args(["serve", "--host-from-config"]);
    }));
    assert!(!ok(&|c| {
        c.args(["serve", "--host", "127.0.0.1"]).env("CODENOMAD_LOCKED_HOST", "0.0.0.0");
    }));
    assert!(!ok(&|c| {
        c.args(["serve"]).env("CLI_HOST", "::");
    }));
    assert!(!ok(&|c| {
        c.env("CNRS_HTTPS_BIND", "0.0.0.0:9898");
    }));
}
