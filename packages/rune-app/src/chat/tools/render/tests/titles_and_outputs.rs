use crate::{Phase, chat::actions::Display, init, strings::with_locale};
use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::json;

#[test]
fn specialized_titles_prose_and_header_controls() {
    let raw_skill = format!(
        "# Skill heading\n\n**Proof**\n\n```rust\nlet long = 1;\n```\n\n{}\n\nSKILL_TAIL",
        "line\n".repeat(10_001)
    );
    let row = crate::history::decode_message(&json!({
        "type":"assistant","id":"result","time":{"completed":10000},"content":[
            {"type":"tool","id":"fetch","name":"webfetch","time":{"created":1000,"ran":2000,"completed":5000},
             "state":{"status":"completed","input":{"url":"https://example.test/report"},
                      "content":[{"type":"text","text":"Fetched content"}]}},
            {"type":"tool","id":"fetch_bare","name":"webfetch","time":{"created":1000,"ran":2000,"completed":2400},
             "state":{"status":"completed","input":{},"content":[{"type":"text","text":"Short"}]}},
            {"type":"tool","id":"invalid","name":"invalid","state":{"status":"error","input":{"tool":"missing_custom"}}},
            {"type":"tool","id":"invalid_bash","name":"invalid","state":{"status":"error","input":{"tool":"bash"}}},
            {"type":"tool","id":"invalid_bare","name":"invalid","state":{"status":"error","input":{}}},
            {"type":"tool","id":"skill_running","name":"skill","state":{"status":"running","metadata":{"output":"partial"}}},
            {"type":"tool","id":"edit_running","name":"edit","state":{"status":"running","input":{"filePath":"a.rs"},
             "metadata":{"output":"--- a.rs\n+++ a.rs\n@@ -1 +1 @@\n-old\n+new"}}},
            {"type":"tool","id":"skill","name":"skill","state":{"status":"completed","content":[{"type":"text","text":raw_skill}]}}
        ]
    })).unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![row.into()];
    let mut rt = Runtime::new(
        state,
        |s, cx| {
            cx.web_focus();
            with_locale("en", || {
                rune::col().children(s.messages[0].parts.iter().filter_map(|part| {
                    let crate::content::Part::Tool(tool) = part else {
                        return None;
                    };
                    Some(super::super::view(s, "result", tool, false))
                }))
            })
        },
        (1160.0, 1400.0),
        Env::new(false, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("webfetch https://example.test/report"));
    assert!(
        tree.contains("\"name\":\"invalid missing_custom\"")
            && tree.contains("\"name\":\"invalid Shell\"")
            && tree.contains("\"name\":\"invalid\"")
    );
    assert!(tree.contains("\"3s\""));
    let skill_running_key = super::super::tool_key("result", "skill_running");
    assert!(
        rt.find(&format!("copy-{skill_running_key}-output"))
            .is_none()
    );
    let edit_running_key = super::super::tool_key("result", "edit_running");
    if !rt.accessibility_json().to_string().contains("+new") {
        let (x, y) = rt.find(&format!("toggle-{edit_running_key}")).unwrap();
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.01);
    }
    assert!(rt.accessibility_json().to_string().contains("+new"));
    assert!(
        rt.find(&format!("{edit_running_key}-wrap")).is_some(),
        "running edit diff keeps wrap control mounted"
    );
    let (x, y) = rt.find(&format!("toggle-{skill_running_key}")).unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.01);
    assert!(
        rt.find(&format!("copy-{skill_running_key}-output"))
            .is_none()
    );
    assert!(!rt.accessibility_json().to_string().contains("partial"));
    let fetch_key = super::super::tool_key("result", "fetch");
    let skill_key = super::super::tool_key("result", "skill");
    if rt.find(&format!("{fetch_key}-wrap")).is_none() {
        let (x, y) = rt.find(&format!("toggle-{fetch_key}")).unwrap();
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.01);
    }
    let wrap_key = format!("{fetch_key}-wrap");
    assert!(rt.find(&wrap_key).is_some(), "missing {wrap_key}");
    rt.update(|_, tx| tx.focus(&wrap_key, true));
    rt.frame(0.01);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Default::default(),
    });
    rt.frame(0.01);
    assert!(rt.state.transcript_display.toggled(&wrap_key));
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Enable word wrap")
    );
    if !rt
        .accessibility_json()
        .to_string()
        .contains("Skill heading")
    {
        let (x, y) = rt.find(&format!("toggle-{skill_key}")).unwrap();
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.01);
    }
    assert!(rt.find(&format!("{skill_key}-wrap")).is_none());
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("Skill heading") && tree.contains("Proof") && !tree.contains("SKILL_TAIL")
    );
    assert!(!tree.contains("# Skill heading"), "{tree}");
    let code_wrap = format!("{skill_key}-tool_output-code-0-wrap");
    let (x, y) = rt
        .find(&code_wrap)
        .unwrap_or_else(|| panic!("missing {code_wrap}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.01);
    assert!(
        rt.state
            .transcript_display
            .unwrapped(&format!("{skill_key}-tool_output"))
            .contains(&0)
    );
    let (x, y) = rt.find(&format!("copy-{skill_key}-output")).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.01);
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some(raw_skill.as_str())
    );
}

#[test]
fn webfetch_structured_output_execute_search_and_localized_patch_title() {
    let wf_row = crate::history::decode_message(&json!({
        "type":"assistant","id":"wf_msg","time":{"completed":10000},"content":[
            {"type":"tool","id":"wf1","name":"webfetch",
             "state":{"status":"running","input":{"url":"https://example.test"},
                      "metadata":{"output":{"status":200,"ok":true}}}},
            {"type":"tool","id":"ex1","name":"execute",
             "state":{"status":"completed","input":{"code":"const x = 1;"},
                      "metadata":{"toolCalls":[{"tool":"read","status":"completed","input":{"filePath":"EXEC_SEARCH_NEEDLE.rs"}}]}}},
            {"type":"tool","id":"ap1","name":"apply_patch",
             "state":{"status":"completed","metadata":{"files":[{"relativePath":"a.rs","diff":"@@ -1 +1 @@\n-a\n+b"}]}}}
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    let wf_key = super::super::tool_key("wf_msg", "wf1");
    Display::set_expanded(&mut state, &wf_key, true);
    let hit = codenomad_client::search::Hit {
        session: "s".into(),
        message: "wf_msg".into(),
        role: "assistant".into(),
        part: 1,
        kind: codenomad_client::search::Kind::Tool,
        excerpt: String::new(),
    };
    state.transcript_display.search_highlight = Some(crate::chat::search_hit::SearchHit::new(
        &hit,
        "EXEC_SEARCH_NEEDLE",
        false,
    ));
    state.messages = vec![wf_row.into()];
    let mut rt = Runtime::new(
        state,
        |s, _| {
            with_locale("en", || {
                let mut col = rune::col();
                for part in &s.messages[0].parts {
                    if let crate::content::Part::Tool(tool) = part {
                        col = col.child(super::super::view(s, "wf_msg", tool, false));
                    }
                }
                col
            })
        },
        (960.0, 900.0),
        Env::new(false, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("\"status\": 200") || tree.contains("200"),
        "{tree}"
    );
    assert!(tree.contains("EXEC_SEARCH_NEEDLE.rs"), "{tree}");
    assert!(tree.contains("apply_patch (1 file)"), "{tree}");
    assert!(rt.find("history-search-match").is_some());
    let (cx, cy) = rt.find(&format!("copy-{wf_key}-output")).unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.02);
    assert!(clipboard.text().unwrap().contains("\"status\": 200"));
}

#[test]
fn running_webfetch_plain_text_and_hidden_inputs_per_card_toggle() {
    let row = crate::history::decode_message(&json!({
        "type":"assistant","id":"wf_live","time":{},"content":[
            {"type":"tool","id":"wf_str","name":"webfetch",
             "state":{"status":"running","input":{"url":"https://plain.test"},
                      "metadata":{"output":"plain live body"}}}
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    crate::settings::fixture_transcript(&mut state, json!({"toolInputsVisibility":"hidden"}));
    let wf_key = super::super::tool_key("wf_live", "wf_str");
    Display::set_expanded(&mut state, &wf_key, true);
    state.messages = vec![row.into()];
    let mut rt = Runtime::new(
        state,
        |s, _| {
            with_locale("en", || {
                let crate::content::Part::Tool(tool) = &s.messages[0].parts[0] else {
                    panic!("expected tool")
                };
                super::super::view(s, "wf_live", tool, false)
            })
        },
        (960.0, 900.0),
        Env::new(false, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("plain live body"), "{tree}");
    assert!(!tree.contains("\"url\""), "{tree}");
    let (cx, cy) = rt.find(&format!("copy-{wf_key}-output")).unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.02);
    assert_eq!(clipboard.text().unwrap().as_str(), "plain live body");
    let input_toggle_key = format!("toggle-{wf_key}-tool_input");
    let before_expanded = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(input_toggle_key.as_str()))
        .expect("arguments toggle button")
        .expanded;
    assert_eq!(
        before_expanded,
        Some(false),
        "collapsed arguments toggle must report collapsed disclosure state"
    );
    let (ix, iy) = rt.find(&input_toggle_key).unwrap();
    rt.pointer_down(ix, iy);
    rt.pointer_up(ix, iy);
    for _ in 0..4 {
        rt.frame(0.1);
    }
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("https://plain.test")
    );
    let after_expanded = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(input_toggle_key.as_str()))
        .expect("arguments toggle button after expand")
        .expanded;
    assert_eq!(
        after_expanded,
        Some(true),
        "expanded arguments toggle must report expanded disclosure state"
    );
}
