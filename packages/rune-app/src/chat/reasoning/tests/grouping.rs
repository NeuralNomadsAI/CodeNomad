use super::super::*;
use super::settle;

#[test]
fn reasoning_group_uses_native_block_keys_and_reveals_its_parts() {
    use rune::{Env, Runtime};
    use serde_json::json;
    let row = crate::history::decode_message(&json!({
        "id":"step","type":"assistant","time":{"completed":4000},"content":[
            {"type":"reasoning","text":""},
            {"type":"reasoning","text":"First private thought","time":{"created":1000,"completed":2000}},
            {"type":"reasoning","text":"**Summary**\n\nSecond private thought","time":{"created":2000,"completed":4000}},
            {"type":"text","text":"Public reply"},
            {"type":"reasoning","text":"A separate reasoning run"}
        ]
    })).unwrap();
    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"showThinkingBlocks":true}));
    s.messages.push(row.into());
    s.phase = crate::Phase::Ready;
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 820.0),
        Env::new(false, 1.0),
    );
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("Thinking")
            && tree.contains("Summary")
            && tree.contains("2 steps")
            && tree.contains("3s")
    );
    assert!(!tree.contains("First private thought"));
    assert!(rt.find(&block_key("step", 3)).is_some());
    let key = block_key("step", 1);
    let (x, y) = rt.find(&format!("toggle-{key}")).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find(&block_key("step", 2)).is_some());
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("First private thought") && tree.contains("Second private thought"));
    assert!(tree.contains("Public reply"));
}

#[test]
fn reasoning_groups_merge_across_adjacent_messages_and_sum_duration() {
    use rune::{Env, Runtime};
    use serde_json::json;
    let first = crate::history::decode_message(&json!({
        "id":"step1","type":"assistant","time":{"completed":91_000},"content":[
            {"type":"reasoning","text":"**Initial**\n\nFirst step thought","time":{"created":1_000,"completed":91_000}}
        ]
    }))
    .unwrap();
    let second_live = crate::history::decode_message(&json!({
        "id":"step2","type":"assistant","content":[
            {"type":"reasoning","text":"**Final plan**\n\nSecond step thought","time":{"created":92_000}}
        ]
    }))
    .unwrap();
    let mut s = crate::init();
    // Reasoning still groups across messages even when tool grouping is disabled.
    crate::settings::fixture_transcript(
        &mut s,
        json!({"showThinkingBlocks":true,"toolGroupVisibility":"hidden"}),
    );
    s.messages = vec![first.into(), second_live.into()];
    s.phase = crate::Phase::Streaming;
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 820.0),
        Env::new(false, 1.0),
    );
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Thinking"));
    assert!(tree.contains("Final plan"));
    assert!(tree.contains("2 steps"));
    assert!(tree.contains("1m 30s"));
    assert!(!tree.contains("First step thought"));
    assert!(!tree.contains("Second step thought"));
    assert!(rt.find("toggle-reasoning-step1:0").is_some());
    assert!(rt.find("toggle-reasoning-step1:0-spinner").is_some());
    assert!(rt.find("toggle-reasoning-step2:0").is_none());

    // Settling the second step updates the shared header to the summed duration across both messages.
    rt.update(|s, _| {
        let second_done = crate::history::decode_message(&json!({
            "id":"step2","type":"assistant","time":{"completed":95_000},"content":[
                {"type":"reasoning","text":"**Final plan**\n\nSecond step thought","time":{"created":92_000,"completed":95_000}}
            ]
        }))
        .unwrap();
        s.messages[1] = second_done.into();
        s.revision += 1;
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Thinking"));
    assert!(tree.contains("1m 33s"));
    assert!(rt.find("toggle-reasoning-step1:0-spinner").is_none());
    assert!(tree.contains("Final plan"));
    assert!(tree.contains("2 steps"));

    // Expanding the first header reveals both messages' fragments under their native block keys.
    let (x, y) = rt.find("toggle-reasoning-step1:0").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("First step thought") && tree.contains("Second step thought"));
    assert!(rt.find(&block_key("step1", 0)).is_some());
    assert!(rt.find(&block_key("step2", 0)).is_some());
    assert!(rt.find("toggle-reasoning-step2:0").is_none());

    // Prepending an older page with a contiguous reasoning message keeps the group open under
    // the new head key, and clicking the new head collapses the whole group.
    rt.update(|s, _| {
        let older = crate::history::decode_message(&json!({
            "id":"step0","type":"assistant","time":{"completed":500},"content":[
                {"type":"reasoning","text":"Older thought","time":{"created":0,"completed":500}}
            ]
        }))
        .unwrap();
        s.messages.insert(0, older.into());
        s.revision += 1;
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Older thought") && tree.contains("Second step thought"));
    assert!(rt.find("toggle-reasoning-step0:0").is_some());
    let (x, y) = rt.find("toggle-reasoning-step0:0").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let tree = rt.accessibility_json().to_string();
    assert!(!tree.contains("Older thought") && !tree.contains("Second step thought"));

    // Duration rounding uses exact quotient/remainder and whitespace-only titles fall back.
    assert_eq!(extract_title("**   **\n\nBody"), None);
    crate::strings::with_locale("en", || {
        assert_eq!(
            crate::chat::tools::duration::caption(1_499, false).as_deref(),
            Some("1s")
        );
        assert_eq!(
            crate::chat::tools::duration::caption(1_500, false).as_deref(),
            Some("2s")
        );
        assert!(crate::chat::tools::duration::caption(u64::MAX, false).is_some());
    });
}

#[test]
fn hidden_tools_and_blank_fragments_are_transparent_for_reasoning_groups() {
    use rune::{Env, Runtime};
    use serde_json::json;
    let m1 = crate::history::decode_message(&json!({
        "id":"m1","type":"assistant","time":{"completed":2000},"content":[
            {"type":"reasoning","text":"Step one","time":{"created":1000,"completed":2000}},
            {"type":"tool","id":"r1","name":"read","state":{"status":"completed","input":{}}}
        ]
    }))
    .unwrap();
    let m2 = crate::history::decode_message(&json!({
        "id":"m2","type":"assistant","time":{"completed":5000},"content":[
            {"type":"text","text":"   "},
            {"type":"reasoning","text":""},
            {"type":"reasoning","text":"Step two","time":{"created":3000,"completed":5000}}
        ]
    }))
    .unwrap();
    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "showThinkingBlocks":true,
            "toolCallExpansionDefaults":{"tools":{"read":"hidden"}}
        }),
    );
    s.messages = vec![m1.into(), m2.into()];
    s.phase = crate::Phase::Ready;
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 820.0),
        Env::new(false, 1.0),
    );
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("Thoughts") && tree.contains("3s") && !tree.contains("\"Thought\""),
        "fallback multi-step reasoning group must omit redundant Thought prefix: {tree}"
    );
    assert!(tree.contains("2 steps"));
    assert!(rt.find("toggle-reasoning-m1:0").is_some());
    assert!(rt.find("toggle-reasoning-m2:1").is_none());

    // Making the intervening tool visible splits the reasoning group into two headers.
    rt.update(|s, _| {
        crate::settings::fixture_transcript(
            s,
            json!({
                "showThinkingBlocks":true,
                "toolCallExpansionDefaults":{"tools":{"read":"collapsed"}}
            }),
        );
        s.revision += 1;
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find("toggle-reasoning-m1:0").is_some());
    assert!(rt.find("toggle-reasoning-m2:1").is_some());

    // Hidden rows (hidden thinking, hidden system messages) stay transparent so adjacent tools
    // still group, matching Solid; visible non-empty reasoning splits them while blank reasoning
    // stays transparent.
    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"showThinkingBlocks":false}));
    let read_msg: crate::history::Row = crate::history::decode_message(&json!({
        "id":"t1","type":"assistant","time":{"completed":1},"content":[
            {"type":"tool","id":"a","name":"read","state":{"status":"completed","input":{}}}
        ]
    }))
    .unwrap()
    .into();
    let hidden_thought_msg: crate::history::Row = crate::history::decode_message(&json!({
        "id":"t2","type":"assistant","time":{"completed":2},"content":[
            {"type":"reasoning","text":"Hidden thought"}
        ]
    }))
    .unwrap()
    .into();
    let hidden_system_msg: crate::history::Row = crate::history::decode_message(&json!({
        "id":"t3","type":"system","content":[{"type":"text","text":"Hidden system"}]
    }))
    .unwrap()
    .into();
    let grep_msg: crate::history::Row = crate::history::decode_message(&json!({
        "id":"t4","type":"assistant","time":{"completed":3},"content":[
            {"type":"tool","id":"b","name":"grep","state":{"status":"completed","input":{}}}
        ]
    }))
    .unwrap()
    .into();
    let rows = vec![read_msg, hidden_thought_msg, hidden_system_msg, grep_msg];
    assert_eq!(
        crate::chat::anchors::collapsed_group_target(&s, &rows, 3, 0, 0),
        Some(("t1".into(), "group-tool-t1:1:a".into()))
    );
    crate::settings::fixture_transcript(&mut s, json!({"showThinkingBlocks":true}));
    assert!(crate::chat::anchors::collapsed_group_target(&s, &rows, 3, 0, 0).is_none());

    // Within a mixed message that stays visible because of its tools, non-empty reasoning still
    // splits adjacent exploration tools even when thinking is hidden (matching Solid), while a
    // blank reasoning fragment stays transparent.
    let mixed_hidden_thought: crate::history::Row = crate::history::decode_message(&json!({
        "id":"mixed","type":"assistant","time":{"completed":1},"content":[
            {"type":"tool","id":"a","name":"read","state":{"status":"completed","input":{}}},
            {"type":"reasoning","text":"Non-empty thought"},
            {"type":"tool","id":"b","name":"grep","state":{"status":"completed","input":{}}}
        ]
    }))
    .unwrap()
    .into();
    crate::settings::fixture_transcript(&mut s, json!({"showThinkingBlocks":false}));
    assert!(
        crate::chat::anchors::collapsed_group_target(
            &s,
            std::slice::from_ref(&mixed_hidden_thought),
            0,
            0,
            2,
        )
        .is_none()
    );
    crate::settings::fixture_transcript(&mut s, json!({"showThinkingBlocks":true}));
    let with_blank_thought: crate::history::Row = crate::history::decode_message(&json!({
        "id":"joined","type":"assistant","time":{"completed":1},"content":[
            {"type":"tool","id":"a","name":"read","state":{"status":"completed","input":{}}},
            {"type":"reasoning","text":"   "},
            {"type":"tool","id":"b","name":"grep","state":{"status":"completed","input":{}}}
        ]
    }))
    .unwrap()
    .into();
    assert_eq!(
        crate::chat::anchors::collapsed_group_target(
            &s,
            std::slice::from_ref(&with_blank_thought),
            0,
            0,
            2,
        ),
        Some(("joined".into(), "group-tool-joined:1:a".into()))
    );
}

#[test]
fn expanded_reasoning_group_renders_collapsible_subcards_with_own_title_and_duration() {
    use rune::{Env, Runtime};
    use serde_json::json;

    let m1 = crate::history::decode_message(&json!({
        "id":"m1","type":"assistant","time":{"completed":91_000},"content":[
            {"type":"reasoning","text":"**Inspecting state**\n\nFirst body details","time":{"created":1_000,"completed":91_000}}
        ]
    }))
    .unwrap();
    let m2 = crate::history::decode_message(&json!({
        "id":"m2","type":"assistant","time":{"completed":95_000},"content":[
            {"type":"reasoning","text":"**Checking edge**\n\nSecond body details","time":{"created":92_000,"completed":95_000}}
        ]
    }))
    .unwrap();
    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"showThinkingBlocks":true}));
    s.messages = vec![m1.into(), m2.into()];
    s.phase = crate::Phase::Ready;

    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 820.0),
        Env::new(false, 1.0),
    );
    settle(&mut rt);

    // Group starts collapsed: only the shared group header is shown.
    assert!(rt.find("toggle-reasoning-m1:0").is_some());
    assert!(rt.find("toggle-card-reasoning-m1:0").is_none());
    assert!(rt.find("toggle-card-reasoning-m2:0").is_none());

    // Expanding the group reveals both individual sub-cards expanded by default,
    // each with its own extracted title, own duration, and stripped body (without **Title**).
    let (x, y) = rt.find("toggle-reasoning-m1:0").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(rt.find("toggle-card-reasoning-m1:0").is_some());
    assert!(rt.find("toggle-card-reasoning-m2:0").is_some());
    assert_eq!(
        rt.elements()
            .iter()
            .filter(|el| el.text.as_deref() == Some("Thinking"))
            .count(),
        1
    );
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Inspecting state") && tree.contains("1m 30s"));
    assert!(tree.contains("Checking edge") && tree.contains("3s"));
    assert!(tree.contains("First body details") && tree.contains("Second body details"));
    assert!(!tree.contains("**Inspecting state**") && !tree.contains("**Checking edge**"));

    // Collapsing sub-card 1 hides only its own body while keeping its header and sub-card 2 open.
    let (x, y) = rt.find("toggle-card-reasoning-m1:0").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Inspecting state") && tree.contains("1m 30s"));
    assert!(!tree.contains("First body details"));
    assert!(tree.contains("Second body details"));

    // Re-expanding sub-card 1 restores its body, and sub-card 2 in the continuation message
    // can also be collapsed independently.
    let (x, y) = rt.find("toggle-card-reasoning-m1:0").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("First body details")
    );
    let (x, y) = rt.find("toggle-card-reasoning-m2:0").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("First body details"));
    assert!(tree.contains("Checking edge") && tree.contains("3s"));
    assert!(!tree.contains("Second body details"));
}
