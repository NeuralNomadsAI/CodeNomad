use super::*;
use rune::{Env, Runtime};
use serde_json::json;
use std::time::Instant;

fn bench_markdown_message(i: usize) -> crate::history::Row {
    let mut lines = vec![
        format!("## Transcript {i}"),
        String::new(),
        "Multilingual shaping: été · 日本語 · עברית · ภาษาไทย · 🦀. **Bold** and `inline code`."
            .to_owned(),
        String::new(),
        "```rust".to_owned(),
        format!("fn transcript_{i}(value: &str) -> usize {{"),
        "    let mut result = 0;".to_owned(),
    ];
    for j in 0..16 {
        lines.push(format!("    result += value.chars().skip({j}).count();"));
    }
    lines.push("    result".to_owned());
    lines.push("}".to_owned());
    lines.push("```".to_owned());
    lines.push(String::new());
    lines.push("> A quoted paragraph with a **formatted** word.".to_owned());
    let text = lines.join("\n");
    crate::history::decode_message(&json!({
        "id": format!("message-{i:05}"),
        "type": "assistant",
        "time": {"created": i as u64, "completed": (i + 1) as u64},
        "content": [{"type": "text", "text": text}]
    }))
    .expect("bench markdown message")
    .into()
}

fn short_message(i: usize) -> crate::history::Row {
    let payload = if i % 2 == 0 {
        json!({
            "id": format!("short-{i:05}"),
            "type": "user",
            "time": {"created": i as u64},
            "text": format!("Short conversation {i}")
        })
    } else {
        json!({
            "id": format!("short-{i:05}"),
            "type": "assistant",
            "time": {"created": i as u64, "completed": (i + 1) as u64},
            "content": [{"type": "text", "text": format!("Short conversation {i}")}]
        })
    };
    crate::history::decode_message(&payload)
        .expect("short message")
        .into()
}

fn hidden_tool_only_message(i: usize) -> crate::history::Row {
    crate::history::decode_message(&json!({
        "id": format!("filtered-{i:05}"),
        "type": "assistant",
        "time": {"created": i as u64, "completed": (i + 1) as u64},
        "content": [
            {"type": "tool", "id": format!("read-{i}"), "name": "read", "state": {"status": "completed", "input": {"filePath": format!("src/f_{i}.rs")}}}
        ]
    }))
    .expect("filtered tool-only message")
    .into()
}

fn collapsed_tool_only_message(i: usize) -> crate::history::Row {
    crate::history::decode_message(&json!({
        "id": format!("collapsed-{i:05}"),
        "type": "assistant",
        "time": {"created": i as u64, "completed": (i + 1) as u64},
        "content": [
            {"type": "tool", "id": format!("edit-{i}"), "name": "edit", "state": {"status": "completed", "input": {"filePath": format!("src/f_{i}.rs")}, "content": [{"type": "text", "text": "ok"}]}}
        ]
    }))
    .expect("collapsed tool-only message")
    .into()
}

fn blank_padded_short_message(i: usize, blank_lines: usize) -> crate::history::Row {
    let text = format!("Short paragraph {i}{}", "\n".repeat(blank_lines));
    crate::history::decode_message(&json!({
        "id": format!("short-{i:05}"),
        "type": "assistant",
        "time": {"created": i as u64, "completed": (i + 1) as u64},
        "content": [{"type": "text", "text": text}]
    }))
    .expect("blank-padded short message")
    .into()
}

fn link_def_padded_short_message(i: usize, defs: usize) -> crate::history::Row {
    let mut lines: Vec<String> = (0..defs)
        .map(|d| format!("[r{d}]: https://example.com/{i}/{d}"))
        .collect();
    lines.push(String::new());
    lines.push(format!("Short paragraph {i}."));
    crate::history::decode_message(&json!({
        "id": format!("short-{i:05}"),
        "type": "assistant",
        "time": {"created": i as u64, "completed": (i + 1) as u64},
        "content": [{"type": "text", "text": lines.join("\n")}]
    }))
    .expect("link-def padded short message")
    .into()
}

fn whitespace_only_message(i: usize, spaces: usize) -> crate::history::Row {
    crate::history::decode_message(&json!({
        "id": format!("filtered-{i:05}"),
        "type": "assistant",
        "time": {"created": i as u64, "completed": (i + 1) as u64},
        "content": [
            {"type": "text", "text": " ".repeat(spaces)}
        ]
    }))
    .expect("whitespace-only message")
    .into()
}

fn mixed_rich_message(i: usize) -> crate::history::Row {
    match i % 4 {
        0 => crate::history::decode_message(&json!({
            "id": format!("mixed-{i:05}"),
            "type": "user",
            "text": format!("Please inspect module `{i}` and refactor the hot path.")
        }))
        .expect("mixed user")
        .into(),
        1 => crate::history::decode_message(&json!({
            "id": format!("mixed-{i:05}"),
            "type": "assistant",
            "time": {"created": i as u64, "completed": (i + 1) as u64},
            "content": [
                {"type": "reasoning", "text": format!("Analyzing step {i} invariants."), "time": {"created": 100, "completed": 250}},
                {"type": "tool", "id": format!("read-{i}"), "name": "read", "state": {"status": "completed", "input": {"filePath": format!("src/mod_{i}.rs")}, "content": [{"type": "text", "text": "fn example() {}\n".repeat(40)}]}},
                {"type": "tool", "id": format!("grep-{i}"), "name": "grep", "state": {"status": "completed", "input": {"pattern": "virtual_rows"}, "content": [{"type": "text", "text": "match line\n".repeat(20)}]}},
                {"type": "text", "text": format!("Reviewed `src/mod_{i}.rs`.\n\n- Found allocation in loop\n- Ready to patch")}
            ]
        }))
        .expect("mixed tools")
        .into(),
        2 => {
            let patch = format!(
                "--- a/src/mod_{i}.rs\n+++ b/src/mod_{i}.rs\n@@ -1,3 +1,3 @@\n fn f() {{\n-    let old = {i};\n+    let next = {i} + 1;\n }}\n"
            );
            crate::history::decode_message(&json!({
                "id": format!("mixed-{i:05}"),
                "type": "assistant",
                "time": {"created": i as u64, "completed": (i + 1) as u64},
                "content": [
                    {"type": "tool", "id": format!("edit-{i}"), "name": "edit", "state": {"status": "completed", "input": {"filePath": format!("src/mod_{i}.rs")}, "content": [{"type": "text", "text": "Edit applied."}], "metadata": {"diff": patch}}},
                    {"type": "text", "text": format!("Applied patch for `mod_{i}.rs`.")}
                ]
            }))
            .expect("mixed diff")
            .into()
        }
        _ => {
            let mut row = bench_markdown_message(i);
            std::sync::Arc::make_mut(&mut row).id = format!("mixed-{i:05}");
            row
        }
    }
}

struct RowInspection {
    mounted: usize,
    visible: usize,
    rows_subtree_nodes: usize,
    total_nodes: usize,
    covered: bool,
    first_visible_top: Option<(String, f32)>,
}

fn inspect_rows(rt: &Runtime<State>, row_prefixes: &[&str]) -> RowInspection {
    let elements = rt.elements();
    let history = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("history"))
        .map(|el| el.rect)
        .unwrap_or([0.0; 4]);
    let rows_path = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("rows") && el.path.contains("/history/"))
        .map(|el| el.path.clone())
        .expect("rows virtual list subtree must exist under /history/");
    let rows_subtree_nodes = elements
        .iter()
        .filter(|el| el.path == rows_path || el.path.starts_with(&format!("{rows_path}/")))
        .count();
    let mut mounted = 0usize;
    let mut visible_spans: Vec<(f32, f32, String)> = Vec::new();
    for el in &elements {
        if let Some(key) = el
            .key
            .as_deref()
            .filter(|k| row_prefixes.iter().any(|p| k.starts_with(p)))
        {
            mounted += 1;
            let top = el.rect[1];
            let bottom = el.rect[1] + el.rect[3];
            if el.rect[3] > 0.5
                && history[3] > 0.0
                && bottom > history[1]
                && top < history[1] + history[3]
            {
                visible_spans.push((top, bottom, key.to_owned()));
            }
        }
    }
    visible_spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let no_interior_gap = visible_spans
        .windows(2)
        .all(|pair| pair[1].0 - pair[0].1 <= 32.0);
    let covered = history[3] > 0.0
        && visible_spans
            .first()
            .is_some_and(|(top, _, _)| *top <= history[1] + 2.0)
        && visible_spans
            .last()
            .is_some_and(|(_, bottom, _)| *bottom >= history[1] + history[3] - 24.0)
        && no_interior_gap;
    let first_visible_top = visible_spans
        .first()
        .map(|(top, _, key)| (key.clone(), *top));
    RowInspection {
        mounted,
        visible: visible_spans.len(),
        rows_subtree_nodes,
        total_nodes: elements.len(),
        covered,
        first_visible_top,
    }
}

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
            250,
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

#[test]
fn estimate_row_height_adapts_across_message_shapes_and_stays_stable() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;

    // Empty transcript delegates to theme baseline (`None`).
    assert_eq!(estimate_row_height(&s, &s.messages), None);

    // Tall Markdown + fenced code window estimates near row height while staying conservative.
    s.messages = (0..40).map(bench_markdown_message).collect();
    let bench_est = estimate_row_height(&s, &s.messages)
        .expect("tall Markdown window should produce an elevated estimate");
    assert!(
        (320.0..=448.0).contains(&bench_est),
        "bench estimate should scale for tall Markdown/code rows, got {bench_est}"
    );

    // An in-progress streaming message does not jitter the estimate, even when a completed
    // optimistic steer user message follows it and subsequent deltas grow the assistant text.
    let streaming_tail: crate::history::Row = crate::history::decode_message(&json!({
        "id": "streaming-tail",
        "type": "assistant",
        "content": [{"type": "text", "text": "x"}]
    }))
    .unwrap()
    .into();
    s.messages.push(streaming_tail);
    assert_eq!(estimate_row_height(&s, &s.messages), Some(bench_est));
    // A steer follow-up appends a completed user row after an unfinished assistant; growing the
    // unfinished assistant across a bucket boundary must not move the estimate.
    let ten_line_msg = |i: usize| -> crate::history::Row {
        let text = (0..10)
            .map(|l| format!("Line {l} of message {i}."))
            .collect::<Vec<_>>()
            .join("\n");
        crate::history::decode_message(&json!({
            "id": format!("steer-base-{i:03}"),
            "type": "assistant",
            "time": {"created": i as u64, "completed": (i + 1) as u64},
            "content": [{"type": "text", "text": text}]
        }))
        .unwrap()
        .into()
    };
    s.messages = (0..16).map(ten_line_msg).collect();
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "streaming-tail",
            "type": "assistant",
            "content": [{"type": "text", "text": "x"}]
        }))
        .unwrap()
        .into(),
    );
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "steer-user",
            "type": "user",
            "time": {"created": 42},
            "text": "Please also tighten the error handling."
        }))
        .unwrap()
        .into(),
    );
    let before_delta = estimate_row_height(&s, &s.messages);
    let streaming_idx = s.messages.len() - 2;
    assert!(!s.messages[streaming_idx].completed);
    s.messages[streaming_idx] = crate::history::decode_message(&json!({
        "id": "streaming-tail",
        "type": "assistant",
        "content": [{
            "type": "text",
            "text": format!("## Updated stream\n\n```rust\n{}\n```", "let v = 1;\n".repeat(40))
        }]
    }))
    .unwrap()
    .into();
    let after_delta = estimate_row_height(&s, &s.messages);
    assert_eq!(
        before_delta, after_delta,
        "text deltas into an unfinished assistant preceding a steer follow-up must not move the estimate"
    );

    // An empty unfinished assistant between completed `read` rows initially merges all four `read`
    // rows into one group; when that assistant receives its first text delta and splits the group,
    // the estimate must remain unchanged.
    let mut split_rows: Vec<_> = (0..12).map(bench_markdown_message).collect();
    split_rows.extend((12..14).map(hidden_tool_only_message));
    let split_live_idx = split_rows.len();
    split_rows.push(
        crate::history::decode_message(&json!({
            "id": "split-live",
            "type": "assistant",
            "content": []
        }))
        .unwrap()
        .into(),
    );
    split_rows.extend((15..17).map(hidden_tool_only_message));
    s.messages = split_rows;
    s.revision += 1;
    let before_split = estimate_row_height(&s, &s.messages);
    assert!(
        Groups::project(&s).get(15, 0).is_some_and(|c| !c.first),
        "before first text delta, the four read rows must project into one group"
    );
    s.messages[split_live_idx] = crate::history::decode_message(&json!({
        "id": "split-live",
        "type": "assistant",
        "content": [{"type": "text", "text": "Splitting the exploration group."}]
    }))
    .unwrap()
    .into();
    s.revision += 1;
    assert!(
        Groups::project(&s).get(15, 0).is_some_and(|c| c.first),
        "after first text delta, the trailing read rows must split into a new group"
    );
    assert_eq!(
        before_split,
        estimate_row_height(&s, &s.messages),
        "splitting a cross-message group via an unfinished row's first text delta must not change the estimate"
    );

    // Blank Markdown lines, link reference definitions, and HTML comments must not inflate a short
    // paragraph into a tall estimate.
    s.messages = (0..20).map(|i| blank_padded_short_message(i, 64)).collect();
    assert_eq!(
        estimate_row_height(&s, &s.messages),
        None,
        "short paragraphs padded with blank lines must stay on the theme baseline"
    );
    s.messages = (0..20)
        .map(|i| link_def_padded_short_message(i, 45))
        .collect();
    assert_eq!(
        estimate_row_height(&s, &s.messages),
        None,
        "short paragraphs preceded by Markdown link definitions must stay on the theme baseline"
    );
    s.messages = (0..20)
        .map(|i| {
            crate::history::decode_message(&json!({
                "id": format!("html-comment-{i:03}"),
                "type": "assistant",
                "time": {"created": i as u64, "completed": (i + 1) as u64},
                "content": [{
                    "type": "text",
                    "text": format!("<!--\n{}-->\nShort paragraph {i}.", "hidden line\n".repeat(40))
                }]
            }))
            .unwrap()
            .into()
        })
        .collect();
    assert_eq!(
        estimate_row_height(&s, &s.messages),
        None,
        "short paragraphs padded with HTML comments must stay on the theme baseline"
    );

    // Dense multi-part messages (two 1 KiB text parts per row, or leading 1 KiB spaces followed
    // by a second non-empty text part) must never exhaust the scan budget into a sparse estimate.
    let multi_part_dense: Vec<crate::history::Row> = (0..20)
        .map(|i| {
            crate::history::decode_message(&json!({
                "id": format!("dense-{i:03}"),
                "type": "assistant",
                "time": {"created": i as u64, "completed": (i + 1) as u64},
                "content": [
                    {"type": "text", "text": "a".repeat(1_024)},
                    {"type": "text", "text": "b".repeat(1_024)}
                ]
            }))
            .unwrap()
            .into()
        })
        .collect();
    s.messages = multi_part_dense;
    let dense_est = estimate_row_height(&s, &s.messages)
        .expect("dense multi-part rows should produce an elevated estimate");
    assert!(
        dense_est >= 192.0,
        "multi-part dense messages must not look sparse, got {dense_est}"
    );

    let padded_uninspected: Vec<crate::history::Row> = (0..20)
        .map(|i| {
            crate::history::decode_message(&json!({
                "id": format!("pad-{i:03}"),
                "type": "assistant",
                "time": {"created": i as u64, "completed": (i + 1) as u64},
                "content": [
                    {"type": "text", "text": " ".repeat(1_024)},
                    {"type": "text", "text": "Visible follow-up paragraph."}
                ]
            }))
            .unwrap()
            .into()
        })
        .collect();
    s.messages = padded_uninspected;
    assert_eq!(
        estimate_row_height(&s, &s.messages),
        None,
        "uninspected text after a full row budget must fall back to theme baseline"
    );

    // One tall Markdown row followed by 15 whitespace-only rows exceeding the 1 KiB scan limit
    // must treat the unknown tail rows as unconfirmed and keep Rune's 32-row pinned floor.
    let mut mixed_unknown = vec![bench_markdown_message(0)];
    mixed_unknown.extend((1..16).map(|i| whitespace_only_message(i, 2_048)));
    s.messages = mixed_unknown;
    assert_eq!(
        estimate_row_height(&s, &s.messages),
        None,
        "unknown tail rows after one tall row must not disable the pinned minimum"
    );

    // Per-row disclosure toggles must not mutate the estimate (avoiding O(N) prefix-sum resets).
    s.messages = (0..40).map(mixed_rich_message).collect();
    let tool_key = "tool-mixed-00038:7:edit-38";
    let before_toggle = estimate_row_height(&s, &s.messages);
    assert!(
        before_toggle.is_some_and(|h| h >= 128.0),
        "mixed rich window should produce an elevated estimate, got {before_toggle:?}"
    );
    let was_expanded = s.transcript_display.expanded(tool_key, true);
    Display::set_expanded(&mut s, tool_key, !was_expanded);
    assert_ne!(
        s.transcript_display.expanded(tool_key, true),
        was_expanded,
        "set_expanded must change the tool card's actual disclosure state"
    );
    let after_toggle = estimate_row_height(&s, &s.messages);
    assert_eq!(
        before_toggle, after_toggle,
        "per-row disclosure toggle must not change row height estimate"
    );

    // Truncated whitespace prefix followed by visible Markdown stays unknown (`None`),
    // preserving Rune's 32-row pinned floor.
    let leading_space_md: Vec<crate::history::Row> = (0..20)
        .map(|i| {
            crate::history::decode_message(&json!({
                "id": format!("leadws-{i:03}"),
                "type": "assistant",
                "time": {"created": i as u64, "completed": (i + 1) as u64},
                "content": [
                    {"type": "text", "text": format!("{}## Visible heading after 1 KiB spaces", " ".repeat(1_200))}
                ]
            }))
            .unwrap()
            .into()
        })
        .collect();
    s.messages = leading_space_md;
    assert_eq!(
        estimate_row_height(&s, &s.messages),
        None,
        "truncated whitespace prefix must fall back to theme baseline"
    );

    // Multi-message group continuations stay unconfirmed (`None`) even under global expanded
    // group visibility, because a locally collapsed group renders continuation rows at 0 px.
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolGroupVisibility": "expanded",
            "toolCallExpansionDefaults": {
                "tools": { "edit": "expanded" }
            }
        }),
    );
    assert_eq!(
        crate::settings::transcript_mode(&s, crate::settings::TranscriptRow::Groups),
        "expanded"
    );
    s.messages = (0..20)
        .map(|i| {
            crate::history::decode_message(&json!({
                "id": format!("grp-{i:03}"),
                "type": "assistant",
                "time": {"created": i as u64, "completed": (i + 1) as u64},
                "content": [
                    {"type": "tool", "id": format!("read-{i}"), "name": "read", "state": {"status": "completed", "input": {"filePath": format!("src/g_{i}.rs")}, "content": [{"type": "text", "text": "line\n".repeat(10)}]}}
                ]
            }))
            .unwrap()
            .into()
        })
        .collect();
    assert_eq!(
        estimate_row_height(&s, &s.messages),
        None,
        "group continuation rows must stay on the theme baseline so local collapse stays safe"
    );

    // Ungrouped expanded tool-only rows also stay on the theme baseline because individual cards
    // may be locally collapsed or single-line.
    s.messages = (0..20).map(collapsed_tool_only_message).collect();
    assert_eq!(
        estimate_row_height(&s, &s.messages),
        None,
        "single-tool rows must not over-estimate above the theme baseline"
    );

    // Single-part and multi-part whitespace tails both fall back safely to `None` in O(1) work.
    s.messages = (0..200)
        .map(|i| whitespace_only_message(i, 4_096))
        .collect();
    assert_eq!(estimate_row_height(&s, &s.messages), None);
    let huge_spaces_row: crate::history::Row = crate::history::decode_message(&json!({
        "id": "ws-huge",
        "type": "assistant",
        "time": {"created": 1, "completed": 2},
        "content": (0..64).map(|_| json!({"type": "text", "text": " ".repeat(4_096)})).collect::<Vec<_>>()
    }))
    .unwrap()
    .into();
    s.messages = vec![huge_spaces_row; 200];
    assert_eq!(estimate_row_height(&s, &s.messages), None);

    // Detached historical windows stay on the theme baseline regardless of window length.
    s.history_detached = true;
    for len in [181usize, 200] {
        s.messages = (0..len).map(mixed_rich_message).collect();
        assert_eq!(estimate_row_height(&s, &s.messages), None);
    }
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
