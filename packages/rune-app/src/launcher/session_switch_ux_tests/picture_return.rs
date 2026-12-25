//! A picture in an open tool block, at the top of the view: coming back keeps the place.
use super::reading_position::{assert_same_place, choose, open, place, run};
use super::{Gates, ux_fixture};
use crate::{State, chat::reading::Bookmark};
use rune::Runtime;
use serde_json::json;
use std::{sync::atomic::Ordering::SeqCst, time::Instant};

/// 40 by 400 pixels.
const TALL: &str = "iVBORw0KGgoAAAANSUhEUgAAACgAAAGQCAYAAADcECLBAAAAAXNSR0IArs4c6QAAAARnQU1BAACxjwv8YQUAAAAJcEhZcwAADsMAAA7DAcdvqGQAAALWSURBVHhezcgxAQAACMAgo9tcA6wABw8zu0dLaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKahCahSWgSmoQmoUloEpqEJqFJaBKaBOYB6PPIxeA88nYAAAAASUVORK5CYII=";

/// Frames long enough for a picture to load: decoded off the frame, it asks for no rebuild here.
async fn frames(rt: &mut Runtime<State>, start: Instant, times: usize) {
    for _ in 0..times {
        run(rt, start, 50, 0.0).await;
        rt.update(|_, _| {});
    }
}

fn picture_height(rt: &Runtime<State>) -> f32 {
    rt.elements()
        .iter()
        .find(|node| node.role == "img" && node.label.as_deref() == Some("tall.png"))
        .map_or(0.0, |node| node.rect[3])
}

fn top(rt: &Runtime<State>) -> Option<(String, f32)> {
    let bounds = rt.state.tool_diff_preferences.history_bounds.get();
    match rt
        .state
        .transcript_display
        .reading()
        .live_bookmark(bounds, false)
    {
        Bookmark::Message { id, offset } => Some((id, offset)),
        Bookmark::Latest => None,
    }
}

fn history(gates: &Gates) {
    let mut turns = gates.turns.lock().unwrap();
    let picture = json!({"type": "file", "name": "tall.png", "mime": "image/png",
        "uri": format!("data:image/png;base64,{TALL}")});
    turns.push((
        "ses-cold".into(),
        json!({"id": "shot", "type": "assistant",
            "time": {"created": 1_700_000_200_000u64, "completed": 1_700_000_200_000u64},
            "content": [{"type": "tool", "id": "read", "name": "read",
                "state": {"status": "completed", "content": [picture]}}]}),
    ));
    for at in 0..14 {
        let text = format!("after the picture {at}\nsecond line\nthird line");
        turns.push((
            "ses-cold".into(),
            json!({"id": format!("after-{at:02}"), "type": "user",
                "time": {"created": 1_700_000_300_000u64 + at}, "text": text}),
        ));
    }
}

#[test]
fn a_place_inside_a_picture_comes_back() {
    for below in [183.0, 283.0] {
        crate::platform::block_on(async {
            let gates = Gates::default();
            history(&gates);
            gates.reads_open.store(true, SeqCst);
            let (backend, _server, _frames) = ux_fixture(gates).await;
            backend.attest_server().await.unwrap();
            let mut rt = open(&backend, None);
            let start = Instant::now();
            choose(&mut rt, start, "ses-cold").await;
            frames(&mut rt, start, 10).await;
            // Above the picture, so that it loads; then down into it.
            let shot = |rt: &Runtime<State>| top(rt).filter(|(id, _)| id == "shot");
            for _ in 0..400 {
                if picture_height(&rt) > 300.0 && shot(&rt).is_none() {
                    break;
                }
                rt.wheel(700.0, 420.0, 20.0);
                frames(&mut rt, start, 1).await;
            }
            for _ in 0..400 {
                if shot(&rt).is_some_and(|(_, offset)| offset <= -below) {
                    break;
                }
                rt.wheel(700.0, 420.0, -20.0);
                frames(&mut rt, start, 1).await;
            }
            frames(&mut rt, start, 20).await;
            assert!(picture_height(&rt) > 300.0, "the picture is displayed");
            let left = place(&rt);
            assert_eq!(left.0, "shot");
            assert!(
                left.1 < -150.0,
                "the top of the view is inside it: {left:?}"
            );
            let disk = rt.state.session_snapshots.encode_disk_bytes_for_test();

            choose(&mut rt, start, "ses-a").await;
            choose(&mut rt, start, "ses-cold").await;
            frames(&mut rt, start, 20).await;
            assert_same_place(&rt, &left);
            drop(rt);

            // After a restart no height is known before the picture arrives.
            let mut rt = open(&backend, Some(&disk));
            let start = Instant::now();
            choose(&mut rt, start, "ses-a").await;
            choose(&mut rt, start, "ses-cold").await;
            frames(&mut rt, start, 20).await;
            assert!(
                picture_height(&rt) > 300.0,
                "the picture is displayed again"
            );
            assert_same_place(&rt, &left);
        });
    }
}
