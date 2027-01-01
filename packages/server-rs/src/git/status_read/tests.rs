use super::{
    bad,
    parse::{
        DiffSide, MAX_WHITESPACE_PATHSPECS, PrefixText, RawOrStat, RawScan, WhitespaceScope, add_raw_and_stats,
        assemble_status, changes, decode_nul_prefix, numstats, parse_raw_and_stats, scan_raw_section, whitespace_scope,
    },
    read_unstaged_and_whitespace,
};
use std::collections::BTreeMap;

fn pt(text: &str, truncated: bool) -> PrefixText {
    PrefixText { text: text.to_owned(), truncated }
}

fn combined(text: &str, truncated: bool) -> DiffSide {
    DiffSide::Combined(pt(text, truncated))
}

#[test]
fn decode_nul_prefix_trims_to_last_complete_record_boundary() {
    let truncated = decode_nul_prefix(b"a.txt\0b.txt\0partial_utf8_\xC3".to_vec(), true).unwrap();
    assert!(truncated.truncated);
    assert_eq!(truncated.text, "a.txt\0b.txt\0");

    let no_nul = decode_nul_prefix(b"only_partial_without_nul".to_vec(), true).unwrap();
    assert!(no_nul.truncated);
    assert!(no_nul.text.is_empty());

    let exact = decode_nul_prefix(b"a.txt\0".to_vec(), false).unwrap();
    assert!(!exact.truncated);
    assert_eq!(exact.text, "a.txt\0");
    assert!(decode_nul_prefix(b"bad-\xFF\0".to_vec(), false).is_err());
}

#[test]
fn changes_and_numstats_ignore_incomplete_trailing_records_on_truncation() {
    // Cut right after status code or rename source path.
    assert_eq!(changes("M\0a.rs\0M\0").collect::<Vec<_>>(), vec![("M", "a.rs", None)]);
    assert_eq!(
        changes("R100\0old.rs\0new.rs\0R100\0orphan.rs\0").collect::<Vec<_>>(),
        vec![("R100", "new.rs", Some("old.rs"))]
    );
    assert_eq!(
        numstats("3\t1\ta.rs\x004\t0\t\0old.rs\0new.rs\x005\t2\t\0orphan.rs\0").collect::<Vec<_>>(),
        vec![("a.rs", None, (3, 1, false)), ("new.rs", Some("old.rs"), (4, 0, false))]
    );
}

#[test]
fn add_raw_and_stats_parses_all_kinds_renames_copies_and_truncates_safely() {
    let full = concat!(
        ":000000 100644 0 1 A\0added.rs\0",
        ":100644 100644 1 2 M\0mod.rs\0",
        ":100644 120000 1 2 T\0type.rs\0",
        ":100644 000000 1 0 D\0del.rs\0",
        ":100644 100644 1 2 R095\0old.rs\0new.rs\0",
        ":100644 100644 1 2 C100\0src.rs\0copy.rs\0",
        ":000000 000000 0 0 U\0conflict.rs\0",
        ":100644 100755 3 3 M\0script.sh\0",
        ":160000 160000 4 5 M\0submod\0",
        ":100644 100644 1 2 M\0bin.dat\0",
        "3\t0\tadded.rs\0",
        "2\t1\tmod.rs\0",
        "1\t1\ttype.rs\0",
        "0\t4\tdel.rs\0",
        "4\t2\t\0old.rs\0new.rs\0",
        "1\t0\t\0src.rs\0copy.rs\0",
        "0\t0\tscript.sh\0",
        "1\t1\tsubmod\0",
        "-\t-\tbin.dat\0",
    );
    let mut map = BTreeMap::new();
    let mut truncated = false;
    add_raw_and_stats(&mut map, full, true, 32, &mut truncated);
    assert!(!truncated);
    assert_eq!(map.len(), 10);
    assert_eq!(map["added.rs"].staged_status, Some("added"));
    assert_eq!(map["added.rs"].staged_additions, 3);
    assert_eq!(map["mod.rs"].staged_status, Some("modified"));
    assert_eq!(map["mod.rs"].staged_additions, 2);
    assert_eq!(map["mod.rs"].staged_deletions, 1);
    assert_eq!(map["type.rs"].staged_status, Some("modified"));
    assert_eq!(map["del.rs"].staged_status, Some("deleted"));
    assert_eq!(map["del.rs"].staged_deletions, 4);
    assert_eq!(map["new.rs"].staged_status, Some("renamed"));
    assert_eq!(map["new.rs"].original_path.as_deref(), Some("old.rs"));
    assert_eq!(map["new.rs"].staged_additions, 4);
    assert_eq!(map["new.rs"].staged_deletions, 2);
    assert_eq!(map["copy.rs"].staged_status, Some("copied"));
    assert_eq!(map["copy.rs"].original_path.as_deref(), Some("src.rs"));
    assert_eq!(map["copy.rs"].staged_additions, 1);
    assert_eq!(map["conflict.rs"].staged_status, Some("unmerged"));
    assert_eq!(map["script.sh"].staged_status, Some("modified"));
    assert_eq!(map["script.sh"].staged_additions, 0);
    assert_eq!(map["script.sh"].staged_deletions, 0);
    assert_eq!(map["submod"].staged_status, Some("modified"));
    assert_eq!(map["submod"].staged_additions, 1);
    assert_eq!(map["submod"].staged_deletions, 1);
    assert_eq!(map["bin.dat"].staged_status, Some("modified"));
    assert_eq!(map["bin.dat"].staged_additions, 0);
    assert_eq!(map["bin.dat"].staged_deletions, 0);

    // Truncated raw record at EOF (missing path or missing rename destination) stops cleanly.
    let trunc_raw_path = ":100644 100644 1 2 M\0ok.rs\0:100644 100644 1 2 M\0";
    let mut map_trunc_path = BTreeMap::new();
    add_raw_and_stats(&mut map_trunc_path, trunc_raw_path, false, 32, &mut truncated);
    assert_eq!(map_trunc_path.len(), 1);
    assert_eq!(map_trunc_path["ok.rs"].unstaged_status, Some("modified"));
    assert_eq!(scan_raw_section(trunc_raw_path), RawScan { reached_numstat: false, name_status_bytes: 8 });

    let trunc_raw_rename = ":100644 100644 1 2 M\0ok.rs\0:100644 100644 1 2 R100\0orphan.rs\0";
    let mut map_trunc_rename = BTreeMap::new();
    add_raw_and_stats(&mut map_trunc_rename, trunc_raw_rename, false, 32, &mut truncated);
    assert_eq!(map_trunc_rename.len(), 1);
    assert!(!map_trunc_rename.contains_key("orphan.rs"));
    assert_eq!(scan_raw_section(trunc_raw_rename), RawScan { reached_numstat: false, name_status_bytes: 8 });

    // Truncated numstat rename at EOF stops cleanly while reporting reached_numstat = true.
    let trunc_stat_rename = ":100644 100644 1 2 M\0ok.rs\x001\t0\tok.rs\x009\t1\t\0orphan_stat.rs\0";
    let mut map_trunc_stat = BTreeMap::new();
    add_raw_and_stats(&mut map_trunc_stat, trunc_stat_rename, false, 32, &mut truncated);
    assert_eq!(map_trunc_stat.len(), 1);
    assert_eq!(map_trunc_stat["ok.rs"].unstaged_additions, 1);
    assert!(!map_trunc_stat.contains_key("orphan_stat.rs"));
    assert_eq!(scan_raw_section(trunc_stat_rename), RawScan { reached_numstat: true, name_status_bytes: 8 });

    // Unix paths with tabs, newlines, and leading ':' parse identically in both raw and numstat sections.
    let special = concat!(
        ":100644 100644 1 2 M\0a\tb.txt\0",
        ":100644 100644 1 2 M\0a\nb.txt\0",
        ":100644 100644 1 2 M\0:colon.txt\0",
        ":100644 100644 1 2 R100\0:old\tname.txt\0:new\nname.txt\0",
        "2\t1\ta\tb.txt\0",
        "3\t0\ta\nb.txt\0",
        "4\t2\t:colon.txt\0",
        "5\t3\t\0:old\tname.txt\0:new\nname.txt\0",
    );
    let mut parsed_raw = Vec::new();
    let mut parsed_stats = Vec::new();
    let scan = parse_raw_and_stats(special, |item| match item {
        RawOrStat::Raw(change) => parsed_raw.push((change.status, change.path, change.old_path)),
        RawOrStat::Stat { path, old, counts } => parsed_stats.push((path, old, counts)),
    });
    assert!(scan.reached_numstat);
    assert_eq!(
        parsed_raw,
        vec![
            ("M", "a\tb.txt", None),
            ("M", "a\nb.txt", None),
            ("M", ":colon.txt", None),
            ("R100", ":new\nname.txt", Some(":old\tname.txt")),
        ]
    );
    assert_eq!(
        parsed_stats,
        vec![
            ("a\tb.txt", None, (2, 1, false)),
            ("a\nb.txt", None, (3, 0, false)),
            (":colon.txt", None, (4, 2, false)),
            (":new\nname.txt", Some(":old\tname.txt"), (5, 3, false)),
        ]
    );
    #[cfg(unix)]
    {
        let mut unix_map = BTreeMap::new();
        let mut unix_trunc = false;
        add_raw_and_stats(&mut unix_map, special, false, 32, &mut unix_trunc);
        assert!(!unix_trunc);
        assert_eq!(unix_map.len(), 4);
        assert_eq!(unix_map["a\tb.txt"].unstaged_additions, 2);
        assert_eq!(unix_map["a\nb.txt"].unstaged_additions, 3);
        assert_eq!(unix_map[":colon.txt"].unstaged_additions, 4);
        assert_eq!(unix_map[":new\nname.txt"].original_path.as_deref(), Some(":old\tname.txt"));
        assert_eq!(unix_map[":new\nname.txt"].unstaged_additions, 5);
    }
}

#[test]
fn whitespace_scope_falls_back_to_unscoped_when_truncated_or_over_bound() {
    // Non-modified, binary, and mode-only (0/0) files skip the whitespace pass.
    let only_del_bin_mode = combined(
        concat!(
            ":100644 000000 a 0 D\0gone.rs\0",
            ":100644 100644 a b M\0img.png\0",
            ":100644 100755 c c M\0script.sh\0",
            "0\t5\tgone.rs\0",
            "-\t-\timg.png\0",
            "0\t0\tscript.sh\0",
        ),
        false,
    );
    assert_eq!(whitespace_scope(&only_del_bin_mode, 16), WhitespaceScope::Skip);

    // Clean modified file and changed submodule pointer scope to their exact paths.
    let mod_and_sub =
        combined(":100644 100644 a b M\0a.rs\0:160000 160000 c d M\0submod\x001\t1\ta.rs\x001\t1\tsubmod\0", false);
    assert_eq!(whitespace_scope(&mod_and_sub, 16), WhitespaceScope::Scoped(vec!["a.rs".into(), "submod".into()]));

    // Byte-truncated Combined or RawAndStats unstaged diff must fall back to Unscoped.
    let trunc_combined = combined(":100644 100644 a b M\0a.rs\x001\t1\ta.rs\0", true);
    assert_eq!(whitespace_scope(&trunc_combined, 16), WhitespaceScope::Unscoped);
    let trunc_stats = DiffSide::RawAndStats {
        raw: ":100644 100644 a b M\0a.rs\0".into(),
        raw_truncated: false,
        stats: pt("1\t1\ta.rs\0", true),
    };
    assert_eq!(whitespace_scope(&trunc_stats, 16), WhitespaceScope::Unscoped);
    let trunc_raw = DiffSide::RawAndStats {
        raw: ":100644 100644 a b M\0a.rs\0".into(),
        raw_truncated: true,
        stats: pt("1\t1\ta.rs\0", false),
    };
    assert_eq!(whitespace_scope(&trunc_raw, 16), WhitespaceScope::Unscoped);
    let fit_fallback = DiffSide::RawAndStats {
        raw: ":100644 100644 a b M\0a.rs\0".into(),
        raw_truncated: false,
        stats: pt("1\t1\ta.rs\0", false),
    };
    assert_eq!(whitespace_scope(&fit_fallback, 16), WhitespaceScope::Scoped(vec!["a.rs".into()]));

    // Hitting max_entries during unstaged parsing must fall back to Unscoped so omitted files
    // are never misclassified as whitespace-only.
    let two_files =
        combined(":100644 100644 a b M\0a.rs\0:100644 100644 c d M\0b.rs\x001\t1\ta.rs\x002\t0\tb.rs\0", false);
    assert_eq!(whitespace_scope(&two_files, 1), WhitespaceScope::Unscoped);

    // Exceeding MAX_WHITESPACE_PATHSPECS falls back to Unscoped.
    let mut many = String::new();
    for i in 0..=MAX_WHITESPACE_PATHSPECS {
        many.push_str(&format!(":100644 100644 a b M\0f{i}.rs\0"));
    }
    for i in 0..=MAX_WHITESPACE_PATHSPECS {
        many.push_str(&format!("1\t0\tf{i}.rs\0"));
    }
    assert_eq!(whitespace_scope(&combined(&many, false), 256), WhitespaceScope::Unscoped);

    // Exceeding MAX_WHITESPACE_PATHSPEC_BYTES with few long paths also falls back to Unscoped.
    let long_dir = "d/".repeat(1000); // 2000 bytes (< 4096 relative path limit)
    let mut wide_raw = String::new();
    let mut wide_stats = String::new();
    for i in 0..5 {
        let path = format!("{long_dir}f{i}.rs");
        wide_raw.push_str(&format!(":100644 100644 a b M\0{path}\0"));
        wide_stats.push_str(&format!("1\t0\t{path}\0"));
    }
    wide_raw.push_str(&wide_stats);
    assert_eq!(whitespace_scope(&combined(&wide_raw, false), 16), WhitespaceScope::Unscoped);
}

#[test]
fn a_staged_type_change_is_a_visible_status_entry() {
    let empty = combined("", false);
    let (map, _) = assemble_status(
        &combined(":100644 120000 a b T\0type.txt\x001\t1\ttype.txt\0", false),
        &empty,
        &pt("", false),
        None,
        16,
    );
    assert_eq!(map["type.txt"].staged_status, Some("modified"));
    assert_eq!(map["type.txt"].staged_additions, 1);
    assert_eq!(map["type.txt"].staged_deletions, 1);
}

#[test]
fn assemble_status_bounds_entries_preserves_staged_updates_and_fails_open_on_truncated_whitespace() {
    let staged = combined(":100644 100644 a b M\0staged.rs\x002\t1\tstaged.rs\0", false);
    let unstaged = combined(
        ":100644 100644 a b M\0staged.rs\0:100644 100644 c d M\0dirty.rs\x003\t0\tstaged.rs\x005\t2\tdirty.rs\0",
        false,
    );
    let untracked = pt("u1.txt\0u2.txt\0u3.txt\0u4.txt\0", false);

    // Cap at 3 entries: staged.rs + dirty.rs + u1.txt fit; u2..u4 trigger truncation.
    let (map, truncated) = assemble_status(&staged, &unstaged, &untracked, None, 3);
    assert!(truncated);
    assert_eq!(map.len(), 3);
    assert_eq!(map["staged.rs"].staged_status, Some("modified"));
    assert_eq!(map["staged.rs"].unstaged_status, Some("modified"));
    assert_eq!(map["staged.rs"].staged_additions, 2);
    assert_eq!(map["staged.rs"].unstaged_additions, 3);
    assert_eq!(map["dirty.rs"].unstaged_additions, 5);
    assert_eq!(map["u1.txt"].unstaged_status, Some("untracked"));

    // Truncated `--ignore-all-space` output must fail open (never hide real changes).
    let (map_fail_open, _) = assemble_status(&staged, &unstaged, &pt("", false), Some(&pt("", true)), 16);
    assert_eq!(map_fail_open["dirty.rs"].unstaged_whitespace_only, None);
    // Complete `--ignore-all-space` output flags omitted modified files as whitespace-only.
    let (map_ws, truncated_ws) =
        assemble_status(&staged, &unstaged, &pt("", false), Some(&pt("3\t0\tstaged.rs\0", false)), 16);
    assert!(!truncated_ws);
    assert_eq!(map_ws["staged.rs"].unstaged_whitespace_only, Some(false));
    assert_eq!(map_ws["dirty.rs"].unstaged_whitespace_only, Some(true));
    // Truncated `--raw` with longer `--numstat` must never emit status-less phantom rows or cross-side counts.
    let raw_trunc = DiffSide::RawAndStats {
        raw: ":100644 100644 a b M\0staged.rs\0".into(),
        raw_truncated: true,
        stats: pt("2\t1\tstaged.rs\x004\t0\tphantom.rs\x003\t2\tdirty.rs\0", false),
    };
    let (p, t) = assemble_status(&raw_trunc, &unstaged, &pt("", false), None, 16);
    assert!(t && !p.contains_key("phantom.rs") && p["dirty.rs"].staged_status.is_none());
    assert_eq!(p["dirty.rs"].staged_additions, 0);
}

#[tokio::test]
async fn whitespace_query_starts_after_unstaged_numstat_and_fails_open() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    // 1. With hide_whitespace=true and a modified file, ws starts only after uc resolves
    // and receives the modified candidate paths.
    let uc_done = Arc::new(AtomicBool::new(false));
    let ws_ran = Arc::new(AtomicBool::new(false));
    let uc_done_uc = Arc::clone(&uc_done);
    let uc_done_ws = Arc::clone(&uc_done);
    let ws_ran_ws = Arc::clone(&ws_ran);
    let modified_a = ":100644 100644 a b M\0a.rs\x001\t0\ta.rs\0";
    let (uc, ws) = read_unstaged_and_whitespace(
        true,
        16,
        || async move {
            tokio::task::yield_now().await;
            uc_done_uc.store(true, Ordering::SeqCst);
            Ok(combined(modified_a, false))
        },
        |candidates| async move {
            assert!(uc_done_ws.load(Ordering::SeqCst), "ws must start strictly after uc resolves");
            assert_eq!(candidates, Some(vec!["a.rs".to_owned()]));
            ws_ran_ws.store(true, Ordering::SeqCst);
            Ok(pt("1\t0\ta.rs\0", false))
        },
    )
    .await
    .unwrap();
    assert!(ws_ran.load(Ordering::SeqCst));
    assert!(!uc.truncated());
    assert_eq!(ws.unwrap().text, "1\t0\ta.rs\0");

    // 2. When ws errors, read_unstaged_and_whitespace fails open (Ok((uc, None))).
    let modified_b = ":100644 100644 a b M\0b.rs\x002\t1\tb.rs\0";
    let (uc, ws) = read_unstaged_and_whitespace(
        true,
        16,
        || async { Ok(combined(modified_b, false)) },
        |_| async { Err(bad("simulated ws failure")) },
    )
    .await
    .unwrap();
    assert!(!uc.truncated());
    assert!(ws.is_none(), "whitespace query error must fail open");

    // 3. When hide_whitespace=true but no modified text files exist, ws is skipped.
    let ws_called = Arc::new(AtomicBool::new(false));
    let ws_called_ws = Arc::clone(&ws_called);
    let (_, ws) = read_unstaged_and_whitespace(
        true,
        16,
        || async { Ok(combined(":100644 000000 a 0 D\0gone.rs\x000\t5\tgone.rs\0", false)) },
        |_| async move {
            ws_called_ws.store(true, Ordering::SeqCst);
            Ok(pt("", false))
        },
    )
    .await
    .unwrap();
    assert!(!ws_called.load(Ordering::SeqCst));
    assert!(ws.is_none());

    // 4. When unstaged is truncated (by bytes or max_entries), ws runs unscoped (None)
    // so omitted files are never misclassified as whitespace-only.
    let saw_unscoped = Arc::new(AtomicBool::new(false));
    let saw_unscoped_ws = Arc::clone(&saw_unscoped);
    let (_, ws) = read_unstaged_and_whitespace(
        true,
        16,
        || async { Ok(combined(modified_a, true)) },
        |candidates| async move {
            assert_eq!(candidates, None, "truncated unstaged must run unscoped whitespace query");
            saw_unscoped_ws.store(true, Ordering::SeqCst);
            Ok(pt("1\t0\ta.rs\0", false))
        },
    )
    .await
    .unwrap();
    assert!(saw_unscoped.load(Ordering::SeqCst));
    assert_eq!(ws.unwrap().text, "1\t0\ta.rs\0");

    // 5. When hide_whitespace=false, ws is never invoked.
    let ws_called = Arc::new(AtomicBool::new(false));
    let ws_called_ws = Arc::clone(&ws_called);
    let (_, ws) = read_unstaged_and_whitespace(
        false,
        16,
        || async { Ok(combined(modified_a, false)) },
        |_| async move {
            ws_called_ws.store(true, Ordering::SeqCst);
            Ok(pt("", false))
        },
    )
    .await
    .unwrap();
    assert!(!ws_called.load(Ordering::SeqCst));
    assert!(ws.is_none());

    // 6. When uc errors, ws is never invoked and the error propagates.
    let ws_called = Arc::new(AtomicBool::new(false));
    let ws_called_ws = Arc::clone(&ws_called);
    let err = read_unstaged_and_whitespace(
        true,
        16,
        || async { Err(bad("uc failed")) },
        |_| async move {
            ws_called_ws.store(true, Ordering::SeqCst);
            Ok(pt("", false))
        },
    )
    .await;
    assert!(err.is_err());
    assert!(!ws_called.load(Ordering::SeqCst));
}

#[test]
fn git_relative_cow_borrows_clean_paths_and_matches_git_relative() {
    use crate::fs_util::{git_relative, git_relative_cow};
    use std::borrow::Cow;

    assert!(matches!(git_relative_cow("src/main.rs").unwrap(), Cow::Borrowed("src/main.rs")));
    assert!(matches!(git_relative_cow("./src/main.rs").unwrap(), Cow::Borrowed("src/main.rs")));
    for bad in ["", "..", ".git/config", "/abs"] {
        assert_eq!(git_relative_cow(bad).is_err(), git_relative(bad).is_err(), "expected error parity for {bad:?}");
        assert!(git_relative_cow(bad).is_err(), "expected error for {bad:?}");
    }
    #[cfg(windows)]
    assert!(matches!(git_relative_cow(r"src\main.rs").unwrap(), Cow::Owned(s) if s == "src/main.rs"));
}

#[test]
fn mime_matches_all_extensions_case_insensitively() {
    for (path, expected) in [
        ("a.PNG", Some("image/png")),
        ("a.JpG", Some("image/jpeg")),
        ("a.JPEG", Some("image/jpeg")),
        ("a.Gif", Some("image/gif")),
        ("a.WebP", Some("image/webp")),
        ("a.AVIF", Some("image/avif")),
        ("a.Bmp", Some("image/bmp")),
        ("a.ICO", Some("image/x-icon")),
        ("a.Svg", Some("image/svg+xml")),
        ("png", Some("image/png")),
        ("file.rs", None),
        ("", None),
    ] {
        assert_eq!(super::mime(path), expected, "mime({path:?})");
    }
}

#[test]
fn preview_sides_preserves_utf8_lossy_and_binary_detection() {
    use super::super::preview::{Side, sides};
    use serde_json::json;

    let mut text = json!({"before": "", "after": "", "isBinary": false});
    sides(
        &mut text,
        None,
        Some(Side { bytes: b"hello".to_vec(), special: false }),
        Some(Side { bytes: b"world".to_vec(), special: false }),
    );
    assert_eq!(text["isBinary"], false);
    assert_eq!(text["before"], "hello");
    assert_eq!(text["after"], "world");

    let mut lossy = json!({"before": "", "after": "", "isBinary": false});
    sides(
        &mut lossy,
        None,
        Some(Side { bytes: b"a\xffb".to_vec(), special: false }),
        Some(Side { bytes: Vec::new(), special: false }),
    );
    assert_eq!(lossy["isBinary"], false);
    assert_eq!(lossy["before"], "a\u{FFFD}b");
    assert_eq!(lossy["after"], "");

    let mut binary = json!({"before": "", "after": "", "isBinary": false});
    sides(
        &mut binary,
        None,
        Some(Side { bytes: b"a\0b".to_vec(), special: false }),
        Some(Side { bytes: b"text".to_vec(), special: false }),
    );
    assert_eq!(binary["isBinary"], true);

    let mut special = json!({"before": "", "after": "", "isBinary": false});
    sides(
        &mut special,
        None,
        Some(Side { bytes: b"link-target".to_vec(), special: true }),
        Some(Side { bytes: b"bin\0data".to_vec(), special: false }),
    );
    assert_eq!(special["isBinary"], false);
    assert_eq!(special["before"], "link-target");
    assert_eq!(special["after"], "");
}
