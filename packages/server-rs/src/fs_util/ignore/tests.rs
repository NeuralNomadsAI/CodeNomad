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
