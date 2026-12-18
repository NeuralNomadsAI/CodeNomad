use super::super::*;
use super::settle;

#[test]
fn collapsed_reasoning_retains_live_text_without_invalidating_its_header() {
    use crate::{content::ReasoningEvent, transport::Event};
    use rune::{Env, Runtime};
    use serde_json::json;

    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"showThinkingBlocks":true}));
    s.messages = vec![crate::history::decode_message(&json!({
        "id":"step","type":"assistant","content":[{"type":"reasoning","text":"**Title**\n\nBody"}]
    })).unwrap().into()];
    s.phase = crate::Phase::Streaming;
    let (out, incoming) = crate::bounded(4);
    s.incoming = Some(incoming);
    let mut rt = Runtime::new(s, crate::view, (960.0, 800.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let revision = rt.state.revision;
    out.try_send(Event::Reasoning(
        "step".into(),
        ReasoningEvent::Delta {
            ordinal: 0,
            text: " latest fragment".into(),
        },
    ))
    .unwrap();
    assert!(!crate::chat::events::poll_chat(&mut rt.state, 16));
    assert_eq!(rt.state.revision, revision);

    let (x, y) = rt.find("toggle-reasoning-step:0").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Body latest fragment")
    );
}

#[test]
fn live_reasoning_updates_the_counter_and_coalesces_long_revealed_text() {
    use crate::{content::ReasoningEvent, transport::Event};
    use rune::{Env, Runtime};
    use serde_json::json;
    let long = "Sample reasoning line. ".repeat(550);
    let row = crate::history::decode_message(&json!({
        "id":"step","type":"assistant","content":[{"type":"reasoning","text":long}]
    }))
    .unwrap();
    let (out, incoming) = crate::bounded(8);
    let mut s = crate::init();
    s.messages.push(row.into());
    s.incoming = Some(incoming);
    s.phase = crate::Phase::Streaming;
    crate::settings::fixture_transcript(&mut s, json!({"showThinkingBlocks":true}));
    Display::set_expanded(&mut s, "reasoning-step:0", true);
    let mut rt = Runtime::new(s, crate::view, (960.0, 800.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    let notice = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("reasoning-step:0-body-notice"))
            .unwrap()
            .text
    };
    let before = notice(&rt);
    let append = |text: &str| {
        out.try_send(Event::Reasoning(
            "step".into(),
            ReasoningEvent::Delta {
                ordinal: 0,
                text: text.into(),
            },
        ))
        .unwrap()
    };
    append(" FIRST");
    rt.frame(0.01);
    assert_ne!(notice(&rt), before);
    rt.update(|s, _| Display::reveal_next(s, "reasoning-step:0-body"));
    rt.frame(0.01);
    let rendered = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .filter_map(|e| e.text)
            .any(|text| text.contains("WAITING-TAIL"))
    };
    append(" WAITING-TAIL");
    rt.frame(0.01);
    assert!(!rendered(&rt));
    rt.frame(0.21);
    assert!(rendered(&rt));
    out.try_send(Event::Reasoning(
        "step".into(),
        ReasoningEvent::End {
            ordinal: 0,
            at: 1000,
            text: "Settled final reasoning".into(),
        },
    ))
    .unwrap();
    rt.frame(0.01);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Settled final reasoning")
    );
}

#[test]
fn completed_message_unthrottles_long_non_closed_reasoning() {
    use rune::{Env, Runtime};

    let make_row = |marker: &str| {
        let mut text = format!("**Plan**\n\n{marker}\n");
        text.push_str(&"x".repeat(document::TOOL_LIMIT + 512));
        let units = text.encode_utf16().count();
        crate::Message {
            id: "m-done".into(),
            role: "assistant".into(),
            completed: true,
            body: String::new(),
            usage: None,
            parts: vec![crate::content::Part::Reasoning(Reasoning {
                part_index: Some(0),
                run_ordinal: None,
                ordinal: 0,
                text,
                units,
                retained_units: units,
                provenance: TextProvenance::Partial,
                bounded: false,
                created: Some(1_000),
                completed: None,
            })],
        }
        .into()
    };

    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, serde_json::json!({"showThinkingBlocks": true}));
    s.phase = crate::Phase::Ready;
    s.messages = vec![make_row("INITIAL_TOKEN")];
    Display::set_group_expanded(&mut s, &[block_key("m-done", 0)], true);

    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 820.0),
        Env::new(false, 1.0),
    );
    settle(&mut rt);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("INITIAL_TOKEN")
    );

    // Update the completed message's non-closed reasoning text without advancing stream_version.
    rt.update(|s, _| {
        s.messages = vec![make_row("UPDATED_FINAL_TOKEN")];
        s.revision += 1;
    });
    settle(&mut rt);
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("UPDATED_FINAL_TOKEN"),
        "completed message must not stay throttled on stream_version when reasoning provenance is non-Closed: {tree}"
    );
}
