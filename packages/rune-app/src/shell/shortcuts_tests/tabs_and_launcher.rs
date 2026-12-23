use super::{
    Backend, Key, Mods, Runtime, State, json, primary_mods, project_runtime, send_key, settings,
    settle, workspace_state,
};
#[cfg(not(target_arch = "wasm32"))]
use super::{init, workspace};
#[cfg(not(target_arch = "wasm32"))]
use crate::Screen;

#[test]
fn app_tab_navigation_shortcuts_follow_defaults_overrides_and_disable() {
    let mut rt = project_runtime(workspace_state(3));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);

    // Default instance-next / instance-prev wrap around.
    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);
    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 2);
    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
    send_key(&mut rt, Key::Command('['), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 2);

    // Direct app-tab-2 selects index 1; out-of-range app-tab-9 is a safe no-op.
    send_key(&mut rt, Key::Command('2'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);
    send_key(&mut rt, Key::Command('9'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);

    // Overrides and explicit empty disable.
    settings::fixture_shortcuts(
        &rt.state,
        json!({
            "instance-next": [{"key": "f8"}],
            "instance-prev": [],
            "app-tab-1": [{"key": "f9"}]
        }),
    );
    send_key(&mut rt, Key::Command('['), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);
    send_key(&mut rt, Key::Function(8), Mods::default());
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 2);
    send_key(&mut rt, Key::Function(9), Mods::default());
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
}

#[test]
fn close_instance_respects_file_edit_and_pending_form_guards() {
    let mut rt = project_runtime(workspace_state(2));
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);

    // Unsaved file edit in the active tab blocks close-instance.
    let backend = Backend {
        workspace: "header-windows".into(),
        session: "session".into(),
        ..Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
    };
    let mut files = crate::files::Ui::new(
        backend.clone(),
        "/repo".into(),
        rt.state.reads.clone(),
        rt.state.wake.clone(),
    )
    .with_documents(rt.state.documents.clone(), "tab-0".into());
    files.online(true);
    files.open("draft.txt".into());
    files.reader.scene(Ok(codenomad_client::files::Preview {
        workspace_id: backend.workspace.clone(),
        path: "draft.txt".into(),
        bytes: b"original".to_vec(),
        version: Some("v1".into()),
    }));
    files.document.poll(&mut files.reader);
    let scope = files.document.scope();
    files.document.input(scope).replace_text("unsaved edit");
    files.document.changed(scope);
    assert!(rt.state.documents.has_tab_edits("tab-0"));
    rt.state.files = Some(files);
    send_key(&mut rt, Key::Command('w'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);

    // Clearing the dirty edit unblocks the document guard.
    if let Some(files) = &mut rt.state.files {
        let scope = files.document.scope();
        files.document.input(scope).replace_text("original");
        files.document.changed(scope);
    }
    assert!(!rt.state.documents.has_tab_edits("tab-0"));

    // Pending agent form edit also blocks close-instance.
    let handle = crate::agent::start(backend, rt.state.wake.clone());
    let mut agent = crate::agent::Ui::new(handle);
    agent.forms.push(crate::agent_api::Form {
        id: "form-1".into(),
        title: "Confirm".into(),
        fields: vec![json!({"key":"name","type":"string"})],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: Default::default(),
    });
    agent.drafts.insert(
        ("form-1".into(), "name".into()),
        crate::agent::forms::Draft {
            dirty: true,
            ..Default::default()
        },
    );
    rt.state.agent = Some(agent);
    send_key(&mut rt, Key::Command('w'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);

    // Clearing the blocking state lets close-instance close the tab.
    rt.state.agent = None;
    send_key(&mut rt, Key::Command('w'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 1);
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn browse_folder_wins_on_home_outside_inputs_and_defers_to_new_instance_otherwise() {
    let mut s = init();
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let mut l = crate::launcher::Launcher::fixture();
    l.connection = Some(Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    l.version_meta = Some(crate::launcher::VersionMeta::fixture_local_servers());
    s.screen = Screen::Launcher(Box::new(l));
    let mut rt = project_runtime(s);

    // Home view without focused input: Ctrl+N triggers browse-folder, not new-instance.
    send_key(&mut rt, Key::Command('n'), primary_mods(false));
    assert!(matches!(
        rt.file_dialog(),
        Some((rune::file_dialog::FileDialogKind::Folder, _))
    ));
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 1);
    rt.resolve_file_dialog(None).unwrap();
    settle(&mut rt);

    // While pending, Ctrl+N is consumed without opening a dialog or a new tab.
    rt.state.screen.launcher_mut().unwrap().pending = true;
    send_key(&mut rt, Key::Command('n'), primary_mods(false));
    assert!(rt.file_dialog().is_none());
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 1);
    rt.state.screen.launcher_mut().unwrap().pending = false;

    // Focused server-add input on Home: browse-folder does not fire; new-instance opens a tab.
    let (x, y) = rt.find("launcher-server-add-input").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    send_key(&mut rt, Key::Command('n'), primary_mods(false));
    assert!(rt.file_dialog().is_none());
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);

    // Focus in the tab strip on Home defers Ctrl+N to new-instance, not browse-folder.
    rt.update(|_, tx| tx.focus("project-tabs-new", true));
    settle(&mut rt);
    send_key(&mut rt, Key::Command('n'), primary_mods(false));
    assert!(rt.file_dialog().is_none());
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 3);

    // Custom override separates browse-folder from new-instance.
    rt.update(|_, tx| tx.focus("browse", true));
    settle(&mut rt);
    settings::fixture_shortcuts(
        &rt.state,
        json!({"browse-folder": [{"key": "o", "mod": true}]}),
    );
    send_key(&mut rt, Key::Command('o'), primary_mods(false));
    assert!(rt.file_dialog().is_some());
    rt.resolve_file_dialog(None).unwrap();
    settle(&mut rt);

    // Project view: Ctrl+N opens a new tab instead of browsing for a folder.
    let mut project_rt = project_runtime(workspace_state(1));
    send_key(&mut project_rt, Key::Command('n'), primary_mods(false));
    assert!(project_rt.file_dialog().is_none());
    assert_eq!(project_rt.state.workspace.as_ref().unwrap().tab_count(), 2);
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn failing_system_folder_dialog_opens_the_built_in_browser() {
    let mut s = init();
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let mut l = crate::launcher::Launcher::fixture();
    l.connection = Some(Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    l.version_meta = Some(crate::launcher::VersionMeta::fixture_local_servers());
    s.screen = Screen::Launcher(Box::new(l));
    let mut rt = project_runtime(s);

    send_key(&mut rt, Key::Command('n'), primary_mods(false));
    assert!(rt.file_dialog().is_some());
    rt.refuse_file_dialog("no XDG desktop portal");
    settle(&mut rt);
    assert!(crate::shell::directory_browser::is_open(&rt.state));
    assert_eq!(rt.state.screen.launcher().unwrap().error, None);
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn debug_shell_server_add_preedit_blocks_new_tab() {
    let mut s = init();
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let mut l = crate::launcher::Launcher::fixture();
    l.connection = Some(Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    l.version_meta = Some(crate::launcher::VersionMeta::fixture_local_servers());
    s.screen = Screen::Launcher(Box::new(l));
    let mut rt = project_runtime(s);
    let (x, y) = rt.find("launcher-server-add-input").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    rt.ime(rune::edit::Ime::Preedit("ni".into(), None, Vec::new()));
    settle(&mut rt);
    assert!(
        rt.state
            .screen
            .launcher()
            .unwrap()
            .server_add
            .input
            .is_composing()
    );
    send_key(&mut rt, Key::Command('n'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 1);
}

#[test]
fn tab_strip_tooltips_reflect_active_close_and_new_instance_overrides() {
    let mut rt = project_runtime(workspace_state(2));
    let help_of = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key))
            .and_then(|el| el.help)
            .unwrap_or_default()
    };

    let new_help = help_of(&rt, "project-tabs-new");
    let active_close = help_of(&rt, "c-tab-0");
    let inactive_close = help_of(&rt, "c-tab-1");
    assert!(new_help.contains('('), "expected shortcut in {new_help:?}");
    assert!(
        active_close.contains('('),
        "expected shortcut in active close tooltip {active_close:?}"
    );
    assert!(
        !inactive_close.is_empty() && !inactive_close.contains('('),
        "inactive close tooltip must omit shortcut: {inactive_close:?}"
    );

    settings::fixture_shortcuts(
        &rt.state,
        json!({"new-instance": [{"key": "f8"}], "close-instance": []}),
    );
    rt.update(|s, _| s.revision += 1);
    settle(&mut rt);

    assert!(help_of(&rt, "project-tabs-new").contains("F8"));
    assert!(!help_of(&rt, "c-tab-0").contains('('));

    // On desktop Home with new-instance disabled and close-instance mapped to browse-folder's key,
    // the close tooltip still shows the shortcut (usable when focus is in the tab bar).
    rt.update(|s, tx| {
        crate::workspace::new_tab(s, tx);
    });
    settings::fixture_shortcuts(
        &rt.state,
        json!({"new-instance": [], "close-instance": [{"key": "n", "mod": true}]}),
    );
    rt.update(|s, _| s.revision += 1);
    settle(&mut rt);
    let active_key = format!("c-{}", rt.state.workspace.as_ref().unwrap().active_key());
    assert!(
        help_of(&rt, &active_key).contains('('),
        "expected close shortcut on Home when new-instance is disabled: {:?}",
        help_of(&rt, &active_key)
    );
}
