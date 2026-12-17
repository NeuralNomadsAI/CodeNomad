use super::{Display, RENDER_INTERVAL};

#[test]
fn disclosure_survives_session_switch_and_never_crosses_workspaces() {
    let mut s = crate::init();
    let key = "message";
    s.transcript_display.bind("server", "project", "a");
    Display::reveal_next(&mut s, key);
    Display::toggle(&mut s, key);
    s.transcript_display.bind("server", "project", "b");
    assert_eq!(s.transcript_display.steps(key), 0);
    assert!(!s.transcript_display.toggled(key));
    s.transcript_display.bind("server", "project", "a");
    assert_eq!(s.transcript_display.steps(key), 1);
    assert!(s.transcript_display.toggled(key));
    s.transcript_display.bind("other", "project", "a");
    assert_eq!(s.transcript_display.steps(key), 0);
}

#[test]
fn stream_clock_ticks_when_trailing_row_follows_streaming_reply() {
    use rune::{Env, Runtime};
    use serde_json::json;

    let mut s = crate::init();
    s.phase = crate::Phase::Streaming;
    let streaming_reply: crate::history::Row = crate::history::decode_message(&json!({
        "id": "live-reply",
        "type": "assistant",
        "time": {"created": 1},
        "content": [{"type": "text", "text": "a".repeat(super::super::document::TOOL_LIMIT + 64)}]
    }))
    .unwrap()
    .into();
    let steer: crate::history::Row = crate::history::decode_message(&json!({
        "id": "steer-user",
        "type": "user",
        "time": {"created": 2},
        "text": "Follow-up steer"
    }))
    .unwrap()
    .into();
    s.messages = vec![streaming_reply, steer];

    let mut rt = Runtime::new(s, |_, _| rune::col(), (800.0, 600.0), Env::new(false, 1.0));
    let before = rt.state.transcript_display.stream_version();
    rt.update(|s, tx| {
        Display::poll(s, true, 1.0, tx);
        Display::poll(s, false, 1.0 + RENDER_INTERVAL + 0.05, tx);
    });
    assert!(
        rt.state.transcript_display.stream_version() > before,
        "200ms stream clock must tick when a trailing steer/report row follows a >10k streaming reply"
    );
}

#[test]
fn bind_clears_task_deliveries_on_session_switch() {
    use serde_json::json;

    let mut s = crate::init();
    s.transcript_display.bind("server", "project", "a");
    let launch: crate::history::Row = crate::history::decode_message(&json!({
        "id": "m-task",
        "type": "assistant",
        "time": {"created": 1, "completed": 2},
        "content": [{
            "type": "tool",
            "id": "call-task",
            "name": "task",
            "time": {"ran": 1},
            "state": {
                "status": "completed",
                "input": {"description": "child"},
                "metadata": {"sessionId": "child-1", "status": "running"}
            }
        }]
    }))
    .unwrap()
    .into();
    let tool = match &launch.parts[0] {
        crate::content::Part::Tool(t) => t.clone(),
        _ => unreachable!(),
    };
    s.messages = vec![launch];
    let _ = crate::strings::with_locale("en", || {
        super::super::tools::view(&s, "m-task", &tool, false)
    });
    assert!(
        s.transcript_display
            .task_deliveries
            .borrow()
            .retained_bytes()
            > 0,
        "precondition: task_deliveries cache should be populated"
    );
    s.transcript_display.bind("server", "project", "b");
    assert_eq!(
        s.transcript_display
            .task_deliveries
            .borrow()
            .retained_bytes(),
        0,
        "same-workspace session switch must clear task_deliveries cache"
    );
}
