use super::*;

#[test]
fn settings_window_stays_compact_for_windows_debug_stack() {
    let size = std::mem::size_of::<Window>();
    assert!(
        size <= 2 * 1024,
        "settings::view::Window grew to {size} bytes; keep section sub-states boxed to stay within Windows's debug stack"
    );
}

#[test]
fn settings_shutdown_failure_warning_requires_visible_acknowledgement() {
    let mut control = Runtime::new((), |_, _| rune::col(), (460.0, 150.0), Env::default());
    control.update(|_, tx| tx.close_window());
    let close = control.take_shell_request().expect("close request");

    for key in [
        rune::Key::Escape,
        rune::Key::Enter,
        rune::Key::Text(" ".into()),
    ] {
        let mut rt = Runtime::new("en", save_warning, (460.0, 150.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);
        rt.frame(0.02);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Could not save the preference."));
        assert!(tree.contains("\"role\":\"alert\""));
        assert!(tree.contains("\"name\":\"OK\""));
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("settings-save-warning-ok") && el.focused),
            "save_warning OK button must receive initial autofocus"
        );
        // A standalone Runtime leaves programmatic close requests for its host to consume.
        assert_eq!(rt.take_shell_request(), None);
        rt.key(rune::KeyEvent {
            key: key.clone(),
            mods: rune::Mods::default(),
        });
        rt.frame(0.02);
        assert_eq!(
            rt.take_shell_request(),
            Some(close),
            "save_warning must close on {key:?}"
        );
    }
}

#[test]
fn native_preferences_close_requires_discard_consent_from_both_paths() {
    let shared = Rc::new(RefCell::new(Preferences::default()));
    shared.borrow_mut().fixture_locale("en");
    let request = Rc::new(CloseRequest::default());
    let mut state = Window::new(shared.clone(), Rc::new(Cell::new(false)))
        .with_close_request(request.clone(), None);
    state.memory_editor.fixture_dirty();
    let mut runtime = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    // This is the same request the main-window Settings button enqueues.
    request.requested.set(true);
    runtime.update(|s, tx| {
        spec().poll.unwrap()(s, 0.0, tx);
    });
    runtime.frame(0.02);
    assert!(runtime.state.confirm_close.is_some());
    assert!(runtime.find("file-decision-cancel").is_some());
    let (x, y) = runtime.find("file-decision-cancel").unwrap();
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.02);
    assert!(runtime.state.confirm_close.is_none() && runtime.state.memory_editor.has_unsaved());
    // Rune calls its OS close hook after hiding; the draft is held until the parent reopens.
    assert!(runtime.state.retain_editor_on_native_close());
    let editor = request.reopen.borrow_mut().take().unwrap();
    let restored =
        Window::new(shared, Rc::new(Cell::new(false))).with_close_request(request, Some(editor));
    assert!(restored.confirm_close.is_some() && restored.memory_editor.has_unsaved());
    let mut runtime = Runtime::new(restored, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    runtime.frame(0.02);
    let (x, y) = runtime.find("file-decision-confirm").unwrap();
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.02);
    assert!(!runtime.state.memory_editor.has_unsaved());
}

#[test]
fn native_preferences_guards_close_and_section_switch_for_memory_editor() {
    let shared = Rc::new(RefCell::new(Preferences::default()));
    shared.borrow_mut().fixture_locale("en");
    let request = Rc::new(CloseRequest::default());
    let mut state = Window::new(shared.clone(), Rc::new(Cell::new(false)))
        .with_close_request(request.clone(), None);
    // 1. Clean open editor with an in-flight Forget (busy, !has_unsaved) must block close and section switch.
    state
        .memory_editor
        .open(super::super::super::memory::review::Edit::fixture());
    state.memory_editor.mark_submitted();
    assert!(!state.memory_editor.has_unsaved());
    state.sync_close_guard(&shared.borrow());
    assert!(
        request.guard_close.get(),
        "in-flight memory delete must keep native close guard armed"
    );
    let mut runtime = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    request.requested.set(true);
    runtime.update(|s, tx| {
        spec().poll.unwrap()(s, 0.0, tx);
    });
    assert!(
        !runtime.state.closing && runtime.state.confirm_close.is_none(),
        "in-flight memory delete must neither close Preferences nor prompt Discard"
    );
    runtime
        .state
        .select_nav_section(Section::Conversation.nav_key(), None);
    assert_eq!(
        runtime.state.section,
        Section::General,
        "section switch must be blocked during in-flight memory write"
    );
    assert!(
        !runtime.state.apply_requested_section(Section::Conversation),
        "programmatic section switch must be refused during in-flight memory write"
    );
    assert!(
        runtime.state.retain_editor_on_native_close(),
        "OS close during in-flight memory write must retain the editor"
    );
    let retained = request.reopen.borrow_mut().take().unwrap();
    let reopened = Window::new(shared.clone(), Rc::new(Cell::new(false)))
        .with_close_request(request.clone(), Some(retained));
    assert!(
        reopened.confirm_close.is_none() && reopened.memory_editor.shown(),
        "reopening a busy memory editor must not show Discard confirmation"
    );

    // 2. Unsaved memory draft must block section switch so review.suspend() cannot cause a false conflict.
    let mut unsaved = Window::new(shared.clone(), Rc::new(Cell::new(false)));
    unsaved.memory_editor.fixture_dirty();
    unsaved.select_nav_section(Section::Conversation.nav_key(), None);
    assert_eq!(unsaved.section, Section::General);
    assert!(!unsaved.apply_requested_section(Section::Conversation));

    // 3. Clean idle memory editor must close cleanly when switching away from General.
    let mut clean = Window::new(shared, Rc::new(Cell::new(false)));
    clean
        .memory_editor
        .open(super::super::super::memory::review::Edit::fixture());
    assert!(clean.memory_editor.shown());
    clean.select_nav_section(Section::Conversation.nav_key(), None);
    assert_eq!(clean.section, Section::Conversation);
    assert!(
        !clean.memory_editor.shown(),
        "clean memory editor must close when leaving General"
    );
}

#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
#[test]
fn initial_gallery_connect_shows_loading_until_real_failure() {
    let expected_loading = crate::strings::with_locale("en", || t("rune.loading"));
    let expected_error = crate::strings::with_locale("en", || t("rune.connect_error"));
    let (tx, rx) = codenomad_client::bounded(1);
    let mut state = Window::gallery_init();
    state.gallery_connect = Some(rx);
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(true, 1.0));
    crate::strings::with_locale("en", || rt.frame(0.0));
    let loading_tree = rt.accessibility_json().to_string();
    assert!(
        loading_tree.contains("\"role\":\"status\"") && loading_tree.contains(expected_loading),
        "initial pending connect must render a loading status: {loading_tree}"
    );
    assert!(
        !loading_tree.contains("\"role\":\"alert\""),
        "initial pending connect must not show a false connection error alert: {loading_tree}"
    );

    // Once the initial connection attempt genuinely fails (None), poll_gallery_backend reports
    // a redraw and the next frame surfaces the connection error alert.
    crate::platform::block_on(async {
        let _ = tx.send(None).await;
    });
    assert!(rt.state.poll_gallery_backend());
    crate::strings::with_locale("en", || rt.frame(0.02));
    let failed_tree = rt.accessibility_json().to_string();
    assert!(
        failed_tree.contains("\"role\":\"alert\"") && failed_tree.contains(expected_error),
        "real initial connect failure must surface the connection error alert: {failed_tree}"
    );
}

#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
#[test]
fn closed_gallery_channel_and_unverified_config_files_surface_error_alert() {
    let expected_error = crate::strings::with_locale("en", || t("rune.connect_error"));
    let (tx, rx) = codenomad_client::bounded(1);
    drop(tx);
    let mut state = Window::gallery_init();
    state.gallery_connect = Some(rx);
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(true, 1.0));
    crate::strings::with_locale("en", || rt.frame(0.0));
    assert!(
        rt.state.poll_gallery_backend(),
        "dropped gallery sender must settle loading state"
    );
    crate::strings::with_locale("en", || rt.frame(0.02));
    let failed_tree = rt.accessibility_json().to_string();
    assert!(
        failed_tree.contains("\"role\":\"alert\"") && failed_tree.contains(expected_error),
        "closed gallery channel must surface connect error: {failed_tree}"
    );

    // Non-gallery ConfigFiles with an unverified backend must surface connect_error, not Loading.
    let mut unverified = Window::default();
    unverified.section = Section::ConfigFiles;
    {
        let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.client.require_attestation();
        assert!(!crate::settings::ServerOwner::backend_verified(&backend));
        let mut prefs = unverified.shared.borrow_mut();
        prefs.fixture_locale("en");
        prefs.backend = Some(backend);
    }
    let mut cfg_rt = Runtime::new(unverified, view, chrome::WINDOW_SIZE, Env::new(true, 1.0));
    cfg_rt.frame(0.0);
    let cfg_tree = cfg_rt.accessibility_json().to_string();
    assert!(
        cfg_tree.contains("\"role\":\"alert\"") && cfg_tree.contains(expected_error),
        "unverified backend in ConfigFiles must not mask connect_error behind loading: {cfg_tree}"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn preferences_opened_past_the_blank_limit_of_a_frozen_local_server_are_drawn() {
    // Never accepts: every request hangs.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let backend = crate::backend::Backend::unauthenticated(&format!(
        "http://{}/",
        silent.local_addr().unwrap()
    ))
    .unwrap();
    let (boot, input) = codenomad_client::bounded(1);
    let host = crate::platform::LocalHost::fixture(|| crate::platform::ManagedRenewal::Denied);
    boot.try_send(Ok((backend, host))).unwrap();
    let mut root = crate::init();
    root.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::with_boot(
        std::sync::Arc::new(|| {}),
        Some(input),
    )));
    let mut main = Runtime::new(root, crate::view, (640.0, 800.0), Env::new(false, 1.0));
    main.poll = Some(crate::poll);
    main.frame(0.0);
    let mut state = Window::default();
    state.shared = main.state.settings.shared.clone();
    let mut window = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
    window.frame(0.0);
    assert!(window.find("preferences-bootstrap").is_some());
    main.frame(2.0);
    // In the application the preferences' waker redraws the window.
    window.update(|_, _| {});
    window.frame(0.0);
    assert!(window.find("preferences-bootstrap").is_none());
}
