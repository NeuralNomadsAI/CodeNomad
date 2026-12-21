#[cfg(not(target_arch = "wasm32"))]
use super::super::persistence::load_persisted_with;
use super::super::{
    CORE_STATUS_SECTION_IDS, CustomizationState, RightPanelCustomization, SECTION_AUTOMATIONS,
    SECTION_BACKGROUND_PROCESSES, SECTION_GOAL, SECTION_JOBS, SECTION_MCP, SECTION_PERMISSIONS,
    SECTION_PLUGINS, SECTION_PROVIDER_USAGE, SECTION_TOKENS, current, model, mutate, reset, state,
};
use crate::workspace::RightPanelTab;
use codenomad_client::panel_scripts::Package;

#[test]
fn parses_legacy_yolo_mode_and_hides_mcp() {
    let raw = r#"{"statusSectionOrder":["yolo-mode","provider-usage","tokens","plugins"],"hiddenStatusSectionIds":["mcp"],"tabOrder":["files","status"]}"#;
    let cfg = RightPanelCustomization::parse(raw);
    let visible = cfg.ordered_visible_sections(&CORE_STATUS_SECTION_IDS);
    assert_eq!(
        visible,
        vec![
            SECTION_PERMISSIONS,
            SECTION_PROVIDER_USAGE,
            SECTION_TOKENS,
            SECTION_PLUGINS,
            SECTION_GOAL,
            SECTION_AUTOMATIONS,
            SECTION_BACKGROUND_PROCESSES,
            SECTION_JOBS
        ]
    );
    let tabs = cfg.ordered_visible_tabs(&[
        RightPanelTab::Status,
        RightPanelTab::Files,
        RightPanelTab::Missions,
    ]);
    assert_eq!(
        tabs,
        vec![
            RightPanelTab::Files,
            RightPanelTab::Status,
            RightPanelTab::Missions
        ]
    );
}

#[test]
fn prevents_hiding_last_section_or_status_tab_and_reorders_neighbors() {
    let mut cfg = RightPanelCustomization::default();
    assert!(!cfg.set_tab_hidden("status", true));
    assert!(cfg.set_section_hidden(&CORE_STATUS_SECTION_IDS, SECTION_MCP, true));
    let displayed = cfg.ordered_visible_sections(&CORE_STATUS_SECTION_IDS);
    assert!(cfg.move_status_section(&displayed, SECTION_PLUGINS, -1));
    let after = cfg.ordered_visible_sections(&CORE_STATUS_SECTION_IDS);
    assert_eq!(
        after,
        vec![
            SECTION_GOAL,
            SECTION_AUTOMATIONS,
            SECTION_TOKENS,
            SECTION_PERMISSIONS,
            SECTION_PROVIDER_USAGE,
            SECTION_BACKGROUND_PROCESSES,
            SECTION_PLUGINS,
            SECTION_JOBS
        ]
    );
    for id in [
        SECTION_GOAL,
        SECTION_AUTOMATIONS,
        SECTION_TOKENS,
        SECTION_PERMISSIONS,
        SECTION_PLUGINS,
        SECTION_BACKGROUND_PROCESSES,
        SECTION_JOBS,
    ] {
        assert!(cfg.set_section_hidden(&CORE_STATUS_SECTION_IDS, id, true));
    }
    assert!(
        !cfg.set_section_hidden(&CORE_STATUS_SECTION_IDS, SECTION_PROVIDER_USAGE, true),
        "cannot hide the last visible status section"
    );
}

#[test]
fn global_customization_survives_tab_services_swap() {
    reset();
    let mut tab_a = crate::shell::status_services::Services::default();
    let mut tab_b = crate::shell::status_services::Services::default();
    assert!(mutate(|cfg| cfg.set_section_hidden(
        &CORE_STATUS_SECTION_IDS,
        SECTION_MCP,
        true
    )));
    // Simulate workspace tab swap (std::mem::take of Services).
    std::mem::swap(&mut tab_a, &mut tab_b);
    let _fresh_tab = std::mem::take(&mut tab_a);
    assert!(
        current().is_section_hidden(SECTION_MCP),
        "global customization must not be overwritten or lost when workspace tabs swap Services"
    );
    reset();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn loads_solid_client_state_payload_and_respects_newer_mtime() {
    let solid_raw = serde_json::json!(
        r#"{"tabOrder":["status","files","missions"],"hiddenTabIds":[],"statusSectionOrder":["permissions","provider-usage","tokens","plugins","background-processes"],"hiddenStatusSectionIds":["mcp"]}"#
    );
    let parsed = RightPanelCustomization::from_layout_value(&solid_raw)
        .expect("Solid stringified JSON must parse");
    assert_eq!(
        parsed.ordered_visible_sections(&CORE_STATUS_SECTION_IDS),
        vec![
            SECTION_PERMISSIONS,
            SECTION_PROVIDER_USAGE,
            SECTION_TOKENS,
            SECTION_PLUGINS,
            SECTION_BACKGROUND_PROCESSES,
            SECTION_GOAL,
            SECTION_AUTOMATIONS,
            SECTION_JOBS,
        ]
    );
    assert!(parsed.is_section_hidden(SECTION_MCP));

    let root = std::env::temp_dir().join(format!(
        "codenomad-right-panel-st5-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let own_path = root.join("right-panel-customization.json");

    // 1. No Rune file yet -> Solid seed wins.
    let now = std::time::SystemTime::now();
    let loaded = load_persisted_with(Some(&own_path), Some((now, solid_raw.clone())));
    assert_eq!(
        loaded.ordered_visible_sections(&CORE_STATUS_SECTION_IDS),
        vec![
            SECTION_PERMISSIONS,
            SECTION_PROVIDER_USAGE,
            SECTION_TOKENS,
            SECTION_PLUGINS,
            SECTION_BACKGROUND_PROCESSES,
            SECTION_GOAL,
            SECTION_AUTOMATIONS,
            SECTION_JOBS,
        ]
    );

    // 2. Existing Rune file + newer Solid seed -> Solid seed wins.
    std::fs::write(
        &own_path,
        r#"{"statusSectionOrder":["tokens","mcp"],"hiddenStatusSectionIds":[]}"#,
    )
    .unwrap();
    let future = now + std::time::Duration::from_secs(60);
    let from_newer_solid = load_persisted_with(Some(&own_path), Some((future, solid_raw.clone())));
    assert!(from_newer_solid.is_section_hidden(SECTION_MCP));

    // 3. Existing Rune file + older Solid seed -> Rune file wins.
    let past = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1);
    let from_newer_rune = load_persisted_with(Some(&own_path), Some((past, solid_raw)));
    assert!(!from_newer_rune.is_section_hidden(SECTION_MCP));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn json_roundtrip_and_invalid_payloads_fall_back_safely() {
    let original = RightPanelCustomization {
        tab_order: vec!["files".into(), "status".into(), "acme.notes".into()],
        hidden_tab_ids: vec!["missions".into()],
        status_section_order: vec![SECTION_PERMISSIONS.into(), SECTION_TOKENS.into()],
        hidden_status_section_ids: vec![SECTION_MCP.into()],
    };
    let encoded = original.to_json_string().expect("serialize customization");
    assert_eq!(RightPanelCustomization::parse(&encoded), original);
    assert_eq!(
        RightPanelCustomization::parse("{not valid json"),
        RightPanelCustomization::default()
    );

    #[cfg(not(target_arch = "wasm32"))]
    {
        assert!(RightPanelCustomization::from_layout_value(&serde_json::json!(42)).is_none());
        assert!(RightPanelCustomization::from_layout_value(&serde_json::json!("[1,2]")).is_none());
        let obj = serde_json::json!({
            "tabOrder": ["missions", "status"],
            "hiddenStatusSectionIds": ["yolo-mode", "permissions"]
        });
        let from_obj = RightPanelCustomization::from_layout_value(&obj).expect("object layout");
        assert_eq!(from_obj.tab_order, vec!["missions", "status"]);
        assert_eq!(
            from_obj.hidden_status_section_ids,
            vec![SECTION_PERMISSIONS]
        );
    }
}

#[test]
fn order_tab_entries_and_move_tab_respect_bounds_and_unranked_tail() {
    let mut cfg = RightPanelCustomization {
        tab_order: vec!["files".into(), "status".into()],
        ..RightPanelCustomization::default()
    };
    let ordered = cfg.order_tab_entries(vec![
        ("status".into(), 1),
        ("ext.alpha".into(), 2),
        ("files".into(), 3),
        ("ext.beta".into(), 4),
    ]);
    let ids: Vec<&str> = ordered.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, vec!["files", "status", "ext.alpha", "ext.beta"]);

    let displayed = ["files", "status", "ext.alpha", "ext.beta"];
    assert!(!cfg.move_tab(&displayed, "files", -1));
    assert!(!cfg.move_tab(&displayed, "ext.beta", 1));
    assert!(!cfg.move_tab(&displayed, "missing", 1));

    assert!(cfg.move_tab(&displayed, "ext.alpha", -1));
    assert_eq!(
        cfg.tab_order,
        vec!["files", "ext.alpha", "status", "ext.beta"]
    );
}

#[test]
fn parses_jobs_hidden_and_reordered_preferences_distinct_from_background_shells() {
    let hidden = RightPanelCustomization::parse(
        r#"{"statusSectionOrder":["background-processes","tokens"],"hiddenStatusSectionIds":["jobs"]}"#,
    );
    assert!(hidden.is_section_hidden(SECTION_JOBS));
    assert!(!hidden.is_section_hidden(SECTION_BACKGROUND_PROCESSES));
    let visible_hidden = hidden.ordered_visible_sections(&CORE_STATUS_SECTION_IDS);
    assert!(!visible_hidden.contains(&SECTION_JOBS));
    assert_eq!(visible_hidden.first(), Some(&SECTION_BACKGROUND_PROCESSES));

    let reordered = RightPanelCustomization::parse(
        r#"{"statusSectionOrder":["jobs","tokens","background-processes"],"hiddenStatusSectionIds":[]}"#,
    );
    assert!(!reordered.is_section_hidden(SECTION_JOBS));
    let visible_reordered = reordered.ordered_visible_sections(&CORE_STATUS_SECTION_IDS);
    assert_eq!(
        &visible_reordered[..3],
        &[SECTION_JOBS, SECTION_TOKENS, SECTION_BACKGROUND_PROCESSES]
    );

    #[cfg(not(target_arch = "wasm32"))]
    {
        let payload = serde_json::json!({
            "statusSectionOrder": ["jobs", "background-processes"],
            "hiddenStatusSectionIds": ["jobs"]
        });
        let parsed =
            RightPanelCustomization::from_layout_value(&payload).expect("jobs layout payload");
        assert!(parsed.is_section_hidden(SECTION_JOBS));
        assert_eq!(
            parsed.status_section_order,
            vec![SECTION_JOBS, SECTION_BACKGROUND_PROCESSES]
        );
    }
}

#[test]
fn extension_rows_prefer_installed_keep_distinct_offers_and_match_replace_digest() {
    let installed = vec![
        Package {
            id: "acme.same".into(),
            name: "Same Digest".into(),
            digest: "sha256:aaa".into(),
            ..Package::default()
        },
        Package {
            id: "acme.upgradable".into(),
            name: "Upgradable".into(),
            digest: "sha256:old".into(),
            ..Package::default()
        },
    ];
    let offered = vec![
        Package {
            id: "acme.same".into(),
            name: "Same Offer".into(),
            description: "unchanged".into(),
            digest: "sha256:aaa".into(),
            ..Package::default()
        },
        Package {
            id: "acme.upgradable".into(),
            name: "Upgradable".into(),
            description: "newer build".into(),
            digest: "sha256:new".into(),
            ..Package::default()
        },
        Package {
            id: "acme.multi".into(),
            name: "Alpha Mirror".into(),
            description: "from first integration".into(),
            digest: "sha256:m1".into(),
            integration_id: Some("int.one".into()),
            ..Package::default()
        },
        Package {
            id: "acme.multi".into(),
            name: "Beta Mirror".into(),
            description: "from second integration".into(),
            digest: "sha256:m2".into(),
            integration_id: Some("int.two".into()),
            ..Package::default()
        },
    ];

    let all = model::filter_extension_rows(&installed, &offered, "");
    assert_eq!(all.len(), 4);
    assert!(all[0].is_installed);
    assert_eq!(all[0].package.id, "acme.same");
    assert!(all[0].actionable_offer().is_none());

    assert!(all[1].is_installed);
    assert_eq!(all[1].package.id, "acme.upgradable");
    assert_eq!(
        all[1].actionable_offer().map(|p| p.digest.as_str()),
        Some("sha256:new")
    );

    assert!(!all[2].is_installed);
    assert!(!all[3].is_installed);
    assert_eq!(
        all[2].actionable_offer().map(|p| p.digest.as_str()),
        Some("sha256:m1")
    );
    assert_eq!(
        all[3].actionable_offer().map(|p| p.digest.as_str()),
        Some("sha256:m2")
    );

    let filtered = model::filter_extension_rows(&installed, &offered, "  SECOND INTEGRATION ");
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].package.name, "Beta Mirror");

    let keys = model::review_permission_keys(&[
        "session.context".into(),
        "panel.notes".into(),
        "composer.prefill".into(),
    ]);
    assert_eq!(
        keys,
        vec![
            "panelExtensions.api4.panel.notes",
            "panelExtensions.api4.composer.prefill",
        ]
    );
}

#[test]
fn scope_change_resets_confirmation_and_pending_missions_flights() {
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:1").unwrap();
    let (_tx, rx) = codenomad_client::bounded(1);
    let mut customize = CustomizationState {
        popover_open: true,
        confirm_disable_missions: true,
        missions_activation: Some(state::MissionsActivationFlight {
            backend: backend.clone(),
            enabled: false,
            rx,
        }),
        queued_missions_activation: Some((backend.clone(), "/repo".into(), true)),
        ..CustomizationState::default()
    };

    customize.reset_for_scope_change();
    assert!(!customize.confirm_disable_missions);
    assert!(customize.missions_activation.is_none());
    assert!(customize.queued_missions_activation.is_none());

    let empty = crate::init();
    assert!(state::missions_activation_target(&empty).is_none());
    assert!(!state::same_missions_target(&empty, &backend));
}
