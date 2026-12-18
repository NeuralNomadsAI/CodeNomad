use super::{
    Backend, Key, KeyEvent, Mods, State, json, primary_mods, project_runtime, send_key, settings,
    settle, workspace_state,
};

#[test]
fn modals_pickers_composing_inputs_and_repeat_block_global_shortcuts() {
    let mut rt = project_runtime(workspace_state(2));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);

    // Notification history modal blocks global shortcuts.
    let (x, y) = rt.find("notification-history-toggle").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(crate::shell::notifications::history_open(&rt.state));
    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
    let (x, y) = rt.find("notification-history-close").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);

    // Agent model picker blocks global shortcuts.
    let handle = crate::agent::start(
        Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
        rt.state.wake.clone(),
    );
    let mut agent = crate::agent::Ui::new(handle);
    agent.picker = true;
    rt.state.agent = Some(agent);
    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
    rt.state.agent = None;

    // IME preedit blocks global shortcuts.
    let (x, y) = rt.find("composer").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    rt.ime(rune::edit::Ime::Preedit("ni".into(), None, Vec::new()));
    settle(&mut rt);
    assert!(rt.state.draft.is_composing());
    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
    rt.ime(rune::edit::Ime::Preedit(String::new(), None, Vec::new()));
    settle(&mut rt);
    assert!(!rt.state.draft.is_composing());

    // Key repeat never triggers non-repeatable lifecycle shortcuts.
    rt.repeat_key(KeyEvent {
        key: Key::Command('n'),
        mods: primary_mods(false),
    });
    settle(&mut rt);
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);

    // Plain character remapped to a global shortcut must not steal typing in the composer.
    settings::fixture_shortcuts(&rt.state, json!({"instance-next": [{"key": "a"}]}));
    send_key(&mut rt, Key::Text("a".into()), Mods::default());
    assert_eq!(rt.state.draft.text, "a");
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);

    // Unmodified PageUp and Shift+F10 remapped to global shortcuts do not fire while a text input has focus.
    settings::fixture_shortcuts(
        &rt.state,
        json!({"instance-next": [{"key": "f10", "shift": true}]}),
    );
    send_key(
        &mut rt,
        Key::Function(10),
        Mods {
            shift: true,
            ..Default::default()
        },
    );
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
    settings::fixture_shortcuts(&rt.state, json!({"instance-next": [{"key": "pageup"}]}));
    send_key(&mut rt, Key::PageUp, Mods::default());
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
    rt.update(|_, tx| tx.focus("sessions-panel-toggle", true));
    settle(&mut rt);
    send_key(&mut rt, Key::PageUp, Mods::default());
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);
}

#[test]
fn closed_model_picker_ime_does_not_block_shortcuts_or_agent_dock() {
    let mut rt = project_runtime(workspace_state(2));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);

    let handle = crate::agent::start(
        Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
        rt.state.wake.clone(),
    );
    let mut agent = crate::agent::Ui::new(handle);
    agent.picker = true;
    agent
        .search
        .ime(&rune::edit::Ime::Preedit("ni".into(), None, Vec::new()));
    rt.state.agent = Some(agent);

    assert!(
        crate::shell::shortcuts::any_editor_composing(&rt.state),
        "open model picker with IME preedit must report editor composing"
    );
    assert!(
        crate::agent::view::any_agent_composing(&rt.state),
        "open model picker with IME preedit must report agent composing"
    );

    // If search retains IME preedit while the picker is closed, both IME gates must ignore it
    // so global shortcuts and agent-dock shortcuts still dispatch.
    rt.state.agent.as_mut().unwrap().picker = false;
    assert!(
        !crate::shell::shortcuts::any_editor_composing(&rt.state),
        "closed model picker must not report editor composing"
    );
    assert!(
        !crate::agent::view::any_agent_composing(&rt.state),
        "closed model picker must not report agent composing"
    );

    // Verify global shortcut dispatches when picker is closed and search is composing.
    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_index(),
        1,
        "global shortcut must dispatch when model picker is closed even if search had IME preedit"
    );
}

#[test]
fn authentication_required_git_ime_f11_override_and_repeat_consumption() {
    use std::sync::atomic::{AtomicBool, Ordering};

    static LAST_HANDLED: AtomicBool = AtomicBool::new(false);
    fn tracked_keys(s: &mut State, event: &KeyEvent, tx: &mut rune::Tx) -> bool {
        let handled = crate::shell::keys(s, event, tx);
        LAST_HANDLED.store(handled, Ordering::SeqCst);
        handled
    }

    let mut rt = project_runtime(workspace_state(2));
    rt.on_key = Some(tracked_keys);
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);

    // Authentication gate blocks all tab navigation and lifecycle shortcuts.
    rt.state
        .screen
        .launcher_mut()
        .unwrap()
        .authentication_required = true;
    for (key, mods) in [
        (Key::Command(']'), primary_mods(false)),
        (Key::Command('['), primary_mods(false)),
        (Key::Command('2'), primary_mods(false)),
        (Key::Command('w'), primary_mods(false)),
        (Key::Command('n'), primary_mods(false)),
    ] {
        send_key(&mut rt, key, mods);
    }
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);
    rt.state
        .screen
        .launcher_mut()
        .unwrap()
        .authentication_required = false;

    // Git commit draft IME composition blocks global shortcuts.
    let backend = Backend {
        workspace: "header-windows".into(),
        session: "session".into(),
        ..Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
    };
    crate::git::connected(&mut rt.state, &backend);
    crate::git::fixture_commit_preedit(&mut rt.state, "ka");
    assert!(crate::git::is_composing(&rt.state));
    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
    crate::git::fixture_commit_preedit(&mut rt.state, "");
    assert!(!crate::git::is_composing(&rt.state));

    // Repeat consumes non-repeatable lifecycle shortcuts without executing, repeats tab cycling like Solid, and leaves unmatched keys alone.
    LAST_HANDLED.store(false, Ordering::SeqCst);
    rt.repeat_key(KeyEvent {
        key: Key::Command('n'),
        mods: primary_mods(false),
    });
    settle(&mut rt);
    assert!(LAST_HANDLED.load(Ordering::SeqCst));
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);

    LAST_HANDLED.store(false, Ordering::SeqCst);
    rt.repeat_key(KeyEvent {
        key: Key::Command(']'),
        mods: primary_mods(false),
    });
    settle(&mut rt);
    assert!(LAST_HANDLED.load(Ordering::SeqCst));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);
    rt.repeat_key(KeyEvent {
        key: Key::Command('['),
        mods: primary_mods(false),
    });
    settle(&mut rt);
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);

    LAST_HANDLED.store(true, Ordering::SeqCst);
    rt.repeat_key(KeyEvent {
        key: Key::Function(12),
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(!LAST_HANDLED.load(Ordering::SeqCst));

    // Remapping a shortcut to F11 runs the shortcut instead of the default fullscreen fallback.
    settings::fixture_shortcuts(&rt.state, json!({"instance-next": [{"key": "f11"}]}));
    send_key(&mut rt, Key::Function(11), Mods::default());
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);
}

#[test]
fn file_editor_pagedown_does_not_fire_remapped_global_shortcut() {
    let mut s = workspace_state(2);
    let backend = Backend {
        workspace: "header-windows".into(),
        session: "session".into(),
        ..Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
    };
    let mut files = crate::files::Ui::new(
        backend.clone(),
        "/repo".into(),
        s.reads.clone(),
        s.wake.clone(),
    )
    .with_documents(s.documents.clone(), "tab-0".into());
    files.online(true);
    files.open("long.rs".into());
    let body = (0..120)
        .map(|i| format!("let line_{i} = {i};"))
        .collect::<Vec<_>>()
        .join("\n");
    files.reader.scene(Ok(codenomad_client::files::Preview {
        workspace_id: backend.workspace,
        path: "long.rs".into(),
        bytes: body.into_bytes(),
        version: Some("v1".into()),
    }));
    files.document.poll(&mut files.reader);
    s.files = Some(files);
    let mut rt = project_runtime(s);
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);

    let input = rt
        .elements()
        .into_iter()
        .find(|node| node.path.contains("/file-editor/") && node.role == "textbox")
        .expect("mounted file-editor textbox");
    let [x, y, width, height] = input.visible;
    assert!(width > 0.0 && height > 0.0);
    rt.pointer_down(x + width / 2.0, y + 4.0);
    rt.pointer_up(x + width / 2.0, y + 4.0);
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|node| node.path == input.path && node.focused)
    );

    settings::fixture_shortcuts(&rt.state, json!({"instance-next": [{"key": "pagedown"}]}));
    send_key(&mut rt, Key::PageDown, Mods::default());
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
}

#[test]
fn hidden_git_picker_does_not_block_global_shortcuts() {
    let mut rt = project_runtime(workspace_state(2));
    let backend = Backend {
        workspace: "header-windows".into(),
        session: "session".into(),
        ..Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
    };
    crate::git::connected(&mut rt.state, &backend);
    crate::git::show(&mut rt.state, true);
    crate::git::fixture_open_picker(&mut rt.state);
    assert!(crate::git::overlay_open(&rt.state));
    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);

    // Hiding the right panel clears/ignores the unmounted Git picker so shortcuts work again.
    crate::git::show(&mut rt.state, false);
    assert!(!crate::git::overlay_open(&rt.state));
    send_key(&mut rt, Key::Command(']'), primary_mods(false));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);

    // A saved bare F6 override is omitted from display and never hijacks Rune's region focus cycling.
    settings::fixture_shortcuts(&rt.state, json!({"instance-next": [{"key": "f6"}]}));
    assert_eq!(
        settings::with_shortcut_label(&rt.state, "Next", "instance-next"),
        "Next"
    );
    send_key(&mut rt, Key::Function(6), Mods::default());
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);

    // Solid registration priority: session-new wins over app-tab-1 when both share the same key,
    // and app-tab-1 wins over command-palette hotkey new-temporary-instance when both share the same key.
    rt.state.screen.launcher_mut().unwrap().connection =
        Some(Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    settings::fixture_shortcuts(
        &rt.state,
        json!({"session-new": [{"key": "f8"}], "app-tab-1": [{"key": "f8"}]}),
    );
    send_key(&mut rt, Key::Function(8), Mods::default());
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);
    assert!(rt.state.screen.launcher().unwrap().pending);

    rt.state.screen.launcher_mut().unwrap().pending = false;
    settings::fixture_shortcuts(
        &rt.state,
        json!({"app-tab-1": [{"key": "f9"}], "new-temporary-instance": [{"key": "f9"}]}),
    );
    send_key(&mut rt, Key::Function(9), Mods::default());
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
    assert!(!rt.state.temporary.in_flight());
}
