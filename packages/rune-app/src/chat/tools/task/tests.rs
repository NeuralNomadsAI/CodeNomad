#[test]
fn task_uses_its_own_background_report_and_keeps_the_synthetic_row_hidden() {
    use crate::{Phase, history, init};
    use rune::{Env, Runtime};
    use serde_json::json;
    let launch = |id, at| {
        history::decode_message(&json!({
        "id":id,"type":"assistant","time":{"created":at,"completed":at},"content":[{
            "type":"tool","id":"call","name":"subagent","time":{"ran":at},
            "state":{"status":"completed","input":{"description":"Check the fixture","prompt":"Bounded prompt"},
                "metadata":{"sessionId":"child","status":"running"},
                "content":[{"type":"text","text":"Launch acknowledgement"}]}}]
    })).unwrap()
    };
    let report_row = |id, at, text| {
        history::decode_message(&json!({
        "id":id,"type":"synthetic","time":{"created":at},
        "text":format!("<subagent sessionID=\"child\" state=\"completed\">\n{text}\n</subagent>")
    })).unwrap()
    };
    let mut state = init();
    state.phase = Phase::Ready;
    crate::settings::fixture_transcript(
        &mut state,
        json!({
            "toolCallExpansionDefaults":{"tools":{"task":"collapsed"}}
        }),
    );
    state.messages = vec![
        launch("first", 10).into(),
        report_row("older", 20, "First result").into(),
        launch("second", 30).into(),
        report_row("latest", 40, "Second result").into(),
    ];
    let mut rt = Runtime::new(state, crate::view, (960.0, 900.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let before = rt.accessibility_json().to_string();
    assert!(!before.contains("First result") && !before.contains("Second result"));
    let (x, y) = rt.find("toggle-tool-first:4:call").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    let after = rt.accessibility_json().to_string();
    assert!(after.contains("First result") && after.contains("Bounded prompt"));
    assert!(!after.contains("Second result") && !after.contains("Launch acknowledgement"));
}

#[test]
fn loaded_child_cards_replace_the_legacy_summary() {
    use crate::{Phase, history, init};
    use rune::{Env, Runtime};
    use serde_json::json;
    let parent = history::decode_message(&json!({
        "id":"parent","type":"assistant","time":{"completed":1},"content":[{
            "type":"tool","id":"launch","name":"task","state":{"status":"completed",
              "metadata":{"sessionID":"child","status":"running",
                "summary":[{"tool":"bash","title":"Legacy summary only","status":"completed"}]}}
        }]
    }))
    .unwrap();
    let child = history::decode(json!({"status":"window","latest":true,"messages":[
        {"id":"child-step","type":"assistant","time":{},"content":[{
            "type":"tool","id":"read","name":"read","state":{"status":"running","input":{"filePath":"actual.txt"}}
        }]}
    ]})).unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages.push(parent.into());
    let mut rt = Runtime::new(state, crate::view, (960.0, 900.0), Env::new(false, 1.0));
    rt.frame(0.0);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Legacy summary only")
    );
    let mut lease = None;
    rt.update(|s, _| {
        lease = Some(s.transcript_display.children.install("child", child));
        assert!(crate::chat::events::poll_chat(s, 1));
    });
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("actual.txt") && !tree.contains("Legacy summary only"));
    rt.update(|s, _| {
        crate::settings::fixture_transcript(
            s,
            json!({
                "toolCallExpansionDefaults":{"tools":{"read":"hidden"}}
            }),
        )
    });
    rt.frame(0.02);
    let tree = rt.accessibility_json().to_string();
    assert!(!tree.contains("actual.txt") && !tree.contains("Legacy summary only"));
}

#[test]
fn task_card_surfaces_agent_and_model_metadata_chips() {
    use crate::{Phase, history, init};
    use rune::{Env, Runtime};
    use serde_json::json;

    let msg_both = history::decode_message(&json!({
        "id": "m-both",
        "type": "assistant",
        "time": { "completed": 1 },
        "content": [{
            "type": "tool",
            "id": "call-both",
            "name": "task",
            "state": {
                "status": "completed",
                "input": {
                    "subagent_type": "researcher",
                    "description": "Investigate parity",
                    "prompt": "Check metadata chip"
                },
                "metadata": {
                    "model": { "providerID": "anthropic", "modelID": "claude-sonnet-4" }
                }
            }
        }]
    }))
    .unwrap();

    let msg_agent_only = history::decode_message(&json!({
        "id": "m-agent",
        "type": "assistant",
        "time": { "completed": 2 },
        "content": [{
            "type": "tool",
            "id": "call-agent",
            "name": "subagent",
            "state": {
                "status": "completed",
                "input": {
                    "agent": "explorer",
                    "prompt": "Inspect tree"
                }
            }
        }]
    }))
    .unwrap();

    let msg_model_only = history::decode_message(&json!({
        "id": "m-model",
        "type": "assistant",
        "time": { "completed": 3 },
        "content": [{
            "type": "tool",
            "id": "call-model",
            "name": "task",
            "state": {
                "status": "running",
                "input": {},
                "metadata": {
                    "model": { "providerID": "openai", "modelID": "gpt-5" }
                }
            }
        }]
    }))
    .unwrap();

    let mut state = init();
    state.phase = Phase::Ready;
    crate::settings::fixture_transcript(
        &mut state,
        json!({
            "toolCallExpansionDefaults": { "tools": { "task": "expanded", "subagent": "expanded" } }
        }),
    );
    state.messages = vec![
        msg_both.into(),
        msg_agent_only.into(),
        msg_model_only.into(),
    ];

    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 900.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("Agent: researcher • Model: anthropic/claude-sonnet-4"),
        "expected combined agent+model metadata chip in tree: {tree}"
    );
    assert!(
        tree.contains("Agent: explorer"),
        "expected agent-only metadata chip in tree: {tree}"
    );
    assert!(
        tree.contains("Model: openai/gpt-5"),
        "expected model-only metadata chip even without prompt/output in tree: {tree}"
    );
}

#[test]
fn header_meta_formats_all_agent_and_model_variants() {
    crate::strings::with_locale("en", || {
        use crate::{content::Part, history};
        use serde_json::json;

        let make = |input, metadata| {
            let msg = history::decode_message(&json!({
                "id": "m",
                "type": "assistant",
                "time": { "completed": 1 },
                "content": [{
                    "type": "tool",
                    "id": "t",
                    "name": "task",
                    "state": {
                        "status": "completed",
                        "input": input,
                        "metadata": metadata
                    }
                }]
            }))
            .unwrap();
            match &msg.parts[0] {
                Part::Tool(tool) => std::sync::Arc::clone(tool),
                _ => panic!("expected tool part"),
            }
        };

        assert_eq!(super::header_meta(&make(json!({}), json!({}))), None);
        assert_eq!(
            super::header_meta(&make(
                json!({ "agent": "general", "model": "google/gemini-2.5-pro" }),
                json!({})
            ))
            .as_deref(),
            Some("Agent: general • Model: google/gemini-2.5-pro")
        );
        assert_eq!(
            super::header_meta(&make(json!({}), json!({ "model": { "modelID": "o3" } })))
                .as_deref(),
            Some("Model: o3")
        );
        assert_eq!(
            super::header_meta(&make(
                json!({ "subagent_type": "   " }),
                json!({ "model": { "providerID": "  ", "modelID": "" } })
            )),
            None
        );
    });
}
