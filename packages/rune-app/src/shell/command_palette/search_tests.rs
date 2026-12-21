use super::{
    commands, is_open, item_key,
    search::{
        self, FieldRole, MAX_FIELD_BYTES, MAX_QUERY_BYTES, MAX_QUERY_CHARS, MAX_QUERY_TOKENS,
        MAX_RAW_QUERY_BYTES,
    },
    targets::{Group, PaletteEntry, visible_entries, visible_entries_for_query},
    tests::{
        click, primary_mods, runtime, search_active_descendant, send_key, settle, workspace_state,
    },
};
use crate::{Screen, backend::Backend, init, settings, strings};
use rune::{Key, Mods};
use rune_theme_codenomad::catalogue::SUPPORTED_LOCALES;
use serde_json::json;
use std::collections::HashSet;

fn assert_groups_contiguous(items: &[PaletteEntry]) {
    let mut seen = Vec::new();
    let mut current = None;
    for item in items {
        if current != Some(item.group) {
            assert!(
                !seen.contains(&item.group),
                "group {:?} repeated across non-contiguous groups",
                item.group
            );
            seen.push(item.group);
            current = Some(item.group);
        }
    }
}

#[test]
fn search_preserves_empty_order_groups_without_duplicates_and_ranks_unicode_and_bounds() {
    let s = workspace_state(1);

    let empty_ids: Vec<&str> = strings::with_locale("en", || {
        let items = visible_entries_for_query(&s, "");
        assert_groups_contiguous(&items);
        items.into_iter().filter_map(|c| c.command_id()).collect()
    });
    let space_ids: Vec<&str> = strings::with_locale("en", || {
        visible_entries_for_query(&s, "   \t  ")
            .into_iter()
            .filter_map(|c| c.command_id())
            .collect()
    });
    assert_eq!(empty_ids, space_ids);

    let ranked = |locale: &'static str, query: &str| -> Vec<&'static str> {
        strings::with_locale(locale, || {
            let items = visible_entries_for_query(&s, query);
            assert_groups_contiguous(&items);
            items.into_iter().filter_map(|c| c.command_id()).collect()
        })
    };

    // Exact label beats prefix, word-prefix, and context matches; groups stay contiguous.
    let settings_items = strings::with_locale("en", || visible_entries_for_query(&s, "settings"));
    assert_groups_contiguous(&settings_items);
    assert_eq!(
        settings_items.first().and_then(PaletteEntry::command_id),
        Some("open-settings")
    );
    assert_eq!(
        settings_items.first().map(|c| c.group),
        Some(Group::Command(commands::Category::System))
    );
    assert!(
        settings_items
            .iter()
            .any(|c| c.group == Group::Command(commands::Category::Instance)),
        "expected cross-category matches to verify non-repeating group headers"
    );
    assert_eq!(ranked("en", "set").first().copied(), Some("open-settings"));
    assert!(ranked("en", "new").len() >= 3);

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

    // Unicode folding via Rune Kit Fold across Latin, Cyrillic, Turkic, Hebrew, Nepali, Japanese.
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
    assert_eq!(
        ranked("fr", "stats parametres").first().copied(),
        Some("settings-stats")
    );
    assert_eq!(
        ranked("fr", "paramètres stats").first().copied(),
        Some("settings-stats")
    );
    assert!(ranked("fr", "apercu").contains(&"open-sidecars"));
    assert!(ranked("es", "sesion").contains(&"new-session"));
    assert_eq!(
        ranked("ru", "удалённый").first().copied(),
        Some("open-remote")
    );
    assert_eq!(
        ranked("ru", "удаленный").first().copied(),
        Some("open-remote")
    );
    assert!(ranked("tr", "onizleme").contains(&"open-sidecars"));
    assert!(ranked("tr", "bildirim").contains(&"open-notification-settings"));
    assert!(ranked("tr", "BİLDİRİM").contains(&"open-notification-settings"));
    assert_eq!(
        ranked("he", "הגדרות").first().copied(),
        Some("open-settings")
    );
    assert_eq!(
        ranked("he", "גישה מרוחקת").first().copied(),
        Some("open-remote")
    );
    assert_eq!(
        ranked("he", "ספקים").first().copied(),
        Some("open-providers")
    );
    assert_eq!(
        ranked("ne", "सेटिङहरू").first().copied(),
        Some("open-settings")
    );
    assert_eq!(
        ranked("ne", "रिमोट पहुँच").first().copied(),
        Some("open-remote")
    );
    assert_eq!(
        ranked("ne", "प्रदायकहरू").first().copied(),
        Some("open-providers")
    );
    assert_eq!(ranked("ja", "設定").first().copied(), Some("open-settings"));
    assert_eq!(
        ranked("ja", "リモートアクセス").first().copied(),
        Some("open-remote")
    );
    assert_eq!(
        ranked("ja", "プロバイダー").first().copied(),
        Some("open-providers")
    );
    assert_eq!(
        ranked("ja", "ａｐｉ").first().copied(),
        Some("open-providers")
    );

    // Descriptions do not produce noisy fuzzy subsequence matches.
    assert_eq!(ranked("en", "clear input"), vec!["clear-input"]);

    // Non-empty unmatched queries and oversized pastes (including raw spaces) stay empty.
    assert!(ranked("en", "\u{0301}").is_empty());
    assert!(ranked("en", &" ".repeat(MAX_RAW_QUERY_BYTES + 1)).is_empty());
    assert!(ranked("en", &"\u{0301}".repeat(MAX_QUERY_BYTES + 1)).is_empty());
    assert!(ranked("en", &"a".repeat(MAX_QUERY_CHARS + 1)).is_empty());
    assert!(ranked("en", &vec!["a"; MAX_QUERY_TOKENS + 1].join(" ")).is_empty());
}

#[test]
fn search_engine_handles_phrase_scores_multibyte_bounds_ties_and_loaded_sessions() {
    // Negative subsequence score on the full phrase never penalizes forward order vs reversed.
    let long_mid = format!("alpha {} beta", "x".repeat(80));
    let single = [long_mid.as_str()];
    let forward = search::rank_scored("en", "alpha beta", &single, |q, scratch, text| {
        q.score_fields(&[(FieldRole::Primary, text)], scratch)
    })
    .unwrap();
    let reversed = search::rank_scored("en", "beta alpha", &single, |q, scratch, text| {
        q.score_fields(&[(FieldRole::Primary, text)], scratch)
    })
    .unwrap();
    assert_eq!(forward.len(), 1);
    assert_eq!(reversed.len(), 1);
    assert!(forward[0].1 >= reversed[0].1);

    // Multi-byte UTF-8 characters straddling MAX_FIELD_BYTES truncate cleanly without panicking.
    let multibyte_edge = format!("{}設定", "a".repeat(MAX_FIELD_BYTES - 1));
    let hebrew_long = "א".repeat(MAX_FIELD_BYTES);
    let edge_items = [multibyte_edge.as_str(), hebrew_long.as_str()];
    assert_eq!(
        search::rank_indices("ja", "aaaa", &edge_items, |q, scratch, text| {
            q.score_fields(&[(FieldRole::Alias, text)], scratch)
        }),
        vec![0]
    );
    assert_eq!(
        search::rank_indices("he", "אא", &edge_items, |q, scratch, text| {
            q.score_fields(&[(FieldRole::Alias, text)], scratch)
        }),
        vec![1]
    );

    // Stable tie-breaking and direct reuse on loaded session entries.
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

    // Contiguous label + exact context beats fuzzy primary subsequence in either token order,
    // and an exact context match is never shadowed by a fuzzy primary subsequence on the same item.
    let context_vs_fuzzy = [("Alpha status updates", "Other"), ("Stats report", "Alpha")];
    for query in ["stats alpha", "alpha stats"] {
        let ranked = search::rank_indices("en", query, &context_vs_fuzzy, |q, scratch, item| {
            q.score_fields(
                &[(FieldRole::Primary, item.0), (FieldRole::Context, item.1)],
                scratch,
            )
        });
        assert_eq!(ranked, vec![1, 0], "query `{query}`");
    }
    let same_title_context = [("Status updates", "Other"), ("Status updates", "Stats")];
    let ranked_ctx = search::rank_indices(
        "en",
        "updates stats",
        &same_title_context,
        |q, scratch, item| {
            q.score_fields(
                &[(FieldRole::Primary, item.0), (FieldRole::Context, item.1)],
                scratch,
            )
        },
    );
    assert_eq!(ranked_ctx, vec![1, 0]);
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
            let entries = visible_entries_for_query(&s, "");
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
                    assert_eq!(
                        entries
                            .iter()
                            .find(|entry| entry.command_id() == Some(id))
                            .and_then(|entry| entry.shortcut(&s)),
                        None
                    );
                }
            }
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn attested_workspace_state(server_id: &str, capabilities: &[&str]) -> crate::State {
    let http = crate::files::test_http::Http::attested(server_id, capabilities);
    let mut s = workspace_state(1);
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(http.backend.clone());
    }
    settings::fixture_backend(&mut s, http.backend);
    s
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
        let mut without_remote = attested_workspace_state("palette-cap", &["history-prefetch"]);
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

        let with_remote = attested_workspace_state("palette-cap", &["remote-control"]);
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

    // 2. A disabled exact match stays selected so Enter stays inert instead of running another row.
    let mut disabled_state = workspace_state(1);
    settings::fixture_backend(
        &mut disabled_state,
        Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
    );
    settings::fixture_transcript(&mut disabled_state, json!({}));
    settings::fixture_state(&mut disabled_state, json!({}));
    if let Screen::Chat { launcher: Some(l) } = &mut disabled_state.screen {
        l.creation_uncertain = true;
    }
    let mut rt_disabled = runtime(disabled_state);
    send_key(&mut rt_disabled, Key::Command('p'), primary_mods(true));
    assert!(is_open(&rt_disabled.state));
    rt_disabled.paste("new session");
    settle(&mut rt_disabled);
    let matches = strings::with_locale("en", || visible_entries(&rt_disabled.state));
    assert_eq!(
        matches.first().and_then(PaletteEntry::command_id),
        Some("new-session")
    );
    assert!(matches[0].disabled);
    assert!(
        matches
            .iter()
            .skip(1)
            .any(|c| c.command_id() == Some("auto-cleanup-blank-sessions") && !c.disabled),
        "expected a secondary enabled match to verify Enter does not jump to it"
    );
    assert_eq!(
        search_active_descendant(&rt_disabled).as_deref(),
        Some(item_key("new-session").as_str())
    );
    send_key(&mut rt_disabled, Key::Enter, Mods::default());
    assert!(is_open(&rt_disabled.state));
    assert!(
        strings::with_locale("en", || visible_entries(&rt_disabled.state))
            .iter()
            .any(|c| c.command_id() == Some("auto-cleanup-blank-sessions") && !c.disabled),
        "Enter on a disabled exact match must not trigger the secondary enabled command"
    );

    // 3. Notification Settings opens Notifications via Enter.
    let mut rt_notif = runtime(workspace_state(1));
    send_key(&mut rt_notif, Key::Command('p'), primary_mods(true));
    assert!(is_open(&rt_notif.state));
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

    // 4. Voice settings opens Voice via Enter.
    let mut rt_voice = runtime(workspace_state(1));
    send_key(&mut rt_voice, Key::Command('p'), primary_mods(true));
    assert!(is_open(&rt_voice.state));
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

    // 5. Providers opens Section::Providers via explicit pointer click.
    let mut rt_providers = runtime(workspace_state(1));
    send_key(&mut rt_providers, Key::Command('p'), primary_mods(true));
    assert!(is_open(&rt_providers.state));
    rt_providers.paste("providers");
    settle(&mut rt_providers);
    assert_eq!(
        strings::with_locale("en", || visible_entries(&rt_providers.state))
            .first()
            .and_then(PaletteEntry::command_id),
        Some("open-providers")
    );
    assert!(!settings::has_window(&rt_providers.state));
    click(&mut rt_providers, &item_key("open-providers"));
    assert!(!is_open(&rt_providers.state));
    assert!(settings::has_window(&rt_providers.state));
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    assert_eq!(
        settings::preferences_requested(&rt_providers.state),
        Some("providers")
    );

    // 6. Effective custom shortcuts on existing settings commands update live.
    let rt_shortcut = runtime(workspace_state(1));
    settings::fixture_shortcuts(
        &rt_shortcut.state,
        json!({ "open-about": [{ "key": "F7" }] }),
    );
    let about = strings::with_locale("en", || {
        visible_entries_for_query(&rt_shortcut.state, "")
            .into_iter()
            .find(|c| c.command_id() == Some("open-about"))
            .unwrap()
    });
    assert_eq!(about.shortcut(&rt_shortcut.state).as_deref(), Some("F7"));
}

#[cfg(not(target_arch = "wasm32"))]
fn attested_host_workspace_state(
    server_id: &str,
    capabilities: &[&str],
    allows_servers: bool,
) -> crate::State {
    let mut s = attested_workspace_state(server_id, capabilities);
    if let Some(l) = s.screen.launcher_mut() {
        l.server_id = Some(server_id.into());
        l.version_meta = allows_servers.then(crate::launcher::VersionMeta::fixture_local_servers);
    }
    settings::fixture_config_doc(&mut s, json!({ "settings": { "multiBackend": true } }));
    settings::fixture_state(&mut s, json!({}));
    s
}

#[test]
fn search_only_settings_sections_keep_empty_catalog_unchanged_and_localize_across_locales() {
    let mut s = workspace_state(1);
    let expected_ids: Vec<&str> = settings::PaletteSection::ALL
        .into_iter()
        .map(settings::PaletteSection::nav_key)
        .collect();
    assert_eq!(
        expected_ids,
        [
            "settings-conversation",
            "settings-hotkeys",
            "settings-servers",
            "settings-missions",
            "settings-stats",
            "settings-config-files",
            "settings-advanced",
        ]
    );
    let cold_ids = [
        "settings-conversation",
        "settings-hotkeys",
        "settings-missions",
        "settings-stats",
        "settings-advanced",
    ];

    // Explicit query parameter is authoritative, never s.command_palette.query.text.
    s.command_palette.query_for_test("stats");
    strings::with_locale("en", || {
        assert!(commands::collect_search_settings_sections(&s, "").is_empty());
        assert!(commands::collect_search_settings_sections(&s, "   \t  ").is_empty());
    });
    s.command_palette.query_for_test("");

    #[cfg(not(target_arch = "wasm32"))]
    let host_capable =
        attested_host_workspace_state("palette-host", &["service-usage", "config-files"], true);

    for locale in SUPPORTED_LOCALES {
        strings::with_locale(locale, || {
            let base = commands::collect(&s);
            let base_ids: HashSet<&str> = base.iter().map(|item| item.id).collect();
            for &id in &expected_ids {
                assert!(
                    !base_ids.contains(id),
                    "search-only `{id}` must stay out of empty catalog in locale {locale}"
                );
            }

            let unattested_ids: Vec<&str> = commands::collect_search_settings_sections(&s, "q")
                .into_iter()
                .map(|item| item.id)
                .collect();
            assert_eq!(unattested_ids, cold_ids);

            #[cfg(not(target_arch = "wasm32"))]
            {
                let host_base_ids: HashSet<&str> = commands::collect(&host_capable)
                    .into_iter()
                    .map(|item| item.id)
                    .collect();
                let sections = commands::collect_search_settings_sections(&host_capable, "q");
                let ids: Vec<&str> = sections.iter().map(|item| item.id).collect();
                assert_eq!(ids, expected_ids);

                let settings_title = strings::t("settings.title");
                let mut scratch = search::SearchScratch::default();
                for (item, section) in sections.iter().zip(settings::PaletteSection::ALL) {
                    assert!(!host_base_ids.contains(item.id));
                    assert_eq!(item.label.as_ref(), section.label());
                    assert!(
                        !item.label.is_empty()
                            && !item.label.starts_with("settings.")
                            && !item.label.starts_with("commands."),
                        "unlocalized label for `{}` in {locale}: {:?}",
                        item.id,
                        item.label
                    );
                    assert_eq!(item.context, Some(settings_title));
                    assert_eq!(item.category, commands::Category::System);
                    assert_eq!(item.shortcut_id, None);
                    assert!(!item.disabled);

                    let combined = format!("{settings_title} {}", section.label());
                    let search::QueryParse::Ready(prepared) =
                        search::PreparedQuery::parse(locale, &combined)
                    else {
                        panic!("expected ready query for `{combined}` in {locale}");
                    };
                    assert!(
                        item.rank(&prepared, &mut scratch).is_some(),
                        "`{}` must match `{combined}` in {locale}",
                        item.id
                    );
                }
            }
        });
    }
}

#[test]
fn search_only_settings_sections_respect_target_and_stats_guards_on_collect_and_execute() {
    let mut bare = init();
    let mut tx = rune::Tx::default();
    strings::with_locale("en", || {
        assert!(commands::collect_search_settings_sections(&bare, "stats").is_empty());
    });
    for section in settings::PaletteSection::ALL {
        commands::execute(&mut bare, section.nav_key(), &mut tx);
        assert!(
            !settings::has_window(&bare),
            "`{}` must stay inert without workspace or bound backend",
            section.nav_key()
        );
    }

    let expected_panes = [
        ("settings-conversation", "conversation"),
        ("settings-hotkeys", "hotkeys"),
        ("settings-missions", "missions"),
        ("settings-stats", "stats"),
        ("settings-advanced", "advanced"),
    ];
    for (id, pane) in expected_panes {
        let mut s = workspace_state(1);
        commands::execute(&mut s, id, &mut tx);
        assert!(settings::has_window(&s), "`{id}` should open Settings");
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        assert_eq!(settings::preferences_requested(&s), Some(pane));
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        let _ = pane;
        settings::close(&mut s);
    }

    let activate_section = |state, query: &str, id: &str, pane: &str, use_click: bool| {
        let mut rt = runtime(state);
        send_key(&mut rt, Key::Command('p'), primary_mods(true));
        assert!(is_open(&rt.state));
        rt.paste(query);
        settle(&mut rt);
        assert!(!settings::has_window(&rt.state));
        if use_click {
            click(&mut rt, &item_key(id));
        } else {
            assert_eq!(
                search_active_descendant(&rt).as_deref(),
                Some(item_key(id).as_str())
            );
            send_key(&mut rt, Key::Enter, Mods::default());
        }
        assert!(!is_open(&rt.state));
        assert!(settings::has_window(&rt.state));
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        assert_eq!(settings::preferences_requested(&rt.state), Some(pane));
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        let _ = pane;
        settings::close(&mut rt.state);
    };

    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut without_stats = attested_workspace_state("palette-stats", &["history-prefetch"]);
        strings::with_locale("en", || {
            let ids: Vec<&str> =
                commands::collect_search_settings_sections(&without_stats, "stats")
                    .into_iter()
                    .map(|c| c.id)
                    .collect();
            assert!(!ids.contains(&"settings-stats"));
            assert_eq!(
                ids,
                [
                    "settings-conversation",
                    "settings-hotkeys",
                    "settings-missions",
                    "settings-advanced",
                ]
            );
            assert!(
                !visible_entries_for_query(&without_stats, "stats")
                    .iter()
                    .any(|entry| entry.command_id() == Some("settings-stats"))
            );
        });
        commands::execute(&mut without_stats, "settings-stats", &mut tx);
        assert!(
            !settings::has_window(&without_stats),
            "unsupported Stats must stay inert on execute instead of opening General"
        );

        let mut with_stats = attested_workspace_state("palette-stats", &["service-usage"]);
        strings::with_locale("en", || {
            let ids: Vec<&str> = commands::collect_search_settings_sections(&with_stats, "stats")
                .into_iter()
                .map(|c| c.id)
                .collect();
            assert!(ids.contains(&"settings-stats"));
            assert!(
                visible_entries_for_query(&with_stats, "stats")
                    .iter()
                    .any(|entry| entry.command_id() == Some("settings-stats"))
            );
        });
        commands::execute(&mut with_stats, "settings-stats", &mut tx);
        assert!(settings::has_window(&with_stats));
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        assert_eq!(settings::preferences_requested(&with_stats), Some("stats"));
        settings::close(&mut with_stats);

        // Host-gated Servers and Config Files stay hidden and inert without established host
        // support, including when only a relayed saved server advertises them, and open cleanly
        // when attested on the real Preferences host.
        for id in ["settings-servers", "settings-config-files"] {
            let mut unattested = workspace_state(1);
            commands::execute(&mut unattested, id, &mut tx);
            assert!(!settings::has_window(&unattested));
        }

        let mut host_ready =
            attested_host_workspace_state("palette-host-ready", &["config-files"], true);
        strings::with_locale("en", || {
            let empty = visible_entries_for_query(&host_ready, "");
            for id in ["settings-servers", "settings-config-files"] {
                assert!(!empty.iter().any(|entry| entry.command_id() == Some(id)));
            }
            for (query, expected_id) in [
                ("settings servers", "settings-servers"),
                ("settings config files", "settings-config-files"),
            ] {
                let matches = visible_entries_for_query(&host_ready, query);
                assert_groups_contiguous(&matches);
                assert_eq!(
                    matches.first().and_then(PaletteEntry::command_id),
                    Some(expected_id)
                );
            }
        });
        activate_section(
            attested_host_workspace_state("palette-host-enter", &["config-files"], true),
            "settings servers",
            "settings-servers",
            "servers",
            false,
        );
        activate_section(
            attested_host_workspace_state("palette-host-click", &["config-files"], false),
            "settings config files",
            "settings-config-files",
            "config-files",
            true,
        );

        settings::fixture_config_doc(
            &mut host_ready,
            json!({ "settings": { "multiBackend": false } }),
        );
        strings::with_locale("en", || {
            let ids: Vec<&str> = commands::collect_search_settings_sections(&host_ready, "servers")
                .into_iter()
                .map(|c| c.id)
                .collect();
            assert!(!ids.contains(&"settings-servers") && ids.contains(&"settings-config-files"));
        });
        commands::execute(&mut host_ready, "settings-servers", &mut tx);
        assert!(!settings::has_window(&host_ready));

        // Relayed saved server with config-files + allows_servers must not unlock home host targets.
        let bare_home = crate::files::test_http::Http::attested("palette-home-bare", &[]);
        let profile = codenomad_client::settings::servers::RemoteServerProfile {
            id: "relayed-capable".into(),
            name: "Relayed".into(),
            base_url: "https://relayed.example/".into(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        let (bare_home, relayed_backend) = crate::platform::block_on(async move {
            let host = bare_home.backend.clone();
            let reply = tokio::spawn(async move {
                let body = br#"{"serverId":"relayed-srv","apiContract":1,"capabilities":["config-files"]}"#;
                let header = format!(
                    "HTTP/1.1 200 OK\r\nX-CodeNomad-Backend-Authority: {}\r\nContent-Length: {}\r\n\r\n",
                    "r".repeat(43),
                    body.len()
                );
                bare_home.accept().await.send(&header, body).await;
                bare_home
            });
            let remote = codenomad_client::settings::servers::admit_profile(&host, &profile)
                .await
                .unwrap();
            (reply.await.unwrap(), (profile, remote))
        });
        let mut relayed_only = workspace_state(1);
        settings::fixture_backend(&mut relayed_only, bare_home.backend.clone());
        settings::fixture_config_doc(
            &mut relayed_only,
            json!({ "settings": { "multiBackend": true } }),
        );
        settings::fixture_state(&mut relayed_only, json!({}));
        if let Some(l) = relayed_only.screen.launcher_mut() {
            l.connection = Some(bare_home.backend);
            l.server_id = Some("palette-home-bare".into());
            l.version_meta = None;
            crate::launcher::saved_server::activate(
                l,
                Some(crate::launcher::saved_server::Selection::fixture_connected(
                    relayed_backend.0,
                    relayed_backend.1,
                    "relayed-srv".into(),
                )),
            );
            l.version_meta = Some(crate::launcher::VersionMeta::fixture_local_servers());
        }
        strings::with_locale("en", || {
            let ids: Vec<&str> = commands::collect_search_settings_sections(&relayed_only, "s")
                .into_iter()
                .map(|c| c.id)
                .collect();
            assert!(!ids.contains(&"settings-servers") && !ids.contains(&"settings-config-files"));
        });
        for id in ["settings-servers", "settings-config-files"] {
            commands::execute(&mut relayed_only, id, &mut tx);
            assert!(!settings::has_window(&relayed_only));
        }
    }

    // End-to-end palette search: empty query omits search-only sections, non-empty search ranks
    // and activates them via Enter and pointer click.
    let s = workspace_state(1);
    strings::with_locale("en", || {
        let empty = visible_entries_for_query(&s, "");
        for section in settings::PaletteSection::ALL {
            assert!(
                !empty
                    .iter()
                    .any(|entry| entry.command_id() == Some(section.nav_key())),
                "empty palette must omit `{}`",
                section.nav_key()
            );
        }
        for (query, expected_id) in [
            ("settings chat", "settings-conversation"),
            ("keyboard shortcuts", "settings-hotkeys"),
            ("missions", "settings-missions"),
            ("settings stats", "settings-stats"),
            ("advanced", "settings-advanced"),
        ] {
            let matches = visible_entries_for_query(&s, query);
            assert_groups_contiguous(&matches);
            assert_eq!(
                matches.first().and_then(PaletteEntry::command_id),
                Some(expected_id),
                "query `{query}` should rank `{expected_id}` first"
            );
        }
    });

    for (query, id, pane, use_click) in [
        ("missions", "settings-missions", "missions", false),
        ("settings stats", "settings-stats", "stats", true),
    ] {
        activate_section(workspace_state(1), query, id, pane, use_click);
    }
}
