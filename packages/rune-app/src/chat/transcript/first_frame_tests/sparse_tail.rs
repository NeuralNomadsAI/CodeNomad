use super::*;
use rune::Env;
use std::time::Instant;

#[test]
fn filtered_sparse_tail_never_triggers_full_window_mount_fallback() {
    enum TailKind {
        Hidden(usize),
        HiddenThenShort(usize),
        HiddenThenCollapsed(usize, usize),
        HiddenThenBlankPaddedAndHidden(usize, usize, usize),
        HiddenThenLinkDefs(usize, usize),
        Whitespace(usize, usize),
        LocallyCollapsedGroup(usize),
    }
    let cases: [(
        &str,
        (f32, f32),
        (f32, f32),
        usize,
        TailKind,
        usize,
        usize,
        usize,
    ); 10] = [
        (
            "desktop-100-hidden",
            (1280.0, 900.0),
            (500.0, 900.0),
            100,
            TailKind::Hidden(100),
            400,
            65,
            175,
        ),
        (
            "compact-64px-60-hidden",
            (960.0, 232.0),
            (50.0, 95.0),
            140,
            TailKind::Hidden(60),
            400,
            32,
            120,
        ),
        (
            "compact-64px-15-long-whitespace",
            (960.0, 232.0),
            (50.0, 95.0),
            140,
            TailKind::Whitespace(15, 2_048),
            64,
            32,
            100,
        ),
        (
            "compact-190px-100-hidden",
            (960.0, 355.0),
            (150.0, 205.0),
            100,
            TailKind::Hidden(100),
            500,
            32,
            150,
        ),
        (
            "compact-190px-100-hidden-short-tail",
            (960.0, 355.0),
            (150.0, 205.0),
            99,
            TailKind::HiddenThenShort(100),
            560,
            40,
            155,
        ),
        (
            "compact-190px-55-locally-collapsed-group",
            (960.0, 355.0),
            (150.0, 205.0),
            100,
            TailKind::LocallyCollapsedGroup(56),
            200,
            32,
            130,
        ),
        (
            "mid-450px-20-whitespace",
            (960.0, 640.0),
            (350.0, 520.0),
            100,
            TailKind::Whitespace(20, 4_096),
            64,
            40,
            70,
        ),
        (
            "desktop-60-rich-150-hidden-16-collapsed",
            (1280.0, 900.0),
            (500.0, 900.0),
            60,
            TailKind::HiddenThenCollapsed(150, 16),
            560,
            100,
            215,
        ),
        (
            "desktop-1200px-150-hidden-13-blank-padded-3-hidden",
            (1280.0, 1400.0),
            (1100.0, 1350.0),
            100,
            TailKind::HiddenThenBlankPaddedAndHidden(150, 13, 3),
            560,
            105,
            250,
        ),
        (
            "desktop-1200px-84-hidden-16-link-defs",
            (1280.0, 1400.0),
            (1100.0, 1350.0),
            100,
            TailKind::HiddenThenLinkDefs(84, 16),
            350,
            115,
            175,
        ),
    ];
    for (
        label,
        size,
        expected_history_h,
        rich_count,
        tail_kind,
        max_total_builds,
        max_painted,
        max_mounted,
    ) in cases
    {
        let mut s = crate::init();
        let locally_collapsed_group = matches!(tail_kind, TailKind::LocallyCollapsedGroup(_));
        if locally_collapsed_group {
            crate::settings::fixture_transcript(
                &mut s,
                json!({
                    "toolGroupVisibility": "expanded"
                }),
            );
        } else {
            crate::settings::fixture_transcript(
                &mut s,
                json!({
                    "toolCallExpansionDefaults": {
                        "tools": { "read": "hidden", "edit": "collapsed" }
                    }
                }),
            );
        }
        s.phase = crate::Phase::Ready;
        let mut rt = Runtime::new(
            s,
            |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
            size,
            Env::new(true, 1.0),
        );
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        let history_h = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("history"))
            .map(|el| el.rect[3])
            .unwrap_or(0.0);
        assert!(
            (expected_history_h.0..=expected_history_h.1).contains(&history_h),
            "{label}: expected measured history viewport height in {expected_history_h:?}, got {history_h}"
        );

        let mut rows: Vec<_> = (0..rich_count).map(bench_markdown_message).collect();
        let mut collapsed_group_keys = Vec::new();
        match tail_kind {
            TailKind::Hidden(n) => {
                rows.extend((rich_count..rich_count + n).map(hidden_tool_only_message));
            }
            TailKind::HiddenThenShort(n) => {
                rows.extend((rich_count..rich_count + n).map(hidden_tool_only_message));
                rows.push(short_message(rich_count + n));
            }
            TailKind::HiddenThenCollapsed(hidden, collapsed) => {
                rows.extend((rich_count..rich_count + hidden).map(hidden_tool_only_message));
                rows.extend(
                    (rich_count + hidden..rich_count + hidden + collapsed)
                        .map(collapsed_tool_only_message),
                );
            }
            TailKind::HiddenThenBlankPaddedAndHidden(hidden_before, blank_padded, hidden_after) => {
                rows.extend((rich_count..rich_count + hidden_before).map(hidden_tool_only_message));
                let mid = rich_count + hidden_before;
                rows.extend((mid..mid + blank_padded).map(|i| blank_padded_short_message(i, 64)));
                let tail = mid + blank_padded;
                rows.extend((tail..tail + hidden_after).map(hidden_tool_only_message));
            }
            TailKind::HiddenThenLinkDefs(hidden, link_defs) => {
                rows.extend((rich_count..rich_count + hidden).map(hidden_tool_only_message));
                let mid = rich_count + hidden;
                rows.extend((mid..mid + link_defs).map(|i| link_def_padded_short_message(i, 45)));
            }
            TailKind::Whitespace(n, spaces) => {
                rows.extend(
                    (rich_count..rich_count + n).map(|i| whitespace_only_message(i, spaces)),
                );
            }
            TailKind::LocallyCollapsedGroup(n) => {
                for i in rich_count..rich_count + n {
                    rows.push(hidden_tool_only_message(i));
                    collapsed_group_keys.push(format!(
                        "group-{}",
                        tools::tool_key(&format!("filtered-{i:05}"), &format!("read-{i}"))
                    ));
                }
            }
        }
        let total_rows = rows.len();
        rt.update(|s, tx| {
            s.messages = rows;
            if !collapsed_group_keys.is_empty() {
                Display::set_group_expanded(s, &collapsed_group_keys, false);
                let groups = Groups::project(s);
                let cont = groups
                    .get(rich_count + 1, 0)
                    .expect("multi-message read tail must project into an exploration group");
                assert!(
                    !cont.first && groups.collapsed_target(s, rich_count + 1, 0).is_some(),
                    "{label}: exploration group continuation must be locally collapsed"
                );
            }
            s.can_older = true;
            s.phase = crate::Phase::Ready;
            s.revision += 1;
            tx.instant();
        });

        let (frame_ms, total_builds, painted_builds) = with_row_build_counts(|| {
            let t = Instant::now();
            rt.frame(1.0 / 60.0);
            t.elapsed().as_secs_f64() * 1000.0
        });
        let info = inspect_rows(&rt, &["message-", "filtered-", "short-", "collapsed-"]);
        eprintln!(
            "[sparse-tail-{label}] history_h={history_h:.0} frame1={frame_ms:.2}ms total_builds={total_builds} painted_builds={painted_builds} mounted={}/{total_rows} visible={} covered={}",
            info.mounted, info.visible, info.covered
        );
        assert!(
            info.covered,
            "{label}: viewport must be covered by the rich rows above the sparse tail"
        );
        assert_eq!(rt.scroll_at_bottom("history"), Some(true));
        assert!(
            total_builds <= max_total_builds,
            "{label}: total row builds across passes must stay bounded, built {total_builds} (limit {max_total_builds})"
        );
        assert!(
            painted_builds <= max_painted,
            "{label}: sparse tail must not fall back to building all {rich_count} rich rows, built {painted_builds} painted ({total_builds} total)"
        );
        assert!(
            info.mounted < max_mounted,
            "{label}: sparse tail must not force a full {total_rows}-row mount, mounted {} ({total_builds} total builds)",
            info.mounted
        );
    }

    // Detached historical window with 150 hidden rows near the reading anchor must also converge
    // without forcing a full 200-row mount.
    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolCallExpansionDefaults": {
                "tools": { "read": "hidden" }
            }
        }),
    );
    s.phase = crate::Phase::Ready;
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1280.0, 900.0),
        Env::new(true, 1.0),
    );
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    let mut detached_rows: Vec<_> = (0..34).map(bench_markdown_message).collect();
    detached_rows.extend((34..184).map(hidden_tool_only_message));
    detached_rows.extend((184..200).map(bench_markdown_message));
    rt.update(|s, tx| {
        s.messages = detached_rows;
        s.history_detached = true;
        s.can_older = true;
        s.phase = crate::Phase::Ready;
        s.revision += 1;
        tx.instant();
        tx.scroll_key_to("filtered-00100", 0.0);
    });
    let (frame_ms, total_builds, painted_builds) = with_row_build_counts(|| {
        let t = Instant::now();
        rt.frame(1.0 / 60.0);
        t.elapsed().as_secs_f64() * 1000.0
    });
    let info = inspect_rows(&rt, &["message-", "filtered-"]);
    eprintln!(
        "[sparse-tail-detached-150-hidden] frame1={frame_ms:.2}ms total_builds={total_builds} painted_builds={painted_builds} mounted={}/200 visible={} covered={}",
        info.mounted, info.visible, info.covered
    );
    assert!(
        info.covered,
        "detached sparse run must cover viewport with neighboring rich rows"
    );
    assert!(
        info.mounted < 195 && painted_builds <= 40 && total_builds <= 300,
        "detached sparse run must not force a full 200-row mount, mounted={} painted={painted_builds} total={total_builds}",
        info.mounted
    );
}
