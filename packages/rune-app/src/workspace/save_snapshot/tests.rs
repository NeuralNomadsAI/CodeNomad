use super::mixed_tier::{MAX_DP_CELLS, MixedAction, TextItem, select_mixed_tier};

#[test]
fn mixed_tier_fallback_beyond_dp_limit_maximizes_retained_markers() {
    // 480 mixed drafts (text_only=101, marker=100, whole=201) -> sum_whole = 96_480.
    // With keep_budget = 5_000 (excess = 91_480), the O(N log N) fallback beyond MAX_DP_CELLS
    // sheds text first so all 50 markers fit (instead of keeping only 25 whole bundles).
    let items: Vec<TextItem> = (0..480)
        .map(|i| TextItem {
            tab: i / 24,
            id: format!("ses_bulk_{i:03}"),
            priority: 0,
            text_only_units: 101,
            whole_units: 201,
            has_text: true,
            has_attachment: true,
        })
        .collect();
    let eligible: Vec<usize> = (0..items.len()).collect();
    let actions = select_mixed_tier(&items, &eligible, 91_480, 0).expect("must fit");
    let kept_markers = actions
        .iter()
        .filter(|&&a| matches!(a, MixedAction::TextOnly | MixedAction::Keep))
        .count();
    assert_eq!(kept_markers, 50);

    // R8 Mineur: 300 mixed drafts (marker=100, texts 40, 60, 70 and 200 for the rest) with
    // keep_budget = 10_099 must keep 100 markers AND the 70-unit text (10_070 retained units,
    // not 10_040).
    let leftover_items: Vec<TextItem> = (0..300)
        .map(|i| {
            let text_cost = match i {
                0 => 40,
                1 => 60,
                2 => 70,
                _ => 200,
            };
            TextItem {
                tab: i / 24,
                id: format!("ses_rem_{i:03}"),
                priority: 0,
                text_only_units: text_cost,
                whole_units: 100 + text_cost,
                has_text: true,
                has_attachment: true,
            }
        })
        .collect();
    let sum_whole: usize = leftover_items.iter().map(|it| it.whole_units).sum();
    let eligible: Vec<usize> = (0..leftover_items.len()).collect();
    let actions =
        select_mixed_tier(&leftover_items, &eligible, sum_whole - 10_099, 0).expect("must fit");
    let kept_markers = actions
        .iter()
        .filter(|&&a| matches!(a, MixedAction::TextOnly | MixedAction::Keep))
        .count();
    let retained_units: usize = actions
        .iter()
        .enumerate()
        .map(|(i, a)| match a {
            MixedAction::Keep => leftover_items[i].whole_units,
            MixedAction::TextOnly => {
                leftover_items[i].whole_units - leftover_items[i].text_only_units
            }
            MixedAction::DropWhole => 0,
        })
        .sum();
    assert_eq!(kept_markers, 100);
    assert_eq!(retained_units, 10_070);

    // R9 Moyen: 300 markers of 100 units, keep_budget = 10_099, three rank-1 texts weighing
    // 60, 80, and 12_000, and one rank-0 text weighing 39 -> single-pass leftover DP keeps
    // 100 markers plus BOTH 60 + 39 = 99 (10_099 exact retained units, not 10_080).
    let cross_items: Vec<TextItem> = (0..300)
        .map(|i| {
            let (priority, text_cost) = match i {
                0 => (1, 60),
                1 => (1, 80),
                2 => (1, 12_000),
                3 => (0, 39),
                _ => (0, 200),
            };
            TextItem {
                tab: i / 24,
                id: format!("ses_cross_{i:03}"),
                priority,
                text_only_units: text_cost,
                whole_units: 100 + text_cost,
                has_text: true,
                has_attachment: true,
            }
        })
        .collect();
    let sum_whole: usize = cross_items.iter().map(|it| it.whole_units).sum();
    let eligible: Vec<usize> = (0..cross_items.len()).collect();
    let actions =
        select_mixed_tier(&cross_items, &eligible, sum_whole - 10_099, 0).expect("must fit");
    let kept_markers = actions
        .iter()
        .filter(|&&a| matches!(a, MixedAction::TextOnly | MixedAction::Keep))
        .count();
    let retained_units: usize = actions
        .iter()
        .enumerate()
        .map(|(i, a)| match a {
            MixedAction::Keep => cross_items[i].whole_units,
            MixedAction::TextOnly => cross_items[i].whole_units - cross_items[i].text_only_units,
            MixedAction::DropWhole => 0,
        })
        .sum();
    assert_eq!(kept_markers, 100);
    assert_eq!(retained_units, 10_099);
    assert_eq!(actions[0], MixedAction::Keep);
    assert_eq!(actions[3], MixedAction::Keep);

    // R10 Moyen 3: At equal leftover max weight (99), a priority-1 text of 80 plus an
    // ordinary text of 19 must beat ordinary 61 + 38.
    let tie_items: Vec<TextItem> = (0..300)
        .map(|i| {
            let (priority, text_cost) = match i {
                0 => (1, 80),
                1 => (0, 61),
                2 => (0, 38),
                3 => (0, 19),
                _ => (0, 200),
            };
            TextItem {
                tab: i / 24,
                id: format!("ses_tie_{i:03}"),
                priority,
                text_only_units: text_cost,
                whole_units: 100 + text_cost,
                has_text: true,
                has_attachment: true,
            }
        })
        .collect();
    let sum_whole: usize = tie_items.iter().map(|it| it.whole_units).sum();
    let eligible: Vec<usize> = (0..tie_items.len()).collect();
    let actions =
        select_mixed_tier(&tie_items, &eligible, sum_whole - 10_099, 0).expect("must fit");
    assert_eq!(actions[0], MixedAction::Keep, "priority-1 80 must be kept");
    assert_eq!(
        actions[3],
        MixedAction::Keep,
        "ordinary 19 pairs with 80 to reach 99"
    );
    assert_eq!(actions[1], MixedAction::TextOnly);
    assert_eq!(actions[2], MixedAction::TextOnly);

    // R11 Moyen 2: Main DP (not just fallback) must tie-break equal marker score and equal
    // retained weight by priority rank of retained text.
    // keep_budget = 225: draft 0 (prio 0, 55+60), draft 1 (prio 1, 55+60), draft 2 (prio 1,
    // 55+10_000), draft 3 (prio 0, standalone marker 100) -> keeps all three 55-unit markers
    // plus draft 1's prio-1 60-unit text (not draft 0's prio-0 60-unit text).
    let dp_tie_items = vec![
        TextItem {
            tab: 0,
            id: "ses_p0".into(),
            priority: 0,
            text_only_units: 60,
            whole_units: 115,
            has_text: true,
            has_attachment: true,
        },
        TextItem {
            tab: 0,
            id: "ses_p1".into(),
            priority: 1,
            text_only_units: 60,
            whole_units: 115,
            has_text: true,
            has_attachment: true,
        },
        TextItem {
            tab: 0,
            id: "ses_p1_big".into(),
            priority: 1,
            text_only_units: 10_000,
            whole_units: 10_055,
            has_text: true,
            has_attachment: true,
        },
        TextItem {
            tab: 0,
            id: "ses_p0_att".into(),
            priority: 0,
            text_only_units: 100,
            whole_units: 100,
            has_text: false,
            has_attachment: true,
        },
    ];
    let sum_whole: usize = dp_tie_items.iter().map(|it| it.whole_units).sum();
    let eligible: Vec<usize> = (0..dp_tie_items.len()).collect();
    let actions = select_mixed_tier(&dp_tie_items, &eligible, sum_whole - 225, MAX_DP_CELLS)
        .expect("must fit");
    assert_eq!(actions[0], MixedAction::TextOnly);
    assert_eq!(
        actions[1],
        MixedAction::Keep,
        "main DP must keep prio-1 text over equal-cost prio-0 text"
    );
    assert_eq!(actions[2], MixedAction::TextOnly);
    assert_eq!(actions[3], MixedAction::DropWhole);
}
