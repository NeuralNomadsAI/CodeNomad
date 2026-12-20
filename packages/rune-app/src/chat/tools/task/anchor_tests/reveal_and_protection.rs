use super::{child_steps_page, child_steps_page_from};
use crate::{Phase, chat::actions::Display, history, init, strings::with_locale};
use rune::{Env, Runtime};
use serde_json::json;

#[test]
fn reveal_virtual_rows_focus_and_real_selection_protection() {
    let parent = history::decode_message(&json!({
        "id": "parent", "type": "assistant", "time": {"completed": 1}, "content": [{
            "type": "tool", "id": "launch", "name": "subagent", "state": {
                "status": "completed",
                "metadata": {"sessionID": "child", "status": "running"}
            }
        }]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    crate::settings::fixture_transcript(
        &mut state,
        json!({"toolCallExpansionDefaults": {"tools": {"task": "expanded", "read": "collapsed"}}}),
    );
    state.messages.push(parent.into());
    let mut rt = Runtime::new(
        state,
        |s, cx| with_locale("en", || crate::view(s, cx)),
        (1160.0, 900.0),
        Env::new(false, 1.0),
    );
    let task_key = super::super::super::tool_key("parent", "launch");
    let step_key = format!("{task_key}-task-steps");
    let scroll_key = format!("{step_key}-scroll");
    let mut lease = None;

    // 1. 80 steps mounted at 50..80; detach to top (step_50), grow to 200 steps.
    // "Show 50 more" must reveal 0..50 on first click, and virtual_rows must only mount the visible window.
    rt.update(|s, _| {
        lease = Some(
            s.transcript_display
                .children
                .install("child", child_steps_page(80, false, "ok")),
        );
        assert!(crate::chat::events::poll_chat(s, 1));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|_, tx| tx.scroll_to_instant(scroll_key.clone(), 0.0, 0.0));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        rt.state
            .transcript_display
            .task_anchors(&step_key)
            .first()
            .map(String::as_str),
        Some("child_msg:step_50")
    );
    rt.update(|s, _| {
        lease = Some(
            s.transcript_display
                .children
                .install("child", child_steps_page(200, false, "ok")),
        );
        assert!(crate::chat::events::poll_chat(s, 2));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.accessibility_json().to_string().contains("Show 50 more"));
    rt.state.transcript_display.task_row_builds.set(0);
    let (x, y) = rt
        .find(&format!("reveal-{step_key}"))
        .expect("reveal button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    let built_on_reveal = rt.state.transcript_display.task_row_builds.get();
    assert!(
        built_on_reveal < 80,
        "virtual_rows builder must only be invoked for the mounted window out of 200 steps, got {built_on_reveal} builds"
    );
    for _ in 0..7 {
        rt.frame(1.0 / 60.0);
    }
    let mounted_step_rows = rt
        .elements()
        .into_iter()
        .filter(|e| {
            !e.exiting
                && e.key.as_deref().is_some_and(|k| {
                    k.starts_with(&format!("toggle-tool-{step_key}-child:child:child_msg"))
                })
        })
        .count();
    assert!(
        mounted_step_rows < 80,
        "virtual_rows must only mount visible window out of 200 steps, got {mounted_step_rows}"
    );
    let step0_key =
        super::super::super::tool_key(&format!("{step_key}-child:child:child_msg"), "step_0");
    assert!(
        rt.elements()
            .into_iter()
            .any(|e| !e.exiting && e.key.as_deref() == Some(step0_key.as_str())),
        "final reveal click must immediately bring step_0 into view without manual scrolling"
    );
    assert!(
        rt.find(&format!("reveal-{step_key}")).is_none(),
        "first click must reveal all 50 promised steps"
    );

    // 2. Anchor eviction at 200-step cap falls back to surviving visible step_61.
    rt.update(|_, tx| tx.scroll_to_bottom_instant(scroll_key.clone()));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|s, _| {
        s.transcript_display.bind("srv", "ws", "evict-a");
        s.transcript_display.bind("srv", "ws", "evict-b");
        lease = Some(
            s.transcript_display
                .children
                .install("child", child_steps_page(190, false, "ok")),
        );
        assert!(crate::chat::events::poll_chat(s, 3));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|_, tx| tx.scroll_to_instant(scroll_key.clone(), 0.0, 0.0));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let (rx, ry) = rt
        .find(&format!("reveal-{step_key}"))
        .expect("reveal 100 button");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|_, tx| tx.scroll_to_instant(scroll_key.clone(), 0.0, 0.0));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        rt.state
            .transcript_display
            .task_anchors(&step_key)
            .first()
            .map(String::as_str),
        Some("child_msg:step_60")
    );
    let step61_key =
        super::super::super::tool_key(&format!("{step_key}-child:child:child_msg"), "step_61");
    rt.update(|s, _| {
        lease = Some(
            s.transcript_display
                .children
                .install("child", child_steps_page_from(61, 200, false, "ok")),
        );
        assert!(crate::chat::events::poll_chat(s, 4));
    });
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.elements()
            .into_iter()
            .any(|e| !e.exiting && e.key.as_deref() == Some(step61_key.as_str())),
        "surviving visible step_61 must stay mounted immediately without scrolling"
    );
    assert!(rt.find(&format!("reveal-{step_key}")).is_none());

    // 3. Focused step stays mounted at bottom, and key_matches_row avoids prefix collisions.
    rt.update(|_, tx| tx.scroll_to_bottom_instant(scroll_key.clone()));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|s, _| {
        s.transcript_display.bind("srv", "ws", "focus-a");
        s.transcript_display.bind("srv", "ws", "focus-b");
        lease = Some(
            s.transcript_display
                .children
                .install("child", child_steps_page(30, false, "selectable_step_zero")),
        );
        assert!(crate::chat::events::poll_chat(s, 5));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|_, tx| tx.scroll_to_instant(scroll_key.clone(), 0.0, 0.0));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let step0_toggle = format!("toggle-{step0_key}");
    rt.update(|_, tx| tx.focus(step0_toggle.clone(), true));
    rt.frame(1.0 / 60.0);
    rt.update(|s, tx| {
        Display::poll(s, false, 0.1, tx);
        tx.scroll_to_bottom_instant(scroll_key.clone());
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|s, _| {
        lease = Some(
            s.transcript_display
                .children
                .install("child", child_steps_page(32, false, "selectable_step_zero")),
        );
        assert!(crate::chat::events::poll_chat(s, 6));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.find(&format!("reveal-{step_key}")).is_none(),
        "focused step_0 control must hold start at 0 past INITIAL_STEPS without inserting a reveal row"
    );
    rt.update(|_, tx| tx.scroll_to_instant(scroll_key.clone(), 0.0, 0.0));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.elements()
            .into_iter()
            .any(|e| !e.exiting && e.focused && e.key.as_deref() == Some(step0_toggle.as_str())),
        "focused step_0 control must stay mounted and focused after returning to bottom"
    );
    assert!(super::super::key_matches_row(
        &format!("copy-{step0_key}-output"),
        &step0_key
    ));
    assert!(super::super::key_matches_row(
        &format!("reveal-{step0_key}-tool_output"),
        &step0_key
    ));
    assert!(super::super::key_matches_row(
        &format!("toggle-tool-{step0_key}-task-steps-child:a:m:inner"),
        &step0_key
    ));
    assert!(!super::super::key_matches_row(
        "toggle-foo-idx:10",
        "foo-idx:1"
    ));

    // 4. Real pointer-drag selection inside expanded step_0 triggers on_selection_change and protects step_0.
    let (sx, sy) = rt.find(&step0_toggle).expect("step_0 toggle");
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|_, tx| tx.focus(format!("toggle-{task_key}"), true));
    rt.frame(1.0 / 60.0);
    rt.update(|s, tx| {
        Display::poll(s, false, 0.2, tx);
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.transcript_display.focused_key(),
        Some(format!("toggle-{task_key}").as_str()),
        "focus must leave step_0 before testing selection-only protection"
    );
    let payload_el = rt
        .elements()
        .into_iter()
        .find(|e| {
            !e.exiting
                && e.path.contains(&format!("/{step0_key}/"))
                && e.text.as_deref() == Some("selectable_step_zero")
        })
        .expect("selectable payload inside step_0");
    let [px, py, pw, ph] = payload_el.rect;
    rt.pointer_down(px + 1.0, py + 2.0);
    rt.pointer_move(px + pw - 1.0, py + ph - 2.0);
    rt.pointer_up(px + pw - 1.0, py + ph - 2.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.selected_text().as_deref(), Some("selectable_step_zero"));
    assert!(
        rt.state
            .transcript_display
            .task_selected(&step_key)
            .iter()
            .any(|k| k == &step0_key),
        "real drag selection must record step_0 via on_selection_change"
    );
    assert!(
        rt.state
            .transcript_display
            .selection_scope
            .ptr_eq(&std::rc::Rc::downgrade(&rt.state.input_scope)),
        "real drag selection inside task card must arm transcript selection actions"
    );
    rt.update(|_, tx| tx.scroll_to_instant(scroll_key.clone(), 0.0, 220.0));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert_ne!(
        rt.state
            .transcript_display
            .task_anchors(&step_key)
            .first()
            .map(String::as_str),
        Some("child_msg:step_0"),
        "visible_anchor must move past step_0 so selection alone protects index 0"
    );
    rt.update(|s, _| {
        lease = Some(
            s.transcript_display
                .children
                .install("child", child_steps_page(40, false, "selectable_step_zero")),
        );
        assert!(crate::chat::events::poll_chat(s, 7));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.find(&format!("reveal-{step_key}")).is_none(),
        "real-selected step_0 must hold start at 0 without inserting a reveal row"
    );
    rt.update(|_, tx| tx.scroll_to_instant(scroll_key.clone(), 0.0, 0.0));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.elements()
            .into_iter()
            .any(|e| !e.exiting && e.key.as_deref() == Some(step0_key.as_str())),
        "real-selected step_0 must stay mounted when newer steps arrive"
    );

    // 5. Collapsing after selection clears anchors and selection; reopening with 90 steps must
    //    emit a fresh child reload demand, not re-anchor to step_0, and clicking "Show 60 more" reveals 0..60.
    let revealed_before_collapse = rt.state.transcript_display.task_revealed(&step_key);
    lease = None;
    let (tx, ty) = rt.find(&format!("toggle-{task_key}")).expect("task toggle");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.selected_text().is_none());
    assert!(
        rt.state
            .transcript_display
            .task_selected(&step_key)
            .is_empty()
    );
    assert!(
        rt.state
            .transcript_display
            .task_anchors(&step_key)
            .is_empty()
    );
    assert_eq!(
        rt.state.transcript_display.task_revealed(&step_key),
        revealed_before_collapse
    );
    rt.state.transcript_display.children.take_started_entries();
    let (tx, ty) = rt
        .find(&format!("toggle-{task_key}"))
        .expect("task toggle reopen");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state
            .transcript_display
            .children
            .take_started_entries()
            .contains(&(None, "child".into(), task_key.clone())),
        "reopening a collapsed task card must emit a fresh child reload demand"
    );
    rt.update(|s, _| {
        lease = Some(
            s.transcript_display
                .children
                .install("child", child_steps_page(90, false, "selectable_step_zero")),
        );
        assert!(crate::chat::events::poll_chat(s, 8));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|_, tx| tx.scroll_to_instant(scroll_key.clone(), 0.0, 0.0));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.selected_text().is_none());
    assert!(
        rt.state
            .transcript_display
            .task_selected(&step_key)
            .is_empty()
    );
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("60 items hidden") && tree.contains("Show 60 more"),
        "reopening after selection must not re-anchor to step_0"
    );
    let (rx, ry) = rt
        .find(&format!("reveal-{step_key}"))
        .expect("reveal 60 button after reopen");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.transcript_display.task_revealed(&step_key), 100);
    assert!(rt.find(&format!("reveal-{step_key}")).is_none());

    // 6. Unique legacy IDs stay index-independent across prepends, while duplicates sliding past 200 stay distinct.
    let base_ids = super::super::legacy_identities(
        &[
            json!({"id": "alpha", "tool": "read"}),
            json!({"id": "beta", "tool": "read"}),
        ],
        0,
    );
    let prefixed_ids = super::super::legacy_identities(
        &[
            json!({"id": "prefix", "tool": "read"}),
            json!({"id": "alpha", "tool": "read"}),
            json!({"id": "beta", "tool": "read"}),
        ],
        0,
    );
    assert_eq!(base_ids[0], prefixed_ids[1]);
    assert_eq!(base_ids[1], prefixed_ids[2]);
    let mut legacy = vec![json!({"id": "dup", "tool": "read"})];
    for _ in 0..199 {
        legacy.push(json!({"tool": "read"}));
    }
    let dup_key_before = super::super::legacy_identities(&legacy, 0)[0].clone();
    legacy.push(json!({"id": "dup", "tool": "read"}));
    let ids_after = super::super::legacy_identities(&legacy, 1);
    assert_ne!(
        ids_after.last().unwrap(),
        &dup_key_before,
        "second duplicate must not inherit the evicted first duplicate's key"
    );
    assert!(ids_after[0].starts_with("idx:1"));
    let mut wide_legacy: Vec<_> = (0..400).map(|_| json!({"tool": "read"})).collect();
    wide_legacy[0] = json!({"id": "wide_dup", "tool": "read"});
    wide_legacy[300] = json!({"id": "wide_dup", "tool": "read"});
    let wide_before = super::super::legacy_identities(&wide_legacy, 200)[100].clone();
    wide_legacy.push(json!({"tool": "read"}));
    let wide_after = super::super::legacy_identities(&wide_legacy, 201)[99].clone();
    assert_eq!(
        wide_before, wide_after,
        "rendered duplicate must keep its key when an older duplicate slides past 400"
    );
    let _ = lease;
}
