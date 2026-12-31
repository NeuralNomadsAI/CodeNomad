//! Pictures in open tool blocks: coming back keeps the place.
use super::reading_position::{assert_same_place, choose, open, painted, place, run};
use super::{Gates, ux_fixture};
use crate::{State, chat::reading::Bookmark};
use rune::Runtime;
use serde_json::{Value, json};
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

/// Whether pixels are on screen, not the room kept for them: only they can be enlarged.
fn picture_drawn(rt: &Runtime<State>) -> bool {
    rt.elements()
        .iter()
        .any(|node| node.role == "button" && node.rect[3] > 300.0)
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

/// An answer holding the picture `name` in an open tool block, then `text`.
fn picture_answer(id: &str, name: &str, text: Option<&str>) -> (String, Value) {
    let picture = json!({"type": "file", "name": name, "mime": "image/png",
        "uri": format!("data:image/png;base64,{TALL}")});
    let mut content = vec![json!({"type": "tool", "id": "read", "name": "read",
        "state": {"status": "completed", "content": [picture]}})];
    content.extend(text.map(|text| json!({"type": "text", "text": text})));
    let answer = json!({"id": id, "type": "assistant",
        "time": {"created": 1_700_000_200_000u64, "completed": 1_700_000_200_000u64},
        "content": content});
    ("ses-cold".into(), answer)
}

/// A text long enough to hold a place with or without the picture above it.
fn long_text() -> String {
    let lines: Vec<_> = (0..40).map(|at| format!("answer line {at:02}")).collect();
    lines.join("\n\n")
}

/// The turns added after the history: `answers`, then messages enough to scroll past them.
fn history(gates: &Gates, answers: Vec<(String, Value)>) {
    let mut turns = gates.turns.lock().unwrap();
    turns.extend(answers);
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
    // Most of the picture on screen, then a quarter of it.
    for below in [183.0, 335.0] {
        crate::platform::block_on(async {
            let gates = Gates::default();
            history(&gates, vec![picture_answer("shot", "tall.png", None)]);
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
            assert!(picture_drawn(&rt), "drawn on returning, {below} below");
            assert_same_place(&rt, &left);
            drop(rt);

            // After a restart no height is known before the picture arrives.
            let mut rt = open(&backend, Some(&disk));
            let start = Instant::now();
            choose(&mut rt, start, "ses-a").await;
            choose(&mut rt, start, "ses-cold").await;
            frames(&mut rt, start, 20).await;
            assert!(picture_drawn(&rt), "drawn after a restart, {below} below");
            assert_same_place(&rt, &left);
        });
    }
}

/// Where the element keyed `key` is drawn, from the top of the window.
fn drawn_top(rt: &Runtime<State>, key: &str) -> f64 {
    fn find(node: &Value, key: &str) -> Option<f64> {
        if node["key"] == key {
            return node["bounds"][1].as_f64();
        }
        let children = node["children"].as_array();
        let fields = node.as_object().into_iter().flat_map(|map| map.values());
        children
            .into_iter()
            .flatten()
            .chain(fields)
            .find_map(|child| find(child, key))
    }
    let tree = serde_json::from_str(&format!("{}", rt.accessibility_json())).unwrap();
    find(&tree, key).expect("the element is drawn")
}
#[test]
fn a_place_below_a_picture_comes_back_without_loading_it() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let answers = vec![
            // The text keeps the two tool blocks in rows of their own.
            picture_answer("above", "above.png", Some("between the pictures")),
            picture_answer("shot", "tall.png", Some(&long_text())),
        ];
        history(&gates, answers);
        gates.reads_open.store(true, SeqCst);
        let (backend, _server, _frames) = ux_fixture(gates).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        choose(&mut rt, start, "ses-cold").await;
        frames(&mut rt, start, 10).await;
        // Above the picture, so that it loads; then down into the text after it.
        let shot = |rt: &Runtime<State>| top(rt).filter(|(id, _)| id == "shot");
        for _ in 0..400 {
            if picture_height(&rt) > 300.0 && shot(&rt).is_none() {
                break;
            }
            rt.wheel(700.0, 420.0, 40.0);
            frames(&mut rt, start, 1).await;
        }
        assert!(picture_height(&rt) > 300.0, "the picture is displayed");
        for _ in 0..400 {
            if shot(&rt).is_some_and(|(_, offset)| offset <= -700.0) {
                break;
            }
            rt.wheel(700.0, 420.0, -40.0);
            frames(&mut rt, start, 1).await;
        }
        frames(&mut rt, start, 20).await;
        let left = place(&rt);
        assert_eq!(left.0, "shot");
        let text = drawn_top(&rt, "fragment-shot:0");
        let was = painted(&rt);
        // Leaving records the place and what its message holds.
        choose(&mut rt, start, "ses-a").await;
        let disk = rt.state.session_snapshots.encode_disk_bytes_for_test();
        drop(rt);

        let mut rt = open(&backend, Some(&disk));
        let start = Instant::now();
        choose(&mut rt, start, "ses-a").await;
        choose(&mut rt, start, "ses-cold").await;
        frames(&mut rt, start, 20).await;
        assert_eq!(
            rt.state.transcript_display.pictures.image_count(),
            0,
            "no picture is on screen"
        );
        assert_same_place(&rt, &left);
        let now = drawn_top(&rt, "fragment-shot:0");
        assert!(
            (now - text).abs() < 1.0,
            "the text moved from {text} to {now}; saved {left:?} sizes {}; before: {was}; after: {}",
            saved_sizes(&disk, "ses-cold"),
            painted(&rt)
        );
        // The depth sizes the row while the place is restored, not for the rest of the reading.
        let settling = rt.state.transcript_display.reading().restore_settling();
        let reader = rt.state.reader.as_ref().unwrap();
        assert_eq!(reader.restoring_place(settling), None);
    });
}

/// The sizes saved for `session`, an empty list when none is.
fn saved_sizes(disk: &[u8], session: &str) -> Value {
    match saved(disk, session, 9) {
        Value::Null => json!([]),
        sizes => sizes,
    }
}

/// The field `at` of what is saved for `session`.
fn saved(disk: &[u8], session: &str, at: usize) -> Value {
    let entries: Vec<Vec<Value>> = serde_json::from_slice(disk).unwrap();
    let entry = entries.into_iter().find(|entry| entry[2] == session);
    entry.unwrap().get(at).cloned().unwrap_or_default()
}

#[test]
fn a_picture_which_no_longer_draws_loses_its_saved_size() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        history(
            &gates,
            vec![picture_answer("shot", "tall.png", Some(&long_text()))],
        );
        gates.reads_open.store(true, SeqCst);
        let (backend, _server, _frames) = ux_fixture(gates).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, None);
        let start = Instant::now();
        choose(&mut rt, start, "ses-cold").await;
        frames(&mut rt, start, 10).await;
        for _ in 0..400 {
            let inside = top(&rt).is_some_and(|(id, _)| id == "shot");
            if picture_height(&rt) > 300.0 && !inside {
                break;
            }
            rt.wheel(700.0, 420.0, 20.0);
            frames(&mut rt, start, 1).await;
        }
        for _ in 0..400 {
            if top(&rt).is_some_and(|(id, offset)| id == "shot" && offset <= -183.0) {
                break;
            }
            rt.wheel(700.0, 420.0, -20.0);
            frames(&mut rt, start, 1).await;
        }
        frames(&mut rt, start, 20).await;
        choose(&mut rt, start, "ses-a").await;
        let disk = rt.state.session_snapshots.encode_disk_bytes_for_test();
        assert_ne!(saved_sizes(&disk, "ses-cold"), json!([]));
        drop(rt);

        // The same picture, cut short: it is admitted and cannot be decoded.
        let gates = Gates::default();
        let mut answer = picture_answer("shot", "tall.png", Some(&long_text()));
        answer.1["content"][0]["state"]["content"][0]["uri"] =
            json!(format!("data:image/png;base64,{}", &TALL[..64]));
        history(&gates, vec![answer]);
        gates.reads_open.store(true, SeqCst);
        let (backend, _server, _frames) = ux_fixture(gates).await;
        backend.attest_server().await.unwrap();
        let mut rt = open(&backend, Some(&disk));
        let start = Instant::now();
        choose(&mut rt, start, "ses-a").await;
        choose(&mut rt, start, "ses-cold").await;
        frames(&mut rt, start, 20).await;
        choose(&mut rt, start, "ses-a").await;
        let disk = rt.state.session_snapshots.encode_disk_bytes_for_test();
        assert_eq!(saved(&disk, "ses-cold", 8)[0], "shot", "the place stays");
        assert_eq!(saved_sizes(&disk, "ses-cold"), json!([]));
    });
}
