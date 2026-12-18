use super::word_diff::MAX_WORD_DIFF_BYTES;
use super::*;

#[test]
fn word_diff_highlights_disjoint_segments_independently() {
    let old = "fn alpha(x: i32) -> i32 { x + 1 }";
    let new = "fn beta(x: i32) -> i32 { x + 2 }";
    let (old_ranges, new_ranges) = word_diff_ranges(old, new);
    let old_parts: Vec<&str> = old_ranges.iter().map(|r| &old[r.clone()]).collect();
    let new_parts: Vec<&str> = new_ranges.iter().map(|r| &new[r.clone()]).collect();
    assert_eq!(old_parts, vec!["alpha", "1"]);
    assert_eq!(new_parts, vec!["beta", "2"]);
}

#[test]
fn word_diff_handles_pure_insertion_and_utf8_boundaries() {
    let old = "let café = 1;";
    let new = "let mut café = 10;";
    let (old_ranges, new_ranges) = word_diff_ranges(old, new);
    for range in &old_ranges {
        assert!(old.is_char_boundary(range.start) && old.is_char_boundary(range.end));
    }
    for range in &new_ranges {
        assert!(new.is_char_boundary(range.start) && new.is_char_boundary(range.end));
    }
    assert_eq!(
        old_ranges
            .iter()
            .map(|r| &old[r.clone()])
            .collect::<Vec<_>>(),
        vec!["1"]
    );
    assert_eq!(
        new_ranges
            .iter()
            .map(|r| &new[r.clone()])
            .collect::<Vec<_>>(),
        vec!["mut ", "10"]
    );
}

#[test]
fn word_diff_skips_lines_over_budget() {
    let long_old = format!("let a = \"{}\";", "x".repeat(MAX_WORD_DIFF_BYTES));
    let long_new = format!("let b = \"{}\";", "y".repeat(MAX_WORD_DIFF_BYTES));
    assert_eq!(word_diff_ranges(&long_old, &long_new), (vec![], vec![]));

    let many_old = (0..300)
        .map(|i| format!("a{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let many_new = (0..300)
        .map(|i| format!("b{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(word_diff_ranges(&many_old, &many_new), (vec![], vec![]));
}

#[test]
fn refine_word_changes_populates_disjoint_ranges_on_paired_lines() {
    let before = "fn alpha(x: i32) -> i32 { x + 1 }\n";
    let after = "fn beta(x: i32) -> i32 { x + 2 }\n";
    let mut diff = FileDiff::from_texts_with_context("src/lib.rs", before, after, 3);
    refine_word_changes(&mut diff);
    let lines = &diff.hunks[0].lines;
    let removed = lines.iter().find(|l| l.kind == LineKind::Removed).unwrap();
    let added = lines.iter().find(|l| l.kind == LineKind::Added).unwrap();
    assert_eq!(removed.changes.len(), 2);
    assert_eq!(added.changes.len(), 2);
    assert_eq!(&removed.text[removed.changes[0].clone()], "alpha");
    assert_eq!(&removed.text[removed.changes[1].clone()], "1");
    assert_eq!(&added.text[added.changes[0].clone()], "beta");
    assert_eq!(&added.text[added.changes[1].clone()], "2");
}

#[test]
fn word_diff_bridges_spaces_between_adjacent_changed_words() {
    let old = r#"println!("hello {mode}: {alpha}");"#;
    let new = r#"println!("real diff {mode}: {beta}");"#;
    let (old_ranges, new_ranges) = word_diff_ranges(old, new);
    assert_eq!(
        old_ranges
            .iter()
            .map(|r| &old[r.clone()])
            .collect::<Vec<_>>(),
        vec!["hello", "alpha"]
    );
    assert_eq!(
        new_ranges
            .iter()
            .map(|r| &new[r.clone()])
            .collect::<Vec<_>>(),
        vec!["real diff ", "beta"]
    );
}

#[test]
fn refine_word_changes_preserves_kit_fallback_when_budget_exceeded() {
    let many_old = (0..300)
        .map(|i| format!("a{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let many_new = (0..300)
        .map(|i| format!("b{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut diff = FileDiff::from_texts_with_context(
        "bundle.min.js",
        &format!("{many_old}\n"),
        &format!("{many_new}\n"),
        3,
    );
    let fallback_removed = diff.hunks[0]
        .lines
        .iter()
        .find(|l| l.kind == LineKind::Removed)
        .unwrap()
        .changes
        .clone();
    let fallback_added = diff.hunks[0]
        .lines
        .iter()
        .find(|l| l.kind == LineKind::Added)
        .unwrap()
        .changes
        .clone();
    refine_word_changes(&mut diff);
    let removed = diff.hunks[0]
        .lines
        .iter()
        .find(|l| l.kind == LineKind::Removed)
        .unwrap();
    let added = diff.hunks[0]
        .lines
        .iter()
        .find(|l| l.kind == LineKind::Added)
        .unwrap();
    assert_eq!(removed.changes, fallback_removed);
    assert_eq!(added.changes, fallback_added);
}

#[test]
fn diff_labels_localize_fold_and_comment_controls_in_french_and_english() {
    use rune_kit::diff::DiffLabel;

    let fr = diff_labels("fr");
    assert_eq!(
        fr(DiffLabel::CommentLine).as_deref(),
        Some("Ajouter au prompt")
    );
    assert_eq!(fr(DiffLabel::UnchangedLines(1)).as_deref(), Some("1 ligne"));
    assert_eq!(
        fr(DiffLabel::UnchangedLines(24)).as_deref(),
        Some("24 lignes")
    );
    assert_eq!(
        fr(DiffLabel::ShowMoreLinesAbove(1)).as_deref(),
        Some("Afficher 1 ligne au-dessus")
    );
    assert_eq!(
        fr(DiffLabel::ShowMoreLinesAbove(20)).as_deref(),
        Some("Afficher 20 lignes au-dessus")
    );
    assert_eq!(
        fr(DiffLabel::ShowMoreLinesBelow(1)).as_deref(),
        Some("Afficher 1 ligne en dessous")
    );
    assert_eq!(
        fr(DiffLabel::ShowMoreLinesBelow(20)).as_deref(),
        Some("Afficher 20 lignes en dessous")
    );
    assert_eq!(
        fr(DiffLabel::ShowHiddenLines(1)).as_deref(),
        Some("Afficher 1 ligne masquée")
    );
    assert_eq!(
        fr(DiffLabel::ShowHiddenLines(20)).as_deref(),
        Some("Afficher 20 lignes masquées")
    );
    assert_eq!(
        fr(DiffLabel::ShowAllLines(48)).as_deref(),
        Some("Tout afficher")
    );
    assert_eq!(
        fr(DiffLabel::UnchangedLinesBefore {
            count: 15,
            header: "@@ -20,3 +20,3 @@",
        })
        .as_deref(),
        Some("15 lignes · @@ -20,3 +20,3 @@")
    );

    let en = diff_labels("en");
    assert_eq!(en(DiffLabel::CommentLine).as_deref(), Some("Add to prompt"));
    assert_eq!(en(DiffLabel::UnchangedLines(1)).as_deref(), Some("1 line"));
    assert_eq!(
        en(DiffLabel::UnchangedLines(24)).as_deref(),
        Some("24 lines")
    );
    assert_eq!(
        en(DiffLabel::ShowMoreLinesAbove(1)).as_deref(),
        Some("Show 1 more line above")
    );
    assert_eq!(
        en(DiffLabel::ShowMoreLinesAbove(20)).as_deref(),
        Some("Show 20 more lines above")
    );
    assert_eq!(
        en(DiffLabel::ShowMoreLinesBelow(1)).as_deref(),
        Some("Show 1 more line below")
    );
    assert_eq!(
        en(DiffLabel::ShowMoreLinesBelow(20)).as_deref(),
        Some("Show 20 more lines below")
    );
    assert_eq!(
        en(DiffLabel::ShowHiddenLines(1)).as_deref(),
        Some("Show 1 hidden line")
    );
    assert_eq!(
        en(DiffLabel::ShowHiddenLines(20)).as_deref(),
        Some("Show 20 hidden lines")
    );
    assert_eq!(en(DiffLabel::ShowAllLines(48)).as_deref(), Some("Show all"));

    // Every supported locale produces distinct, non-empty directional labels, and unknown
    // locales fall back cleanly to English.
    for locale in [
        "en", "fr", "de", "es", "he", "ja", "ne", "ru", "tr", "zh-Hans",
    ] {
        let loc = diff_labels(locale);
        let above = loc(DiffLabel::ShowMoreLinesAbove(20)).expect("above label");
        let below = loc(DiffLabel::ShowMoreLinesBelow(20)).expect("below label");
        let hidden = loc(DiffLabel::ShowHiddenLines(20)).expect("hidden label");
        assert_ne!(
            above, below,
            "above/below fold labels must stay distinct in locale {locale}"
        );
        assert_ne!(
            above, hidden,
            "above/hidden fold labels must stay distinct in locale {locale}"
        );
        assert_ne!(
            below, hidden,
            "below/hidden fold labels must stay distinct in locale {locale}"
        );
        assert!(
            above.contains("20") && below.contains("20") && hidden.contains("20"),
            "directional fold labels must include count in locale {locale}"
        );
    }
    let fallback = diff_labels("xx");
    assert_eq!(
        fallback(DiffLabel::ShowMoreLinesAbove(20)).as_deref(),
        Some("Show 20 more lines above")
    );
    assert_eq!(
        fallback(DiffLabel::ShowMoreLinesBelow(20)).as_deref(),
        Some("Show 20 more lines below")
    );
}

#[test]
fn split_unwrapped_view_scrolls_to_measured_end() {
    let long = "const measured_split_diff_column_token = alpha_beta_gamma; ".repeat(4);
    let mut state = DiffState::new(vec![FileDiff::from_texts(
        "wide.ts",
        &format!("{long}\n"),
        &format!("{long}// tail\n"),
    )]);
    state.set_mode(DiffMode::Split);
    state.set_wrap(false);

    let mut rt = rune::Runtime::new(
        state,
        |s, cx| {
            crate::layout::render_with_dark(cx, true, |_| {
                rune::col().w_full().h_full().child(view(
                    s,
                    "git-diff-split-unwrap".into(),
                    |s: &DiffState| s,
                    |s: &mut DiffState| s,
                    None,
                ))
            })
        },
        (480.0, 260.0),
        rune::Env::new(true, 1.0),
    );
    let settle = |rt: &mut rune::Runtime<DiffState>| {
        for _ in 0..30 {
            rt.frame(0.016);
        }
    };
    rt.frame(0.0);
    settle(&mut rt);

    let find = |rt: &rune::Runtime<DiffState>, suffix: &str| {
        let tail = format!("/{suffix}");
        rt.elements()
            .into_iter()
            .find(|el| el.path.ends_with(&tail) && !el.exiting)
            .unwrap_or_else(|| panic!("missing diff element ending with {tail}"))
    };

    let old_text = find(&rt, "df0.o1/old/code/text");
    let new_text = find(&rt, "df0.o1/new/code/text");
    let old_num = find(&rt, "df0.o1/old/n");
    let new_num = find(&rt, "df0.o1/new/n");
    let divider = find(&rt, "df0.o1/divider");
    assert!(
        new_text.rect[2] > 480.0,
        "wide unwrapped line must exceed viewport width: {:?}",
        new_text.rect
    );

    let old_x0 = old_text.rect[0];
    let new_x0 = new_text.rect[0];
    let old_num_x0 = old_num.rect[0];
    let new_num_x0 = new_num.rect[0];
    let divider_x0 = divider.rect[0];

    rt.wheel_xy(240.0, 80.0, -240.0, 0.0);
    settle(&mut rt);

    let old_dx = old_x0 - find(&rt, "df0.o1/old/code/text").rect[0];
    let new_dx = new_x0 - find(&rt, "df0.o1/new/code/text").rect[0];
    assert!(old_dx > 80.0, "old pane must scroll horizontally: {old_dx}");
    assert!(
        (old_dx - new_dx).abs() < 0.5,
        "split panes must scroll synchronously: old={old_dx}, new={new_dx}"
    );
    assert!(
        (find(&rt, "df0.o1/old/n").rect[0] - old_num_x0).abs() < 0.5
            && (find(&rt, "df0.o1/new/n").rect[0] - new_num_x0).abs() < 0.5
            && (find(&rt, "df0.o1/divider").rect[0] - divider_x0).abs() < 0.5,
        "gutters and split divider must stay pinned during horizontal scroll"
    );

    for _ in 0..20 {
        rt.wheel_xy(240.0, 80.0, -400.0, 0.0);
        settle(&mut rt);
    }
    let end_text = find(&rt, "df0.o1/new/code/text");
    let end_pane = find(&rt, "df0.o1/new/code");
    let text_right = end_text.rect[0] + end_text.rect[2];
    let pane_right = end_pane.rect[0] + end_pane.rect[2];
    assert!(
        text_right <= pane_right + 1.0 && text_right >= end_pane.rect[0],
        "trailing end of measured unwrapped line must be reachable: text={:?}, pane={:?}",
        end_text.rect,
        end_pane.rect
    );
}

#[test]
fn single_file_view_omits_header_and_multi_file_view_keeps_headers() {
    fn count_headings(node: &rune::rune_json::Value) -> usize {
        let own = usize::from(node.get("role").and_then(|v| v.as_str()) == Some("heading"));
        let kids = node
            .get("children")
            .and_then(|v| v.as_array())
            .map_or(0, |a| a.iter().map(count_headings).sum());
        own + kids
    }

    let single = DiffState::new(vec![FileDiff::from_texts(
        "src/a.rs",
        "let a = 1;\n",
        "let a = 2;\n",
    )]);
    let mut single_rt = rune::Runtime::new(
        single,
        |s, cx| {
            crate::layout::render_with_dark(cx, true, |_| {
                rune::col().w_full().h_full().child(view(
                    s,
                    "single-file-diff".into(),
                    |s: &DiffState| s,
                    |s: &mut DiffState| s,
                    None,
                ))
            })
        },
        (480.0, 200.0),
        rune::Env::new(true, 1.0),
    );
    single_rt.frame(0.0);
    assert_eq!(
        count_headings(&single_rt.accessibility_json()),
        0,
        "single-file diff view must not emit a hidden heading"
    );

    let multi = DiffState::new(vec![
        FileDiff::from_texts("src/a.rs", "let a = 1;\n", "let a = 2;\n"),
        FileDiff::from_texts("src/b.rs", "let b = 1;\n", "let b = 2;\n"),
    ]);
    let mut multi_rt = rune::Runtime::new(
        multi,
        |s, cx| {
            crate::layout::render_with_dark(cx, true, |_| {
                rune::col().w_full().h_full().child(view(
                    s,
                    "multi-file-diff".into(),
                    |s: &DiffState| s,
                    |s: &mut DiffState| s,
                    None,
                ))
            })
        },
        (480.0, 320.0),
        rune::Env::new(true, 1.0),
    );
    multi_rt.frame(0.0);
    assert_eq!(
        count_headings(&multi_rt.accessibility_json()),
        2,
        "multi-file diff view must keep file headings"
    );
}
