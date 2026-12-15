use super::*;

#[test]
fn audit_chat_prior_turn_usage_does_not_split_adjacent_tools() {
    use serde_json::json;
    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility":"collapsed"}));
    let rows: Vec<Row> = [
        json!({"id":"a","type":"assistant","time":{"completed":1},
            "priorTurnUsage":{"tokens":{"input":10}},
            "content":[{"type":"tool","id":"r","name":"read","state":{"status":"completed"}}]}),
        json!({"id":"b","type":"assistant","time":{"completed":2},
            "content":[{"type":"tool","id":"g","name":"grep","state":{"status":"completed"}}]}),
    ]
    .into_iter()
    .map(|value| crate::history::decode_message(&value).unwrap().into())
    .collect();
    assert_eq!(
        Groups::project_with_steps(&s, &rows, true, None).collapsed_target(&s, 1, 0),
        Some(("a".into(), "group-tool-a:1:r".into()))
    );
}

#[test]
fn a_pending_tool_stays_out_of_both_collapsed_group_kinds() {
    use serde_json::json;
    crate::platform::block_on(async {
        let mut s = crate::init();
        crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility":"collapsed"}));
        let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let mut agent = crate::agent::Ui::new(crate::agent::start(backend, s.wake.clone()));
        agent.permissions = crate::agent_api::permissions(
            &json!({"data":[{
                "id":"permission","sessionID":"session","action":"read","resources":[],
                "source":{"type":"tool","id":"pending","messageID":"step"}
            }]}),
            "session",
        )
        .unwrap();
        s.agent = Some(agent);
        for name in ["bash", "read"] {
            let content = ["a", "b", "pending", "c", "d"].map(|id| {
                json!({"type":"tool","id":id,"name":name,"state":{"status":"completed","input":{}}})
            });
            let row: Row = crate::history::decode_message(
                &json!({"id":"step","type":"assistant","content":content}),
            )
            .unwrap()
            .into();
            let groups = Groups::project_with_steps(&s, std::slice::from_ref(&row), true, None);
            assert_eq!(
                groups
                    .collapsed_target(&s, 0, 0)
                    .as_ref()
                    .map(|(_, k)| k.as_str()),
                Some("group-tool-step:1:a")
            );
            assert!(groups.collapsed_target(&s, 0, 2).is_none());
            assert_eq!(
                groups
                    .collapsed_target(&s, 0, 4)
                    .as_ref()
                    .map(|(_, k)| k.as_str()),
                Some("group-tool-step:1:c")
            );
        }
    });
}

#[test]
fn a_hidden_message_with_parts_gap_splits_adjacent_groups() {
    use serde_json::json;
    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolGroupVisibility": "collapsed",
            "toolCallExpansionDefaults": {"tools": {"grep": "hidden"}}
        }),
    );
    let hidden_parts: Vec<_> = (0..(super::super::transcript::PART_LIMIT + 10))
        .map(|i| json!({"type":"tool","id":format!("g{i}"),"name":"grep","state":{"status":"completed","input":{}}}))
        .collect();
    let rows: Vec<Row> = [
        json!({"id":"m0","type":"assistant","content":[
            {"type":"tool","id":"r0","name":"read","state":{"status":"completed","input":{}}}
        ]}),
        json!({"id":"m1","type":"assistant","content":hidden_parts}),
        json!({"id":"m2","type":"assistant","content":[
            {"type":"tool","id":"r1","name":"read","state":{"status":"completed","input":{}}}
        ]}),
    ]
    .into_iter()
    .map(|value| crate::history::decode_message(&value).unwrap().into())
    .collect();

    let groups = Groups::project_with_steps(&s, &rows, true, None);
    assert!(
        groups.collapsed_target(&s, 0, 0).is_none(),
        "visible parts-gap in m1 must break grouping between m0 and m2"
    );
    assert!(
        groups.collapsed_target(&s, 2, 0).is_none(),
        "visible parts-gap in m1 must prevent m2 from continuing m0's group"
    );

    // Positive control: once all hidden parts in m1 are revealed (head >= tail), the gap disappears
    // and the hidden-only message becomes transparent so m0 and m2 group together.
    let revealed = Groups::project_with_steps(&s, &rows, true, Some((1, 1)));
    assert_eq!(
        revealed
            .collapsed_target(&s, 2, 0)
            .as_ref()
            .map(|(m, k)| (m.as_str(), k.as_str())),
        Some(("m0", "group-tool-m0:2:r0"))
    );
}

#[test]
fn cross_message_technical_groups_collect_all_members_case_insensitively() {
    use serde_json::json;
    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility": "collapsed"}));
    let rows: Vec<Row> = [
        json!({"id":"m0","type":"assistant","time":{"completed":1},"content":[
            {"type":"tool","id":"r0","name":"Read","state":{"status":"completed","input":{}}}
        ]}),
        json!({"id":"m1","type":"assistant","time":{"completed":2},"content":[
            {"type":"tool","id":"g1","name":"GREP","state":{"status":"completed","input":{}}},
            {"type":"tool","id":"s0","name":"Bash","state":{"status":"completed","input":{"command":"ls"}}}
        ]}),
        json!({"id":"m2","type":"assistant","time":{"completed":3},"content":[
            {"type":"tool","id":"s1","name":"shell","state":{"status":"running","input":{"command":"pwd"}}}
        ]}),
    ]
    .into_iter()
    .map(|value| crate::history::decode_message(&value).unwrap().into())
    .collect();
    let groups = Groups::project_with_steps(&s, &rows, true, None);
    let exp = groups.get(0, 0).expect("exploration group across m0/m1");
    assert_eq!(exp.summary.count, 2);
    assert_eq!(exp.summary.reads, 1);
    assert!(exp.summary.all_completed);
    assert_eq!(exp.summary.members.len(), 2);
    assert_eq!(exp.summary.members[0].message_id, "m0");
    assert_eq!(exp.summary.members[1].message_id, "m1");

    let sh = groups.get(1, 1).expect("shell group across m1/m2");
    assert_eq!(sh.summary.count, 2);
    assert!(sh.summary.running_tools);
    assert_eq!(sh.summary.members.len(), 2);
}

#[test]
fn groups_project_caches_across_neutral_deltas_and_invalidates_on_structural_changes() {
    use codenomad_client::{
        bounded,
        content::{ReasoningEvent, TextEvent},
        transport::Event,
    };
    use serde_json::json;

    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolGroupVisibility": "collapsed",
            "showThinkingBlocks": true
        }),
    );
    s.messages = vec![
        crate::history::decode_message(&json!({
            "id": "m0",
            "type": "assistant",
            "content": [
                {"type": "reasoning", "text": "**Investigating**\n\nInitial thought"},
                {"type": "text", "text": "Initial answer"}
            ]
        }))
        .unwrap()
        .into(),
    ];
    let (tx, rx) = bounded(16);
    s.incoming = Some(rx);

    let g0 = Groups::project(&s);
    assert!(
        g0.get(0, 0).is_some(),
        "visible reasoning part must be projected into Groups"
    );
    let g1 = Groups::project(&s);
    assert!(Rc::ptr_eq(&g0, &g1), "repeated calls must reuse Rc<Groups>");

    // Group-neutral streaming deltas (existing non-empty text, same reasoning title & visibility)
    // must keep the cached Rc<Groups> without recomputing.
    tx.try_send(Event::Text(
        "m0".into(),
        TextEvent::Delta {
            ordinal: Some(0),
            text: " more prose".into(),
        },
    ))
    .unwrap();
    tx.try_send(Event::Reasoning(
        "m0".into(),
        ReasoningEvent::Delta {
            ordinal: 0,
            text: " more detail".into(),
        },
    ))
    .unwrap();
    assert!(crate::chat::events::poll_chat(&mut s, 16));
    let g2 = Groups::project(&s);
    assert!(
        Rc::ptr_eq(&g0, &g2),
        "group-neutral streaming deltas must hit the Groups::project cache"
    );

    // Changing transcript visibility settings must invalidate the cache.
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolGroupVisibility": "hidden",
            "showThinkingBlocks": true
        }),
    );
    let g3 = Groups::project(&s);
    assert!(
        !Rc::ptr_eq(&g0, &g3),
        "changing transcript visibility mask must invalidate Groups::project cache"
    );
}

#[test]
fn manually_expanded_tool_stays_open_when_subsequent_tool_forms_a_group() {
    use rune::{Env, Runtime};
    use serde_json::json;

    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolGroupVisibility": "collapsed",
            "toolCallExpansionDefaults": {"preset": "balanced", "tools": {"read": "collapsed"}}
        }),
    );
    let first = crate::history::decode_message(&json!({
        "id": "m0",
        "type": "assistant",
        "content": [
            {
                "type": "tool",
                "id": "r0",
                "name": "read",
                "state": {
                    "status": "completed",
                    "input": {"filePath": "src/lib.rs"},
                    "content": [{"type": "text", "text": "FIRST_TOOL_BODY"}]
                }
            }
        ]
    }))
    .unwrap();
    s.phase = crate::Phase::Streaming;
    s.messages.push(first.into());

    let mut rt = Runtime::new(
        s,
        |s, _| {
            crate::strings::with_locale("en", || {
                rune::col().children(
                    (0..s.messages.len()).map(|i| super::super::transcript::message(s, i)),
                )
            })
        },
        (960.0, 800.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.02);

    // Single tool starts collapsed standalone.
    assert!(rt.find("toggle-group-tool-m0:2:r0").is_none());
    let (x, y) = rt
        .find("toggle-tool-m0:2:r0")
        .expect("standalone read card");
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("FIRST_TOOL_BODY")
    );

    // Manually expand the standalone tool.
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("FIRST_TOOL_BODY"),
        "standalone tool must expand on click"
    );

    // A second consecutive read tool arrives in the next assistant step, forming a group.
    rt.update(|s, _| {
        let second = crate::history::decode_message(&json!({
            "id": "m1",
            "type": "assistant",
            "content": [
                {
                    "type": "tool",
                    "id": "r1",
                    "name": "read",
                    "state": {
                        "status": "completed",
                        "input": {"filePath": "src/main.rs"},
                        "content": [{"type": "text", "text": "SECOND_TOOL_BODY"}]
                    }
                }
            ]
        }))
        .unwrap();
        s.messages.push(second.into());
        s.revision += 1;
    });
    rt.frame(0.02);

    // The newly formed group must stay expanded so the manually opened first tool remains visible,
    // while the newly arrived second tool stays collapsed by default.
    assert!(rt.find("toggle-group-tool-m0:2:r0").is_some());
    assert!(rt.find("toggle-tool-m0:2:r0").is_some());
    assert!(rt.find("toggle-tool-m1:2:r1").is_some());
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("FIRST_TOOL_BODY"),
        "manually expanded tool must not collapse when a second tool forms a group"
    );
    assert!(
        !tree.contains("SECOND_TOOL_BODY"),
        "newly grouped sibling must keep its default collapsed state"
    );

    // Collapsing the inner tool card right after auto-opening (before any click on the group
    // header) must keep the outer group expanded so the sibling remains visible.
    let (tx, ty) = rt.find("toggle-tool-m0:2:r0").unwrap();
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.02);
    assert!(
        rt.find("toggle-tool-m0:2:r0").is_some() && rt.find("toggle-tool-m1:2:r1").is_some(),
        "collapsing an inner tool card before toggling the group header must keep the outer group expanded"
    );
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("FIRST_TOOL_BODY"),
        "inner tool card body must collapse when toggled"
    );

    // Re-expand the inner tool card, then explicitly collapse the group header: group collapse
    // must override earlier member expansion.
    let (tx, ty) = rt.find("toggle-tool-m0:2:r0").unwrap();
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.02);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("FIRST_TOOL_BODY")
    );
    let (gx, gy) = rt.find("toggle-group-tool-m0:2:r0").unwrap();
    rt.pointer_down(gx, gy);
    rt.pointer_up(gx, gy);
    rt.frame(0.02);
    assert!(
        rt.find("toggle-tool-m0:2:r0").is_none(),
        "explicit group collapse must win over earlier member tool expansion"
    );

    // Re-expanding the group and collapsing the inner tool card must still keep the group open.
    let (gx, gy) = rt.find("toggle-group-tool-m0:2:r0").unwrap();
    rt.pointer_down(gx, gy);
    rt.pointer_up(gx, gy);
    rt.frame(0.02);
    let (tx, ty) = rt.find("toggle-tool-m0:2:r0").unwrap();
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.02);
    assert!(
        rt.find("toggle-tool-m0:2:r0").is_some() && rt.find("toggle-tool-m1:2:r1").is_some(),
        "collapsing an inner tool card must keep the outer group expanded"
    );
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("FIRST_TOOL_BODY"),
        "inner tool card body must collapse when toggled"
    );
}

#[test]
fn collapsed_standalone_tool_stays_collapsed_when_subsequent_tool_forms_a_group() {
    use serde_json::json;

    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility": "collapsed"}));
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "m0",
            "type": "assistant",
            "content": [
                {"type": "tool", "id": "r0", "name": "read", "state": {"status": "completed", "input": {"filePath": "a.rs"}}}
            ]
        }))
        .unwrap()
        .into(),
    );
    let key = tools::tool_key("m0", "r0");
    Display::set_expanded(&mut s, &key, true);
    Display::set_expanded(&mut s, &key, false);

    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "m1",
            "type": "assistant",
            "content": [
                {"type": "tool", "id": "r1", "name": "read", "state": {"status": "completed", "input": {"filePath": "b.rs"}}}
            ]
        }))
        .unwrap()
        .into(),
    );
    s.revision += 1;
    let groups = Groups::project(&s);
    let chunk = groups.get(0, 0).expect("exploration group");
    assert!(
        !chunk.expanded(&s),
        "closing a standalone tool before a second tool arrives must leave the new group collapsed"
    );
}

#[test]
fn collapsing_inner_card_in_default_expanded_group_keeps_group_open() {
    use serde_json::json;

    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility": "expanded"}));
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "m0",
            "type": "assistant",
            "content": [
                {"type": "tool", "id": "b0", "name": "bash", "state": {"status": "completed", "input": {"command": "ls"}}},
                {"type": "tool", "id": "b1", "name": "bash", "state": {"status": "completed", "input": {"command": "pwd"}}}
            ]
        }))
        .unwrap()
        .into(),
    );
    let groups = Groups::project(&s);
    let chunk = groups.get(0, 0).expect("shell group");
    assert!(chunk.expanded(&s));

    Display::set_expanded(&mut s, &tools::tool_key("m0", "b0"), false);
    let b1 = tools::tool_key("m0", "b1");
    Display::set_expanded(&mut s, &b1, true);
    Display::set_expanded(&mut s, &b1, false);
    assert!(
        chunk.expanded(&s),
        "collapsing a member tool must not collapse a default-expanded group"
    );

    crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility": "collapsed"}));
    assert!(
        !chunk.expanded(&s),
        "opening and closing a member inside a default-expanded group must not pin the group open"
    );
}

#[test]
fn toggling_inner_card_during_search_hit_does_not_pin_collapsed_group_open() {
    use codenomad_client::search::Hit;
    use serde_json::json;

    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility": "collapsed"}));
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "m0",
            "type": "assistant",
            "content": [
                {"type": "tool", "id": "r0", "name": "read", "state": {"status": "completed", "input": {"filePath": "a.rs"}}},
                {"type": "tool", "id": "r1", "name": "read", "state": {"status": "completed", "input": {"filePath": "b.rs"}}}
            ]
        }))
        .unwrap()
        .into(),
    );

    let r0 = tools::tool_key("m0", "r0");
    let r1 = tools::tool_key("m0", "r1");
    let group_keys = vec![format!("group-{r0}"), format!("group-{r1}")];
    Display::set_group_expanded(&mut s, &group_keys, false);

    s.transcript_display.search_highlight = Some(crate::chat::search_hit::SearchHit::new(
        &Hit {
            session: "s1".into(),
            message: "m0".into(),
            role: "assistant".into(),
            kind: SearchKind::Tool,
            part: 0,
            excerpt: "a.rs".into(),
        },
        "a.rs",
        false,
    ));
    s.revision += 1;

    let during_search = Groups::project(&s);
    assert!(
        during_search
            .get(0, 0)
            .expect("group during search")
            .expanded(&s),
        "search hit must temporarily reveal the collapsed group"
    );

    // Open and close a sibling card while search holds the group open.
    Display::set_expanded(&mut s, &r1, true);
    Display::set_expanded(&mut s, &r1, false);

    // Clearing the search highlight must return the group to its collapsed state.
    s.transcript_display.search_highlight = None;
    s.revision += 1;
    let after_search = Groups::project(&s);
    assert!(
        !after_search
            .get(0, 0)
            .expect("group after search")
            .expanded(&s),
        "toggling a sibling card during search must not pin a collapsed group open"
    );
}

#[test]
fn tool_group_actions_reveal_at_rest_below_narrow_breakpoint() {
    use rune::{Env, Runtime};
    use rune_theme_codenomad::layout::Layout;
    use serde_json::json;

    let make_state = || {
        let mut s = crate::init();
        let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        s.transcript_display.messages.bind(backend);
        s.phase = crate::Phase::Ready;
        crate::settings::fixture_transcript(&mut s, json!({"toolGroupVisibility": "collapsed"}));
        s.messages = vec![
            crate::history::decode_message(&json!({
                "id": "m0",
                "type": "assistant",
                "time": {"completed": 10},
                "content": [
                    {"type": "tool", "id": "r0", "name": "read", "state": {"status": "completed"}},
                    {"type": "tool", "id": "g0", "name": "grep", "state": {"status": "completed"}}
                ]
            }))
            .unwrap()
            .into(),
        ];
        s
    };
    let delete_key = format!("delete-group-{}", tools::tool_key("m0", "r0"));
    let parent_opacity = |rt: &Runtime<State>| {
        let elements = rt.elements();
        let btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(delete_key.as_str()))
            .unwrap_or_else(|| panic!("missing group delete button {delete_key}"));
        let parent = btn.path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        elements
            .iter()
            .find(|el| el.path == parent)
            .expect("missing group action container")
            .opacity
    };
    let render = |s: &State, cx: &mut rune::Cx<State>| {
        crate::strings::with_locale("en", || {
            crate::settings::render(s, cx, |cx| {
                crate::shell::view(s, cx, |s, _| {
                    rune::col()
                        .full_width()
                        .child(super::super::transcript::message(s, 0))
                })
            })
        })
    };

    let mut wide = Runtime::new(make_state(), render, (1280.0, 320.0), Env::new(true, 1.0));
    wide.frame(0.0);
    wide.frame(0.0);
    wide.pointer_move(1200.0, 300.0);
    wide.frame(0.0);
    assert!(wide.state.shell.width() >= crate::shell::breakpoints::NARROW_VIEWPORT);
    assert_eq!(
        parent_opacity(&wide),
        0.0,
        "desktop tool-group actions stay hidden at rest"
    );

    let mut narrow = Runtime::new(make_state(), render, (390.0, 640.0), Env::new(true, 1.0));
    narrow.frame(0.0);
    narrow.frame(0.0);
    narrow.pointer_move(380.0, 620.0);
    narrow.frame(0.0);
    assert!(crate::shell::breakpoints::is_narrow_viewport(
        narrow.state.shell.width()
    ));
    assert_eq!(
        parent_opacity(&narrow),
        1.0,
        "narrow layout must reveal tool-group actions at rest"
    );
}
