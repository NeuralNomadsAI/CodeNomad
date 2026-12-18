use super::*;
use rune::{Env, Runtime};
use serde_json::json;

mod actions_and_navigation;
mod edit_and_draft_recovery;
mod gestures_and_attachments;
mod reconciliation;
mod sync_and_bookmarks;

fn queued(id: &str, delivery: Delivery, text: &str) -> QueuedPrompt {
    QueuedPrompt {
        id: id.into(),
        delivery,
        text: text.into(),
        parts: vec![],
        created: Some(1),
        editable: true,
    }
}

fn user_row(id: &str, text: &str) -> crate::history::Row {
    crate::history::decode_message(&json!({"id": id, "type": "user", "text": text}))
        .unwrap()
        .into()
}

fn runtime(s: State) -> Runtime<State> {
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1000.0, 900.0),
        Env::new(false, 1.0),
    );
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..16 {
        rt.frame(0.02);
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

async fn wait_queue(rt: &mut Runtime<State>, name: &str, stop: impl Fn(&State) -> bool) {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            rt.update_if(poll);
            rt.frame(0.02);
            if stop(&rt.state) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("missing {name}"));
}
