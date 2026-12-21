use super::{
    commands, is_open, item_key,
    search::{self, FieldRole, MAX_QUERY_BYTES, MAX_QUERY_CHARS, MAX_QUERY_TOKENS},
    tests::{
        click, primary_mods, runtime, search_active_descendant, send_key, settle, workspace_state,
    },
    visible_commands,
};
use crate::{init, settings, strings};
use rune::{Key, Mods};
use rune_theme_codenomad::catalogue::SUPPORTED_LOCALES;
use serde_json::json;
use std::collections::HashSet;

#[test]
fn search_preserves_empty_order_and_ranks_exact_prefix_multiword_fuzzy_and_unicode() {
    let s = workspace_state(1);

    let empty_ids: Vec<&str> = strings::with_locale("en", || {
        commands::filter("", commands::collect(&s))
            .into_iter()
            .map(|c| c.id)
            .collect()
    });
    let space_ids: Vec<&str> = strings::with_locale("en", || {
        commands::filter("   \t  ", commands::collect(&s))
            .into_iter()
            .map(|c| c.id)
            .collect()
    });
    assert_eq!(empty_ids, space_ids);

    let ranked = |locale: &'static str, query: &str| -> Vec<&'static str> {
        strings::with_locale(locale, || {
            commands::filter(query, commands::collect(&s))
                .into_iter()
                .map(|c| c.id)
                .collect()
        })
    };

    // Exact label beats prefix, word-prefix, and context matches.
    let settings_hits = ranked("en", "settings");
    assert_eq!(settings_hits.first().copied(), Some("open-settings"));
    assert!(settings_hits.contains(&"open-notification-settings"));
    assert!(settings_hits.contains(&"open-providers"));
    assert_eq!(ranked("en", "set").first().copied(), Some("open-settings"));

    // Multi-word matching: exact phrase priority, reversed order, and cross-field context.
    assert_eq!(
        ranked("en", "new   tab").first().copied(),
        Some("new-instance")
    );
    assert_eq!(
        ranked("en", "tab new").first().copied(),
        Some("new-instance")
    );
    assert_eq!(
        ranked("en", "settings providers").first().copied(),
        Some("open-providers")
    );
    assert_eq!(
        ranked("en", "settings remote").first().copied(),
        Some("open-remote")
    );
    assert_eq!(
        ranked("en", "settings notifications").first().copied(),
        Some("open-notification-settings")
    );
    assert_eq!(
        ranked("en", "settings voice").first().copied(),
        Some("open-voice-settings")
    );
    assert_eq!(
        ranked("en", "settings opencode").first().copied(),
        Some("switch-to-info")
    );
    assert_eq!(
        ranked("en", "settings about").first().copied(),
        Some("open-about")
    );
    assert!(ranked("en", "settings info").contains(&"open-about"));

    // Alias matching ranks exact aliases at the top.
    assert_eq!(ranked("en", "/undo").first().copied(), Some("undo"));
    assert_eq!(
        ranked("en", "preferences").first().copied(),
        Some("open-settings")
    );
    assert_eq!(
        ranked("en", "notifications").first().copied(),
        Some("open-notification-settings")
    );
    assert_eq!(
        ranked("en", "notification history").first().copied(),
        Some("open-notifications")
    );

    // Fuzzy subsequence via Rune Kit's score_combobox_match.
    let nt_hits = ranked("en", "nt");
    let new_tab_pos = nt_hits.iter().position(|&id| id == "new-instance").unwrap();
    let notif_hist_pos = nt_hits
        .iter()
        .position(|&id| id == "open-notifications")
        .unwrap();
    assert!(new_tab_pos < notif_hist_pos, "got {nt_hits:?}");
    assert_eq!(ranked("en", "rmac").first().copied(), Some("open-remote"));
    assert_eq!(ranked("en", "prv").first().copied(), Some("open-providers"));

    // Unicode folding via Rune Kit Fold (French NFC/NFD, Spanish, Russian, Turkish dotted/dotless I).
    assert_eq!(
        ranked("fr", "parametres").first().copied(),
        Some("open-settings")
    );
    assert_eq!(
        ranked("fr", "parame\u{0300}tres").first().copied(),
        Some("open-settings")
    );
    assert_eq!(
        ranked("fr", "acces distant").first().copied(),
        Some("open-remote")
    );
    assert_eq!(
        ranked("fr", "a propos").first().copied(),
        Some("open-about")
    );
    assert!(ranked("fr", "apercu").contains(&"open-sidecars"));
    assert!(ranked("es", "sesion").contains(&"new-session"));
    assert_eq!(
        ranked("ru", "удаленный").first().copied(),
        Some("open-remote")
    );
    assert!(ranked("tr", "onizleme").contains(&"open-sidecars"));
    assert!(ranked("tr", "bildirim").contains(&"open-notification-settings"));
    assert!(ranked("tr", "BİLDİRİM").contains(&"open-notification-settings"));

    // Descriptions do not produce noisy fuzzy subsequence matches.
    assert_eq!(ranked("en", "clear input"), vec!["clear-input"]);

    // Non-empty unmatched queries (combining marks or oversized pastes) never fall back to all items.
    assert!(ranked("en", "\u{0301}").is_empty());
    assert!(ranked("en", &"\u{0301}".repeat(MAX_QUERY_BYTES + 1)).is_empty());
    assert!(ranked("en", &"a".repeat(MAX_QUERY_CHARS + 1)).is_empty());
    assert!(ranked("en", &vec!["a"; MAX_QUERY_TOKENS + 1].join(" ")).is_empty());
}

#[test]
fn search_engine_breaks_ties_stably_and_reuses_for_loaded_sessions() {
    let entries = [
        ("ses-1", "Refactor palette", "main"),
        ("ses-2", "Refactor palette", "feat/search"),
        ("ses-3", "Palette follow-up", "main"),
    ];
    let exact = search::rank_indices("en", "refactor palette", &entries, |q, scratch, item| {
        q.score_fields(
            &[
                (FieldRole::Primary, item.1),
                (FieldRole::Alias, item.0),
                (FieldRole::Context, item.2),
            ],
            scratch,
        )
    });
    assert_eq!(exact, vec![0, 1]);

    let fuzzy = search::rank_indices("en", "rfp", &entries, |q, scratch, item| {
        q.score_fields(
            &[
                (FieldRole::Primary, item.1),
                (FieldRole::Alias, item.0),
                (FieldRole::Context, item.2),
            ],
            scratch,
        )
    });
    assert_eq!(fuzzy, vec![0, 1]);

    let cross = search::rank_indices("en", "palette feat", &entries, |q, scratch, item| {
        q.score_fields(
            &[
                (FieldRole::Primary, item.1),
                (FieldRole::Alias, item.0),
                (FieldRole::Context, item.2),
            ],
            scratch,
        )
    });
    assert_eq!(cross, vec![1]);
}

#[test]
fn settings_navigation_commands_are_localized_and_deduplicated() {
    let s = workspace_state(1);
    let expected_settings_ids = [
        "open-settings",
        "open-notification-settings",
        "open-voice-settings",
        "open-remote",
        "open-providers",
        "open-sidecars",
        "switch-to-info",
        "open-about",
    ];

    for locale in SUPPORTED_LOCALES {
        strings::with_locale(locale, || {
            let items = commands::collect(&s);
            let mut seen = HashSet::new();
            for item in &items {
                assert!(
                    seen.insert(item.id),
                    "duplicate palette command id `{}` in locale {locale}",
                    item.id
                );
            }
            for id in expected_settings_ids {
                let item = items
                    .iter()
                    .find(|item| item.id == id)
                    .unwrap_or_else(|| panic!("missing `{id}` in locale {locale}"));
                assert!(
                    !item.label.starts_with("commands.")
                        && !item.label.starts_with("settings.")
                        && !item.label.starts_with("voice."),
                    "unlocalized label for `{id}` in {locale}: {:?}",
                    item.label
                );
                if let Some(desc) = item.description.as_deref() {
                    assert!(
                        !desc.starts_with("commands.")
                            && !desc.starts_with("settings.")
                            && !desc.starts_with("remoteAccess."),
                        "unlocalized description for `{id}` in {locale}: {desc:?}"
                    );
                }
                assert!(
                    !item.keywords.starts_with("commands."),
                    "unlocalized keywords for `{id}` in {locale}: {:?}",
                    item.keywords
                );
                if matches!(
                    id,
                    "open-notification-settings"
                        | "open-voice-settings"
                        | "open-remote"
                        | "open-providers"
                ) {
                    assert_eq!(item.category, commands::Category::System);
                    assert_eq!(item.shortcut_id, None);
                    assert_eq!(item.shortcut(&s), None);
                }
            }
        });
    }
}

#[test]
fn settings_navigation_respects_workspace_and_remote_capability_guards() {
    let bare = init();
    strings::with_locale("en", || {
        let bare_ids: Vec<&str> = commands::collect(&bare).into_iter().map(|c| c.id).collect();
        for id in [
            "open-settings",
            "open-notification-settings",
            "open-voice-settings",
            "open-remote",
            "open-providers",
            "open-sidecars",
            "switch-to-info",
        ] {
            assert!(
                !bare_ids.contains(&id),
                "`{id}` must stay hidden without workspace or bound backend"
            );
        }
    });

    #[cfg(not(target_arch = "wasm32"))]
    {
        use crate::{State, backend::Backend};
        use std::{
            io::{Read, Write},
            net::TcpListener,
            thread,
        };

        let attest_with = |capabilities_json: &'static str| -> State {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}/", listener.local_addr().unwrap());
            let body = format!(
                r#"{{"apiContract":1,"serverId":"palette-cap","capabilities":{capabilities_json}}}"#
            );
            let handle = thread::spawn(move || {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut buf = [0u8; 2048];
                    let _ = stream.read(&mut buf);
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
            });
            let mut s = workspace_state(1);
            let backend = Backend::unauthenticated(&base).unwrap();
            let _ = crate::platform::block_on(backend.attest_server());
            let _ = handle.join();
            if let Some(l) = s.screen.launcher_mut() {
                l.connection = Some(backend.clone());
            }
            settings::fixture_backend(&mut s, backend);
            s
        };

        let mut without_remote = attest_with(r#"["history-prefetch"]"#);
        strings::with_locale("en", || {
            let ids: Vec<&str> = commands::collect(&without_remote)
                .into_iter()
                .map(|c| c.id)
                .collect();
            assert!(!ids.contains(&"open-remote"));
            assert!(ids.contains(&"open-providers"));
            assert!(ids.contains(&"open-notification-settings"));
            assert!(ids.contains(&"open-voice-settings"));
        });
        let mut tx = rune::Tx::default();
        commands::execute(&mut without_remote, "open-remote", &mut tx);
        assert!(!settings::has_window(&without_remote));

        let with_remote = attest_with(r#"["remote-control"]"#);
        strings::with_locale("en", || {
            let remote = commands::collect(&with_remote)
                .into_iter()
                .find(|c| c.id == "open-remote");
            assert!(remote.is_some_and(|item| !item.disabled));
        });
    }
}

#[test]
fn settings_navigation_requires_explicit_activation_and_opens_real_targets() {
    // 1. Typing highlights the top match in AT without opening Preferences until Enter;
    //    unmatched non-empty input keeps activeDescendant cleared and Enter inert.
    let mut rt = runtime(workspace_state(1));
    send_key(&mut rt, Key::Command('p'), primary_mods(true));
    assert!(is_open(&rt.state));
    rt.paste("\u{0301}");
    settle(&mut rt);
    assert_eq!(search_active_descendant(&rt), None);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(is_open(&rt.state));
    assert!(!settings::has_window(&rt.state));

    rt.update(|s, _| s.command_palette.query_for_test("remote access"));
    settle(&mut rt);
    assert_eq!(
        search_active_descendant(&rt).as_deref(),
        Some(item_key("open-remote").as_str())
    );
    assert!(!settings::has_window(&rt.state));
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(!is_open(&rt.state));
    assert!(settings::has_window(&rt.state));
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    assert_eq!(settings::preferences_requested(&rt.state), Some("remote"));

    // 2. Notification Settings opens Notifications via Enter.
    let mut rt_notif = runtime(workspace_state(1));
    send_key(&mut rt_notif, Key::Command('p'), primary_mods(true));
    rt_notif.paste("notification settings");
    settle(&mut rt_notif);
    assert_eq!(
        search_active_descendant(&rt_notif).as_deref(),
        Some(item_key("open-notification-settings").as_str())
    );
    send_key(&mut rt_notif, Key::Enter, Mods::default());
    assert!(!is_open(&rt_notif.state));
    assert!(settings::has_window(&rt_notif.state));
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    assert_eq!(
        settings::preferences_requested(&rt_notif.state),
        Some("notifications")
    );

    // 3. Voice settings opens Voice via Enter.
    let mut rt_voice = runtime(workspace_state(1));
    send_key(&mut rt_voice, Key::Command('p'), primary_mods(true));
    rt_voice.paste("voice settings");
    settle(&mut rt_voice);
    assert_eq!(
        search_active_descendant(&rt_voice).as_deref(),
        Some(item_key("open-voice-settings").as_str())
    );
    send_key(&mut rt_voice, Key::Enter, Mods::default());
    assert!(!is_open(&rt_voice.state));
    assert!(settings::has_window(&rt_voice.state));
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    assert_eq!(
        settings::preferences_requested(&rt_voice.state),
        Some("voice")
    );

    // 4. Providers opens Preferences via explicit pointer click.
    let mut rt_providers = runtime(workspace_state(1));
    send_key(&mut rt_providers, Key::Command('p'), primary_mods(true));
    rt_providers.paste("providers");
    settle(&mut rt_providers);
    assert_eq!(
        strings::with_locale("en", || visible_commands(&rt_providers.state))
            .first()
            .map(|c| c.id),
        Some("open-providers")
    );
    assert!(!settings::has_window(&rt_providers.state));
    click(&mut rt_providers, &item_key("open-providers"));
    assert!(!is_open(&rt_providers.state));
    assert!(settings::has_window(&rt_providers.state));

    // 5. Effective custom shortcuts on existing settings commands update live.
    let mut rt_shortcut = runtime(workspace_state(1));
    settings::fixture_shortcuts(
        &rt_shortcut.state,
        json!({ "open-about": [{ "key": "F7" }] }),
    );
    let about = strings::with_locale("en", || {
        commands::collect(&rt_shortcut.state)
            .into_iter()
            .find(|c| c.id == "open-about")
            .unwrap()
    });
    assert_eq!(about.shortcut(&rt_shortcut.state).as_deref(), Some("F7"));
}
