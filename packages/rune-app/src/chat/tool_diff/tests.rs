use super::cache::{Cache, RETAINED};
use super::parse::parse_patch;
use super::preferences::Preferences;
use crate::chat::document::TOOL_LIMIT;
use rune_theme_codenomad::{git_diff::DiffMode, layout::DrawnRect};
use std::rc::Rc;

#[test]
fn admission_never_evicts_a_still_visible_diff() {
    let mut cache = Cache::default();
    let preferences = Preferences::default();
    preferences.history_bounds.set([0.0, 0.0, 100.0, 100.0]);
    let patch = "@@ -1 +1 @@\n-A\n+B";
    let cards: Vec<_> = (0..RETAINED)
        .map(|_| Rc::new(DrawnRect::new([5.0, 5.0, 10.0, 10.0])))
        .collect();
    for (i, visible) in cards.iter().enumerate() {
        assert!(cache.load(
            &i.to_string(),
            patch,
            "file.rs",
            visible,
            &preferences,
            (DiffMode::Split, true)
        ));
    }
    let next = Rc::new(DrawnRect::new([5.0, 5.0, 10.0, 10.0]));
    for _ in 0..3 {
        assert!(!cache.load(
            "next",
            patch,
            "file.rs",
            &next,
            &preferences,
            (DiffMode::Split, true)
        ));
        assert!(cache.entries.iter().any(|entry| entry.key == "0"));
    }
    cards[0].set([5.0, 150.0, 10.0, 10.0]);
    assert!(cache.load(
        "next",
        patch,
        "file.rs",
        &next,
        &preferences,
        (DiffMode::Split, true)
    ));
    assert!(!cache.entries.iter().any(|entry| entry.key == "0"));
    assert_eq!(cache.entries.len(), RETAINED);
}

#[test]
fn a_partial_parse_never_replaces_the_raw_patch() {
    for patch in [
        "@@ -1 +1 @@\n-A\n+B\n@@ -4294967296 +4294967296 @@\n-C\n+D",
        "@@ -1 +1 @@\n-A\n+B\n+C",
        "@@ -1,2 +1,2 @@\n-A\n+B",
    ] {
        assert!(parse_patch(patch, "file.rs").is_empty());
    }
    assert!(!parse_patch("@@ -1 +1 @@\n-A\n+B", "file.rs").is_empty());
}

#[test]
fn a_small_patch_with_expensive_word_pairing_stays_raw() {
    let patch = format!(
        "@@ -1,4 +1,4 @@\n{}{}",
        format!("-{}\n", "!".repeat(999)).repeat(4),
        format!("+{}\n", "?".repeat(999)).repeat(4)
    );
    assert!(patch.encode_utf16().count() < TOOL_LIMIT);
    assert!(parse_patch(&patch, "file.rs").is_empty());
}

#[test]
fn audit_chat_mixed_patch_never_hides_the_second_operation() {
    for operation in [
        "*** Delete File: b.rs",
        "*** Add File: b.rs\n+added",
        "*** Move to: b.rs",
    ] {
        let patch = format!(
            "*** Begin Patch\n*** Update File: a.rs\n@@\n-old\n+new\n{operation}\n*** End Patch"
        );
        assert!(parse_patch(&patch, "a.rs").is_empty(), "{operation}");
    }
}

fn unified_edit() -> rune::Runtime<crate::State> {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    let row = crate::history::decode_message(&serde_json::json!({
        "id":"m", "type":"assistant", "time":{"completed":1}, "content":[
            {"type":"tool", "id":"e", "name":"edit", "state":{"status":"completed",
                "input":{"filePath":"a.rs"}, "metadata":{"diff":format!("@@ -1 +1 @@\n-old\n+new {}", "wide ".repeat(24))}}}
        ]
    }))
    .unwrap();
    s.messages.push(row.into());
    let mut rt = rune::Runtime::new(s, crate::view, (500.0, 900.0), rune::Env::new(false, 1.0));
    for _ in 0..12 {
        rt.frame(0.016);
    }
    assert!(rt.find("tool-m:1:e-diff").is_some());
    let diff = rt.state.transcript_display.diffs.read("tool-m:1:e");
    assert!(diff.mode() == DiffMode::Unified && diff.wrap());
    rt
}

#[test]
fn audit_chat_split_diff_wraps_without_losing_the_unified_choice() {
    let mut rt = unified_edit();
    for (control, mode, wrap) in [
        ("wrap", DiffMode::Unified, false),
        ("mode", DiffMode::Split, true),
        ("wrap", DiffMode::Split, true),
        ("mode", DiffMode::Unified, false),
    ] {
        let (x, y) = rt.find(&format!("tool-m:1:e-{control}")).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..12 {
            rt.frame(0.016);
        }
        let diff = rt.state.transcript_display.diffs.read("tool-m:1:e");
        assert!(diff.mode() == mode);
        assert_eq!(diff.wrap(), wrap, "wrap after {control}");
    }
}

#[test]
fn audit_chat_wrap_changed_in_search_survives_return_to_cached_diff() {
    use codenomad_client::search::{Hit, Kind};
    let mut rt = unified_edit();
    rt.update(|s, _| {
        s.transcript_display.search_highlight = Some(crate::chat::search_hit::SearchHit::new(
            &Hit {
                session: "s".into(),
                message: "m".into(),
                role: "assistant".into(),
                kind: Kind::Tool,
                part: 0,
                excerpt: "new".into(),
            },
            "new",
            false,
        ));
        s.revision += 1;
    });
    rt.frame(0.016);
    assert!(rt.find("tool-m:1:e-diff").is_none());
    let (x, y) = rt.find("tool-m:1:e-wrap").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert!(rt.state.transcript_display.toggled("tool-m:1:e-wrap"));
    rt.update(|s, _| {
        s.transcript_display.search_highlight = None;
        s.revision += 1;
    });
    for _ in 0..12 {
        rt.frame(0.016);
    }
    assert!(rt.find("tool-m:1:e-diff").is_some());
    assert!(!rt.state.transcript_display.diffs.read("tool-m:1:e").wrap());
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Meanwhile {
    Nothing,
    Writing,
    Undone,
    Removed,
}

/// Selects the whole of a 300-line diff, most of whose lines are not drawn, and opens its menu.
/// The conversation then changes, and Copy is picked before that is drawn. `rest`: the frames the
/// pointer stays still before the right-click; past about twenty, Rune already reports the selection
/// as partial at the press. `writing`: the diff's reply is still being written when the menu opens;
/// a later one starts otherwise. Returns what was selected and what was copied.
fn copy_from_a_long_diff(
    rest: usize,
    writing: bool,
    meanwhile: Meanwhile,
) -> (String, Option<String>) {
    use crate::transport::{Event, decode_event};
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    let lines: String = (0..300).map(|i| format!("\n+line {i:03}")).collect();
    let time = if writing {
        serde_json::json!({})
    } else {
        serde_json::json!({"completed":1})
    };
    let row = crate::history::decode_message(&serde_json::json!({
        "id":"m", "type":"assistant", "time":time, "content":[
            {"type":"tool", "id":"e", "name":"edit", "state":{"status":"completed",
                "input":{"filePath":"a.rs"}, "metadata":{"diff":format!("@@ -0,0 +1,300 @@{lines}")}}}
        ]
    }))
    .unwrap();
    s.messages.push(row.into());
    let (out, incoming) = codenomad_client::bounded(8);
    s.incoming = Some(incoming);
    let mut rt = rune::Runtime::new(s, crate::view, (900.0, 700.0), rune::Env::new(false, 1.0));
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let reply = if writing { "m" } else { "live" };
    let send = |kind: &str| {
        let envelope = serde_json::json!({"type":"instance.event", "instanceId":"w",
            "event":{"type":kind, "data":{"sessionID":"s", "assistantMessageID":reply,
                "ordinal":0, "delta":"writing "}}});
        out.send_blocking(decode_event(&envelope, "w", "s").unwrap())
            .unwrap();
    };
    let start_reply = || {
        if !writing {
            send("session.step.started");
        }
        send("session.text.started");
        send("session.text.delta");
    };
    if writing {
        start_reply();
    }
    let frames = |rt: &mut rune::Runtime<crate::State>| {
        for _ in 0..30 {
            rt.frame(0.016);
        }
    };
    frames(&mut rt);
    let line = rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref().is_some_and(|t| t.starts_with("line ")) && e.rect[1] > 200.0);
    let [x, y, ..] = line.expect("a diff line").rect;
    let (x, y) = (x as f32 + 2.0, y as f32 + 5.0);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    rt.key(rune::KeyEvent {
        key: rune::Key::Command('a'),
        mods: rune::edit::Mods {
            cmd: true,
            ctrl: !cfg!(target_os = "macos"),
            logo: cfg!(target_os = "macos"),
            ..Default::default()
        },
    });
    frames(&mut rt);
    let selected = rt.selected_text().expect("nothing selected");
    assert!(selected.contains("line 000") && selected.contains("line 299"));
    rt.pointer_move(x + 10.0, y);
    for _ in 0..rest {
        rt.frame(0.016);
    }
    rt.secondary_down(x + 10.0, y);
    rt.secondary_up(x + 10.0, y);
    rt.frame(0.016);
    assert!(rt.popup_menu().is_some(), "no selection menu");
    match meanwhile {
        Meanwhile::Nothing => {}
        Meanwhile::Writing if writing => send("session.text.delta"),
        Meanwhile::Writing => start_reply(),
        Meanwhile::Undone => out.send_blocking(Event::RevertChanged).unwrap(),
        Meanwhile::Removed => out.send_blocking(Event::HistoryInvalidated).unwrap(),
    }
    // Only where something arrived: an idle poll reports a change too, which no frame here draws.
    if meanwhile != Meanwhile::Nothing {
        rt.update_if(|s, tx| crate::poll(s, 1.0, tx));
    }
    rt.resolve_popup(Some("selection-copy")).unwrap();
    rt.frame(0.016);
    (selected, clipboard.text().map(|text| text.to_string()))
}

#[test]
fn a_long_diff_is_still_copied_while_a_reply_is_written() {
    let lost: Vec<_> = [false, true]
        .into_iter()
        .filter(|&writing| {
            let (selected, copied) = copy_from_a_long_diff(5, writing, Meanwhile::Writing);
            copied != Some(selected)
        })
        .collect();
    assert!(lost.is_empty(), "not copied, already writing: {lost:?}");
}

#[test]
fn a_long_diff_gone_before_the_pick_is_not_copied() {
    use Meanwhile::{Removed, Undone};
    let mut copies = Vec::new();
    for change in [Undone, Removed] {
        for writing in [false, true] {
            if copy_from_a_long_diff(5, writing, change).1.is_some() {
                copies.push((change, writing));
            }
        }
    }
    assert!(copies.is_empty(), "copied after it left: {copies:?}");
}

#[test]
fn a_long_diff_is_copied_after_the_pointer_has_rested() {
    let (selected, copied) = copy_from_a_long_diff(30, false, Meanwhile::Nothing);
    assert_eq!(copied, Some(selected));
    // The menu kept no text then: a selection still partial at the pick copies nothing.
    assert_eq!(copy_from_a_long_diff(30, false, Meanwhile::Writing).1, None);
}
