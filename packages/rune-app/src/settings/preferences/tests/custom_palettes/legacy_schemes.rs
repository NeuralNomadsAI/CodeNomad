use super::*;

#[test]
fn audit_prefs_preset_switch_preserves_the_active_custom_slot_over_legacy_colors() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let legacy = ColorSchemeColors::default_custom();
        let current = legacy.with(ColorField::AccentPrimary, "#12AB34").unwrap();
        let state = json!({
            "colorScheme": {"id":"custom", "appearance":"dark", "colors":legacy.to_json()},
            "appearancePreferences": {"mode":"dark", "dark":{"scheme":{
                "id":"custom", "appearance":"dark", "colors":current.to_json()
            }}},
            "colorSchemePresets":{"p":{"name":"Night","appearance":"dark","colors":legacy.to_json()}}
        });
        prefs.fixture_state(state.clone());
        assert_eq!(
            prefs.palette_slot(true).unwrap().colors,
            Some(current.clone())
        );
        let preset = prefs
            .palette_options(true)
            .into_iter()
            .find(|option| option.key == "preset:p")
            .unwrap();
        assert!(prefs.select_palette_option(&preset, false));
        let read = poll_next_request(&mut prefs, &listener).await;
        assert!(read.first.starts_with("GET "));
        read.reply(200, state).await;
        let write = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(write.body["customColorScheme"]["colors"], current.to_json());
    });
}

#[test]
fn legacy_auto_and_sibling_slot_are_preserved_when_saving_palette() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend = Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
            .await
            .unwrap();
        let mut prefs = Preferences {
            backend: Some(backend),
            ..Preferences::default()
        };
        prefs.config.snapshot = Some(json!({"settings": {"locale": "en"}}));
        // Legacy Auto profile with no appearancePreferences.mode and legacy dark Slate.
        let state_snapshot = json!({
            "colorScheme": { "id": "slate", "appearance": "dark" },
            "appearancePreferences": { "mode": "light" }
        });
        prefs.state.snapshot = Some(state_snapshot.clone());
        let colors = ColorSchemeColors::default_custom();
        assert!(
            prefs
                .save_palette_preset("Daylight", false, colors, None, true)
                .is_some()
        );
        let pre_get = poll_next_request(&mut prefs, &listener).await;
        assert!(pre_get.first.starts_with("GET "));
        pre_get.reply(200, state_snapshot).await;
        let req = poll_next_request(&mut prefs, &listener).await;
        assert!(req.first.starts_with("PATCH "));
        // Sibling dark slot materialized from legacy Slate so replacing colorScheme does not lose it.
        assert_eq!(
            req.body["appearancePreferences"]["dark"]["scheme"]["id"],
            "slate"
        );
        let body = req.body.clone();
        req.reply(200, body).await;
        wait_palette_save(&mut prefs).await;

        // Legacy Auto profile (no appearancePreferences.mode, colorScheme = "system") reads fresh
        // before synthesizing mode "system", and preserves a newer mode written by another window.
        prefs.state.snapshot = Some(json!({ "colorScheme": "system" }));
        assert!(prefs.save_palette_override("mist", true, ColorSchemeColors::default_custom()));
        let pre_get = poll_next_request(&mut prefs, &listener).await;
        assert!(pre_get.first.starts_with("GET "));
        pre_get.reply(200, json!({ "colorScheme": "system" })).await;
        let req = poll_next_request(&mut prefs, &listener).await;
        assert!(req.first.starts_with("PATCH "));
        assert_eq!(req.body["appearancePreferences"]["mode"], "system");
        let body = req.body.clone();
        req.reply(200, body).await;
        wait_palette_save(&mut prefs).await;

        // Legacy profile without mode: another window confirms "light" before SaveOverride sends ->
        // preflight GET sees "light" and PATCH never overwrites mode.
        prefs.state.snapshot = Some(json!({ "colorScheme": "system" }));
        assert!(prefs.save_palette_override("mist", true, ColorSchemeColors::default_custom()));
        let pre_get = poll_next_request(&mut prefs, &listener).await;
        assert!(pre_get.first.starts_with("GET "));
        pre_get
            .reply(
                200,
                json!({
                    "colorScheme": "system",
                    "appearancePreferences": { "mode": "light" }
                }),
            )
            .await;
        let req = poll_next_request(&mut prefs, &listener).await;
        assert!(req.first.starts_with("PATCH "));
        assert!(
            req.body["appearancePreferences"]["mode"].is_null(),
            "SaveOverride must not overwrite a mode confirmed in another window: {}",
            req.body
        );
        let mut body = req.body.clone();
        body["appearancePreferences"]["mode"] = json!("light");
        req.reply(200, body).await;
        wait_palette_save(&mut prefs).await;

        // Explicit Choice::Mode in the same batch wins over legacy light colorScheme migration.
        let legacy_light = json!({ "colorScheme": { "id": "porcelain", "appearance": "light" } });
        prefs.state.snapshot = Some(legacy_light.clone());
        assert!(prefs.save_palette_override("mist", true, ColorSchemeColors::default_custom()));
        prefs.set_mode("dark");
        let pre_get = poll_next_request(&mut prefs, &listener).await;
        assert!(pre_get.first.starts_with("GET "));
        pre_get.reply(200, legacy_light).await;
        let req = poll_next_request(&mut prefs, &listener).await;
        assert!(req.first.starts_with("PATCH "));
        assert_eq!(req.body["appearancePreferences"]["mode"], "dark");
        let body = req.body.clone();
        req.reply(200, body).await;
    });
}

#[test]
fn legacy_system_light_scheme_infers_light_appearance_from_surface_luminance() {
    let mut prefs = Preferences::default();
    prefs.fixture();
    let light_colors = built_in()
        .iter()
        .find(|p| p.id == "porcelain")
        .unwrap()
        .colors();
    prefs.state.snapshot = Some(json!({
        "colorScheme": {
            "id": "system",
            "colors": light_colors.to_json()
        }
    }));
    assert_eq!(prefs.mode(), "light");
    let light_slot = prefs.palette_slot(false).unwrap();
    assert_eq!(light_slot.builtin_id, Some("custom"));
    assert_eq!(light_slot.colors.as_ref(), Some(&light_colors));
}

#[test]
fn legacy_inline_custom_scheme_is_materialized_and_edit_never_resurrects_deleted_preset() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let legacy_colors = ColorSchemeColors::default_custom()
            .with(ColorField::AccentPrimary, "#12AB34")
            .unwrap();
        let preset_colors = ColorSchemeColors::default_custom()
            .with(ColorField::AccentPrimary, "#FF6600")
            .unwrap();
        let initial_state = json!({
            "colorScheme": {
                "id": "custom",
                "appearance": "dark",
                "colors": legacy_colors.to_json()
            },
            "appearancePreferences": { "mode": "dark" },
            "colorSchemePresets": {
                "p1": { "name": "Amber", "appearance": "dark", "colors": preset_colors.to_json() }
            }
        });
        prefs.state.snapshot = Some(initial_state.clone());
        let options = prefs.palette_options(true);
        let preset_opt = options
            .iter()
            .find(|opt| opt.preset_id.as_deref() == Some("p1"))
            .unwrap()
            .clone();
        assert!(prefs.select_palette_option(&preset_opt, false));
        let pre_select_get = poll_next_request(&mut prefs, &listener).await;
        assert!(pre_select_get.first.starts_with("GET "));
        pre_select_get.reply(200, initial_state).await;
        let patch = poll_next_request(&mut prefs, &listener).await;
        assert!(patch.first.starts_with("PATCH "));
        assert_eq!(
            patch.body["customColorScheme"]["colors"]["accentPrimary"], "#12AB34",
            "selecting a preset must materialize legacy inline customColorScheme: {}",
            patch.body
        );
        let custom_scheme = patch.body["customColorScheme"].clone();
        patch
            .reply(
                200,
                json!({
                    "appearancePreferences": {
                        "mode": "dark",
                        "dark": {
                            "scheme": { "id": "custom", "appearance": "dark", "colors": preset_colors.to_json() },
                            "presetId": "p1"
                        }
                    },
                    "activeColorSchemePresetId": "p1",
                    "customColorScheme": custom_scheme,
                    "colorSchemePresets": {
                        "p1": { "name": "Amber", "appearance": "dark", "colors": preset_colors.to_json() }
                    }
                }),
            )
            .await;
        wait_palette_save(&mut prefs).await;
        assert!(!prefs.palette_save_failed());

        // Editing p1 when another window already deleted it must fail cleanly without resurrecting.
        assert!(
            prefs
                .save_palette_preset(
                    "Amber",
                    true,
                    preset_colors.clone(),
                    Some("p1".into()),
                    false
                )
                .is_some()
        );
        let pre_edit_get = poll_next_request(&mut prefs, &listener).await;
        assert!(pre_edit_get.first.starts_with("GET "));
        pre_edit_get
            .reply(
                200,
                json!({
                    "appearancePreferences": { "mode": "dark" },
                    "colorSchemePresets": {}
                }),
            )
            .await;
        wait_palette_save(&mut prefs).await;
        assert!(prefs.palette_save_failed());

        // A failed pre-write GET must settle palette_saving = false instead of wedging navigation.
        assert!(
            prefs
                .save_palette_preset("Fresh", true, preset_colors, None, true)
                .is_some()
        );
        let failed_get = poll_next_request(&mut prefs, &listener).await;
        assert!(failed_get.first.starts_with("GET "));
        failed_get.reply(503, json!({"error": "unavailable"})).await;
        wait_palette_save(&mut prefs).await;
        assert!(prefs.palette_save_failed());
    });
}
