use super::*;
use std::ffi::OsString;

fn test_env(home: &Path) -> ConfigEnvSnapshot {
    ConfigEnvSnapshot {
        global: None,
        system: None,
        no_system: Some(OsString::from("1")),
        home: Some(home.as_os_str().to_os_string()),
        user_profile: None,
        home_drive: None,
        home_path: None,
        xdg_config_home: None,
        program_data: None,
        hooks: crate::git::hooks(),
    }
}

#[test]
fn non_prestamped_origin_or_include_fails_closed_on_watch() {
    let base = crate::shared::test_dir("config-watch-fail-closed");
    let home = base.join("home");
    let repo = base.join("repo");
    let common = repo.join(".git");
    let extra = base.join("extra.gitconfig");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&common).unwrap();
    std::fs::write(common.join("config"), "[core]\n\tbare = false\n").unwrap();
    std::fs::write(&extra, "[user]\n\tname = Extra\n").unwrap();

    let env = test_env(&home);
    let base_paths = candidate_config_paths(&common, &common, &env).unwrap();
    let pre_stamps = stamp_all(&base_paths).unwrap();

    // Baseline: only pre-stamped files appear -> watch is active.
    let local_raw = format!("local\0file:{}\0core.bare\nfalse\0", common.join("config").display());
    let baseline = analyze_config(&repo, local_raw, env.clone(), Some(base_paths.clone()), Some(pre_stamps.clone()));
    assert!(baseline.watch.is_some(), "only pre-stamped files must allow stamp-based ConfigAfter");

    // Any extra `file:` origin outside `base_paths` (not in `pre_stamps`) must fail closed.
    let extra_origin_raw = format!(
        "local\0file:{}\0core.bare\nfalse\0local\0file:{}\0user.name\nExtra\0",
        common.join("config").display(),
        extra.display()
    );
    let with_extra_origin =
        analyze_config(&repo, extra_origin_raw, env.clone(), Some(base_paths.clone()), Some(pre_stamps.clone()));
    assert!(
        with_extra_origin.watch.is_none(),
        "an origin not pre-stamped before git config must fail closed to re-running git config"
    );

    // An `include.path` pointing outside `base_paths` must also fail closed.
    let include_raw = format!("local\0file:{}\0include.path\n{}\0", common.join("config").display(), extra.display());
    let with_include = analyze_config(&repo, include_raw, env, Some(base_paths), Some(pre_stamps));
    assert!(with_include.watch.is_none(), "an include.path target not pre-stamped before git config must fail closed");

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn resolve_include_target_and_origin_reject_unc_device_ads_and_drive_relative() {
    let base = crate::shared::test_dir("config-path-admission");
    let origin = base.join("gitconfig");
    std::fs::write(&origin, "[user]\n\tname = Origin\n").unwrap();
    let env = test_env(&base);

    // Cross-platform rejections (UNC / device prefixes / parent traversal / NUL / unknown ~user / ~/abs).
    for bad in [
        "",
        "//server/share/evil.gitconfig",
        r"\\server\share\evil.gitconfig",
        r"\\.\pipe\evil",
        r"\\?\C:\evil.gitconfig",
        "../escape.gitconfig",
        "~/../escape.gitconfig",
        "~//tmp/safe.gitconfig",
        r"~/\tmp\safe.gitconfig",
        "~otheruser/evil.gitconfig",
        "foo\0bar",
    ] {
        assert_eq!(
            resolve_include_target(Some(&origin), bad, &env),
            None,
            "resolve_include_target must reject {bad:?}"
        );
        if !bad.starts_with('~') {
            assert_eq!(resolve_origin_path(&base, bad), None, "resolve_origin_path must reject {bad:?}");
        }
    }

    #[cfg(windows)]
    for bad in [
        "/root-relative.gitconfig",
        r"\root-relative.gitconfig",
        "C:drive-relative.gitconfig",
        "C:/tmp/file.gitconfig:stream",
        "rel:stream",
        "CON",
        "AUX.gitconfig",
        "C:/tmp/COM1",
        "~/CON",
        "~/foo:ads",
        "~/C:/safe.gitconfig",
        r"~\C:\safe.gitconfig",
    ] {
        assert_eq!(
            resolve_include_target(Some(&origin), bad, &env),
            None,
            "Windows resolve_include_target must reject {bad:?}"
        );
        if !bad.starts_with('~') {
            assert_eq!(resolve_origin_path(&base, bad), None, "Windows resolve_origin_path must reject {bad:?}");
        }
    }

    // Valid relative and ~/ targets stay admitted.
    let valid_rel = resolve_include_target(Some(&origin), "safe.gitconfig", &env).unwrap();
    assert_eq!(valid_rel, base.join("safe.gitconfig"));
    let valid_tilde = resolve_include_target(Some(&origin), "~/work.gitconfig", &env).unwrap();
    assert_eq!(valid_tilde, base.join("work.gitconfig"));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn candidate_config_paths_fails_closed_on_relative_env_paths() {
    let base = crate::shared::test_dir("config-relative-env");
    let home = base.join("home");
    let common = base.join("repo").join(".git");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&common).unwrap();

    let mut global_rel = test_env(&home);
    global_rel.global = Some(OsString::from("relative-global.gitconfig"));
    assert_eq!(
        candidate_config_paths(&common, &common, &global_rel),
        None,
        "relative GIT_CONFIG_GLOBAL must fail closed"
    );

    let mut system_rel = test_env(&home);
    system_rel.no_system = None;
    system_rel.system = Some(OsString::from("relative-system.gitconfig"));
    assert_eq!(
        candidate_config_paths(&common, &common, &system_rel),
        None,
        "relative GIT_CONFIG_SYSTEM must fail closed"
    );

    let mut xdg_rel = test_env(&home);
    xdg_rel.xdg_config_home = Some(OsString::from("relative-xdg"));
    assert_eq!(candidate_config_paths(&common, &common, &xdg_rel), None, "relative XDG_CONFIG_HOME must fail closed");

    let mut all_abs = test_env(&home);
    all_abs.no_system = None;
    all_abs.system = Some(base.join("sys.gitconfig").into_os_string());
    all_abs.global = Some(base.join("glob.gitconfig").into_os_string());
    assert!(
        candidate_config_paths(&common, &common, &all_abs).is_some(),
        "absolute local env config paths must be admitted"
    );

    #[cfg(windows)]
    {
        let mut pd_rel = test_env(&home);
        pd_rel.no_system = None;
        pd_rel.program_data = Some(OsString::from("relative-programdata"));
        assert_eq!(candidate_config_paths(&common, &common, &pd_rel), None, "relative PROGRAMDATA must fail closed");
    }

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn include_if_onbranch_and_failed_or_git_verified_targets_disable_watch() {
    let base = crate::shared::test_dir("config-include-if-watch");
    let home = base.join("home");
    let repo = base.join("repo");
    let common = repo.join(".git");
    let safe_file = base.join("safe.gitconfig");
    let bad_file = base.join("bad.gitconfig");
    let missing_file = base.join("missing.gitconfig");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&common).unwrap();
    std::fs::write(common.join("config"), "[core]\n\tbare = false\n").unwrap();
    std::fs::write(&safe_file, "[user]\n\temail = work@example.invalid\n").unwrap();
    std::fs::write(&bad_file, "[core]\n\tworktree = /elsewhere\n").unwrap();

    let env = test_env(&home);
    let base_paths = candidate_config_paths(&common, &common, &env).unwrap();
    let pre_stamps = stamp_all(&base_paths).unwrap();
    let local_cfg = common.join("config");

    // 1. Safe gitdir includeIf keeps watch active and RootVerifier::Filesystem.
    let gitdir_raw =
        format!("local\0file:{}\0includeif.gitdir:nowhere.path\n{}\0", local_cfg.display(), safe_file.display());
    let gitdir_cfg = analyze_config(&repo, gitdir_raw, env.clone(), Some(base_paths.clone()), Some(pre_stamps.clone()));
    assert!(matches!(gitdir_cfg.verifier(), RootVerifier::Filesystem));
    assert!(gitdir_cfg.watch.is_some());

    // 2. includeIf.onbranch: depends on HEAD outside watched config files -> watch must be None.
    let onbranch_raw =
        format!("local\0file:{}\0includeif.onbranch:main.path\n{}\0", local_cfg.display(), safe_file.display());
    let onbranch_cfg =
        analyze_config(&repo, onbranch_raw, env.clone(), Some(base_paths.clone()), Some(pre_stamps.clone()));
    assert!(onbranch_cfg.watch.is_none(), "includeIf.onbranch must fail closed on watch");

    // 3. Missing includeIf target -> RootVerifier::Git and watch must be None.
    let missing_raw =
        format!("local\0file:{}\0includeif.gitdir:nowhere.path\n{}\0", local_cfg.display(), missing_file.display());
    let missing_cfg =
        analyze_config(&repo, missing_raw, env.clone(), Some(base_paths.clone()), Some(pre_stamps.clone()));
    assert!(matches!(missing_cfg.verifier(), RootVerifier::Git));
    assert!(missing_cfg.watch.is_none(), "missing includeIf target must disable watch");

    // 4. Rejected (topology-affecting) includeIf target -> RootVerifier::Git and watch must be None.
    let bad_raw =
        format!("local\0file:{}\0includeif.gitdir:nowhere.path\n{}\0", local_cfg.display(), bad_file.display());
    let bad_cfg = analyze_config(&repo, bad_raw, env.clone(), Some(base_paths.clone()), Some(pre_stamps.clone()));
    assert!(matches!(bad_cfg.verifier(), RootVerifier::Git));
    assert!(bad_cfg.watch.is_none(), "rejected includeIf target must disable watch");

    // 5. Already RootVerifier::Git (e.g. core.worktree) with an includeIf target -> watch must be None.
    let git_and_inc_raw = format!(
        "local\0file:{}\0core.worktree\n{}\0local\0file:{}\0includeif.gitdir:nowhere.path\n{}\0",
        local_cfg.display(),
        repo.display(),
        local_cfg.display(),
        safe_file.display(),
    );
    let git_and_inc_cfg = analyze_config(&repo, git_and_inc_raw, env, Some(base_paths), Some(pre_stamps));
    assert!(matches!(git_and_inc_cfg.verifier(), RootVerifier::Git));
    assert!(git_and_inc_cfg.watch.is_none(), "includeIf targets under RootVerifier::Git must disable watch");

    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(windows)]
#[test]
fn push_system_prefixes_covers_git_bash_subsystem_bins() {
    for bin in [r"C:\Program Files\Git\mingw64\bin\git.exe", r"C:\Program Files\Git\clangarm64\bin\git.exe"] {
        let mut found = Vec::new();
        push_system_prefixes(&mut found, Path::new(bin));
        assert!(
            found.contains(&PathBuf::from(r"C:\Program Files\Git\etc\gitconfig")),
            "{bin} must pre-stamp the Git root etc/gitconfig: {found:?}"
        );
    }

    let mut cmd_found = Vec::new();
    push_system_prefixes(&mut cmd_found, Path::new(r"C:\Program Files\Git\cmd\git.exe"));
    assert!(cmd_found.contains(&PathBuf::from(r"C:\Program Files\Git\etc\gitconfig")));
    assert!(cmd_found.contains(&PathBuf::from(r"C:\Program Files\Git\mingw64\etc\gitconfig")));
    assert!(cmd_found.contains(&PathBuf::from(r"C:\Program Files\Git\clangarm64\etc\gitconfig")));
}
