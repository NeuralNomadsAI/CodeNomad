use super::*;

#[cfg(not(mobile))]
#[test]
fn audit_prefs_builtin_accent_edit_preserves_a_newer_border() {
    check_builtin_accent_edit(BorderUpdate::BeforeClick);
}

#[cfg(not(mobile))]
#[test]
fn audit_prefs_builtin_accent_edit_preserves_border_first_seen_on_save_read() {
    check_builtin_accent_edit(BorderUpdate::MissingMode);
}

#[cfg(not(mobile))]
#[test]
fn audit_prefs_active_builtin_accent_edit_rereads_after_state_invalidation() {
    check_builtin_accent_edit(BorderUpdate::Invalidated);
}

#[cfg(not(mobile))]
enum BorderUpdate {
    BeforeClick,
    MissingMode,
    Invalidated,
}

#[cfg(not(mobile))]
fn check_builtin_accent_edit(update: BorderUpdate) {
    use crate::settings::view;
    use std::{cell::RefCell, rc::Rc};

    let (listener, prefs) = platform::block_on(fixture());
    let shared = Rc::new(RefCell::new(prefs));
    let window = view::Window::new(shared.clone(), Default::default());
    let mut rt = rune::Runtime::new(
        window,
        view::view,
        rune_theme_codenomad::settings::WINDOW_SIZE,
        rune::Env::new(true, 1.0),
    );
    let click = |rt: &mut rune::Runtime<view::Window>, key: &str| {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
    };
    let press = |rt: &mut rune::Runtime<view::Window>, key| {
        rt.key(rune::KeyEvent {
            key,
            mods: Default::default(),
        });
        rt.frame(0.02);
    };
    rt.frame(0.0);
    click(&mut rt, "palette-swatch-accentPrimary");
    click(&mut rt, "palette-color-hex");
    press(&mut rt, rune::Key::End);
    for _ in 0..7 {
        press(&mut rt, rune::Key::Backspace);
    }
    rt.paste("#FF00AA");
    rt.frame(0.02);
    press(&mut rt, rune::Key::Escape);

    let base = built_in()
        .iter()
        .find(|p| p.id == "classic")
        .unwrap()
        .colors();
    let classic = |colors: &ColorSchemeColors| {
        json!({
            "appearancePreferences": {"mode":"dark","dark":{"scheme":{
                "id":"classic","appearance":"dark","colors":colors.to_json()
            }}},
            "colorSchemeOverrides": {"classic":colors.to_json()}
        })
    };
    let state = classic(&base.with(ColorField::BorderBase, "#33AA99").unwrap());
    match update {
        BorderUpdate::BeforeClick => shared.borrow_mut().fixture_state(state.clone()),
        BorderUpdate::MissingMode => shared.borrow_mut().fixture_state(json!({
            "appearancePreferences":{"dark":{"scheme":{"id":"classic"}}}
        })),
        BorderUpdate::Invalidated => shared.borrow_mut().fixture_state(classic(&base)),
    }
    rt.frame(0.02);
    click(&mut rt, "palette-save");
    let mut prefs = std::mem::take(&mut *shared.borrow_mut());
    if matches!(update, BorderUpdate::Invalidated) {
        prefs.invalidate_from_sse(Owner::State);
    }
    platform::block_on(async {
        let mut write = poll_next_request(&mut prefs, &listener).await;
        if !matches!(update, BorderUpdate::BeforeClick) {
            assert!(
                write
                    .first
                    .starts_with("GET /api/storage/state/ui?authoritative=1 "),
                "expected fresh state before saving, got {}",
                write.first
            );
        }
        if write.first.starts_with("GET ") {
            write.reply(200, state.clone()).await;
            write = poll_next_request(&mut prefs, &listener).await;
        }
        assert!(write.first.starts_with("PATCH "));
        let saved = merge_patch(&state, &write.body);
        for colors in [
            &saved["colorSchemeOverrides"]["classic"],
            &saved["appearancePreferences"]["dark"]["scheme"]["colors"],
            &saved["colorScheme"]["colors"],
        ] {
            assert_eq!(colors["accentPrimary"], "#FF00AA");
            assert_eq!(colors["borderBase"], "#33AA99");
        }
        write.reply(200, saved).await;
        wait_until(|| {
            prefs.poll();
            !prefs.palette_saving()
        })
        .await;
        assert!(!prefs.palette_save_failed());
    });
}

#[test]
fn builtin_override_save_resolves_custom_palette_and_reset_restores_default() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let mist = built_in().iter().find(|p| p.id == "mist").unwrap();
        let edited = mist
            .colors()
            .with(ColorField::AccentPrimary, "#FF3366")
            .unwrap();

        assert!(prefs.save_palette_override("mist", true, edited.clone()));
        assert!(prefs.palette_saving());
        let req = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(
            req.body["colorSchemeOverrides"]["mist"]["accentPrimary"],
            "#FF3366"
        );
        assert_eq!(
            req.body["appearancePreferences"]["dark"]["scheme"]["id"],
            "mist"
        );
        assert_eq!(
            req.body["appearancePreferences"]["dark"]["scheme"]["colors"]["accentPrimary"],
            "#FF3366"
        );
        assert!(req.body["activeColorSchemePresetId"].is_null());
        let mut body = req.body.clone();
        body["appearancePreferences"]["mode"] = json!("system");
        req.reply(200, body).await;

        wait_palette_save(&mut prefs).await;
        assert!(!prefs.palette_save_failed());
        assert!(prefs.has_saved_override("mist"));
        let slot = prefs.palette_slot(true).expect("dark slot must resolve");
        assert_eq!(slot.builtin_id, Some("mist"));
        assert_eq!(slot.colors, Some(edited));
        let resolved = prefs.resolved_palette(true, false, false).unwrap();
        assert!(matches!(resolved, ResolvedPalette::Custom(_)));
        assert_eq!(resolved.id(), "mist");
        assert!(resolved.dark());

        assert!(prefs.reset_palette_override("mist", true));
        let reset_req = poll_next_request(&mut prefs, &listener).await;
        assert!(reset_req.body["colorSchemeOverrides"]["mist"].is_null());
        assert!(reset_req.body["appearancePreferences"]["dark"]["scheme"]["colors"].is_null());
        reset_req
            .reply(
                200,
                json!({
                    "colorSchemeOverrides": {},
                    "appearancePreferences": {
                        "mode": "system",
                        "dark": { "scheme": { "id": "mist", "appearance": "dark", "colors": null }, "presetId": null }
                    }
                }),
            )
            .await;
        wait_palette_save(&mut prefs).await;
        assert!(!prefs.has_saved_override("mist"));
        assert!(!prefs.palette_save_failed());
        let reset_slot = prefs.palette_slot(true).expect("dark slot after reset");
        assert_eq!(reset_slot.builtin_id, Some("mist"));
        assert_eq!(reset_slot.colors, None);
        assert!(matches!(
            prefs.resolved_palette(true, false, false),
            Some(ResolvedPalette::BuiltIn(palette)) if palette.id == "mist" && palette.dark
        ));
    });
}

#[test]
fn failed_builtin_selection_does_not_override_rendered_slot() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let mist = built_in().iter().find(|p| p.id == "mist").unwrap();
        prefs.set_palette(mist);
        let patch = poll_next_request(&mut prefs, &listener).await;
        patch.reply(500, json!({"error": "failed"})).await;
        let get = poll_next_request(&mut prefs, &listener).await;
        get.reply(
            200,
            json!({"appearancePreferences": {"mode": "system", "dark": {"scheme": {"id": "classic"}}}}),
        )
        .await;
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !prefs.state.choice_failed(Choice::Palette(true)) {
            prefs.poll();
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(
            prefs.palette_slot(true).unwrap().builtin_id,
            Some("classic")
        );
    });
}
