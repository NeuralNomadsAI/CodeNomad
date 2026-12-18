use super::*;

#[test]
fn discard_requires_explicit_confirmation_cancel_and_enter_stay_safe() {
    let state = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        Some("a".repeat(40)),
        vec![modified("src/lib.rs", false, true)],
        vec![],
    );
    let mut rt = Runtime::new(state, render_panel, (420.0, 640.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Clicking the inline discard icon opens the alertdialog without mutating.
    click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
    assert!(overlay_open(&rt.state));
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .requests
            .mutation
            .is_none()
    );
    let tree = rt.accessibility_json();
    let dialog = find_node(&tree, theme::DISCARD_DIALOG).expect("discard alertdialog");
    assert_eq!(dialog["role"], "alert-dialog");
    let cancel = find_node(&tree, theme::DISCARD_CANCEL).expect("discard cancel button");
    find_node(&tree, theme::DISCARD_CONFIRM).expect("discard confirm button");
    assert!(
        has_state(cancel, "focused"),
        "Cancel must receive initial focus so reflex Enter never discards"
    );
    let mut dialog_texts = Vec::new();
    collect_text(dialog, &mut dialog_texts);
    let joined = dialog_texts.join(" | ");
    assert!(
        joined.contains("Discard changes")
            && joined.contains("cannot be undone")
            && !joined.contains("Delete \""),
        "discard confirmation must use Discard copy and explicitly warn that the action is irreversible: {joined}"
    );

    // Pressing Enter while Cancel is focused dismisses safely without mutating.
    press_key(&mut rt, Key::Enter);
    assert!(!overlay_open(&rt.state));
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .requests
            .mutation
            .is_none()
    );

    // Re-open and cancel via Escape.
    click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
    assert!(overlay_open(&rt.state));
    press_key(&mut rt, Key::Escape);
    assert!(!overlay_open(&rt.state));
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .requests
            .mutation
            .is_none()
    );

    // Re-open and click Cancel button explicitly.
    click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
    click(&mut rt, theme::DISCARD_CANCEL);
    assert!(!overlay_open(&rt.state));
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .requests
            .mutation
            .is_none()
    );
}

#[test]
fn discard_modal_dismisses_on_lifecycle_transitions_and_stale_status() {
    let make_rt = || {
        let state = make_state(
            dummy_backend(),
            std::sync::Arc::new(|| {}),
            Some("a".repeat(40)),
            vec![modified("src/lib.rs", false, true)],
            vec![],
        );
        let mut rt = Runtime::new(state, render_panel, (420.0, 640.0), Env::new(true, 1.0));
        settle(&mut rt);
        rt
    };

    // Mode change closes pending discard.
    let mut rt = make_rt();
    click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
    assert!(overlay_open(&rt.state));
    rt.update(|s, _| s.git.owner.as_mut().unwrap().set_mode(Mode::History));
    settle(&mut rt);
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .pending_discard
            .is_none()
    );

    // dismiss_panel_overlays clears pending discard.
    let mut rt = make_rt();
    click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
    assert!(overlay_open(&rt.state));
    rt.update(dismiss_panel_overlays);
    settle(&mut rt);
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .pending_discard
            .is_none()
    );

    // Going offline, hiding, deactivating, or detaching session clears pending discard.
    for transition in [0, 1, 2, 3] {
        let mut rt = make_rt();
        click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
        assert!(
            rt.state
                .git
                .owner
                .as_ref()
                .unwrap()
                .pending_discard
                .is_some()
        );
        rt.update(|s, _| {
            let ui = s.git.owner.as_mut().unwrap();
            match transition {
                0 => ui.online(false),
                1 => ui.show(false),
                2 => ui.activate(false),
                _ => ui.detach_session(),
            }
        });
        settle(&mut rt);
        assert!(
            rt.state
                .git
                .owner
                .as_ref()
                .unwrap()
                .pending_discard
                .is_none(),
            "transition {transition} must close pending discard modal"
        );
    }

    // Disappearing target row on status refresh dismisses the modal; stale index disables Confirm while Cancel remains active.
    let mut rt = make_rt();
    click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
    rt.update(|s, _| {
        let ui = s.git.owner.as_mut().unwrap();
        ui.index_checked = None;
    });
    settle(&mut rt);
    let tree = rt.accessibility_json();
    let confirm = find_node(&tree, theme::DISCARD_CONFIRM).expect("confirm button");
    let cancel = find_node(&tree, theme::DISCARD_CANCEL).expect("cancel button");
    assert!(has_state(confirm, "disabled"));
    assert!(!has_state(cancel, "disabled"));
    rt.update(|s, _| {
        let ui = s.git.owner.as_mut().unwrap();
        ui.accept(
            Lane::Changes,
            Value::Changes(vec![], None, ui.index_revision),
        );
    });
    settle(&mut rt);
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .pending_discard
            .is_none(),
        "modal must close automatically when targeted row disappears"
    );

    // Adding an unstaged edit to a staged file while the modal is open escalates scope -> dismisses modal.
    let staged_only = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        Some("a".repeat(40)),
        vec![modified("src/lib.rs", true, false)],
        vec![],
    );
    let mut rt = Runtime::new(
        staged_only,
        render_panel,
        (420.0, 640.0),
        Env::new(true, 1.0),
    );
    settle(&mut rt);
    click(&mut rt, "git-row-staged:discard:src/lib.rs");
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .pending_discard
            .as_ref()
            .is_some_and(|pending| pending.also_unstaged.is_empty())
    );
    rt.update(|s, _| {
        let ui = s.git.owner.as_mut().unwrap();
        ui.accept(
            Lane::Changes,
            Value::Changes(
                vec![modified("src/lib.rs", true, true)],
                None,
                ui.index_revision,
            ),
        );
    });
    settle(&mut rt);
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .pending_discard
            .is_none(),
        "modal must close when status refresh adds unstaged edits to a staged discard target"
    );
}

#[test]
fn compact_overflow_menu_exposes_discard_and_opens_cancel_focused_dialog() {
    let long_path = "packages/rune-app/src/git/very_long_filename_for_overflow.rs";
    let state = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        Some("a".repeat(40)),
        vec![modified(long_path, false, true)],
        vec![],
    );
    let mut rt = Runtime::new(
        state,
        render_compact_panel,
        (260.0, 640.0),
        Env::new(true, 1.0),
    );
    settle(&mut rt);

    let trigger = format!("git-row-unstaged:menu:{long_path}:trigger");
    let discard_item = format!("git-row-unstaged:menu:{long_path}:item:discard");
    click(&mut rt, &trigger);
    let tree = rt.accessibility_json();
    assert!(find_node(&tree, &discard_item).is_some());

    click(&mut rt, &discard_item);
    let tree = rt.accessibility_json();
    assert!(find_node(&tree, theme::DISCARD_DIALOG).is_some());
    let cancel = find_node(&tree, theme::DISCARD_CANCEL).expect("discard cancel button");
    assert!(has_state(cancel, "focused"));
}
