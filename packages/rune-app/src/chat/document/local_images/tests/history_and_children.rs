use super::*;

#[test]
fn nested_child_prose_isolates_from_parent_and_uses_verified_child_tools() {
    let parent_tool = history::decode_message(&json!({
        "id":"m1","type":"assistant","time":{"completed":1},
        "content":[{
            "type":"tool","id":"call-p","name":"read",
            "state":{
                "status":"completed",
                "input":{"filePath":"/tmp/parent.png"},
                "content":[{"type":"file","filename":"/tmp/parent.png","mime":"image/png","uri":format!("data:image/png;base64,{PNG_A}")}]
            }
        }]
    }))
    .unwrap();
    let child_page = history::decode(json!({
        "status":"window","latest":true,
        "messages": [{
            "id":"cm1","type":"assistant","time":{"completed":2},
            "content":[{
                "type":"tool","id":"call-c","name":"read",
                "state":{
                    "status":"completed",
                    "input":{"filePath":"/tmp/child.png"},
                    "content":[{"type":"file","filename":"/tmp/child.png","mime":"image/png","uri":format!("data:image/png;base64,{PNG_B}")}]
                }
            }]
        }]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![parent_tool.into()];
    let _lease = state.transcript_display.children.install("c1", child_page);
    assert!(state.transcript_display.children.poll());

    let source = "![Parent](/tmp/parent.png)\n\n![Child](/tmp/child.png)";
    let child_plan = prepare(
        &state,
        "child-doc",
        source,
        false,
        Conversation::Child {
            parent: None,
            id: "c1",
        },
    );
    let child_fb = child_plan.fallback_label();
    assert_eq!(
        child_fb("/tmp/parent.png", true).as_deref(),
        Some("parent.png")
    );
    assert_eq!(child_fb("/tmp/child.png", true), None);

    let none_plan = prepare(&state, "none-doc", source, false, Conversation::None);
    let none_fb = none_plan.fallback_label();
    assert_eq!(
        none_fb("/tmp/parent.png", true).as_deref(),
        Some("parent.png")
    );
    assert_eq!(
        none_fb("/tmp/child.png", true).as_deref(),
        Some("child.png")
    );
}

#[test]
fn reverted_root_messages_and_truncated_child_rereads_do_not_expose_stale_pixels() {
    // 1. Root conversation hides tool images from messages at or after the active revert boundary.
    let kept = history::decode_message(&json!({
        "id":"m1","type":"assistant","time":{"completed":1},
        "content":[{"type":"text","text":"![Chart](/tmp/reverted.png)"}]
    }))
    .unwrap();
    let reverted_tool = history::decode_message(&json!({
        "id":"m2","type":"assistant","time":{"completed":2},
        "content":[{
            "type":"tool","id":"call-rev","name":"read",
            "state":{
                "status":"completed",
                "input":{"filePath":"/tmp/reverted.png"},
                "content":[{"type":"file","name":"reverted.png","mime":"image/png","uri":format!("data:image/png;base64,{PNG_A}")}]
            }
        }]
    }))
    .unwrap();
    let mut s = init();
    s.messages = vec![kept.into(), reverted_tool.into()];
    s.transcript_display
        .messages
        .fixture_set_boundary(Some("m2"));
    let plan = prepare(
        &s,
        "m1-prose",
        "![Chart](/tmp/reverted.png)",
        false,
        Conversation::Root,
    );
    let fallback = plan.fallback_label();
    assert_eq!(
        fallback("/tmp/reverted.png", true).as_deref(),
        Some("reverted.png"),
        "reverted tool image must not resolve for visible prose"
    );

    // 2. Child task snapshot truncation of a newer reread shadows an older kept read of the same path.
    let older_read = history::decode_message(&json!({
        "id":"c1","type":"assistant","time":{"completed":1},
        "content":[{
            "type":"tool","id":"call-old","name":"read",
            "state":{
                "status":"completed",
                "input":{"filePath":"/tmp/child-chart.png"},
                "content":[{"type":"file","name":"child-chart.png","mime":"image/png","uri":format!("data:image/png;base64,{PNG_A}")}]
            }
        }]
    }))
    .unwrap();
    let filler = |id: &str, call: &str, t: u64| {
        history::decode_message(&json!({
            "id":id,"type":"assistant","time":{"completed":t},
            "content":[{
                "type":"tool","id":call,"name":"bash",
                "state":{
                    "status":"completed",
                    "content":[{"type":"text","text":"x".repeat(600_000)}]
                }
            }]
        }))
        .unwrap()
    };
    let newer_truncated = history::decode_message(&json!({
        "id":"c5","type":"assistant","time":{"completed":5},
        "content":[{
            "type":"tool","id":"call-new","name":"read",
            "state":{
                "status":"completed",
                "input":{"filePath":"/tmp/child-chart.png"},
                "content":[
                    {"type":"text","text":"y".repeat(600_000)},
                    {"type":"file","name":"child-chart.png","mime":"image/png","uri":format!("data:image/png;base64,{PNG_B}")}
                ]
            }
        }]
    }))
    .unwrap();

    // Control: without the newer truncated reread, the older read resolves cleanly.
    let mut intact_state = init();
    let _intact_lease = intact_state.transcript_display.children.install(
        "child-intact",
        history::Page {
            rows: vec![older_read.clone().into()],
            older: None,
            newer: None,
            running: false,
            user_file_references: false,
        },
    );
    assert!(intact_state.transcript_display.children.poll());
    let intact_plan = prepare(
        &intact_state,
        "task-out-intact",
        "![Chart](/tmp/child-chart.png)",
        false,
        Conversation::Child {
            parent: None,
            id: "child-intact",
        },
    );
    assert_eq!(
        intact_plan.fallback_label()("/tmp/child-chart.png", true),
        None
    );

    // With total tool bytes > STEP_BYTES (2 MiB), water-filling keeps `call-old` intact while
    // truncating `call-new` and recording its path shadow.
    let mut child_state = init();
    let _lease = child_state.transcript_display.children.install(
        "child-trunc",
        history::Page {
            rows: vec![
                older_read.into(),
                filler("c2", "call-f2", 2).into(),
                filler("c3", "call-f3", 3).into(),
                filler("c4", "call-f4", 4).into(),
                newer_truncated.into(),
            ],
            older: None,
            newer: None,
            running: false,
            user_file_references: false,
        },
    );
    assert!(child_state.transcript_display.children.poll());
    let tool_state = child_state
        .transcript_display
        .children
        .verified_tool_state(None, "child-trunc");
    assert_eq!(tool_state.steps.len(), 5);
    assert!(tool_state.dropped_images.is_empty());
    assert!(
        !tool_state.steps[0].1.pictures.is_empty(),
        "older small read must stay intact under water-filling"
    );
    assert!(
        tool_state.steps[4].1.pictures.is_empty(),
        "oversized newer reread must have its pictures truncated"
    );
    assert!(
        tool_state
            .truncated_images
            .iter()
            .any(|(m, t, _)| m.as_ref() == "c5" && t.as_ref() == "call-new"),
        "truncated newer reread must record its image path shadow"
    );
    let child_plan = prepare(
        &child_state,
        "task-out",
        "![Chart](/tmp/child-chart.png)",
        false,
        Conversation::Child {
            parent: None,
            id: "child-trunc",
        },
    );
    let child_fallback = child_plan.fallback_label();
    assert_eq!(
        child_fallback("/tmp/child-chart.png", true).as_deref(),
        Some("child-chart.png"),
        "truncated newer child reread must shadow older kept pixels"
    );
}

#[test]
fn dropped_child_tool_over_step_limit_keeps_short_name_ambiguous() {
    let read_img = |id: &str, call: &str, ts: u64, path: &str, png: &str| {
        history::decode_message(&json!({
            "id": id, "type": "assistant", "time": {"completed": ts},
            "content": [{
                "type": "tool", "id": call, "name": "read",
                "state": {
                    "status": "completed",
                    "input": {"filePath": path},
                    "content": [{"type": "file", "name": "chart.png", "mime": "image/png", "uri": format!("data:image/png;base64,{png}")}]
                }
            }]
        }))
        .unwrap()
    };
    let noop = |idx: usize| {
        history::decode_message(&json!({
            "id": format!("noop-{idx}"), "type": "assistant", "time": {"completed": idx + 2},
            "content": [{
                "type": "tool", "id": format!("call-noop-{idx}"), "name": "bash",
                "state": {"status": "completed", "content": [{"type": "text", "text": "ok"}]}
            }]
        }))
        .unwrap()
    };

    // 201 tools: tool #1 (dropped past STEP_LIMIT=200) read `/a/chart.png`, tool #201 (kept) read
    // `/b/chart.png`. Short name `chart.png` must remain ambiguous; explicit `/b/chart.png` resolves.
    let mut rows = Vec::with_capacity(201);
    rows.push(read_img("m0", "call-0", 1, "/a/chart.png", PNG_A).into());
    for i in 0..199 {
        rows.push(noop(i).into());
    }
    rows.push(read_img("m200", "call-200", 201, "/b/chart.png", PNG_B).into());

    let mut state = init();
    let _lease = state.transcript_display.children.install(
        "child-201-ambig",
        history::Page {
            rows,
            older: None,
            newer: None,
            running: false,
            user_file_references: false,
        },
    );
    assert!(state.transcript_display.children.poll());
    let tool_state = state
        .transcript_display
        .children
        .verified_tool_state(None, "child-201-ambig");
    assert_eq!(tool_state.steps.len(), 200);
    assert_eq!(tool_state.dropped_images.len(), 1);
    assert!(!tool_state.older_pages);
    let plan = prepare(
        &state,
        "task-201",
        "![Short](chart.png)\n\n![Exact](/b/chart.png)",
        false,
        Conversation::Child {
            parent: None,
            id: "child-201-ambig",
        },
    );
    let fallback = plan.fallback_label();
    assert_eq!(
        fallback("chart.png", true).as_deref(),
        Some("chart.png"),
        "dropped older tool image must keep shared short name ambiguous"
    );
    assert_eq!(
        fallback("/b/chart.png", true),
        None,
        "kept newer exact path must still resolve"
    );

    // Same file reread in tool #201 after tool #1 was dropped still resolves uniquely.
    let mut reread_rows = Vec::with_capacity(201);
    reread_rows.push(read_img("r0", "call-r0", 1, "/a/chart.png", PNG_A).into());
    for i in 0..199 {
        reread_rows.push(noop(i).into());
    }
    reread_rows.push(read_img("r200", "call-r200", 201, "/a/chart.png", PNG_B).into());
    let _reread_lease = state.transcript_display.children.install(
        "child-201-reread",
        history::Page {
            rows: reread_rows,
            older: None,
            newer: None,
            running: false,
            user_file_references: false,
        },
    );
    assert!(state.transcript_display.children.poll());
    let reread_plan = prepare(
        &state,
        "task-201-reread",
        "![Short](chart.png)",
        false,
        Conversation::Child {
            parent: None,
            id: "child-201-reread",
        },
    );
    assert_eq!(reread_plan.fallback_label()("chart.png", true), None);
}

#[test]
fn incomplete_child_page_refuses_relative_match_while_resolving_exact_path() {
    let read_b = history::decode_message(&json!({
        "id": "m2", "type": "assistant", "time": {"completed": 2},
        "content": [{
            "type": "tool", "id": "call-b", "name": "read",
            "state": {
                "status": "completed",
                "input": {"filePath": "/b/chart.png"},
                "content": [{"type": "file", "name": "chart.png", "mime": "image/png", "uri": format!("data:image/png;base64,{PNG_B}")}]
            }
        }]
    }))
    .unwrap();
    let mut state = init();
    let _lease = state.transcript_display.children.install(
        "child-paged",
        history::Page {
            rows: vec![read_b.into()],
            older: Some("cursor-older".into()),
            newer: None,
            running: false,
            user_file_references: false,
        },
    );
    assert!(state.transcript_display.children.poll());
    let plan = prepare(
        &state,
        "task-paged",
        "![Short](chart.png)\n\n![Exact](/b/chart.png)",
        false,
        Conversation::Child {
            parent: None,
            id: "child-paged",
        },
    );
    let fallback = plan.fallback_label();
    assert_eq!(
        fallback("chart.png", true).as_deref(),
        Some("chart.png"),
        "incomplete child history with older pages must refuse short relative name"
    );
    assert_eq!(
        fallback("/b/chart.png", true),
        None,
        "exact absolute path on latest child page still resolves"
    );
}

#[test]
fn incomplete_root_history_refuses_relative_match_while_resolving_exact_path() {
    let read_b = history::decode_message(&json!({
        "id": "m2", "type": "assistant", "time": {"completed": 2},
        "content": [{
            "type": "tool", "id": "call-b", "name": "read",
            "state": {
                "status": "completed",
                "input": {"filePath": "/b/chart.png"},
                "content": [{"type": "file", "name": "chart.png", "mime": "image/png", "uri": format!("data:image/png;base64,{PNG_B}")}]
            }
        }]
    }))
    .unwrap();
    let mut state = init();
    state.messages = vec![read_b.into()];
    state.can_older = true;
    let plan = prepare(
        &state,
        "root-paged",
        "![Short](chart.png)\n\n![Exact](/b/chart.png)",
        false,
        Conversation::Root,
    );
    let fallback = plan.fallback_label();
    assert_eq!(
        fallback("chart.png", true).as_deref(),
        Some("chart.png"),
        "root conversation with unloaded older pages must refuse short relative name"
    );
    assert_eq!(
        fallback("/b/chart.png", true),
        None,
        "exact absolute path on loaded root page still resolves"
    );
    state.can_older = false;
    state.history_detached = true;
    let detached_plan = prepare(
        &state,
        "root-detached",
        "![Short](chart.png)\n\n![Exact](/b/chart.png)",
        false,
        Conversation::Root,
    );
    assert_eq!(
        detached_plan.fallback_label()("chart.png", true).as_deref(),
        Some("chart.png"),
        "detached root window with unloaded newer pages must refuse short relative name"
    );
}
