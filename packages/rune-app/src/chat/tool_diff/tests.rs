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
