use super::*;
use crate::composer::{
    model_picker::{model_picker_popover, model_picker_row},
    prompt_picker::{
        RowKind, empty_row as prompt_empty_row, picker_row, popover as prompt_popover, scroll_list,
    },
};
use crate::shell::notices::worktrees::{WorktreeOption, delete_dialog};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Mods, Runtime, TextEdit, col};

fn click<S: 'static>(rt: &mut Runtime<S>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.frame(0.02);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}

fn find_a11y_by_key<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node.get("key").and_then(Value::as_str) == Some(key) {
        return Some(node);
    }
    node.get("children")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|child| find_a11y_by_key(child, key))
}

fn find_a11y_by_name<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
    if node.get("name").and_then(Value::as_str) == Some(name) {
        return Some(node);
    }
    node.get("children")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|child| find_a11y_by_name(child, name))
}

fn collect_roles<'a>(node: &'a Value, role: &str, out: &mut Vec<&'a Value>) {
    if node.get("role").and_then(Value::as_str) == Some(role) {
        out.push(node);
    }
    if let Some(children) = node.get("children").and_then(Value::as_array) {
        for child in children {
            collect_roles(child, role, out);
        }
    }
}

fn has_state(node: &Value, state: &str) -> bool {
    node.get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|v| v.as_str() == Some(state)))
}

fn focus_within<S: 'static>(rt: &mut Runtime<S>, key: &str) -> bool {
    let mut within = false;
    rt.update(|_, tx| within = tx.focus_within(key));
    within
}

#[test]
fn scrollable_listbox_exposes_aria_states_and_keeps_focus_in_external_input() {
    struct State {
        query: TextEdit,
        active: usize,
        activations: Vec<&'static str>,
        hovers: Vec<&'static str>,
    }

    const ITEMS: [(&str, &str, bool); 3] = [
        ("opt-0", "Open file", false),
        ("opt-1", "Split view", false),
        ("opt-2", "Unavailable action", true),
    ];

    let mut rt = Runtime::new(
        State {
            query: TextEdit::new(""),
            active: 0,
            activations: Vec::new(),
            hovers: Vec::new(),
        },
        |s, cx| {
            layout::render(cx, |_| {
                let active_key = Some(ITEMS[s.active].0.to_owned());
                let search = layout::hinted_field(&s.query, "Filter actions")
                    .label("Filter actions")
                    .active_descendant(active_key)
                    .on_edit(|s: &mut State| &mut s.query)
                    .build(&crate::field_kit(layout::dark()))
                    .key("picker-search");

                let rows = ITEMS
                    .iter()
                    .enumerate()
                    .map(|(idx, &(key, label, disabled))| {
                        palette_option_row(
                            key.to_owned(),
                            None,
                            label,
                            Some("Action detail"),
                            None,
                            label.to_owned(),
                            label.to_owned(),
                            false,
                            false,
                            s.active == idx,
                            disabled,
                            move |s: &mut State, hovered, _| {
                                if hovered {
                                    s.active = idx;
                                    s.hovers.push(key);
                                }
                            },
                            move |s: &mut State, _| {
                                s.activations.push(key);
                            },
                        )
                    });
                let list = scrollable_listbox("picker-list", "Actions", 220.0, None, true, rows);
                col().w(360.0).h(320.0).child(search).child(list)
            })
        },
        (360.0, 320.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("picker-search", true));
    rt.frame(0.02);
    assert!(focus_within(&mut rt, "picker-search"));

    let tree = rt.accessibility_json();
    let listbox = find_a11y_by_key(&tree, "picker-list").expect("listbox node");
    assert_eq!(listbox["role"], "list-box");
    assert_eq!(listbox["name"], "Actions");

    let input = find_a11y_by_name(&tree, "Filter actions").expect("search input");
    assert_eq!(input["activeDescendant"], "opt-0");

    let opt0 = find_a11y_by_key(&tree, "opt-0").expect("opt-0");
    let opt1 = find_a11y_by_key(&tree, "opt-1").expect("opt-1");
    let opt2 = find_a11y_by_key(&tree, "opt-2").expect("opt-2");
    assert_eq!(opt0["role"], "list-box-option");
    assert!(has_state(opt0, "selected"));
    assert!(!has_state(opt1, "selected"));
    assert!(has_state(opt2, "disabled"));

    // Hovering an enabled option updates activeDescendant while keeping focus in search input.
    let (x1, y1) = rt.find("opt-1").expect("opt-1");
    rt.pointer_move(x1, y1);
    rt.frame(0.02);
    assert_eq!(rt.state.active, 1);
    assert!(focus_within(&mut rt, "picker-search"));
    let tree = rt.accessibility_json();
    let input = find_a11y_by_name(&tree, "Filter actions").expect("search input");
    assert_eq!(input["activeDescendant"], "opt-1");

    // Clicking an enabled option activates once and preserves keyboard focus in search input.
    click(&mut rt, "opt-1");
    assert_eq!(rt.state.activations, vec!["opt-1"]);
    assert!(focus_within(&mut rt, "picker-search"));

    // Hovering and clicking a disabled option neither activates nor steals focus.
    let (x2, y2) = rt.find("opt-2").expect("opt-2");
    rt.pointer_move(x2, y2);
    rt.frame(0.02);
    click(&mut rt, "opt-2");
    assert_eq!(rt.state.activations, vec!["opt-1"]);
    assert!(!rt.state.hovers.contains(&"opt-2"));
    assert!(focus_within(&mut rt, "picker-search"));
}

#[test]
fn prompt_picker_popover_retains_composer_focus_and_handles_loading_and_empty_states() {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mode {
        Loading,
        Populated,
        Empty,
    }

    struct State {
        draft: TextEdit,
        mode: Mode,
        selected: usize,
        activations: Vec<&'static str>,
    }

    let mut rt = Runtime::new(
        State {
            draft: TextEdit::new("/"),
            mode: Mode::Loading,
            selected: 0,
            activations: Vec::new(),
        },
        |s, cx| {
            layout::render(cx, |_| {
                let mut input = layout::composer_input(&s.draft, "Message")
                    .key("composer-input")
                    .label("Composer")
                    .on_edit(|s: &mut State| &mut s.draft);
                if s.mode == Mode::Populated {
                    input = input.active_descendant(format!("prompt-item-{}", s.selected));
                }

                let mut list = col().key("prompt-items").w_full();
                let loading_note = match s.mode {
                    Mode::Loading => {
                        list = list.child(prompt_empty_row("Searching..."));
                        None
                    }
                    Mode::Empty => {
                        list = list.child(prompt_empty_row("No results"));
                        None
                    }
                    Mode::Populated => {
                        list = list
                            .child(picker_row(
                                "prompt-item-0".into(),
                                RowKind::Command,
                                "/review",
                                Some("Review current diff"),
                                None,
                                "/review",
                                s.selected == 0,
                                |s: &mut State, _| s.activations.push("/review"),
                            ))
                            .child(picker_row(
                                "prompt-item-1".into(),
                                RowKind::Agent,
                                "Scout",
                                Some("Find files"),
                                Some("Subagent"),
                                "Scout",
                                s.selected == 1,
                                |s: &mut State, _| s.activations.push("Scout"),
                            ));
                        Some("Refreshing...")
                    }
                };

                let mut overlays = Vec::new();
                prompt_popover::<State>(
                    "prompt-picker",
                    "composer-anchor",
                    360.0,
                    480.0,
                    "Commands",
                    loading_note,
                    scroll_list(list, |_| {}),
                    &mut overlays,
                );

                let root = col().size(480.0, 360.0).child(
                    col()
                        .key("composer-anchor")
                        .w(360.0)
                        .h(48.0)
                        .absolute(20.0, 280.0)
                        .child(input),
                );
                layout::with_overlays(root, overlays)
            })
        },
        (480.0, 360.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("composer-input", true));
    rt.frame(0.02);
    assert!(focus_within(&mut rt, "composer-input"));

    // Loading state renders message and zero option rows.
    let tree = rt.accessibility_json();
    assert!(tree.to_string().contains("Searching..."));
    let mut options = Vec::new();
    collect_roles(&tree, "list-box-option", &mut options);
    assert!(options.is_empty());

    // Populated state exposes activeDescendant, option ARIA states, and single-click activation
    // without moving keyboard focus out of the composer input.
    rt.update(|s, _| s.mode = Mode::Populated);
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let composer = find_a11y_by_key(&tree, "composer-input").expect("composer input");
    assert_eq!(composer["activeDescendant"], "prompt-item-0");
    let first = find_a11y_by_key(&tree, "prompt-item-0").expect("first option");
    assert!(has_state(first, "selected"));

    click(&mut rt, "prompt-item-1");
    assert_eq!(rt.state.activations, vec!["Scout"]);
    assert!(focus_within(&mut rt, "composer-input"));

    // Empty state clears options and shows the empty message.
    rt.update(|s, _| s.mode = Mode::Empty);
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    assert!(tree.to_string().contains("No results"));
    let mut options = Vec::new();
    collect_roles(&tree, "list-box-option", &mut options);
    assert!(options.is_empty());
}

#[test]
fn model_picker_popover_wires_active_descendant_disabled_options_and_scrim_dismissal() {
    struct State {
        open: bool,
        search: TextEdit,
        chosen: Vec<&'static str>,
        outside_clicks: usize,
    }

    let mut rt = Runtime::new(
        State {
            open: true,
            search: TextEdit::new(""),
            chosen: Vec::new(),
            outside_clicks: 0,
        },
        |s, cx| {
            layout::render(cx, |_| {
                let mut overlays = Vec::new();
                if s.open {
                    let list = col()
                        .w_full()
                        .child(model_picker_row(
                            "model-a".into(),
                            "Alpha",
                            Some("provider/alpha"),
                            true,
                            false,
                            false,
                            |s: &mut State, _| s.chosen.push("model-a"),
                            |_, _, _| {},
                        ))
                        .child(model_picker_row(
                            "model-b".into(),
                            "Beta",
                            Some("provider/beta"),
                            false,
                            true,
                            false,
                            |s: &mut State, _| s.chosen.push("model-b"),
                            |_, _, _| {},
                        ))
                        .child(model_picker_row(
                            "model-disabled".into(),
                            "Offline",
                            Some("provider/offline"),
                            false,
                            false,
                            true,
                            |s: &mut State, _| s.chosen.push("model-disabled"),
                            |_, _, _| {},
                        ));
                    model_picker_popover(
                        "model-anchor",
                        "Models",
                        &s.search,
                        "Search models",
                        "Clear",
                        Some("model-b".into()),
                        |s: &mut State| &mut s.search,
                        |s: &mut State, _| s.search = TextEdit::new(""),
                        |_: &mut State, _, _| false,
                        |s: &mut State, _| s.open = false,
                        None,
                        list,
                        None,
                        Some(520.0),
                        &mut overlays,
                    );
                }
                let root = col()
                    .size(520.0, 420.0)
                    .child(
                        layout::button("Model", false, |s: &mut State| s.open = !s.open)
                            .key("model-anchor")
                            .absolute(20.0, 360.0),
                    )
                    .child(
                        layout::button("Outside", false, |s: &mut State| s.outside_clicks += 1)
                            .key("outside-btn")
                            .absolute(420.0, 20.0),
                    );
                layout::with_overlays(root, overlays)
            })
        },
        (520.0, 420.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("model-search", true));
    rt.frame(0.02);
    assert!(focus_within(&mut rt, "model-search"));

    let tree = rt.accessibility_json();
    let search = find_a11y_by_name(&tree, "Search models").expect("model search input");
    assert_eq!(search["activeDescendant"], "model-b");

    let disabled = find_a11y_by_key(&tree, "model-disabled").expect("disabled model");
    assert!(has_state(disabled, "disabled"));
    let disabled_el = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("model-disabled"))
        .expect("disabled element");
    assert!(!disabled_el.focusable);

    // Clicking disabled option does not activate and keeps focus in model-search.
    click(&mut rt, "model-disabled");
    assert!(rt.state.chosen.is_empty());
    assert!(focus_within(&mut rt, "model-search"));

    // Clicking enabled option activates once and keeps focus in model-search.
    click(&mut rt, "model-b");
    assert_eq!(rt.state.chosen, vec!["model-b"]);
    assert!(focus_within(&mut rt, "model-search"));

    // Outside click dismisses via anchored scrim without leaking press to underlying control.
    click(&mut rt, "outside-btn");
    assert!(!rt.state.open);
    assert_eq!(rt.state.outside_clicks, 0);
}

#[test]
fn worktree_delete_listbox_exposes_positions_blocks_disabled_submitting_and_activates_once() {
    struct State {
        selected: String,
        submitting: bool,
        picks: Vec<String>,
    }

    let mut rt = Runtime::new(
        State {
            selected: "feat-a".into(),
            submitting: false,
            picks: Vec::new(),
        },
        |s, cx| {
            layout::render(cx, |_| {
                let options = [
                    WorktreeOption {
                        slug: "feat-a",
                        label: "Feature A",
                        selected: s.selected == "feat-a",
                    },
                    WorktreeOption {
                        slug: "feat-b",
                        label: "Feature B",
                        selected: s.selected == "feat-b",
                    },
                ];
                let dialog = delete_dialog(
                    "Delete worktree",
                    "Choose a worktree to remove.",
                    "Target",
                    &options,
                    false,
                    false,
                    "Force",
                    None,
                    layout::button("Close", false, |_: &mut State| {}),
                    "Cancel",
                    "Delete",
                    s.submitting,
                    s.submitting,
                    (640.0, 480.0),
                    |s: &mut State, slug, _| {
                        s.selected = slug.clone();
                        s.picks.push(slug);
                    },
                    |_: &mut State| {},
                    |_: &mut State, _| {},
                    |_: &mut State, _| {},
                    |_: &mut State, _, _| false,
                    |_: &mut State, _| {},
                    |_: &mut State, _| {},
                );
                layout::with_overlays(col().size(640.0, 480.0), vec![dialog])
            })
        },
        (640.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.frame(0.02);

    let tree = rt.accessibility_json();
    let list = find_a11y_by_key(&tree, "worktree-delete-list").expect("worktree delete listbox");
    assert_eq!(list["role"], "list-box");
    let opt_a = find_a11y_by_key(&tree, "worktree-delete-option-feat-a").expect("feat-a");
    let opt_b = find_a11y_by_key(&tree, "worktree-delete-option-feat-b").expect("feat-b");
    assert_eq!(opt_a["setSize"], 2);
    assert_eq!(opt_b["setSize"], 2);
    assert_eq!(opt_a["position"], 1);
    assert_eq!(opt_b["position"], 2);
    assert!(has_state(opt_a, "selected"));
    assert!(!has_state(opt_b, "selected"));

    // Pointer click selects once.
    click(&mut rt, "worktree-delete-option-feat-b");
    assert_eq!(rt.state.picks, vec!["feat-b"]);

    // Keyboard Enter activates focused option once.
    rt.update(|_, tx| tx.focus("worktree-delete-option-feat-a", true));
    rt.frame(0.02);
    let enter = KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    };
    rt.key(enter.clone());
    rt.frame(0.02);
    rt.key_up(enter);
    rt.frame(0.02);
    assert_eq!(rt.state.picks, vec!["feat-b", "feat-a"]);

    // While submitting, options are disabled, non-focusable, and ignore clicks.
    rt.update(|s, _| s.submitting = true);
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let opt_b = find_a11y_by_key(&tree, "worktree-delete-option-feat-b").expect("feat-b disabled");
    assert!(has_state(opt_b, "disabled"));
    let opt_b_el = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("worktree-delete-option-feat-b"))
        .expect("feat-b element");
    assert!(!opt_b_el.focusable);
    click(&mut rt, "worktree-delete-option-feat-b");
    assert_eq!(rt.state.picks, vec!["feat-b", "feat-a"]);
}
