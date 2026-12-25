use super::*;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn prose_reuses_completed_tool_image_when_collapsed_and_keeps_alt_text_otherwise() {
    let tool_msg = history::decode_message(&json!({
        "id":"m1","type":"assistant","time":{"completed":1},
        "content":[
            {"id":"read-chart","type":"tool","name":"read","state":{
                "status":"completed",
                "input":{"filePath":r"C:\Work\Out\Chart.png"},
                "content":[{"type":"file","mime":"image/png","uri":format!("data:image/png;base64,{PNG_A}")}]
            }},
            {"id":"read-dup-a","type":"tool","name":"read","state":{
                "status":"completed",
                "input":{"filePath":"/tmp/a/dup.png"},
                "content":[{"type":"file","mime":"image/png","uri":format!("data:image/png;base64,{PNG_A}")}]
            }},
            {"id":"read-dup-b","type":"tool","name":"read","state":{
                "status":"completed",
                "input":{"filePath":"/tmp/b/dup.png"},
                "content":[{"type":"file","mime":"image/png","uri":format!("data:image/png;base64,{PNG_B}")}]
            }},
            {"id":"read-bad","type":"tool","name":"read","state":{
                "status":"completed",
                "input":{"filePath":"/tmp/bad.png"},
                "content":[{"type":"file","mime":"image/png","uri":"data:image/png;base64,PGh0bWw+"}]
            }}
        ]
    }))
    .unwrap();
    let prose_msg = history::decode_message(&json!({
        "id":"m2","type":"assistant","time":{"completed":2},
        "content":[{
            "type":"text",
            "text":"![Sales chart](c:/work/out/chart.png)\n\n![Missing diagram](missing.png)\n\n![Ambiguous icon](dup.png)\n\n![Broken tool image](/tmp/bad.png)"
        }]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![tool_msg.into(), prose_msg.into()];
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 900.0),
        Env::new(false, 1.0),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        rt.update(|s, tx| {
            if crate::chat::events::poll_chat(s, 4) {
                tx.instant();
            }
        });
        rt.frame(1.0 / 60.0);
        let tree = rt.accessibility_json().to_string();
        if tree.contains("\"role\":\"image\"") && tree.contains("Sales chart") {
            // Exactly one rendered image (the matched chart), even though the tool card is collapsed.
            assert_eq!(tree.matches("\"role\":\"image\"").count(), 1, "{tree}");
            // Unmatched, ambiguous, and unavailable tool images keep plain alt text without role="image".
            assert!(tree.contains("Missing diagram"), "{tree}");
            assert!(tree.contains("Ambiguous icon"), "{tree}");
            assert!(tree.contains("Broken tool image"), "{tree}");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{tree}");
        std::thread::yield_now();
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn memoized_large_prose_invalidates_when_matched_local_image_loads() {
    let tool_msg = history::decode_message(&json!({
        "id":"m1","type":"assistant","time":{"completed":1},
        "content":[{
            "id":"read-big","type":"tool","name":"read","state":{
                "status":"completed",
                "input":{"filePath":"/tmp/large/plot.png"},
                "content":[{"type":"file","mime":"image/png","uri":format!("data:image/png;base64,{PNG_A}")}]
            }
        }]
    }))
    .unwrap();
    let padding = "x".repeat(crate::chat::document::TOOL_LIMIT + 512);
    let prose_msg = history::decode_message(&json!({
        "id":"m2","type":"assistant","time":{"completed":2},
        "content":[{
            "type":"text",
            "text":format!("![Memoized chart](plot.png)\n\n{padding}")
        }]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![tool_msg.into(), prose_msg.into()];
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 900.0),
        Env::new(false, 1.0),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        rt.update(|s, tx| {
            if crate::chat::events::poll_chat(s, 4) {
                tx.instant();
            }
        });
        rt.frame(1.0 / 60.0);
        let tree = rt.accessibility_json().to_string();
        if tree.contains("\"role\":\"image\"") && tree.contains("Memoized chart") {
            assert_eq!(tree.matches("\"role\":\"image\"").count(), 1, "{tree}");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{tree}");
        std::thread::yield_now();
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn empty_alt_loads_per_image_while_heading_and_offscreen_images_do_not_queue() {
    let tool_msg = history::decode_message(&json!({
        "id":"m1","type":"assistant","time":{"completed":1},
        "content":[
            {"id":"read-empty","type":"tool","name":"read","state":{
                "status":"completed",
                "input":{"filePath":"/tmp/empty-alt.png"},
                "content":[{"type":"file","mime":"image/png","uri":format!("data:image/png;base64,{PNG_A}")}]
            }},
            {"id":"read-head","type":"tool","name":"read","state":{
                "status":"completed",
                "input":{"filePath":"/tmp/head.png"},
                "content":[{"type":"file","mime":"image/png","uri":format!("data:image/png;base64,{PNG_B}")}]
            }},
            {"id":"read-far","type":"tool","name":"read","state":{
                "status":"completed",
                "input":{"filePath":"/tmp/far.png"},
                "content":[{"type":"file","mime":"image/png","uri":format!("data:image/png;base64,{PNG_B}")}]
            }}
        ]
    }))
    .unwrap();
    let empty_alt_msg = history::decode_message(&json!({
        "id":"m2","type":"assistant","time":{"completed":2},
        "content":[{"type":"text","text":"![](empty-alt.png)"}]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![tool_msg.clone().into(), empty_alt_msg.into()];
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (800.0, 600.0),
        Env::new(false, 1.0),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        rt.update(|s, tx| {
            if crate::chat::events::poll_chat(s, 4) {
                tx.instant();
            }
        });
        rt.frame(1.0 / 60.0);
        let tree = rt.accessibility_json().to_string();
        if tree.contains("\"role\":\"image\"") {
            assert_eq!(tree.matches("\"role\":\"image\"").count(), 1, "{tree}");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{tree}");
        std::thread::yield_now();
    }

    let spacer = "line\n\n".repeat(120);
    let prose_msg = history::decode_message(&json!({
        "id":"m3","type":"assistant","time":{"completed":3},
        "content":[{"type":"text","text":format!("## ![Heading plot](head.png)\n\n{spacer}![Far plot](far.png)")}]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![tool_msg.into(), prose_msg.into()];
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (800.0, 320.0),
        Env::new(false, 1.0),
    );
    for _ in 0..8 {
        rt.update(|s, tx| {
            if crate::chat::events::poll_chat(s, 4) {
                tx.instant();
            }
        });
        rt.frame(1.0 / 60.0);
    }
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Heading plot"), "{tree}");
    assert_eq!(tree.matches("\"role\":\"image\"").count(), 0, "{tree}");
    rt.update(|s, _| {
        assert!(
            !matches!(
                s.transcript_display
                    .pictures
                    .local_slot(
                        "fragment-m3:0-local-image-0",
                        &PictureSource::Inline(PNG_B.into()),
                        "image/png",
                    )
                    .3,
                LocalImageState::Ready(_)
            ),
            "offscreen or non-liftable image should not be decoded"
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn url_shaped_alt_text_on_fallback_renders_without_link_and_matches_search() {
    let prose_msg = history::decode_message(&json!({
        "id":"m1","type":"assistant","time":{"completed":1},
        "content":[{"type":"text","text":"See ![https://example.test/secret.png](missing.png) and ![](empty-name.png)"}]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![prose_msg.into()];
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (800.0, 400.0),
        Env::new(false, 1.0),
    );
    rt.frame(1.0 / 60.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("https://example.test/secret.png"), "{tree}");
    assert!(tree.contains("empty-name.png"), "{tree}");
    assert_eq!(tree.matches("\"role\":\"link\"").count(), 0, "{tree}");
    assert_eq!(tree.matches("\"role\":\"image\"").count(), 0, "{tree}");
    rt.update(|s, _| {
        let terms = vec!["empty-name.png".into()];
        let query = rune_theme_codenomad::timeline::search::Query {
            terms: &terms,
            ranked: false,
            active: true,
            claimed: None,
        };
        assert!(super::super::super::bounded_prose_matches(
            s,
            "fragment-m1:0",
            "See ![https://example.test/secret.png](missing.png) and ![](empty-name.png)",
            super::super::super::PROSE_LIMIT,
            Conversation::Root,
            query,
        ));
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn nested_images_flatten_local_and_remote_inner_destinations() {
    let nested_tool = history::decode_message(&json!({
        "id":"m3","type":"assistant","time":{"completed":3},
        "content":[{
            "type":"tool","id":"call-nested","name":"read",
            "state":{
                "status":"completed",
                "input":{"filePath":"/tmp/nested.png"},
                "content":[{"type":"file","filename":"/tmp/nested.png","mime":"image/png","uri":format!("data:image/png;base64,{PNG_A}")}]
            }
        }]
    }))
    .unwrap();
    for text in [
        "![before ![inner](/tmp/nested.png) after](/tmp/nested.png)",
        "![before ![inner](https://example.test/i.png) after](/tmp/nested.png)",
    ] {
        let nested_prose = history::decode_message(&json!({
            "id":"m4","type":"assistant","time":{"completed":4},
            "content":[{"type":"text","text":text}]
        }))
        .unwrap();
        let mut nested_state = init();
        nested_state.phase = Phase::Ready;
        nested_state.messages = vec![nested_tool.clone().into(), nested_prose.into()];
        let mut nested_rt = Runtime::new(
            nested_state,
            |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
            (800.0, 400.0),
            Env::new(false, 1.0),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            nested_rt.update(|s, tx| {
                if crate::chat::events::poll_chat(s, 4) {
                    tx.instant();
                }
            });
            nested_rt.frame(1.0 / 60.0);
            let tree = nested_rt.accessibility_json().to_string();
            if tree.matches("\"role\":\"image\"").count() == 1 {
                assert!(tree.contains("before inner after"), "{text}: {tree}");
                break;
            }
            assert!(std::time::Instant::now() < deadline, "{text}: {tree}");
            std::thread::yield_now();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn rendered_local_image_in_task_prompt_stays_visible_with_hidden_inputs() {
    use rune::{Env, Runtime};

    let read_msg = history::decode_message(&json!({
        "id": "m1", "type": "assistant", "time": {"completed": 1},
        "content": [{
            "type": "tool", "id": "call-read", "name": "read",
            "state": {
                "status": "completed",
                "input": {"filePath": "/tmp/chart.png"},
                "content": [{"type": "file", "name": "chart.png", "mime": "image/png", "uri": format!("data:image/png;base64,{PNG_A}")}]
            }
        }]
    }))
    .unwrap();
    let mut state = init();
    state.messages = vec![read_msg.into()];
    let mut rt = Runtime::new(
        state,
        |s, _| {
            crate::strings::with_locale("en", || {
                super::super::super::prose_pane_search(
                    s,
                    "m2",
                    "task-card",
                    "task-card-task-prompt".into(),
                    "![Plan](chart.png)",
                    false,
                    4096,
                    Conversation::Root,
                    None,
                )
            })
        },
        (800.0, 400.0),
        Env::new(false, 1.0),
    );
    rt.frame(1.0 / 60.0);
    // Decode the inline PNG so `slot.image` becomes `Some(image)` (`ImageSearch::Hidden`).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let mut ready = false;
        rt.update(|s, tx| {
            if crate::chat::events::poll_chat(s, 4) {
                tx.instant();
            }
            let plan = prepare(
                s,
                "task-card-task-prompt",
                "![Plan](chart.png)",
                false,
                Conversation::Root,
            );
            ready = plan
                .stamp
                .iter()
                .any(|(_, _, stamp)| matches!(stamp, SlotStamp::Ready(_)));
        });
        rt.frame(1.0 / 60.0);
        if ready {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "local image did not decode"
        );
        std::thread::yield_now();
    }
    rt.update(|s, _| {
        let plan = prepare(
            s,
            "task-card-task-prompt",
            "![Plan](chart.png)",
            false,
            Conversation::Root,
        );
        assert!(
            plan.stamp
                .iter()
                .any(|(_, _, stamp)| matches!(stamp, SlotStamp::Ready(_))),
            "local image must be decoded and rendered as pixels"
        );
        let terms = vec!["Plan".into()];
        let query = rune_theme_codenomad::timeline::search::Query {
            terms: &terms,
            ranked: false,
            active: true,
            claimed: None,
        };
        assert!(
            super::super::super::bounded_prose_matches_for(
                s,
                "task-card",
                "task-card-task-prompt",
                "![Plan](chart.png)",
                4096,
                Conversation::Root,
                query,
            ),
            "decoded local image alt must stay visible for hidden-input probing"
        );
        assert!(
            !super::super::super::bounded_prose_highlights_for(
                s,
                "task-card",
                "task-card-task-prompt",
                "![Plan](chart.png)",
                4096,
                Conversation::Root,
                query,
            ),
            "decoded local image alt must not steal active highlight from paintable output"
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn decoded_empty_alt_local_image_keeps_filename_accessible_label() {
    let read_msg = history::decode_message(&json!({
        "id": "m1", "type": "assistant", "time": {"completed": 1},
        "content": [{
            "type": "tool", "id": "call-read", "name": "read",
            "state": {
                "status": "completed",
                "input": {"filePath": "/tmp/chart.png"},
                "content": [{"type": "file", "name": "chart.png", "mime": "image/png", "uri": format!("data:image/png;base64,{PNG_A}")}]
            }
        }]
    }))
    .unwrap();
    let mut state = init();
    state.messages = vec![read_msg.into()];
    let mut rt = Runtime::new(
        state,
        |s, _| {
            crate::strings::with_locale("en", || {
                super::super::super::prose(
                    s,
                    "m2",
                    "frag-empty-alt".into(),
                    "![](/tmp/chart.png)",
                    false,
                )
            })
        },
        (800.0, 400.0),
        Env::new(false, 1.0),
    );
    rt.frame(1.0 / 60.0);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let mut ready = false;
        rt.update(|s, tx| {
            if crate::chat::events::poll_chat(s, 4) {
                tx.instant();
            }
            let plan = prepare(
                s,
                "frag-empty-alt",
                "![](/tmp/chart.png)",
                false,
                Conversation::Root,
            );
            ready = plan
                .stamp
                .iter()
                .any(|(_, _, stamp)| matches!(stamp, SlotStamp::Ready(_)));
        });
        rt.frame(1.0 / 60.0);
        if ready {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "empty-alt local image did not decode"
        );
        std::thread::yield_now();
    }
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("\"role\":\"image\"") && tree.contains("chart.png"),
        "decoded empty-alt local image must keep filename as accessible label: {tree}"
    );
    assert!(
        !tree.contains("Image preview"),
        "decoded empty-alt local image must not fall back to generic English label: {tree}"
    );
    rt.update(|s, _| {
        let terms = vec!["chart.png".into()];
        let query = rune_theme_codenomad::timeline::search::Query {
            terms: &terms,
            ranked: false,
            active: true,
            claimed: None,
        };
        assert!(
            super::super::super::bounded_prose_matches_for(
                s,
                "task-card",
                "frag-empty-alt",
                "![](/tmp/chart.png)",
                4096,
                Conversation::Root,
                query,
            ),
            "decoded empty-alt local image must remain findable by its accessible filename label"
        );
        assert!(
            !super::super::super::bounded_prose_highlights_for(
                s,
                "task-card",
                "frag-empty-alt",
                "![](/tmp/chart.png)",
                4096,
                Conversation::Root,
                query,
            ),
            "decoded empty-alt local image must not claim active search highlight"
        );
    });
}
