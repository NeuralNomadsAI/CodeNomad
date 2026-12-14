use super::cache::{Cache, RETAINED};
use super::parse::parse_patch;
use super::preferences::Preferences;
use crate::chat::document::TOOL_LIMIT;
use crate::components::diff::DiffMode;
use rune_theme_codenomad::layout::DrawnRect;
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
        if mode == DiffMode::Split {
            let line = rt
                .elements()
                .into_iter()
                .find(|el| !el.exiting && el.path.ends_with("/new/code/text"))
                .unwrap();
            assert!(
                line.rect[2] <= 500.0,
                "split line overflows: {:?}",
                line.rect
            );
        }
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
