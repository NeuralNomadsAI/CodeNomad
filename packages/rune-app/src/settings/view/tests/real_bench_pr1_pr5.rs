use super::*;

#[test]
fn servers_open_uses_the_exact_saved_policy_in_its_opener() {
    let mut main = crate::init();
    let mut launcher = crate::launcher::Launcher::fixture();
    let host = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    launcher.connection = Some(host.clone());
    launcher.server_id = Some("host".into());
    launcher.project = Some(crate::catalog::Project {
        id: "local-project".into(),
        path: "/existing".into(),
        temporary: false,
    });
    let project = launcher.project.clone().unwrap();
    main.screen = crate::screen::Screen::Launcher(Box::new(launcher));
    let mut tabs = crate::workspace::Ui::new();
    tabs.fixture_ready();
    main.workspace = Some(tabs);
    crate::workspace::opened(&mut main, &project);

    let mut window = Window {
        shared: main.settings.shared.clone(),
        section: Section::Servers,
        ..Window::default()
    };
    window.servers.fixture();
    {
        let mut prefs = window.shared.borrow_mut();
        prefs.fixture_servers("en");
        prefs.backend = Some(host);
    }
    let mut prefs_window = Runtime::new(window, view, chrome::WINDOW_SIZE, Env::new(true, 1.0));
    let key = "server-open-srv-build";
    prefs_window.frame(0.0);
    let tree = prefs_window.accessibility_json();
    assert!(
        node(&tree, key).unwrap()["states"]
            .to_string()
            .contains("disabled")
    );
    let mut main = Runtime::new(main, crate::view, (1280.0, 800.0), Env::new(true, 1.0));
    main.update(crate::workspace::new_tab);
    main.update(|s, tx| crate::workspace::select(s, "tab-0", tx));

    prefs_window.update(|s, _| {
        s.shared.borrow_mut().main_wake = Some(std::sync::Arc::new(|| {}));
    });
    prefs_window.frame(0.02);
    let tree = prefs_window.accessibility_json();
    assert!(
        !node(&tree, key).unwrap()["states"]
            .to_string()
            .contains("disabled")
    );
    let (x, y) = prefs_window.find(key).unwrap();
    prefs_window.pointer_down(x, y);
    prefs_window.pointer_up(x, y);
    prefs_window.frame(0.02);
    assert!(prefs_window.state.shared.borrow().server_open.is_some());
    main.update(|s, tx| assert!(crate::settings::poll_window_actions(s, tx)));

    let tabs = main.state.workspace.as_ref().unwrap();
    assert_eq!(tabs.tab_count(), 2);
    assert_eq!(tabs.active_key(), "tab-1");
    let selected = &main
        .state
        .screen
        .launcher()
        .unwrap()
        .saved_server
        .as_ref()
        .unwrap()
        .profile;
    assert_eq!(selected.id, "srv-build");
    assert_eq!(selected.base_url, "http://127.0.0.1:9899");
    assert_eq!(selected.ssh.as_ref().unwrap().host, "build.lan");
    let mut snapshot = prefs_window
        .state
        .shared
        .borrow()
        .saved(Owner::State)
        .unwrap()
        .clone();
    snapshot["recentFolders"] = serde_json::json!([{"path": "/only-on-host"}]);
    crate::settings::fixture_state(&mut main.state, snapshot);
    assert!(
        crate::launcher::recent::collect_recent_entries(&main.state)
            .iter()
            .all(|row| row.path != "/only-on-host")
    );

    {
        let mut prefs = prefs_window.state.shared.borrow_mut();
        assert!(prefs_window.state.servers.poll(&mut prefs, true));
    }
    assert!(prefs_window.state.servers.take_opened());

    let other = prefs_window
        .state
        .shared
        .borrow()
        .remote_servers()
        .into_iter()
        .find(|profile| profile.id == "srv-studio")
        .unwrap();
    main.update(|s, tx| {
        assert!(crate::launcher::saved_server::select(s, other, true, tx));
        assert_eq!(
            s.screen
                .launcher()
                .unwrap()
                .saved_server
                .as_ref()
                .unwrap()
                .profile
                .id,
            "srv-studio"
        );
        crate::launcher::saved_server::back(s, tx);
        assert!(s.screen.launcher().unwrap().saved_server.is_none());
    });
}

#[test]
fn pr1_servers_section_follows_solid_order_and_omits_integrations() {
    let mut state = Window::default();
    state.shared.borrow_mut().fixture_servers("fr");
    state.servers.fixture();
    let mut rt = Runtime::new(state, view, chrome::WINDOW_SIZE, Env::new(true, 1.0));
    crate::strings::with_locale("fr", || rt.frame(0.0));
    let tree = rt.accessibility_json();
    assert!(
        node(&tree, "settings-servers").is_some(),
        "Serveurs tab must appear when multiBackend + serversUsable are enabled"
    );
    assert!(
        node(&tree, "settings-integrations").is_none(),
        "Intégrations must not appear in Preferences sidebar"
    );
    let remote = rt.find("settings-remote").unwrap();
    let servers = rt.find("settings-servers").unwrap();
    let opencode = rt.find("settings-opencode").unwrap();
    assert!(
        servers.1 > remote.1 && servers.1 < opencode.1,
        "Serveurs must sit between Accès distant and OpenCode: remote={remote:?} servers={servers:?} opencode={opencode:?}"
    );

    // Clicking Serveurs shows saved servers, inline add bar, and SSH modal trigger.
    rt.pointer_down(servers.0, servers.1);
    rt.pointer_up(servers.0, servers.1);
    crate::strings::with_locale("fr", || rt.frame(0.02));
    let servers_tree = rt.accessibility_json();
    assert!(node(&servers_tree, "servers-add-input").is_some());
    assert!(node(&servers_tree, "servers-add-ssh").is_some());
    assert!(node(&servers_tree, "remote-server-srv-studio").is_some());
    assert!(node(&servers_tree, "remote-server-srv-build").is_some());

    // Omitting multiBackend defaults to enabled (Solid parity).
    let mut default_state = Window::default();
    default_state.shared.borrow_mut().fixture_locale("fr");
    default_state.servers.fixture();
    assert!(default_state.shared.borrow().multi_backend());
    let mut default_rt = Runtime::new(
        default_state,
        view,
        chrome::WINDOW_SIZE,
        Env::new(true, 1.0),
    );
    crate::strings::with_locale("fr", || default_rt.frame(0.0));
    let default_tree = default_rt.accessibility_json();
    assert!(
        node(&default_tree, "settings-servers").is_some(),
        "Serveurs must remain visible when settings.multiBackend is omitted"
    );

    // When multiBackend is explicitly false, Serveurs is hidden from the sidebar.
    let mut hidden_state = Window::default();
    hidden_state
        .shared
        .borrow_mut()
        .fixture_multi_backend_disabled("fr");
    hidden_state.servers.fixture();
    assert!(!hidden_state.shared.borrow().multi_backend());
    let mut hidden_rt = Runtime::new(hidden_state, view, chrome::WINDOW_SIZE, Env::new(true, 1.0));
    crate::strings::with_locale("fr", || hidden_rt.frame(0.0));
    let hidden_tree = hidden_rt.accessibility_json();
    assert!(node(&hidden_tree, "settings-servers").is_none());
}

#[test]
fn pr2_pr3_pr5_general_card_matches_real_bench_contract() {
    let mut state = Window::default();
    {
        let mut prefs = state.shared.borrow_mut();
        prefs.fixture_servers("fr");
        prefs.provider_target = Some(crate::settings::providers::Target::fixture_online());
        prefs.memory.fixture_project_badges();
    }
    state.servers.fixture();
    state.data_profiles.fixture_dev(false);
    let mut rt = Runtime::new(state, view, (1100.0, 960.0), Env::new(true, 1.0));
    crate::strings::with_locale("fr", || rt.frame(0.0));
    let tree = rt.accessibility_json();

    // PR5: locale trigger has combobox role and Français value.
    let locale_node = node(&tree, "locale-trigger").expect("locale-trigger");
    assert_eq!(locale_node["role"], "combo-box");
    assert_eq!(locale_node["value"], "Français");

    // PR2 / PR20: memory scope is a dropdown picker, Tidy + info tip sit inline on the same
    // row to the right of the scope picker, and disclosure carries sr-only "Entrées" + 3/200 +
    // Nouveau / Modifié / À vérifier badges.
    let scope_picker = node(&tree, "memory-scope-trigger").expect("memory-scope-trigger");
    assert_eq!(scope_picker["value"], "Projet");
    let tidy_btn = node(&tree, "memory-tidy-button").expect("memory-tidy-button");
    let tidy_info = node(&tree, "memory-tidy-info").expect("memory-tidy-info");
    let scope_b = scope_picker["bounds"].as_array().expect("scope bounds");
    let tidy_b = tidy_btn["bounds"].as_array().expect("tidy bounds");
    let info_b = tidy_info["bounds"].as_array().expect("info bounds");
    let scope_cy = scope_b[1].as_f64().unwrap() + scope_b[3].as_f64().unwrap() * 0.5;
    let tidy_cy = tidy_b[1].as_f64().unwrap() + tidy_b[3].as_f64().unwrap() * 0.5;
    let info_cy = info_b[1].as_f64().unwrap() + info_b[3].as_f64().unwrap() * 0.5;
    assert!(
        (scope_cy - tidy_cy).abs() <= 4.0 && (tidy_cy - info_cy).abs() <= 4.0,
        "PR20 memory Tidy button and info icon must stay inline with scope selector: scope={scope_b:?} tidy={tidy_b:?} info={info_b:?}"
    );
    assert!(
        tidy_b[0].as_f64().unwrap() > scope_b[0].as_f64().unwrap() + scope_b[2].as_f64().unwrap(),
        "PR20 memory Tidy button must sit to the right of scope selector: scope={scope_b:?} tidy={tidy_b:?}"
    );
    let mem_disclosure = node(&tree, "memory-entries-disclosure")
        .expect("memory-entries-disclosure")
        .to_string();
    assert!(mem_disclosure.contains("3/200"), "{mem_disclosure}");
    assert!(mem_disclosure.contains("Nouveau"), "{mem_disclosure}");
    assert!(mem_disclosure.contains("Modifié"), "{mem_disclosure}");
    assert!(mem_disclosure.contains("À vérifier"), "{mem_disclosure}");

    // PR3: Data profiles disclosure is folded inside Startup State with "Profil de données : dev".
    let profiles = node(&tree, "data-profiles-settings").expect("data-profiles-settings");
    let profiles_json = profiles.to_string();
    assert!(
        profiles_json.contains("Profil de données : dev"),
        "{profiles_json}"
    );
    assert!(
        node(&tree, "data-profiles-list").is_none(),
        "data profiles list starts folded"
    );

    // Opening the data profiles disclosure reveals the radio list with current & default profiles.
    let trigger = node(profiles, "trigger").expect("data-profiles trigger");
    let bounds = trigger["bounds"].as_array().expect("trigger bounds");
    let px = bounds[0].as_f64().unwrap() as f32 + bounds[2].as_f64().unwrap() as f32 * 0.5;
    let py = bounds[1].as_f64().unwrap() as f32 + bounds[3].as_f64().unwrap() as f32 * 0.5;
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    crate::strings::with_locale("fr", || rt.frame(0.02));
    let expanded_tree = rt.accessibility_json();
    assert!(node(&expanded_tree, "data-profiles-list").is_some());
    assert!(node(&expanded_tree, "data-profile-current").is_some());
    assert!(node(&expanded_tree, "data-profile-default").is_some());
}

#[test]
fn all_pr1_pr5_i18n_keys_resolve_in_catalog() {
    use codenomad_client::settings::servers::ServerError;

    let keys = [
        // PR1: Servers section & editor
        "settings.nav.servers",
        "folderSelection.servers.title",
        "folderSelection.servers.empty.title",
        "folderSelection.servers.remove",
        "folderSelection.remoteProject.edit",
        "folderSelection.remoteProject.removeConfirm",
        "remoteRestore.confirmChange",
        "folderSelection.browseMenu.add",
        "folderSelection.browseMenu.addField",
        "folderSelection.browseMenu.skipTls",
        "folderSelection.servers.dialog.urlPlaceholder",
        "folderSelection.servers.dialog.urlHint",
        "folderSelection.servers.dialog.namePlaceholder",
        "folderSelection.servers.dialog.sshHost",
        "folderSelection.servers.dialog.sshHint",
        "folderSelection.servers.dialog.cancel",
        "folderSelection.servers.dialog.save",
        "settings.servers.addSsh",
        "settings.servers.open",
        "settings.servers.dialog.url",
        "settings.servers.dialog.name",
        "settings.servers.dialog.skipTls",
        "settings.providers.actions.close",
        // PR2: Memory review card
        "settings.memory.scope",
        "settings.memory.tidy",
        "settings.memory.tidyInfo",
        // PR3: Data profiles fold
        "settings.appearance.startup.profiles.summary",
        "settings.appearance.startup.profiles.nextLaunch",
        "settings.appearance.startup.profiles.default",
        "settings.appearance.startup.profiles.open",
        "settings.appearance.startup.profiles.next",
        "settings.appearance.startup.profiles.new",
        "settings.appearance.startup.profiles.newName",
        "settings.appearance.startup.profiles.create",
        "settings.appearance.startup.profiles.cancel",
        "settings.appearance.startup.profiles.invalidName",
        "settings.appearance.startup.profiles.refresh",
        "settings.appearance.startup.profiles.delete",
        "settings.appearance.startup.profiles.confirmTitle",
        "settings.appearance.startup.profiles.confirmAction",
        "settings.appearance.startup.profiles.restart",
        "settings.appearance.startup.profiles.pinned",
        "settings.appearance.startup.profiles.chooseError.invalid",
        "settings.appearance.startup.profiles.chooseError.busy",
        "settings.appearance.startup.profiles.chooseError.failed",
        "settings.appearance.startup.profiles.restartError",
        "settings.appearance.startup.otherProfiles.sizeAtLeast",
        "settings.appearance.startup.otherProfiles.confirmNote",
        "settings.appearance.startup.otherProfiles.confirmNoteMacOS",
        "settings.appearance.startup.otherProfiles.loadError",
        "settings.appearance.startup.otherProfiles.status.inUse",
        "settings.appearance.startup.otherProfiles.status.unknown",
        "settings.appearance.startup.otherProfiles.result.success.one",
        "settings.appearance.startup.otherProfiles.deleteError",
    ];
    for locale in ["en", "fr"] {
        crate::strings::with_locale(locale, || {
            for key in keys {
                assert!(!crate::strings::t(key).is_empty(), "{locale}:{key}");
            }
            for err in [
                ServerError::Required,
                ServerError::Credentials,
                ServerError::Invalid,
                ServerError::SecretEntryForbidden,
                ServerError::TlsError,
                ServerError::Auth,
                ServerError::PairingExpired,
                ServerError::PairingRateLimited,
                ServerError::PairingUnavailable,
                ServerError::InUse,
                ServerError::Save,
                ServerError::Unreachable,
            ] {
                assert!(!crate::strings::t(err.error_key()).is_empty());
            }
        });
    }
}

#[test]
fn ssh_aliases_and_failures_are_localized_in_every_locale() {
    use codenomad_client::settings::servers::ServerError;
    for locale in rune_theme_codenomad::catalogue::SUPPORTED_LOCALES {
        for key in [
            "rune.servers.sshAliases",
            ServerError::SshUnavailable.error_key(),
            ServerError::SshHostKey.error_key(),
            ServerError::SshAuth.error_key(),
        ] {
            assert!(
                rune_theme_codenomad::catalogue::message(locale, key)
                    .is_some_and(|text| !text.is_empty())
            );
        }
    }
}

#[test]
fn pr36_pr37_info_ignores_tauri_meta_releases_and_uses_card_title_scale() {
    let mut state = Window::default();
    {
        let mut prefs = state.shared.borrow_mut();
        prefs.fixture_locale("fr");
        prefs.backend =
            Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    }
    let meta = serde_json::json!({
        "serverVersion": "0.1.0",
        "ui": { "version": "0.1.0", "source": "bundled" },
        "updateFeed": "preview",
        "update": {
            "version": "1.2.0-dev-20261129-fe2abf08",
            "url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.0-dev-20261129-fe2abf08"
        },
        "latestRelease": {
            "version": "1.2.0-dev-20261129-fe2abf08",
            "url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.0-dev-20261129-fe2abf08"
        },
        "support": {
            "latestServerVersion": "1.2.0",
            "latestServerUrl": "https://github.com/NeuralNomadsAI/CodeNomad/releases/latest"
        }
    });
    state.info.fixture_meta(&state.shared.borrow(), meta);
    let mut rt = Runtime::new(state, view, (1100.0, 960.0), Env::new(true, 1.0));
    crate::strings::with_locale("fr", || rt.frame(0.0));
    let (x, y) = rt.find("settings-info").expect("settings-info nav item");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    crate::strings::with_locale("fr", || {
        for _ in 0..4 {
            rt.frame(0.02);
        }
    });
    let tree = rt.accessibility_json();
    let serialized = tree.to_string();

    // PR36: Tauri release metadata in `/api/meta` must never surface as a Rune update offer,
    // while `uiSource: bundled`, Refresh, and feed picker stay intact.
    let download_label =
        crate::strings::with_locale("fr", || crate::strings::t("settings.info.updates.download"));
    let refresh_label =
        crate::strings::with_locale("fr", || crate::strings::t("settings.info.updates.refresh"));
    assert!(
        !serialized.contains("1.2.0-dev-20261129-fe2abf08"),
        "PR36 Tauri version from /api/meta must never appear in Rune Info: {serialized}"
    );
    assert!(
        !serialized.contains(download_label),
        "PR36 Download update button for Tauri release must never appear in Rune Info: {serialized}"
    );
    assert!(
        serialized.contains("bundled"),
        "PR36 uiSource: bundled must stay displayed: {serialized}"
    );
    assert!(
        serialized.contains(refresh_label),
        "PR36 Refresh action must remain visible: {serialized}"
    );
    assert!(
        node(&tree, "info-update-feed-trigger").is_some(),
        "PR36 update feed selector must remain mounted"
    );

    // PR37: Info card headings must use the card-title scale (`<=` section heading height).
    let mut headings = Vec::new();
    fn collect_headings(node: &serde_json::Value, out: &mut Vec<(String, f64)>) {
        if node["role"] == "heading"
            && let Some(name) = node["name"].as_str()
            && let Some(bounds) = node["bounds"].as_array()
            && let Some(h) = bounds.get(3).and_then(serde_json::Value::as_f64)
        {
            out.push((name.to_owned(), h));
        }
        if let Some(children) = node["children"].as_array() {
            for child in children {
                collect_headings(child, out);
            }
        }
    }
    collect_headings(&tree, &mut headings);
    let section_title =
        crate::strings::with_locale("fr", || crate::strings::t("settings.nav.info"));
    let about_title =
        crate::strings::with_locale("fr", || crate::strings::t("settings.section.info.title"));
    let section_h = headings
        .iter()
        .find(|(name, _)| name == section_title)
        .map(|(_, h)| *h)
        .unwrap_or_else(|| panic!("missing section heading {section_title:?} in {headings:?}"));
    let about_h = headings
        .iter()
        .find(|(name, _)| name == about_title)
        .map(|(_, h)| *h)
        .unwrap_or_else(|| panic!("missing card heading {about_title:?} in {headings:?}"));
    assert!(
        about_h <= section_h,
        "PR37 card heading ({about_title} h={about_h}) must not be larger than section heading ({section_title} h={section_h})"
    );
}
