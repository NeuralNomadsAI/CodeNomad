use super::{
    CatalogView, ScopeChoices, catalog_body,
    state::{LoadState, PendingConfirm},
    tests::{make_runtime, poll_frame, sample_catalog, session_json, settle_next, tree_contains},
};
use crate::{
    files::test_http::Http,
    settings::providers::Target,
    strings::{t, with_locale},
};
use codenomad_client::settings::integrations::{
    CatalogState, CatalogStatus, IntegrationApp, IntegrationFamily, IntegrationPlugin,
    IntegrationScope, IntegrationView, IntegrationsSnapshot, RuntimeState,
};
use rune::rune_json::Value;
use rune::{Env, Runtime};
use rune_theme_codenomad::{
    layout::{self, Layout},
    status_panel,
};
use serde_json::json;
use std::collections::BTreeMap;

mod status;

fn count_key(node: &Value, key: &str) -> usize {
    let here = usize::from(node["key"].as_str() == Some(key));
    let kids: usize = node["children"]
        .as_array()
        .map(|children| children.iter().map(|c| count_key(c, key)).sum())
        .unwrap_or(0);
    here + kids
}

fn find_by_key<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node["key"].as_str() == Some(key) {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_by_key(child, key))
}

fn find_by_name<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
    if node["name"].as_str() == Some(name) {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_by_name(child, name))
}

fn find_status_badge<'a>(node: &'a Value, label: &str) -> Option<&'a Value> {
    if node["role"].as_str() == Some("status") && node["name"].as_str() == Some(label) {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_status_badge(child, label))
}

fn bounds(node: &Value) -> [f32; 4] {
    let arr = node["bounds"]
        .as_array()
        .unwrap_or_else(|| panic!("missing bounds on node {node}"));
    [
        arr[0].as_f64().unwrap() as f32,
        arr[1].as_f64().unwrap() as f32,
        arr[2].as_f64().unwrap() as f32,
        arr[3].as_f64().unwrap() as f32,
    ]
}

fn rects_overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    let eps = 0.5;
    a[0] + eps < b[0] + b[2]
        && b[0] + eps < a[0] + a[2]
        && a[1] + eps < b[1] + b[3]
        && b[1] + eps < a[1] + a[3]
}

#[test]
fn catalog_load_d18_global_only_localized_and_no_polling() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let target = Target::fixture(http.backend.clone(), "owned", Some("ses_1"));
        let mut rt = make_runtime(target);
        poll_frame(&mut rt, 0.0);

        let req_ses = http.accept().await;
        assert!(
            req_ses
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/ses_1 "),
            "{}",
            req_ses.header
        );
        req_ses.reply(200, session_json("ses_1", "/repo")).await;

        let req_cat = http.accept().await;
        assert!(
            req_cat
                .header
                .starts_with("GET /api/workspaces/owned/integrations?directory=%2Frepo "),
            "{}",
            req_cat.header
        );
        req_cat.reply(200, sample_catalog("/repo", "ok", 0)).await;
        settle_next(&mut rt, 0.05).await;

        let req_bind = http.accept().await;
        assert!(
            req_bind.header.starts_with(
                "GET /api/workspaces/owned/integrations/blender/binding?directory=%2Frepo&sessionID=ses_1 "
            ),
            "{}",
            req_bind.header
        );
        req_bind.reply(200, json!({ "state": "none" })).await;
        settle_next(&mut rt, 0.1).await;

        let (godot, figma) = {
            let LoadState::Ready(snapshot) = &rt.state.panel.load else {
                panic!("expected Ready snapshot");
            };
            assert!(snapshot.integrations[0].docs.is_some());
            assert!(snapshot.integrations[1].docs.is_none());
            (
                snapshot.integrations[1].clone(),
                snapshot.integrations[2].clone(),
            )
        };

        rt.update(|s, _| s.locale = "fr");
        rt.frame(0.12);
        let tree = rt.accessibility_json();
        assert!(tree_contains(&tree, "name", "Actualiser"), "{tree}");
        assert!(
            tree_contains(&tree, "name", "Ajouter une intégration"),
            "{tree}"
        );
        assert!(
            tree_contains(&tree, "description", "Global uniquement"),
            "{tree}"
        );
        rt.update(|s, _| s.locale = "en");
        rt.frame(0.14);

        rt.state.panel.set_scope("godot", IntegrationScope::Project);
        assert_eq!(
            rt.state.panel.selected_scope(&godot),
            IntegrationScope::Global
        );
        rt.state.panel.set_scope("figma", IntegrationScope::Project);
        assert_eq!(
            rt.state.panel.selected_scope(&figma),
            IntegrationScope::Project
        );

        rt.state.panel.request_catalog_install("godot");
        assert!(matches!(
            rt.state.panel.confirm,
            Some(PendingConfirm {
                install: super::Install::Catalog {
                    scope: IntegrationScope::Global,
                    ..
                },
                ..
            })
        ));
        rt.state.panel.decide_confirm(true);
        let req_install = http.accept().await;
        assert!(
            req_install.header.starts_with(
                "POST /api/workspaces/owned/integrations/godot/install?directory=%2Frepo "
            ),
            "{}",
            req_install.header
        );
        assert_eq!(req_install.body, json!({ "scope": "global" }));
        req_install
            .reply(
                200,
                json!({
                    "scope": "global",
                    "spec": "@neuralnomads/opencode-godot@^1.0.0",
                    "reloadPending": true
                }),
            )
            .await;
        settle_next(&mut rt, 0.2).await;
        assert_eq!(
            rt.state.panel.notice.as_ref().map(|n| n.text.as_str()),
            Some(with_locale("en", || {
                t("integrations.message.installRequested")
            }))
        );

        let req_refresh = http.accept().await;
        req_refresh
            .reply(200, sample_catalog("/repo", "ok", 0))
            .await;
        settle_next(&mut rt, 0.25).await;
        let req_bind2 = http.accept().await;
        req_bind2.reply(200, json!({ "state": "none" })).await;
        settle_next(&mut rt, 0.3).await;

        poll_frame(&mut rt, 10.0);
        poll_frame(&mut rt, 60.0);
        http.quiet().await;
    });
}

#[test]
fn stale_and_unavailable_catalogs_show_loading_retry_error_and_distinct_refresh_keys() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let target = Target::fixture(http.backend.clone(), "owned", Some("ses_1"));
        let mut rt = make_runtime(target);
        poll_frame(&mut rt, 0.0);

        http.accept()
            .await
            .reply(200, session_json("ses_1", "/repo"))
            .await;
        let mut stale = sample_catalog("/repo", "ok", 0);
        stale["catalog"] = json!({ "state": "stale", "fetchedAt": "2026-11-24T10:00:00Z" });
        http.accept().await.reply(200, stale).await;
        settle_next(&mut rt, 0.05).await;
        http.accept()
            .await
            .reply(200, json!({ "state": "none" }))
            .await;
        settle_next(&mut rt, 0.1).await;

        let loading_text = with_locale("en", || t("rune.loading"));
        let retry_text = with_locale("en", || t("integrations.error.retry"));

        // Refreshing a stale catalog shows loading status while the request is in flight.
        rt.state.panel.refresh();
        poll_frame(&mut rt, 0.2);
        let stale_refresh_ses = http.accept().await;
        let tree = rt.accessibility_json();
        assert!(
            tree_contains(&tree, "name", loading_text),
            "refreshing a stale catalog must show loading status: {tree}"
        );
        stale_refresh_ses
            .reply(200, session_json("ses_1", "/repo"))
            .await;
        http.accept().await.reply(500, json!({})).await;
        settle_next(&mut rt, 0.25).await;
        let tree = rt.accessibility_json();
        assert!(
            tree_contains(&tree, "name", retry_text),
            "refresh error must remain visible when catalog is stale: {tree}"
        );

        // Reload with CatalogState::Unavailable: header and catalog body use distinct refresh keys.
        rt.state.panel.refresh();
        poll_frame(&mut rt, 0.3);
        http.accept()
            .await
            .reply(200, session_json("ses_1", "/repo"))
            .await;
        let mut unavailable = sample_catalog("/repo", "ok", 0);
        unavailable["catalog"] = json!({ "state": "unavailable" });
        http.accept().await.reply(200, unavailable).await;
        settle_next(&mut rt, 0.35).await;
        http.accept()
            .await
            .reply(200, json!({ "state": "none" }))
            .await;
        settle_next(&mut rt, 0.38).await;
        let tree = rt.accessibility_json();
        assert_eq!(
            count_key(&tree, "integrations-panel-refresh"),
            1,
            "header must use its distinct integrations-panel-refresh key"
        );
        assert_eq!(
            count_key(&tree, "integrations-refresh"),
            1,
            "CatalogState::Unavailable must not emit duplicate integrations-refresh keys"
        );

        // Refreshing an unavailable catalog shows loading while in flight, then retry error on 500.
        rt.state.panel.refresh();
        poll_frame(&mut rt, 0.4);
        let unavail_refresh_ses = http.accept().await;
        let tree = rt.accessibility_json();
        assert!(
            tree_contains(&tree, "name", loading_text),
            "refreshing an unavailable catalog must show loading status: {tree}"
        );
        unavail_refresh_ses
            .reply(200, session_json("ses_1", "/repo"))
            .await;
        http.accept().await.reply(500, json!({})).await;
        settle_next(&mut rt, 0.45).await;
        let tree = rt.accessibility_json();
        assert!(
            tree_contains(&tree, "name", retry_text),
            "refresh error must surface when catalog is unavailable: {tree}"
        );
    });
}

#[test]
fn catalog_hides_info_tip_when_summary_is_empty() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let target = Target::fixture(http.backend.clone(), "owned", Some("ses_1"));
        let mut rt = make_runtime(target);
        poll_frame(&mut rt, 0.0);

        http.accept()
            .await
            .reply(200, session_json("ses_1", "/repo"))
            .await;
        let mut cat = sample_catalog("/repo", "ok", 0);
        cat["integrations"][1]["summary"] = json!({});
        http.accept().await.reply(200, cat).await;
        settle_next(&mut rt, 0.05).await;
        http.accept()
            .await
            .reply(200, json!({ "state": "none" }))
            .await;
        settle_next(&mut rt, 0.1).await;

        let tree = rt.accessibility_json();
        assert_eq!(
            count_key(&tree, "integration-info-godot"),
            0,
            "empty summary must not render an info tooltip button"
        );
        assert_eq!(count_key(&tree, "integration-info-figma"), 1);
    });
}

struct DialogHarness {
    snapshot: IntegrationsSnapshot,
    choices: ScopeChoices,
    locale: &'static str,
}

fn dialog_view(s: &DialogHarness, cx: &mut rune::Cx<DialogHarness>) -> rune::El {
    with_locale(s.locale, || {
        layout::render(cx, |_| {
            let mut layers = Vec::new();
            let body = catalog_body(
                CatalogView {
                    snapshot: Some(&s.snapshot),
                    unavailable: false,
                    reading: false,
                    writable: true,
                    project_available: true,
                    choices: &s.choices,
                    open_info: None,
                    open_picker: None,
                },
                &mut layers,
                |_: &mut DialogHarness| {},
                |_: &mut DialogHarness, _| {},
                |_: &mut DialogHarness, _, _| {},
                |_: &mut DialogHarness, _, _| {},
            );
            let dialog = status_panel::plugin_dialog(
                "integration-catalog-dialog",
                t("integrations.catalog.title"),
                None,
                None,
                body,
                |_: &mut DialogHarness, _| {},
            );
            layout::with_overlays(dialog, layers).locale_direction(s.locale)
        })
    })
}

fn catalog_entry(
    id: &str,
    display_name: &str,
    family: IntegrationFamily,
    summary: &str,
    app: &str,
    docs: &str,
) -> IntegrationView {
    IntegrationView {
        id: id.into(),
        display_name: display_name.into(),
        family,
        summary: BTreeMap::from([("en".into(), summary.into())]),
        app: IntegrationApp {
            name: app.into(),
            versions: None,
        },
        docs: Some(docs.into()),
        catalog_status: CatalogStatus::Stable,
        configured: false,
        plugin: IntegrationPlugin {
            declared: false,
            runtime: None,
            runtime_id: None,
        },
        ambiguous: false,
        scopes: Vec::new(),
        configured_sources: Vec::new(),
        configured_rules: Vec::new(),
        version: None,
        outdated: false,
        state: RuntimeState::Absent,
        status: None,
    }
}

fn layout_test_snapshot() -> IntegrationsSnapshot {
    IntegrationsSnapshot {
        directory: "/repo".into(),
        catalog_state: CatalogState::Fresh,
        fetched_at: Some("2026-11-24T10:00:00Z".into()),
        integrations: vec![
            catalog_entry(
                "godot",
                "OpenCode for Godot",
                IntegrationFamily::Native,
                "Control Godot editor",
                "Godot",
                "https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/godot",
            ),
            catalog_entry(
                "long-native",
                "OpenCode for Long Native Creative Studio Suite Integration",
                IntegrationFamily::Native,
                "Long integration summary",
                "Suite",
                "https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/long",
            ),
            catalog_entry(
                "figma",
                "OpenCode for Figma",
                IntegrationFamily::VendorMcp,
                "Inspect Figma files",
                "Figma",
                "https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/figma",
            ),
        ],
        ambiguous_sources: Vec::new(),
    }
}

#[test]
fn audit_prefs_ambiguous_catalog_is_not_all_installed() {
    let mut snapshot = layout_test_snapshot();
    snapshot.integrations.truncate(1);
    let entry = &mut snapshot.integrations[0];
    entry.configured = true;
    entry.ambiguous = true;
    entry.state = RuntimeState::NonConforming;
    let mut rt = Runtime::new(
        DialogHarness {
            snapshot,
            choices: ScopeChoices::default(),
            locale: "en",
        },
        dialog_view,
        (800.0, 620.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    assert!(find_by_key(&tree, "integration-install-godot").is_none());
    let installed = with_locale("en", || t("integrations.catalog.allInstalled"));
    assert!(!tree_contains(&tree, "name", installed), "{tree}");
    let non_conforming = with_locale("en", || t("integrations.state.nonConforming"));
    assert!(find_status_badge(&tree, non_conforming).is_some(), "{tree}");

    rt.update(|s, _| {
        let entry = &mut s.snapshot.integrations[0];
        entry.ambiguous = false;
        entry.plugin.declared = true;
        entry.state = RuntimeState::Inactive;
    });
    rt.frame(0.1);
    assert!(find_status_badge(&rt.accessibility_json(), installed).is_some());
}

fn assert_catalog_dialog_layout(locale: &'static str, viewport: (f32, f32), touch: bool) {
    let snapshot = layout_test_snapshot();
    let mut rt = Runtime::new(
        DialogHarness {
            snapshot,
            choices: ScopeChoices::default(),
            locale,
        },
        dialog_view,
        viewport,
        Env::new(false, 1.0),
    );
    rt.set_touch_controls(touch);
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let dialog = find_by_key(&tree, "integration-catalog-dialog")
        .unwrap_or_else(|| panic!("missing dialog for locale={locale} viewport={viewport:?}"));
    let dialog_b = bounds(dialog);
    assert!(
        dialog_b[0] >= -0.5 && dialog_b[0] + dialog_b[2] <= viewport.0 + 0.5,
        "dialog overflows viewport ({viewport:?}) for locale={locale} touch={touch}: {dialog_b:?}"
    );

    let rows = [
        ("godot", "OpenCode for Godot", IntegrationFamily::Native),
        (
            "long-native",
            "OpenCode for Long Native Creative Studio Suite Integration",
            IntegrationFamily::Native,
        ),
        ("figma", "OpenCode for Figma", IntegrationFamily::VendorMcp),
    ];

    for (id, name, family) in rows {
        let row_node = find_by_key(&tree, &format!("integration-catalog-{id}"))
            .unwrap_or_else(|| panic!("missing row {id} for locale={locale}"));
        let name_node = find_by_name(row_node, name)
            .unwrap_or_else(|| panic!("missing name '{name}' in row {id}: {row_node}"));
        let family_text = with_locale(locale, || super::family_label(family));
        let badge_node = find_status_badge(row_node, family_text)
            .unwrap_or_else(|| panic!("missing badge '{family_text}' in row {id}: {row_node}"));
        let info_node = find_by_key(row_node, &format!("integration-info-{id}"))
            .unwrap_or_else(|| panic!("missing info {id}"));
        let docs_node = find_by_key(row_node, &format!("integration-docs-{id}"))
            .unwrap_or_else(|| panic!("missing docs {id}"));
        let scope_node = find_by_key(row_node, &format!("integration-scope-{id}"))
            .or_else(|| find_by_key(row_node, &format!("integration-scope-{id}-trigger")))
            .unwrap_or_else(|| panic!("missing scope {id}: {row_node}"));
        let install_node = find_by_key(row_node, &format!("integration-install-{id}"))
            .unwrap_or_else(|| panic!("missing install {id}"));

        let name_b = bounds(name_node);
        let badge_b = bounds(badge_node);
        let info_b = bounds(info_node);
        let docs_b = bounds(docs_node);
        let scope_b = bounds(scope_node);
        let install_b = bounds(install_node);

        // Name must never be crushed and must fit inside the dialog.
        assert!(
            name_b[2] >= 40.0 && name_b[3] > 0.0,
            "name crushed for {id} locale={locale} viewport={viewport:?} touch={touch}: {name_b:?}"
        );
        for (label, rect) in [
            ("name", name_b),
            ("badge", badge_b),
            ("info", info_b),
            ("docs", docs_b),
            ("scope", scope_b),
            ("install", install_b),
        ] {
            assert!(
                rect[0] >= dialog_b[0] - 0.5
                    && rect[0] + rect[2] <= dialog_b[0] + dialog_b[2] + 0.5,
                "{label} overflows dialog {dialog_b:?} for {id} locale={locale} viewport={viewport:?} touch={touch}: {rect:?}"
            );
        }

        // Badge must never shrink below its label text or overlap info/docs.
        if let Some(badge_text) = badge_node["children"].as_array().and_then(|c| c.first()) {
            let text_b = bounds(badge_text);
            assert!(
                badge_b[2] + 0.5 >= text_b[2],
                "badge {badge_b:?} shrank below text {text_b:?} for {id} locale={locale}"
            );
        }
        // Every element in the row must be pairwise non-overlapping.
        let items = [
            ("name", name_b),
            ("badge", badge_b),
            ("info", info_b),
            ("docs", docs_b),
            ("scope", scope_b),
            ("install", install_b),
        ];
        for i in 0..items.len() {
            for j in (i + 1)..items.len() {
                let (la, ra) = items[i];
                let (lb, rb) = items[j];
                assert!(
                    !rects_overlap(ra, rb),
                    "{la} {ra:?} overlaps {lb} {rb:?} for {id} locale={locale} viewport={viewport:?} touch={touch}"
                );
            }
        }
        if touch {
            assert!(
                info_b[2] >= 39.5 && info_b[3] >= 39.5,
                "info button must meet touch target in touch mode: {info_b:?}"
            );
            assert!(
                docs_b[2] >= 39.5 && docs_b[3] >= 39.5,
                "docs button must meet touch target in touch mode: {docs_b:?}"
            );
        }
    }
}

#[test]
fn catalog_rows_wrap_without_overflow_or_badge_overlap_across_widths_locales_and_touch() {
    for locale in ["en", "de", "he", "ru", "ne"] {
        assert_catalog_dialog_layout(locale, (900.0, 700.0), false);
        assert_catalog_dialog_layout(locale, (360.0, 700.0), false);
    }
    assert_catalog_dialog_layout("en", (900.0, 700.0), true);
    assert_catalog_dialog_layout("en", (360.0, 700.0), true);
    assert_catalog_dialog_layout("de", (360.0, 700.0), true);
}
