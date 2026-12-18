use super::*;

#[test]
fn streaming_reasoning_body_follows_its_bottom_until_the_reader_scrolls_up() {
    use codenomad_client::content::ReasoningEvent;
    use codenomad_client::{bounded, transport::Event};
    use rune::{Env, Runtime};
    use serde_json::json;

    let mut s = crate::init();
    s.phase = crate::Phase::Streaming;
    crate::settings::fixture_transcript(&mut s, json!({ "showThinkingBlocks": true }));
    let row: crate::history::Row = crate::history::decode_message(&json!({
        "id": "m-reason",
        "type": "assistant",
        "time": { "created": 1 },
        "content": [{ "type": "reasoning", "text": "**Planning**\n\nSeed thought\n\n" }]
    }))
    .unwrap()
    .into();
    s.messages = vec![row];
    let (tx_in, rx_in) = bounded(64);
    s.incoming = Some(rx_in);

    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (800.0, 500.0),
        Env::new(false, 1.0),
    );
    let body_key = "reasoning-m-reason:0-body";
    Display::set_expanded(&mut rt.state, "reasoning-m-reason:0", true);
    Display::set_expanded(&mut rt.state, "card-reasoning-m-reason:0", true);
    rt.frame(0.016);

    let paragraph =
        "A streamed paragraph of the thinking body that keeps the pane growing past its cap.\n\n";
    for _ in 0..40 {
        tx_in
            .try_send(Event::Reasoning(
                "m-reason".into(),
                ReasoningEvent::Delta {
                    ordinal: 0,
                    text: paragraph.to_owned(),
                },
            ))
            .unwrap();
        rt.update(|s, _| {
            assert!(crate::chat::events::poll_chat(s, 64));
        });
        rt.frame(0.016);
    }
    let (_, max_y) = rt.scroll_max_f64(body_key).expect("reasoning pane range");
    let (_, off_y) = rt
        .scroll_offset_f64(body_key)
        .expect("reasoning pane offset");
    assert!(
        max_y > 40.0,
        "precondition: the streaming reasoning pane must overflow its cap (max {max_y})"
    );
    assert!(
        off_y >= max_y - 2.0,
        "a reader at the bottom must see the newest thinking text while it streams: offset {off_y} of max {max_y}"
    );

    // The reader scrolls the pane up: streaming must not fight the reader.
    let (x, y) = rt
        .find(&format!("{body_key}-scroll"))
        .expect("reasoning pane viewport");
    rt.wheel(x, y, 120.0);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let (_, off_after) = rt
        .scroll_offset_f64(body_key)
        .expect("reasoning pane offset");
    assert!(
        off_after < off_y - 60.0,
        "wheel up must move the pane away from the bottom: {off_after} from {off_y}"
    );
    for _ in 0..5 {
        tx_in
            .try_send(Event::Reasoning(
                "m-reason".into(),
                ReasoningEvent::Delta {
                    ordinal: 0,
                    text: paragraph.to_owned(),
                },
            ))
            .unwrap();
        rt.update(|s, _| {
            assert!(crate::chat::events::poll_chat(s, 64));
        });
        rt.frame(0.016);
    }
    let (_, off_final) = rt
        .scroll_offset_f64(body_key)
        .expect("reasoning pane offset");
    assert!(
        off_final <= off_after + 2.0,
        "streaming must not drag the reader back down: {off_final} vs {off_after}"
    );

    // The stream settles: the pane stops following but keeps the reader where they stopped.
    rt.update(|s, _| {
        s.phase = crate::Phase::Ready;
        s.revision += 1;
    });
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    let (_, off_settled) = rt
        .scroll_offset_f64(body_key)
        .expect("reasoning pane offset");
    assert!(
        (off_settled - off_final).abs() <= 2.0,
        "a settled reasoning pane must keep the reader's position: {off_settled} vs {off_final}"
    );
    let (x, y) = rt
        .find(&format!("{body_key}-scroll"))
        .expect("reasoning pane viewport");
    rt.wheel(x, y, 120.0);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let (_, off_settled_up) = rt
        .scroll_offset_f64(body_key)
        .expect("reasoning pane offset");
    assert!(
        off_settled_up < off_settled - 60.0,
        "the settled pane must scroll normally: {off_settled_up} from {off_settled}"
    );
}
