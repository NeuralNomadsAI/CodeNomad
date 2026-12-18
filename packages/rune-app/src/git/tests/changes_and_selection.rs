use super::*;

#[test]
fn large_status_preserves_sticky_rows_and_never_stages_hidden_whitespace() {
    let mut changes = Changes::default();
    let mut statuses: Vec<_> = (0..2700)
        .map(|n| {
            change(
                format!("{n:04}.rs"),
                n < 1000,
                n == 1001,
                (n == 2699) as u64,
            )
        })
        .collect();
    assert!(changes.replace(statuses.clone(), true));
    assert!(!changes.replace(statuses.clone(), true));
    assert_eq!(changes.count(), 2699);
    assert_eq!(changes.visible(Section::Staged).count(), 200);
    assert_eq!(changes.visible(Section::Unstaged).count(), 201);
    let last = changes.current.clone().unwrap();
    assert_eq!(last.path, "2699.rs");
    let first = Id {
        path: "0000.rs".into(),
        section: Section::Staged,
    };
    changes.select(first, false, false);
    changes.select(last.clone(), false, true);
    assert_eq!(changes.paths(&last).len(), 201);
    assert!(!changes.paths(&last).contains(&"1001.rs".into()));
    assert_eq!(
        changes.show_more(Section::Unstaged).unwrap().path,
        "0200.rs"
    );
    changes.select(
        Id {
            path: "0000.rs".into(),
            section: Section::Unstaged,
        },
        false,
        false,
    );
    assert_eq!(changes.visible(Section::Unstaged).count(), 401);
    statuses.pop();
    assert!(changes.replace(statuses, true));
    assert_eq!(changes.visible(Section::Unstaged).count(), 400);
}

#[test]
fn action_focus_reaches_same_file_in_its_new_section() {
    let mut ui = ui();
    let mut row = change("a-container", false, false, 2);
    let neighbor = change("a", true, false, 0);
    statuses(&mut ui, vec![neighbor.clone(), row.clone()]);
    let id = ui.changes.current.clone().unwrap();
    let focus = ui
        .changes
        .focus_order(Some(&id.action_key("stage")))
        .unwrap();
    row.staged = row.unstaged.take();
    statuses(&mut ui, vec![neighbor, row]);
    assert_ne!(
        Id {
            section: Section::Staged,
            path: "a".into()
        }
        .action_key("container"),
        Id {
            section: Section::Staged,
            path: "a-container".into()
        }
        .key()
    );
    assert_eq!(
        ui.changes.focus_after(focus.clone(), true),
        Some(
            Id {
                section: Section::Staged,
                path: id.path
            }
            .key()
        )
    );
    assert_eq!(
        ui.changes.focus_after(focus, false).as_deref(),
        Some("git-section-unstaged")
    );
}

#[test]
fn stage_or_unstage_a_rename_requires_both_paths_but_a_copy_requires_one() {
    let mut changes = Changes::default();
    let mut rename = change("new", true, false, 1);
    rename.original_path = Some("old".into());
    rename.staged.as_mut().unwrap().kind = "renamed".into();
    let mut copy = change("copy", true, false, 1);
    copy.original_path = Some("source".into());
    copy.staged.as_mut().unwrap().kind = "copied".into();
    changes.replace(vec![rename, copy], false);
    assert_eq!(
        changes.paths(&Id {
            section: Section::Staged,
            path: "new".into()
        }),
        ["old", "new"]
    );
    assert_eq!(
        changes.paths(&Id {
            section: Section::Staged,
            path: "copy".into()
        }),
        ["copy"]
    );
}

#[test]
fn shift_and_ctrl_selection_preserve_initial_anchor_and_clear_on_escape() {
    let mut changes = Changes::default();
    let entries = vec![
        change("a.rs", false, false, 10),
        change("b.rs", false, false, 2),
        change("c.rs", false, false, 1),
    ];
    assert!(changes.replace(entries, true));
    // Initial auto-selection picks the most-changed file (a.rs) with no explicit click yet.
    let a = Id {
        section: Section::Unstaged,
        path: "a.rs".into(),
    };
    let b = Id {
        section: Section::Unstaged,
        path: "b.rs".into(),
    };
    let c = Id {
        section: Section::Unstaged,
        path: "c.rs".into(),
    };
    assert_eq!(changes.current.as_ref(), Some(&a));

    // Shift-clicking c.rs immediately selects the full range a..=c using current as anchor.
    changes.select(c.clone(), false, true);
    assert!(changes.is_selected(&a));
    assert!(changes.is_selected(&b));
    assert!(changes.is_selected(&c));
    assert_eq!(changes.paths(&c), vec!["a.rs", "b.rs", "c.rs"]);

    // Escape / clear_bulk returns to single selection on current.
    assert!(changes.clear_bulk());
    assert!(!changes.clear_bulk());
    assert!(changes.is_selected(&a));
    assert!(!changes.is_selected(&b));
    assert!(!changes.is_selected(&c));

    // Ctrl-clicking c.rs from single selection on a.rs keeps a.rs AND adds c.rs.
    changes.select(c.clone(), true, false);
    assert!(changes.is_selected(&a));
    assert!(!changes.is_selected(&b));
    assert!(changes.is_selected(&c));
    assert_eq!(changes.paths(&a), vec!["a.rs", "c.rs"]);
}

#[test]
fn changes_panel_keyboard_shift_enter_and_escape_manage_bulk_selection() {
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    let mut s = crate::init();
    let mut owner = ui();
    owner.online = true;
    owner.shown = true;
    owner.mode = Mode::Changes;
    statuses(
        &mut owner,
        vec![
            change("a.rs", false, false, 10),
            change("b.rs", false, false, 2),
            change("c.rs", false, false, 1),
        ],
    );
    s.git.owner = Some(owner);

    let mut rt = Runtime::new(
        s,
        |s, _| {
            crate::strings::with_locale("en", || super::super::view::panel(s, 360.0, rune::el()))
        },
        (360.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Focus row c.rs and activate with Shift+Enter from initial selection a.rs -> selects a, b, c.
    let key_c = Id {
        section: Section::Unstaged,
        path: "c.rs".into(),
    }
    .key();
    rt.update(|_, tx| tx.focus(&key_c, true));
    rt.frame(0.0);
    let shift_enter = KeyEvent {
        key: Key::Enter,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    };
    rt.key(shift_enter.clone());
    rt.key_up(shift_enter);
    rt.frame(0.0);

    let owner = rt.state.git.owner.as_ref().unwrap();
    assert_eq!(owner.changes.action_rows(Section::Unstaged).len(), 3);
    assert!(
        rt.find("git-bulk-unstaged").is_some(),
        "bulk stage button must mount for multi-row selection"
    );

    // Pressing Escape on the Changes panel clears bulk selection back to the single current row.
    let esc = KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    };
    rt.key(esc.clone());
    rt.key_up(esc);
    rt.frame(0.0);

    let owner = rt.state.git.owner.as_ref().unwrap();
    assert_eq!(owner.changes.action_rows(Section::Unstaged).len(), 1);
    let single_stage = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("git-bulk-unstaged"))
        .expect("single selected row must render Stage file · <path> button");
    assert!(
        single_stage
            .label
            .as_deref()
            .is_some_and(|label| label.contains(" · ")),
        "single-row stage bar must include file path: {:?}",
        single_stage.label
    );
    let row_id = &owner.changes.action_rows(Section::Unstaged)[0].id;
    let els = rt.elements();
    assert!(
        els.iter()
            .any(|el| el.key.as_deref() == Some(&row_id.action_key("preview"))),
        "Changes row must expose Preview action"
    );
    assert!(
        els.iter()
            .any(|el| el.key.as_deref() == Some(&row_id.action_key("stage"))),
        "Changes row must expose Stage action"
    );
    let menu_trigger = format!("{}:trigger", row_id.action_key("menu"));
    assert!(
        els.iter()
            .any(|el| el.key.as_deref() == Some(menu_trigger.as_str())),
        "Changes row must expose More actions menu trigger"
    );
}
