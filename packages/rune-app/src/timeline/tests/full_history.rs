use super::*;
use crate::{
    Phase,
    history::Page,
    transport::{Command, Event, HistoryEdge},
};
use rune::{Key, KeyEvent};

fn key(rt: &mut Runtime<State>, key: Key) {
    let event = KeyEvent {
        key,
        mods: Default::default(),
    };
    rt.key(event.clone());
    rt.key_up(event);
    rt.frame(0.016);
}

fn click(rt: &mut Runtime<State>, name: &str) {
    let (x, y) = rt.find(name).unwrap_or_else(|| panic!("missing {name}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
}

fn hover_history(rt: &mut Runtime<State>) {
    let [x, y, w, h] = rt.presented("history").unwrap().0;
    rt.pointer_move(x + w * 0.4, y + h * 0.5);
    rt.frame(0.016);
}

#[test]
fn home_loads_the_oldest_page_and_lands_on_its_first_painted_row() {
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.can_older = true;
    s.messages = (0..20).map(|i| user(&format!("latest-{i}"))).collect();
    let (commands, requests) = bounded(1);
    s.commands = Some(commands);
    let (reader, lane) = crate::chat::reader::Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, view, (800., 600.), Env::new(false, 1.0));
    rt.on_key = Some(crate::shell::keys);
    rt.poll = Some(crate::poll);
    settle(&mut rt);
    hover_history(&mut rt);
    key(&mut rt, Key::Home);
    assert!(matches!(
        requests.try_recv(),
        Ok(Command::Page(HistoryEdge::Oldest, _))
    ));
    let synthetic =
        crate::history::decode_message(&json!({"id":"hidden","type":"synthetic"})).unwrap();
    let mut rows = vec![synthetic.into(), user("first-prompt")];
    rows.extend((0..20).map(|i| user(&format!("older-{i}"))));
    rt.update(|s, _| {
        crate::chat::reader::install_page(
            s,
            Page {
                rows,
                older: None,
                newer: Some(json!({"kind":"after","messageID":"older-19"})),
                running: false,
                user_file_references: false,
            },
            Some(HistoryEdge::Oldest),
        );
    });
    settle(&mut rt);
    let first = rt.presented("first-prompt").expect("first prompt").0;
    let history = rt.presented("history").unwrap().0;
    assert!(
        (first[1] - history[1]).abs() < 3.0,
        "{first:?} vs {history:?}"
    );
    assert!(rt.state.history_detached);
    hover_history(&mut rt);
    key(&mut rt, Key::End);
    use codenomad_client::recovery::demand::Target;
    let latest = lane.demand.current();
    assert_eq!(latest.target, Some(Target::JumpLatest));
    key(&mut rt, Key::Home);
    assert_eq!(lane.demand.current().target, Some(Target::Oldest));
    assert_ne!(lane.demand.current().generation, latest.generation);
    assert!(!rt.state.paging && rt.state.history_detached);

    rt.update(|s, tx| navigation::select(s, "first-prompt:User:0:false", tx));
    assert_eq!(
        lane.demand.current().target,
        Some(Target::Around("first-prompt".into()))
    );
    key(&mut rt, Key::End);
    assert_eq!(lane.demand.current().target, Some(Target::JumpLatest));
    click(&mut rt, "oldest");
    let oldest = lane.demand.current();
    assert_eq!(oldest.target, Some(Target::Oldest));

    for (generation, rows, newer) in [
        (latest.generation, vec![user("superseded-tail")], None),
        (
            oldest.generation,
            rt.state.messages.clone(),
            Some(json!({"kind":"after","messageID":"older-19"})),
        ),
    ] {
        lane.events
            .try_send((
                generation,
                0,
                Event::ReaderSync {
                    page: Page {
                        rows,
                        older: None,
                        newer,
                        running: false,
                        user_file_references: false,
                    },
                    version: 1,
                },
            ))
            .unwrap();
    }
    settle(&mut rt);
    assert!(rt.state.history_detached);
    assert_eq!(rt.state.messages[1].id, "first-prompt");

    hover_history(&mut rt);
    rt.update(|s, tx| {
        s.stream_offline = true;
        s.history_error = true;
        owner(s).page_retry = Some(HistoryEdge::After);
        crate::latest(s, tx);
        assert!(s.history_error);
        assert_eq!(owner(s).page_retry, Some(HistoryEdge::After));
    });
    key(&mut rt, Key::End);
    key(&mut rt, Key::Home);
    settle(&mut rt);
    let offset = owner(&mut rt.state).scroll.get().viewport.offset[1];
    assert!(
        offset <= 0.5,
        "resident oldest page can still scroll to the top offline: {offset}"
    );
    assert!(requests.try_recv().is_err());
    assert_eq!(lane.demand.current(), oldest);
    assert!(!rt.state.reader.as_ref().unwrap().defers_scroll());
}
