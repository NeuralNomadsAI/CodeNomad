use super::super::*;
use rune::{Env, Runtime};
use serde_json::json;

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
    let hidden_els = rt.elements();
    for id in ["m-sys", "m-bg", "m-idle"] {
        let row = hidden_els
            .iter()
            .find(|el| el.key.as_deref() == Some(id))
            .unwrap_or_else(|| panic!("row {id} missing"));
        let prefix = format!("{}/", row.path);
        assert!(
            !hidden_els.iter().any(|el| el.path.starts_with(&prefix)),
            "hidden row {id} must have zero rendered child nodes"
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
    assert!(rt.find("context-m-sys").is_some());
    assert!(
        !expanded_tree.contains("Assistant"),
        "synthetic/idle rows must remain hidden with no Assistant header"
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
    assert!(!super::super::paints_message(&s, &boundary));
    assert!(!super::super::row_has_visible_content(&s, &boundary));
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
