use crate::{Phase, chat::actions::Display, init, strings::with_locale};
use rune::{Env, Runtime};
use rune_theme_codenomad::layout::Layout;
use serde_json::json;

#[test]
fn audit_chat_show_arguments_on_collapsed_plan_reveals_input() {
    let mut s = init();
    s.phase = Phase::Ready;
    let row = crate::history::decode_message(&json!({
        "id":"step","type":"assistant","time":{"completed":1},"content":[{
            "type":"tool","id":"plan","name":"todowrite","state":{"status":"completed",
            "input":{"todos":[{"content":"Read","status":"pending","priority":"high"}]},
            "metadata":{"todos":[{"content":"Read","status":"pending"}]}}
        }]
    }))
    .unwrap();
    s.messages.push(row.into());
    Display::set_expanded(&mut s, "tool-step:4:plan", false);
    let mut rt = Runtime::new(s, crate::view, (960.0, 720.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let (x, y) = rt.find("header-input-tool-step:4:plan").unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Read"));
    assert!(tree.contains("priority"), "missing raw plan arguments");
}

#[test]
fn audit_chat_reveal_long_diagnostic_updates_the_tool_card() {
    let mut s = init();
    crate::settings::fixture_transcript(&mut s, json!({"diagnosticsExpansion":"expanded"}));
    let row = crate::history::decode_message(&json!({
        "id":"step","type":"assistant","time":{"completed":1},"content":[{
            "type":"tool","id":"edit","name":"edit","state":{"status":"completed",
            "input":{"filePath":"f.rs"},"metadata":{"diagnostics":{"f.rs":[
                {"message":format!("{}DIAG_TAIL", "x".repeat(10_001))}
            ]}}}
        }]
    }))
    .unwrap();
    s.messages.push(row.into());
    let mut rt = Runtime::new(
        s,
        |s, cx| {
            cx.web_focus();
            let crate::content::Part::Tool(tool) = &s.messages[0].parts[0] else {
                panic!("missing edit")
            };
            super::view(s, "step", tool, false)
        },
        (960.0, 720.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    assert!(!rt.accessibility_json().to_string().contains("DIAG_TAIL"));
    rt.update(|_, tx| tx.focus("reveal-tool-step:4:edit-diagnostics-0", true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: Default::default(),
    });
    rt.frame(0.02);
    assert!(
        rt.state
            .transcript_display
            .steps("tool-step:4:edit-diagnostics-0")
            > 0
    );
    assert!(rt.accessibility_json().to_string().contains("DIAG_TAIL"));
}

#[test]
fn audit_chat_shell_progress_stays_overwritten_on_completion_and_copies_raw() {
    let raw = "10%\r50%\rdone";
    let row = |status: &str| {
        crate::history::decode_message(&json!({
            "id":"step","type":"assistant","content":[{
                "type":"tool","id":"cmd","name":"bash","state":{
                    "status":status,"input":{"command":"job"},
                    "metadata":{"output":raw},"content":[{"type":"text","text":raw}]
                }
            }]
        }))
        .unwrap()
    };
    let mut s = init();
    s.messages.push(row("running").into());
    Display::set_expanded(&mut s, "tool-step:3:cmd", true);
    let mut rt = Runtime::new(
        s,
        |s, _| {
            let crate::content::Part::Tool(tool) = &s.messages[0].parts[0] else {
                panic!("missing shell")
            };
            super::view(s, "step", tool, true)
        },
        (960.0, 720.0),
        Env::new(false, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let rendered = |rt: &Runtime<crate::State>| {
        rt.elements()
            .into_iter()
            .filter(|el| !el.exiting)
            .filter_map(|el| el.text)
            .find(|text| text.starts_with("$ job"))
            .unwrap()
    };
    rt.frame(0.0);
    assert_eq!(rendered(&rt), "$ job\ndone");
    rt.update(|s, _| s.messages[0] = row("completed").into());
    rt.frame(0.02);
    let (x, y) = rt.find("copy-tool-step:3:cmd-output").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(clipboard.text().unwrap().as_str(), format!("$ job\n{raw}"));
    assert_eq!(rendered(&rt), "$ job\ndone");
}

const PNG_SAMPLE: &str = "iVBORw0KGgoAAAANSUhEUgAAAAgAAAAECAYAAACzzX7wAAAACXBIWXMAAAPoAAAD6AG1e1JrAAAAEklEQVQImWNQSFjwHx9moL0CAFNzQ+EMxFw9AAAAAElFTkSuQmCC";

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn tool_result_images_render_for_screenshot_and_read_png() {
    let row = crate::history::decode_message(&json!({
        "type": "assistant",
        "id": "m_img",
        "time": {"completed": 10},
        "content": [
            {
                "type": "tool",
                "id": "shot",
                "name": "codenomad_screenshot",
                "state": {
                    "status": "completed",
                    "input": {},
                    "content": [
                        {"type": "text", "text": "Captured the connected CodeNomad build."},
                        {
                            "type": "file",
                            "name": "C:\\tmp\\codenomad-screenshot-1.png",
                            "mime": "image/png",
                            "uri": format!("data:image/png;base64,{PNG_SAMPLE}")
                        }
                    ]
                }
            },
            {
                "type": "tool",
                "id": "read_png",
                "name": "read",
                "state": {
                    "status": "completed",
                    "input": {"filePath": "assets/logo.png"},
                    "attachments": [
                        {
                            "filename": "assets/logo.png",
                            "mime": "image/png",
                            "url": format!("data:image/png;base64,{PNG_SAMPLE}")
                        }
                    ]
                }
            }
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    let shot_key = super::tool_key("m_img", "shot");
    let read_key = super::tool_key("m_img", "read_png");
    Display::set_expanded(&mut state, &shot_key, true);
    Display::set_expanded(&mut state, &read_key, true);
    state.messages = vec![row.into()];

    let mut rt = Runtime::new(
        state,
        |s, cx| with_locale("en", || crate::view(s, cx)),
        (1040.0, 960.0),
        Env::new(true, 1.0),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        rt.update(|s, tx| {
            if crate::chat::events::poll_chat(s, 4) {
                tx.instant();
            }
        });
        rt.frame(1.0 / 60.0);
        let tree = rt.accessibility_json().to_string();
        if tree.matches("\"role\":\"image\"").count() >= 2 {
            assert!(
                tree.contains("Captured the connected CodeNomad build."),
                "{tree}"
            );
            assert!(tree.contains("codenomad-screenshot-1.png"), "{tree}");
            assert!(tree.contains("assets/logo.png"), "{tree}");
            assert!(tree.contains("image/png"), "{tree}");
            assert!(!tree.contains("Unable to display this image."), "{tree}");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{tree}");
        std::thread::yield_now();
    }
}

#[test]
fn technical_tool_names_render_verbatim_without_capitalization() {
    let row = crate::history::decode_message(&json!({
        "type": "assistant",
        "id": "m_names",
        "time": {"completed": 10},
        "content": [
            {"type": "tool", "id": "t1", "name": "codenomad_inspect", "state": {"status": "completed", "input": {"query": "tabs"}}},
            {"type": "tool", "id": "t2", "name": "codenomad_screenshot", "state": {"status": "completed", "input": {}}},
            {"type": "tool", "id": "t3", "name": "codenomad_act", "state": {"status": "completed", "input": {"action": "click"}}}
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![row.into()];
    let mut rt = Runtime::new(
        state,
        |s, _| {
            with_locale("fr", || {
                rune::col().children(s.messages[0].parts.iter().filter_map(|part| {
                    let crate::content::Part::Tool(tool) = part else {
                        return None;
                    };
                    Some(super::view(s, "m_names", tool, false))
                }))
            })
        },
        (960.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("codenomad_inspect"), "{tree}");
    assert!(tree.contains("codenomad_screenshot"), "{tree}");
    assert!(tree.contains("codenomad_act"), "{tree}");
    assert!(!tree.contains("Codenomad_inspect"), "{tree}");
    assert!(!tree.contains("Codenomad_screenshot"), "{tree}");
    assert!(!tree.contains("Codenomad_act"), "{tree}");
}

#[test]
fn input_json_header_and_bottom_left_wrap_rail() {
    let row = crate::history::decode_message(&json!({
        "type": "assistant",
        "id": "m_io",
        "time": {"completed": 10},
        "content": [
            {
                "type": "tool",
                "id": "inspect",
                "name": "codenomad_inspect",
                "state": {
                    "status": "completed",
                    "input": {"query": "sidebar", "limit": 5},
                    "content": [{"type": "text", "text": "line 1\nline 2\nline 3\nline 4"}]
                }
            }
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    let key = super::tool_key("m_io", "inspect");
    Display::set_expanded(&mut state, &key, true);
    state.messages = vec![row.into()];

    let mut rt = Runtime::new(
        state,
        |s, _| {
            with_locale("fr", || {
                let crate::content::Part::Tool(tool) = &s.messages[0].parts[0] else {
                    panic!("expected tool");
                };
                super::view(s, "m_io", tool, false)
            })
        },
        (960.0, 720.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    // Collapsible "Entrée de l'outil" header with uppercase JSON label, body collapsed by default.
    assert!(tree.contains("Entrée de l'outil"), "{tree}");
    assert!(tree.contains("\"JSON\""), "{tree}");
    assert!(
        rt.find(&format!("toggle-{key}-tool_input_section"))
            .is_some(),
        "missing collapsible input section chevron"
    );
    assert!(
        rt.find(&format!("{key}-tool_input")).is_none(),
        "default collapsed mode hides JSON body until toggled"
    );
    // No "Sortie de l'outil" collapsible header on shared-wrap tools; wrap toggle sits bottom-left.
    assert!(!tree.contains("Sortie de l'outil"), "{tree}");
    assert!(rt.find(&format!("toggle-{key}-tool_output")).is_none());

    let toggle_key = format!("toggle-{key}");
    let toggle_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(toggle_key.as_str()))
        .unwrap()
        .rect;
    let wrap_key = format!("{key}-wrap");
    let wrap_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(wrap_key.as_str()))
        .unwrap()
        .rect;
    let output_key = format!("{key}-tool_output");
    let output_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(output_key.as_str()))
        .unwrap()
        .rect;
    assert!(
        wrap_rect[1] > toggle_rect[1] + toggle_rect[3],
        "wrap button should sit below header, not in tool title ({wrap_rect:?} vs {toggle_rect:?})"
    );
    assert!(
        wrap_rect[0] + wrap_rect[2] <= output_rect[0] + 1.0,
        "wrap button should sit in left rail beside output ({wrap_rect:?} vs {output_rect:?})"
    );

    // Clicking the collapsible input chevron expands the JSON body while keeping the header.
    let (ix, iy) = rt
        .find(&format!("toggle-{key}-tool_input_section"))
        .unwrap();
    rt.pointer_move(ix, iy);
    rt.pointer_down(ix, iy);
    rt.pointer_up(ix, iy);
    rt.frame(0.01);
    let expanded_tree = rt.accessibility_json().to_string();
    assert!(expanded_tree.contains("\\\"query\\\""), "{expanded_tree}");
    assert!(expanded_tree.contains("\\\"sidebar\\\""), "{expanded_tree}");
    assert!(rt.find(&format!("{key}-tool_input")).is_some());

    // Clicking it again collapses the JSON body while keeping "Entrée de l'outil" + "JSON" visible.
    let (ix, iy) = rt
        .find(&format!("toggle-{key}-tool_input_section"))
        .unwrap();
    rt.pointer_down(ix, iy);
    rt.pointer_up(ix, iy);
    rt.frame(0.01);
    assert!(rt.find(&format!("{key}-tool_input")).is_none());
    assert!(
        rt.find(&format!("toggle-{key}-tool_input_section"))
            .is_some()
    );
}

#[test]
fn header_actions_hidden_at_rest_on_desktop_and_visible_on_hover_focus_or_mobile() {
    let row = crate::history::decode_message(&json!({
        "type": "assistant",
        "id": "m_act",
        "time": {"completed": 10},
        "content": [
            {
                "type": "tool",
                "id": "inspect",
                "name": "codenomad_inspect",
                "state": {
                    "status": "completed",
                    "input": {"query": "tabs"},
                    "content": [{"type": "text", "text": "ok"}]
                }
            }
        ]
    }))
    .unwrap();
    let make_state = || {
        let mut state = init();
        state.phase = Phase::Ready;
        state.messages = vec![row.clone().into()];
        state
    };
    let key = super::tool_key("m_act", "inspect");
    let actions_key = format!("actions-{key}");
    let toggle_key = format!("toggle-{key}");
    let copy_key = format!("copy-{key}-output");

    let mut rt = Runtime::new(
        make_state(),
        |s, cx| {
            with_locale("en", || {
                crate::settings::render(s, cx, |cx| {
                    crate::shell::view(s, cx, |s, cx| {
                        let crate::content::Part::Tool(tool) = &s.messages[0].parts[0] else {
                            panic!("expected tool");
                        };
                        rune::col().full_width().child(super::view(
                            s,
                            "m_act",
                            tool,
                            cx.touch_controls(),
                        ))
                    })
                })
            })
        },
        (1280.0, 320.0),
        Env::new(true, 1.0),
    );
    let actions_opacity = |rt: &Runtime<crate::State>| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(actions_key.as_str()))
            .unwrap()
            .opacity
    };

    rt.frame(0.0);
    rt.frame(0.0);
    assert!(rt.state.shell.width() >= 768.0);
    rt.pointer_move(600.0, 260.0);
    rt.frame(0.0);
    assert_eq!(actions_opacity(&rt), 0.0, "desktop actions hidden at rest");

    let (tx, ty) = rt.find(&toggle_key).unwrap();
    rt.pointer_move(tx, ty);
    rt.frame(0.0);
    assert_eq!(
        actions_opacity(&rt),
        1.0,
        "desktop actions visible on hover"
    );

    rt.pointer_move(600.0, 260.0);
    rt.frame(0.0);
    assert_eq!(actions_opacity(&rt), 0.0, "actions hide on pointer leave");

    rt.update(|_, tx| tx.focus(&copy_key, true));
    rt.frame(0.0);
    assert_eq!(
        actions_opacity(&rt),
        1.0,
        "actions reveal on keyboard focus"
    );

    rt.update(|_, tx| tx.focus(&copy_key, false));
    rt.frame(0.0);
    assert_eq!(
        actions_opacity(&rt),
        0.0,
        "pointer focus away from header stays hidden"
    );

    // Wide touch device (tablet / touch desktop >= 768px) also keeps actions visible at rest.
    rt.set_touch_controls(true);
    rt.frame(0.0);
    rt.frame(0.0);
    assert!(rt.state.shell.width() >= 768.0);
    assert!(rt.state.shell.touch());
    assert_eq!(
        actions_opacity(&rt),
        1.0,
        "wide touch device must keep actions visible at rest"
    );

    // Narrow / mobile layout keeps actions accessible at rest.
    let mut rt_narrow = Runtime::new(
        make_state(),
        |s, cx| {
            with_locale("en", || {
                crate::settings::render(s, cx, |cx| {
                    crate::shell::view(s, cx, |s, cx| {
                        let crate::content::Part::Tool(tool) = &s.messages[0].parts[0] else {
                            panic!("expected tool");
                        };
                        rune::col().full_width().child(super::view(
                            s,
                            "m_act",
                            tool,
                            cx.touch_controls(),
                        ))
                    })
                })
            })
        },
        (390.0, 640.0),
        Env::new(true, 1.0),
    );
    rt_narrow.frame(0.0);
    rt_narrow.frame(0.0);
    assert!(rt_narrow.state.shell.width() > 0.0 && rt_narrow.state.shell.width() < 768.0);
    assert_eq!(
        actions_opacity(&rt_narrow),
        1.0,
        "mobile/narrow layout keeps actions visible at rest"
    );
}

#[test]
fn edit_diff_with_visible_input_section_avoids_double_borders() {
    let row = crate::history::decode_message(&json!({
        "type": "assistant",
        "id": "m_edit",
        "time": {"completed": 10},
        "content": [
            {
                "type": "tool",
                "id": "e1",
                "name": "edit",
                "state": {
                    "status": "completed",
                    "input": {"filePath": "src/lib.rs", "oldString": "old", "newString": "new"},
                    "metadata": {
                        "files": [{"file": "src/lib.rs", "patch": "@@ -1 +1 @@\n-old\n+new"}]
                    }
                }
            }
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    let key = super::tool_key("m_edit", "e1");
    Display::set_expanded(&mut state, &key, true);
    state.messages = vec![row.into()];

    let mut rt = Runtime::new(
        state,
        |s, _| {
            with_locale("en", || {
                let crate::content::Part::Tool(tool) = &s.messages[0].parts[0] else {
                    panic!("expected tool");
                };
                rune::col()
                    .full_width()
                    .child(super::view(s, "m_edit", tool, false))
            })
        },
        (960.0, 720.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let input_toggle_key = format!("toggle-{key}-tool_input_section");
    let input_toggle = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(input_toggle_key.as_str()))
        .unwrap()
        .rect;
    let output_key = format!("{key}-tool_output");
    let output = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(output_key.as_str()))
        .unwrap()
        .rect;
    // The input section header and the self-bordered diff card align to the exact same left inset
    // (1px single border on each, no outer wrapper adding a second 1px left border around the diff).
    assert!(
        (input_toggle[0] - output[0]).abs() <= 1.0,
        "input section and diff body must align without nested outer border: input={input_toggle:?}, output={output:?}"
    );
}
