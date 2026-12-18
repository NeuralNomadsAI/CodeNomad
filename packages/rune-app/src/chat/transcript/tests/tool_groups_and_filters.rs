use super::super::*;
use rune::{Env, Runtime};
use serde_json::json;

#[test]
fn live_permissions_and_forms_split_groups_but_pending_and_failed_calls_do_not() {
    let mut s = crate::init();
    let row = crate::history::decode_message(&json!({
        "id":"steps","type":"assistant","content":[
            {"type":"tool","id":"first","name":"read","state":{"status":"error","error":"failed"}},
            {"type":"tool","id":"middle","name":"read","state":{"status":"pending"}},
            {"type":"tool","id":"last","name":"read","state":{"status":"running"}}
        ]
    }))
    .unwrap();
    s.phase = crate::Phase::Ready;
    s.messages.push(row.into());
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:1").unwrap();
    s.agent = Some(crate::agent::Ui::new(crate::agent::start(
        backend,
        s.wake.clone(),
    )));
    let mut rt = Runtime::new(
        s,
        |s, _| crate::strings::with_locale("en", || message(s, 0)),
        (960.0, 800.0),
        Env::new(false, 1.0),
    );
    let group = "toggle-group-tool-steps:5:first";
    let target = "toggle-tool-steps:6:middle";
    rt.frame(0.02);
    assert!(
        rt.find(group).is_some(),
        "pending/error without an active request still group"
    );
    rt.update(|s, _| {
        s.agent.as_mut().unwrap().permissions = crate::agent_api::permissions(
            &json!({"data":[
                {"sessionID":"session","id":"allow","action":"read","resources":[],
                 "source":{"messageID":"steps","id":"middle"}}
            ]}),
            "session",
        )
        .unwrap();
    });
    rt.frame(0.02);
    assert!(rt.find(group).is_none());
    assert!(rt.find(target).is_some());
    rt.update(|s, _| {
        s.agent.as_mut().unwrap().permissions.clear();
        s.agent.as_mut().unwrap().forms = crate::agent_api::forms(
            &json!({"data":[
                {"sessionID":"session","id":"form","title":"Confirm","fields":[{"key":"a"}],
                 "metadata":{"tool":{"messageID":"steps","id":"middle"}}}
            ]}),
            "session",
        )
        .unwrap();
        crate::settings::fixture_transcript(
            s,
            json!({"toolCallExpansionDefaults":{"tools":{"read":"hidden"}}}),
        );
    });
    rt.frame(0.02);
    assert!(
        rt.find(target).is_some(),
        "active form beats tool visibility"
    );
    assert!(rt.find("toggle-tool-steps:5:first").is_none());
    rt.update(|s, _| s.agent.as_mut().unwrap().forms.clear());
    rt.frame(0.02);
    assert!(
        rt.find(target).is_none(),
        "settlement returns to the saved tool visibility"
    );
}

#[test]
fn enabling_tool_groups_anchors_the_collapsed_group_at_the_reading_offset() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    let row = crate::history::decode_message(&json!({
        "id":"long","type":"assistant","time":{"completed":1},"content":[
            {"type":"text","text":"Prelude.\n\n".repeat(45)},
            {"type":"tool","name":"read","id":"one","state":{"status":"completed"}},
            {"type":"tool","name":"grep","id":"two","state":{"status":"completed"}},
            {"type":"text","text":"Afterwards.\n\n".repeat(60)}
        ]
    }))
    .unwrap();
    s.messages.push(row.into());
    crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility":"hidden"}));
    let mut rt = Runtime::new(s, crate::view, (960.0, 800.0), Env::new(false, 1.0));
    let settle = |rt: &mut Runtime<State>| {
        for _ in 0..16 {
            rt.frame(0.016);
        }
    };
    rt.update(|s, tx| {
        crate::settings::poll(s, tx);
    });
    settle(&mut rt);
    rt.update(|_, tx| tx.scroll_key_to("long/tool-long:3:two", -8.0));
    settle(&mut rt);
    let y = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some(key))
            .unwrap()
            .rect[1]
    };
    let before = y(&rt, "tool-long:3:two");
    rt.update(|s, tx| {
        crate::settings::fixture_transcript(s, json!({"toolGroupVisibility":"collapsed"}));
        crate::settings::poll(s, tx);
    });
    settle(&mut rt);
    assert!(rt.find("toggle-tool-long:3:two").is_none());
    let after = y(&rt, "group-tool-long:3:one");
    assert!((after - before).abs() < 1.0, "{before} -> {after}");
}

#[test]
fn a_group_spans_native_steps_without_renaming_its_tool_cards() {
    let decode = |id, name, call| {
        crate::history::decode_message(&json!({
            "id":id, "type":"assistant", "time":{"completed":1},
            "content":[{"type":"tool", "name":name, "id":call, "state":{"status":"completed"}}],
        }))
        .unwrap()
    };
    let mut s = crate::init();
    s.messages = [
        decode("read-turn", "read", "first"),
        decode("grep-turn", "grep", "second"),
        decode("shell-turn", "shell", "third"),
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    let mut rt = Runtime::new(
        s,
        |s, _| {
            crate::strings::with_locale("en", || {
                col().children((0..s.messages.len()).map(|i| message(s, i)))
            })
        },
        (960.0, 800.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.02);
    let group = "toggle-group-tool-read-turn:5:first";
    assert!(rt.find(group).is_some());
    assert!(rt.find("toggle-tool-read-turn:5:first").is_none());
    assert!(rt.find("toggle-tool-grep-turn:6:second").is_none());
    assert!(rt.find("toggle-tool-shell-turn:5:third").is_some());
    let (x, y) = rt.find(group).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(rt.find("toggle-tool-read-turn:5:first").is_some());
    assert!(rt.find("toggle-tool-grep-turn:6:second").is_some());

    rt.update(|s, _| {
        let separator = crate::history::decode_message(&json!({
            "id":"reply", "type":"assistant", "content":[{"type":"text", "text":"A reply."}],
        }))
        .unwrap();
        s.messages.insert(1, separator.into());
    });
    rt.frame(0.02);
    assert!(rt.find(group).is_none());
    assert!(rt.find("toggle-tool-grep-turn:6:second").is_some());
}

#[test]
fn a_confirmed_tool_filter_keeps_the_passage_inside_a_virtual_row() {
    let row = crate::history::decode_message(&json!({
        "id":"long", "type":"assistant", "time":{"completed":1},
        "content":[
            {"type":"text", "text":"Before the tool\n\n".repeat(24)},
            {"type":"tool", "name":"bash", "id":"call", "state":{
                "status":"completed", "content":[{"type":"text","text":"Output line\n".repeat(12)}]
            }},
            {"type":"text", "text":format!("Current passage\n\n{}", "Following paragraph.\n\n".repeat(45))}
        ]
    })).unwrap();
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.messages.push(row.into());
    let mut rt = Runtime::new(s, crate::view, (960.0, 800.0), Env::new(false, 1.0));
    let settle = |rt: &mut Runtime<State>| {
        for _ in 0..16 {
            rt.frame(1.0 / 60.0);
        }
    };
    rt.update(|s, tx| {
        crate::settings::poll(s, tx);
    });
    settle(&mut rt);
    rt.update(|_, tx| tx.scroll_key_to("long/fragment-long:1", -8.0));
    settle(&mut rt);
    let top = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .find(|e| e.key.as_deref() == Some("fragment-long:1"))
            .unwrap()
            .rect[1]
    };
    let before = top(&rt);
    rt.update(|s, tx| {
        crate::settings::fixture_transcript(
            s,
            json!({"toolCallExpansionDefaults":{"tools":{"bash":"hidden"}}}),
        );
        crate::settings::poll(s, tx);
    });
    settle(&mut rt);
    assert!(
        (top(&rt) - before).abs() < 1.0,
        "passage moved from {before} to {}",
        top(&rt)
    );
    assert!(rt.find("toggle-tool-long:4:call").is_none());
}

#[test]
fn visibility_changes_keep_prose_and_explicit_card_disclosures() {
    let mut s = crate::init();
    let row = crate::history::decode_message(&json!({
        "id":"turn","type":"assistant","time":{"completed":1},
        "content":[
            {"type":"reasoning","text":"Private reasoning"},
            {"type":"tool","name":"read","id":"r","state":{"status":"completed","input":{"filePath":"project.txt"}}},
            {"type":"tool","name":"glob","id":"g","state":{"status":"completed","input":{"pattern":"src/*"}}},
            {"type":"text","text":"Public reply"}
        ]
    })).unwrap();
    s.messages.push(row.into());
    let mut rt = Runtime::new(
        s,
        |s, _| crate::strings::with_locale("en", || message(s, 0)),
        (960.0, 800.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.02);
    assert!(rt.find("group-tool-turn:1:r").is_some());
    assert!(rt.find("toggle-tool-turn:1:r").is_none());
    assert!(rt.find("reasoning-turn:0").is_none());

    rt.update(|s, _| {
        crate::settings::fixture_transcript(
            s,
            json!({
                "toolCallExpansionDefaults":{"preset":"everything"},
                "toolGroupVisibility":"expanded", "showThinkingBlocks":true,
                "thinkingBlocksExpansion":"expanded", "toolInputsVisibility":"expanded"
            }),
        );
    });
    rt.frame(0.02);
    assert!(rt.find("toggle-tool-turn:1:r").is_some());
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Private reasoning")
    );
    let (x, y) = rt.find("toggle-tool-turn:1:r").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(rt.find("toggle-tool-turn:1:r-tool_input").is_none());

    rt.update(|s, _| {
        crate::settings::fixture_transcript(
            s,
            json!({
                "toolCallExpansionDefaults":{"preset":"nothing"}
            }),
        )
    });
    rt.frame(0.02);
    assert!(rt.find("group-tool-turn:1:r").is_none());
    assert!(rt.find("reasoning-turn:0").is_none());
    assert!(rt.accessibility_json().to_string().contains("Public reply"));

    rt.update(|s, _| {
        crate::settings::fixture_transcript(
            s,
            json!({
                "toolCallExpansionDefaults":{"preset":"everything"},
                "toolGroupVisibility":"hidden"
            }),
        )
    });
    rt.frame(0.02);
    assert!(rt.find("group-tool-turn:1:r").is_none());
    assert!(rt.find("toggle-tool-turn:1:r").is_some());
    assert!(rt.find("toggle-tool-turn:1:r-tool_input").is_none());
    assert!(rt.find("toggle-tool-turn:1:g-tool_input").is_some());
}

#[test]
fn tail_window_and_filter_header_respect_nothing_preset() {
    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "showThinkingBlocks": false,
            "systemMessagesVisibility": "hidden",
            "toolCallExpansionDefaults": { "preset": "nothing" }
        }),
    );
    assert_eq!(
        crate::settings::window_filter_header(&s).as_deref(),
        Some("tools=all;reasoning=1;system=1")
    );

    // Build 150 raw rows where only 14 are visible (7 turns of user + 9 hidden tools + assistant text).
    let mut rows = Vec::new();
    for turn in 0..7usize {
        rows.push(
            crate::history::decode_message(&json!({
                "id": format!("u-{turn:02}"),
                "type": "user",
                "text": format!("Turn {turn}")
            }))
            .unwrap()
            .into(),
        );
        for step in 0..9usize {
            rows.push(
                crate::history::decode_message(&json!({
                    "id": format!("t-{turn:02}-{step:02}"),
                    "type": "assistant",
                    "time": {"completed": 100},
                    "content": [
                        {"type": "reasoning", "text": "hidden thought"},
                        {"type": "tool", "id": format!("c-{turn}-{step}"), "name": "read", "state": {"status": "completed"}}
                    ]
                }))
                .unwrap()
                .into(),
            );
        }
        rows.push(
            crate::history::decode_message(&json!({
                "id": format!("a-{turn:02}"),
                "type": "assistant",
                "time": {"completed": 200},
                "content": [{"type": "text", "text": format!("Reply {turn}")}]
            }))
            .unwrap()
            .into(),
        );
    }
    let start = tail_start_for_visible_rows(&s, &rows, crate::chat::reader::FIRST_DRAW_ROWS);
    let kept = &rows[start..];
    let kept_visible = kept
        .iter()
        .filter(|row| row_has_visible_content(&s, row))
        .count();
    assert_eq!(
        kept_visible,
        crate::chat::reader::FIRST_DRAW_ROWS,
        "initial viewport slice must count filtered visible rows instead of raw hidden tool rows"
    );

    // Everything preset sends no window filter header.
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "showThinkingBlocks": true,
            "systemMessagesVisibility": "expanded",
            "toolCallExpansionDefaults": { "preset": "everything" }
        }),
    );
    assert_eq!(crate::settings::window_filter_header(&s), None);

    // M2: anchors honor native text_run_ordinal & tool_ordinal on server-filtered rows.
    let filtered_row: crate::history::Row = crate::history::decode_message(&json!({
        "id": "m-native-ord",
        "type": "assistant",
        "time": {"completed": 200},
        "tokens": {"input": 200, "output": 40, "reasoning": 0, "cache": {"read": 80, "write": 0}},
        "cost": 0.02,
        "priorTurnUsage": {
            "tokens": {"input": 100, "output": 20, "reasoning": 10, "cache": {"read": 50, "write": 5}},
            "cost": 0.01
        },
        "content": [
            {"type": "text", "text": "First run"},
            {"type": "text", "text": "Second run", "partIndex": 2, "textRunOrdinal": 1},
            {"type": "tool", "id": "t-bash", "name": "bash", "partIndex": 3, "toolOrdinal": 0, "state": {"status": "completed"}},
            {"type": "tool", "id": "t-edit", "name": "edit", "partIndex": 5, "toolOrdinal": 2, "state": {"status": "completed"}}
        ]
    }))
    .unwrap()
    .into();
    let blocks = crate::chat::anchors::blocks(&filtered_row, 0, true);
    let text_ords: Vec<_> = blocks
        .iter()
        .filter(|b| b.marker.kind == codenomad_client::timeline::MarkerKind::Assistant)
        .map(|b| b.marker.ordinal)
        .collect();
    let tool_ords: Vec<_> = blocks
        .iter()
        .filter(|b| b.marker.kind == codenomad_client::timeline::MarkerKind::Tool)
        .map(|b| b.marker.ordinal)
        .collect();
    assert_eq!(
        text_ords,
        vec![0, 1],
        "split text runs across stripped reasoning keep native ordinals"
    );
    assert_eq!(
        tool_ords,
        vec![0, 2],
        "tools across stripped read keep native tool ordinals"
    );
}
