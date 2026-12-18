use super::*;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::json;

mod boundaries;
mod dialogs_and_speech;
mod fork_and_streaming;
mod pruning;
mod revert_and_undo;

fn state(backend: &Backend) -> State {
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.transcript_display.messages.backend = Some(backend.clone());
    s.messages = [
        json!({"id":"prompt","type":"user","text":"Original **prompt**"}),
        json!({"id":"answer","type":"assistant","time":{"completed":1},"content":[
            {"type":"text","text":"First **paragraph**."},
            {"type":"tool","name":"read","id":"call","state":{"status":"completed"}},
            {"type":"tool","name":"read","id":"next","state":{"status":"completed"}},
            {"type":"reasoning","text":"Private reasoning"},
            {"type":"text","text":"Second paragraph."}
        ]}),
    ]
    .iter()
    .map(|row| crate::history::decode_message(row).unwrap().into())
    .collect();
    s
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

async fn received(rt: &mut Runtime<State>, name: &str, stop: impl Fn(&State) -> bool) {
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

fn activate_inline(rt: &mut Runtime<State>, key: &str) {
    rt.update(|_, tx| tx.focus(key.to_owned(), true));
    settle(rt);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.focused && e.key.as_deref() == Some(key)),
        "expected {key} to receive keyboard focus"
    );
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    settle(rt);
}
