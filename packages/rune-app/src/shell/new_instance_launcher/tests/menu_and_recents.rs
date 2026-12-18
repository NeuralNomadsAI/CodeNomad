use super::super::*;
use super::{click, send_key, settle, workspace_runtime};
use crate::{catalog::Project, shell};

#[test]
fn secondary_click_and_keyboard_on_new_tab_button_open_menu_and_restore_focus() {
    let mut rt = workspace_runtime(false);

    // Secondary click on an ordinary tab opens that tab's menu.
    let (tx_tab, ty_tab) = rt.find("t-tab-0").expect("tab 0");
    rt.secondary_down(tx_tab, ty_tab);
    rt.secondary_up(tx_tab, ty_tab);
    settle(&mut rt);
    assert!(!is_open(&rt.state));
    let menu = rt.popup_menu().expect("project tab context menu");
    assert!(menu.find("rename").is_some());
    assert!(menu.find("keep").is_none());
    rt.resolve_popup(Some("rename")).unwrap();
    settle(&mut rt);
    assert!(crate::shell::tab_rename::is_open(&rt.state));
    send_key(&mut rt, Key::Escape, Mods::default());

    // Secondary click on the `+` button opens NewInstanceLauncher.
    let (x, y) = rt.find(NEW_TAB_KEY).expect("new tab button");
    let expected_shortcut = crate::settings::shortcut_label(&rt.state, "new-instance");
    assert!(rt.elements().iter().any(|el| {
        el.key.as_deref() == Some(NEW_TAB_KEY)
            && el
                .help
                .as_ref()
                .is_some_and(|help| help.ends_with(&format!("({expected_shortcut})")))
    }));
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(&mut rt);
    assert!(is_open(&rt.state));

    // Escape closes and returns focus to `+`.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!is_open(&rt.state));
    let focused = rt
        .elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key);
    assert_eq!(focused.as_deref(), Some(NEW_TAB_KEY));

    // Pressing Down, ContextMenu, or Shift+F10 while `+` is focused opens NewInstanceLauncher.
    send_key(&mut rt, Key::Down, Mods::default());
    assert!(is_open(&rt.state));
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!is_open(&rt.state));

    send_key(&mut rt, Key::ContextMenu, Mods::default());
    assert!(is_open(&rt.state));
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!is_open(&rt.state));

    send_key(
        &mut rt,
        Key::Function(10),
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert!(is_open(&rt.state));
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!is_open(&rt.state));
    let focused = rt
        .elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key);
    assert_eq!(focused.as_deref(), Some(NEW_TAB_KEY));
}

#[test]
fn lists_deduplicated_recents_filters_joins_via_open_badge_and_opens_second_tab_on_row() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, tx| {
        assert!(open(s, tx));
    });
    settle(&mut rt);

    // Search field uses Search input mode and disables autofill.
    assert_eq!(view::QUERY_INPUT_MODE, rune::InputMode::Search);
    assert_eq!(view::QUERY_AUTOFILL, rune::Autofill::Off);

    // Excludes temporary project and deduplicates open tabs against launcher projects.
    let (entries, has_any) = filtered_entries(&rt.state);
    assert!(has_any);
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].path, "/repos/alpha");
    assert_eq!(entries[0].open_tab_index, Some(0));
    assert_eq!(entries[1].path, "/repos/beta");
    assert_eq!(entries[1].open_tab_index, Some(1));
    assert_eq!(entries[2].path, "/repos/gamma");
    assert_eq!(entries[2].open_tab_index, None);

    // Non-matching filter shows no-match empty state.
    rt.update(|s, _| set_query_for_test(s, "does-not-exist"));
    settle(&mut rt);
    let (none, has_any) = filtered_entries(&rt.state);
    assert!(has_any);
    assert!(none.is_empty());

    // Filtering for "beta" and clicking its OPEN badge switches to existing tab 1 without creating a 3rd tab.
    rt.update(|s, _| set_query_for_test(s, "beta"));
    settle(&mut rt);
    click(&mut rt, &open_badge_key(0));
    assert!(!is_open(&rt.state));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);

    // Reopening the launcher, filtering for "beta", and pressing Enter opens a 2nd independent tab for "/repos/beta".
    rt.update(|s, tx| {
        assert!(open(s, tx));
        set_query_for_test(s, "beta");
    });
    settle(&mut rt);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(!is_open(&rt.state));
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 3);
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 2);
    assert_eq!(
        rt.state.screen.launcher().map(|l| l.folder.text.as_str()),
        Some("/repos/beta")
    );
    assert!(
        rt.state.screen.launcher().is_some_and(|l| l.pending),
        "selecting an already-open recent row must open an independent occurrence"
    );
}

#[test]
fn popover_opens_dismisses_outside_and_gates_temporary_action() {
    let mut rt_without_temp = workspace_runtime(false);
    rt_without_temp.update(|s, tx| {
        assert!(open_with_return_focus(s, Some(NEW_TAB_KEY.into()), tx));
    });
    settle(&mut rt_without_temp);
    assert!(rt_without_temp.find(DIALOG_KEY).is_some());
    assert!(rt_without_temp.find(TEMPORARY_BUTTON).is_none());
    assert!(
        rt_without_temp.find("close").is_none(),
        "transient Recent tabs popover must not render a close button"
    );

    // Clicking outside the popover dismisses it.
    rt_without_temp.pointer_down(1200.0, 600.0);
    rt_without_temp.pointer_up(1200.0, 600.0);
    settle(&mut rt_without_temp);
    assert!(!is_open(&rt_without_temp.state));

    // When backend advertises temporary-workspaces, the header hourglass button is shown and focusable.
    let mut rt_with_temp = workspace_runtime(true);
    rt_with_temp.update(|s, tx| {
        assert!(open(s, tx));
    });
    settle(&mut rt_with_temp);
    let temp_btn = rt_with_temp
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(TEMPORARY_BUTTON))
        .expect("temporary button");
    assert!(temp_btn.focusable);
}

#[test]
fn command_palette_omits_recent_tabs_matching_solid() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, tx| {
        tx.focus("command-palette-toggle", true);
        shell::command_palette::open(s, tx);
    });
    settle(&mut rt);
    assert!(rt.find("command-palette-item-recent-tabs").is_none());

    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!shell::command_palette::is_open(&rt.state));
    let focused = rt
        .elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key);
    assert_eq!(focused.as_deref(), Some("command-palette-toggle"));
}

#[test]
fn failed_open_restores_focus_and_auth_or_reconnect_dismisses_menu() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, tx| {
        while s
            .workspace
            .as_ref()
            .is_some_and(|ui| ui.tab_count() < workspace::MAX_TABS_LIMIT)
        {
            let i = s.workspace.as_ref().unwrap().tab_count();
            workspace::new_tab(s, tx);
            let filler = Project {
                id: format!("filler-{i}"),
                path: format!("/repos/filler-{i}"),
                temporary: false,
            };
            workspace::opened(s, &filler);
        }
        workspace::select_index(s, 0, tx);
        assert!(open_with_return_focus(s, Some(NEW_TAB_KEY.into()), tx));
    });
    settle(&mut rt);
    rt.update(|s, _| {
        set_query_for_test(s, "gamma");
    });
    settle(&mut rt);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(!is_open(&rt.state));
    assert_eq!(
        rt.state.screen.launcher().and_then(|l| l.error),
        Some("rune.open_error")
    );
    let focused = rt
        .elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key);
    assert_eq!(focused.as_deref(), Some(NEW_TAB_KEY));

    // Authentication expiration dismisses NewInstanceLauncher.
    rt.update(|s, tx| {
        assert!(open(s, tx));
    });
    settle(&mut rt);
    assert!(is_open(&rt.state));
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = true;
        }
    });
    settle(&mut rt);
    assert!(!is_open(&rt.state));

    // Connection generation bump dismisses NewInstanceLauncher.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = false;
        }
        assert!(open(s, tx));
    });
    settle(&mut rt);
    assert!(is_open(&rt.state));
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.connection_generation += 1;
        }
    });
    settle(&mut rt);
    assert!(!is_open(&rt.state));
}
