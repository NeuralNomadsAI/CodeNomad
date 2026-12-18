use super::*;
use rune::Env;
use std::time::Instant;

struct FrameMetrics {
    frame1_ms: f64,
    total_row_builds: usize,
    painted_row_builds: usize,
    mounted_rows: usize,
    rows_subtree_nodes: usize,
    viewport_covered: bool,
    at_bottom: Option<bool>,
    wheel_covered: bool,
    wheel_moved: bool,
}

fn measure_cold_switch(
    label: &str,
    target_rows: Vec<crate::history::Row>,
    row_prefix: &str,
) -> FrameMetrics {
    let mut s = crate::init();
    s.messages = (0..10).map(short_message).collect();
    s.phase = crate::Phase::Ready;
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1280.0, 900.0),
        Env::new(true, 1.0),
    );
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }

    // Enter loading state (matching cold session switch).
    rt.update(|s, _| {
        s.messages.clear();
        s.can_older = false;
        s.phase = crate::Phase::Loading;
        s.renew_scope();
        s.transcript_display
            .reading_mut()
            .reset_to_latest(s.revision);
        s.revision += 1;
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);

    // Deliver the 200-row latest window cold (without pre-warming Groups::project).
    rt.update(|s, tx| {
        s.messages = target_rows;
        s.can_older = true;
        s.phase = crate::Phase::Ready;
        s.revision += 1;
        tx.instant();
    });

    let (frame1_ms, total_row_builds, painted_row_builds) = with_row_build_counts(|| {
        let t_frame1 = Instant::now();
        rt.frame(1.0 / 60.0);
        t_frame1.elapsed().as_secs_f64() * 1000.0
    });

    let first = inspect_rows(&rt, &[row_prefix]);
    let at_bottom = rt.scroll_at_bottom("history");

    let mut follow = Vec::new();
    for _ in 0..4 {
        let t = Instant::now();
        rt.frame(1.0 / 60.0);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let info = inspect_rows(&rt, &[row_prefix]);
        follow.push((ms, info.mounted, info.visible));
    }

    // Scroll up steadily to verify wheel scroll moves history and stays covered without gaps.
    let before_wheel_anchor = inspect_rows(&rt, &[row_prefix]).first_visible_top;
    let mut wheel_ms = Vec::new();
    let mut wheel_covered = true;
    for _ in 0..6 {
        rt.wheel(640.0, 450.0, 140.0);
        let t = Instant::now();
        rt.frame(1.0 / 60.0);
        wheel_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        let info = inspect_rows(&rt, &[row_prefix]);
        wheel_covered &= info.covered;
    }
    let after_wheel_anchor = inspect_rows(&rt, &[row_prefix]).first_visible_top;
    let wheel_moved =
        rt.scroll_at_bottom("history") == Some(false) || after_wheel_anchor != before_wheel_anchor;

    // Measure reverse switch long -> short.
    rt.update(|s, tx| {
        s.messages = (0..10).map(short_message).collect();
        s.can_older = false;
        s.phase = crate::Phase::Ready;
        s.renew_scope();
        s.transcript_display
            .reading_mut()
            .reset_to_latest(s.revision);
        s.revision += 1;
        tx.instant();
    });
    let t_back = Instant::now();
    rt.frame(1.0 / 60.0);
    let back_ms = t_back.elapsed().as_secs_f64() * 1000.0;
    let back_nodes = rt.elements().len();

    eprintln!(
        "[{label}] frame1={frame1_ms:.2}ms builds={total_row_builds}({painted_row_builds}) mounted={} visible={} rows_nodes={} total_nodes={} covered={} at_bottom={at_bottom:?} follow={follow:.1?} wheel={wheel_ms:.1?} wheel_cov={wheel_covered} wheel_moved={wheel_moved} back={back_ms:.2}ms back_nodes={back_nodes}",
        first.mounted, first.visible, first.rows_subtree_nodes, first.total_nodes, first.covered
    );
    FrameMetrics {
        frame1_ms,
        total_row_builds,
        painted_row_builds,
        mounted_rows: first.mounted,
        rows_subtree_nodes: first.rows_subtree_nodes,
        viewport_covered: first.covered,
        at_bottom,
        wheel_covered,
        wheel_moved,
    }
}

#[test]
fn cold_switch_200_row_first_frame_stays_viewport_bounded() {
    let bench_200: Vec<_> = (34_800..35_000).map(bench_markdown_message).collect();
    let mixed_200: Vec<_> = (0..200).map(mixed_rich_message).collect();
    let short_200: Vec<_> = (0..200).map(short_message).collect();

    let bench = measure_cold_switch("bench-200-markdown-code", bench_200, "message-");
    let mixed = measure_cold_switch("mixed-200-tools-diffs-md", mixed_200, "mixed-");
    let short = measure_cold_switch("short-200-single-line", short_200, "short-");

    assert!(bench.viewport_covered, "bench viewport must be covered");
    assert!(mixed.viewport_covered, "mixed viewport must be covered");
    assert!(short.viewport_covered, "short viewport must be covered");
    assert_eq!(bench.at_bottom, Some(true));
    assert_eq!(mixed.at_bottom, Some(true));
    assert_eq!(short.at_bottom, Some(true));
    assert!(bench.wheel_covered && bench.wheel_moved);
    assert!(mixed.wheel_covered && mixed.wheel_moved);
    assert!(short.wheel_covered && short.wheel_moved);

    assert!(
        bench.mounted_rows <= 8 && bench.total_row_builds <= 8,
        "bench first frame must mount and build only viewport + overscan (single pass), got mounted={} builds={}",
        bench.mounted_rows,
        bench.total_row_builds
    );
    assert!(
        bench.rows_subtree_nodes <= 320,
        "bench first frame rows subtree must stay bounded, got {}",
        bench.rows_subtree_nodes
    );
    assert!(
        mixed.mounted_rows <= 20 && mixed.total_row_builds <= 20,
        "mixed first frame must stay bounded, got mounted={} builds={}",
        mixed.mounted_rows,
        mixed.total_row_builds
    );
    assert!(
        short.mounted_rows <= 56 && short.total_row_builds <= 56,
        "short first frame must stay bounded, got mounted={} builds={}",
        short.mounted_rows,
        short.total_row_builds
    );
    let _ = (
        bench.frame1_ms,
        bench.painted_row_builds,
        mixed.frame1_ms,
        short.frame1_ms,
    );
}

fn in_history_viewport(rt: &Runtime<State>, key: &str) -> bool {
    let elements = rt.elements();
    let Some(history) = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("history"))
        .map(|el| el.rect)
    else {
        return false;
    };
    let Some(target) = elements
        .iter()
        .find(|el| el.key.as_deref() == Some(key))
        .map(|el| el.rect)
    else {
        return false;
    };
    target[3] > 0.5 && target[1] + target[3] > history[1] && target[1] < history[1] + history[3]
}

#[test]
fn cold_switch_preserves_anchor_navigation_fold_toggle_and_accessibility() {
    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolCallExpansionDefaults": {
                "tools": { "edit": "collapsed" }
            }
        }),
    );
    s.messages = (0..200).map(mixed_rich_message).collect();
    s.can_older = true;
    s.phase = crate::Phase::Ready;
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1280.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.update(|_, tx| tx.instant());
    rt.frame(1.0 / 60.0);

    // Latest visible row is present in the accessibility tree and stick-bottom is active.
    assert_eq!(rt.scroll_at_bottom("history"), Some(true));
    let a11y = rt.accessibility_json().to_string();
    assert!(
        a11y.contains("Transcript 199"),
        "latest message must appear in accessibility tree on first frame"
    );

    // Programmatic scroll reaches an off-viewport earlier row by key and places it in viewport.
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("mixed-00010", 0.0);
    });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.scroll_at_bottom("history"), Some(false));
    assert!(
        in_history_viewport(&rt, "mixed-00010"),
        "jumping to an off-viewport row must mount and place it inside the clipped history viewport"
    );

    // Edit card starts collapsed (skipping rich diff construction) and unfolds to show the actual diff.
    let tool_key = "tool-mixed-00010:7:edit-10";
    let toggle_key = format!("toggle-{tool_key}");
    assert!(
        !rt.state.transcript_display.expanded(tool_key, false),
        "edit tool must start collapsed per transcript fixture"
    );
    let collapsed_tree = rt.accessibility_json().to_string();
    assert!(
        !collapsed_tree.contains("let old = 10;"),
        "collapsed edit card must not mount its diff body"
    );

    assert!(
        in_history_viewport(&rt, &toggle_key),
        "edit toggle must lie inside the visible history viewport before clicking"
    );
    let (x, y) = rt
        .find(&toggle_key)
        .expect("edit tool toggle in mixed-00010");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state.transcript_display.expanded(tool_key, false),
        "clicking collapsed edit toggle must expand the card"
    );
    let expanded_tree = rt.accessibility_json().to_string();
    assert!(
        expanded_tree.contains("let old = 10;") && expanded_tree.contains("let next = 10 + 1;"),
        "unfolding the edit card must expose the actual diff lines"
    );
    assert!(
        rt.find(&format!("{tool_key}-copy-patch")).is_some(),
        "unfolded edit card must render the rich diff copy-patch control"
    );

    assert!(
        in_history_viewport(&rt, &toggle_key),
        "edit toggle must remain inside the visible history viewport after expanding"
    );
    let (x, y) = rt
        .find(&toggle_key)
        .expect("edit tool toggle stays reachable after expanding");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        !rt.state.transcript_display.expanded(tool_key, false),
        "second click must refold the edit card"
    );
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("let old = 10;"),
        "refolding the edit card must hide the diff body again"
    );

    // Detached historical window renders bounded mounts around the navigated anchor.
    rt.update(|s, tx| {
        s.history_detached = true;
        s.revision += 1;
        tx.instant();
        tx.scroll_key_to("mixed-00100", 0.0);
    });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        in_history_viewport(&rt, "mixed-00100"),
        "detached window anchor must be visible inside the clipped history viewport"
    );
    let detached_info = inspect_rows(&rt, &["mixed-"]);
    assert!(
        detached_info.covered,
        "detached navigation must keep the viewport covered"
    );
    assert!(
        detached_info.mounted < 80,
        "detached navigation must stay viewport-bounded, mounted {}",
        detached_info.mounted
    );
}
