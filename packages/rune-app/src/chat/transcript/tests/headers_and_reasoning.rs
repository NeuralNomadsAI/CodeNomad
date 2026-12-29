use super::super::*;
use rune::{Env, Runtime};
use serde_json::json;

#[test]
fn reasoning_only_assistant_renders_single_compact_line_without_speaker_header() {
    let mut s = crate::init();
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.record_message_created_if_absent("r-only", 1_764_408_720_000);
    backend.record_message_meta_if_absent(
        "r-only",
        codenomad_client::http::MessageAgentMeta {
            agent: Some("build".into()),
            provider_id: Some("claude-agent".into()),
            model_id: Some("fable-5-2".into()),
            variant: Some("high".into()),
        },
    );
    backend.record_message_meta_if_absent(
        "r-group",
        codenomad_client::http::MessageAgentMeta {
            agent: Some("build".into()),
            provider_id: Some("claude-agent".into()),
            model_id: Some("fable-5-2".into()),
            variant: Some("high".into()),
        },
    );
    let mut agent = crate::agent::Ui::new(crate::agent::start(backend.clone(), s.wake.clone()));
    agent.models = vec![codenomad_client::agent_api::Model {
        reference: json!({"providerID": "claude-agent", "id": "fable-5-2"}),
        label: "claude-agent · Fable 5.2".into(),
        included: true,
        limit: None,
    }];
    s.agent = Some(agent);
    s.transcript_display.messages.bind(backend);
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "showThinkingBlocks": true,
            "thinkingBlocksExpansion": "collapsed"
        }),
    );
    let single = crate::history::decode_message(&json!({
        "id": "r-only",
        "type": "assistant",
        "time": {"created": 1_764_408_720_000u64, "completed": 1_764_408_722_000u64},
        "content": [
            {"type": "reasoning", "text": "Checking parser invariants", "time": {"created": 1000, "completed": 3000}}
        ]
    }))
    .unwrap();
    let multi = crate::history::decode_message(&json!({
        "id": "r-group",
        "type": "assistant",
        "time": {"created": 1_764_408_730_000u64, "completed": 1_764_408_740_000u64},
        "content": [
            {"type": "reasoning", "text": "Step one", "time": {"created": 1000, "completed": 2000}},
            {"type": "reasoning", "text": "**Step two**\n\nDetails", "time": {"created": 2000, "completed": 5000}}
        ]
    }))
    .unwrap();
    let user_sep = crate::history::decode_message(&json!({
        "id": "u-sep",
        "type": "user",
        "text": "Next"
    }))
    .unwrap();
    s.messages = vec![single.into(), user_sep.into(), multi.into()];
    s.phase = crate::Phase::Ready;

    let mut rt = Runtime::new(
        s,
        |s, _| {
            crate::strings::with_locale("en", || {
                col()
                    .full_width()
                    .child(message(s, 0))
                    .child(message(s, 1))
                    .child(message(s, 2))
            })
        },
        (840.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.02);

    // Single reasoning-only message: inline agent/model meta, no speaker header actions above.
    assert!(rt.find("copy-message-r-only").is_none());
    assert!(rt.find("fork-message-r-only").is_none());
    let elements = rt.elements();
    let toggle = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("toggle-reasoning-r-only:0"))
        .expect("reasoning toggle");
    assert!(
        elements.iter().any(|el| {
            el.path.starts_with(&toggle.path)
                && el.text.as_deref() == Some("· Build • Fable 5.2 • high")
        }),
        "inline agent/model meta inside single reasoning line"
    );

    // Multi-step reasoning group: shows `· Build • Fable 5.2 • high` on group header, not on sub-cards.
    assert!(rt.find("copy-message-r-group").is_none());
    let group_toggle = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("toggle-reasoning-r-group:0"))
        .expect("reasoning group toggle");
    let header = elements
        .iter()
        .filter(|el| el.path.starts_with(&group_toggle.path))
        .filter_map(|el| el.text.as_deref())
        .collect::<Vec<_>>();
    assert_eq!(
        header,
        [
            "Thinking",
            "Step two",
            "· 4s",
            "· Build • Fable 5.2 • high",
            "· 2 steps"
        ]
    );
    let (gx, gy) = rt.find("toggle-reasoning-r-group:0").unwrap();
    rt.pointer_down(gx, gy);
    rt.pointer_up(gx, gy);
    rt.frame(0.02);
    let expanded_elements = rt.elements();
    let sub_toggle = expanded_elements
        .iter()
        .find(|el| el.key.as_deref() == Some("toggle-card-reasoning-r-group:0"))
        .expect("expanded reasoning sub-card toggle");
    assert!(
        !expanded_elements.iter().any(|el| {
            el.path.starts_with(&sub_toggle.path)
                && el
                    .text
                    .as_deref()
                    .is_some_and(|txt| txt.contains("Build • Fable 5.2 • high"))
        }),
        "expanded reasoning sub-cards must not repeat agent/model metadata"
    );
}

#[test]
fn fully_filtered_assistant_message_renders_no_orphan_header() {
    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "showThinkingBlocks": false,
            "toolCallExpansionDefaults": {
                "tools": { "read": "hidden", "bash": "hidden" }
            }
        }),
    );
    let user_msg = crate::history::decode_message(&json!({
        "id": "u1",
        "type": "user",
        "text": "Run checks"
    }))
    .unwrap();
    let hidden_tools = crate::history::decode_message(&json!({
        "id": "hidden-tools",
        "type": "assistant",
        "time": {"completed": 1000},
        "content": [
            {"type": "tool", "id": "t1", "name": "read", "state": {"status": "completed", "input": {"filePath": "a.rs"}}},
            {"type": "tool", "id": "t2", "name": "bash", "state": {"status": "completed", "input": {"command": "ls"}}}
        ]
    }))
    .unwrap();
    let hidden_reasoning = crate::history::decode_message(&json!({
        "id": "hidden-thought",
        "type": "assistant",
        "time": {"completed": 2000},
        "content": [
            {"type": "reasoning", "text": "Hidden private thought"}
        ]
    }))
    .unwrap();
    let visible_reply = crate::history::decode_message(&json!({
        "id": "visible-reply",
        "type": "assistant",
        "time": {"completed": 3000},
        "content": [
            {"type": "text", "text": "All checks passed."}
        ]
    }))
    .unwrap();
    s.messages = vec![
        user_msg.into(),
        hidden_tools.into(),
        hidden_reasoning.into(),
        visible_reply.into(),
    ];
    s.phase = crate::Phase::Ready;

    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 800.0),
        Env::new(true, 1.0),
    );
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }

    let elements = rt.elements();
    for hidden_id in ["hidden-tools", "hidden-thought"] {
        assert!(
            rt.find(&format!("copy-message-{hidden_id}")).is_none(),
            "hidden message {hidden_id} must not render header actions"
        );
        let row = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(hidden_id))
            .expect("virtual row placeholder");
        let prefix = format!("{}/", row.path);
        assert!(
            !elements.iter().any(|el| el.path.starts_with(&prefix)),
            "100% filtered message {hidden_id} must have zero rendered child nodes"
        );
    }
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Run checks"));
    assert!(tree.contains("All checks passed."));
    assert!(!tree.contains("Hidden private thought"));
}

#[test]
fn message_header_focused_recognizes_speak_and_menu_trigger_keys() {
    assert_eq!(
        super::super::super::actions::message_header_focus_owner("copy-message-m1"),
        Some("m1")
    );
    assert_eq!(
        super::super::super::actions::message_header_focus_owner("speak-message-m1"),
        Some("m1")
    );
    assert_eq!(
        super::super::super::actions::message_header_focus_owner("message-actions-m1"),
        Some("m1")
    );
    assert_eq!(
        super::super::super::actions::message_header_focus_owner("message-actions-m1:trigger"),
        Some("m1")
    );
    assert_eq!(
        super::super::super::actions::message_header_focus_owner("unrelated-m1"),
        None
    );

    let mut rt = Runtime::new(
        crate::init(),
        |s, _| {
            use rune_theme_codenomad::action_menu::{MenuTrigger, trigger_view};

            let speak = transcript::speak_action::<State>("Speak", false, false, false, |_, _| {});
            let more = trigger_view::<State>(
                MenuTrigger::compact("More"),
                false,
                "message-actions-m1:trigger",
                "message-actions-m1:menu",
                None,
                None,
                |_, _, _| false,
            );
            transcript::message_header(
                false,
                "Assistant",
                None,
                vec![speak.key("speak-message-m1"), more],
                message_header_focused(s, "m1"),
            )
        },
        (320.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.poll = Some(crate::poll);
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!message_header_focused(&rt.state, "m1"));

    let rev_before = rt.state.revision;
    rt.update(|_, tx| tx.focus("speak-message-m1", true));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(message_header_focused(&rt.state, "m1"));
    assert!(!message_header_focused(&rt.state, "m2"));
    assert!(
        rt.state.revision > rev_before,
        "focusing speak-message-m1 must bump revision to reveal header actions"
    );

    rt.update(|_, tx| rune_theme_codenomad::layout::clear_focus(tx));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!message_header_focused(&rt.state, "m1"));

    let rev_before_trigger = rt.state.revision;
    rt.update(|_, tx| tx.focus("message-actions-m1:trigger", true));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(message_header_focused(&rt.state, "m1"));
    assert!(!message_header_focused(&rt.state, "m2"));
    assert!(
        rt.state.revision > rev_before_trigger,
        "focusing message-actions-m1:trigger must bump revision to reveal header actions"
    );
}

#[test]
fn split_assistant_content_renders_headers_on_every_segment_and_hidden_controls_keep_groups() {
    let split = crate::history::decode_message(&json!({
        "id": "m-split",
        "type": "assistant",
        "time": {"created": 1_795_948_320_000u64, "completed": 1_795_948_325_000u64},
        "content": [
            {"type": "text", "text": "Checking files."},
            {"type": "tool", "id": "call-1", "name": "bash", "state": {"status": "completed", "input": {"command": "ls"}, "content": [{"type": "text", "text": "ok"}]}},
            {"type": "text", "text": "All done."}
        ]
    }))
    .unwrap();
    let read_a = crate::history::decode_message(&json!({
        "id": "m-read-a",
        "type": "assistant",
        "time": {"completed": 2000},
        "content": [{"type": "tool", "id": "r1", "name": "read", "state": {"status": "completed", "input": {"filePath": "a.rs"}}}]
    }))
    .unwrap();
    let idle = crate::history::decode_message(&json!({
        "id": "m-idle-mid",
        "type": "idle",
        "time": {"created": 2001}
    }))
    .unwrap();
    let synthetic = crate::history::decode_message(&json!({
        "id": "m-syn-mid",
        "type": "synthetic",
        "text": "<background-result kind=\"shell\" id=\"sh_2\" state=\"completed\">\nok\n</background-result>",
        "time": {"created": 2002}
    }))
    .unwrap();
    let read_b = crate::history::decode_message(&json!({
        "id": "m-read-b",
        "type": "assistant",
        "time": {"completed": 2003},
        "content": [{"type": "tool", "id": "r2", "name": "read", "state": {"status": "completed", "input": {"filePath": "b.rs"}}}]
    }))
    .unwrap();

    let mut s = crate::init();
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.record_message_created("m-split", 1_795_948_320_000);
    backend.record_message_meta(
        "m-split",
        codenomad_client::http::MessageAgentMeta {
            agent: Some("build".into()),
            provider_id: Some("claude-agent".into()),
            model_id: Some("fable-5-2".into()),
            variant: Some("high".into()),
        },
    );
    s.agent = Some(crate::agent::Ui::new(crate::agent::start(
        backend.clone(),
        s.wake.clone(),
    )));
    s.agent.as_mut().unwrap().models = vec![codenomad_client::agent_api::Model {
        reference: json!({"providerID": "claude-agent", "id": "fable-5-2"}),
        label: "claude-agent · Fable 5.2".into(),
        included: true,
        limit: None,
    }];
    s.transcript_display.messages.bind(backend);
    crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility": "collapsed"}));
    s.messages = vec![
        split.into(),
        read_a.into(),
        idle.into(),
        synthetic.into(),
        read_b.into(),
    ];
    s.phase = crate::Phase::Ready;

    fn render_rows(s: &State, cx: &mut rune::Cx<State>) -> El {
        let layout = rune_theme_codenomad::interruption::session_layout(
            cx, false, false, false, false, false, false, None, None,
        );
        crate::strings::with_locale("en", || {
            rune_theme_codenomad::layout::render(cx, |_| {
                rune_theme_codenomad::interruption::history(layout)
                    .child(super::super::rows(s, false))
            })
        })
    }

    let mut rt = Runtime::new(s, render_rows, (960.0, 900.0), Env::new(true, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..6 {
        rt.frame(1.0 / 60.0);
    }

    // Both content segments have headers and distinct copy action keys:
    // segment 0 shows agent/model metadata, segment 1 shows "Assistant".
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("Build • Fable 5.2 • high"),
        "first content segment must show agent/model speaker header: {tree}"
    );
    assert!(
        tree.contains("Assistant"),
        "second content segment after tool must show Assistant speaker header: {tree}"
    );
    assert!(rt.find("copy-message-m-split").is_some());
    assert!(rt.find("copy-message-m-split-seg-1").is_some());

    // Pointer focus (by_keys = false) on segment 1's copy button targets only segment 1's header.
    assert!(!message_header_focused(&rt.state, "m-split"));
    assert!(!message_header_focused(&rt.state, "m-split-seg-1"));
    rt.update(|_, tx| tx.focus("copy-message-m-split-seg-1", false));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        message_header_focused(&rt.state, "m-split-seg-1"),
        "pointer focus on segment 1 action must target segment 1 header ownership"
    );
    assert!(
        !message_header_focused(&rt.state, "m-split"),
        "focusing segment 1 must not claim segment 0 header ownership"
    );

    // Hidden idle + synthetic rows between read_a and read_b stay transparent -> ONE group.
    assert!(
        rt.find(&format!(
            "toggle-group-{}",
            tools::tool_key("m-read-a", "r1")
        ))
        .is_some(),
        "read_a and read_b separated only by hidden idle/synthetic rows must merge into one group"
    );
    assert!(
        rt.find(&format!("toggle-{}", tools::tool_key("m-read-b", "r2")))
            .is_none(),
        "read_b must be absorbed into the merged group"
    );
}
