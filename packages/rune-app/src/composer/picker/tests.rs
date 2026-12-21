use super::*;
use crate::{Phase, State, init, view};
use codenomad_client::bounded;
use rune::{Env, Mods, Runtime};

mod command_recall_and_receipts;
mod draft_media;
mod line_ranges;
mod mention_selection;
mod scrolling_and_reveal;
mod slash_commands;

fn runtime() -> Runtime<State> {
    let mut state = init();
    state.phase = Phase::Ready;
    state.composer.picker.set_attachments_supported(true);
    let (send, _receive) = bounded(1);
    state.commands = Some(send);
    let mut rt = Runtime::new(state, view, (680.0, 640.0), Env::new(false, 1.0));
    rt.poll = Some(|s, _, tx| s.composer.picker.poll(&s.reads, &s.wake, tx));
    rt.frame(0.0);
    let (x, y) = rt.find("composer").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    rt
}

fn press(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    let event = KeyEvent { key, mods };
    rt.key(event.clone());
    rt.key_up(event);
    rt.frame(0.0);
    rt.frame(0.0);
}

fn named(name: &str) -> Named {
    Named {
        id: name.into(),
        name: name.into(),
        description: String::new(),
        primary: false,
        model: None,
    }
}
