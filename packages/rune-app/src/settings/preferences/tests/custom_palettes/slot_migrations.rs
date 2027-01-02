use super::*;

#[test]
fn switching_from_slot_only_custom_builtin_migrates_override_and_deleted_preset_select_rejects() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let mist = built_in().iter().find(|p| p.id == "mist").unwrap();
        let slate = built_in().iter().find(|p| p.id == "slate").unwrap();
        let custom_mist = mist
            .colors()
            .with(ColorField::AccentPrimary, "#AA22CC")
            .unwrap();
        // Slot-only custom Mist without colorSchemeOverrides["mist"].
        let slot_only_snapshot = json!({
            "appearancePreferences": {
                "mode": "dark",
                "dark": {
                    "scheme": {
                        "id": "mist",
                        "appearance": "dark",
                        "colors": custom_mist.to_json()
                    },
                    "presetId": null
                }
            },
            "colorSchemePresets": {
                "p1": { "name": "Temp", "appearance": "dark", "colors": custom_mist.to_json() }
            }
        });
        prefs.state.snapshot = Some(slot_only_snapshot.clone());
        prefs.set_palette(slate);
        let pre_migrate_get = poll_next_request(&mut prefs, &listener).await;
        assert!(pre_migrate_get.first.starts_with("GET "));
        pre_migrate_get.reply(200, slot_only_snapshot).await;
        let patch = poll_next_request(&mut prefs, &listener).await;
        assert!(patch.first.starts_with("PATCH "));
        assert_eq!(
            patch.body["colorSchemeOverrides"]["mist"]["accentPrimary"], "#AA22CC",
            "switching away from slot-only custom built-in must migrate override: {}",
            patch.body
        );
        let migrated_override = patch.body["colorSchemeOverrides"].clone();
        patch
            .reply(
                200,
                json!({
                    "appearancePreferences": {
                        "mode": "dark",
                        "dark": { "scheme": { "id": "slate", "appearance": "dark", "colors": null }, "presetId": null }
                    },
                    "colorSchemeOverrides": migrated_override,
                    "colorSchemePresets": {
                        "p1": { "name": "Temp", "appearance": "dark", "colors": custom_mist.to_json() }
                    }
                }),
            )
            .await;
        wait_palette_save(&mut prefs).await;
        assert!(prefs.has_saved_override("mist"));

        // Selecting a preset deleted on server rejects cleanly after fresh GET without PATCHing.
        let p1 = prefs
            .palette_options(true)
            .into_iter()
            .find(|o| o.preset_id.as_deref() == Some("p1"))
            .unwrap();
        assert!(prefs.select_palette_option(&p1, false));
        let pre_get = poll_next_request(&mut prefs, &listener).await;
        assert!(pre_get.first.starts_with("GET "));
        pre_get
            .reply(
                200,
                json!({
                    "appearancePreferences": {
                        "mode": "dark",
                        "dark": { "scheme": { "id": "slate", "appearance": "dark", "colors": null }, "presetId": null }
                    },
                    "colorSchemeOverrides": migrated_override,
                    "colorSchemePresets": {}
                }),
            )
            .await;
        wait_palette_save(&mut prefs).await;
        assert!(prefs.palette_save_failed());
    });
}

#[test]
fn builtin_selection_skips_stale_override_colors_and_migrates_legacy_config_override() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let mist = built_in().iter().find(|p| p.id == "mist").unwrap();
        let edited_mist = mist
            .colors()
            .with(ColorField::AccentPrimary, "#FF3366")
            .unwrap();

        // Local snapshot still lists an override on Mist while another window resets it.
        // Selecting Mist must send colors: null so the reset override is never resurrected.
        prefs.state.snapshot = Some(json!({
            "appearancePreferences": {
                "mode": "dark",
                "dark": { "scheme": { "id": "slate", "appearance": "dark", "colors": null }, "presetId": null }
            },
            "colorSchemeOverrides": { "mist": edited_mist.to_json() }
        }));
        let mist_option = prefs
            .palette_options(true)
            .into_iter()
            .find(|o| o.key == "builtin:mist")
            .unwrap();
        assert!(prefs.select_palette_option(&mist_option, false));
        let patch = poll_next_request(&mut prefs, &listener).await;
        assert!(patch.first.starts_with("PATCH "));
        assert_eq!(
            patch.body["appearancePreferences"]["dark"]["scheme"]["id"],
            "mist"
        );
        assert!(
            patch.body["appearancePreferences"]["dark"]["scheme"]["colors"].is_null(),
            "selecting a built-in must not embed stale override colors: {}",
            patch.body
        );
        patch
            .reply(
                200,
                json!({
                    "appearancePreferences": {
                        "mode": "dark",
                        "dark": { "scheme": { "id": "mist", "appearance": "dark", "colors": null }, "presetId": null }
                    },
                    "colorSchemeOverrides": {}
                }),
            )
            .await;
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while prefs.state.requested(Choice::Palette(true)).is_some() {
            prefs.poll();
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(prefs.palette_slot(true).unwrap().colors.is_none());

        // Legacy override stored only in config/ui migrates into colorSchemeOverrides even on
        // a clean built-in switch.
        prefs.config.snapshot = Some(json!({
            "settings": { "locale": "en", "highContrast": "system" },
            "colorScheme": {
                "id": "mist",
                "appearance": "dark",
                "colors": edited_mist.to_json()
            }
        }));
        let legacy_state = json!({ "appearancePreferences": { "mode": "dark" } });
        prefs.state.snapshot = Some(legacy_state.clone());
        let slate_option = prefs
            .palette_options(true)
            .into_iter()
            .find(|o| o.key == "builtin:slate")
            .unwrap();
        assert!(prefs.select_palette_option(&slate_option, false));
        let pre_migrate_get = poll_next_request(&mut prefs, &listener).await;
        assert!(pre_migrate_get.first.starts_with("GET "));
        pre_migrate_get.reply(200, legacy_state).await;
        let migrate_patch = poll_next_request(&mut prefs, &listener).await;
        assert!(migrate_patch.first.starts_with("PATCH "));
        assert_eq!(
            migrate_patch.body["colorSchemeOverrides"]["mist"]["accentPrimary"], "#FF3366",
            "legacy config/ui built-in override must migrate on switch: {}",
            migrate_patch.body
        );
        assert_eq!(
            migrate_patch.body["appearancePreferences"]["dark"]["scheme"]["id"],
            "slate"
        );
        migrate_patch
            .reply(
                200,
                json!({
                    "appearancePreferences": {
                        "mode": "dark",
                        "dark": { "scheme": { "id": "slate", "appearance": "dark", "colors": null }, "presetId": null }
                    },
                    "colorSchemeOverrides": { "mist": edited_mist.to_json() }
                }),
            )
            .await;
        wait_palette_save(&mut prefs).await;
        assert!(prefs.has_saved_override("mist"));

        // Switching away from a slot-only non-default custom scheme (no customColorScheme)
        // reads fresh and preserves its colors into customColorScheme so "Saved custom" does not vanish.
        let saved_custom = ColorSchemeColors::default_custom()
            .with(ColorField::AccentPrimary, "#22CCAA")
            .unwrap();
        prefs.config.snapshot = Some(json!({
            "settings": { "locale": "en", "highContrast": "system" }
        }));
        let slot_custom_state = json!({
            "appearancePreferences": {
                "mode": "dark",
                "dark": {
                    "scheme": {
                        "id": "custom",
                        "appearance": "dark",
                        "colors": saved_custom.to_json()
                    },
                    "presetId": null
                }
            }
        });
        prefs.state.snapshot = Some(slot_custom_state.clone());
        let mist_option = prefs
            .palette_options(true)
            .into_iter()
            .find(|o| o.key == "builtin:mist")
            .unwrap();
        assert!(prefs.select_palette_option(&mist_option, false));
        let pre_custom_get = poll_next_request(&mut prefs, &listener).await;
        assert!(pre_custom_get.first.starts_with("GET "));
        pre_custom_get.reply(200, slot_custom_state).await;
        let custom_migrate_patch = poll_next_request(&mut prefs, &listener).await;
        assert!(custom_migrate_patch.first.starts_with("PATCH "));
        assert_eq!(
            custom_migrate_patch.body["customColorScheme"]["colors"]["accentPrimary"], "#22CCAA",
            "switching away from slot-only custom must preserve colors into customColorScheme: {}",
            custom_migrate_patch.body
        );
        let migrated_custom = custom_migrate_patch.body["customColorScheme"].clone();
        custom_migrate_patch
            .reply(
                200,
                json!({
                    "appearancePreferences": {
                        "mode": "dark",
                        "dark": { "scheme": { "id": "mist", "appearance": "dark", "colors": null }, "presetId": null }
                    },
                    "customColorScheme": migrated_custom
                }),
            )
            .await;
        wait_palette_save(&mut prefs).await;
        let custom_opt = prefs
            .palette_options(true)
            .into_iter()
            .find(|o| o.key == "builtin:custom")
            .expect("Saved custom must remain in options after switching to a built-in");
        assert_eq!(custom_opt.colors.get(ColorField::AccentPrimary), "#22CCAA");

        // Slot-only built-in switch reads fresh and skips migrating stale slot colors when
        // another window already saved a newer colorSchemeOverrides["mist"].
        let newer_mist = mist
            .colors()
            .with(ColorField::AccentPrimary, "#00EE77")
            .unwrap();
        prefs.state.snapshot = Some(json!({
            "appearancePreferences": {
                "mode": "dark",
                "dark": {
                    "scheme": {
                        "id": "mist",
                        "appearance": "dark",
                        "colors": edited_mist.to_json()
                    },
                    "presetId": null
                }
            }
        }));
        assert!(prefs.select_palette_option(&slate_option, false));
        let pre_get = poll_next_request(&mut prefs, &listener).await;
        assert!(pre_get.first.starts_with("GET "));
        pre_get
            .reply(
                200,
                json!({
                    "appearancePreferences": {
                        "mode": "dark",
                        "dark": {
                            "scheme": {
                                "id": "mist",
                                "appearance": "dark",
                                "colors": edited_mist.to_json()
                            },
                            "presetId": null
                        }
                    },
                    "colorSchemeOverrides": { "mist": newer_mist.to_json() }
                }),
            )
            .await;
        let switch_patch = poll_next_request(&mut prefs, &listener).await;
        assert!(switch_patch.first.starts_with("PATCH "));
        assert!(
            switch_patch.body["colorSchemeOverrides"].is_null(),
            "slot-only switch must not overwrite a newer override seen in preflight GET: {}",
            switch_patch.body
        );
        switch_patch
            .reply(
                200,
                json!({
                    "appearancePreferences": {
                        "mode": "dark",
                        "dark": { "scheme": { "id": "slate", "appearance": "dark", "colors": null }, "presetId": null }
                    },
                    "colorSchemeOverrides": { "mist": newer_mist.to_json() }
                }),
            )
            .await;
        wait_palette_save(&mut prefs).await;
        assert!(!prefs.palette_save_failed());
    });
}
