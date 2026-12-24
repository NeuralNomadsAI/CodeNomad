use super::*;
use crate::files::test_http::Http;

#[test]
fn audit_chat_cold_reader_keeps_random_ids_before_an_unseen_undo_boundary() {
    use crate::transport::Event;

    let earlier = "msg_f0000000000000000000000000000001";
    let boundary = "msg_23b000000001aaaaaaaaaaaaaa";
    let confirm = |s: &mut State| {
        s.transcript_display
            .messages
            .confirm_revert(Some(boundary.into()));
    };
    for boundary_first in [true, false] {
        let mut s = crate::init();
        s.show_chat();
        s.phase = Phase::Loading;
        let (mut reader, lane) = crate::chat::reader::Reader::fixture_open();
        reader.cold_start();
        s.reader = Some(reader);
        if boundary_first {
            confirm(&mut s);
        }
        let page = crate::history::decode(json!({
            "status":"window","latest":true,
            "messages":[{"id":earlier,"type":"user","text":"Keep"}]
        }))
        .unwrap();
        lane.events
            .try_send((0, 0, Event::ReaderSync { page, version: 1 }))
            .unwrap();
        crate::poll_chat(&mut s, 8);
        assert_eq!(s.messages[0].id, earlier);
        if !boundary_first {
            confirm(&mut s);
        }
        assert_eq!(
            s.transcript_display.messages.confirmed_revert(),
            Some(boundary)
        );
        assert_eq!(
            crate::chat::anchors::visible_rows(&s),
            s.messages.as_slice()
        );
    }
}

#[test]
fn audit_chat_no_undo_keeps_the_last_answer_during_disconnect_and_failed_refresh() {
    use crate::chat::{anchors, reader};
    use crate::transport::Event;

    platform::block_on(async {
        let http = Http::new().await;
        let page = crate::history::decode(json!({
            "status":"window","latest":true,"messages":[
                {"id":"prompt","type":"user","text":"Question"},
                {"id":"answer","type":"assistant","time":{"completed":1},
                 "content":[{"type":"text","text":"Keep this answer"}]}
            ]
        }))
        .unwrap();
        let displayed = page.rows.clone();
        for confirmed in [true, false] {
            let mut s = state(&http.backend);
            let (reader, _lane) = reader::Reader::fixture_open();
            s.reader = Some(reader);
            let (out, incoming) = bounded(2);
            s.incoming = Some(incoming);
            if confirmed {
                s.transcript_display.messages.fixture_set_boundary(None);
            }
            reader::install_page(&mut s, page.clone(), None);
            let mut rt = runtime(s);
            assert_eq!(anchors::visible_rows(&rt.state), displayed.as_slice());

            out.try_send(Event::ConnectionLost).unwrap();
            crate::poll_chat(&mut rt.state, 8);
            assert!(rt.state.stream_offline);
            assert_eq!(anchors::visible_rows(&rt.state), displayed.as_slice());

            out.try_send(Event::AgentHint(true)).unwrap();
            crate::poll_chat(&mut rt.state, 8);
            rt.update_if(poll);
            let request = http.accept().await;
            assert_eq!(anchors::visible_rows(&rt.state), displayed.as_slice());
            request.reply(503, json!({})).await;
            received(&mut rt, "failed passive refresh", |s| {
                s.transcript_display.messages.read.is_none()
            })
            .await;
            assert_eq!(anchors::visible_rows(&rt.state), displayed.as_slice());
        }
    });
}

#[test]
fn audit_chat_detached_window_survives_reconnect_only_for_the_same_undo_boundary() {
    use crate::chat::{anchors, reader};
    use crate::transport::Event;

    let earlier = "msg_f0000000000000000000000000000001";
    let boundary = "msg_23b000000001aaaaaaaaaaaaaa";
    let mut s = crate::init();
    s.phase = Phase::Ready;
    let (reader, _lane) = reader::Reader::fixture_open();
    s.reader = Some(reader);
    let (out, incoming) = bounded(2);
    s.incoming = Some(incoming);
    s.transcript_display
        .messages
        .confirm_revert(Some(boundary.into()));
    let page = crate::history::decode(json!({
        "status":"window","latest":false,"newer":{"kind":"after","messageID":earlier},
        "messages":[{"id":earlier,"type":"user","text":"Keep"}]
    }))
    .unwrap();
    reader::install_page(&mut s, page, None);
    assert_eq!(anchors::visible_rows(&s)[0].id, earlier);
    for next in [boundary, "msg_23b000000000aaaaaaaaaaaaaa"] {
        out.try_send(Event::ConnectionLost).unwrap();
        crate::poll_chat(&mut s, 8);
        assert!(!s.transcript_display.messages.can_restore());
        out.try_send(Event::AgentHint(true)).unwrap();
        crate::poll_chat(&mut s, 8);
        assert!(anchors::visible_rows(&s).is_empty());
        s.transcript_display
            .messages
            .confirm_revert(Some(next.into()));
        assert!(s.history_detached);
        assert_eq!(s.messages[0].id, earlier);
        assert_eq!(
            anchors::visible_rows(&s).len(),
            usize::from(next == boundary)
        );
    }
}

#[test]
fn audit_chat_failed_palette_redo_recovers_the_latest_window_after_same_boundary_read() {
    use crate::chat::{anchors, reader};
    use crate::shell::command_palette;
    use crate::transport::Event;

    platform::block_on(async {
        for page_first in [false, true] {
            let http = Http::new().await;
            let mut s = state(&http.backend);
            crate::gallery::shell::fixture(&mut s);
            s.composer.picker.bind(http.backend.clone());
            let (reader, lane) = reader::Reader::fixture_open();
            s.reader = Some(reader);
            let boundary = "msg_23b000000001aaaaaaaaaaaaaa";
            s.transcript_display
                .messages
                .fixture_set_boundary(Some(boundary));
            let page = crate::history::decode(json!({
                "status":"window","latest":true,
                "messages":[{"id":"msg_f0000000000000000000000000000001","type":"user","text":"Keep"}]
            }))
            .unwrap();
            reader::install_page(&mut s, page.clone(), None);
            assert!(!s.history_detached);
            assert_eq!(anchors::visible_rows(&s), page.rows.as_slice());
            let before = lane.demand.current().generation;
            let mut tx = Tx::default();
            command_palette::run_redo(&mut s, &mut tx);
            let request = http.accept().await;
            assert!(
                request
                    .header
                    .starts_with("GET /workspaces/owned/instance/api/session/session ")
            );
            request.reply(503, json!({})).await;
            crate::files::test_http::wait(async {
                while s.transcript_display.messages.can_restore() {
                    command_palette::poll(&mut s, &mut tx);
                    tokio::task::yield_now().await;
                }
            })
            .await;
            poll(&mut s, &mut tx);
            let refresh = http.accept().await;
            assert!(
                refresh
                    .header
                    .starts_with("GET /workspaces/owned/instance/api/session/session ")
            );
            let generation = lane.demand.current().generation;
            assert_ne!(generation, before);
            let install = |s: &mut State| {
                lane.events
                    .try_send((
                        generation,
                        0,
                        Event::ReaderSync {
                            page: page.clone(),
                            version: 2,
                        },
                    ))
                    .unwrap();
                crate::poll_chat(s, 8);
            };
            if page_first {
                install(&mut s);
                poll(&mut s, &mut tx);
                assert_eq!(anchors::visible_rows(&s), page.rows.as_slice());
                assert!(!s.transcript_display.messages.can_restore());
            }
            refresh
                .reply(
                    200,
                    json!({"data":{"id":"session","revert":{"messageID":boundary}}}),
                )
                .await;
            crate::files::test_http::wait(async {
                while s.transcript_display.messages.read.is_some() {
                    poll(&mut s, &mut tx);
                    tokio::task::yield_now().await;
                }
            })
            .await;
            assert_eq!(
                s.transcript_display.messages.confirmed_revert(),
                Some(boundary),
                "the completed read must restore the boundary (page_first={page_first})"
            );
            if !page_first {
                install(&mut s);
            }
            poll(&mut s, &mut tx);
            assert_eq!(lane.demand.current().generation, generation);
            assert_eq!(anchors::visible_rows(&s), page.rows.as_slice());
        }
    });
}

#[test]
fn audit_chat_changed_undo_boundary_rechecks_a_detached_window_with_lower_random_ids() {
    use crate::chat::{anchors, reader};
    use crate::transport::Event;

    platform::block_on(async {
        let http = Http::new().await;
        let mut s = state(&http.backend);
        let (reader, lane) = reader::Reader::fixture_open();
        s.reader = Some(reader);
        let (out, incoming) = bounded(2);
        s.incoming = Some(incoming);
        let old = "msg_23b000000002aaaaaaaaaaaaaa";
        let new = "msg_23b000000001aaaaaaaaaaaaaa";
        let stale = "msg_00000000000000000000000000000001";
        s.transcript_display
            .messages
            .fixture_set_boundary(Some(old));
        let page = crate::history::decode(json!({
            "status":"window","latest":false,
            "older":{"kind":"before","messageID":stale},
            "newer":{"kind":"after","messageID":stale},
            "messages":[{"id":stale,"type":"user","text":"After the new boundary"}]
        }))
        .unwrap();
        reader::install_page(&mut s, page, None);
        assert!(s.history_detached && s.can_older);
        assert_eq!(anchors::visible_rows(&s)[0].id, stale);
        let generation = lane.demand.current().generation;
        let mut rt = runtime(s);
        out.try_send(Event::ConnectionLost).unwrap();
        crate::poll_chat(&mut rt.state, 8);
        out.try_send(Event::AgentHint(true)).unwrap();
        crate::poll_chat(&mut rt.state, 8);
        assert!(!rt.state.transcript_display.messages.can_restore());
        assert!(anchors::visible_rows(&rt.state).is_empty());
        rt.update_if(poll);
        let request = http.accept().await;
        assert!(
            request
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
        );
        request
            .reply(
                200,
                json!({"data":{"id":"session","revert":{"messageID":new}}}),
            )
            .await;
        received(&mut rt, "new boundary", |s| {
            s.transcript_display.messages.confirmed_revert() == Some(new)
        })
        .await;
        assert!(anchors::visible_rows(&rt.state).is_empty());

        let next = lane.demand.current().generation;
        assert_ne!(
            next, generation,
            "detached history needs a fresh broker window"
        );
        rt.update_if(poll);
        assert_eq!(lane.demand.current().generation, next);
        let page = crate::history::decode(json!({
            "status":"window","latest":true,
            "messages":[{"id":"msg_f0000000000000000000000000000001","type":"user","text":"Keep"}]
        }))
        .unwrap();
        lane.events
            .try_send((next, 0, Event::ReaderSync { page, version: 2 }))
            .unwrap();
        crate::poll_chat(&mut rt.state, 8);
        assert_eq!(anchors::visible_rows(&rt.state)[0].body, "Keep");
    });
}

#[test]
fn audit_chat_explicit_revert_keeps_a_failed_detached_page_hidden_without_a_backend() {
    use crate::chat::{anchors, reader};
    use crate::transport::Event;

    let mut s = crate::init();
    s.phase = Phase::Ready;
    let (reader, lane) = reader::Reader::fixture_open();
    s.reader = Some(reader);
    let (out, incoming) = bounded(1);
    s.incoming = Some(incoming);
    let id = "msg_00000000000000000000000000000001";
    let page = crate::history::decode(json!({
        "status":"window","latest":false,"newer":{"kind":"after","messageID":id},
        "messages":[{"id":id,"type":"user","text":"Stale"}]
    }))
    .unwrap();
    reader::install_page(&mut s, page, None);
    assert_eq!(anchors::visible_rows(&s).len(), 1);
    let before = lane.demand.current().generation;
    out.try_send(Event::RevertChanged).unwrap();
    crate::poll_chat(&mut s, 8);
    let refresh = lane.demand.current().generation;
    assert_ne!(refresh, before);
    assert!(anchors::visible_rows(&s).is_empty());

    lane.events
        .try_send((refresh, 0, Event::Failed(false)))
        .unwrap();
    crate::poll_chat(&mut s, 8);
    assert!(s.history_error);
    poll(&mut s, &mut Tx::default());
    assert_eq!(lane.demand.current().generation, refresh);
    assert!(anchors::visible_rows(&s).is_empty());
}

#[test]
fn audit_chat_undo_keeps_earlier_random_ids_after_authoritative_reload() {
    use crate::chat::{anchors, reader};

    let earlier = json!({"id":"msg_f0000000000000000000000000000001","type":"user","text":"Keep"});
    let undone = json!({"id":"msg_23b000000001aaaaaaaaaaaaaa","type":"user","text":"Undo"});
    let mut s = crate::init();
    let (reader, _lane) = reader::Reader::fixture_open();
    s.reader = Some(reader);
    s.messages = [&earlier, &undone]
        .into_iter()
        .map(|row| crate::history::decode_message(row).unwrap().into())
        .collect();
    s.transcript_display
        .messages
        .fixture_set_boundary(undone["id"].as_str());
    assert_eq!(anchors::visible_rows(&s).len(), 1);
    // The broker already excludes the staged boundary and later rows in sequence order.
    let page = crate::history::decode(json!({
        "status":"window","latest":true,"messages":[earlier]
    }))
    .unwrap();
    assert_eq!(anchors::visible_slice(&s, &page.rows).len(), 1);
    reader::install_page(&mut s, page, None);
    assert_eq!(anchors::visible_rows(&s).len(), 1);
    let later = crate::history::decode_message(&json!({
        "id":"msg_23b000000002aaaaaaaaaaaaaa","type":"user","text":"Also undone"
    }))
    .unwrap();
    s.messages.push(later.into());
    assert_eq!(anchors::visible_rows(&s).len(), 1);
    s.transcript_display
        .messages
        .fixture_set_boundary(Some("msg_23b000000000aaaaaaaaaaaaaa"));
    assert!(anchors::visible_rows(&s).is_empty());

    let disjoint = crate::history::decode(json!({
        "status":"window","latest":true,
        "messages":[{"id":"msg_e0000000000000000000000000000002","type":"user","text":"Older"}]
    }))
    .unwrap();
    assert_eq!(anchors::visible_slice(&s, &disjoint.rows).len(), 1);
    assert!(anchors::visible_rows(&s).is_empty());
    reader::install_anchor(&mut s, disjoint);
    assert_eq!(anchors::visible_rows(&s)[0].body, "Older");
    reader::suspend(&mut s);
    reader::resume(&mut s, &mut Tx::default());
    assert_eq!(anchors::visible_rows(&s)[0].body, "Older");
}

#[test]
fn failed_revert_revalidation_does_not_restore_mutation_authority() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut rt = runtime(state(&http.backend));
        rt.state
            .transcript_display
            .messages
            .fixture_set_boundary(Some("zz-unseen"));
        assert!(rt.state.transcript_display.messages.can_restore());
        rt.state.transcript_display.messages.invalidate_boundary();
        rt.update_if(poll);
        http.accept().await.reply(503, json!({})).await;
        received(&mut rt, "failed boundary read", |s| {
            s.transcript_display.messages.read.is_none()
        })
        .await;
        assert!(rt.state.transcript_display.messages.has_restore());
        assert!(!rt.state.transcript_display.messages.can_restore());
        assert!(crate::chat::anchors::visible_rows(&rt.state).is_empty());
        rt.update_if(poll);
        http.quiet().await;
    });
}
