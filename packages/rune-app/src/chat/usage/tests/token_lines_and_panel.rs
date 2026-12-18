use super::super::*;
use crate::{Message, Phase, history, init};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use rune_theme_codenomad::layout::Layout;
use serde_json::{Value, json};

#[test]
fn token_line_counts_distinct_technical_rows_and_precedes_trailing_tools() {
    let row = |id: &str, input, content: Value| {
        history::decode_message(&json!({
            "id":id,"type":"assistant","time":{"completed":1},
            "tokens":{"input":input,"output":10,"reasoning":9,"cache":{"read":8,"write":7}},
            "cost":0.004, "content":content,
        }))
        .unwrap()
        .into()
    };
    let tech = json!({"type":"tool","id":"work","name":"read","state":{
        "status":"completed","input":{"filePath":"trailing.txt"}
    }});
    let prose = |text: &str| json!({"type":"text","text":text});
    let user = history::decode_message(&json!({"id":"user","type":"user","text":"Ask"})).unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![
        row("old", 1000, json!([tech])),
        user.into(),
        row(
            "prior",
            20,
            json!([tech,{"type":"reasoning","text":"Thinking"}]),
        ),
        row("answer", 50, json!([prose("Answer text"), tech])),
    ];
    let total = response_total(&state, 3, 0).unwrap();
    assert_eq!((total.input, total.cache_read), (70, 16));
    assert_eq!(total.cost, 0.008);
    assert!(
        message(&state, 3, 0).is_none(),
        "default visibility is hidden"
    );

    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 900.0),
        Env::new(false, 1.0),
    );
    rt.update(|s, _| crate::settings::fixture_message_usage(s, "collapsed"));
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    let usage = tree.find("Input: 70").expect("collapsed usage");
    assert!(
        tree.find("Answer text").unwrap() < usage && usage < tree.rfind("trailing.txt").unwrap()
    );
    assert!(!tree.contains("Reasoning: 18"));
    let (x, y) = rt.find("toggle-message-usage-answer").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Reasoning: 18")
    );
}

#[test]
fn status_tokens_accessible_name_contains_its_visible_heading_and_included_cost() {
    let mut rt = Runtime::new(
        init(),
        |s, _| {
            crate::strings::with_locale("en", || {
                rune::col()
                    .full_width()
                    .child(disclosure(
                        s,
                        family::KEY.into(),
                        Usage {
                            input: 1250,
                            ..Usage::default()
                        },
                        true,
                        false,
                        false,
                    ))
                    .child(disclosure(
                        s,
                        "status-included".into(),
                        Usage {
                            input: 9876,
                            output: 543,
                            reasoning: 20,
                            ..Usage::default()
                        },
                        true,
                        false,
                        true,
                    ))
            })
        },
        (600.0, 200.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let value = rt.accessibility_json().to_string();
    assert!(
        value.contains("Tokens. ")
            && value.contains("Input: 1,250")
            && value.contains("Cost: Included"),
        "{value}"
    );
}

#[test]
fn token_lines_toggle_by_enter_space_and_chip_click() {
    let msg = history::decode_message(&json!({
        "id": "answer",
        "type": "assistant",
        "time": { "completed": 1 },
        "tokens": { "input": 1234567, "output": 23456, "reasoning": 500, "cache": { "read": 2400, "write": 48 } },
        "cost": 12.34,
        "content": [{ "type": "text", "text": "Answer text" }],
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![msg.into()];
    crate::settings::fixture_message_usage(&mut state, "collapsed");

    let key_press = |rt: &mut Runtime<State>, key: Key| {
        let ev = KeyEvent {
            key,
            mods: Mods::default(),
        };
        rt.key(ev.clone());
        rt.key_up(ev);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
    };

    let mut rt = Runtime::new(
        state,
        |s, _| {
            crate::strings::with_locale("en", || {
                rune::col()
                    .full_width()
                    .children(message(s, 0, 0))
                    .child(disclosure(
                        s,
                        family::KEY.into(),
                        Usage {
                            input: 1_234_567,
                            output: 23_456,
                            reasoning: 500,
                            cost: 12.34,
                            ..Usage::default()
                        },
                        true,
                        false,
                        false,
                    ))
            })
        },
        (400.0, 400.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);

    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("summary-message-usage-answer")),
        "collapsed message usage must mount its summary node"
    );
    assert_eq!(
        rt.elements()
            .iter()
            .filter(|el| el.role == "button")
            .count(),
        2,
        "message and status token lines must each be one button with no nested buttons"
    );
    let collapsed_a11y = rt.accessibility_json().to_string();
    assert!(
        collapsed_a11y.contains("\"collapsed\""),
        "collapsed disclosures must expose collapsed state: {collapsed_a11y}"
    );

    let focused_key = |rt: &mut Runtime<State>| -> Option<String> {
        let mut out = None;
        rt.update(|_, tx| out = tx.focused().map(str::to_owned));
        out
    };

    // Focus the message toggle and press Enter -> expands, keeps focus.
    rt.update(|_, tx| tx.focus("toggle-message-usage-answer", true));
    rt.frame(0.0);
    key_press(&mut rt, Key::Enter);
    let expanded_a11y = rt.accessibility_json().to_string();
    assert!(
        expanded_a11y.contains("Reasoning: 500") && expanded_a11y.contains("\"expanded\""),
        "Enter must expand the message token disclosure and expose expanded state: {expanded_a11y}"
    );
    assert_eq!(
        focused_key(&mut rt).as_deref(),
        Some("toggle-message-usage-answer"),
        "focus must remain on the disclosure after Enter"
    );

    let chip_count = rt
        .elements()
        .into_iter()
        .filter(|el| {
            el.key
                .as_deref()
                .is_some_and(|k| k.starts_with("chip-message-usage-answer-"))
        })
        .count();
    assert_eq!(chip_count, 6, "expanded message row must render 6 chips");

    // Press Space -> collapses, keeps focus.
    key_press(&mut rt, Key::Text(" ".into()));
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("Reasoning: 500"),
        "Space must collapse the message token disclosure"
    );
    assert_eq!(
        focused_key(&mut rt).as_deref(),
        Some("toggle-message-usage-answer"),
        "focus must remain on the disclosure after Space"
    );

    // Clicking on the chips area (right half of the row) must also toggle.
    let toggle = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("toggle-message-usage-answer"))
        .expect("toggle element");
    let click_x = toggle.target[0] + toggle.target[2] * 0.7;
    let click_y = toggle.target[1] + toggle.target[3] * 0.5;
    rt.pointer_down(click_x, click_y);
    rt.pointer_up(click_x, click_y);
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Reasoning: 500"),
        "clicking the summary chips area must expand the disclosure"
    );

    // Status disclosure: Enter expands, Space collapses, focus stays.
    rt.update(|_, tx| tx.focus("toggle-status-usage", true));
    rt.frame(0.0);
    key_press(&mut rt, Key::Enter);
    assert!(
        rt.state.transcript_display.toggled(family::KEY),
        "Enter must expand Status tokens"
    );
    assert_eq!(focused_key(&mut rt).as_deref(), Some("toggle-status-usage"));
    key_press(&mut rt, Key::Text(" ".into()));
    assert!(
        !rt.state.transcript_display.toggled(family::KEY),
        "Space must collapse Status tokens"
    );
}

#[test]
fn tokens_panel_does_not_render_lingering_loading_label() {
    let mut s = init();
    s.phase = Phase::Ready;
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    s.agent = Some(crate::agent::Ui::new(crate::agent::start(
        backend.clone(),
        s.wake.clone(),
    )));
    s.transcript_display.usage_family.bind(backend);
    s.messages = vec![
        Message {
            id: "m1".into(),
            role: "assistant".into(),
            completed: true,
            body: "Done".into(),
            usage: Some(Usage {
                input: 1200,
                output: 300,
                ..Usage::default()
            }),
            parts: vec![],
        }
        .into(),
    ];
    s.transcript_display.usage_family.set_loading_for_test(true);
    assert!(session_usage(&s).is_some(), "precondition: session usage");
    assert!(s.agent.is_some(), "precondition: attached agent");
    assert!(
        s.transcript_display.usage_family.loading(),
        "precondition: usage family is loading"
    );
    assert!(
        session_thread_body(&s).is_none(),
        "loading family totals must not emit a standalone Loading text node under Tokens"
    );

    // Failed (not loading) state still exposes the unavailable/retry row.
    s.transcript_display
        .usage_family
        .set_loading_for_test(false);
    s.transcript_display.usage_family.failed = true;
    assert!(
        session_thread_body(&s).is_some(),
        "failed thread totals must still surface the retry notice"
    );
}
