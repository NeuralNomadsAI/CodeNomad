//! A passage selected in the conversation keeps its highlight and menu across a reconnection.
//! What was undone, rewritten or removed since is neither highlighted nor copied.
use super::reattach_fields::{Local, Server, on_local_server, reattach};
use super::reconnect::frame;
use super::{Gates, SETTLE_DEADLINE};
use crate::State;
use rune::Runtime;
use serde_json::json;
use std::{sync::Arc, time::Instant};

fn words(reply: usize) -> String {
    format!("warm assistant reply {reply}")
}

/// Where that reply is drawn, if it is.
fn drawn(rt: &mut Runtime<State>, reply: usize) -> Option<(f32, f32)> {
    let words = words(reply);
    let found = rt.elements().into_iter().find(|e| {
        e.path.contains("/rows/") && e.text.as_deref().is_some_and(|t| t.contains(&words))
    });
    found.map(|e| (e.rect[0] as f32, e.rect[1] as f32 + 10.0))
}

/// Selects the start of that reply with the mouse.
async fn select(local: &mut Local, reply: usize) -> String {
    for _ in 0..30 {
        frame(&mut local.rt, local.start).await;
    }
    let (x, y) = drawn(&mut local.rt, reply).expect("reply not drawn");
    local.rt.pointer_down(x + 2.0, y);
    local.rt.frame(1.0 / 60.0);
    local.rt.pointer_move(x + 170.0, y);
    local.rt.frame(1.0 / 60.0);
    local.rt.pointer_up(x + 170.0, y);
    for _ in 0..5 {
        frame(&mut local.rt, local.start).await;
    }
    local.rt.selected_text().expect("nothing selected")
}

/// Scrolls up until that reply is well inside the conversation and has stopped moving.
async fn read_higher(local: &mut Local, reply: usize) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let (mut last, mut still) = (None, 0);
    while still < 10 {
        let at = drawn(&mut local.rt, reply);
        let wheel = match at {
            Some((_, y)) if y > 600.0 => -40.0,
            Some((_, y)) if y >= 250.0 => 0.0,
            _ => 40.0,
        };
        if wheel != 0.0 {
            local.rt.wheel(700.0, 420.0, wheel);
        }
        still = if wheel == 0.0 && at == last {
            still + 1
        } else {
            0
        };
        last = at;
        frame(&mut local.rt, local.start).await;
        assert!(Instant::now() < deadline, "reply {reply} never settled");
    }
}

/// Right-clicks the passage: whether the selection's menu opens.
fn open_menu(rt: &mut Runtime<State>, reply: usize) -> bool {
    let (x, y) = drawn(rt, reply).expect("reply not drawn");
    rt.secondary_down(x + 12.0, y);
    rt.secondary_up(x + 12.0, y);
    rt.frame(1.0 / 60.0);
    rt.popup_menu()
        .is_some_and(|menu| menu.find("selection-copy").is_some())
}

#[test]
fn a_selected_passage_keeps_its_highlight_and_menu_across_a_reconnection() {
    for (cut, server) in [("same", Server::Same), ("replaced", Server::Replaced)] {
        crate::platform::block_on(async {
            let gates = Gates::default();
            let mut local = on_local_server(gates.clone()).await;
            let clipboard = rune::clipboard::memory();
            local.rt.use_clipboard(&clipboard);
            // Higher in the history, where nothing redraws the selection by itself.
            read_higher(&mut local, 13).await;
            let passage = select(&mut local, 13).await;
            reattach(&mut local, &gates, server, |_| {}).await;
            assert_eq!(local.rt.selected_text(), Some(passage.clone()), "{cut}");
            assert!(open_menu(&mut local.rt, 13), "{cut}: no selection menu");
            local.rt.resolve_popup(Some("selection-copy")).unwrap();
            local.rt.frame(1.0 / 60.0);
            let copied = clipboard.text().map(|text| text.to_string());
            assert_eq!(copied, Some(passage));
        });
    }
}

#[derive(Clone, Copy, Debug)]
enum Change {
    Undone,
    Rewritten,
    Removed,
}

/// Changes the last reply on the server, and says so when the window can hear it.
fn change(gates: &Gates, change: Change) -> serde_json::Value {
    let pruned = (
        "rpc.codenomad.session-pruning.pruned",
        json!({"sessionID": "ses-warm"}),
    );
    let (kind, data) = match change {
        Change::Undone => {
            let mut reverted = gates.reverted.lock().unwrap();
            reverted.insert("ses-warm".into(), "warm-22".into());
            let data = json!({"sessionID": "ses-warm", "revert": {"messageID": "warm-22"}});
            ("session.revert.staged", data)
        }
        Change::Rewritten => {
            *gates.edited.lock().unwrap() = Some(("warm-23", Some("warm rewritten")));
            pruned
        }
        Change::Removed => {
            *gates.edited.lock().unwrap() = Some(("warm-23", None));
            pruned
        }
    };
    json!({"type": "instance.event", "instanceId": "owned",
        "event": {"type": kind, "created": 1_700_000_100_000u64, "data": data}})
}

#[test]
fn an_open_selection_menu_copies_nothing_that_left_the_conversation() {
    use Change::{Removed, Rewritten, Undone};
    let mut copies = Vec::new();
    for what in [Undone, Rewritten, Removed] {
        // With the server up, then behind a lost connection.
        for (cut, server) in [
            ("none", None),
            ("same", Some(Server::Same)),
            ("replaced", Some(Server::Replaced)),
        ] {
            crate::platform::block_on(async {
                let gates = Gates::default();
                let mut local = on_local_server(gates.clone()).await;
                let clipboard = rune::clipboard::memory();
                local.rt.use_clipboard(&clipboard);
                select(&mut local, 23).await;
                assert!(open_menu(&mut local.rt, 23), "no selection menu");
                match server {
                    Some(server) => {
                        let gates_meanwhile = Arc::new(gates.clone());
                        reattach(&mut local, &gates, server, move |_| {
                            change(&gates_meanwhile, what);
                        })
                        .await;
                    }
                    None => local.frames.send(change(&gates, what)).await.unwrap(),
                }
                for _ in 0..1000 {
                    if drawn(&mut local.rt, 23).is_none() && drawn(&mut local.rt, 21).is_some() {
                        break;
                    }
                    frame(&mut local.rt, local.start).await;
                }
                assert!(
                    drawn(&mut local.rt, 23).is_none(),
                    "{what:?} {cut}: still shown"
                );
                assert_eq!(local.rt.selected_text(), None, "{what:?} {cut}");
                if local.rt.popup_menu().is_some() {
                    local.rt.resolve_popup(Some("selection-copy")).unwrap();
                    local.rt.frame(1.0 / 60.0);
                }
                if let Some(text) = clipboard.text() {
                    copies.push(format!("{what:?} {cut}: {}", text.as_str()));
                }
            });
        }
    }
    assert!(copies.is_empty(), "copied after it left: {copies:#?}");
}

/// The application's own menu (Linux, phones) takes a real press, which must leave the passage
/// selected until the command reads it.
#[test]
fn the_menu_drawn_in_the_window_copies_the_selection() {
    let spec = rune_theme_codenomad::layout::app_spec(
        "selection-menu",
        || {
            let mut s = crate::init();
            s.messages = crate::transport::synthetic();
            s.phase = crate::Phase::Ready;
            s
        },
        crate::view,
    );
    let mut rt = rune_theme_codenomad::layout::headless_popup_runtime(
        spec,
        crate::shell::render::open_popup_fallback,
        (960.0, 760.0),
        rune::Env::new(false, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    let body = rt
        .elements()
        .into_iter()
        .filter(|e| e.path.contains("/body-synthetic-9999/"))
        .max_by_key(|e| e.text.as_ref().map_or(0, |text| text.len()))
        .expect("last message");
    let [x, y, ..] = body.rect;
    let (x, y) = (x as f32 + 2.0, y as f32 + 8.0);
    rt.pointer_down(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(x + 80.0, y);
    rt.pointer_up(x + 80.0, y);
    rt.frame(1.0 / 60.0);
    let passage = rt.selected_text().expect("nothing selected");
    rt.secondary_down(x + 10.0, y);
    rt.secondary_up(x + 10.0, y);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    let (x, y) = rt
        .find("popup-fallback-item-selection-copy")
        .expect("no selection menu");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(clipboard.text().map(|text| text.to_string()), Some(passage));
}
