use super::*;

#[test]
fn contrast_applies_immediately_and_reconciles_an_unconfirmed_write() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        assert_eq!(prefs.contrast(), "auto");
        prefs.set_contrast("on");
        assert_eq!(prefs.contrast(), "on");
        prefs.poll();
        let write = request(&listener).await;
        assert_eq!(write.first, "PATCH /api/storage/config/ui HTTP/1.1");
        assert_eq!(write.body, json!({"settings":{"highContrast":"on"}}));
        write.reply(503, json!({})).await;
        let read = request(&listener).await;
        assert!(
            read.first
                .starts_with("GET /api/storage/config/ui?authoritative=1 ")
        );
        read.reply(
            200,
            json!({"settings":{"locale":"en","highContrast":"off"}}),
        )
        .await;
        wait_until(|| prefs.poll()).await;
        assert_eq!(prefs.contrast(), "off");
        assert_eq!(
            prefs.error(),
            Some("settings.appearance.contrast.saveError")
        );
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
    });
}

#[test]
fn settings_mode_patch_leaves_defaults_and_legacy_slots_alone() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        prefs.config = Document::default();
        prefs.state = Document::default();
        prefs.state.snapshot = Some(json!({}));
        assert!(!prefs.palette_ready());
        prefs.set_mode("light");
        assert_eq!(
            prefs.state.requested(Choice::Mode),
            Some("light"),
            "state-only mode can save"
        );
        prefs.state = Document::default();
        prefs.state.snapshot = Some(json!({}));
        prefs.config.invalidate();
        prefs.poll();
        request(&listener).await.reply(503, json!({})).await;
        wait_until(|| {
            prefs.poll();
            prefs.config.read_failed()
        })
        .await;
        assert!(
            prefs.palette_ready(),
            "unreadable configuration does not disable appearance"
        );
        assert!(!prefs.locale_ready());
        prefs.config.snapshot = Some(json!({"theme":"dark","settings":{"locale":"de-DE"}}));
        assert_eq!(prefs.locale(), Some("de"));
        assert_eq!(prefs.palette(true).map(|p| p.id), Some("classic"));
        prefs.set_mode("light");
        assert_eq!(prefs.state.requested(Choice::Mode), Some("light"));
        prefs.state.snapshot = Some(
            json!({"appearancePreferences":{"mode":"light","dark":{"scheme":{"id":"basalt"}}}}),
        );
        assert_eq!(prefs.mode(), "light");
        assert_eq!(
            prefs.palette(true).map(|p| p.id),
            Some("basalt"),
            "concurrent explicit palette takes precedence"
        );
        prefs.config.snapshot = Some(json!({}));
        prefs.state.snapshot = Some(json!({"appearancePreferences":{"mode":"dark"}}));
        assert_eq!(prefs.palette(true).map(|p| p.id), Some("mist"));
    });
}

#[test]
fn settings_palette_changes_remain_available_and_coalesce_during_an_in_flight_write() {
    platform::block_on(async {
        let mut prefs = Preferences {
            backend: Some(Backend::connect("http://127.0.0.1:9/", "").await.unwrap()),
            ..Preferences::default()
        };
        prefs.fixture();
        let select = |prefs: &mut Preferences, id| {
            prefs.set_palette(built_in().iter().find(|palette| palette.id == id).unwrap());
        };
        select(&mut prefs, "slate");
        assert!(prefs.poll());
        select(&mut prefs, "fjord");
        select(&mut prefs, "basalt");
        assert_eq!(prefs.palette_display(true).map(|p| p.id), Some("basalt"));
        assert_eq!(prefs.palette(true).map(|p| p.id), Some("classic"));
        assert_eq!(prefs.state.requested(Choice::Palette(true)), Some("basalt"));
    });
}

#[test]
fn settings_mode_write_fences_palette_until_the_new_color_slot_is_known() {
    platform::block_on(async {
        let mut prefs = Preferences {
            backend: Some(Backend::connect("http://127.0.0.1:9/", "").await.unwrap()),
            ..Preferences::default()
        };
        prefs.fixture();
        let linen = built_in()
            .iter()
            .find(|palette| palette.id == "linen")
            .unwrap();
        prefs.set_mode("dark");
        assert!(!prefs.palette_ready());
        prefs.set_palette(linen);
        assert_eq!(prefs.state.requested(Choice::Mode), Some("dark"));
        assert_eq!(prefs.state.requested(Choice::Palette(false)), None);
        assert!(prefs.poll());
        prefs.set_palette(linen);
        assert_eq!(prefs.state.requested(Choice::Palette(false)), None);
    });
}

#[test]
fn first_paint_waits_for_both_appearance_owners() {
    platform::block_on(async {
        let (listener, mut fixture) = fixture().await;
        let mut root = crate::init();
        let (_events, incoming) = bounded(4);
        root.incoming = Some(incoming);
        let mut rt = rune::Runtime::new(
            root,
            crate::view,
            (1100.0, 760.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        assert!(
            rt.find("open-preferences").is_none(),
            "no themed shell before direct startup connects"
        );
        rt.update(|s, tx| {
            super::super::super::connected(s, &fixture.backend.take().unwrap());
            super::super::super::poll(s, tx);
        });
        let first = request(&listener).await;
        let second = request(&listener).await;
        let (config, state) = if first.first.contains("/config/") {
            (first, second)
        } else {
            (second, first)
        };
        config
            .reply(200, json!({"settings":{"locale":"en","highContrast":"on"}}))
            .await;
        wait_until(|| {
            rt.update(|s, tx| {
                super::super::super::poll(s, tx);
            });
            rt.state
                .settings
                .shared
                .borrow()
                .saved(Owner::Config)
                .is_some()
        })
        .await;
        rt.frame(0.02);
        assert!(
            rt.find("open-preferences").is_none(),
            "config alone cannot choose the initial palette"
        );
        state
            .reply(
                200,
                json!({"appearancePreferences":{"mode":"dark","dark":{"scheme":{"id":"classic"}}}}),
            )
            .await;
        wait_until(|| {
            rt.update(|s, tx| {
                super::super::super::poll(s, tx);
            });
            rt.frame(0.02);
            rt.find("open-preferences").is_some()
        })
        .await;
        let prefs = rt.state.settings.shared.borrow();
        assert_eq!(prefs.contrast(), "on");
        assert_eq!(prefs.mode(), "dark");
        assert_eq!(prefs.palette(true).unwrap().id, "classic");
    });
}

#[test]
fn failed_contrast_write_cannot_mask_the_next_gesture_even_after_reselecting() {
    platform::block_on(async {
        for reselect in [false, true] {
            let (listener, mut prefs) = fixture().await;
            prefs.set_contrast("on");
            prefs.poll();
            let old = request(&listener).await;
            assert_eq!(old.body["settings"]["highContrast"], "on");
            prefs.set_contrast("off");
            if reselect {
                prefs.set_contrast("on");
            }
            let newest = if reselect { "on" } else { "off" };
            old.reply(503, json!({})).await;
            let readback = request(&listener).await;
            assert!(
                readback
                    .first
                    .starts_with("GET /api/storage/config/ui?authoritative=1 ")
            );
            readback
                .reply(
                    200,
                    json!({"settings":{"locale":"en","highContrast":"auto"}}),
                )
                .await;
            wait_until(|| prefs.poll()).await;
            assert_eq!(prefs.contrast(), newest);
            assert!(!prefs.contrast_failed());
            let new = request(&listener).await;
            assert_eq!(new.body["settings"]["highContrast"], newest);
            new.reply(
                200,
                json!({"settings":{"locale":"en","highContrast":newest}}),
            )
            .await;
            wait_until(|| prefs.poll()).await;
            assert_eq!(prefs.contrast(), newest);
            assert!(!prefs.contrast_failed());
        }
    });
}

#[test]
fn rune_theme_override_switches_effective_dark_in_memory_without_writing_preferences() {
    assert_eq!(parse_theme_override("light"), Some(false));
    assert_eq!(parse_theme_override("LIGHT"), Some(false));
    assert_eq!(parse_theme_override("  Light  "), Some(false));
    assert_eq!(parse_theme_override("dark"), Some(true));
    assert_eq!(parse_theme_override("DARK"), Some(true));
    assert_eq!(parse_theme_override("  Dark\n"), Some(true));
    assert_eq!(parse_theme_override(""), None);
    assert_eq!(parse_theme_override("system"), None);
    assert_eq!(parse_theme_override("auto"), None);
    assert_eq!(parse_theme_override("sepia"), None);

    let mut prefs = Preferences::default();
    prefs.state.snapshot = Some(json!({"appearancePreferences": {"mode": "dark"}}));
    assert_eq!(prefs.mode(), "dark");
    assert!(prefs.dark_with_override(false, None));
    assert!(
        !prefs.dark_with_override(true, parse_theme_override("light")),
        "RUNE_THEME_OVERRIDE=light must resolve light even when saved mode and OS are dark"
    );
    assert!(
        prefs.dark_with_override(false, parse_theme_override("DARK")),
        "RUNE_THEME_OVERRIDE=DARK must resolve dark even when OS is light"
    );
    assert!(
        prefs.dark_with_override(false, parse_theme_override("unknown")),
        "invalid RUNE_THEME_OVERRIDE must fall back to saved mode"
    );

    prefs.state.snapshot = Some(json!({"appearancePreferences": {"mode": "light"}}));
    assert!(!prefs.dark_with_override(true, None));
    assert!(
        prefs.dark_with_override(false, parse_theme_override("dark")),
        "RUNE_THEME_OVERRIDE=dark must resolve dark even when saved mode is light"
    );

    prefs.state.snapshot = Some(json!({"appearancePreferences": {"mode": "system"}}));
    assert!(prefs.dark_with_override(true, None));
    assert!(!prefs.dark_with_override(false, None));
    assert!(!prefs.dark_with_override(true, parse_theme_override("light")));
    assert!(prefs.dark_with_override(false, parse_theme_override("dark")));

    // Effective override is strictly in-memory: saved mode and pending PATCH state stay untouched.
    assert_eq!(prefs.mode(), "system");
    assert_eq!(prefs.mode_display(), "system");
    assert_eq!(prefs.state.requested(Choice::Mode), None);
    assert!(!prefs.poll());
}

#[test]
fn th1_theme_override_blocks_all_appearance_patches_even_alongside_other_state_writes() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        prefs.state.snapshot = Some(json!({
            "appearancePreferences": {
                "mode": "dark",
                "light": { "scheme": { "id": "light", "appearance": "light" } },
                "dark": { "scheme": { "id": "classic", "appearance": "dark" } }
            },
            "opencodeBinaries": []
        }));
        prefs.set_test_theme_override(Some(false));

        assert!(!prefs.dark(true));
        assert!(!prefs.mode_ready());
        assert!(!prefs.palette_ready());

        // Attempt every appearance mutation API and direct Document staging.
        let parchment = built_in().iter().find(|p| p.id == "parchment").unwrap();
        let mist = built_in().iter().find(|p| p.id == "mist").unwrap();
        prefs.set_mode("light");
        prefs.set_mode("dark");
        assert!(!prefs.set_mode_confirmed("light"));
        prefs.set_palette(parchment);
        prefs.set_palette(mist);
        if let Some(opt) = prefs.palette_options(false).first().cloned() {
            assert!(!prefs.select_palette_option(&opt, true));
        }
        assert!(!prefs.save_palette_override("light", false, parchment.colors()));
        assert!(!prefs.reset_palette_override("light", false));
        assert!(
            prefs
                .save_palette_preset("ShouldNotSave", false, parchment.colors(), None, true)
                .is_none()
        );
        // Direct low-level staging on Document must also be blocked while override is active.
        prefs.state.stage(Choice::Mode, "light");
        prefs.state.stage(Choice::Palette(false), "parchment");
        prefs
            .state
            .stage_palette_mutation(crate::settings::palettes::PaletteMutation {
                op: crate::settings::palettes::PaletteOp::SetMode { mode: "light" },
                legacy_config: Value::Null,
            });

        assert_eq!(prefs.state.requested(Choice::Mode), None);
        assert_eq!(prefs.state.requested(Choice::Palette(false)), None);
        assert!(!prefs.palette_saving());
        assert!(!prefs.poll());
        assert!(
            timeout(Duration::from_millis(80), listener.accept())
                .await
                .is_err(),
            "TH1: active theme override must emit zero HTTP requests for appearance changes"
        );

        // Trigger a separate non-appearance state write (`opencodeBinaries`) on Owner::State
        // and verify the PATCH carries only `opencodeBinaries` and NEVER `appearancePreferences`.
        prefs
            .state
            .stage_opencode_binaries(document::OpenCodeBinariesOp::Upsert {
                path: "/usr/local/bin/opencode-custom".into(),
                version: Some("2.0.0".into()),
                last_used: 1_700_000_000_000,
            });
        // Non-appearance state write runs a fresh GET preflight before PATCH.
        let preflight = poll_next_request(&mut prefs, &listener).await;
        assert!(
            preflight
                .first
                .starts_with("GET /api/storage/state/ui?authoritative=1 "),
            "unexpected request: {}",
            preflight.first
        );
        let saved_state = json!({
            "appearancePreferences": {
                "mode": "dark",
                "light": { "scheme": { "id": "light", "appearance": "light" } },
                "dark": { "scheme": { "id": "classic", "appearance": "dark" } }
            },
            "opencodeBinaries": []
        });
        preflight.reply(200, saved_state.clone()).await;

        let patch = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(patch.first, "PATCH /api/storage/state/ui HTTP/1.1");
        assert!(
            patch.body.get("appearancePreferences").is_none(),
            "TH1: PATCH /api/storage/state/ui must NEVER include appearancePreferences when theme override is active: {}",
            patch.body
        );
        assert!(patch.body.get("colorScheme").is_none());
        assert!(patch.body.get("colorSchemeOverrides").is_none());
        assert!(patch.body.get("colorSchemePresets").is_none());
        assert!(patch.body.get("opencodeBinaries").is_some());
        let mut updated = saved_state;
        updated["opencodeBinaries"] = patch.body["opencodeBinaries"].clone();
        patch.reply(200, updated).await;

        wait_until(|| {
            prefs.poll();
            !prefs.state.has_unconfirmed()
        })
        .await;
        assert_eq!(prefs.mode(), "dark");
        assert_eq!(
            prefs.saved(Owner::State).unwrap()["appearancePreferences"]["mode"],
            "dark"
        );
    });
}

#[test]
fn th2_light_override_with_saved_light_slot_and_porcelain_override_resolves_light_palette_rgba() {
    fn linear_to_srgb_u8(v: f32) -> u8 {
        let c = v.clamp(0.0, 1.0);
        let s = if c <= 0.003_130_8 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0).round() as u8
    }
    fn alpha_u8(v: f32) -> u8 {
        (v.clamp(0.0, 1.0) * 255.0).round() as u8
    }

    let mut prefs = Preferences::default();
    prefs.config.snapshot = Some(json!({ "theme": "dark" }));
    prefs.state.snapshot = Some(json!({
        "theme": "system",
        "colorScheme": {
            "id": "classic",
            "appearance": "dark",
            "colors": {
                "surfaceBase": "#1A1A1A",
                "surfaceSecondary": "#2A2A2A",
                "surfaceMuted": "#212529",
                "borderBase": "#3A3A3A",
                "textPrimary": "#CFD4DC",
                "textMuted": "#999999",
                "accentPrimary": "#4D7AFE",
                "statusSuccess": "#4CAF50",
                "statusWarning": "#FF9800",
                "statusError": "#F44336",
                "userAccent": "#2196F3",
                "agentAccent": "#D97706",
                "compactionAccent": "#C084FC",
                "yoloAccent": "#0080FF"
            }
        },
        "colorSchemePresets": {},
        "colorSchemeOverrides": {
            "porcelain": {
                "accentPrimary": "#665BA3",
                "agentAccent": "#93466F",
                "borderBase": "#A9AEB6",
                "compactionAccent": "#A07AFF",
                "statusError": "#AC4547",
                "statusSuccess": "#426F49",
                "statusWarning": "#81641D",
                "surfaceBase": "#CFD1D4",
                "surfaceMuted": "#BDC1C6",
                "surfaceSecondary": "#E1E3E5",
                "textMuted": "#484E58",
                "textPrimary": "#3D4148",
                "userAccent": "#24688B"
            }
        },
        "appearancePreferences": {
            "mode": "dark",
            "light": {
                "scheme": {
                    "id": "light",
                    "appearance": "light"
                }
            },
            "dark": {
                "scheme": {
                    "id": "classic",
                    "appearance": "dark",
                    "colors": {
                        "surfaceBase": "#1A1A1A",
                        "surfaceSecondary": "#2A2A2A",
                        "surfaceMuted": "#212529",
                        "borderBase": "#3A3A3A",
                        "textPrimary": "#CFD4DC",
                        "textMuted": "#999999",
                        "accentPrimary": "#4D7AFE",
                        "statusSuccess": "#4CAF50",
                        "statusWarning": "#FF9800",
                        "statusError": "#F44336",
                        "userAccent": "#2196F3",
                        "agentAccent": "#D97706",
                        "compactionAccent": "#C084FC"
                    }
                }
            }
        }
    }));
    prefs.set_test_theme_override(Some(false));

    assert!(!prefs.dark(true));
    let slot = prefs.palette_slot(false).expect("light slot must resolve");
    assert_eq!(slot.key, "builtin:light");
    assert_eq!(slot.builtin_id, Some("light"));
    assert_eq!(slot.preset_id, None);
    assert_eq!(
        slot.colors, None,
        "porcelain override must not leak into light slot"
    );

    let resolved = prefs
        .resolved_palette(false, false, false)
        .expect("light palette must resolve");
    match &resolved {
        ResolvedPalette::BuiltIn(palette) => assert_eq!(palette.id, "light"),
        ResolvedPalette::Custom(_) => panic!("expected built-in light palette, got custom"),
    }

    rune_theme_codenomad::palettes::with_resolved(Some(resolved), || {
        let k = rune_theme_codenomad::kit(false);
        assert_eq!(
            [
                linear_to_srgb_u8(k.c.page.r),
                linear_to_srgb_u8(k.c.page.g),
                linear_to_srgb_u8(k.c.page.b),
                alpha_u8(k.c.page.a),
            ],
            [0xFC, 0xFC, 0xFC, 0xFF]
        );
        assert_eq!(
            [
                linear_to_srgb_u8(k.c.layer_01.r),
                linear_to_srgb_u8(k.c.layer_01.g),
                linear_to_srgb_u8(k.c.layer_01.b),
                alpha_u8(k.c.layer_01.a),
            ],
            [0xF5, 0xF5, 0xF5, 0xFF]
        );
        assert_eq!(
            [
                linear_to_srgb_u8(k.c.bg_accent.r),
                linear_to_srgb_u8(k.c.bg_accent.g),
                linear_to_srgb_u8(k.c.bg_accent.b),
                alpha_u8(k.c.bg_accent.a),
            ],
            [0x00, 0x66, 0xFF, 0xFF]
        );
        assert_eq!(
            [
                linear_to_srgb_u8(k.c.success.fg.r),
                linear_to_srgb_u8(k.c.success.fg.g),
                linear_to_srgb_u8(k.c.success.fg.b),
                alpha_u8(k.c.success.fg.a),
            ],
            [0x23, 0x7A, 0x43, 0xFF]
        );
        let f = rune_theme_codenomad::field_kit(false);
        assert_eq!(
            [
                linear_to_srgb_u8(f.c.bg_base.r),
                linear_to_srgb_u8(f.c.bg_base.g),
                linear_to_srgb_u8(f.c.bg_base.b),
                alpha_u8(f.c.bg_base.a),
            ],
            [0xFF, 0xFF, 0xFF, 0xFF]
        );
    });
}

#[test]
fn classic_dark_saved_with_its_previous_agent_orange_follows_the_current_palette() {
    let saved = |agent: &str, muted: &str| {
        let mut prefs = Preferences::default();
        prefs.config.snapshot = Some(json!({ "theme": "dark" }));
        prefs.state.snapshot = Some(json!({
            "appearancePreferences": {
                "mode": "dark",
                "dark": { "scheme": { "id": "classic", "appearance": "dark", "colors": {
                    "surfaceBase": "#1A1A1A", "surfaceSecondary": "#2A2A2A", "surfaceMuted": "#212529",
                    "borderBase": "#3A3A3A", "textPrimary": "#CFD4DC", "textMuted": muted,
                    "accentPrimary": "#4D7AFE", "statusSuccess": "#4CAF50", "statusWarning": "#FF9800",
                    "statusError": "#F44336", "userAccent": "#2196F3", "agentAccent": agent,
                    "compactionAccent": "#C084FC"
                } } }
            }
        }));
        prefs.palette_slot(true).expect("dark slot must resolve")
    };
    let previous = saved("#D97706", "#999999");
    assert_eq!(previous.builtin_id, Some("classic"));
    assert_eq!(
        previous.colors, None,
        "unedited Classic Dark follows its current agent orange"
    );
    let edited = saved("#D97706", "#9A9A9A");
    assert!(
        edited.colors.is_some(),
        "an edited Classic Dark keeps its colors"
    );
}
