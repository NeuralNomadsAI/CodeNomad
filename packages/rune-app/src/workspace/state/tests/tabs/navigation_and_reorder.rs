use super::super::*;

#[test]
fn closing_uses_visit_order_after_reordering_and_skips_removed_tabs() {
    let mut rt = runtime(draft_state());
    rt.update(|s, tx| {
        for _ in 0..3 {
            new_tab(s, tx);
        }
        select(s, "tab-0", tx);
        select(s, "tab-3", tx);
        select(s, "tab-1", tx);
        crate::workspace::state::tabs::move_tab(s, "tab-3", "tab-0", false, tx);
        close(s, "tab-0", tx);
        assert_eq!(s.workspace.as_ref().unwrap().active_key(), "tab-1");
        close(s, "tab-1", tx);
        assert_eq!(s.workspace.as_ref().unwrap().active_key(), "tab-3");
        close(s, "tab-3", tx);
        assert_eq!(s.workspace.as_ref().unwrap().active_key(), "tab-2");
    });
}

#[test]
fn move_tab_persists_order_preserves_active_and_aligns_index_shortcuts() {
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0].saved = Tab::Workspace(Workspace {
        folder: "/alpha".into(),
        ..workspace("s-alpha", "")
    });
    ui.entries.push(entry(
        "tab-1".into(),
        Tab::Workspace(Workspace {
            folder: "/beta".into(),
            ..workspace("s-beta", "")
        }),
    ));
    ui.entries.push(entry(
        "tab-2".into(),
        Tab::Workspace(Workspace {
            folder: "/gamma".into(),
            ..workspace("s-gamma", "")
        }),
    ));
    ui.active = 1; // beta is active
    s.workspace = Some(ui);

    let mut rt = runtime(s);
    rt.frame(0.0);

    // Move inactive tab-0 after tab-2 -> order becomes [beta, gamma, alpha], active stays beta (index 0).
    rt.update(|s, tx| {
        assert!(crate::workspace::state::tabs::move_tab(
            s, "tab-0", "tab-2", true, tx
        ));
    });
    {
        let ui = rt.state.workspace.as_ref().unwrap();
        let keys: Vec<&str> = ui.entries.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["tab-1", "tab-2", "tab-0"]);
        assert_eq!(ui.active, 0, "active tab index tracks moved active tab");
        assert_eq!(ui.active_key(), "tab-1");
        let snapshot = ui.snapshot();
        assert_eq!(snapshot.active, Some(0));
        let folders: Vec<&str> = snapshot
            .tabs
            .iter()
            .filter_map(|t| match t {
                Tab::Workspace(w) => Some(w.folder.as_str()),
                Tab::Blank | Tab::SideCar(_) => None,
            })
            .collect();
        assert_eq!(folders, ["/beta", "/gamma", "/alpha"]);
    }

    // Ctrl+1..3 (`select_index`) follows the new visual order: index 2 selects alpha (tab-0).
    rt.update(|s, tx| select_index(s, 2, tx));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-0");
    rt.update(|s, tx| select_index(s, 1, tx));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-2");

    // No-op move (moving tab-2 before tab-0 when already immediately before it) returns false.
    rt.update(|s, tx| {
        assert!(!crate::workspace::state::tabs::move_tab(
            s, "tab-2", "tab-0", false, tx
        ));
    });
}

#[test]
fn full_shell_tab_strip_scroll_buttons_and_pointer_drag_reorder_work_end_to_end() {
    use rune_theme_codenomad::tabs::scroll;

    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0].saved = Tab::Workspace(Workspace {
        folder: "/repo-00".into(),
        ..workspace("s-0", "")
    });
    for i in 1..10 {
        ui.entries.push(entry(
            format!("tab-{i}"),
            Tab::Workspace(Workspace {
                folder: format!("/repo-long-project-{i:02}"),
                ..workspace(&format!("s-{i}"), "")
            }),
        ));
    }
    ui.active = 0;
    s.workspace = Some(ui);

    let mut rt = rune::Runtime::new(s, crate::view, (640.0, 480.0), rune::Env::new(false, 1.0));
    rt.poll = Some(|s, _, tx| crate::shell::poll(s, tx));
    rt.frame(0.0);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }

    // Overflowing tabs in 640px shell scroll with an overlay scrollbar (no chevron buttons).
    assert!(
        rt.state.shell.tab_strip.has_overflow(),
        "expected overflowing shell tab bar"
    );
    assert!(
        !rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("project-tabs-scroll-next")
                || e.key.as_deref() == Some("project-tabs-scroll-prev"))
    );

    // Wheel over the overflowing tab strip scrolls horizontally and returns cleanly to 0.
    let scroller = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(scroll::SCROLL_KEY))
        .unwrap();
    let sx = scroller.rect[0] + scroller.rect[2] * 0.5;
    let sy = scroller.rect[1] + scroller.rect[3] * 0.5;
    rt.wheel_event(rune::WheelEvent::new(0.0, -140.0).at(sx, sy));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.shell.tab_strip.scroll_offset() > 50.0);
    rt.wheel_event(rune::WheelEvent::new(0.0, 200.0).at(sx, sy));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.shell.tab_strip.scroll_offset() <= 0.5);

    // Drag tab-0 after tab-1: tab-0 translates with pointer and tab-1 slides left to open the gap.
    let occ0_before = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("occurrence-tab-0"))
        .unwrap()
        .rect;
    let t0 = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("t-tab-0"))
        .unwrap();
    let occ1 = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("occurrence-tab-1"))
        .unwrap();
    rt.pointer_down(t0.rect[0] + t0.rect[2] * 0.5, t0.rect[1] + t0.rect[3] * 0.5);
    rt.pointer_move(
        occ1.rect[0] + occ1.rect[2] - 4.0,
        occ1.rect[1] + occ1.rect[3] * 0.5,
    );
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state.shell.tab_strip.is_dragging(),
        "expected active tab drag state during shell tab drag"
    );
    let occ0_drag = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("occurrence-tab-0"))
        .unwrap()
        .rect;
    assert!(
        occ0_drag[0] > occ0_before[0] + 40.0,
        "expected dragged tab-0 to translate horizontally with pointer"
    );
    rt.pointer_up(
        occ1.rect[0] + occ1.rect[2] - 4.0,
        occ1.rect[1] + occ1.rect[3] * 0.5,
    );
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    let ui = rt.state.workspace.as_ref().unwrap();
    assert_eq!(ui.entries[0].key, "tab-1");
    assert_eq!(ui.entries[1].key, "tab-0");
    assert_eq!(ui.active, 1, "active tab-0 stays active at its new index 1");
}
