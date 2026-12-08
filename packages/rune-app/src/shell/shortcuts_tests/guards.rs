use super::{primary_mods, project_runtime, send_key, settle, workspace_state};
use crate::{backend::Backend, shell::shortcuts};
use rune::{Key, Mods};

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn panel_worktree_confirmation_modal_blocks_shortcuts_and_occludes_preview() {
    let mut rt = project_runtime(workspace_state(2));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
    assert!(!shortcuts::modal_open(&rt.state));

    crate::panel_scripts::fixture_open_worktree_confirmation(&mut rt.state);
    assert!(shortcuts::modal_open(&rt.state));
    assert!(crate::shell::occludes_preview(&rt.state));
    assert!(crate::shell::shortcut_blocked_for_menu(&rt.state));

    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_index(),
        0,
        "panel worktree confirmation modal must block app shortcuts"
    );
}

#[test]
fn viewport_picker_overlay_and_files_search_ime_block_shortcuts() {
    let mut rt = project_runtime(workspace_state(2));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);

    // Viewport preset picker overlay must block global shortcuts.
    crate::preview::fixture_open_viewport_picker(&mut rt.state);
    assert!(shortcuts::overlay_open(&rt.state));
    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_index(),
        0,
        "viewport picker overlay must block app shortcuts"
    );

    // Clearing the viewport picker restores shortcut dispatch; Files search IME blocks it again.
    rt.state.input_scope = std::rc::Rc::new(());
    assert!(!shortcuts::overlay_open(&rt.state));

    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut files = crate::files::Ui::new(
        backend,
        "/repo".into(),
        crate::platform::reads::Reads::default(),
        rt.state.wake.clone(),
    );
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
        "IME composition in Files search must block app shortcuts"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn window_accelerators_and_zoom_yield_to_overlays_ime_auth_and_extra_modifiers() {
    let mut rt = project_runtime(workspace_state(1));
    assert!((rt.state.ui_zoom - 1.0).abs() < 1e-4);

    // Open titlebar menu overlay: zoom and reload accelerators must yield.
    if let Some((x, y)) = rt.find("window.menu.view") {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(&mut rt);
        assert!(rt.state.titlebar_menu.is_open());
        send_key(&mut rt, Key::Command('='), primary_mods(false));
        assert!(
            (rt.state.ui_zoom - 1.0).abs() < 1e-4,
            "zoom accelerator must not fire while a titlebar menu overlay is open"
        );
        rt.state.titlebar_menu.dismiss();
        settle(&mut rt);
    }

    // Active IME composition in composer: zoom must yield.
    rt.state
        .draft
        .ime(&rune::edit::Ime::Preedit("ni".into(), None, Vec::new()));
    assert!(shortcuts::any_editor_composing(&rt.state));
    send_key(&mut rt, Key::Command('='), primary_mods(false));
    assert!(
        (rt.state.ui_zoom - 1.0).abs() < 1e-4,
        "zoom accelerator must not fire during IME composition"
    );
    rt.state
        .draft
        .ime(&rune::edit::Ime::Preedit(String::new(), None, Vec::new()));

    // Authentication required: zoom must yield.
    rt.state
        .screen
        .launcher_mut()
        .unwrap()
        .authentication_required = true;
    send_key(&mut rt, Key::Command('='), primary_mods(false));
    assert!(
        (rt.state.ui_zoom - 1.0).abs() < 1e-4,
        "zoom accelerator must not fire while authentication is required"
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

    // Normal Mod+= zooms in once guards clear.
    send_key(&mut rt, Key::Command('='), primary_mods(false));
    assert!(
        (rt.state.ui_zoom - 1.1).abs() < 1e-3,
        "normal Mod+= must zoom in to 1.1, got {}",
        rt.state.ui_zoom
    );
}
