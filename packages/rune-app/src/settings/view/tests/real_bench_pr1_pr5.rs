use super::*;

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

    // PR2: memory scope is a dropdown picker, Tidy has visible info tip, and disclosure
    // carries sr-only "Entrées" + 3/200 + Nouveau / Modifié / À vérifier badges.
    let scope_picker = node(&tree, "memory-scope-trigger").expect("memory-scope-trigger");
    assert_eq!(scope_picker["value"], "Projet");
    assert!(node(&tree, "memory-tidy-button").is_some());
    assert!(node(&tree, "memory-tidy-info").is_some());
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
