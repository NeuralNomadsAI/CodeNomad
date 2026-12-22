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

#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "requires a loopback history replay broker and RUNE_HISTORY_REPLAY"]
fn full_history_replay() {
    use std::{
        fs,
        time::{Duration, Instant},
    };

    fn until(rt: &mut Runtime<State>, stage: &str, ready: impl Fn(&State) -> bool) {
        let start = Instant::now();
        loop {
            rt.frame(0.016);
            if ready(&rt.state) {
                eprintln!("{stage}: {:?}", start.elapsed());
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "{stage}: no response (history error={}, outline error={}, pending={})",
                rt.state.history_error,
                rt.state.transcript_display.timeline.outline_error,
                rt.state.paging
            );
            std::thread::sleep(Duration::from_millis(4));
        }
        settle(rt);
    }

    let base = std::env::var("RUNE_HISTORY_REPLAY").unwrap();
    const ROOT: &str = "/private";
    for session in std::env::var("RUNE_HISTORY_SESSIONS").unwrap().split(',') {
        let backend = crate::platform::block_on(async {
            let mut backend = Backend::connect(&base, "").await.unwrap();
            backend.attest_server().await.unwrap();
            backend.workspace = "owned".into();
            backend.session = session.into();
            backend.session_directory = Some(ROOT.into());
            backend
        });
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        s.screen.launcher_mut().unwrap().project = Some(crate::catalog::Project {
            id: backend.workspace.clone(),
            path: ROOT.into(),
            temporary: false,
        });
        s.transcript_display
            .bind(&backend.base, &backend.workspace, &backend.session);
        s.messages.clear();
        s.phase = Phase::Loading;
        crate::transport::start_bound(&mut s, backend.clone());
        let mut rt = Runtime::new(s, view, (1200., 800.), Env::new(false, 1.0));
        rt.on_key = Some(crate::shell::keys);
        rt.poll = Some(crate::poll);

        until(&mut rt, "first transcript", |s| {
            s.can_older && s.messages.len() > 5
        });
        let tail = rt.state.messages.last().unwrap().id.clone();
        until(&mut rt, "full timeline", |s| {
            s.transcript_display.timeline.has_outline()
        });
        let outline = owner(&mut rt.state).outline.clone().unwrap();
        assert!((25_000..=40_000).contains(&outline.entries.len()));
        assert_eq!(rt.state.saved_outlines.len(), 1);
        assert!(
            outline
                .entries
                .iter()
                .all(|e| e.tools <= 1 || e.tool_names.is_some()),
            "missing toolNames would force a full scan after restoration"
        );
        assert!(
            outline
                .entries
                .iter()
                .filter(|e| e.kind == timeline::Kind::Compaction)
                .count()
                >= 10
        );
        let prompt = outline
            .entries
            .iter()
            .find(|e| e.kind == timeline::Kind::User)
            .unwrap();
        let top = outline.entries[0].id.as_str();
        assert_eq!(outline.entries.len() as u64, outline.total);

        hover_history(&mut rt);
        key(&mut rt, Key::Home);
        until(&mut rt, "Home", |s| s.messages[0].id == top && !s.can_older);
        assert!(rt.state.messages.iter().any(|row| row.id == prompt.id));

        let at_tail =
            |s: &State| !s.history_detached && s.messages.iter().any(|row| row.id == tail);
        key(&mut rt, Key::End);
        until(&mut rt, "End", at_tail);
        let current = rt.state.messages.first().unwrap().id.clone();
        rt.update(|s, _| assert!(crate::chat::reader::request_page(s, HistoryEdge::Before)));
        until(&mut rt, "previous window", |s| {
            s.history_detached && s.messages[0].id != current
        });
        click(&mut rt, "oldest");
        until(&mut rt, "first message button", |s| {
            s.messages[0].id == top && !s.can_older
        });
        key(&mut rt, Key::End);
        until(&mut rt, "End after button", at_tail);

        let first = owner(&mut rt.state).markers[0].clone();
        rt.update(|_, tx| tx.scroll_to_instant("timeline", 0.0, 0.0));
        settle(&mut rt);
        click(&mut rt, &first.id);
        until(&mut rt, "first timeline marker", |s| {
            s.messages.iter().any(|row| row.id == first.message)
                && s.transcript_display.timeline.jump.is_locked()
        });
        assert!(rt.state.history_detached);

        let compaction = outline
            .entries
            .iter()
            .skip(250)
            .find(|row| row.kind == timeline::Kind::Compaction)
            .unwrap();
        rt.update(|s, tx| {
            navigation::select(s, &format!("{}:Compaction:0:false", compaction.id), tx)
        });
        until(&mut rt, "compaction anchor", |s| {
            s.messages.iter().any(|row| row.id == compaction.id)
        });
        rt.update(|s, _| assert!(crate::chat::reader::request_page(s, HistoryEdge::Before)));
        until(&mut rt, "previous window across a compaction", |s| {
            !s.paging
                && s.messages.last().is_some_and(|last| {
                    outline
                        .entries
                        .iter()
                        .any(|entry| entry.id == last.id && entry.seq < compaction.seq)
                })
        });

        let dir = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
        let root = dir.join("profile");
        fs::create_dir(&dir).unwrap();
        crate::platform::block_on(async {
            let store = crate::platform::storage::Store::open(root.clone())
                .await
                .unwrap();
            store
                .save_outlines(timeline::encode_saved_outlines(&[outline.clone()]))
                .await
                .unwrap();
            let file = root.join("outlines-v1.json");
            let bytes = fs::metadata(file).unwrap().len();
            eprintln!("{} rows, {bytes} bytes on disk", outline.total);
            assert!(bytes < 2 * 1024 * 1024);
            drop(store);
            let store = crate::platform::storage::Store::open(root).await.unwrap();
            let saved =
                timeline::decode_saved_outlines(&store.load_outlines().await.unwrap().unwrap())
                    .pop()
                    .unwrap();
            assert!(saved.same_saved_outline(&outline));
            let mut seeded = false;
            let start = Instant::now();
            let full = backend
                .read_outline_cached(
                    &OutlineRevision::default(),
                    Some(ROOT),
                    Some(saved),
                    |seed| {
                        seeded = seed.is_some();
                        eprintln!("restored timeline seed: {:?}", start.elapsed());
                    },
                )
                .await
                .unwrap();
            eprintln!("timeline revalidated: {:?}", start.elapsed());
            assert!(seeded && full.entries.first() == outline.entries.first());
        });
        fs::remove_dir_all(dir).unwrap();
    }
}
