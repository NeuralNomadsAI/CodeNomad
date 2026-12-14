use super::*;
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
fn system_context_uses_native_text_and_visibility_without_hiding_compaction() {
    let system = crate::history::decode_message(&json!({
        "type":"system", "id":"native", "text":"Context update *as written*"
    }))
    .unwrap();
    let compaction = crate::history::decode_message(&json!({
        "type":"compaction", "id":"compact", "summary":"Native compacted summary"
    }))
    .unwrap();
    let mut s = crate::init();
    s.messages = vec![system.into(), compaction.into()];
    let mut rt = Runtime::new(
        s,
        |s, _| {
            crate::strings::with_locale("en", || col().child(message(s, 0)).child(message(s, 1)))
        },
        (960.0, 800.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.02);
    assert!(rt.find("context-native").is_none());
    assert!(rt.find("context-compact").is_some());
    rt.update(|s, _| {
        crate::settings::fixture_transcript(s, json!({"systemMessagesVisibility":"collapsed"}))
    });
    rt.frame(0.02);
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("Context update *as written*")
    );
    let (x, y) = rt.find("toggle-context-native").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("Context update *as written*") && tree.contains("Native compacted summary")
    );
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

    // Single reasoning-only message: ONE compact line, inline agent/model meta, no speaker header above.
    assert!(rt.find("copy-message-r-only").is_none());
    assert!(rt.find("fork-message-r-only").is_none());
    let elements = rt.elements();
    let msg_row = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("r-only"))
        .expect("reasoning-only row");
    assert!(
        msg_row.rect[3] > 0.0 && msg_row.rect[3] <= 42.0,
        "reasoning-only message must fit on one compact line without an extra speaker header: {:?}",
        msg_row.rect
    );
    let toggle = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("toggle-reasoning-r-only:0"))
        .expect("reasoning toggle");
    let meta_node = elements
        .iter()
        .find(|el| {
            el.path.starts_with(&toggle.path)
                && el.text.as_deref() == Some("Build • Fable 5.2 • high")
        })
        .expect("inline agent/model meta inside single reasoning line");
    assert!(
        (meta_node.rect[1] - toggle.rect[1]).abs() <= 16.0,
        "agent/model meta must sit on the same compact line as Thinking: toggle={:?} meta={:?}",
        toggle.rect,
        meta_node.rect
    );

    // Multi-step reasoning group: shows `· Build • Fable 5.2 • high` on group header, not on sub-cards.
    assert!(rt.find("copy-message-r-group").is_none());
    let group_toggle = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("toggle-reasoning-r-group:0"))
        .expect("reasoning group toggle");
    assert!(
        elements.iter().any(|el| {
            el.path.starts_with(&group_toggle.path)
                && el.text.as_deref() == Some("· Build • Fable 5.2 • high")
        }),
        "multi-step reasoning group header must display inline agent/model meta"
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
        assert!(
            row.rect[3] <= 0.5,
            "100% filtered message {hidden_id} must occupy zero height without an orphan header: {:?}",
            row.rect
        );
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

#[test]
fn message_and_reasoning_actions_hide_at_rest_and_reveal_on_hover_focus_and_touch() {
    let build_state = || {
        let mut s = crate::init();
        let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        s.transcript_display.messages.bind(backend);
        crate::settings::fixture_transcript(
            &mut s,
            json!({
                "showThinkingBlocks": true,
                "thinkingBlocksExpansion": "collapsed"
            }),
        );
        let reasoning_only = crate::history::decode_message(&json!({
            "id": "m-reason",
            "type": "assistant",
            "time": {"completed": 2000},
            "content": [
                {"type": "reasoning", "text": "Inspect behavior"}
            ]
        }))
        .unwrap();
        let answer = crate::history::decode_message(&json!({
            "id": "m-answer",
            "type": "assistant",
            "time": {"completed": 3000},
            "content": [
                {"type": "text", "text": "Final answer."}
            ]
        }))
        .unwrap();
        s.messages = vec![reasoning_only.into(), answer.into()];
        s.phase = crate::Phase::Ready;
        s
    };

    let parent_opacity = |rt: &Runtime<State>, key: &str| {
        let elements = rt.elements();
        let btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing button {key}"));
        let parent = btn.path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        elements
            .iter()
            .find(|el| el.path == parent)
            .unwrap_or_else(|| panic!("missing action group parent for {key}"))
            .opacity
    };

    fn render_rows(s: &State, cx: &mut rune::Cx<State>, touch: bool) -> El {
        let layout = rune_theme_codenomad::interruption::session_layout(
            cx, false, false, false, false, false, false, None, None,
        );
        crate::strings::with_locale("en", || {
            rune_theme_codenomad::layout::render(cx, |_| {
                rune_theme_codenomad::interruption::history(layout).child(super::rows(s, touch))
            })
        })
    }

    // Desktop mode: hidden at rest, revealed on pointer hover and keyboard focus.
    let mut rt = Runtime::new(
        build_state(),
        |s, cx| render_rows(s, cx, false),
        (960.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.poll = Some(crate::poll);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_move(950.0, 790.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        parent_opacity(&rt, "copy-reasoning-m-reason:0"),
        0.0,
        "reasoning actions must be hidden at rest on desktop"
    );
    assert_eq!(
        parent_opacity(&rt, "copy-message-m-answer"),
        0.0,
        "message header actions must be hidden at rest on desktop"
    );

    // Hover reasoning header -> reveals reasoning actions, keeps message actions hidden.
    let (rx, ry) = rt.find("toggle-reasoning-m-reason:0").unwrap();
    rt.pointer_move(rx, ry);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        parent_opacity(&rt, "copy-reasoning-m-reason:0"),
        1.0,
        "hovering reasoning header must reveal reasoning actions"
    );
    assert_eq!(parent_opacity(&rt, "copy-message-m-answer"), 0.0);

    // Hover message card -> reveals message header actions.
    let (mx, my) = rt.find("fragment-m-answer:0").unwrap();
    rt.pointer_move(mx, my);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        parent_opacity(&rt, "copy-message-m-answer"),
        1.0,
        "hovering message card must reveal message header actions"
    );

    // Move pointer away, then focus via keyboard -> reveals actions without hover.
    rt.pointer_move(950.0, 790.0);
    rt.frame(1.0);
    assert_eq!(parent_opacity(&rt, "copy-message-m-answer"), 0.0);
    assert_eq!(parent_opacity(&rt, "copy-reasoning-m-reason:0"), 0.0);

    rt.update(|_, tx| tx.focus("toggle-reasoning-m-reason:0", true));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        parent_opacity(&rt, "copy-reasoning-m-reason:0"),
        1.0,
        "keyboard focus on reasoning header must reveal its actions"
    );

    rt.update(|_, tx| tx.focus("copy-message-m-answer", true));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        parent_opacity(&rt, "copy-message-m-answer"),
        1.0,
        "keyboard focus on message action must reveal header actions"
    );

    // Touch mode: always visible at rest.
    let mut touch_rt = Runtime::new(
        build_state(),
        |s, cx| render_rows(s, cx, true),
        (960.0, 800.0),
        Env::new(true, 1.0),
    );
    touch_rt.poll = Some(crate::poll);
    for _ in 0..8 {
        touch_rt.frame(1.0 / 60.0);
    }
    touch_rt.pointer_move(950.0, 790.0);
    touch_rt.frame(1.0 / 60.0);
    assert_eq!(
        parent_opacity(&touch_rt, "copy-reasoning-m-reason:0"),
        1.0,
        "touch mode must keep reasoning actions visible at rest"
    );
    assert_eq!(
        parent_opacity(&touch_rt, "copy-message-m-answer"),
        1.0,
        "touch mode must keep message actions visible at rest"
    );
}

#[test]
fn message_header_focused_recognizes_speak_and_menu_trigger_keys() {
    assert_eq!(
        super::super::actions::message_header_focus_owner("copy-message-m1"),
        Some("m1")
    );
    assert_eq!(
        super::super::actions::message_header_focus_owner("speak-message-m1"),
        Some("m1")
    );
    assert_eq!(
        super::super::actions::message_header_focus_owner("message-actions-m1"),
        Some("m1")
    );
    assert_eq!(
        super::super::actions::message_header_focus_owner("message-actions-m1:trigger"),
        Some("m1")
    );
    assert_eq!(
        super::super::actions::message_header_focus_owner("unrelated-m1"),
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
fn system_and_synthetic_messages_respect_visibility_and_never_render_empty_assistant_header() {
    let system_msg = crate::history::decode_message(&json!({
        "id": "m-sys",
        "type": "system",
        "description": "Instructions updated: AGENTS.md",
        "text": "<system-update>\nFollow the updated instructions.\n</system-update>",
        "time": {"created": 1_795_948_320_000u64}
    }))
    .unwrap();
    let bg_result = crate::history::decode_message(&json!({
        "id": "m-bg",
        "type": "synthetic",
        "text": "<background-result kind=\"shell\" id=\"sh_1\" state=\"completed\">\nBuild green\n</background-result>",
        "time": {"created": 1_795_948_321_000u64}
    }))
    .unwrap();
    let idle_msg = crate::history::decode_message(&json!({
        "id": "m-idle",
        "type": "idle",
        "time": {"created": 1_795_948_322_000u64}
    }))
    .unwrap();

    let mut s = crate::init();
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.record_message_created("m-sys", 1_795_948_320_000);
    backend.record_message_created("m-bg", 1_795_948_321_000);
    backend.record_message_created("m-idle", 1_795_948_322_000);
    s.transcript_display.messages.bind(backend);
    s.messages = vec![system_msg.into(), bg_result.into(), idle_msg.into()];
    s.phase = crate::Phase::Ready;

    // 1. Default / hidden: System hidden -> nothing rendered at all (no empty "Assistant" header).
    crate::settings::fixture_transcript(&mut s, json!({"systemMessagesVisibility": "hidden"}));
    let mut rt = Runtime::new(
        s,
        |s, cx| {
            crate::strings::with_locale("en", || {
                rune_theme_codenomad::layout::render(cx, |_| {
                    col()
                        .full_width()
                        .children((0..s.messages.len()).map(|i| message(s, i)))
                })
            })
        },
        (960.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.02);
    let hidden_tree = rt.accessibility_json().to_string();
    assert!(
        !hidden_tree.contains("Assistant"),
        "hidden system/synthetic/idle rows must never render an empty Assistant header: {hidden_tree}"
    );
    assert!(
        !hidden_tree.contains("Instructions updated"),
        "hidden system message must not render its description"
    );
    assert!(rt.find("context-m-sys").is_none());
    assert!(rt.find("toggle-context-m-sys").is_none());
    for id in ["m-sys", "m-bg", "m-idle"] {
        let row = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(id))
            .unwrap_or_else(|| panic!("row {id} missing"));
        assert_eq!(
            row.rect[3], 0.0,
            "hidden row {id} must occupy zero height, got {}",
            row.rect[3]
        );
    }

    // 2. Visible (collapsed): shows System label + description without Assistant header; expands on click.
    rt.update(|s, _| {
        crate::settings::fixture_transcript(s, json!({"systemMessagesVisibility": "collapsed"}));
    });
    rt.frame(0.02);
    let collapsed_tree = rt.accessibility_json().to_string();
    assert!(
        collapsed_tree.contains("System")
            && collapsed_tree.contains("Instructions updated: AGENTS.md"),
        "visible system message must show System label and description: {collapsed_tree}"
    );
    assert!(
        !collapsed_tree.contains("Assistant"),
        "system/synthetic/idle rows must never render an Assistant speaker header: {collapsed_tree}"
    );
    assert!(
        !collapsed_tree.contains("Follow the updated instructions."),
        "collapsed system message must hide its body until expanded"
    );

    let (x, y) = rt.find("toggle-context-m-sys").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    let expanded_tree = rt.accessibility_json().to_string();
    assert!(
        expanded_tree.contains("Follow the updated instructions."),
        "expanding system card must reveal its text body: {expanded_tree}"
    );
    let expanded_els = rt.elements();
    let sys_row = expanded_els
        .iter()
        .find(|el| el.key.as_deref() == Some("m-sys"))
        .expect("system row");
    let sys_card = expanded_els
        .iter()
        .find(|el| el.key.as_deref() == Some("context-m-sys"))
        .expect("system card");
    assert!(
        (sys_card.rect[0] - sys_row.rect[0]).abs() <= 1.0
            && (sys_card.rect[2] - sys_row.rect[2]).abs() <= 1.0,
        "system card must sit flush inside its row without outer margin: row={:?} card={:?}",
        sys_row.rect,
        sys_card.rect
    );
    let text_el = expanded_els
        .iter()
        .find(|el| {
            el.text
                .as_deref()
                .is_some_and(|txt| txt.contains("Follow the updated instructions."))
        })
        .expect("expanded system text element");
    let filled_body_wrappers = expanded_els
        .iter()
        .filter(|el| {
            el.path.starts_with(&sys_card.path)
                && el.path != sys_card.path
                && text_el.path.starts_with(&el.path)
                && el.fill.a > 0.0
        })
        .count();
    assert_eq!(
        filled_body_wrappers, 1,
        "expanded system card must have a single filled body without nested code framing"
    );
    assert!(
        !expanded_tree.contains("Assistant"),
        "synthetic/idle rows must remain hidden with no Assistant header"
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
                rune_theme_codenomad::interruption::history(layout).child(super::rows(s, false))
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

    // Pointer focus (by_keys = false) on segment 1's copy button reveals only segment 1's actions.
    let parent_opacity = |rt: &Runtime<State>, key: &str| {
        let elements = rt.elements();
        let btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing button {key}"));
        let parent = btn.path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        elements
            .iter()
            .find(|el| el.path == parent)
            .unwrap_or_else(|| panic!("missing action parent for {key}"))
            .opacity
    };
    rt.pointer_move(950.0, 890.0);
    rt.frame(1.0);
    assert_eq!(parent_opacity(&rt, "copy-message-m-split"), 0.0);
    assert_eq!(parent_opacity(&rt, "copy-message-m-split-seg-1"), 0.0);
    rt.update(|_, tx| tx.focus("copy-message-m-split-seg-1", false));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        parent_opacity(&rt, "copy-message-m-split-seg-1"),
        1.0,
        "pointer focus on segment 1 action must reveal segment 1 header actions"
    );
    assert_eq!(
        parent_opacity(&rt, "copy-message-m-split"),
        0.0,
        "focusing segment 1 must not reveal segment 0 actions"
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

#[test]
fn idle_boundary_shell_is_unpainted_not_bookmarked_and_ignored_by_get_last_reply() {
    let real_reply: crate::history::Row = crate::history::decode_message(&json!({
        "id": "m-reply",
        "type": "assistant",
        "time": {"created": 100, "completed": 110},
        "content": [{"type": "text", "text": "Actual assistant answer"}]
    }))
    .unwrap()
    .into();
    let boundary: crate::history::Row = crate::history::decode_message(&json!({
        "id": "m-boundary",
        "type": "idle",
        "time": {"created": 120}
    }))
    .unwrap()
    .into();

    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    // 1. Hidden control row is not painted, has no visible content, and emits no rail markers.
    assert!(!super::paints_message(&s, &boundary));
    assert!(!super::row_has_visible_content(&s, &boundary));
    assert!(crate::chat::anchors::blocks(&boundary, 0, false).is_empty());

    // 2. Oldest / Before page installation skips the idle boundary row when choosing a bookmark.
    let (reader, _lane) = crate::chat::reader::Reader::open();
    s.reader = Some(reader);
    s.messages = vec![boundary.clone(), real_reply.clone()];
    let oldest_page = crate::history::Page {
        rows: vec![boundary.clone(), real_reply.clone()],
        older: None,
        newer: Some(json!({"kind": "after", "messageID": "m-reply"})),
        running: false,
        user_file_references: false,
    };
    crate::chat::reader::install_page(
        &mut s,
        oldest_page,
        Some(codenomad_client::transport::HistoryEdge::Oldest),
    );
    assert_eq!(
        s.reader.as_ref().unwrap().bookmark(),
        &crate::chat::reading::Bookmark::Message {
            id: "m-reply".into(),
            offset: 0.0,
        },
        "Oldest page bookmark must skip the idle boundary shell"
    );

    let before_page = crate::history::Page {
        rows: vec![boundary.clone(), real_reply.clone()],
        older: Some(json!({"kind": "before", "messageID": "m-boundary"})),
        newer: Some(json!({"kind": "after", "messageID": "m-reply"})),
        running: false,
        user_file_references: false,
    };
    crate::chat::reader::install_page(
        &mut s,
        before_page,
        Some(codenomad_client::transport::HistoryEdge::Before),
    );
    assert_eq!(
        s.reader.as_ref().unwrap().bookmark(),
        &crate::chat::reading::Bookmark::Message {
            id: "m-reply".into(),
            offset: 0.0,
        },
        "Before page bookmark must skip the idle boundary shell"
    );

    // 3. GetLastReply ignores a trailing idle boundary shell and returns the real assistant reply.
    s.messages = vec![real_reply, boundary];
    let payload: serde_json::Value = serde_json::from_str(
        &crate::composer::live_voice::last_reply_tool_for_test(&mut s),
    )
    .unwrap();
    assert_eq!(payload["text"], "Actual assistant answer");
}
