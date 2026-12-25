use super::{english, primary_mods, project_runtime, send_key, settle, workspace_state};
use crate::{backend::Backend, shell::shortcuts};
use rune::{Env, Key, Mods};

#[test]
fn clicking_a_project_with_a_conversation_routes_the_first_character_to_its_draft() {
    let mut s = workspace_state(2);
    let backend = Backend {
        workspace: "header-windows".into(),
        session: "session".into(),
        ..Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
    };
    crate::workspace::bound(&mut s, &backend);
    s.show_chat();
    let mut rt = project_runtime(s);
    rt.update(|s, tx| crate::workspace::select(s, "tab-1", tx));
    settle(&mut rt);
    let (x, y) = rt.find("t-tab-0").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.focused && e.key.as_deref() == Some("history"))
    );
    send_key(&mut rt, Key::Text("é".into()), Mods::default());
    assert_eq!(rt.state.draft.text, "é");
    assert!(rt.state.draft.focused);
}

#[test]
fn focus_prompt_returns_from_either_floating_panel_with_the_draft_intact() {
    let mut rt = project_runtime(workspace_state(1));
    rt.set_viewport((390.0, 844.0), 1.0);
    rt.update(|s, _| s.draft.insert("draft"));
    settle(&mut rt);
    for key in ["sessions-panel-toggle", "right-panel-toggle"] {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(&mut rt);
        assert!(rt.state.shell.has_floating());
        send_key(&mut rt, Key::Command('p'), primary_mods(false));
        assert!(!rt.state.shell.has_floating());
        assert!(rt.state.draft.focused);
        assert_eq!(rt.state.draft.text, "draft");
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn panel_worktree_confirmation_modal_blocks_shortcuts_occludes_preview_and_dismisses_on_escape() {
    let mut rt = project_runtime(workspace_state(2));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
    assert!(!shortcuts::modal_open(&rt.state));

    rt.update(|s, tx| crate::panel_scripts::fixture_open_worktree_confirmation(s, tx));
    settle(&mut rt);
    assert!(shortcuts::modal_open(&rt.state));
    assert!(crate::shell::occludes_preview(&rt.state));
    assert!(crate::shell::shortcut_blocked_for_menu(&rt.state));
    assert!(rt.find("panel-worktree-dialog").is_some());

    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_index(),
        0,
        "panel worktree confirmation modal must block app shortcuts"
    );

    // Escape dismisses the modal dialog and restores shortcut dispatch.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(
        !crate::panel_scripts::worktree_confirmation_open(&rt.state),
        "Escape must dismiss panel worktree confirmation modal"
    );
    assert!(!shortcuts::modal_open(&rt.state));
    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);
}

#[cfg(any(
    target_arch = "wasm32",
    target_os = "windows",
    target_os = "macos",
    target_os = "linux"
))]
#[test]
fn viewport_picker_stays_open_through_preview_sync_and_blocks_shortcuts() {
    let mut s = workspace_state(2);
    let backend = Backend {
        workspace: "project-0".into(),
        session: "session-0".into(),
        ..Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
    };
    crate::workspace::bound(&mut s, &backend);
    s.show_chat();
    let page = crate::preview::PreviewKey::new("tab-0", "session-0");
    s.preview.sessions.insert(
        page.clone(),
        crate::preview::state::SessionPreview::new("http://127.0.0.1:3000/".into(), false),
    );
    s.preview.shown.insert(page);
    let mut rt = project_runtime(s);

    crate::preview::fixture_open_viewport_picker(&mut rt.state);
    crate::preview::sync(&mut rt.state);
    settle(&mut rt);

    // Opening the preview's own viewport picker must not occlude the preview or self-dismiss.
    assert!(!crate::shell::occludes_preview(&rt.state));
    assert!(crate::preview::viewport_picker_open(&rt.state));

    // Shortcuts and zoom accelerators still yield while the picker overlay is open.
    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_index(),
        0,
        "viewport picker overlay must block app shortcuts"
    );
    send_key(&mut rt, Key::Command('='), primary_mods(false));
    assert!(
        (rt.state.ui_zoom - 1.0).abs() < 1e-4,
        "viewport picker overlay must block zoom accelerators"
    );

    // Dismissing the picker restores shortcut dispatch.
    rt.state.input_scope = std::rc::Rc::new(());
    assert!(!crate::preview::viewport_picker_open(&rt.state));
    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);
}

#[test]
fn files_search_ime_blocks_shortcuts_only_while_search_is_open() {
    let mut rt = project_runtime(workspace_state(2));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);

    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut files = crate::files::Ui::new(
        backend,
        "/repo".into(),
        crate::platform::reads::Reads::default(),
        rt.state.wake.clone(),
    );
    files.presentation.search.open = true;
    files
        .presentation
        .search
        .query
        .ime(&rune::edit::Ime::Preedit("ni".into(), None, Vec::new()));
    rt.state.files = Some(files);
    assert!(shortcuts::any_editor_composing(&rt.state));

    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_index(),
        0,
        "open Files search IME composition must block app shortcuts"
    );

    // Closing search mid-composition must immediately release the IME shortcut guard.
    rt.update(|s, tx| {
        s.files.as_mut().unwrap().presentation.search.close(tx);
    });
    assert!(!shortcuts::any_editor_composing(&rt.state));
    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_index(),
        1,
        "closing Files search must unblock app shortcuts even if query kept preedit"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn popup_fallback_overlay_blocks_shortcuts() {
    let mut rt = rune_theme_codenomad::layout::headless_popup_runtime(
        rune_theme_codenomad::layout::app_spec(
            "popup-fallback-guards",
            || workspace_state(2),
            english,
        ),
        crate::shell::render::open_popup_fallback,
        (1400.0, 900.0),
        Env::new(false, 1.0),
    );
    rt.on_key = Some(crate::shell::keys);
    settle(&mut rt);
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);

    let (x, y) = rt.find("t-tab-0").expect("tab 0");
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(&mut rt);
    assert!(
        rt.state.popup_fallback.is_some(),
        "in-window fallback menu must open on secondary click"
    );
    assert!(shortcuts::overlay_open(&rt.state));

    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_index(),
        0,
        "fallback context menu overlay must block app shortcuts"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn window_accelerators_and_zoom_yield_to_overlays_ime_auth_and_extra_modifiers() {
    let mut s = workspace_state(1);
    s.screen.launcher_mut().unwrap().connection =
        Some(Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    let mut rt = project_runtime(s);
    assert!((rt.state.ui_zoom - 1.0).abs() < 1e-4);

    // Open titlebar menu overlay: zoom and ForceReload accelerators must yield.
    if let Some((x, y)) = rt.find("window.menu.view") {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(&mut rt);
        assert!(rt.state.titlebar_menu.is_open());
        let rev_before = rt.state.revision;
        send_key(&mut rt, Key::Command('='), primary_mods(false));
        send_key(&mut rt, Key::Command('r'), primary_mods(true));
        assert!(
            (rt.state.ui_zoom - 1.0).abs() < 1e-4,
            "zoom accelerator must not fire while a titlebar menu overlay is open"
        );
        assert_eq!(
            rt.state.revision, rev_before,
            "titlebar ForceReload accelerator must not fire while a titlebar menu overlay is open"
        );
        rt.state.titlebar_menu.dismiss();
        settle(&mut rt);
    }

    // Active IME composition in composer: zoom and ForceReload must yield.
    rt.state
        .draft
        .ime(&rune::edit::Ime::Preedit("ni".into(), None, Vec::new()));
    assert!(shortcuts::any_editor_composing(&rt.state));
    let rev_before = rt.state.revision;
    send_key(&mut rt, Key::Command('='), primary_mods(false));
    send_key(&mut rt, Key::Command('r'), primary_mods(true));
    assert!(
        (rt.state.ui_zoom - 1.0).abs() < 1e-4,
        "zoom accelerator must not fire during IME composition"
    );
    assert_eq!(
        rt.state.revision, rev_before,
        "titlebar ForceReload accelerator must not fire during IME composition"
    );
    rt.state
        .draft
        .ime(&rune::edit::Ime::Preedit(String::new(), None, Vec::new()));

    // Authentication required: zoom and ForceReload must yield.
    rt.state
        .screen
        .launcher_mut()
        .unwrap()
        .authentication_required = true;
    let rev_before = rt.state.revision;
    send_key(&mut rt, Key::Command('='), primary_mods(false));
    send_key(&mut rt, Key::Command('r'), primary_mods(true));
    assert!(
        (rt.state.ui_zoom - 1.0).abs() < 1e-4,
        "zoom accelerator must not fire while authentication is required"
    );
    assert_eq!(
        rt.state.revision, rev_before,
        "titlebar ForceReload accelerator must not fire while authentication is required"
    );
    rt.state
        .screen
        .launcher_mut()
        .unwrap()
        .authentication_required = false;

    // Extra non-primary platform modifier (Win+Ctrl+= on Windows/Linux, Ctrl+Cmd+= on macOS)
    // must not trigger zoom.
    let extra_mod = Mods {
        ctrl: true,
        logo: true,
        ..primary_mods(false)
    };
    send_key(&mut rt, Key::Command('='), extra_mod);
    assert!(
        (rt.state.ui_zoom - 1.0).abs() < 1e-4,
        "zoom accelerator must ignore chords with an extra non-primary modifier"
    );

    // Normal Mod+= and Mod+Shift+R work once guards clear.
    let rev_before = rt.state.revision;
    send_key(&mut rt, Key::Command('='), primary_mods(false));
    assert!(
        (rt.state.ui_zoom - 1.1).abs() < 1e-3,
        "normal Mod+= must zoom in to 1.1, got {}",
        rt.state.ui_zoom
    );
    send_key(&mut rt, Key::Command('r'), primary_mods(true));
    assert!(
        rt.state.revision > rev_before,
        "normal Mod+Shift+R must dispatch ForceReload once guards clear"
    );
}
