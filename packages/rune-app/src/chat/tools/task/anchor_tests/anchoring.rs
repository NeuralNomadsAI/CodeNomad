use super::{child_steps_page, child_steps_page_from};
use crate::{Phase, history, init, strings::with_locale};
use rune::{Env, Runtime};
use serde_json::json;

#[test]
fn detached_reader_keeps_its_step_anchored_when_newer_steps_arrive() {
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
    let step0_key =
        super::super::super::tool_key(&format!("{step_key}-child:child:child_msg"), "step_0");
    let mut lease = None;
    rt.update(|s, _| {
        lease = Some(
            s.transcript_display
                .children
                .install("child", child_steps_page(30, false, "ok")),
        );
        assert!(crate::chat::events::poll_chat(s, 1));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state
            .transcript_display
            .task_anchors(&step_key)
            .is_empty()
    );

    rt.update(|_, tx| tx.scroll_to_instant(scroll_key.clone(), 0.0, 0.0));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let before_y = rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(step0_key.as_str()))
        .expect("step 0 mounted at top")
        .rect[1];
    assert_eq!(
        rt.state
            .transcript_display
            .task_anchors(&step_key)
            .first()
            .map(String::as_str),
        Some("child_msg:step_0")
    );

    rt.update(|s, _| {
        lease = Some(
            s.transcript_display
                .children
                .install("child", child_steps_page(35, false, "ok")),
        );
        assert!(crate::chat::events::poll_chat(s, 2));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let after = rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(step0_key.as_str()))
        .expect("step 0 must remain mounted while detached");
    assert!((before_y - after.rect[1]).abs() < 1.0);
    assert!(rt.find(&format!("reveal-{step_key}")).is_none());

    rt.update(|_, tx| tx.scroll_to_bottom_instant(scroll_key.clone()));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state
            .transcript_display
            .task_anchors(&step_key)
            .is_empty()
    );
    assert!(
        rt.elements()
            .into_iter()
            .all(|e| e.exiting || e.key.as_deref() != Some(step0_key.as_str())),
        "returning to bottom must evict step 0 immediately"
    );
    rt.update(|_, tx| tx.scroll_to_instant(scroll_key.clone(), 0.0, 0.0));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.accessibility_json().to_string().contains("Show 5 more"));

    // Mid-list detach when "Show more" appears must keep the read row stable.
    rt.update(|_, tx| tx.scroll_to_bottom_instant(scroll_key.clone()));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|s, _| {
        lease = Some(
            s.transcript_display
                .children
                .install("child", child_steps_page(30, false, "ok")),
        );
        assert!(crate::chat::events::poll_chat(s, 3));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|_, tx| tx.scroll_to_instant(scroll_key.clone(), 0.0, 360.0));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let read_anchor = rt
        .state
        .transcript_display
        .task_anchors(&step_key)
        .first()
        .cloned()
        .expect("detached mid-list anchor");
    let read_id = read_anchor.split_once(':').unwrap().1;
    assert_ne!(read_id, "step_0", "must detach past index 5: {read_anchor}");
    let read_key =
        super::super::super::tool_key(&format!("{step_key}-child:child:child_msg"), read_id);
    let mid_before_y = rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(read_key.as_str()))
        .expect("mid-list row mounted")
        .rect[1];
    rt.update(|s, _| {
        lease = Some(
            s.transcript_display
                .children
                .install("child", child_steps_page(35, false, "ok")),
        );
        assert!(crate::chat::events::poll_chat(s, 4));
    });
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let mid_after_y = rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(read_key.as_str()))
        .expect("mid-list row remains mounted")
        .rect[1];
    assert!(
        (mid_before_y - mid_after_y).abs() < 1.0,
        "appearing reveal shifted row {read_anchor}: before={mid_before_y} after={mid_after_y}"
    );
    rt.update(|_, tx| tx.scroll_to_instant(scroll_key.clone(), 0.0, 0.0));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.accessibility_json().to_string().contains("Show 5 more"));
    let _ = lease;
}

#[test]
fn reveal_step_persists_across_collapse_and_survives_full_anchor_eviction() {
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
    rt.update(|s, _| {
        lease = Some(
            s.transcript_display
                .children
                .install("child", child_steps_page(90, false, "ok")),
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
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("60 items hidden") && tree.contains("Show 60 more"));
    let (rx, ry) = rt
        .find(&format!("reveal-{step_key}"))
        .expect("reveal 60 button");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.transcript_display.task_revealed(&step_key), 100);
    rt.update(|s, _| {
        lease = Some(
            s.transcript_display
                .children
                .install("child", child_steps_page(91, false, "ok")),
        );
        assert!(crate::chat::events::poll_chat(s, 2));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.find(&format!("reveal-{step_key}")).is_none(),
        "91st step must stay within the 130-step window after revealing 60"
    );

    // Collapse then reopen: anchor clears, reload demand is emitted, and revealed count persists.
    lease = None;
    let (tx, ty) = rt.find(&format!("toggle-{task_key}")).expect("task toggle");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state
            .transcript_display
            .task_anchors(&step_key)
            .is_empty()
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
                .install("child", child_steps_page(91, false, "ok")),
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
    let step0_key =
        super::super::super::tool_key(&format!("{step_key}-child:child:child_msg"), "step_0");
    assert!(
        rt.elements()
            .into_iter()
            .any(|e| !e.exiting && e.key.as_deref() == Some(step0_key.as_str())),
        "reopening must keep step_0 mounted within the persisted revealed window"
    );
    assert!(
        rt.find(&format!("reveal-{step_key}")).is_none(),
        "reopening must keep all 91 steps revealed"
    );

    // Full anchor eviction while detached (0..91 -> 100..299): stays anchored on index 0 (step_100).
    assert!(
        !rt.state
            .transcript_display
            .task_anchors(&step_key)
            .is_empty(),
        "expected detached anchor after scrolling to top: scroll_at_bottom={:?}",
        rt.scroll_at_bottom(&scroll_key)
    );
    rt.update(|s, _| {
        lease = Some(
            s.transcript_display
                .children
                .install("child", child_steps_page_from(100, 200, false, "ok")),
        );
        assert!(crate::chat::events::poll_chat(s, 4));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let step100_key =
        super::super::super::tool_key(&format!("{step_key}-child:child:child_msg"), "step_100");
    assert!(
        rt.elements()
            .into_iter()
            .any(|e| !e.exiting && e.key.as_deref() == Some(step100_key.as_str())),
        "full anchor eviction while detached must keep oldest retained step (step_100) mounted"
    );
    assert!(
        rt.find(&format!("reveal-{step_key}")).is_none(),
        "full anchor eviction while detached must pin oldest retained step (index 0)"
    );
    let _ = lease;
}
