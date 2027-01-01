use super::*;
use rune::{Env, Runtime};
use serde_json::json;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn session_receipts_keep_loading_as_long_as_the_server_has_a_cursor() {
    use crate::files::test_http::Http;
    use std::time::Duration;

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_fixture".into();
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        s.transcript_display.receipts.bind(backend);

        assert!(!Receipts::poll(&mut s, true));
        for page in 0..10 {
            if page != 0 {
                let expected = format!("page-{page}");
                assert_eq!(
                    s.transcript_display.receipts.entries[&None].next.as_deref(),
                    Some(expected.as_str()),
                );
                s.transcript_display
                    .receipts
                    .start(&None, true, &s.reads, &s.wake);
            }
            let request = http.accept().await;
            if page != 0 {
                assert!(request.header.contains(&format!("cursor=page-{page}")));
            }
            let indexes = match page {
                8 => 128..128, // A bounded scan may find no receipts for this scope.
                9 => 128..129,
                _ => page * 16..(page + 1) * 16,
            };
            let receipts = indexes
                .map(|index| {
                    json!({
                        "requestId": format!("receipt-{index}"), "sessionId": "ses_fixture",
                        "decision": "once", "origin": "native", "resources": [],
                    })
                })
                .collect::<Vec<_>>();
            request
                .reply(
                    200,
                    json!({
                        "receipts": receipts,
                        "next": (page < 9).then(|| format!("page-{}", page + 1)),
                    }),
                )
                .await;
            tokio::time::timeout(Duration::from_secs(30), async {
                while s.transcript_display.receipts.entries[&None].job.is_some() {
                    Receipts::poll(&mut s, true);
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        }

        let entry = &s.transcript_display.receipts.entries[&None];
        assert_eq!(entry.receipt.len(), 129);
        assert_eq!(entry.receipt.last().unwrap().request_id, "receipt-128");
        assert_eq!(entry.next, None);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn hidden_tab_parks_receipt_reads_and_reconnect_refreshes_only_the_first_page() {
    use codenomad_client::transport::{Event, WorkspaceEvent};
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::timeout,
    };

    crate::platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut backend =
            Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                .await
                .unwrap();
        backend.workspace = "workspace".into();
        backend.session = "ses_fixture".into();
        let mut s = crate::init();
        s.phase = crate::Phase::Ready;
        let (out, incoming) = bounded(8);
        s.incoming = Some(incoming);
        s.transcript_display.receipts.bind(backend);

        async fn serve(listener: &TcpListener, cursor: Option<&str>, next: Option<&str>) {
            let (mut socket, _) = timeout(Duration::from_secs(30), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                assert!(request.len() < 4096);
                request.push(socket.read_u8().await.unwrap());
            }
            let request = String::from_utf8(request).unwrap();
            let line = request.lines().next().unwrap();
            assert!(line.starts_with(
                "GET /api/workspaces/workspace/sessions/ses_fixture/permission-receipts?"
            ));
            assert!(line.contains("unanchored=true"));
            assert_eq!(line.contains("cursor="), cursor.is_some());
            if let Some(cursor) = cursor {
                assert!(line.contains(&format!("cursor={cursor}")));
            }
            let body = json!({"receipts":[{
                "requestId":if cursor.is_some() {"two"} else {"one"}, "sessionId":"ses_fixture",
                "decision":"once","origin":"native","resources":[]
            }],"next":next})
            .to_string();
            socket.write_all(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ).as_bytes()).await.unwrap();
        }

        async fn settle(s: &mut State, count: usize) {
            timeout(Duration::from_secs(30), async {
                while s.transcript_display.receipts.entries[&None].job.is_some() {
                    crate::chat::events::poll_chat(s, 8);
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            let entry = &s.transcript_display.receipts.entries[&None];
            assert_eq!(entry.receipt.len(), count);
        }

        crate::chat::events::poll_chat(&mut s, 8);
        serve(&listener, None, Some("page-b")).await;
        settle(&mut s, 1).await;
        s.transcript_display
            .receipts
            .start(&None, true, &s.reads, &s.wake);
        serve(&listener, Some("page-b"), None).await;
        settle(&mut s, 2).await;

        crate::chat::suspend(&mut s);
        out.try_send(Event::AgentHint(true)).unwrap();
        out.try_send(Event::Workspace(
            WorkspaceEvent::PermissionReceiptsChanged { message: None },
        ))
        .unwrap();
        crate::chat::events::poll_hidden_chat(&mut s, 8, true);
        assert!(s.incoming.as_ref().unwrap().is_empty());
        let entry = &s.transcript_display.receipts.entries[&None];
        assert!(entry.dirty && entry.job.is_none());
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );

        crate::chat::events::poll_chat(&mut s, 8);
        // The new first page supplies a new cursor; the old snapshot stays visible.
        serve(&listener, None, Some("page-c")).await;
        assert_eq!(
            s.transcript_display.receipts.entries[&None].receipt.len(),
            2
        );
        settle(&mut s, 1).await;
        assert_eq!(
            s.transcript_display.receipts.entries[&None].next.as_deref(),
            Some("page-c")
        );
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err(),
            "reconnection must not follow the new cursor automatically"
        );
        s.transcript_display
            .receipts
            .start(&None, true, &s.reads, &s.wake);
        serve(&listener, Some("page-c"), Some("page-d")).await;
        settle(&mut s, 2).await;
        assert_eq!(
            s.transcript_display.receipts.entries[&None].next.as_deref(),
            Some("page-d")
        );
    });
}

#[test]
fn receipts_are_anchored_without_becoming_native_message_parts() {
    let mut state = crate::init();
    state.phase = crate::Phase::Ready;
    for row in [
        json!({
            "id": "first",
            "type": "assistant",
            "time": { "completed": 1 },
            "content": [{ "type": "text", "text": "First native text" }],
        }),
        json!({
            "id": "last",
            "type": "user",
            "text": "Last native text",
        }),
    ] {
        state
            .messages
            .push(crate::history::decode_message(&row).unwrap().into());
    }
    for (message, reason) in [
        (Some("first"), "Anchored reason"),
        (None, "Unanchored reason"),
    ] {
        let receipt = serde_json::from_value(json!({
            "requestId": "confirmed", "sessionId":"ses_fixture", "decision":"once",
            "origin":"codenomad", "resources":["fixtures/**"], "reason":reason,
            "source":message.map(|id| json!({"messageId":id,"callId":"call"}))
        }))
        .unwrap();
        state.transcript_display.receipts.entries.insert(
            message.map(str::to_owned),
            Entry {
                receipt: vec![receipt],
                ..Entry::default()
            },
        );
    }
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 900.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    let reason = tree.find("Anchored reason").unwrap();
    assert!(
        tree.find("First native text").unwrap() < reason
            && reason < tree.find("Last native text").unwrap()
    );
    assert!(!tree.contains("Unanchored reason"));
    for row in &rt.state.messages {
        let expected_parts = usize::from(row.role == "assistant");
        assert_eq!(row.parts.len(), expected_parts);
        assert!(!row.body.contains("reason"));
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn launcher_chat_and_inactive_transcript_do_not_spin_receipt_wakes() {
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::timeout,
    };

    crate::platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut backend =
            Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                .await
                .unwrap();
        backend.workspace = "workspace".into();
        backend.session = "ses_fixture".into();
        let mut s = crate::init();
        let (wake, wake_notify) = crate::files::test_http::wake_signal();
        s.wake = wake;
        s.screen = crate::screen::Screen::Chat {
            launcher: Some(Box::new(crate::launcher::Launcher::new(
                std::sync::Arc::new(|| {}),
            ))),
        };
        s.phase = crate::Phase::Ready;
        s.messages.push(
            crate::history::decode_message(&json!({
                "id": "msg_1",
                "type": "assistant",
                "time": { "completed": 1 },
                "content": [{ "type": "text", "text": "Hello from launcher chat" }]
            }))
            .unwrap()
            .into(),
        );
        s.transcript_display.receipts.bind(backend);

        let server = tokio::spawn(async move {
            let mut served = 0usize;
            while let Ok(Ok((mut socket, _))) =
                timeout(Duration::from_secs(3), listener.accept()).await
            {
                let mut req = Vec::new();
                while !req.ends_with(b"\r\n\r\n") && req.len() < 4096 {
                    let Ok(byte) = socket.read_u8().await else {
                        break;
                    };
                    req.push(byte);
                }
                let body = r#"{"receipts":[],"next":null}"#;
                let _ = socket
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await;
                served += 1;
                if served >= 2 {
                    break;
                }
            }
            served
        });

        let mut rt = Runtime::new(
            s,
            |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
            (960.0, 900.0),
            Env::new(false, 1.0),
        );
        rt.poll = Some(crate::poll);
        rt.frame(0.0);
        crate::files::test_http::settle_until(&wake_notify, "launcher chat receipts", || {
            rt.frame(1.0 / 60.0);
            let entries = &rt.state.transcript_display.receipts.entries;
            entries
                .get(&None)
                .is_some_and(|entry| !entry.dirty && entry.job.is_none())
                && entries
                    .get(&Some("msg_1".into()))
                    .is_some_and(|entry| !entry.dirty && entry.job.is_none())
        })
        .await;
        assert!(
            rt.state
                .transcript_display
                .receipts
                .entries
                .get(&Some("msg_1".into()))
                .is_some_and(|entry| !entry.dirty && entry.job.is_none()),
            "launcher-opened chat must fetch and settle visible message receipts"
        );
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.wake_deadline().is_none(),
            "settled launcher chat must not keep scheduling receipt wakes: {:?}",
            rt.wake_deadline()
        );

        // When the transcript is inactive (Reconnecting/Failed), dirty visible rows must not
        // spin wake_after(Duration::ZERO) on every frame.
        rt.update(|s, _| {
            s.phase = crate::Phase::Reconnecting;
            s.transcript_display
                .receipts
                .invalidate(Some("msg_1".into()));
        });
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.wake_deadline().is_none(),
            "inactive reconnecting transcript must not spin receipt wakes: {:?}",
            rt.wake_deadline()
        );

        let served = server.await.unwrap();
        assert!(
            served >= 2,
            "expected unanchored + anchored receipt fetches, got {served}"
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn non_assistant_rows_skip_per_message_permission_receipt_reads() {
    use crate::files::test_http;

    crate::platform::block_on(async {
        let http = test_http::Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_fixture".into();
        let mut s = crate::init();
        let (wake, wake_notify) = test_http::wake_signal();
        s.wake = wake;
        s.phase = crate::Phase::Ready;
        for row in [
            json!({ "id": "msg_user", "type": "user", "text": "User prompt" }),
            json!({ "id": "msg_compaction", "type": "compaction", "summary": "Compacted" }),
            json!({ "id": "msg_shell", "type": "shell", "command": "ls", "output": "ok" }),
            json!({
                "id": "msg_asst",
                "type": "assistant",
                "time": { "completed": 1 },
                "content": [{ "type": "text", "text": "Assistant reply" }]
            }),
        ] {
            s.messages
                .push(crate::history::decode_message(&row).unwrap().into());
        }
        s.transcript_display.receipts.bind(backend);

        let server = tokio::spawn(async move {
            // The session read can arrive before the first frame draws the assistant.
            let mut urls = Vec::new();
            for _ in 0..2 {
                let request = http.accept().await;
                urls.push(request.header.lines().next().unwrap().to_owned());
                request.reply(200, json!({"receipts":[]})).await;
            }
            (http, urls)
        });

        let mut rt = Runtime::new(
            s,
            |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
            (960.0, 900.0),
            Env::new(false, 1.0),
        );
        rt.poll = Some(crate::poll);
        rt.frame(0.0);
        test_http::settle_until(&wake_notify, "assistant permission receipts", || {
            rt.frame(1.0 / 60.0);
            let entries = &rt.state.transcript_display.receipts.entries;
            [None, Some("msg_asst".into())].iter().all(|key| {
                entries
                    .get(key)
                    .is_some_and(|entry| !entry.dirty && entry.job.is_none() && !entry.failed)
            })
        })
        .await;
        let entries = &rt.state.transcript_display.receipts.entries;
        assert_eq!(entries.len(), 2);
        let (http, urls) = server.await.unwrap();
        http.quiet().await;
        assert!(
            urls.iter().any(|u| u.contains("unanchored=true")),
            "{urls:?}"
        );
        assert!(
            urls.iter().any(|u| u.contains("messageId=msg_asst")),
            "expected assistant messageId fetch, got: {urls:?}"
        );
        for non_asst in ["msg_user", "msg_compaction", "msg_shell"] {
            assert!(
                urls.iter().all(|u| !u.contains(non_asst)),
                "unexpected per-message receipt fetch for {non_asst}: {urls:?}"
            );
        }
    });
}

fn scrollable_history() -> (State, codenomad_client::recovery::ReadingLane) {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    let (mut reader, lane) = crate::chat::reader::Reader::open();
    reader.install(false);
    s.reader = Some(reader);
    for i in 0..50usize {
        s.messages.push(
            crate::history::decode_message(&json!({
                "id": format!("message-{i:05}"),
                "type": "user",
                "text": format!("Line {i}\nParagraph body for reading anchor preservation test."),
            }))
            .unwrap()
            .into(),
        );
    }
    (s, lane)
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug)]
enum DecisionReturn {
    Same,
    Shorter,
    Empty,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug)]
enum Wheel {
    Direct,
    Notch,
    Up { notch: bool, reduced: bool },
    UpPair,
    UpAfter(f32),
    DownFromTop,
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn returning_inside_a_decision_reads_it_and_keeps_it_in_view() {
    check_decision_return(23, DecisionReturn::Same, None);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_shorter_list_keeps_the_last_decision_in_view() {
    check_decision_return(23, DecisionReturn::Shorter, None);
    check_decision_return(23, DecisionReturn::Empty, None);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_wheel_on_the_frame_that_loads_decisions_moves_the_visible_text_once() {
    check_decision_return(23, DecisionReturn::Same, Some((0, Wheel::Direct)));
    check_decision_return(37, DecisionReturn::Same, Some((0, Wheel::Notch)));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn scrolling_up_can_reach_the_decisions_added_above_the_first_visible_text() {
    for (notch, reduced) in [(false, false), (true, false), (true, true)] {
        check_decision_return(
            0,
            DecisionReturn::Same,
            Some((1, Wheel::Up { notch, reduced })),
        );
    }
    check_decision_return(0, DecisionReturn::Same, Some((0, Wheel::UpPair)));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn scrolling_up_counts_in_full_after_a_slight_downward_start() {
    check_decision_return(0, DecisionReturn::Same, Some((0, Wheel::UpAfter(-0.4))));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn scrolling_down_again_discards_the_distance_clipped_at_the_top() {
    check_decision_return(0, DecisionReturn::Same, Some((0, Wheel::DownFromTop)));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_wheel_during_remeasurement_starts_from_the_last_drawn_text() {
    use DecisionReturn::{Empty, Same, Shorter};
    use Wheel::{Direct, Notch};
    check_decision_return(23, Same, Some((1, Notch)));
    check_decision_return(37, Shorter, Some((1, Direct)));
    check_decision_return(23, Shorter, Some((1, Notch)));
    check_decision_return(23, Empty, Some((2, Direct)));
}

#[cfg(not(target_arch = "wasm32"))]
fn check_decision_return(index: usize, case: DecisionReturn, wheel: Option<(usize, Wheel)>) {
    use crate::{chat::reading::Bookmark, files::test_http};
    use DecisionReturn::{Empty, Same, Shorter};

    crate::platform::block_on(async {
        let (mut s, _lane) = scrollable_history();
        s.messages[index] = crate::history::decode_message(&json!({
            "id":"reply", "type":"assistant", "time":{"completed":1},
            "content":[{"type":"text","text":"Read the file."}]
        }))
        .unwrap()
        .into();
        let (wake, notify) = test_http::wake_signal();
        s.wake = wake;
        let mut rt = Runtime::new(s, crate::view, (1100.0, 920.0), Env::new(false, 1.0));
        if let Some((_, Wheel::Up { reduced, .. })) = wheel {
            rt.set_system_reduced_motion(reduced);
        }
        rt.poll = Some(crate::poll);
        rt.frame(0.0);
        rt.update(|_, tx| tx.scroll_key_to("reply", 0.0));
        for _ in 0..8 {
            rt.frame(0.02);
        }
        let depth = match case {
            Same if wheel.is_some() => 36.0,
            Same => 5.0,
            Shorter | Empty => 1700.0,
        };
        let original = rt.presented("reply").unwrap().0[3];
        let saved = Bookmark::Message {
            id: "reply".into(),
            offset: -original - depth,
        };
        let http = test_http::Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_fixture".into();
        rt.update(|s, tx| {
            let receipts = &mut s.transcript_display.receipts;
            receipts.bind(backend);
            receipts.entries.insert(None, Entry::default());
            s.reader.as_mut().unwrap().anchor_in_place(saved);
            crate::chat::reader::renderer_ready(s, tx);
        });
        for _ in 0..8 {
            rt.frame(0.02);
        }
        let [left, top, width, height] = rt.presented("history").unwrap().0;
        let [_, y, _, h] = rt.presented("reply").unwrap().0;
        assert!(y <= top && y + h > top, "the reply left the viewport");
        let request = http.accept().await;
        assert!(request.header.contains("messageId=reply"));
        let mut page = json!({"receipts":[{
            "requestId":"perm", "sessionId":"ses_fixture", "decision":"once",
            "origin":"native", "resources":["file"], "source":{"messageId":"reply","callId":"read"}
        }]});
        if matches!(case, Empty) {
            page["receipts"] = json!([]);
        }
        let (x, y) = (left + width * 0.5, top + height * 0.5);
        let lead = match wheel {
            Some((_, Wheel::DownFromTop)) => Some(500.0),
            Some((_, Wheel::UpAfter(points))) => Some(points),
            _ => None,
        };
        if let Some(points) = lead {
            rt.wheel_event(rune::WheelEvent::new(0.0, points).at(x, y).precise(true));
            for _ in 0..4 {
                rt.frame(0.02);
            }
            let at_top = rt.state.transcript_display.reading().scroll_snapshot().1 < 0.5;
            assert_eq!(at_top, points > 0.0);
        }
        request.reply(200, page).await;
        test_http::settle_until(&notify, "decision response queued", || {
            rt.state.transcript_display.receipts.entries[&Some("reply".into())]
                .job
                .as_ref()
                .is_some_and(|job| !job.result.is_empty())
        })
        .await;
        let marker = format!("message-{:05}", index + 4);
        let position = |rt: &Runtime<State>| rt.presented(&marker).unwrap().0[1] - top;
        let mut before = None;
        for frame in 0..24 {
            if let Some((when, kind)) = wheel
                && frame == when
            {
                before = Some(position(&rt));
                match kind {
                    Wheel::Direct => rt.wheel(x, y, -120.0),
                    Wheel::DownFromTop => {
                        rt.wheel_event(rune::WheelEvent::new(0.0, -64.0).at(x, y).precise(true))
                    }
                    Wheel::UpAfter(_) => {
                        rt.wheel_event(rune::WheelEvent::new(0.0, 120.0).at(x, y).precise(true))
                    }
                    Wheel::UpPair => {
                        for points in [116.0, 4.0] {
                            rt.wheel_event(
                                rune::WheelEvent::new(0.0, points).at(x, y).precise(true),
                            );
                            rt.frame(0.02);
                        }
                    }
                    Wheel::Notch => {
                        rt.wheel_event(rune::WheelEvent::new(0.0, -120.0).at(x, y).notch(true))
                    }
                    Wheel::Up { notch, .. } => rt.wheel_event(
                        rune::WheelEvent::new(0.0, 120.0)
                            .at(x, y)
                            .precise(!notch)
                            .notch(notch),
                    ),
                }
            }
            rt.frame(0.02);
            let at = position(&rt);
            assert!((0.0..height).contains(&at), "{case:?}: text at {at}");
        }
        assert!(!rt.state.transcript_display.reading().restore_settling());
        if let Some(before) = before {
            let after = position(&rt);
            let delta = match wheel {
                Some((_, Wheel::Up { .. } | Wheel::UpPair | Wheel::UpAfter(_))) => -120.0,
                Some((_, Wheel::DownFromTop)) => 64.0,
                _ => 120.0,
            };
            assert!(
                (before - after - delta).abs() < 2.0,
                "{index} {case:?} {wheel:?}: {before} to {after}"
            );
        } else {
            let empty = matches!(case, Empty);
            let key = if empty { "reply" } else { "perm" };
            let [_, y, _, h] = rt.presented(key).unwrap().0;
            assert!(y <= top && y + h > top, "lost {key}: {y} + {h} vs {top}");
            if empty {
                assert!((h - original).abs() < 1.0, "height: {h} vs {original}");
            }
            http.quiet().await;
        }
    });
}

#[test]
fn a_bookmarked_reply_gets_a_slot_and_yields_it_after_scrolling_off_screen() {
    let (mut s, _lane) = scrollable_history();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "ses_fixture".into();
    let receipts = &mut s.transcript_display.receipts;
    receipts.bind(backend);
    receipts.entries.insert(None, Entry::default());
    for i in 0..23 {
        receipts.entries.insert(
            Some(format!("seen-{i}")),
            Entry {
                on_screen: true,
                ..Entry::default()
            },
        );
    }
    let lease = Rc::new(());
    assert!(Receipts::demand(&mut s, "reply", true, Some(36.0), &lease));
    let receipts = &mut s.transcript_display.receipts;
    assert!(receipts.entries.contains_key(&None));
    assert_eq!(receipts.entries.len(), 24);
    assert_eq!(receipts.reserved_depth("reply", Some(36.0)), Some(36.0));

    // The row is still mounted when the next assistant message comes into view.
    Receipts::demand(&mut s, "reply", false, None, &lease);
    let next = Rc::new(());
    assert!(Receipts::demand(&mut s, "next", true, None, &next));
    let receipts = &s.transcript_display.receipts;
    assert!(receipts.entries.contains_key(&None));
    assert!(!receipts.entries.contains_key(&Some("reply".into())));
}

#[test]
fn session_receipt_banner_mutation_preserves_reading_anchor() {
    let (s, _lane) = scrollable_history();
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1100.0, 920.0),
        Env::new(false, 1.0),
    );
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    rt.update(|_, tx| tx.scroll_key_to("message-00023", -37.0));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let find_y = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key))
            .map(|el| el.rect[1])
            .expect("anchored message must be mounted")
    };
    let before_y = find_y(&rt, "message-00023");

    // Simulate an async session-level (`None`) permission receipt fetch failing (e.g. 503),
    // which mounts the session-level receipt error banner above `rows`.
    let (cancel, _cancelled) = bounded(1);
    let (out, result) = bounded(1);
    out.try_send(None).unwrap();
    rt.update(|s, _| {
        let backend =
            crate::platform::block_on(Backend::connect("http://127.0.0.1:1", "")).unwrap();
        let mut backend = backend;
        backend.workspace = "workspace".into();
        backend.session = "ses_fixture".into();
        s.transcript_display.receipts.bind(backend);
        s.transcript_display.receipts.entries.insert(
            None,
            Entry {
                on_screen: true,
                dirty: false,
                job: Some(Job {
                    _cancel: cancel,
                    result,
                    more: false,
                }),
                ..Entry::default()
            },
        );
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state
            .transcript_display
            .receipts
            .entries
            .get(&None)
            .is_some_and(|entry| entry.failed),
        "session-level receipt entry must settle as failed and mount the banner"
    );
    let after_y = find_y(&rt, "message-00023");
    assert!(
        (after_y - before_y).abs() <= 2.0,
        "session receipt banner appearing above rows must preserve reading anchor: before={before_y}, after={after_y}"
    );
}

#[test]
fn receipts_view_exposes_alert_error_listitem_load_more_and_session_disclosure_chevron() {
    let mut state = crate::init();
    state.phase = crate::Phase::Ready;
    let receipt = serde_json::from_value(json!({
        "requestId": "req-a11y",
        "sessionId": "ses_fixture",
        "decision": "once",
        "origin": "codenomad",
        "resources": ["src/main.rs"]
    }))
    .unwrap();
    state.transcript_display.receipts.entries.insert(
        None,
        Entry {
            receipt: vec![receipt],
            next: Some("cursor-2".into()),
            failed: true,
            ..Entry::default()
        },
    );
    crate::chat::actions::Display::toggle(&mut state, "session-permission-receipts");

    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 900.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let tree_str = tree.to_string();
    assert!(
        tree_str.contains("\"role\":\"alert\""),
        "failed receipts load must expose an alert role: {tree_str}"
    );
    assert!(
        rt.find("session-permission-receipts").is_some(),
        "session receipts disclosure button must mount"
    );
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("disclosure-chevron")),
        "session receipts disclosure button must include a disclosure chevron"
    );
    assert!(
        rt.find("permission-receipts-more").is_some(),
        "Load more decisions control must mount when cursor is present"
    );
}
