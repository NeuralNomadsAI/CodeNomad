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

    // Cross-platform rejections (UNC / device prefixes / parent traversal / NUL / unknown ~user).
    for bad in [
        "",
        "//server/share/evil.gitconfig",
        r"\\server\share\evil.gitconfig",
        r"\\.\pipe\evil",
        r"\\?\C:\evil.gitconfig",
        "../escape.gitconfig",
        "~/../escape.gitconfig",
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

    let _ = std::fs::remove_dir_all(&base);
}
