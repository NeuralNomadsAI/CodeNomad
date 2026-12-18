use crate::{Phase, State, transport::Command};
use codenomad_client::agent_api;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use std::{
    thread,
    time::{Duration, Instant},
};

mod aside_overlay;
mod builtin_slash;
mod focus_and_typing;
mod selectors;

fn node<'a>(tree: &'a rune::rune_json::Value, key: &str) -> Option<&'a rune::rune_json::Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn has_state(node: &rune::rune_json::Value, expected: &str) -> bool {
    node["states"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|st| st == expected)
}

fn rect(rt: &Runtime<State>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing element {key}"))
        .rect
}

fn help(rt: &Runtime<State>, key: &str) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key))
        .and_then(|el| el.help)
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    rt.frame(0.02);
}

fn press_key(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    let event = KeyEvent { key, mods };
    rt.key(event.clone());
    rt.key_up(event);
    rt.frame(0.02);
}

fn focused_key(rt: &mut Runtime<State>) -> Option<String> {
    let mut out = None;
    rt.update(|_, tx| out = tx.focused().map(str::to_owned));
    out
}

fn wait_until(rt: &mut Runtime<State>, mut pred: impl FnMut(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        rt.frame(0.02);
        if pred(&rt.state) {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for state transition");
}

fn chat_runtime_with_backend(
    base: &str,
    size: (f32, f32),
) -> (Runtime<State>, codenomad_client::Receiver<Command>) {
    let (tx, rx) = codenomad_client::bounded(8);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.commands = Some(tx);
    let mut backend = crate::backend::Backend::unauthenticated(base).unwrap();
    backend.workspace = "ws_1".into();
    backend.session = "ses_1".into();
    s.composer.picker.bind(backend);
    let mut rt = Runtime::new(s, crate::view, size, Env::new(true, 1.0));
    rt.on_key =
        Some(|s, event, tx| crate::strings::with_locale("en", || crate::shell::keys(s, event, tx)));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    rt.frame(0.02);
    (rt, rx)
}

fn test_agent_ui() -> (
    crate::agent::Ui,
    codenomad_client::Receiver<crate::agent::Job>,
    impl Fn(agent_api::Snapshot, u64),
) {
    let (handle, jobs_rx, confirm) = crate::agent::Handle::test_with_jobs();
    let mut ui = crate::agent::Ui::new(handle);
    ui.known = true;
    ui.online = true;
    ui.fixture_ready();
    (ui, jobs_rx, confirm)
}
