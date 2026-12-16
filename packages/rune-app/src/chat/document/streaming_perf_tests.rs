use super::*;
use crate::{
    Phase,
    chat::{actions::Display, events, tool_groups::Groups, tools},
    content::{Part, ReasoningEvent, TextEvent},
    history,
    transport::Event,
};
use codenomad_client::bounded;
use rune::{Env, Runtime};
use serde_json::json;
use std::{rc::Rc, sync::Arc};

#[test]
fn audit_chat_reveal_advances_when_two_windows_share_the_last_newline() {
    let budget = PROSE_LIMIT + 10 * STEP;
    let source = format!("{}\n{}", "a".repeat(budget - 1), "b".repeat(STEP + 1));
    let (_, shown, hidden, more) = prefix_measured(&[&source], budget, source.len());
    assert_eq!(hidden, STEP + 1);
    assert!(
        more > 0,
        "{hidden} retained units left but no reveal action"
    );
    let (_, next, _, _) = prefix_measured(&[&source], budget + STEP, source.len());
    assert_eq!(next, shown + more);
}

fn attach_bare_path_scope(s: &mut crate::State) {
    let mut bound = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    bound.workspace = "ws-perf".into();
    bound.session = "ses-perf".into();
    bound.session_directory = Some("/repo".into());
    let mut ui = crate::files::Ui::new(
        bound.clone(),
        "/repo".into(),
        s.reads.clone(),
        s.wake.clone(),
    )
    .with_shell(false);
    ui.online(true);
    s.files = Some(ui);
    crate::git::connected_placed(s, &bound, "root");
}

#[test]
fn throttled_streaming_deltas_skip_view_rebuilds_and_frozen_truncated_prose_stops_reparses() {
    let mut s = crate::init();
    s.phase = Phase::Streaming;
    attach_bare_path_scope(&mut s);

    // Start an active streaming reply just over TOOL_LIMIT containing a bare path and a local image reference.
    let initial = format!(
        "Review src/app.ts and ![Chart](plot.png)\n{}\n",
        "a".repeat(TOOL_LIMIT + 128)
    );
    let reply: history::Row = history::decode_message(&json!({
        "id": "m-stream",
        "type": "assistant",
        "time": { "created": 1 },
        "content": [{ "type": "text", "text": initial }]
    }))
    .unwrap()
    .into();
    s.messages = vec![reply];

    let (tx_in, rx_in) = bounded(128);
    s.incoming = Some(rx_in);

    let mut rt = Runtime::new(
        s,
        |s, _| {
            let text = match &s.messages[0].parts[0] {
                Part::Text(t) => t.text.as_str(),
                _ => unreachable!(),
            };
            let streaming = !s.messages[0].completed
                && match &s.messages[0].parts[0] {
                    Part::Text(t) => t.provenance != crate::content::TextProvenance::Closed,
                    _ => false,
                };
            crate::strings::with_locale("en", || {
                prose(s, "m-stream", "m-stream-p0".into(), text, streaming)
            })
        },
        (800.0, 500.0),
        Env::new(false, 1.0),
    );

    // Arm 200ms throttle window at t = 1.0 (next due = 1.2), then render initial frame.
    rt.update(|s, tx| {
        assert!(Display::poll(s, true, 1.0, tx));
    });
    rt.frame(0.016);
    assert_eq!(rt.state.transcript_display.markdown_builds.get(), 1);
    assert_eq!(
        rt.state
            .transcript_display
            .bare_paths
            .borrow()
            .candidates_scans(),
        1
    );
    assert_eq!(
        rt.state
            .transcript_display
            .window_measure_cache
            .borrow()
            .scans,
        1
    );

    // 1. Repeated unchanged frames hit hold_frame: 0 extra markdown builds, bare_paths scans,
    //    local_images parses, or UTF-16 window scans.
    let local_parses_after_first = rt
        .state
        .transcript_display
        .local_images_cache
        .borrow()
        .stats()
        .0;
    for _ in 0..10 {
        rt.frame(0.016);
    }
    assert_eq!(rt.state.transcript_display.markdown_builds.get(), 1);
    assert_eq!(
        rt.state
            .transcript_display
            .bare_paths
            .borrow()
            .candidates_scans(),
        1
    );
    assert_eq!(
        rt.state
            .transcript_display
            .local_images_cache
            .borrow()
            .stats()
            .0,
        local_parses_after_first
    );
    assert_eq!(
        rt.state
            .transcript_display
            .window_measure_cache
            .borrow()
            .scans,
        1
    );

    // 2. Rapid deltas inside [1.0, 1.2) are covered by active 200 ms throttle -> poll returns false
    //    (zero revision bumps / zero forced view rebuilds!).
    let rev_before_burst = rt.state.revision;
    let mut burst_changes = 0usize;
    for i in 0..30 {
        tx_in
            .try_send(Event::Text(
                "m-stream".into(),
                TextEvent::Delta {
                    ordinal: Some(0),
                    text: format!("chunk-{i:02} "),
                },
            ))
            .unwrap();
        let clock = 1.01 + (i as f64) * 0.005; // 1.01..1.155 < 1.2
        rt.update(|s, tx| {
            let chat = events::poll_chat_for_window(s, 64, false, clock).changed;
            let poll = Display::poll(s, chat, clock, tx);
            if chat || poll {
                burst_changes += 1;
            }
        });
    }
    assert_eq!(
        burst_changes, 0,
        "deltas within the active 200 ms throttle must not trigger view rebuilds"
    );
    assert_eq!(rt.state.revision, rev_before_burst);

    // Once t >= 1.2, Display::poll fires one single 5 Hz tick.
    rt.update(|s, tx| {
        assert!(Display::poll(s, false, 1.21, tx));
    });
    assert_eq!(rt.state.revision, rev_before_burst + 1);

    // 3. Push past PROSE_LIMIT (50,000) so the visible prefix is truncated and frozen.
    let overflow = format!("{}\n{}", "b".repeat(PROSE_LIMIT), "c".repeat(10_000));
    tx_in
        .try_send(Event::Text(
            "m-stream".into(),
            TextEvent::Delta {
                ordinal: Some(0),
                text: overflow,
            },
        ))
        .unwrap();
    rt.update(|s, tx| {
        let chat = events::poll_chat_for_window(s, 64, false, 1.5).changed;
        Display::poll(s, chat, 1.5, tx);
    });
    rt.frame(0.016);
    let builds_at_truncation = rt.state.transcript_display.markdown_builds.get();
    let bare_scans_at_truncation = rt
        .state
        .transcript_display
        .bare_paths
        .borrow()
        .candidates_scans();
    let measure_scans_at_truncation = rt
        .state
        .transcript_display
        .window_measure_cache
        .borrow()
        .scans;
    let tree_before = rt.accessibility_json().to_string();
    assert!(
        tree_before.contains("hidden"),
        "truncated prose must display the hidden-characters reveal line: {tree_before}"
    );

    // Advance 5 more 200 ms ticks while streaming another 50 KB past truncation:
    // markdown_builds, bare_paths scans, and full UTF-16 window scans must stay ZERO,
    // while the hidden-character counter still updates outside hold_frame!
    let mut now = 1.8;
    for _ in 0..5 {
        tx_in
            .try_send(Event::Text(
                "m-stream".into(),
                TextEvent::Delta {
                    ordinal: Some(0),
                    text: "d".repeat(10_000),
                },
            ))
            .unwrap();
        rt.update(|s, tx| {
            let chat = events::poll_chat_for_window(s, 64, false, now).changed;
            let _ = Display::poll(s, chat, now, tx);
        });
        rt.frame(0.016);
        now += 0.25;
    }
    assert_eq!(
        rt.state.transcript_display.markdown_builds.get(),
        builds_at_truncation,
        "frozen truncated prose must perform zero Markdown rebuilds across 5 Hz ticks"
    );
    assert_eq!(
        rt.state
            .transcript_display
            .bare_paths
            .borrow()
            .candidates_scans(),
        bare_scans_at_truncation,
        "frozen truncated prose must perform zero bare_paths scans across 5 Hz ticks"
    );
    assert_eq!(
        rt.state
            .transcript_display
            .window_measure_cache
            .borrow()
            .scans,
        measure_scans_at_truncation,
        "truncated prose appends must use O(delta) window measure fast-path"
    );
    let tree_after = rt.accessibility_json().to_string();
    assert_ne!(
        tree_before, tree_after,
        "hidden-character reveal counter must stay live outside hold_frame"
    );

    // 4. Terminal TextEvent::End flushes immediately even inside a 200 ms window.
    let final_text = match &rt.state.messages[0].parts[0] {
        Part::Text(t) => t.text.clone(),
        _ => unreachable!(),
    };
    tx_in
        .try_send(Event::Text(
            "m-stream".into(),
            TextEvent::End {
                ordinal: Some(0),
                text: final_text,
            },
        ))
        .unwrap();
    rt.update(|s, _| {
        assert!(
            events::poll_chat_for_window(s, 64, false, now - 0.15).changed,
            "TextEvent::End must bypass throttle and trigger immediate rebuild"
        );
    });
    rt.frame(0.016);
    assert_eq!(
        rt.state.transcript_display.markdown_builds.get(),
        builds_at_truncation + 1,
        "TextEvent::End must run the final highlighted Markdown build"
    );
}

#[test]
fn truncated_streaming_reasoning_stops_body_rebuilds_while_updating_hidden_counter() {
    let mut s = crate::init();
    s.phase = Phase::Streaming;
    crate::settings::fixture_transcript(&mut s, json!({ "showThinkingBlocks": true }));
    let initial = format!("**Planning**\n\n{}", "r".repeat(TOOL_LIMIT + 2_000));
    let row: history::Row = history::decode_message(&json!({
        "id": "m-reason",
        "type": "assistant",
        "time": { "created": 1 },
        "content": [{ "type": "reasoning", "text": initial }]
    }))
    .unwrap()
    .into();
    s.messages = vec![row];
    let (tx_in, rx_in) = bounded(64);
    s.incoming = Some(rx_in);

    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (800.0, 500.0),
        Env::new(false, 1.0),
    );

    // Expand reasoning card and arm 200 ms throttle at t = 1.0.
    Display::set_expanded(&mut rt.state, "reasoning-m-reason:0", true);
    Display::set_expanded(&mut rt.state, "card-reasoning-m-reason:0", true);
    rt.frame(0.016);
    rt.update(|s, tx| {
        assert!(Display::poll(s, true, 1.0, tx));
    });
    let builds_at_truncation = rt.state.transcript_display.reasoning_body_builds.get();
    assert_eq!(builds_at_truncation, 1);

    // Deltas inside [1.0, 1.2) skip view rebuilds completely.
    let mut burst_changes = 0usize;
    for i in 0..10 {
        tx_in
            .try_send(Event::Reasoning(
                "m-reason".into(),
                ReasoningEvent::Delta {
                    ordinal: 0,
                    text: format!("step-{i} "),
                },
            ))
            .unwrap();
        let clock = 1.02 + (i as f64) * 0.01;
        rt.update(|s, tx| {
            let chat = events::poll_chat_for_window(s, 64, false, clock).changed;
            let poll = Display::poll(s, chat, clock, tx);
            if chat || poll {
                burst_changes += 1;
            }
        });
    }
    assert_eq!(
        burst_changes, 0,
        "throttled reasoning deltas inside 200 ms window must skip view rebuilds"
    );

    // Across 5 ticks of stream_version while streaming 25 KB more truncated reasoning text:
    // reasoning_body_builds must stay at 1 while hidden counter updates.
    let tree_before = rt.accessibility_json().to_string();
    let mut now = 1.3;
    for _ in 0..5 {
        tx_in
            .try_send(Event::Reasoning(
                "m-reason".into(),
                ReasoningEvent::Delta {
                    ordinal: 0,
                    text: "x".repeat(5_000),
                },
            ))
            .unwrap();
        rt.update(|s, tx| {
            let chat = events::poll_chat_for_window(s, 64, false, now).changed;
            let _ = Display::poll(s, chat, now, tx);
        });
        rt.frame(0.016);
        now += 0.25;
    }
    assert_eq!(
        rt.state.transcript_display.reasoning_body_builds.get(),
        builds_at_truncation,
        "truncated streaming reasoning must not rebuild its frozen body on 5 Hz ticks"
    );
    let tree_after = rt.accessibility_json().to_string();
    assert_ne!(
        tree_before, tree_after,
        "truncated streaming reasoning must still update its hidden-character count"
    );
}

#[test]
fn in_place_tool_deltas_preserve_groups_delivery_and_local_images_caches() {
    const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let mut s = crate::init();
    s.phase = Phase::Streaming;
    let m0: history::Row = history::decode_message(&json!({
        "id": "m-tools",
        "type": "assistant",
        "time": { "created": 1 },
        "content": [
            {
                "id": "call-task",
                "type": "tool",
                "name": "task",
                "time": { "ran": 10 },
                "state": {
                    "status": "completed",
                    "input": { "description": "worker" },
                    "metadata": { "sessionId": "ses-child", "status": "running" }
                }
            },
            {
                "id": "call-read-1",
                "type": "tool",
                "name": "read",
                "state": {
                    "status": "completed",
                    "input": { "filePath": "/tmp/a.png" },
                    "content": [{ "type": "file", "mime": "image/png", "uri": format!("data:image/png;base64,{PNG_1X1}") }]
                }
            },
            {
                "id": "call-write",
                "type": "tool",
                "name": "write",
                "state": {
                    "status": "streaming",
                    "input": "{\"filePath\":\"src/a.rs\",\"content\":\"fn main() {"
                }
            }
        ]
    }))
    .unwrap()
    .into();
    let task_tool = match &m0.parts[0] {
        Part::Tool(t) => t.clone(),
        _ => unreachable!(),
    };
    let base_write = match &m0.parts[2] {
        Part::Tool(t) => t.clone(),
        _ => unreachable!(),
    };
    s.messages = vec![m0];

    let (tx_in, rx_in) = bounded(512);
    s.incoming = Some(rx_in);

    // Warm all 3 caches once.
    let g0 = Groups::project(&s);
    let _ = tools::task::delivery(&s, "m-tools", &task_tool, &[]);
    let _ = local_images::prepare(&s, "frag-0", "![A](/tmp/a.png)", false, Conversation::Root);
    let delivery_scans_0 = s.transcript_display.task_deliveries.borrow().scans;
    let local_scans_0 = s.transcript_display.local_images_cache.borrow().stats().1;
    let cand_rev_0 = s.transcript_display.session_candidates_revision();

    // 1. 100 streaming input deltas on existing `write` tool: zero rescans across all 3 caches.
    let mut accumulated = base_write.input.as_str().unwrap().to_owned();
    for i in 0..100 {
        accumulated.push_str(&format!("let v{i} = {i}; "));
        let mut next = (*base_write).clone();
        next.input = json!(accumulated);
        tx_in
            .try_send(Event::Tool("m-tools".into(), Arc::new(next)))
            .unwrap();
        assert!(events::poll_chat(&mut s, 8));
    }
    let g1 = Groups::project(&s);
    let _ = tools::task::delivery(&s, "m-tools", &task_tool, &[]);
    let _ = local_images::prepare(&s, "frag-0", "![A](/tmp/a.png)", false, Conversation::Root);
    assert!(
        Rc::ptr_eq(&g0, &g1),
        "in-place streaming tool input deltas must not invalidate Groups::project"
    );
    assert_eq!(
        s.transcript_display.task_deliveries.borrow().scans,
        delivery_scans_0,
        "in-place streaming tool input deltas must not invalidate DeliveryCache"
    );
    assert_eq!(
        s.transcript_display.local_images_cache.borrow().stats().1,
        local_scans_0,
        "in-place streaming tool input deltas must not invalidate local_images session candidates"
    );
    assert_eq!(
        s.transcript_display.session_candidates_revision(),
        cand_rev_0
    );

    // 2. Status transition streaming -> running invalidates Groups (running_tools),
    //    but subsequent running progress deltas keep all 3 caches warm.
    let mut running = (*base_write).clone();
    running.status = "running".into();
    running.input = json!({"filePath": "src/a.rs", "content": "ok"});
    tx_in
        .try_send(Event::Tool("m-tools".into(), Arc::new(running.clone())))
        .unwrap();
    assert!(events::poll_chat(&mut s, 8));
    let g2 = Groups::project(&s);
    assert!(
        !Rc::ptr_eq(&g1, &g2),
        "tool status transition must invalidate Groups"
    );
    assert_eq!(
        s.transcript_display.session_candidates_revision(),
        cand_rev_0,
        "non-task non-image status transition must not bump session_candidates_revision"
    );

    // 100 progress deltas while running: zero invalidation of Groups, DeliveryCache, or local_images.
    let mut progress_out = String::new();
    for i in 0..100 {
        progress_out.push_str(&format!("line {i}\n"));
        let mut next = running.clone();
        next.output = progress_out.clone();
        tx_in
            .try_send(Event::Tool("m-tools".into(), Arc::new(next)))
            .unwrap();
        assert!(events::poll_chat(&mut s, 8));
    }
    let g3 = Groups::project(&s);
    let _ = tools::task::delivery(&s, "m-tools", &task_tool, &[]);
    let _ = local_images::prepare(&s, "frag-0", "![A](/tmp/a.png)", false, Conversation::Root);
    assert!(
        Rc::ptr_eq(&g2, &g3),
        "in-place running tool progress deltas must not invalidate Groups::project"
    );
    assert_eq!(
        s.transcript_display.task_deliveries.borrow().scans,
        delivery_scans_0 + 1, // only the single streaming->running status transition changed groups_revision
    );
    assert_eq!(
        s.transcript_display.local_images_cache.borrow().stats().1,
        local_scans_0 + 1,
    );

    // 3. Completing a tool with an image MUST still bump session_candidates_revision and resolve.
    let decoded_read = history::decode_message(&json!({
        "id": "m-tools",
        "type": "assistant",
        "time": { "created": 1 },
        "content": [{
            "id": "call-read-2",
            "type": "tool",
            "name": "read",
            "state": {
                "status": "running",
                "input": { "filePath": "/tmp/b.png" }
            }
        }]
    }))
    .unwrap();
    let mut completed_img = match &decoded_read.parts[0] {
        Part::Tool(t) => (**t).clone(),
        _ => unreachable!(),
    };
    tx_in
        .try_send(Event::Tool(
            "m-tools".into(),
            Arc::new(completed_img.clone()),
        ))
        .unwrap();
    assert!(events::poll_chat(&mut s, 8));
    let cand_rev_after_insert = s.transcript_display.session_candidates_revision();
    assert!(cand_rev_after_insert > cand_rev_0);

    completed_img.status = "completed".into();
    completed_img.ended = Some(25);
    completed_img.pictures = match &s.messages[0].parts[1] {
        Part::Tool(t) => t.pictures.clone(),
        _ => unreachable!(),
    };
    tx_in
        .try_send(Event::Tool("m-tools".into(), Arc::new(completed_img)))
        .unwrap();
    assert!(events::poll_chat(&mut s, 8));
    assert!(
        s.transcript_display.session_candidates_revision() > cand_rev_after_insert,
        "completing a tool with pictures must invalidate session candidates"
    );
    let plan = local_images::prepare(&s, "frag-b", "![B](/tmp/b.png)", false, Conversation::Root);
    assert_eq!(
        plan.stamp.len(),
        1,
        "completed image tool must resolve immediately"
    );
}

#[test]
fn non_append_replacement_with_multibyte_utf8_at_cut_never_panics_and_keeps_exact_counts() {
    let mut s = crate::init();
    let budget = 100usize;
    let total_len = 500usize;

    // Build an ASCII string whose cut lands at byte 100 (no newline in [90..100]).
    let original = "a".repeat(total_len);
    let expected_orig = prefix_measured(&[original.as_str()], budget, units(&original));
    assert_eq!(expected_orig.0.len(), 100);

    // Construct a same-length replacement with IDENTICAL 48 sampled bytes (first 16, mid 16, last 16)
    // and a 4-byte UTF-8 emoji straddling byte 100 (bytes 98..102), so byte 100 is NOT a char boundary!
    let mut same_len = String::with_capacity(total_len);
    same_len.push_str(&"a".repeat(98));
    same_len.push('🦀'); // occupies bytes 98..102 -> byte 100 is mid-character
    same_len.push_str(&"a".repeat(total_len - 102));
    assert_eq!(same_len.len(), original.len());
    assert_eq!(sample_bytes(&same_len), sample_bytes(&original));
    assert!(!same_len.is_char_boundary(100));

    // Construct a longer replacement whose prefix [..total_len] also matches `sample_bytes(&original)`
    // while byte 100 is still mid-character!
    let longer = format!("{same_len}{}", "b".repeat(80));
    assert_eq!(
        sample_bytes(&longer[..original.len()]),
        sample_bytes(&original)
    );
    assert!(!longer.is_char_boundary(100));

    let expected_same = prefix_measured(&[same_len.as_str()], budget, units(&same_len));
    let expected_longer = prefix_measured(&[longer.as_str()], budget, units(&longer));

    // 1. Temporary / non-stable buffer path (`stable_source = false`, used by `window()`):
    //    must detect content change even when length and 48-byte sample match (or on pointer reuse).
    let got_orig = measure_single_cached(&s, "tmp-key", &original, budget, None, false);
    assert_eq!(got_orig, expected_orig);
    let got_same = measure_single_cached(&s, "tmp-key", &same_len, budget, None, false);
    assert_eq!(got_same, expected_same);
    let got_longer = measure_single_cached(&s, "tmp-key", &longer, budget, None, false);
    assert_eq!(got_longer, expected_longer);

    // 2. Stable buffer path (`stable_source = true`) with direct non-append replacement even
    //    WITHOUT bumping `non_append_content_revision`: `is_char_boundary(entry.cut_bytes)` prevents panic.
    let got_stable_orig = measure_single_cached(&s, "stable-key", &original, budget, None, true);
    assert_eq!(got_stable_orig, expected_orig);
    let got_stable_same = measure_single_cached(&s, "stable-key", &same_len, budget, None, true);
    assert_eq!(got_stable_same, expected_same);

    // Re-prime with `original`, then test increased-length replacement without revision bump.
    let _ = measure_single_cached(&s, "stable-key-grow", &original, budget, None, true);
    let got_stable_longer =
        measure_single_cached(&s, "stable-key-grow", &longer, budget, None, true);
    assert_eq!(got_stable_longer, expected_longer);

    // 3. `TextEvent::End` bumps `non_append_content_revision`, invalidating `WindowMeasureCache`
    //    even for same-length ASCII replacements whose char boundaries still align.
    s.phase = Phase::Streaming;
    s.messages = vec![
        history::decode_message(&json!({
            "id": "m-end",
            "type": "assistant",
            "time": { "created": 1 },
            "content": [{ "type": "text", "text": original }]
        }))
        .unwrap()
        .into(),
    ];
    let (tx_in, rx_in) = bounded(16);
    s.incoming = Some(rx_in);
    let rev_before = s.transcript_display.non_append_content_revision();
    let mut same_len_ascii_newline = "a".repeat(94);
    same_len_ascii_newline.push('\n');
    same_len_ascii_newline.push_str(&"a".repeat(total_len - 95));
    assert_eq!(same_len_ascii_newline.len(), original.len());
    assert_eq!(
        sample_bytes(&same_len_ascii_newline),
        sample_bytes(&original)
    );

    let _ = measure_single_cached(&s, "end-key", &original, budget, None, true);
    tx_in
        .try_send(Event::Text(
            "m-end".into(),
            TextEvent::End {
                ordinal: Some(0),
                text: same_len_ascii_newline.clone(),
            },
        ))
        .unwrap();
    assert!(events::poll_chat(&mut s, 8));
    assert!(
        s.transcript_display.non_append_content_revision() > rev_before,
        "TextEvent::End must bump non_append_content_revision"
    );
    let part_text = match &s.messages[0].parts[0] {
        Part::Text(t) => t.text.as_str(),
        _ => unreachable!(),
    };
    let expected_end = prefix_measured(&[part_text], budget, units(part_text));
    assert_eq!(expected_end.0.len(), 95); // cut moves to newline at 95 instead of stale 100
    let got_end = measure_single_cached(&s, "end-key", part_text, budget, None, true);
    assert_eq!(got_end, expected_end);
}
