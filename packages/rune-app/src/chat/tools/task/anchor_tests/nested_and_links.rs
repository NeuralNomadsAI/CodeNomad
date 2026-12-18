use super::child_steps_page;
use crate::{Phase, chat::actions::Display, history, init, strings::with_locale};
use rune::{Env, Runtime};
use serde_json::json;

#[test]
fn parent_steps_pane_clips_nested_subagent_visibility() {
    let parent = history::decode_message(&json!({
        "id": "parent", "type": "assistant", "time": {"completed": 1}, "content": [{
            "type": "tool", "id": "outer", "name": "subagent", "state": {
                "status": "completed",
                "metadata": {"sessionID": "child_a", "status": "running"}
            }
        }]
    }))
    .unwrap();
    let mut tools = vec![json!({
        "type": "tool", "id": "nested_0", "name": "subagent", "state": {
            "status": "completed",
            "input": {"description": "Nested first"},
            "metadata": {"sessionID": "child_nested", "status": "running"}
        }
    })];
    for i in 1..30 {
        tools.push(json!({
            "type": "tool", "id": format!("read_{i}"), "name": "read", "state": {
                "status": "completed", "input": {"filePath": format!("f_{i:02}.rs")}
            }
        }));
    }
    let page = history::decode(json!({
        "status": "window", "latest": true,
        "messages": [{"id": "a_msg", "type": "assistant", "time": {"completed": 1}, "content": tools}]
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
    let task_key = super::super::super::tool_key("parent", "outer");
    let step_key = format!("{task_key}-task-steps");
    let scroll_key = format!("{step_key}-scroll");
    let nested_key =
        super::super::super::tool_key(&format!("{step_key}-child:child_a:a_msg"), "nested_0");
    let mut lease = None;
    let mut nested_lease = None;
    rt.update(|s, _| {
        lease = Some(s.transcript_display.children.install("child_a", page));
        let empty = history::decode(json!({
            "status": "window", "latest": true, "messages": []
        }))
        .unwrap();
        nested_lease = Some(s.transcript_display.children.install_under(
            Some("child_a"),
            "child_nested",
            empty,
        ));
        assert!(crate::chat::events::poll_chat(s, 1));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|_, tx| tx.scroll_to_instant(scroll_key.clone(), 0.0, 0.0));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let (nx, ny) = rt
        .find(&format!("toggle-{nested_key}"))
        .expect("nested_0 toggle");
    rt.pointer_down(nx, ny);
    rt.pointer_up(nx, ny);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state.transcript_display.children.has_visible_card(
            Some("child_a"),
            "child_nested",
            &nested_key
        ),
        "expanded visible nested card must be active in child demands"
    );
    rt.update(|_, tx| tx.scroll_to_bottom_instant(scroll_key.clone()));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|s, _| {
        crate::chat::events::poll_chat(s, 2);
    });
    assert!(
        !rt.state.transcript_display.children.has_visible_card(
            Some("child_a"),
            "child_nested",
            &nested_key
        ),
        "scrolling nested card out of parent steps_pane must prune its demand"
    );
    let _ = (lease, nested_lease);
}

#[test]
fn focused_markdown_link_inside_step_and_grandchild_protects_row_from_eviction() {
    let parent = history::decode_message(&json!({
        "id": "parent", "type": "assistant", "time": {"completed": 1}, "content": [{
            "type": "tool", "id": "launch", "name": "subagent", "state": {
                "status": "completed",
                "metadata": {"sessionID": "child", "status": "running"}
            }
        }]
    }))
    .unwrap();
    let make_page = |count: usize| {
        let mut tools = vec![json!({
            "type": "tool", "id": "step_0", "name": "skill", "state": {
                "status": "completed",
                "input": {"id": "guide"},
                "content": [{"type": "text", "text": "Read [the guide](https://example.com/step0-guide) first."}]
            }
        })];
        for i in 1..count {
            tools.push(json!({
                "type": "tool", "id": format!("step_{i}"), "name": "read", "state": {
                    "status": "completed", "input": {"filePath": format!("f_{i:02}.rs")}
                }
            }));
        }
        history::decode(json!({
            "status": "window", "latest": true,
            "messages": [{"id": "child_msg", "type": "assistant", "time": {"completed": 1}, "content": tools}]
        }))
        .unwrap()
    };
    let mut state = init();
    state.phase = Phase::Ready;
    crate::settings::fixture_transcript(
        &mut state,
        json!({"toolCallExpansionDefaults": {"tools": {"task": "expanded", "skill": "collapsed", "read": "collapsed"}}}),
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
                .install("child", make_page(30)),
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
    let (sx, sy) = rt
        .find(&format!("toggle-{step0_key}"))
        .expect("step_0 toggle");
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let link_url = "https://example.com/step0-guide";
    rt.update(|_, tx| tx.focus(link_url, true));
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
                .install("child", make_page(40)),
        );
        assert!(crate::chat::events::poll_chat(s, 2));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.find(&format!("reveal-{step_key}")).is_none(),
        "focused Markdown link inside step_0 must keep start at 0 even at bottom"
    );
    rt.update(|_, tx| tx.scroll_to_instant(scroll_key.clone(), 0.0, 0.0));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.elements()
            .into_iter()
            .any(|e| !e.exiting && e.key.as_deref() == Some(step0_key.as_str())),
        "step_0 must remain mounted while its Markdown link holds focus"
    );

    // Grandchild expanded link protection through recursive step_contains_link.
    let nested_task = history::decode(json!({
        "status": "window", "latest": true,
        "messages": [{"id": "g_msg", "type": "assistant", "time": {"completed": 1}, "content": [{
            "type": "tool", "id": "gc_skill", "name": "skill", "state": {
                "status": "completed",
                "input": {"id": "deep"},
                "content": [{"type": "text", "text": "See [deep](https://example.com/grandchild-link)"}]
            }
        }]}]
    }))
    .unwrap();
    let mid_row = history::decode_message(&json!({
        "id": "m1", "type": "assistant", "time": {"completed": 1}, "content": [{
            "type": "tool", "id": "mid", "name": "subagent", "state": {
                "status": "completed",
                "metadata": {"sessionID": "grandchild", "status": "running"}
            }
        }]
    }))
    .unwrap();
    let crate::content::Part::Tool(mid_task) = &mid_row.parts[0] else {
        panic!("expected tool part");
    };
    let mut gc_lease = None;
    rt.update(|s, _| {
        gc_lease = Some(s.transcript_display.children.install_under(
            Some("child"),
            "grandchild",
            nested_task,
        ));
        assert!(crate::chat::events::poll_chat(s, 3));
        let gc_key =
            super::super::super::tool_key("row-task-steps-child:grandchild:g_msg", "gc_skill");
        Display::set_expanded(s, &gc_key, true);
        assert!(super::super::step_contains_link(
            s,
            "child:child:m1",
            mid_task,
            "row",
            &["child"],
            "https://example.com/grandchild-link",
            0,
        ));
    });
    let _ = (lease, gc_lease);
}

#[test]
fn expanded_nested_card_keeps_full_budget_outer_release_prunes_nested_and_selection_survives_lru() {
    let parent = history::decode_message(&json!({
        "id": "parent", "type": "assistant", "time": {"completed": 1}, "content": [{
            "type": "tool", "id": "outer", "name": "subagent", "state": {
                "status": "completed",
                "metadata": {"sessionID": "child_a", "status": "running"}
            }
        }]
    }))
    .unwrap();
    let mut siblings = Vec::new();
    for i in 0..30 {
        siblings.push(json!({
            "type": "tool",
            "id": format!("sub_{i}"),
            "name": "subagent",
            "state": {
                "status": "completed",
                "input": {"description": format!("Sibling {i}")},
                "metadata": {"sessionID": format!("grand_{i}"), "status": "running"}
            }
        }));
    }
    let outer_page = history::decode(json!({
        "status": "window", "latest": true,
        "messages": [{"id": "a_msg", "type": "assistant", "time": {"completed": 1}, "content": siblings}]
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
    let outer_key = super::super::super::tool_key("parent", "outer");
    let step_key = format!("{outer_key}-task-steps");
    let scroll_key = format!("{step_key}-scroll");
    let sub0_key =
        super::super::super::tool_key(&format!("{step_key}-child:child_a:a_msg"), "sub_0");
    let sub0_steps = format!("{sub0_key}-task-steps");
    let sub0_scroll = format!("{sub0_steps}-scroll");
    let mut outer_lease = None;
    let mut sub0_lease = None;
    rt.update(|s, _| {
        outer_lease = Some(s.transcript_display.children.install("child_a", outer_page));
        sub0_lease = Some(s.transcript_display.children.install_under(
            Some("child_a"),
            "grand_0",
            child_steps_page(35, false, "ok"),
        ));
        assert!(crate::chat::events::poll_chat(s, 1));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|_, tx| tx.scroll_to_instant(scroll_key.clone(), 0.0, 0.0));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let (nx, ny) = rt
        .find(&format!("toggle-{sub0_key}"))
        .expect("sub_0 toggle");
    rt.pointer_down(nx, ny);
    rt.pointer_up(nx, ny);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|_, tx| tx.scroll_to_instant(sub0_scroll.clone(), 0.0, 0.0));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.accessibility_json().to_string().contains("Show 5 more"),
        "29 collapsed sibling subagent cards must not shrink the open nested card's budget"
    );
    assert!(
        rt.state.transcript_display.children.has_visible_card(
            Some("child_a"),
            "grand_0",
            &sub0_key
        ),
        "expanded nested subagent must hold an active child card demand"
    );

    // Real user collapse gesture on the outer card must trigger Children::release on the next
    // frame and remove the nested descendant card's demand while its synthetic entry lease stays alive.
    let (ox, oy) = rt
        .find(&format!("toggle-{outer_key}"))
        .expect("outer toggle");
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(1.0 / 60.0);
    assert!(
        !rt.state.transcript_display.children.has_visible_card(
            Some("child_a"),
            "grand_0",
            &sub0_key
        ),
        "collapsing outer task card must trigger Children::release and drop nested descendant demand"
    );
    assert!(
        rt.state
            .transcript_display
            .children
            .has_visible_card(Some("child_a"), "grand_0", "test"),
        "synthetic test lease remains live, proving removal came from Children::release on collapse"
    );
    outer_lease = None;
    sub0_lease = None;
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }

    // Active selection survives >64 visibility reports on other step panes (LRU eviction protection).
    rt.update(|s, _| {
        s.transcript_display
            .set_task_selected("selected-pane", vec!["row-0".into()]);
        for i in 0..80 {
            s.transcript_display
                .set_task_visible(&format!("other-pane-{i}"), vec!["m:s".into()]);
        }
        assert_eq!(
            s.transcript_display.task_selected("selected-pane"),
            &["row-0".to_string()]
        );
    });

    // Oversized legacy entry (>2 MiB) must not hide earlier legacy titles or its own title,
    // and a Markdown link beyond 20 KiB inside an expanded skill step still protects the row.
    let huge = "x".repeat(2_200_000);
    let legacy_parent = history::decode_message(&json!({
        "id": "legacy_p", "type": "assistant", "time": {"completed": 1}, "content": [{
            "type": "tool", "id": "leg", "name": "task", "state": {
                "status": "completed",
                "metadata": {
                    "summary": [
                        {"id": "older", "tool": "read", "title": "Read earlier.rs", "status": "completed"},
                        {"id": "giant", "tool": "read", "title": "Read giant.rs", "status": "completed", "input": {"blob": huge}}
                    ]
                }
            }
        }]
    }))
    .unwrap();
    let skill_padding = "a".repeat(25_000);
    let long_skill_msg = history::decode_message(&json!({
        "id": "sk_m", "type": "assistant", "time": {"completed": 1}, "content": [{
            "type": "tool", "id": "sk_0", "name": "skill", "state": {
                "status": "completed",
                "input": {"id": "long"},
                "content": [{"type": "text", "text": format!("{skill_padding} [late](https://example.com/late-skill-link)")}]
            }
        }]
    }))
    .unwrap();
    let crate::content::Part::Tool(long_skill) = &long_skill_msg.parts[0] else {
        panic!("expected skill tool");
    };
    rt.update(|s, _| {
        s.messages = vec![legacy_parent.into()];
        s.revision += 1;
        assert!(super::super::step_contains_link(
            s,
            "child:c:sk_m",
            long_skill,
            "row-sk",
            &[],
            "https://example.com/late-skill-link",
            0,
        ));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let legacy_tree = rt.accessibility_json().to_string();
    assert!(
        legacy_tree.contains("Read earlier.rs") && legacy_tree.contains("Read giant.rs"),
        "oversized legacy entry must not hide earlier legacy titles or its own title"
    );
    let _ = (outer_lease, sub0_lease);
}
