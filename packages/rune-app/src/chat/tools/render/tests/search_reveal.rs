use crate::{Phase, chat::actions::Display, init, strings::with_locale};
use rune::{Env, Runtime};
use serde_json::json;

#[test]
fn active_search_keeps_skill_prose_bounded_and_uses_prose_step() {
    let prefix = "a".repeat(270_000);
    let raw_skill = format!(
        "# Skill heading\n\nR&amp;D [Guide](https://example.test/LINK_URL_ONLY)\n\n{prefix}\nDEEP_SKILL_NEEDLE\n{}",
        "b".repeat(50_000)
    );
    let row = crate::history::decode_message(&json!({
        "type":"assistant","id":"msg","time":{"completed":10000},"content":[
            {"type":"tool","id":"sk","name":"skill",
             "state":{"status":"completed","input":{
                 "name":"demo",
                 "entity":"R&D",
                 "shared":"DEEP_SKILL_NEEDLE",
                 "link_only":"LINK_URL_ONLY",
                 "only_input":"INPUT_ONLY_NEEDLE"
             },
                      "content":[{"type":"text","text":raw_skill}]}}
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    crate::settings::fixture_transcript(
        &mut state,
        json!({"toolCallExpansionDefaults":{"tools":{"other":"collapsed"}},"toolInputsVisibility":"hidden"}),
    );
    let hit = codenomad_client::search::Hit {
        session: "s".into(),
        message: "msg".into(),
        role: "assistant".into(),
        part: 0,
        kind: codenomad_client::search::Kind::Tool,
        excerpt: String::new(),
    };
    state.transcript_display.search_highlight = Some(crate::chat::search_hit::SearchHit::new(
        &hit,
        "DEEP_SKILL_NEEDLE",
        false,
    ));
    state.messages = vec![row.into()];
    let mut rt = Runtime::new(
        state,
        |s, cx| {
            cx.web_focus();
            with_locale("en", || {
                let crate::content::Part::Tool(tool) = &s.messages[0].parts[0] else {
                    panic!("tool part")
                };
                super::super::view(s, "msg", tool, false)
            })
        },
        (960.0, 820.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let skill_key = super::super::tool_key("msg", "sk");
    assert!(rt.find(&format!("{skill_key}-wrap")).is_none());
    assert!(rt.find("history-search-match").is_some());
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Skill heading") && !tree.contains("# Skill heading"));
    assert!(tree.contains("DEEP_SKILL_NEEDLE"));
    let crate::content::Part::Tool(tool) = &rt.state.messages[0].parts[0] else {
        panic!("tool part")
    };
    let output_hit = crate::chat::search_hit::SearchHit::new(&hit, "DEEP_SKILL_NEEDLE", false);
    assert!(!super::super::match_hidden_by_inputs(
        &rt.state,
        "msg",
        tool,
        output_hit.query(Some((codenomad_client::search::Kind::Tool, 0))),
    ));
    let link_url_hit = crate::chat::search_hit::SearchHit::new(&hit, "LINK_URL_ONLY", false);
    assert!(super::super::match_hidden_by_inputs(
        &rt.state,
        "msg",
        tool,
        link_url_hit.query(Some((codenomad_client::search::Kind::Tool, 0))),
    ));
    let entity_hit = crate::chat::search_hit::SearchHit::new(&hit, "R&D", false);
    assert!(!super::super::match_hidden_by_inputs(
        &rt.state,
        "msg",
        tool,
        entity_hit.query(Some((codenomad_client::search::Kind::Tool, 0))),
    ));
    let input_hit = crate::chat::search_hit::SearchHit::new(&hit, "INPUT_ONLY_NEEDLE", false);
    assert!(super::super::match_hidden_by_inputs(
        &rt.state,
        "msg",
        tool,
        input_hit.query(Some((codenomad_client::search::Kind::Tool, 0))),
    ));
    // Closing search preserves the revealed Skill prose step once expanded.
    rt.update(|s, _| {
        Display::set_expanded(s, &skill_key, true);
        s.transcript_display.mark_search_revealed(&skill_key);
        s.transcript_display.search_highlight = None;
    });
    rt.frame(0.01);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("DEEP_SKILL_NEEDLE")
    );
}

#[test]
fn skill_search_hit_inside_mermaid_fence_reveals_source_with_match_anchor() {
    let raw_skill = "```mermaid\nflowchart LR\n  %% MERMAID_SEARCH_NEEDLE\n  A --> B\n```";
    let row = crate::history::decode_message(&json!({
        "type":"assistant","id":"mmd","time":{"completed":10000},"content":[
            {"type":"tool","id":"sk","name":"skill",
             "state":{"status":"completed","input":{"name":"diagram"},
                      "content":[{"type":"text","text":raw_skill}]}}
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    let hit = codenomad_client::search::Hit {
        session: "s".into(),
        message: "mmd".into(),
        role: "assistant".into(),
        part: 0,
        kind: codenomad_client::search::Kind::Tool,
        excerpt: String::new(),
    };
    state.transcript_display.search_highlight = Some(crate::chat::search_hit::SearchHit::new(
        &hit,
        "MERMAID_SEARCH_NEEDLE",
        false,
    ));
    state.messages = vec![row.into()];
    let mut rt = Runtime::new(
        state,
        |s, cx| {
            cx.web_focus();
            with_locale("en", || {
                let crate::content::Part::Tool(tool) = &s.messages[0].parts[0] else {
                    panic!("tool part")
                };
                super::super::view(s, "mmd", tool, false)
            })
        },
        (960.0, 820.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.find("history-search-match").is_some());
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("MERMAID_SEARCH_NEEDLE")
    );
    let skill_key = super::super::tool_key("mmd", "sk");
    let toggle = format!("{skill_key}-tool_output-code-0-diagram-toggle");
    let (x, y) = rt.find(&toggle).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(
        rt.find(&format!("{skill_key}-tool_output-code-0-diagram"))
            .is_some()
    );
    // Re-running even the exact same search reveals the Mermaid source and anchor again.
    rt.update(|s, _| {
        s.transcript_display.search_highlight = Some(crate::chat::search_hit::SearchHit::new(
            &hit,
            "MERMAID_SEARCH_NEEDLE",
            false,
        ));
    });
    rt.frame(0.04);
    assert!(rt.find("history-search-match").is_some());
    assert!(
        rt.find(&format!("{skill_key}-tool_output-code-0-diagram"))
            .is_none()
    );
}

#[test]
fn task_search_highlights_and_reveals_deep_prompt_matches() {
    let deep_prompt = format!("{}\nDEEP_TASK_PROMPT_NEEDLE", "p".repeat(30_000));
    let row = crate::history::decode_message(&json!({
        "type":"assistant","id":"task_msg","time":{"completed":10000},"content":[
            {"type":"tool","id":"t1","name":"task",
             "state":{"status":"completed","input":{"description":"Run","prompt":deep_prompt}}}
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    crate::settings::fixture_transcript(&mut state, json!({"toolInputsVisibility":"hidden"}));
    let hit = codenomad_client::search::Hit {
        session: "s".into(),
        message: "task_msg".into(),
        role: "assistant".into(),
        part: 0,
        kind: codenomad_client::search::Kind::Tool,
        excerpt: String::new(),
    };
    let search = crate::chat::search_hit::SearchHit::new(&hit, "DEEP_TASK_PROMPT_NEEDLE", false);
    state.transcript_display.search_highlight = Some(search.clone());
    state.messages = vec![row.into()];
    let crate::content::Part::Tool(tool) = &state.messages[0].parts[0] else {
        panic!("tool part")
    };
    assert!(!super::super::match_hidden_by_inputs(
        &state,
        "task_msg",
        tool,
        search.query(Some((codenomad_client::search::Kind::Tool, 0))),
    ));
    let mut rt = Runtime::new(
        state,
        |s, _| {
            with_locale("en", || {
                let crate::content::Part::Tool(tool) = &s.messages[0].parts[0] else {
                    panic!("tool part")
                };
                super::super::view(s, "task_msg", tool, false)
            })
        },
        (960.0, 820.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.find("history-search-match").is_some());
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("DEEP_TASK_PROMPT_NEEDLE")
    );
}
