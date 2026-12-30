use super::git::is_safe_git_pointer;
use super::pattern::RuleSet;
use super::*;

#[test]
fn parses_comments_negations_directory_only_escapes_bom_and_globs() {
    let rules = RuleSet::parse(
        "\u{FEFF}# comment\n\
         generated/\r\n\
         *.log\n\
         !important.log\n\
         /root-only.txt\n\
         a/**/b.txt\n\
         inside/**\n\
         !inside/keep.txt\n\
         \\#literal-hash\n\
         \\!literal-bang\n\
         trail\\ \n\
         [!a-z].dat\n\
         [\\^x].car\n\
         [z\\-a].dash\n\
         [a--b].dbl\n\
         foo[.-0]bar\n",
    )
    .unwrap();

    assert_eq!(rules.check("generated", true), Decision::Ignored);
    assert_eq!(rules.check("sub/generated", true), Decision::Ignored);
    assert_eq!(rules.check("generated", false), Decision::None);
    assert_eq!(rules.check("app.log", false), Decision::Ignored);
    assert_eq!(rules.check("dir/important.log", false), Decision::Unignored);
    assert_eq!(rules.check("root-only.txt", false), Decision::Ignored);
    assert_eq!(rules.check("sub/root-only.txt", false), Decision::None);
    assert_eq!(rules.check("a/b.txt", false), Decision::Ignored);
    assert_eq!(rules.check("a/x/y/b.txt", false), Decision::Ignored);
    assert_eq!(rules.check("inside", true), Decision::None);
    assert_eq!(rules.check("inside/drop.txt", false), Decision::Ignored);
    assert_eq!(rules.check("inside/keep.txt", false), Decision::Unignored);
    assert_eq!(rules.check("#literal-hash", false), Decision::Ignored);
    assert_eq!(rules.check("!literal-bang", false), Decision::Ignored);
    assert_eq!(rules.check("trail ", false), Decision::Ignored);
    assert_eq!(rules.check("1.dat", false), Decision::Ignored);
    assert_eq!(rules.check("a.dat", false), Decision::None);
    assert_eq!(rules.check("^.car", false), Decision::Ignored);
    assert_eq!(rules.check("x.car", false), Decision::Ignored);
    assert_eq!(rules.check("y.car", false), Decision::None);
    assert_eq!(rules.check("-.dash", false), Decision::Ignored);
    assert_eq!(rules.check("z.dash", false), Decision::Ignored);
    assert_eq!(rules.check("m.dash", false), Decision::None);
    assert_eq!(rules.check("-.dbl", false), Decision::Ignored);
    assert_eq!(rules.check("a.dbl", false), Decision::Ignored);
    assert_eq!(rules.check("foo.bar", false), Decision::Ignored);
    assert_eq!(rules.check("foo0bar", false), Decision::Ignored);
    assert_eq!(rules.check("foo/bar", false), Decision::None);
}

#[test]
fn dot_ignore_overrides_nested_gitignore_and_respects_directory_hierarchy() {
    let dir = crate::shared::test_dir("ignore-hierarchy");
    fs::create_dir_all(dir.join(".git").join("info")).unwrap();
    fs::create_dir_all(dir.join("sub")).unwrap();
    fs::write(dir.join(".git").join("info").join("exclude"), "excluded-by-info.txt\n").unwrap();
    fs::write(dir.join(".gitignore"), "*.log\n.env\ngen/\n").unwrap();
    fs::write(dir.join(".ignore"), "!.env\n*.snap\ncustom-ignore/\n").unwrap();
    // Nested `.gitignore` tries to ignore `.env` and unignore `keep.snap`, and also unignores `sub.log`.
    fs::write(dir.join("sub").join(".gitignore"), ".env\n!keep.snap\n!sub.log\n").unwrap();

    let root_anc = IgnoreLayer::for_ancestors(&dir, true, true);
    let root_layer = IgnoreLayer::enter_dir(root_anc, "", &dir, true, true);
    let sub_layer = IgnoreLayer::enter_dir(root_layer.clone(), "sub", &dir.join("sub"), true, true);

    assert_eq!(IgnoreLayer::check(root_layer.as_ref(), "excluded-by-info.txt", false), Decision::Ignored);
    assert_eq!(IgnoreLayer::check(root_layer.as_ref(), ".env", false), Decision::Unignored);
    assert_eq!(IgnoreLayer::check(root_layer.as_ref(), "debug.log", false), Decision::Ignored);
    assert_eq!(IgnoreLayer::check(root_layer.as_ref(), "custom-ignore", true), Decision::Ignored);
    // Root `.ignore` overrides nested `sub/.gitignore` in both directions.
    assert_eq!(IgnoreLayer::check(sub_layer.as_ref(), "sub/.env", false), Decision::Unignored);
    assert_eq!(IgnoreLayer::check(sub_layer.as_ref(), "sub/keep.snap", false), Decision::Ignored);
    // Nested `sub/.gitignore` still overrides root `.gitignore`.
    assert_eq!(IgnoreLayer::check(sub_layer.as_ref(), "sub/sub.log", false), Decision::Unignored);
    assert_eq!(IgnoreLayer::check(sub_layer.as_ref(), "sub/other.log", false), Decision::Ignored);

    // Non-UTF-8 bytes in a comment line do not discard the rest of the ignore file.
    fs::write(dir.join("sub").join(".ignore"), b"# invalid \xFF\xFE comment\nbin-ignored.txt\n").unwrap();
    invalidate_path(&dir.join("sub").join(".ignore"));
    let sub_with_bin = IgnoreLayer::enter_dir(root_layer.clone(), "sub", &dir.join("sub"), true, true);
    assert_eq!(IgnoreLayer::check(sub_with_bin.as_ref(), "sub/bin-ignored.txt", false), Decision::Ignored);

    // With `.gitignore` disabled, only `.ignore` applies.
    let dot_only = IgnoreLayer::enter_dir(None, "", &dir, false, true);
    assert_eq!(IgnoreLayer::check(dot_only.as_ref(), "gen", true), Decision::None);
    assert_eq!(IgnoreLayer::check(dot_only.as_ref(), "custom-ignore", true), Decision::Ignored);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn rejects_unc_and_device_gitdir_pointers_while_allowing_verbatim_local_disks() {
    assert!(!is_safe_git_pointer(r"\\attacker\share\repo", Path::new(r"\\attacker\share\repo")));
    assert!(!is_safe_git_pointer("//attacker/share/repo", Path::new("//attacker/share/repo")));
    assert!(!is_safe_git_pointer(r"\\.\pipe\evil", Path::new(r"\\.\pipe\evil")));
    assert!(!is_safe_git_pointer(r"\\?\UNC\attacker\share", Path::new(r"\\?\UNC\attacker\share")));
    assert!(!is_safe_git_pointer(r"\\?\GLOBALROOT\Device\Harddisk0", Path::new(r"\\?\GLOBALROOT\Device\Harddisk0")));
    assert!(!is_safe_git_pointer(r"\Device\Mup\attacker\share", Path::new(r"\Device\Mup\attacker\share")));
    assert!(!is_safe_git_pointer(r"\??\pipe\evil", Path::new(r"\??\pipe\evil")));
    #[cfg(windows)]
    {
        assert!(!is_safe_git_pointer("CON", Path::new("CON")));
        assert!(!is_safe_git_pointer("COM1.txt", Path::new("COM1.txt")));
        assert!(!is_safe_git_pointer(r"D:\repo\foo:stream", Path::new(r"D:\repo\foo:stream")));
    }
    assert!(is_safe_git_pointer(r"\\?\D:\CodeNomad\.git", Path::new(r"\\?\D:\CodeNomad\.git")));
    assert!(is_safe_git_pointer("../.git/worktrees/wt1", Path::new("/repo/.git/worktrees/wt1")));
}

#[test]
fn rule_set_order_precedence_between_basename_and_anchored_buckets() {
    let later_basename = RuleSet::parse("/src/keep.log\n!keep.log\n").unwrap();
    assert_eq!(later_basename.check("src/keep.log", false), Decision::Unignored);

    let later_anchored = RuleSet::parse("*.log\n!/src/keep.log\n").unwrap();
    assert_eq!(later_anchored.check("src/keep.log", false), Decision::Unignored);
    assert_eq!(later_anchored.check("src/drop.log", false), Decision::Ignored);

    let dir_only_basename = RuleSet::parse("/src/name\n!name/\n").unwrap();
    assert_eq!(dir_only_basename.check("src/name", false), Decision::Ignored);
    assert_eq!(dir_only_basename.check("src/name", true), Decision::Unignored);
}

#[test]
fn enter_dir_hints_matches_enter_dir_and_skips_absent_files() {
    let mut hints = DirIgnoreHints::default();
    hints.observe("main.rs");
    assert!(!hints.has_git && !hints.has_gitignore && !hints.has_dot_ignore);
    hints.observe(".GiT");
    hints.observe(".GitIgnore");
    hints.observe(".IGNORE");
    assert!(hints.has_git && hints.has_gitignore && hints.has_dot_ignore);

    let dir = crate::shared::test_dir("ignore-hints");
    let plain = dir.join("plain");
    let nested = dir.join("nested");
    let child = nested.join("child");
    fs::create_dir_all(&plain).unwrap();
    fs::create_dir_all(nested.join(".git").join("info")).unwrap();
    fs::create_dir_all(&child).unwrap();
    fs::write(nested.join(".git").join("info").join("exclude"), "excl.txt\n").unwrap();
    fs::write(nested.join(".gitignore"), "*.log\n").unwrap();
    fs::write(nested.join(".ignore"), "!keep.log\n").unwrap();

    let base = IgnoreLayer::enter_dir(None, "", &nested, true, true).unwrap();
    assert!(base.has_gitignore && base.has_dot_ignore);
    let skipped =
        IgnoreLayer::enter_dir_hints(Some(base.clone()), "plain", &plain, true, true, DirIgnoreHints::default())
            .unwrap();
    assert!(Rc::ptr_eq(&base, &skipped));

    let all_hints = DirIgnoreHints { has_git: true, has_gitignore: true, has_dot_ignore: true };
    let via_hints = IgnoreLayer::enter_dir_hints(None, "nested", &nested, true, true, all_hints).unwrap();
    let via_full = IgnoreLayer::enter_dir(None, "nested", &nested, true, true).unwrap();
    for (rel, is_dir) in
        [("nested/excl.txt", false), ("nested/a.log", false), ("nested/keep.log", false), ("nested/ok.rs", false)]
    {
        assert_eq!(IgnoreLayer::check(Some(&via_hints), rel, is_dir), IgnoreLayer::check(Some(&via_full), rel, is_dir));
    }

    let gitignore_only = IgnoreLayer::enter_dir_hints(
        None,
        "nested",
        &nested,
        true,
        false,
        DirIgnoreHints { has_git: true, has_gitignore: true, has_dot_ignore: false },
    )
    .unwrap();
    assert!(gitignore_only.has_gitignore && !gitignore_only.has_dot_ignore);
    fs::write(child.join(".ignore"), "child-only.tmp\n").unwrap();
    let inherited = IgnoreLayer::enter_dir_hints(
        Some(gitignore_only.clone()),
        "nested/child",
        &child,
        true,
        true,
        DirIgnoreHints { has_git: false, has_gitignore: false, has_dot_ignore: true },
    )
    .unwrap();
    assert!(!Rc::ptr_eq(&gitignore_only, &inherited));
    assert!(inherited.has_gitignore && inherited.has_dot_ignore);
    assert_eq!(IgnoreLayer::check(Some(&inherited), "nested/child/child-only.tmp", false), Decision::Ignored);
    assert_eq!(IgnoreLayer::check(Some(&inherited), "nested/child/a.log", false), Decision::Ignored);
    assert_eq!(IgnoreLayer::check(Some(&inherited), "nested/child/ok.rs", false), Decision::None);

    let _ = fs::remove_dir_all(dir);
}

#[cfg(windows)]
#[test]
fn check_component_windows_device_stems_parity() {
    for reserved in ["con", "ConOut$", "Com1", "lpt¹", "COM³", "nul.txt"] {
        assert!(crate::fs_util::check_component(reserved).is_err(), "expected reserved rejection for {reserved}");
    }
    for stem in ["con", "ConOut$", "Com1", "lpt¹", "COM³", "nul"] {
        assert!(crate::fs_util::is_windows_device_stem(stem), "expected device stem for {stem}");
    }
    for ok in ["éé", "éa", "co", "com0", "com10", "con1", "main.rs"] {
        assert!(!crate::fs_util::is_windows_device_stem(ok), "expected non-device stem for {ok}");
        assert!(crate::fs_util::check_component(ok).is_ok(), "expected valid component for {ok}");
    }
}
