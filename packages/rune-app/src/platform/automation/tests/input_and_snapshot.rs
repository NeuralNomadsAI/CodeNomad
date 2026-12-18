use super::super::{
    keys,
    snapshot::{CapturedTree, RefStore, SnapshotOptions, render_snapshot},
};
use super::extract_ref;
use rune::{Env, Key, Mods, Runtime, TextEdit, col, text};
use rune_theme_codenomad::{
    Space, TextRole,
    layout::{self, Layout},
};
use serde_json::json;

/// Real `rune::Runtime<RealUiState>` harness proving `Tx::focus`, `Tx::send_key` (both `press`
/// and `type`), `Tx::scroll_to`, and `rt.accessibility_json()` work end-to-end.
struct RealUiState {
    input: TextEdit,
    presses: Vec<String>,
}

fn real_ui_view(s: &RealUiState, _: &mut rune::Cx<RealUiState>) -> rune::El {
    let mut list = col()
        .key("items-list")
        .full_width()
        .remaining()
        .scroll(rune::ScrollSpec::default());
    for i in 0..20 {
        list = list.child(
            text(format!("Row {i}"))
                .text_role(TextRole::Body)
                .pad(Space::Xs),
        );
    }
    col()
        .full_width()
        .full_height()
        .child(text("Automation Fixture").text_role(TextRole::Body))
        .child(
            layout::input(&s.input)
                .key("composer-field")
                .label("Message composer")
                .on_edit(|st: &mut RealUiState| &mut st.input),
        )
        .child(
            layout::button("Send message", false, |st: &mut RealUiState| {
                st.presses.push("enter".into());
            })
            .key("submit-btn"),
        )
        .child(list)
}

#[test]
fn chord_parser_maps_named_keys_modifiers_and_refuses_unknown() {
    let enter = keys::parse_chord("Enter").unwrap();
    assert_eq!(enter.key, Key::Enter);
    assert_eq!(enter.mods, Mods::default());

    let shift_tab = keys::parse_chord("Shift+Tab").unwrap();
    assert_eq!(shift_tab.key, Key::Tab);
    assert!(shift_tab.mods.shift);

    let mod_k = keys::parse_chord("Mod+K").unwrap();
    assert_eq!(mod_k.key, Key::Command('k'));
    assert!(mod_k.mods.cmd);

    let f5 = keys::parse_chord("F5").unwrap();
    assert_eq!(f5.key, Key::Function(5));

    let plus = keys::parse_chord("+").unwrap();
    assert_eq!(plus.key, Key::Text("+".into()));

    let space = keys::parse_chord("Space").unwrap();
    assert_eq!(space.key, Key::Text(" ".into()));

    let shift_a = keys::parse_chord("Shift+a").unwrap();
    assert_eq!(shift_a.key, Key::Text("A".into()));
    assert!(shift_a.mods.shift);

    // `type` with newlines sends literal Key::Text (never synthesizes Key::Enter).
    let multiline = keys::text_key_events("first\r\nsecond\nthird", true);
    assert_eq!(multiline.len(), 3);
    assert_eq!(multiline[2].key, Key::Text("first\nsecond\nthird".into()));
    assert!(!multiline.iter().any(|ev| ev.key == Key::Enter));

    assert!(keys::parse_chord("Bogus+K").is_err());
    assert!(keys::parse_chord("UnknownKeyName").is_err());
    assert!(keys::parse_chord("F13").is_err());
}

#[test]
fn snapshot_renders_outline_expands_ref_filters_query_and_collapses_budget() {
    let sample = json!({
        "role": "window",
        "name": "CodeNomad Rune",
        "children": [
            {
                "role": "navigation",
                "name": "Sessions",
                "key": "nav-sessions",
                "children": [
                    { "role": "button", "name": "New session", "key": "btn-new", "actions": ["click", "focus"] },
                    { "role": "button", "name": "Search sessions", "key": "btn-search", "actions": ["click", "focus"] }
                ]
            },
            {
                "role": "main",
                "key": "main-pane",
                "children": [
                    { "role": "heading", "name": "Conversation", "level": 2 },
                    { "role": "label", "name": "Hello Rune" },
                    { "role": "text-input", "name": "Prompt", "value": "draft text", "key": "composer", "states": ["focused"], "actions": ["focus", "set-value"] }
                ]
            }
        ]
    });
    let tree = CapturedTree::from_accessibility_json(&sample).unwrap();
    let mut refs = RefStore::default();

    let full = render_snapshot(
        &tree,
        &mut refs,
        SnapshotOptions {
            root_ref: None,
            query: None,
            budget: 32_000,
        },
    )
    .unwrap();
    assert_eq!(full.collapsed, 0);
    assert!(full.text.contains("navigation \"Sessions\""));
    assert!(full.text.contains("button \"New session\""));
    assert!(full.text.contains("heading \"Conversation\""));
    assert!(full.text.contains("level=2"));
    assert!(full.text.contains("text \"Hello Rune\""));
    assert!(
        full.text.contains("textbox \"Prompt\"")
            && full.text.contains("value=\"draft text\"")
            && full.text.contains("focused")
    );

    // Query filters by role or text while keeping ancestors.
    let filtered = render_snapshot(
        &tree,
        &mut refs,
        SnapshotOptions {
            root_ref: None,
            query: Some("Search sessions"),
            budget: 32_000,
        },
    )
    .unwrap();
    assert!(filtered.text.contains("navigation \"Sessions\""));
    assert!(filtered.text.contains("button \"Search sessions\""));
    assert!(!filtered.text.contains("button \"New session\""));
    assert!(!filtered.text.contains("Hello Rune"));

    // Expanding by ref shows only that subtree.
    let nav_ref = full
        .text
        .lines()
        .find(|line| line.contains("navigation \"Sessions\""))
        .and_then(extract_ref)
        .unwrap();
    let subtree = render_snapshot(
        &tree,
        &mut refs,
        SnapshotOptions {
            root_ref: Some(&nav_ref),
            query: None,
            budget: 32_000,
        },
    )
    .unwrap();
    assert!(subtree.text.contains("button \"New session\""));
    assert!(!subtree.text.contains("Conversation"));

    // Tight budget collapses subtrees cleanly with `(+N hidden)` or `(+N more)`.
    let tight = render_snapshot(
        &tree,
        &mut refs,
        SnapshotOptions {
            root_ref: None,
            query: None,
            budget: 200,
        },
    )
    .unwrap();
    assert!(tight.collapsed > 0);
    assert!(tight.text.contains("hidden)") || tight.text.contains("more)"));

    // Unknown ref fails with the standard stale-element error.
    let missing = render_snapshot(
        &tree,
        &mut refs,
        SnapshotOptions {
            root_ref: Some("e999"),
            query: None,
            budget: 32_000,
        },
    );
    assert!(missing.is_err());
}

#[test]
fn real_rune_runtime_supports_inspect_focus_type_press_and_scroll() {
    let mut rt = Runtime::new(
        RealUiState {
            input: TextEdit::new("old value"),
            presses: Vec::new(),
        },
        real_ui_view,
        (400.0, 300.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let a11y = rt.accessibility_json();
    let tree = CapturedTree::from_accessibility_json(&a11y).unwrap();
    let mut refs = RefStore::default();
    let rendered = render_snapshot(
        &tree,
        &mut refs,
        SnapshotOptions {
            root_ref: None,
            query: None,
            budget: 32_000,
        },
    )
    .unwrap();
    assert!(rendered.text.contains("textbox \"Message composer\""));
    assert!(rendered.text.contains("button \"Send message\""));

    let composer_ref = rendered
        .text
        .lines()
        .find(|line| line.contains("textbox \"Message composer\""))
        .and_then(extract_ref)
        .unwrap();
    let composer_target = refs.get(&composer_ref).unwrap();
    assert_eq!(composer_target.key.as_deref(), Some("composer-field"));
    assert!(composer_target.editable);

    // Step 1: focus the text field via Tx::focus + frame commit.
    let key = composer_target.key.clone().unwrap();
    rt.update(|_, tx| tx.focus(key, false));
    rt.frame(0.0);
    assert_eq!(rt.presented_focus_key(), Some("composer-field"));

    // Step 2: type with clear=true via Tx::send_key -> replaces "old value".
    let replace_events = keys::text_key_events("hello rune", true);
    rt.update(|_, tx| {
        for ev in replace_events {
            tx.send_key(ev);
        }
    });
    rt.frame(0.0);
    assert_eq!(rt.state.input.text, "hello rune");

    // Step 3: type with clear=false -> appends.
    let append_events = keys::text_key_events("!", false);
    rt.update(|_, tx| {
        for ev in append_events {
            tx.send_key(ev);
        }
    });
    rt.frame(0.0);
    assert_eq!(rt.state.input.text, "hello rune!");

    // Step 4: focus button + press Enter via Tx::focus then Tx::send_key.
    rt.update(|_, tx| tx.focus("submit-btn", true));
    rt.frame(0.0);
    assert_eq!(rt.presented_focus_key(), Some("submit-btn"));
    let enter = keys::parse_chord("Enter").unwrap();
    rt.update(|_, tx| tx.send_key(enter));
    rt.frame(0.0);
    assert_eq!(rt.state.presses, ["enter"]);

    // Step 5: scroll keyed scroll container via Tx::scroll_to_instant.
    let (scroll_key, [x, y, max_y]) = tree.first_scrollable_key().unwrap();
    assert_eq!(scroll_key, "items-list");
    assert!(max_y > 0.0);
    let target_y = (y + 120.0).min(max_y);
    rt.update(|_, tx| tx.scroll_to_instant(scroll_key, x, target_y));
    rt.frame(0.0);
    let after = CapturedTree::from_accessibility_json(&rt.accessibility_json()).unwrap();
    let (_, [_, moved_y, _]) = after.first_scrollable_key().unwrap();
    assert!(
        moved_y > y,
        "expected scroll_to_instant to advance y from {y} to {moved_y}"
    );
}

#[test]
fn real_rune_runtime_multiline_type_never_fires_enter_submit_handler() {
    let mut rt = Runtime::new(
        RealUiState {
            input: TextEdit::new(""),
            presses: Vec::new(),
        },
        |s: &RealUiState, _| {
            col().full_width().full_height().child(
                layout::input(&s.input)
                    .key("single-line")
                    .label("Subject")
                    .on_edit(|st: &mut RealUiState| &mut st.input)
                    .on_key(|st: &mut RealUiState, ev, _| {
                        if ev.key == Key::Enter {
                            st.presses.push("submitted".into());
                            true
                        } else {
                            false
                        }
                    }),
            )
        },
        (320.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("single-line", false));
    rt.frame(0.0);

    let events = keys::text_key_events("hello\nworld", true);
    rt.update(|_, tx| {
        for ev in events {
            tx.send_key(ev);
        }
    });
    rt.frame(0.0);
    assert!(
        rt.state.presses.is_empty(),
        "type with newline must not trigger Enter submit handler"
    );
    assert!(rt.state.input.text.contains("hello"));
    assert!(rt.state.input.text.contains("world"));
}
