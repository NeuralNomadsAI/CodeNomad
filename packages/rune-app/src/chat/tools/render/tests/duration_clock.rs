use crate::{
    Phase, chat::actions::Display, init, platform::storage::unix_millis, strings::with_locale,
};
use rune::{Env, Runtime};
use serde_json::json;

#[test]
fn running_tool_duration_ticks_through_view_memo_and_stops_when_settled() {
    let start = unix_millis().saturating_sub(65_000);
    let row = crate::history::decode_message(&json!({
        "type":"assistant","id":"live","content":[
            {"type":"tool","id":"cmd","name":"bash","time":{"ran":start},
             "state":{"status":"running","input":{"command":"sleep 90"},
                      "metadata":{"output":"LIVE_BASH_PREVIEW"}}}
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Streaming;
    let key = super::super::tool_key("live", "cmd");
    crate::chat::actions::Display::set_expanded(&mut state, &key, true);
    state.messages = vec![row.into()];
    let mut rt = Runtime::new(
        state,
        |s, _| {
            with_locale("en", || {
                rune::col().children(s.messages.iter().flat_map(|row| {
                    row.parts.iter().filter_map(|part| {
                        let crate::content::Part::Tool(tool) = part else {
                            return None;
                        };
                        Some(super::super::view(s, &row.id, tool, false))
                    })
                }))
            })
        },
        (1160.0, 820.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("1m 0"), "{tree}");
    let mut ticked = false;
    rt.update(|s, tx| ticked = Display::poll(s, false, 0.01, tx));
    assert!(!ticked);
    assert!(rt.wake_deadline().is_some());
    let before = rt.state.transcript_display.tool_clock.epoch();
    rt.update(|s, tx| ticked = Display::poll(s, false, 0.5, tx));
    assert!(!ticked);
    assert_eq!(rt.state.transcript_display.tool_clock.epoch(), before);
    rt.update(|s, tx| ticked = Display::poll(s, false, 1.1, tx));
    assert!(ticked);
    assert!(rt.state.transcript_display.tool_clock.epoch() > before);
    rt.frame(1.1);
    let key = super::super::tool_key("live", "cmd");
    let toggle_key = format!("toggle-{key}");
    rt.update(|_, tx| tx.focus(&toggle_key, true));
    rt.frame(1.15);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some(toggle_key.as_str())));
    // Speculative search probe for a completed version of the same tool must not retire the live clock.
    let completed_probe = crate::history::decode_message(&json!({
        "type":"assistant","id":"live","time":{"completed":start + 66_000},"content":[
            {"type":"tool","id":"cmd","name":"bash","time":{"ran":start,"completed":start + 66_000},
             "state":{"status":"completed","input":{"command":"sleep 90"}}}
        ]
    }))
    .unwrap();
    let crate::content::Part::Tool(probe_tool) = &completed_probe.parts[0] else {
        panic!("tool part");
    };
    let probe_hit = codenomad_client::search::Hit {
        session: "s".into(),
        message: "live".into(),
        role: "assistant".into(),
        part: 0,
        kind: codenomad_client::search::Kind::Tool,
        excerpt: String::new(),
    };
    let probe_search = crate::chat::search_hit::SearchHit::new(&probe_hit, "sleep", false);
    rt.update(|s, _| {
        crate::settings::fixture_transcript(s, json!({"toolInputsVisibility":"hidden"}));
        let _ = super::super::match_hidden_by_inputs(
            s,
            "live",
            probe_tool,
            probe_search.query(Some((codenomad_client::search::Kind::Tool, 0))),
        );
    });
    rt.update(|s, tx| ticked = Display::poll(s, false, 2.2, tx));
    assert!(ticked);

    // SSE settlement sets ended before HTTP completes: freeze duration while keeping live output.
    rt.update(|s, _| {
        let row = std::sync::Arc::make_mut(&mut s.messages[0]);
        let crate::content::Part::Tool(tool) = &mut row.parts[0] else {
            panic!("tool part");
        };
        std::sync::Arc::make_mut(tool).ended = Some(start + 66_000);
    });
    rt.frame(3.5);
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("1m 6s") && tree.contains("LIVE_BASH_PREVIEW"),
        "{tree}"
    );
    rt.update(|s, tx| ticked = Display::poll(s, false, 3.6, tx));
    assert!(!ticked);
    rt.frame(3.7);
    assert!(rt.wake_deadline().is_none());
    rt.update(|_, tx| assert_eq!(tx.focused(), Some(toggle_key.as_str())));
    rt.update(|s, _| {
        s.messages[0] = crate::history::decode_message(&json!({
            "type":"assistant","id":"live","time":{"completed":start + 67_000},"content":[
                {"type":"tool","id":"cmd","name":"bash","time":{"ran":start,"completed":start + 67_000},
                 "state":{"status":"completed","input":{"command":"sleep 90"}}}
            ]
        }))
        .unwrap()
        .into();
    });
    rt.frame(1.2);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some(toggle_key.as_str())));
    let settled = rt.state.transcript_display.tool_clock.epoch();
    assert!(rt.accessibility_json().to_string().contains("1m 7s"));
    rt.update(|s, tx| ticked = Display::poll(s, false, 3.5, tx));
    assert!(!ticked);
    assert_eq!(rt.state.transcript_display.tool_clock.epoch(), settled);
    assert!(rt.wake_deadline().is_none());
}

#[test]
fn clock_stops_offscreen_or_on_session_change_and_rearms_after_same_session_suspend() {
    let start = unix_millis().saturating_sub(5_000);
    let row = crate::history::decode_message(&json!({
        "type":"assistant","id":"live","content":[
            {"type":"tool","id":"cmd","name":"bash","time":{"ran":start},
             "state":{"status":"running","input":{"command":"sleep 90"}}}
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Streaming;
    state.messages = vec![row.into()];
    let mut rt = Runtime::new(
        state,
        |s, _| {
            with_locale("en", || {
                let Some(crate::content::Part::Tool(tool)) =
                    s.messages.first().and_then(|row| row.parts.first())
                else {
                    return rune::col();
                };
                let clip = s.transcript_display.tool_clock.clip_rect("test-clip");
                s.transcript_display.tool_clock.with_clip(&clip, || {
                    rune_theme_codenomad::markdown::tool_pane(
                        rune::col()
                            .child(super::super::view(s, "live", tool, false))
                            .children((0..40).map(|_| rune::text("spacer"))),
                        false,
                    )
                    .key("scroller")
                })
            })
        },
        (960.0, 200.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt.frame(0.0);
    rt.update(|s, tx| {
        assert!(!Display::poll(s, false, 0.1, tx));
    });
    assert!(rt.wake_deadline().is_some());

    // Suspend rendered state while staying on the same session (reconnect / resume).
    rt.update(|s, _| s.transcript_display.suspend_rendered());
    rt.frame(0.2);
    rt.frame(0.2);
    rt.update(|s, tx| {
        assert!(!Display::poll(s, false, 0.3, tx));
    });
    assert!(rt.wake_deadline().is_some());
    rt.update(|s, tx| {
        assert!(Display::poll(s, false, 1.4, tx));
    });

    let drain = |rt: &mut Runtime<crate::State>| {
        for _ in 0..30 {
            rt.frame(0.1);
        }
    };

    // Pause clock during disconnect (including detached history where phase stays Streaming).
    rt.update(|s, _| {
        s.history_detached = true;
        s.transcript_display.tool_clock.pause();
    });
    drain(&mut rt);
    rt.update(|s, tx| {
        assert!(!Display::poll(s, false, 4.0, tx));
    });
    rt.frame(0.0);
    assert!(rt.wake_deadline().is_none());
    rt.update(|s, _| {
        s.history_detached = false;
        s.transcript_display.tool_clock.resume();
    });
    rt.update(|s, tx| {
        assert!(!Display::poll(s, false, 4.1, tx));
    });
    rt.frame(0.0);
    assert!(rt.wake_deadline().is_some());

    // Clip header outside nested pane bounds (subagent steps) while still in transcript bounds.
    rt.state
        .transcript_display
        .tool_clock
        .clip_rect("test-clip")
        .set([0.0, 500.0, 960.0, 200.0]);
    drain(&mut rt);
    rt.update(|s, tx| {
        assert!(!Display::poll(s, false, 6.0, tx));
    });
    rt.frame(0.0);
    assert!(rt.wake_deadline().is_none());
    rt.state
        .transcript_display
        .tool_clock
        .clip_rect("test-clip")
        .set([0.0, 0.0, 960.0, 200.0]);
    rt.frame(0.1);
    rt.update(|s, tx| {
        assert!(!Display::poll(s, false, 6.2, tx));
    });
    rt.frame(0.0);
    assert!(rt.wake_deadline().is_some());

    // Clip header outside transcript history_bounds even while still mounted in the window.
    rt.update(|s, _| {
        s.tool_diff_preferences
            .history_bounds
            .set([0.0, 500.0, 960.0, 200.0]);
    });
    drain(&mut rt);
    rt.update(|s, tx| {
        assert!(!Display::poll(s, false, 7.2, tx));
    });
    rt.frame(0.0);
    assert!(rt.wake_deadline().is_none());
    rt.update(|s, _| {
        s.tool_diff_preferences
            .history_bounds
            .set([0.0, 0.0, 960.0, 200.0]);
    });
    rt.frame(0.1);
    rt.update(|s, tx| {
        assert!(!Display::poll(s, false, 7.4, tx));
    });
    rt.frame(0.0);
    assert!(rt.wake_deadline().is_some());

    // Scroll the running card off-screen so on_visible(false) stops the shared clock.
    rt.update(|_, tx| tx.scroll_to("scroller", 0.0, 600.0));
    drain(&mut rt);
    rt.update(|s, tx| {
        assert!(!Display::poll(s, false, 10.5, tx));
    });
    rt.frame(0.0);
    assert!(rt.wake_deadline().is_none());

    // Bring back on screen, then switch session via bind() and verify clock stops.
    rt.update(|_, tx| tx.scroll_to("scroller", 0.0, 0.0));
    drain(&mut rt);
    rt.update(|s, tx| {
        assert!(!Display::poll(s, false, 14.0, tx));
    });
    rt.frame(0.0);
    assert!(rt.wake_deadline().is_some());
    rt.update(|s, _| {
        s.transcript_display.bind("http://a", "ws", "other");
        s.messages.clear();
    });
    drain(&mut rt);
    rt.update(|s, tx| {
        assert!(!Display::poll(s, false, 17.5, tx));
    });
    rt.frame(0.0);
    assert!(rt.wake_deadline().is_none());
}

#[test]
fn task_duration_runs_for_foreground_and_follows_background_reports() {
    let start = unix_millis().saturating_sub(12_000);
    let fg_row = crate::history::decode_message(&json!({
        "type":"assistant","id":"fg","content":[
            {"type":"tool","id":"call","name":"task","time":{"ran":start},
             "state":{"status":"running","input":{"description":"Foreground"},
                      "metadata":{"status":"running"}}}
        ]
    }))
    .unwrap();
    let bg_row = crate::history::decode_message(&json!({
        "type":"assistant","id":"bg","time":{"completed":start + 500},"content":[
            {"type":"tool","id":"call","name":"subagent","time":{"ran":start,"completed":start + 500},
             "state":{"status":"completed","input":{"description":"Background"},
                      "metadata":{"sessionID":"child","status":"running"}}}
        ]
    }))
    .unwrap();
    let report = crate::history::decode_message(&json!({
        "type":"synthetic","id":"rep","time":{"created":start + 9_000},
        "text":"<subagent sessionID=\"child\" state=\"completed\">\nDone\n</subagent>"
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Streaming;
    state.messages = vec![fg_row.into(), bg_row.into()];
    let mut rt = Runtime::new(
        state,
        |s, _| {
            with_locale("en", || {
                rune::col().children(s.messages.iter().flat_map(|row| {
                    row.parts.iter().filter_map(|part| {
                        let crate::content::Part::Tool(tool) = part else {
                            return None;
                        };
                        Some(super::super::view(s, &row.id, tool, false))
                    })
                }))
            })
        },
        (960.0, 600.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("12s") || tree.contains("13s"), "{tree}");
    rt.update(|s, tx| {
        assert!(!Display::poll(s, false, 0.1, tx));
    });
    assert!(rt.wake_deadline().is_some());
    // Add background report and complete foreground task: background settles at 9s.
    rt.update(|s, _| {
        s.messages[0] = crate::history::decode_message(&json!({
            "type":"assistant","id":"fg","time":{"completed":start + 4_000},"content":[
                {"type":"tool","id":"call","name":"task","time":{"ran":start,"completed":start + 4_000},
                 "state":{"status":"completed","input":{"description":"Foreground"}}}
            ]
        }))
        .unwrap()
        .into();
        s.messages.push(report.into());
    });
    rt.frame(0.2);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("\"4s\"") && tree.contains("\"9s\""), "{tree}");
    rt.update(|s, tx| {
        assert!(!Display::poll(s, false, 2.0, tx));
    });
    rt.frame(2.1);
    assert!(rt.wake_deadline().is_none());

    // Relaunching the same child with a <background-result kind="subagent"> report drives
    // both launch cards' status and end time from the newest round.
    let bg_second = crate::history::decode_message(&json!({
        "type":"assistant","id":"bg2","time":{"completed":start + 15_500},"content":[
            {"type":"tool","id":"call2","name":"subagent","time":{"ran":start + 15_000,"completed":start + 15_500},
             "state":{"status":"completed","input":{"description":"Second run"},
                      "metadata":{"sessionID":"child","status":"running"}}}
        ]
    }))
    .unwrap();
    let bg_second_report = crate::history::decode_message(&json!({
        "type":"synthetic","id":"rep2","time":{"created":start + 21_000},
        "text":"<background-result kind=\"subagent\" sessionID=\"child\" state=\"completed\">\nSecond done\n</background-result>"
    }))
    .unwrap();
    rt.update(|s, _| {
        s.messages.push(bg_second.into());
        s.messages.push(bg_second_report.into());
    });
    rt.frame(2.2);
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("\"21s\"") && tree.contains("\"6s\""),
        "{tree}"
    );
}

#[test]
fn clipped_running_tool_inside_observe_clip_does_not_spin_wakes() {
    let start = unix_millis().saturating_sub(5_000);
    let row = crate::history::decode_message(&json!({
        "type":"assistant","id":"clipped","content":[
            {"type":"tool","id":"call","name":"bash","time":{"ran":start},
             "state":{"status":"running","input":{"command":"sleep 10"}}}
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Streaming;
    state.messages = vec![row.into()];
    state
        .tool_diff_preferences
        .history_bounds
        .set([0.0, 500.0, 960.0, 200.0]);
    let mut rt = Runtime::new(
        state,
        |s, _| {
            with_locale("en", || {
                crate::chat::tools::duration::observe_clip(
                    s,
                    rune::col().children(s.messages[0].parts.iter().filter_map(|part| {
                        let crate::content::Part::Tool(tool) = part else {
                            return None;
                        };
                        Some(super::super::view(s, "clipped", tool, false))
                    })),
                )
            })
        },
        (960.0, 600.0),
        Env::new(false, 1.0),
    );
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    // Trigger an observe_clip relayout while the running tool is mounted but clipped out of bounds.
    rt.set_viewport((900.0, 600.0), 1.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.wake_deadline().is_none(),
        "clipped running tool inside observe_clip must not spin wake_after(ZERO): {:?}",
        rt.wake_deadline()
    );
}

#[test]
fn nested_subagent_uses_parent_child_snapshot_reports_for_status_duration_and_output() {
    let start = unix_millis().saturating_sub(20_000);
    let parent_row = crate::history::decode_message(&json!({
        "type":"assistant","id":"root_msg","time":{"completed":start + 500},"content":[
            {"type":"tool","id":"outer","name":"subagent","time":{"ran":start,"completed":start + 500},
             "state":{"status":"completed","input":{"description":"Outer"},
                      "metadata":{"sessionID":"child_a","status":"running"}}}
        ]
    }))
    .unwrap();
    let child_page = crate::history::decode(json!({
        "status":"window","latest":true,"messages":[
            {"id":"c1","type":"assistant","time":{"completed":start + 1_500},"content":[
                {"type":"tool","id":"inner","name":"subagent","time":{"ran":start + 1_000,"completed":start + 1_500},
                 "state":{"status":"completed","input":{"description":"Inner"},
                          "metadata":{"sessionID":"grandchild","status":"running"}}}
            ]},
            {"id":"c2","type":"synthetic","time":{"created":start + 8_000},
             "text":"<background-result kind=\"subagent\" sessionID=\"grandchild\" state=\"completed\">\nNESTED_REPORT_BODY\n</background-result>"}
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    let outer_key = super::super::tool_key("root_msg", "outer");
    Display::set_expanded(&mut state, &outer_key, true);
    state.messages = vec![parent_row.into()];
    let _lease = state
        .transcript_display
        .children
        .install("child_a", child_page);
    assert!(state.transcript_display.children.poll());
    let inner_key =
        super::super::tool_key(&format!("{outer_key}-task-steps-child:child_a:c1"), "inner");
    Display::set_expanded(&mut state, &inner_key, true);
    let mut rt = Runtime::new(
        state,
        |s, _| {
            with_locale("en", || {
                let crate::content::Part::Tool(tool) = &s.messages[0].parts[0] else {
                    panic!("tool part")
                };
                super::super::view(s, "root_msg", tool, false)
            })
        },
        (960.0, 820.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("NESTED_REPORT_BODY") && tree.contains("\"7s\""),
        "{tree}"
    );
}
