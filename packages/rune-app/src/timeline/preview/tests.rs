use super::*;
use rune::{Cx, Env, Key, KeyEvent, Runtime};

const MARKER: &str = "message-0:Assistant:0:false";

fn marker(i: usize, kind: MarkerKind) -> Marker {
    Marker {
        id: format!("marker-{i}"),
        message: format!("message-{i}"),
        kind,
        ordinal: 0,
        continued: false,
        omitted_before: false,
        tool: None,
        pending: false,
    }
}

#[test]
fn a_target_precedes_nearby_unique_messages_and_recent_absences_are_cached() {
    let mut s = crate::init();
    let markers = (0..40)
        .map(|i| marker(i, MarkerKind::Assistant))
        .collect::<Vec<_>>();
    let scope = s.rail_excerpts.scope();
    owner(&mut s).previews.cache_scope = Some(scope);
    s.rail_excerpts
        .remember(scope, "message-1".into(), None, 10.0);
    let mut visible = vec![
        marker(0, MarkerKind::Reasoning),
        marker(2, MarkerKind::Tool),
    ];
    visible.extend(markers);
    let ids = candidates(&s, &visible, Some("marker-39"), 20.0);
    assert_eq!(ids[0], "message-39");
    assert_eq!(ids.len(), PREVIEW_BATCH);
    assert!(!ids.contains(&"message-1".into()));
    assert!(candidates(&s, &visible[..4], None, 41.0).contains(&"message-1".into()));
}

fn runtime(text: String, size: (f32, f32)) -> Runtime<State> {
    fn view(s: &State, cx: &mut Cx<State>) -> El {
        rune_theme_codenomad::layout::render(cx, |cx| crate::chat::view::chat_view(s, cx))
            .on_layout_tx(|s, [_, _, w, h], tx| {
                if !window_layout(s, [w, h]) {
                    tx.live_only();
                }
            })
    }
    let mut s = crate::init();
    let scope = s.rail_excerpts.scope();
    s.rail_excerpts.remember(
        scope,
        "message-0".into(),
        Some(Excerpt {
            id: "message-0".into(),
            text,
            tools: String::new(),
        }),
        0.0,
    );
    let t = owner(&mut s);
    t.width = size.0;
    t.previews.cache_scope = Some(scope);
    t.outline = Some(std::sync::Arc::new(super::super::Outline {
        entries: vec![
            serde_json::from_value(serde_json::json!({
                "id":"message-0","seq":1,"type":"assistant","tools":0,"reasoning":0,"text":1,
            }))
            .unwrap(),
        ],
        total: 1,
        cacheable: true,
        saved: None,
    }));
    t.index_changed = true;
    t.changed = true;
    let mut rt = Runtime::new(s, view, size, Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.on_key = Some(crate::shell::keys);
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..30 {
        rt.frame(0.016);
    }
}

#[test]
fn focused_marker_opens_and_escape_keeps_the_same_focus() {
    let mut rt = runtime("**Cached rail excerpt**".into(), (800., 600.));
    rt.update(|_, tx| tx.focus_when_shown(MARKER, true));
    settle(&mut rt);
    assert!(rt.find("timeline-peek").is_some());
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Default::default(),
    });
    for _ in 0..6 {
        rt.frame(0.016);
    }
    assert!(rt.find("timeline-peek").is_none());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some(MARKER) && el.focused)
    );
    let (x, y) = rt.find(MARKER).unwrap();
    rt.pointer_move(x, y);
    for _ in 0..30 {
        rt.frame(0.016);
    }
    assert!(rt.find("timeline-peek").is_some());
    let (x, y) = rt.find("timeline-peek").unwrap();
    rt.pointer_move(x, y);
    for _ in 0..30 {
        rt.frame(0.016);
    }
    assert!(rt.find("timeline-peek").is_some());
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Default::default(),
    });
    rt.frame(0.016);
    assert!(rt.find("timeline-peek").is_none());
    let (x, y) = rt.find(MARKER).unwrap();
    rt.pointer_move(x, y);
    for _ in 0..30 {
        rt.frame(0.016);
    }
    assert!(rt.find("timeline-peek").is_some());
    rt.set_viewport((850., 600.), 1.);
    for _ in 0..30 {
        rt.frame(0.016);
    }
    assert!(rt.find("timeline-peek").is_none());
}

#[test]
fn touch_never_opens_and_a_clicked_marker_does_not_keep_the_preview() {
    let mut rt = runtime("Touch fixture".into(), (800., 600.));
    let (x, y) = rt.find(MARKER).unwrap();
    rt.touch(1, rune::TouchPhase::Started, x, y, 1.);
    for _ in 0..34 {
        rt.frame(0.016);
        assert!(rt.find("timeline-peek").is_none());
    }
    rt.touch(1, rune::TouchPhase::Ended, x, y, 1.54);
    settle(&mut rt);
    assert!(rt.find("timeline-peek").is_none());
    let mut rt = runtime("Click fixture".into(), (800., 600.));
    let (x, y) = rt.find(MARKER).unwrap();
    rt.pointer_move(x, y);
    settle(&mut rt);
    assert!(rt.find("timeline-peek").is_some());
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    // Hold the marker's non-keyboard focus even when the fixture cannot resolve its jump.
    rt.update(|_, tx| tx.focus_when_shown(MARKER, false));
    settle(&mut rt);
    rt.pointer_move(10., y);
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some(MARKER) && el.focused && !el.focus_visible)
    );
    assert!(rt.find("timeline-peek").is_none());
}

#[test]
fn short_window_scrolls_and_exposes_the_complete_rendered_description() {
    let text = format!(
        "**Beginning** [link](https://example.invalid)\n\n{}Final `token`",
        "Line of text.\n\n".repeat(80)
    );
    let mut rt = runtime(text, (800., 290.));
    rt.update(|_, tx| tx.focus_when_shown(MARKER, true));
    settle(&mut rt);
    let key = rune_theme_codenomad::timeline::preview::KEY;
    let [x, y, w, h] = rt.presented(key).unwrap().0;
    assert!(y >= 0. && y + h <= 290. && h <= 258.);
    let tree = rt.accessibility_json();
    let button = crate::test_ui::find_node(&tree, MARKER).unwrap();
    assert_eq!(
        button["description"],
        format!("Beginning link {}Final token", "Line of text. ".repeat(80))
    );
    let tail = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|el| {
                el.path.contains(key)
                    && el
                        .text
                        .as_deref()
                        .is_some_and(|text| text.starts_with("Beginning"))
            })
            .map(|el| el.rect[1])
    };
    let before = tail(&rt).unwrap();
    rt.pointer_move(x + w / 2., y + h / 2.);
    rt.wheel(x + w / 2., y + h / 2., -3500.);
    settle(&mut rt);
    assert!(rt.find(key).is_some());
    assert!(tail(&rt).is_none_or(|y| y < before));
}

#[test]
fn excerpt_limit_is_shared_by_tab_caches_but_not_between_windows() {
    let mut s = crate::init();
    let tab = s.rail_excerpts.scope();
    owner(&mut s).previews.cache_scope = Some(tab);
    for i in 0..512 {
        s.rail_excerpts
            .remember(tab, format!("message-{i}"), None, 0.);
    }
    let display = std::mem::take(&mut s.transcript_display);
    let other = s.rail_excerpts.scope();
    s.rail_excerpts
        .remember(other, "message-0".into(), None, 1.);
    s.transcript_display = display;
    assert_eq!(s.rail_excerpts.order.len(), 512);
    let restored = owner(&mut s).previews.cache_scope;
    assert!(s.rail_excerpts.get(restored, "message-0").is_none());
    assert!(s.rail_excerpts.get(Some(other), "message-0").is_some());
    assert!(crate::init().rail_excerpts.order.is_empty());
}

#[test]
fn subagent_preview_pairs_resident_background_reports() {
    use serde_json::json;

    let mut s = crate::init();
    let launch = crate::history::decode_message(&json!({
        "id":"message-0","type":"assistant","time":{"created":10,"completed":10},
        "content":[
            {"type":"tool","id":"first","name":"task","state":{"status":"completed",
                "input":{"prompt":"Other prompt"},"content":[{"type":"text","text":"Other output"}]}},
            {"type":"tool","id":"second","name":"opencode_task","time":{"ran":10},
                "state":{"status":"completed","input":{"agent":"explore","prompt":"Inspect files"},
                    "metadata":{"sessionId":"child","status":"running","model":"private-model"},
                    "content":[{"type":"text","text":"Launch acknowledgement"}]}}
        ]
    }))
    .unwrap();
    s.messages = vec![launch.into()];

    let mut first_marker = marker(0, MarkerKind::Tool);
    first_marker.tool = Some("task".into());
    let first = preview_text(&s, &first_marker).unwrap();
    assert!(first.contains("Other prompt") && first.contains("Other output"));

    let mut second_marker = marker(0, MarkerKind::Tool);
    second_marker.ordinal = 1;
    second_marker.tool = Some("opencode_task".into());
    let pending = preview_text(&s, &second_marker).unwrap();
    assert!(pending.contains("explore") && pending.contains("Inspect files"));
    assert!(!pending.contains("Launch acknowledgement") && !pending.contains("private-model"));

    s.messages.push(
        crate::history::decode_message(&json!({
            "id":"report","type":"synthetic","time":{"created":20},
            "text":"<subagent sessionID=\"child\" state=\"completed\">\nFound files\n</subagent>"
        }))
        .unwrap()
        .into(),
    );
    let resolved = preview_text(&s, &second_marker).unwrap();
    assert!(resolved.contains("Found files") && !resolved.contains("Other"));

    // Two opencode_task launches sharing one child keep separate report boundaries.
    let mut s = crate::init();
    s.messages = vec![
        crate::history::decode_message(&json!({
            "id":"message-0","type":"assistant","time":{"created":10,"completed":30},
            "content":[
                {"type":"tool","id":"l1","name":"opencode_task","time":{"ran":10},
                    "state":{"status":"completed","input":{"agent":"explore","prompt":"First pass"},
                        "metadata":{"sessionId":"child","status":"running"}}},
                {"type":"tool","id":"l2","name":"opencode_task","time":{"ran":30},
                    "state":{"status":"completed","input":{"agent":"explore","prompt":"Second pass"},
                        "metadata":{"sessionId":"child","status":"running"}}}
            ]
        }))
        .unwrap()
        .into(),
        crate::history::decode_message(&json!({
            "id":"r1","type":"synthetic","time":{"created":20},
            "text":"<subagent sessionID=\"child\" state=\"completed\">\nFirst report\n</subagent>"
        }))
        .unwrap()
        .into(),
        crate::history::decode_message(&json!({
            "id":"r2","type":"synthetic","time":{"created":40},
            "text":"<subagent sessionID=\"child\" state=\"completed\">\nSecond report\n</subagent>"
        }))
        .unwrap()
        .into(),
    ];
    let mut first_launch = marker(0, MarkerKind::Tool);
    first_launch.ordinal = 0;
    first_launch.tool = Some("opencode_task".into());
    let mut second_launch = marker(0, MarkerKind::Tool);
    second_launch.ordinal = 1;
    second_launch.tool = Some("opencode_task".into());
    let p1 = preview_text(&s, &first_launch).unwrap();
    let p2 = preview_text(&s, &second_launch).unwrap();
    assert!(p1.contains("First report") && !p1.contains("Second report"));
    assert!(p2.contains("Second report") && !p2.contains("First report"));
}

#[test]
fn long_subagent_prompt_leaves_room_for_output() {
    let text = format::format_subagent(Some("explore"), &"🚀".repeat(4096), "Result");
    assert!(text.contains('🚀') && text.ends_with("Result"));
    assert!(format::utf16_len(&text) <= format::MAX_UNITS);

    let clean_sub = format::format_subagent(Some("exp\n*lore* `tag`"), "Prompt", "");
    assert!(
        clean_sub
            .lines()
            .next()
            .unwrap()
            .ends_with(" · exp lore tag")
    );
    let clean_tool = format::format_tool("read", Some("my_file.rs\n`inject` *bad*"), "ok", None);
    assert_eq!(
        clean_tool.lines().next().unwrap(),
        "**read** · my_file.rs inject bad"
    );
}

#[test]
fn tool_markers_select_only_the_requested_call_and_fall_back_to_cached_tools() {
    let mut s = crate::init();
    let row = crate::history::decode_message(&serde_json::json!({
        "id":"message-0","type":"assistant","content":[
            {"type":"tool","id":"first","name":"read","state":{"status":"completed"}},
            {"type":"tool","id":"second","name":"grep","state":{"status":"completed",
                "input":{"pattern":"needle"},"content":[{"type":"text","text":"match"}]}}
        ]
    }))
    .unwrap();
    s.messages = vec![row.into()];
    let mut selected = marker(0, MarkerKind::Tool);
    selected.ordinal = 1;
    let resident = preview_text(&s, &selected).unwrap();
    assert!(resident.contains("grep") && resident.contains("needle") && resident.contains("match"));
    assert!(!resident.contains("read"));

    s.messages.clear();
    let scope = s.rail_excerpts.scope();
    owner(&mut s).previews.cache_scope = Some(scope);
    s.rail_excerpts.remember(
        scope,
        "message-0".into(),
        Some(Excerpt {
            id: "message-0".into(),
            text: String::new(),
            tools: "**legacy**".into(),
        }),
        0.0,
    );
    assert_eq!(preview_text(&s, &selected).as_deref(), Some("**legacy**"));
}

#[test]
fn assistant_preview_selects_requested_text_run_and_caps_at_4096() {
    let mut s = crate::init();
    let row = crate::history::decode_message(&serde_json::json!({
        "id":"message-0","type":"assistant","content":[
            {"type":"text","text":"First"},
            {"type":"tool","id":"t","name":"read","state":{"status":"completed"}},
            {"type":"text","text":"Second"},
            {"type":"reasoning","text":"   "},
            {"type":"text","text":"Third"}
        ]
    }))
    .unwrap();
    s.messages = vec![row.into()];
    let mut target = marker(0, MarkerKind::Assistant);
    target.ordinal = 1;
    assert_eq!(
        preview_text(&s, &target).as_deref(),
        Some("Second\n\nThird")
    );

    s.messages = vec![
        crate::history::decode_message(&serde_json::json!({
            "id":"message-0","type":"user","text":"x".repeat(55_000)
        }))
        .unwrap()
        .into(),
    ];
    let user = marker(0, MarkerKind::User);
    assert_eq!(preview_text(&s, &user).unwrap().len(), 4096);

    s.messages.clear();
    let scope = s.rail_excerpts.scope();
    owner(&mut s).previews.cache_scope = Some(scope);
    s.rail_excerpts.remember(
        scope,
        "message-0".into(),
        Some(Excerpt {
            id: "message-0".into(),
            text: "Cached excerpt".into(),
            tools: String::new(),
        }),
        0.0,
    );
    assert_eq!(preview_text(&s, &target).as_deref(), Some("Cached excerpt"));
}
