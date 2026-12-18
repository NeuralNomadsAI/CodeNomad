use super::*;

#[test]
fn reread_same_http_url_in_new_tool_call_uses_distinct_cache_key() {
    let url = "https://example.test/chart.png";
    let call_1 = history::decode_message(&json!({
        "id": "m1", "type": "assistant", "time": {"completed": 1},
        "content": [{
            "type": "tool", "id": "call-1", "name": "read",
            "state": {
                "status": "completed",
                "input": {"filePath": "/tmp/chart.png"},
                "content": [{"type": "file", "name": "chart.png", "mime": "image/png", "uri": url}]
            }
        }]
    }))
    .unwrap();
    let call_2 = history::decode_message(&json!({
        "id": "m2", "type": "assistant", "time": {"completed": 2},
        "content": [{
            "type": "tool", "id": "call-2", "name": "read",
            "state": {
                "status": "completed",
                "input": {"filePath": "/tmp/chart.png"},
                "content": [{"type": "file", "name": "chart.png", "mime": "image/png", "uri": url}]
            }
        }]
    }))
    .unwrap();
    let mut state = init();
    state.messages = vec![call_1.clone().into()];
    let plan_1 = prepare(
        &state,
        "frag",
        "![Chart](/tmp/chart.png)",
        false,
        Conversation::Root,
    );
    let key_1 = plan_1.stamp[0].1.clone();
    state.messages = vec![call_1.into(), call_2.into()];
    let plan_2 = prepare(
        &state,
        "frag",
        "![Chart](/tmp/chart.png)",
        false,
        Conversation::Root,
    );
    let key_2 = plan_2.stamp[0].1.clone();
    assert_ne!(
        key_1, key_2,
        "rereading the same HTTP URL in a newer tool call must bust the previous call's cache slot"
    );
}

#[test]
fn prepare_caches_lifted_images_and_session_candidates_and_invalidates_on_changes() {
    let stats = |s: &State| s.transcript_display.local_images_cache.borrow().stats();
    let tool_1 = history::decode_message(&json!({
        "id": "m1", "type": "assistant", "time": {"completed": 1},
        "content": [{
            "type": "tool", "id": "call-1", "name": "read",
            "state": {
                "status": "completed",
                "input": {"filePath": "/tmp/chart.png"},
                "content": [{"type": "file", "name": "chart.png", "mime": "image/png", "uri": format!("data:image/png;base64,{PNG_A}")}]
            }
        }]
    }))
    .unwrap();
    let tool_2 = history::decode_message(&json!({
        "id": "m2", "type": "assistant", "time": {"completed": 2},
        "content": [{
            "type": "tool", "id": "call-2", "name": "read",
            "state": {
                "status": "completed",
                "input": {"filePath": "/tmp/chart2.png"},
                "content": [{"type": "file", "name": "chart2.png", "mime": "image/png", "uri": format!("data:image/png;base64,{PNG_B}")}]
            }
        }]
    }))
    .unwrap();
    let mut state = init();
    state.messages = vec![tool_1.clone().into()];
    let source = "Look at this:\n\n![Chart](/tmp/chart.png)";

    // First frame parses once and scans session candidates once.
    let plan_1 = prepare(&state, "frag-a", source, false, Conversation::Root);
    assert_eq!(plan_1.stamp.len(), 1);
    assert_eq!(stats(&state), (1, 1, 0));

    // Repeated frames on unchanged text & revision hit both caches (0 parses, 0 scans).
    for _ in 0..5 {
        let plan = prepare(&state, "frag-a", source, false, Conversation::Root);
        assert_eq!(plan.stamp.len(), 1);
    }
    assert_eq!(stats(&state), (1, 1, 0));

    // Group-neutral text streaming deltas keep session_candidates warm while skipping scans.
    state.revision += 1;
    state.transcript_display.note_group_neutral_delta();
    let _ = prepare(&state, "frag-a", source, false, Conversation::Root);
    assert_eq!(stats(&state), (1, 1, 0));

    // Text change invalidates lifted-image parse without rescanning unchanged session candidates.
    let updated_source = "Look at both:\n\n![Chart](/tmp/chart.png)\n\n![Two](/tmp/chart2.png)";
    let plan_before_tool2 = prepare(&state, "frag-a", updated_source, false, Conversation::Root);
    assert_eq!(plan_before_tool2.stamp.len(), 1);
    assert_eq!(stats(&state), (2, 1, 0));

    // Tool update / new message invalidates session_candidates cache and resolves the second image.
    state.messages = vec![tool_1.into(), tool_2.into()];
    state.revision += 1;
    let plan_after_tool2 = prepare(&state, "frag-a", updated_source, false, Conversation::Root);
    assert_eq!(plan_after_tool2.stamp.len(), 2);
    assert_eq!(stats(&state), (2, 2, 0));

    // Subsequent frame hits both caches again.
    let _ = prepare(&state, "frag-a", updated_source, false, Conversation::Root);
    assert_eq!(stats(&state), (2, 2, 0));

    // Truncated flag change invalidates the lifted-image parse key cleanly.
    let _ = prepare(&state, "frag-a", updated_source, true, Conversation::Root);
    assert_eq!(stats(&state), (3, 2, 0));

    // Prose without "![" bypasses both caches completely.
    let empty = prepare(
        &state,
        "frag-plain",
        "plain prose without images",
        false,
        Conversation::Root,
    );
    assert!(empty.stamp.is_empty());
    assert_eq!(stats(&state), (3, 2, 0));
}

#[test]
fn skipped_in_place_tool_completion_invalidates_session_candidates_cache() {
    let stats = |s: &State| s.transcript_display.local_images_cache.borrow().stats();
    let completed_msg = history::decode_message(&json!({
        "id": "m1",
        "type": "assistant",
        "content": [
            {
                "type": "tool",
                "id": "call-1",
                "name": "read",
                "state": {
                    "status": "completed",
                    "input": {"filePath": "/tmp/chart.png"},
                    "content": [{"type": "file", "name": "chart.png", "mime": "image/png", "uri": format!("data:image/png;base64,{PNG_A}")}]
                }
            },
            {
                "type": "tool",
                "id": "call-2",
                "name": "read",
                "state": {
                    "status": "completed",
                    "input": {"filePath": "/tmp/chart2.png"},
                    "content": [{"type": "file", "name": "chart2.png", "mime": "image/png", "uri": format!("data:image/png;base64,{PNG_B}")}]
                }
            }
        ]
    }))
    .unwrap();
    // Simulate live streaming where running tools already hold pictures before completing.
    let mut running_msg = completed_msg.clone();
    for part in &mut running_msg.parts {
        if let Part::Tool(tool) = part {
            let mut running = (**tool).clone();
            running.status = "running".into();
            running.ended = None;
            assert!(!running.pictures.is_empty());
            *tool = Arc::new(running);
        }
    }
    let complete_clone = |index: usize, ended: u64| {
        let Part::Tool(tool) = &completed_msg.parts[index] else {
            panic!("expected tool part at {index}");
        };
        let mut updated = (**tool).clone();
        updated.ended = Some(ended);
        Arc::new(updated)
    };

    let mut state = init();
    crate::settings::fixture_transcript(
        &mut state,
        json!({"toolCallExpansionDefaults": {"tools": {"read": "hidden"}}}),
    );
    state.messages = vec![running_msg.into()];
    let (tx, rx) = codenomad_client::bounded(8);
    state.incoming = Some(rx);

    // Running read tool is ignored, caching empty session candidates.
    let before = prepare(
        &state,
        "frag-a",
        "![Chart](/tmp/chart.png)",
        false,
        Conversation::Root,
    );
    assert!(before.stamp.is_empty());
    assert_eq!(stats(&state), (1, 1, 0));

    // In-place completion while tool row is hidden takes the Step::Skip path (revision unchanged).
    let rev_before = state.revision;
    let completed_1 = complete_clone(0, 2);
    tx.try_send(crate::transport::Event::Tool("m1".into(), completed_1))
        .unwrap();
    assert!(
        !crate::chat::events::poll_chat(&mut state, 8),
        "hidden tool completion must take the Step::Skip path"
    );
    assert_eq!(state.revision, rev_before);

    // Group-neutral streaming deltas keep groups_revision unchanged, yet prepare() must rescan.
    state.revision += 1;
    state.transcript_display.note_group_neutral_delta();
    let after = prepare(
        &state,
        "frag-a",
        "![Chart](/tmp/chart.png)",
        false,
        Conversation::Root,
    );
    assert_eq!(
        after.stamp.len(),
        1,
        "completed local image must resolve after Step::Skip in-place tool update"
    );
    assert_eq!(stats(&state), (1, 2, 0));

    // Tool completion drained via poll_hidden_chat (visible = false -> Step::Skip) also invalidates.
    let rev_hidden = state.revision;
    let completed_2 = complete_clone(1, 3);
    tx.try_send(crate::transport::Event::Tool("m1".into(), completed_2))
        .unwrap();
    let (hidden_changed, _) = crate::chat::events::poll_hidden_chat(&mut state, 8, false);
    assert!(!hidden_changed);
    assert_eq!(state.revision, rev_hidden);

    let after_hidden = prepare(
        &state,
        "frag-b",
        "![Two](/tmp/chart2.png)",
        false,
        Conversation::Root,
    );
    assert_eq!(
        after_hidden.stamp.len(),
        1,
        "completed local image must resolve after hidden-chat Step::Skip tool update"
    );
    assert_eq!(stats(&state), (2, 3, 0));
}

#[test]
fn child_candidates_cache_invalidates_on_snapshot_reload_and_replacement() {
    let stats = |s: &State| s.transcript_display.local_images_cache.borrow().stats();
    let cached_children = |s: &State| {
        s.transcript_display
            .local_images_cache
            .borrow()
            .cached_child_count()
    };
    let make_page = |status: &str, path: &str, png: &str| {
        history::decode(json!({
            "status": "window",
            "latest": true,
            "messages": [{
                "id": "cm1",
                "type": "assistant",
                "time": {"completed": 2},
                "content": [{
                    "type": "tool",
                    "id": "call-c",
                    "name": "read",
                    "state": {
                        "status": status,
                        "input": {"filePath": path},
                        "content": [{
                            "type": "file",
                            "filename": path,
                            "mime": "image/png",
                            "uri": format!("data:image/png;base64,{png}")
                        }]
                    }
                }]
            }]
        }))
        .unwrap()
    };

    let mut state = init();
    state.phase = Phase::Ready;
    let child_conv = Conversation::Child {
        parent: None,
        id: "c1",
    };

    // Initial running snapshot caches empty candidates under generation 1.
    let _lease_1 = state
        .transcript_display
        .children
        .install("c1", make_page("running", "/tmp/chart.png", PNG_A));
    assert!(state.transcript_display.children.poll());

    let plan_1 = prepare(
        &state,
        "child-doc",
        "![Chart](/tmp/chart.png)",
        false,
        child_conv,
    );
    assert!(plan_1.stamp.is_empty());
    assert_eq!(stats(&state), (1, 0, 1));
    assert_eq!(cached_children(&state), 1);

    // Repeated prepare on unchanged generation hits the cache.
    let _ = prepare(
        &state,
        "child-doc",
        "![Chart](/tmp/chart.png)",
        false,
        child_conv,
    );
    assert_eq!(stats(&state), (1, 0, 1));

    // Reloading c1 with a completed snapshot (same step count) bumps generation and evicts prior entry.
    let _lease_2 = state
        .transcript_display
        .children
        .install("c1", make_page("completed", "/tmp/chart.png", PNG_A));
    assert!(state.transcript_display.children.poll());

    let plan_2 = prepare(
        &state,
        "child-doc",
        "![Chart](/tmp/chart.png)",
        false,
        child_conv,
    );
    assert_eq!(
        plan_2.stamp.len(),
        1,
        "reloaded child snapshot must not reuse stale empty candidates"
    );
    assert_eq!(stats(&state), (1, 0, 2));
    assert_eq!(cached_children(&state), 1);

    // Clearing children and reinstalling with a different image of identical length never collides.
    state.transcript_display.children.clear();
    let _lease_3 = state
        .transcript_display
        .children
        .install("c1", make_page("completed", "/tmp/other.png", PNG_B));
    assert!(state.transcript_display.children.poll());

    let both = "![Chart](/tmp/chart.png)\n\n![Other](/tmp/other.png)";
    let plan_3 = prepare(&state, "child-doc", both, false, child_conv);
    let fb = plan_3.fallback_label();
    assert_eq!(fb("/tmp/chart.png", true).as_deref(), Some("chart.png"));
    assert_eq!(fb("/tmp/other.png", true), None);
    assert_eq!(plan_3.stamp.len(), 1);
    assert_eq!(stats(&state), (2, 0, 3));
    assert_eq!(cached_children(&state), 1);

    // Clearing without reinstalling drops verified state (generation 0) and evicts cached child.
    state.transcript_display.children.clear();
    let plan_4 = prepare(&state, "child-doc", both, false, child_conv);
    assert!(plan_4.stamp.is_empty());
    assert_eq!(cached_children(&state), 0);
}
