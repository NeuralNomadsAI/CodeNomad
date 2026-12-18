mod anchors_and_resize;
mod resident_search;
mod user_navigation;

fn user_row(id: &str) -> crate::history::Row {
    crate::history::decode_message(&serde_json::json!({"id":id,"type":"user","text":id}))
        .unwrap()
        .into()
}

fn at_user_window_start() -> crate::State {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.messages = vec![user_row("u3"), user_row("u4")];
    s.can_older = true;
    s.reader = Some(crate::chat::reader::Reader::open().0);
    s.transcript_display.reading_mut().hold("u3".into());
    s
}

fn user_outline_entries() -> Vec<serde_json::Value> {
    use serde_json::json;
    (1..=4)
        .map(|seq| {
            json!({
                "id":format!("u{seq}"),"seq":seq,"type":"user","tools":0,"reasoning":0,"text":1
            })
        })
        .collect()
}

fn user_outline() -> codenomad_client::timeline::Outline {
    use codenomad_client::timeline::Outline;
    let entries = user_outline_entries()
        .into_iter()
        .map(|entry| serde_json::from_value(entry).unwrap())
        .collect();
    Outline {
        entries,
        total: 4,
        ..Default::default()
    }
}
