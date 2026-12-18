use super::*;
use crate::settings::palettes::MAX_PRESETS;

#[test]
fn named_preset_create_delete_and_limit_follow_solid_contract() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let colors = ColorSchemeColors::default_custom()
            .with(ColorField::SurfaceBase, "#101218")
            .unwrap();

        let id = prefs
            .save_palette_preset("  Midnight Blue  ", true, colors.clone(), None, true)
            .expect("create preset");
        let pre_create_get = poll_next_request(&mut prefs, &listener).await;
        assert!(pre_create_get.first.starts_with("GET "));
        pre_create_get
            .reply(200, json!({"appearancePreferences": {"mode": "system"}}))
            .await;
        let create_req = poll_next_request(&mut prefs, &listener).await;
        assert!(create_req.first.starts_with("PATCH "));
        assert_eq!(
            create_req.body["colorSchemePresets"][&id]["name"],
            "Midnight Blue"
        );
        assert_eq!(create_req.body["activeColorSchemePresetId"], id);
        assert_eq!(
            create_req.body["appearancePreferences"]["dark"]["presetId"],
            id
        );
        let created_snapshot = json!({
            "colorSchemePresets": create_req.body["colorSchemePresets"],
            "activeColorSchemePresetId": id,
            "appearancePreferences": {
                "mode": "system",
                "dark": create_req.body["appearancePreferences"]["dark"],
            }
        });
        create_req.reply(200, created_snapshot.clone()).await;

        wait_palette_save(&mut prefs).await;
        assert_eq!(prefs.preset_count(), 1);
        assert_eq!(
            prefs.palette_slot(true).unwrap().preset_id.as_deref(),
            Some(id.as_str())
        );

        assert!(prefs.delete_palette_preset(&id));
        let delete_req = poll_next_request(&mut prefs, &listener).await;
        assert!(delete_req.first.starts_with("PATCH "));
        assert!(delete_req.body["colorSchemePresets"][&id].is_null());
        assert!(
            delete_req.body["appearancePreferences"].is_null(),
            "delete must only patch colorSchemePresets without clobbering concurrent slot edits: {}",
            delete_req.body
        );
        delete_req
            .reply(
                200,
                json!({
                    "colorSchemePresets": {},
                    "activeColorSchemePresetId": id,
                    "appearancePreferences": {
                        "mode": "system",
                        "dark": {
                            "scheme": { "id": "custom", "appearance": "dark", "colors": colors.to_json() },
                            "presetId": id
                        }
                    }
                }),
            )
            .await;
        wait_palette_save(&mut prefs).await;
        assert_eq!(prefs.preset_count(), 0);
        let slot = prefs.palette_slot(true).unwrap();
        assert!(slot.preset_id.is_none());
        assert_eq!(slot.builtin_id, Some("custom"));
        assert_eq!(
            slot.colors.as_ref().unwrap().get(ColorField::SurfaceBase),
            "#101218"
        );

        // Reaching MAX_PRESETS refuses creating another preset.
        let mut full = serde_json::Map::new();
        for i in 0..MAX_PRESETS {
            full.insert(
                format!("preset-{i}"),
                json!({ "name": format!("P{i}"), "appearance": "dark", "colors": colors.to_json() }),
            );
        }
        prefs.state.snapshot = Some(json!({
            "appearancePreferences": { "mode": "dark" },
            "colorSchemePresets": full
        }));
        assert!(
            prefs
                .save_palette_preset("Overflow", true, colors, None, true)
                .is_none()
        );
    });
}

#[test]
fn palette_mutation_failure_surfaces_dedicated_error_without_generic_toast() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let colors = ColorSchemeColors::default_custom();
        assert!(prefs.save_palette_override("classic", true, colors));
        let patch = poll_next_request(&mut prefs, &listener).await;
        patch.reply(500, json!({"error": "disk full"})).await;
        // Fallback reconciliation GET also reflects unchanged snapshot.
        let get = poll_next_request(&mut prefs, &listener).await;
        get.reply(
            200,
            json!({"appearancePreferences": {"mode": "system", "dark": {"scheme": {"id": "classic"}}}}),
        )
        .await;
        wait_palette_save(&mut prefs).await;
        assert!(prefs.palette_save_failed());
        assert!(!prefs.take_notification_failure());

        // Retrying a failed palette mutation clears the previous failure immediately and marks saving.
        let colors = ColorSchemeColors::default_custom();
        let retry_id = prefs
            .save_palette_preset(
                "Retry Preset",
                true,
                colors.clone(),
                Some("stable-id".into()),
                true,
            )
            .expect("retry preset with stable id");
        assert_eq!(retry_id, "stable-id");
        assert!(prefs.palette_saving());
        assert!(!prefs.palette_save_failed());
        let pre_retry_get = poll_next_request(&mut prefs, &listener).await;
        assert!(pre_retry_get.first.starts_with("GET "));
        pre_retry_get
            .reply(200, json!({"appearancePreferences": {"mode": "system"}}))
            .await;
        let retry_patch = poll_next_request(&mut prefs, &listener).await;
        assert!(retry_patch.first.starts_with("PATCH "));
        assert!(retry_patch.body["colorSchemePresets"]["stable-id"].is_object());
        let body = retry_patch.body.clone();
        retry_patch.reply(200, body).await;
        wait_palette_save(&mut prefs).await;
        assert!(!prefs.palette_save_failed());
    });
}

#[test]
fn concurrent_delete_respects_newer_slot_and_concurrent_create_enforces_limit() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let colors = ColorSchemeColors::default_custom();
        prefs.state.snapshot = Some(json!({
            "appearancePreferences": {
                "mode": "dark",
                "dark": {
                    "scheme": { "id": "custom", "appearance": "dark", "colors": colors.to_json() },
                    "presetId": "p1"
                }
            },
            "activeColorSchemePresetId": "p1",
            "colorSchemePresets": {
                "p1": { "name": "Midnight", "appearance": "dark", "colors": colors.to_json() }
            }
        }));

        // Delete queued while local snapshot shows p1 active -> PATCH only deletes p1 in
        // colorSchemePresets and never overwrites a concurrent slot switch in another window.
        assert!(prefs.delete_palette_preset("p1"));
        let delete_patch = poll_next_request(&mut prefs, &listener).await;
        assert!(delete_patch.first.starts_with("PATCH "));
        assert!(delete_patch.body["colorSchemePresets"]["p1"].is_null());
        assert!(
            delete_patch.body["appearancePreferences"].is_null(),
            "delete must not clobber newer slot selection: {}",
            delete_patch.body
        );
        delete_patch
            .reply(
                200,
                json!({
                    "appearancePreferences": {
                        "mode": "dark",
                        "dark": {
                            "scheme": { "id": "slate", "appearance": "dark", "colors": null },
                            "presetId": null
                        }
                    },
                    "activeColorSchemePresetId": null,
                    "colorSchemePresets": {}
                }),
            )
            .await;
        wait_palette_save(&mut prefs).await;
        assert!(!prefs.palette_save_failed());

        // Concurrent create at 49 local presets: fresh GET reveals 50 presets on server ->
        // client rejects without sending a 51st preset PATCH.
        let mut full = serde_json::Map::new();
        for i in 0..MAX_PRESETS {
            full.insert(
                format!("preset-{i}"),
                json!({ "name": format!("P{i}"), "appearance": "dark", "colors": colors.to_json() }),
            );
        }
        let mut almost_full = full.clone();
        almost_full.remove("preset-49");
        prefs.state.snapshot = Some(json!({
            "appearancePreferences": { "mode": "dark" },
            "colorSchemePresets": almost_full
        }));
        assert!(
            prefs
                .save_palette_preset("Fifty-First", true, colors, None, true)
                .is_some()
        );
        let pre_create_get = poll_next_request(&mut prefs, &listener).await;
        assert!(pre_create_get.first.starts_with("GET "));
        pre_create_get
            .reply(
                200,
                json!({
                    "appearancePreferences": { "mode": "dark" },
                    "colorSchemePresets": full
                }),
            )
            .await;
        wait_palette_save(&mut prefs).await;
        assert!(prefs.palette_save_failed());
    });
}

#[test]
fn preset_edit_merges_only_locally_edited_fields_onto_live_preset() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let base = ColorSchemeColors::default_custom();
        let local_edit = base.with(ColorField::AccentPrimary, "#FF2266").unwrap();
        let remote_edit = base.with(ColorField::BorderBase, "#33AA99").unwrap();
        prefs.state.snapshot = Some(json!({
            "appearancePreferences": {
                "mode": "dark",
                "dark": {
                    "scheme": { "id": "custom", "appearance": "dark", "colors": base.to_json() },
                    "presetId": "p1"
                }
            },
            "activeColorSchemePresetId": "p1",
            "colorSchemePresets": {
                "p1": { "name": "Midnight", "appearance": "dark", "colors": base.to_json() }
            }
        }));
        assert!(
            prefs
                .save_palette_preset_fields(
                    "Midnight",
                    true,
                    local_edit,
                    Some("p1".to_owned()),
                    false,
                    Some(vec![ColorField::AccentPrimary]),
                )
                .is_some()
        );
        let pre_get = poll_next_request(&mut prefs, &listener).await;
        assert!(pre_get.first.starts_with("GET "));
        let pre_get_state = json!({
            "appearancePreferences": {
                "mode": "dark",
                "dark": {
                    "scheme": { "id": "custom", "appearance": "dark", "colors": remote_edit.to_json() },
                    "presetId": "p1"
                }
            },
            "activeColorSchemePresetId": "p1",
            "colorSchemePresets": {
                "p1": { "name": "Midnight Renamed", "appearance": "dark", "colors": remote_edit.to_json() }
            }
        });
        pre_get.reply(200, pre_get_state.clone()).await;
        let patch = poll_next_request(&mut prefs, &listener).await;
        assert!(patch.first.starts_with("PATCH "));
        assert!(
            patch.body["colorSchemePresets"]["p1"].get("name").is_none(),
            "preset color delta must not overwrite concurrent renames: {}",
            patch.body
        );
        assert_eq!(
            patch.body["colorSchemePresets"]["p1"]["colors"]["accentPrimary"],
            "#FF2266"
        );
        assert!(
            patch.body["colorSchemePresets"]["p1"]["colors"]
                .get("borderBase")
                .is_none(),
            "preset color delta must omit unedited keys: {}",
            patch.body
        );
        assert_eq!(
            patch.body["appearancePreferences"]["dark"]["scheme"]["colors"]["accentPrimary"],
            "#FF2266"
        );
        assert!(
            patch.body["appearancePreferences"]["dark"]["scheme"]["colors"]
                .get("borderBase")
                .is_none(),
            "active preset slot delta must omit unedited keys: {}",
            patch.body
        );
        let reply = merge_patch(&pre_get_state, &patch.body);
        assert_eq!(
            reply["colorSchemePresets"]["p1"]["name"],
            "Midnight Renamed"
        );
        assert_eq!(
            reply["colorSchemePresets"]["p1"]["colors"]["accentPrimary"],
            "#FF2266"
        );
        assert_eq!(
            reply["colorSchemePresets"]["p1"]["colors"]["borderBase"],
            "#33AA99"
        );
        patch.reply(200, reply).await;
        wait_palette_save(&mut prefs).await;
        assert!(!prefs.palette_save_failed());
    });
}
