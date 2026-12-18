use super::super::*;

#[test]
fn rejected_palette_delta_cannot_resurrect_a_deleted_preset_or_select_it() {
    let dir = crate::shared::test_dir("palette-patch");
    let settings = Settings::new(Location::resolve(dir.join("config.yaml").to_str().unwrap()));
    let patch = |patch| settings.patch(Kind::State, "ui", &patch);
    let color_delta = json!({
        "colorSchemePresets": {"custom-1": {"colors": {"base": "#181818"}}},
        "activeColorSchemePresetId": "custom-1",
        "appearancePreferences": {"dark": {"presetId": "custom-1"}},
    });
    assert!(
        patch(json!({
            "colorSchemePresets": {"custom-1": {
                "name": "Custom", "appearance": "dark", "colors": {"base": "#101010"},
            }}
        }))
        .is_ok()
    );
    assert!(patch(color_delta.clone()).is_ok());
    assert!(
        patch(json!({
            "colorSchemePresets": {"custom-1": null},
            "activeColorSchemePresetId": null,
            "appearancePreferences": {"dark": {"presetId": null}},
        }))
        .is_ok()
    );
    let before = settings.owner(Kind::State, "ui");
    assert!(matches!(patch(color_delta), Err(Failure::PaletteConflict)));
    assert_eq!(settings.owner(Kind::State, "ui"), before);
    std::fs::remove_dir_all(dir).unwrap();
}

fn palette_fixture(name: &str) -> Value {
    let colors: Doc = [
        "surfaceBase",
        "surfaceSecondary",
        "surfaceMuted",
        "borderBase",
        "textPrimary",
        "textMuted",
        "accentPrimary",
        "statusSuccess",
        "statusWarning",
        "statusError",
        "userAccent",
        "agentAccent",
        "compactionAccent",
    ]
    .into_iter()
    .map(|key| (key.to_owned(), json!("#123456")))
    .collect();
    json!({"name": name, "appearance": "dark", "colors": colors})
}

async fn palette_http(dir: &std::path::Path, presets: Doc, patches: &[Value]) -> Vec<(Status, Value)> {
    let settings = Settings::new(Location::resolve(dir.join("config.yaml").to_str().unwrap()));
    let doc = json!({"ui": {"colorSchemePresets": presets}});
    document::write(&settings.location.state, doc.as_object().unwrap()).unwrap();
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: std::time::Duration::from_secs(60),
        absolute: std::time::Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let app = std::sync::Arc::new(App::new(
        auth,
        0,
        dir.to_owned(),
        dir.to_owned(),
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
        std::path::PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api/storage/state/ui", listener.local_addr().unwrap());
    let (stop, shutdown) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        axum::serve(listener, routes().with_state(app))
            .with_graceful_shutdown(async move {
                let _ = shutdown.await;
            })
            .await
            .unwrap()
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut replies = Vec::new();
    for patch in patches {
        let response = client.patch(&url).json(patch).send().await.unwrap();
        replies.push((response.status(), response.json().await.unwrap()));
    }
    stop.send(()).unwrap();
    server.await.unwrap();
    replies
}

#[tokio::test]
async fn audit_prefs_http_blank_palette_name_does_not_consume_the_last_slot() {
    let dir = crate::shared::test_dir("palette-http-limit");
    let mut presets: Doc = (0..49).map(|i| (format!("p{i}"), palette_fixture(&format!("P{i}")))).collect();
    presets.insert("blank".into(), palette_fixture("  "));
    let create = json!({"colorSchemePresets": {"last": palette_fixture("Last")}, "activeColorSchemePresetId": "last"});
    let repair = json!({"colorSchemePresets": {"blank": {"name": "Extra"}}});
    let replies = palette_http(&dir, presets, &[create, repair]).await;
    let (status, saved) = &replies[0];
    assert_eq!(*status, Status::OK);
    assert_eq!(saved["activeColorSchemePresetId"], "last");
    assert_eq!(saved["colorSchemePresets"]["blank"], palette_fixture("  "));
    assert_eq!(replies[1].0, Status::CONFLICT);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn audit_prefs_http_palette_conflict_identifies_the_palette() {
    let dir = crate::shared::test_dir("palette-http-conflict");
    let replies = palette_http(&dir, Doc::new(), &[json!({"activeColorSchemePresetId": "deleted"})]).await;
    let (status, body) = &replies[0];
    assert_eq!(*status, Status::CONFLICT, "{body}");
    let message = body["error"].as_str().unwrap_or_default().to_ascii_lowercase();
    assert!(message.contains("palette") && !message.contains("mission"), "{body}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn audit_prefs_two_creations_from_49_presets_cannot_commit_a_51st() {
    let dir = crate::shared::test_dir("palette-create-race");
    let settings = Settings::new(Location::resolve(dir.join("config.yaml").to_str().unwrap()));
    let patch = |patch| settings.patch(Kind::State, "ui", &patch);
    let presets: Doc = (0..49).map(|i| (format!("p{i}"), palette_fixture(&format!("P{i}")))).collect();
    assert!(patch(json!({"colorSchemePresets": presets})).is_ok());
    // Both clients have already read the same 49 presets.
    let create = |id: &str| {
        let preset = palette_fixture(id);
        let scheme = json!({"id":"custom", "appearance":"dark", "colors":preset["colors"]});
        json!({
            "colorSchemePresets": {(id): preset},
            "colorScheme": scheme, "activeColorSchemePresetId": id,
            "appearancePreferences": {"dark": {"scheme": scheme, "presetId": id}}
        })
    };
    assert!(patch(create("a")).is_ok());
    let before = settings.owner(Kind::State, "ui");
    let result = patch(create("b"));
    let after = settings.owner(Kind::State, "ui");
    std::fs::remove_dir_all(dir).unwrap();
    assert!(result.is_err(), "both clients took the last preset slot");
    assert_eq!(after, before);
}

#[test]
fn audit_prefs_selection_after_concurrent_preset_delete_keeps_the_current_palette() {
    let dir = crate::shared::test_dir("palette-selection-race");
    let settings = Settings::new(Location::resolve(dir.join("config.yaml").to_str().unwrap()));
    let patch = |patch| settings.patch(Kind::State, "ui", &patch);
    let preset = palette_fixture("Night");
    assert!(
        patch(json!({
            "colorSchemePresets": {"p": preset},
            "appearancePreferences": {"dark": {"scheme":{"id":"mist","appearance":"dark"}}}
        }))
        .is_ok()
    );
    let scheme = json!({"id":"custom", "appearance":"dark", "colors":preset["colors"]});
    let select = json!({
        "colorScheme": scheme, "activeColorSchemePresetId": "p",
        "appearancePreferences": {"dark": {"scheme": scheme, "presetId": "p"}}
    });
    assert!(patch(json!({"colorSchemePresets": {"p": null}})).is_ok());
    let before = settings.owner(Kind::State, "ui");
    let result = patch(select);
    let after = settings.owner(Kind::State, "ui");
    std::fs::remove_dir_all(dir).unwrap();
    assert!(result.is_err(), "selected a preset deleted after the preflight read");
    assert_eq!(after, before);
}

#[test]
fn audit_prefs_oversized_palette_library_allows_edits_and_deletions_but_no_new_presets() {
    let dir = crate::shared::test_dir("palette-overflow");
    let settings = Settings::new(Location::resolve(dir.join("config.yaml").to_str().unwrap()));
    let presets: Doc = (0..52).map(|i| (format!("p{i}"), palette_fixture(&format!("P{i}")))).collect();
    let doc = json!({"ui": {"colorSchemePresets": presets}});
    document::write(&settings.location.state, doc.as_object().unwrap()).unwrap();
    let patch = |patch| settings.patch(Kind::State, "ui", &patch);
    let edit = json!({
        "colorSchemePresets": {"p51": {"name": "Edited"}},
        "appearancePreferences": {"dark": {"presetId": "p51"}}
    });
    assert!(patch(edit).is_ok());
    assert_eq!(settings.owner(Kind::State, "ui")["colorSchemePresets"]["p51"]["name"], "Edited");
    assert!(patch(json!({"colorSchemePresets": {"p51": null}})).is_ok());
    let before = settings.owner(Kind::State, "ui");
    assert_eq!(before["colorSchemePresets"].as_object().unwrap().len(), 51);
    for rejected in [
        json!({"colorSchemePresets": {"new": palette_fixture("New")}}),
        json!({"activeColorSchemePresetId": "p51"}),
        json!({"appearancePreferences": {"dark": {"presetId": "p51"}}}),
        json!({"appearancePreferences": {"light": {"presetId": "p0"}}}),
    ] {
        assert!(matches!(patch(rejected), Err(Failure::PaletteConflict)));
    }
    assert_eq!(settings.owner(Kind::State, "ui"), before);
    std::fs::remove_dir_all(dir).unwrap();
}
