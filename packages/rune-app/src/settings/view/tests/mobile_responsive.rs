use super::*;
use crate::settings::responsive::SECTION_PICKER_TRIGGER_KEY;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn fixture_runtime_locale(
    viewport: (f32, f32),
    dark: bool,
    locale: &'static str,
) -> Runtime<Window> {
    let state = Window::default();
    {
        let mut prefs = state.shared.borrow_mut();
        prefs.fixture();
        prefs.fixture_locale(locale);
        prefs.backend =
            Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    }
    let mut rt = Runtime::new(state, view, viewport, Env::new(dark, 1.0));
    rt.on_key = lifecycle::spec().on_key;
    rt.frame(0.0);
    rt.frame(0.02);
    rt.frame(0.02);
    rt
}

fn fixture_runtime(viewport: (f32, f32), dark: bool) -> Runtime<Window> {
    fixture_runtime_locale(viewport, dark, "en")
}

fn click_key(rt: &mut Runtime<Window>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("expected clickable element {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    rt.frame(0.02);
}

fn press_key(rt: &mut Runtime<Window>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.frame(0.02);
    rt.frame(0.02);
}

fn focused_key(rt: &Runtime<Window>) -> Option<String> {
    fn find_focused(tree: &rune::rune_json::Value) -> Option<String> {
        if tree["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "focused"))
            && let Some(key) = tree["key"].as_str()
        {
            return Some(key.to_string());
        }
        tree["children"].as_array()?.iter().find_map(find_focused)
    }
    find_focused(&rt.accessibility_json())
}

#[test]
fn narrow_compact_bar_opens_directly_on_general_and_switches_sections_via_picker() {
    for dark in [false, true] {
        for (w, h) in [(411.0, 890.0), (360.0, 800.0)] {
            let mut rt = fixture_runtime((w, h), dark);
            assert!(rt.state.is_narrow(), "expected narrow mode at {w}x{h}");
            assert_eq!(rt.state.section, Section::General);
            assert!(rt.find("settings-compact-bar").is_some());
            assert!(rt.find(SECTION_PICKER_TRIGGER_KEY).is_some());
            assert!(rt.find("settings-close").is_some());
            assert!(rt.find("general").is_some());
            assert!(rt.find("settings-section-picker-list").is_none());

            for (nav_key, pane_key, expected_section) in [
                ("settings-voice", "voice", Section::Voice),
                ("settings-providers", "providers", Section::Providers),
                ("settings-remote", "remote", Section::Remote),
                ("settings-general", "general", Section::General),
            ] {
                click_key(&mut rt, SECTION_PICKER_TRIGGER_KEY);
                assert!(rt.state.narrow.picker_open());
                assert!(rt.find("settings-section-picker-list").is_some());
                click_key(&mut rt, nav_key);
                assert_eq!(rt.state.section, expected_section);
                assert!(!rt.state.narrow.picker_open());
                assert!(rt.find("settings-section-picker-list").is_none());
                assert!(rt.find(pane_key).is_some());
                assert_eq!(
                    focused_key(&rt).as_deref(),
                    Some(SECTION_PICKER_TRIGGER_KEY),
                    "selecting {pane_key} must return focus to the section picker trigger"
                );
            }
        }
    }
}

#[test]
fn narrow_rtl_hebrew_compact_bar_switches_sections_and_closes_picker_on_escape() {
    for dark in [false, true] {
        for (w, h) in [(411.0, 890.0), (360.0, 800.0)] {
            let mut rt = fixture_runtime_locale((w, h), dark, "he");
            assert!(rt.state.is_narrow());
            assert!(rt.find("settings-compact-bar").is_some());
            assert!(rt.find("general").is_some());

            click_key(&mut rt, SECTION_PICKER_TRIGGER_KEY);
            assert!(rt.state.narrow.picker_open());
            click_key(&mut rt, "settings-remote");
            assert_eq!(rt.state.section, Section::Remote);
            assert!(!rt.state.narrow.picker_open());
            assert!(rt.find("remote").is_some());

            click_key(&mut rt, SECTION_PICKER_TRIGGER_KEY);
            assert!(rt.state.narrow.picker_open());
            press_key(&mut rt, Key::Escape);
            assert!(!rt.state.narrow.picker_open());
            assert!(!rt.state.closing);
            assert_eq!(
                focused_key(&rt).as_deref(),
                Some(SECTION_PICKER_TRIGGER_KEY)
            );
        }
    }
}

#[test]
fn narrow_escape_closes_section_picker_before_closing_preferences() {
    let mut rt = fixture_runtime((411.0, 890.0), true);
    assert!(!rt.state.narrow.picker_open());

    click_key(&mut rt, SECTION_PICKER_TRIGGER_KEY);
    assert!(rt.state.narrow.picker_open());

    // First Escape closes the compact section picker and restores focus to the trigger.
    press_key(&mut rt, Key::Escape);
    assert!(!rt.state.narrow.picker_open());
    assert!(!rt.state.closing);
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(SECTION_PICKER_TRIGGER_KEY)
    );

    // Second Escape requests closing Preferences.
    press_key(&mut rt, Key::Escape);
    assert!(rt.state.closing);
}

#[test]
fn narrow_ime_vertical_shrink_preserves_open_section() {
    let mut rt = fixture_runtime((411.0, 890.0), false);
    click_key(&mut rt, SECTION_PICKER_TRIGGER_KEY);
    click_key(&mut rt, "settings-providers");
    assert_eq!(rt.state.section, Section::Providers);
    assert!(rt.find("providers").is_some());

    // Soft keyboard reducing viewport height vertically preserves the active section.
    rt.set_viewport((411.0, 500.0), 1.0);
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(rt.state.is_narrow());
    assert_eq!(rt.state.section, Section::Providers);
    assert!(rt.find("providers").is_some());

    rt.set_viewport((411.0, 890.0), 1.0);
    rt.frame(0.02);
    rt.frame(0.02);
    assert_eq!(rt.state.section, Section::Providers);
    assert!(rt.find("providers").is_some());
}

#[test]
fn narrow_wide_resize_round_trip_and_desktop_breakpoint_preserve_active_section() {
    // Desktop 1100x760, 760x560, and 600x700 keep the split layout without compact bar.
    for (w, h) in [(1100.0, 760.0), (760.0, 560.0), (600.0, 700.0)] {
        let rt = fixture_runtime((w, h), false);
        assert!(!rt.state.is_narrow(), "{w}x{h} must stay wide");
        assert!(rt.find("settings-compact-bar").is_none());
        assert!(rt.find("settings-general").is_some());
        assert!(rt.find("general").is_some());
    }

    // 599 pt crosses into narrow mode.
    let rt_599 = fixture_runtime((599.0, 700.0), false);
    assert!(rt_599.state.is_narrow(), "599pt must be narrow");
    assert!(rt_599.find("settings-compact-bar").is_some());

    // Round-trip: narrow -> pick Voice -> widen -> Voice stays active -> narrow -> Voice stays active.
    let mut rt = fixture_runtime((411.0, 890.0), false);
    click_key(&mut rt, SECTION_PICKER_TRIGGER_KEY);
    click_key(&mut rt, "settings-voice");
    assert_eq!(rt.state.section, Section::Voice);

    rt.set_viewport((900.0, 760.0), 1.0);
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(!rt.state.is_narrow());
    assert_eq!(rt.state.section, Section::Voice);
    assert!(rt.find("settings-compact-bar").is_none());
    assert!(rt.find("voice").is_some());

    rt.set_viewport((411.0, 890.0), 1.0);
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(rt.state.is_narrow());
    assert_eq!(rt.state.section, Section::Voice);
    assert!(rt.find("settings-compact-bar").is_some());
    assert!(rt.find("voice").is_some());
}

#[test]
fn open_remote_and_open_providers_switch_section_and_respect_dirty_guards() {
    // 1. Fresh narrow window with open_section = Remote opens directly on Remote.
    let mut rt = fixture_runtime((411.0, 890.0), false);
    rt.state.shared.borrow_mut().open_section = Some(Section::Remote);
    rt.update(|s, tx| {
        lifecycle::spec().poll.unwrap()(s, 0.0, tx);
    });
    rt.frame(0.02);
    assert_eq!(rt.state.section, Section::Remote);
    assert!(!rt.state.narrow.picker_open());
    assert!(rt.find("remote").is_some());

    // 2. Requesting Providers while on Remote switches directly to Providers.
    rt.state.shared.borrow_mut().open_section = Some(Section::Providers);
    rt.update(|s, tx| {
        lifecycle::spec().poll.unwrap()(s, 0.0, tx);
    });
    rt.frame(0.02);
    assert_eq!(rt.state.section, Section::Providers);
    assert!(rt.find("providers").is_some());

    // 3. Switch to General and create an unsaved palette draft.
    click_key(&mut rt, SECTION_PICKER_TRIGGER_KEY);
    click_key(&mut rt, "settings-general");
    assert_eq!(rt.state.section, Section::General);
    click_key(&mut rt, "palette-new");
    assert!(rt.state.general.dirty());

    // 4. Requesting Remote while General has unsaved draft prompts discard instead of losing edits.
    rt.state.shared.borrow_mut().open_section = Some(Section::Remote);
    rt.update(|s, tx| {
        lifecycle::spec().poll.unwrap()(s, 0.0, tx);
    });
    rt.frame(0.02);
    assert_eq!(rt.state.section, Section::General);
    assert_eq!(rt.state.pending_section, Some(Section::Remote));
    assert!(rt.find("file-decision-cancel").is_some());
    assert!(rt.find("file-decision-confirm").is_some());

    // Cancel preserves draft on General.
    click_key(&mut rt, "file-decision-cancel");
    assert_eq!(rt.state.section, Section::General);
    assert!(rt.state.general.dirty());
    assert!(rt.state.pending_section.is_none());

    // Request again and confirm discard -> enters Remote.
    rt.state.shared.borrow_mut().open_section = Some(Section::Remote);
    rt.update(|s, tx| {
        lifecycle::spec().poll.unwrap()(s, 0.0, tx);
    });
    rt.frame(0.02);
    click_key(&mut rt, "file-decision-confirm");
    assert_eq!(rt.state.section, Section::Remote);
    assert!(!rt.state.general.dirty());
    assert!(rt.find("remote").is_some());

    // 5. Unavailable host-gated section stays on the current section without silently jumping to General.
    rt.state.shared.borrow_mut().open_section = Some(Section::ConfigFiles);
    rt.update(|s, tx| {
        lifecycle::spec().poll.unwrap()(s, 0.0, tx);
    });
    rt.frame(0.02);
    assert_eq!(rt.state.section, Section::Remote);
    assert!(rt.find("remote").is_some());
}

#[test]
fn settings_open_remote_public_entrypoint_is_callable_and_safe() {
    let mut app = crate::init();
    let woken = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let woken_flag = woken.clone();
    {
        let mut prefs = app.settings.shared.borrow_mut();
        prefs.fixture_locale("en");
        prefs.window_wake = Some(std::sync::Arc::new(move || {
            woken_flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }));
    }
    crate::settings::open_remote(&mut app);
    assert_eq!(
        app.settings.shared.borrow().open_section,
        Some(Section::Remote)
    );
    let _keep_alive = app
        .settings
        .window
        .as_ref()
        .map(|(_, token, _)| token.clone());
    app.settings.shared.borrow_mut().open_section = None;
    crate::settings::open_remote(&mut app);
    assert_eq!(
        app.settings.shared.borrow().open_section,
        Some(Section::Remote)
    );
    assert!(woken.load(std::sync::atomic::Ordering::SeqCst));
    crate::settings::close(&mut app);
}

#[test]
fn settings_palette_sections_dispatch_and_validate_stats_against_captured_backend() {
    use crate::files::test_http::Http;
    use crate::settings::PaletteSection;

    let mut app = crate::init();
    {
        let mut prefs = app.settings.shared.borrow_mut();
        prefs.fixture();
        prefs.fixture_locale("en");
    }

    // 1. Without an attested matching host, the five cold-usable palette sections open cleanly
    // while HostSupport-gated Servers and ConfigFiles stay denied and inert on activation.
    let cold_sections: Vec<_> = PaletteSection::ALL
        .into_iter()
        .filter(|section| !matches!(section.section(), Section::Servers | Section::ConfigFiles))
        .collect();
    assert_eq!(cold_sections.len(), 5);
    for section in [Section::Servers, Section::ConfigFiles] {
        let palette = PaletteSection::from_nav_key(section.nav_key()).unwrap();
        assert!(
            !crate::settings::can_open_palette_section(&app, palette),
            "{section:?} must be denied without an attested host"
        );
        crate::settings::open_palette_section(&mut app, palette);
        assert!(
            !crate::settings::has_window(&app),
            "denied {section:?} must stay inert on activation"
        );
    }
    for &section in &cold_sections {
        assert!(
            crate::settings::can_open_palette_section(&app, section),
            "{section:?} should be openable at startup"
        );
    }
    crate::settings::open_palette_section(&mut app, cold_sections[0]);
    let _keep_alive = app
        .settings
        .window
        .as_ref()
        .map(|(_, token, _)| token.clone());
    for &section in &cold_sections {
        crate::settings::open_palette_section(&mut app, section);
        assert_eq!(
            app.settings.shared.borrow().open_section,
            Some(section.section())
        );
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        assert_eq!(
            crate::settings::preferences_requested(&app),
            Some(section.section().pane_key())
        );
    }
    drop(_keep_alive);
    crate::settings::close(&mut app);

    // 2. Stats checks the exact backend resolved by Target::capture (active project connection
    // when a project is open, falling back to prefs.backend otherwise) and refuses activation
    // rather than falling back to General when unsupported.
    let stats = PaletteSection::from_nav_key(Section::Stats.nav_key()).unwrap();
    let http_no_stats = Http::attested("no-stats", &[]);
    let http_host = Http::attested("home", &["service-usage"]);
    app.settings
        .shared
        .borrow_mut()
        .bind(Some(http_host.backend.clone()));
    app.settings.shared.borrow_mut().fixture();
    app.settings.shared.borrow_mut().fixture_locale("en");

    // Launcher without an open project: Target::capture returns None, so Stats uses prefs.backend.
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.connection = Some(http_no_stats.backend.clone());
    launcher.project = None;
    app.screen = crate::screen::Screen::Launcher(Box::new(launcher));
    assert!(crate::settings::can_open_palette_section(&app, stats));

    // Once a project is open on the non-stats backend, Target::capture selects that backend and
    // both admission and activation block Stats instead of falling back to General.
    if let Some(launcher) = app.screen.launcher_mut() {
        launcher.project = Some(crate::catalog::Project {
            id: "proj-no-stats".into(),
            path: "/tmp/no-stats".into(),
            temporary: false,
        });
    }
    assert!(!crate::settings::can_open_palette_section(&app, stats));
    crate::settings::open_palette_section(&mut app, stats);
    assert!(
        !crate::settings::has_window(&app),
        "unsupported Stats activation must stay inert instead of opening General"
    );
}

#[test]
fn settings_palette_host_sections_require_attested_matching_host_not_relayed_target() {
    use crate::{
        files::test_http::Http,
        launcher::{VersionMeta, saved_server},
        platform,
        settings::PaletteSection,
    };
    use codenomad_client::settings::servers::admit_profile;

    let servers = PaletteSection::from_nav_key(Section::Servers.nav_key()).unwrap();
    let config = PaletteSection::from_nav_key(Section::ConfigFiles.nav_key()).unwrap();

    let host_full = Http::attested("srv-home", &["config-files"]);
    let host_other = Http::attested("srv-other", &["config-files"]);
    let host_no_config = Http::attested("srv-home-bare", &[]);

    let mut app = crate::init();
    app.settings.shared.borrow_mut().fixture_servers("en");
    let profile = crate::settings::remote_servers_snapshot(&app).remove(0);

    // 1. Unattested host backend is rejected even if version_meta allows servers.
    let unattested = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    app.settings
        .shared
        .borrow_mut()
        .bind(Some(unattested.clone()));
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.connection = Some(unattested);
    launcher.version_meta = Some(VersionMeta::fixture_local_servers());
    app.screen = crate::screen::Screen::Launcher(Box::new(launcher));
    assert!(!crate::settings::can_open_palette_section(&app, servers));
    assert!(!crate::settings::can_open_palette_section(&app, config));
    crate::settings::open_palette_section(&mut app, servers);
    crate::settings::open_palette_section(&mut app, config);
    assert!(!crate::settings::has_window(&app));

    // 2. Attested matching host with allows_servers() + config-files admits and dispatches once.
    app.settings
        .shared
        .borrow_mut()
        .bind(Some(host_full.backend.clone()));
    app.settings.shared.borrow_mut().fixture_servers("en");
    if let Some(l) = app.screen.launcher_mut() {
        l.connection = Some(host_full.backend.clone());
        l.server_id = Some("srv-home".into());
        l.version_meta = Some(VersionMeta::fixture_local_servers());
    }
    assert!(crate::settings::can_open_palette_section(&app, servers));
    assert!(crate::settings::can_open_palette_section(&app, config));
    crate::settings::open_palette_section(&mut app, servers);
    assert!(crate::settings::has_window(&app));
    assert_eq!(
        app.settings.shared.borrow().open_section,
        Some(Section::Servers)
    );
    crate::settings::close(&mut app);

    // 3. Mismatched prefs owner, missing multi_backend, false allows_servers, or auth gates deny.
    app.settings
        .shared
        .borrow_mut()
        .bind(Some(host_other.backend.clone()));
    assert!(!crate::settings::can_open_palette_section(&app, servers));
    assert!(!crate::settings::can_open_palette_section(&app, config));
    crate::settings::open_palette_section(&mut app, config);
    assert!(!crate::settings::has_window(&app));

    app.settings
        .shared
        .borrow_mut()
        .bind(Some(host_full.backend.clone()));
    app.settings
        .shared
        .borrow_mut()
        .fixture_config_doc(serde_json::json!({ "settings": { "multiBackend": false } }));
    assert!(!crate::settings::can_open_palette_section(&app, servers));
    assert!(crate::settings::can_open_palette_section(&app, config));
    app.settings
        .shared
        .borrow_mut()
        .fixture_config_doc(serde_json::json!({ "settings": { "multiBackend": true } }));
    if let Some(l) = app.screen.launcher_mut() {
        l.version_meta = Some(VersionMeta {
            servers_usable: Some(false),
            ..Default::default()
        });
    }
    assert!(!crate::settings::can_open_palette_section(&app, servers));
    if let Some(l) = app.screen.launcher_mut() {
        l.version_meta = Some(VersionMeta::fixture_local_servers());
        l.password_required = true;
    }
    assert!(!crate::settings::can_open_palette_section(&app, servers));
    assert!(!crate::settings::can_open_palette_section(&app, config));
    if let Some(l) = app.screen.launcher_mut() {
        l.password_required = false;
        l.authentication_required = true;
    }
    assert!(!crate::settings::can_open_palette_section(&app, servers));
    assert!(!crate::settings::can_open_palette_section(&app, config));
    if let Some(l) = app.screen.launcher_mut() {
        l.authentication_required = false;
    }
    app.settings.shared.borrow_mut().require_authentication();
    assert!(!crate::settings::can_open_palette_section(&app, servers));
    assert!(!crate::settings::can_open_palette_section(&app, config));

    // 4. Relayed saved server with config-files + allows_servers must NOT unlock settings sections
    // when the real home host lacks them; conversely, a capable home host unlocks them even when
    // the relayed project server lacks them.
    let (host_no_config, relayed_capable) = platform::block_on(async move {
        let host = host_no_config.backend.clone();
        let reply = tokio::spawn(async move {
            let body =
                br#"{"serverId":"srv-relayed","apiContract":1,"capabilities":["config-files"]}"#;
            let header = format!(
                "HTTP/1.1 200 OK\r\nX-CodeNomad-Backend-Authority: {}\r\nContent-Length: {}\r\n\r\n",
                "r".repeat(43),
                body.len()
            );
            host_no_config.accept().await.send(&header, body).await;
            host_no_config
        });
        let remote = admit_profile(&host, &profile).await.unwrap();
        (reply.await.unwrap(), remote)
    });
    let mut relayed_app = crate::init();
    relayed_app
        .settings
        .shared
        .borrow_mut()
        .bind(Some(host_no_config.backend.clone()));
    relayed_app
        .settings
        .shared
        .borrow_mut()
        .fixture_servers("en");
    let mut relayed_launcher = crate::launcher::Launcher::fixture();
    relayed_launcher.connection = Some(host_no_config.backend.clone());
    relayed_launcher.server_id = Some("srv-home-bare".into());
    relayed_launcher.version_meta = Some(VersionMeta {
        servers_usable: Some(false),
        ..Default::default()
    });
    let profile_bare = crate::settings::remote_servers_snapshot(&relayed_app).remove(0);
    saved_server::activate(
        &mut relayed_launcher,
        Some(saved_server::Selection::fixture_connected(
            profile_bare,
            relayed_capable,
            "srv-relayed".into(),
        )),
    );
    relayed_launcher.version_meta = Some(VersionMeta::fixture_local_servers());
    relayed_app.screen = crate::screen::Screen::Launcher(Box::new(relayed_launcher));
    assert!(!crate::settings::can_open_palette_section(
        &relayed_app,
        servers
    ));
    assert!(!crate::settings::can_open_palette_section(
        &relayed_app,
        config
    ));
    crate::settings::open_palette_section(&mut relayed_app, config);
    assert!(!crate::settings::has_window(&relayed_app));

    let (host_full, relayed_bare) = platform::block_on(async move {
        let host = host_full.backend.clone();
        let profile = codenomad_client::settings::servers::RemoteServerProfile {
            id: "srv-relayed-bare".into(),
            name: "Relayed Bare".into(),
            base_url: "https://relayed.example/".into(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        let reply = tokio::spawn(async move {
            let body = br#"{"serverId":"srv-relayed-bare","apiContract":1,"capabilities":[]}"#;
            let header = format!(
                "HTTP/1.1 200 OK\r\nX-CodeNomad-Backend-Authority: {}\r\nContent-Length: {}\r\n\r\n",
                "b".repeat(43),
                body.len()
            );
            host_full.accept().await.send(&header, body).await;
            host_full
        });
        let remote = admit_profile(&host, &profile).await.unwrap();
        (reply.await.unwrap(), (profile, remote))
    });
    let mut capable_home_app = crate::init();
    capable_home_app
        .settings
        .shared
        .borrow_mut()
        .bind(Some(host_full.backend.clone()));
    capable_home_app
        .settings
        .shared
        .borrow_mut()
        .fixture_servers("en");
    let mut home_launcher = crate::launcher::Launcher::fixture();
    home_launcher.connection = Some(host_full.backend.clone());
    home_launcher.server_id = Some("srv-home".into());
    home_launcher.version_meta = Some(VersionMeta::fixture_local_servers());
    saved_server::activate(
        &mut home_launcher,
        Some(saved_server::Selection::fixture_connected(
            relayed_bare.0,
            relayed_bare.1,
            "srv-relayed-bare".into(),
        )),
    );
    home_launcher.version_meta = None;
    home_launcher.authentication_required = true;
    capable_home_app.screen = crate::screen::Screen::Launcher(Box::new(home_launcher));
    assert!(crate::settings::can_open_palette_section(
        &capable_home_app,
        servers
    ));
    assert!(crate::settings::can_open_palette_section(
        &capable_home_app,
        config
    ));
}

#[test]
fn desktop_window_defers_host_sections_and_invalidates_stale_intents() {
    use crate::{
        files::test_http::{Http, wait},
        platform,
    };

    let setup_window = |requested: Section, backend: crate::backend::Backend| {
        let (out, ready) = codenomad_client::bounded(8);
        let wake: rune::Waker = std::sync::Arc::new(move || {
            let _ = out.try_send(());
        });
        let state = Window::default();
        {
            let mut prefs = state.shared.borrow_mut();
            prefs.bind(Some(backend));
            prefs.fixture();
            prefs.fixture_locale("en");
            prefs.open_section = Some(requested);
        }
        let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(false, 1.0));
        rt.on_key = lifecycle::spec().on_key;
        rt.update(|s, _| {
            lifecycle::spec().setup.unwrap()(s, wake.clone());
        });
        (rt, ready)
    };

    let settle_host_meta = |rt: &mut Runtime<Window>,
                            http: &Http,
                            ready: &codenomad_client::Receiver<()>,
                            status: u16,
                            body: serde_json::Value| {
        while ready.try_recv().is_ok() {}
        rt.update(|s, tx| {
            lifecycle::spec().poll.unwrap()(s, 0.0, tx);
        });
        assert!(
            rt.state.host_support.pending(&rt.state.shared.borrow()),
            "expected HostSupport /api/meta probe to be in flight"
        );
        let multi_backend = rt.state.shared.borrow().multi_backend();
        platform::block_on(async {
            let mut saw_meta = false;
            let mut saw_config = false;
            let mut saw_state = false;
            while !(saw_meta && saw_config && saw_state) {
                let req = http.accept().await;
                if !saw_meta && req.header.starts_with("GET /api/meta ") {
                    saw_meta = true;
                    req.reply(status, body.clone()).await;
                } else if !saw_config && req.header.starts_with("GET /api/storage/config/ui") {
                    saw_config = true;
                    req.reply(
                        200,
                        serde_json::json!({
                            "settings": {
                                "locale": "en",
                                "multiBackend": multi_backend
                            }
                        }),
                    )
                    .await;
                } else if !saw_state && req.header.starts_with("GET /api/storage/state/ui") {
                    saw_state = true;
                    req.reply(
                        200,
                        serde_json::json!({"appearancePreferences": {"mode": "dark"}}),
                    )
                    .await;
                } else {
                    panic!(
                        "unexpected request before HostSupport settled: {}",
                        req.header
                    );
                }
            }
            while rt.state.host_support.pending(&rt.state.shared.borrow()) {
                wait(ready.recv()).await.unwrap();
                rt.update(|s, tx| {
                    lifecycle::spec().poll.unwrap()(s, 0.0, tx);
                });
            }
        });
    };

    // 1. Cold open for Servers defers until HostSupport settles /api/meta without eagerly
    // activating General's Memory reads, then enters Servers on confirmation.
    let http_servers = Http::attested("srv-home", &["config-files"]);
    let (mut rt, ready) = setup_window(Section::Servers, http_servers.backend.clone());
    assert_eq!(rt.state.section, Section::General);
    assert!(rt.state.deferred_open.is_some());
    assert!(!rt.state.shared.borrow().memory.visible);
    settle_host_meta(
        &mut rt,
        &http_servers,
        &ready,
        200,
        serde_json::json!({
            "serverId": "srv-home",
            "localRequest": true,
            "serversUsable": true,
            "capabilities": ["config-files"]
        }),
    );
    assert_eq!(rt.state.section, Section::Servers);
    assert!(rt.state.deferred_open.is_none());
    drop(rt);

    // 2. Cold open for ConfigFiles settles into ConfigFiles after HostSupport confirms capability.
    let http_cfg = Http::attested("srv-home", &["config-files"]);
    let (mut rt_cfg, ready_cfg) = setup_window(Section::ConfigFiles, http_cfg.backend.clone());
    assert_eq!(rt_cfg.state.section, Section::General);
    assert!(rt_cfg.state.deferred_open.is_some());
    settle_host_meta(
        &mut rt_cfg,
        &http_cfg,
        &ready_cfg,
        200,
        serde_json::json!({
            "serverId": "srv-home",
            "localRequest": true,
            "serversUsable": false,
            "capabilities": ["config-files"]
        }),
    );
    assert_eq!(rt_cfg.state.section, Section::ConfigFiles);
    assert!(rt_cfg.state.deferred_open.is_none());
    drop(rt_cfg);

    // 3. Unsupported HostSupport result on a warm window stays on the current section (no silent
    // jump to General) and invalidates deferred_open. Shortcuts asks the server nothing, so the
    // only /api/meta to answer is HostSupport's.
    let http_unsup = Http::attested("srv-home", &["config-files"]);
    let (mut rt_unsup, ready_unsup) = setup_window(Section::Shortcuts, http_unsup.backend.clone());
    assert_eq!(rt_unsup.state.section, Section::Shortcuts);
    rt_unsup.state.shared.borrow_mut().open_section = Some(Section::Servers);
    settle_host_meta(
        &mut rt_unsup,
        &http_unsup,
        &ready_unsup,
        200,
        serde_json::json!({
            "serverId": "srv-home",
            "localRequest": false,
            "serversUsable": false,
            "capabilities": []
        }),
    );
    assert_eq!(rt_unsup.state.section, Section::Shortcuts);
    assert!(rt_unsup.state.deferred_open.is_none());
    drop(rt_unsup);

    // 4. Manual navigation, replacement, resolved-host multi_backend=false, binding_epoch change,
    // close, dirty palette draft and unsaved memory draft all invalidate or guard deferred_open
    // without losing edits/confirmations or implicitly showing General's Memory.
    let http_misc = Http::attested("srv-home", &["config-files"]);
    let other = Http::attested("srv-other", &["config-files"]);
    let (mut rt_manual, _) = setup_window(Section::Servers, http_misc.backend.clone());
    assert!(rt_manual.state.deferred_open.is_some());
    rt_manual
        .state
        .select_nav_section(Section::Conversation.nav_key(), None);
    assert!(rt_manual.state.deferred_open.is_none());
    assert_eq!(rt_manual.state.section, Section::Conversation);

    let (mut rt_replace, _) = setup_window(Section::Servers, http_misc.backend.clone());
    assert!(rt_replace.state.deferred_open.is_some());
    assert!(!rt_replace.state.shared.borrow().memory.visible);
    rt_replace.state.shared.borrow_mut().open_section = Some(Section::Conversation);
    rt_replace.update(|s, tx| {
        lifecycle::spec().poll.unwrap()(s, 0.0, tx);
    });
    assert!(rt_replace.state.deferred_open.is_none());
    assert_eq!(rt_replace.state.section, Section::Conversation);
    assert!(!rt_replace.state.shared.borrow().memory.visible);

    let http_multi_off = Http::attested("srv-home", &["config-files"]);
    let (mut rt_multi_off, ready_multi_off) =
        setup_window(Section::Servers, http_multi_off.backend.clone());
    assert!(rt_multi_off.state.deferred_open.is_some());
    rt_multi_off
        .state
        .shared
        .borrow_mut()
        .fixture_config_doc(serde_json::json!({ "settings": { "multiBackend": false } }));
    settle_host_meta(
        &mut rt_multi_off,
        &http_multi_off,
        &ready_multi_off,
        200,
        serde_json::json!({
            "serverId": "srv-home",
            "localRequest": true,
            "serversUsable": true,
            "capabilities": ["config-files"]
        }),
    );
    assert!(
        rt_multi_off.state.deferred_open.is_none(),
        "resolved HostSupport must clear deferred_open when multi_backend keeps Servers closed"
    );
    assert_eq!(rt_multi_off.state.section, Section::General);
    drop(rt_multi_off);

    let (mut rt_epoch, _) = setup_window(Section::Servers, http_misc.backend.clone());
    assert!(rt_epoch.state.deferred_open.is_some());
    rt_epoch
        .state
        .shared
        .borrow_mut()
        .bind(Some(other.backend.clone()));
    rt_epoch.update(|s, tx| {
        lifecycle::spec().poll.unwrap()(s, 0.0, tx);
    });
    assert!(rt_epoch.state.deferred_open.is_none());
    assert_eq!(rt_epoch.state.section, Section::General);
    assert!(rt_epoch.state.shared.borrow().memory.visible);

    let (mut rt_close, _) = setup_window(Section::Servers, http_misc.backend.clone());
    rt_close.state.memory_editor.fixture_dirty();
    rt_close.update(|s, tx| s.request_close(tx));
    assert!(rt_close.state.deferred_open.is_none());
    assert!(matches!(
        rt_close.state.confirm_close,
        Some(CloseConfirm::Memory)
    ));
    assert!(!rt_close.state.shared.borrow().memory.visible);
    rt_close.state.shared.borrow_mut().open_section = Some(Section::ConfigFiles);
    rt_close.update(|s, tx| {
        lifecycle::spec().poll.unwrap()(s, 0.0, tx);
    });
    assert!(rt_close.state.deferred_open.is_none());
    assert!(matches!(
        rt_close.state.confirm_close,
        Some(CloseConfirm::Memory)
    ));
    assert!(!rt_close.state.shared.borrow().memory.visible);
    press_key(&mut rt_close, Key::Escape);
    assert!(rt_close.state.confirm_close.is_none());
    assert_eq!(rt_close.state.section, Section::General);
    assert!(rt_close.state.shared.borrow().memory.visible);

    // Cold deferred Servers with a dirty palette draft prompts discard confirmation without
    // eager General Memory reads, then restores Memory visibility if the user cancels.
    let http_dirty = Http::attested("srv-home", &["config-files"]);
    let (mut rt_dirty, ready_dirty) = setup_window(Section::Servers, http_dirty.backend.clone());
    assert!(rt_dirty.state.deferred_open.is_some());
    assert!(!rt_dirty.state.shared.borrow().memory.visible);
    rt_dirty.frame(0.0);
    rt_dirty.frame(0.02);
    click_key(&mut rt_dirty, "palette-new");
    assert!(rt_dirty.state.general.dirty());
    settle_host_meta(
        &mut rt_dirty,
        &http_dirty,
        &ready_dirty,
        200,
        serde_json::json!({
            "serverId": "srv-home",
            "localRequest": true,
            "serversUsable": true,
            "capabilities": ["config-files"]
        }),
    );
    assert!(rt_dirty.state.deferred_open.is_none());
    assert_eq!(rt_dirty.state.section, Section::General);
    assert_eq!(rt_dirty.state.pending_section, Some(Section::Servers));
    assert!(rt_dirty.state.general.dirty());
    assert!(!rt_dirty.state.shared.borrow().memory.visible);
    rt_dirty.frame(0.02);
    click_key(&mut rt_dirty, "file-decision-cancel");
    assert!(rt_dirty.state.pending_section.is_none());
    assert_eq!(rt_dirty.state.section, Section::General);
    assert!(rt_dirty.state.general.dirty());
    assert!(rt_dirty.state.shared.borrow().memory.visible);
}
