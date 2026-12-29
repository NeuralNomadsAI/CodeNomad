use super::super::{CreateDraft, Mode};
use super::{make_panel, poll_until, summary};
use crate::{files::test_http::Http, missions::directory::Panel};
use codenomad_client::{
    missions::{MapHeader, MissionMap, MissionPreferencesSnapshot, Template},
    settings::missions::{
        FieldChoice, MissionCatalog, ProfileAgent, ProfileModel, normalize_mission_models,
    },
};
use rune::{Env, Runtime, edit::TextEdit};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn defaults_with_coord(model_id: &str, variant: Option<&str>) -> Value {
    let mut coord = json!({
        "agent": "plan",
        "model": { "providerID": "p", "id": model_id }
    });
    if let Some(variant) = variant {
        coord["variant"] = json!(variant);
    }
    json!([{
        "template": "all",
        "profiles": {
            "coordinator": coord,
            "roles": {
                "specialist": {
                    "agent": "general",
                    "model": { "providerID": "p", "id": "task-m" },
                    "variant": "low"
                }
            }
        }
    }])
}

async fn answer_defaults(http: &Http, panel: &mut Panel, defaults: Value) {
    let req = http.accept().await;
    assert!(
        req.header.starts_with("GET /api/storage/config/ui "),
        "expected prefs GET, got: {}",
        req.header
    );
    req.reply(
        200,
        json!({ "settings": { "missionProfileDefaults": defaults } }),
    )
    .await;
    poll_until(panel, |p| {
        !p.one_time.prefs_loading && p.one_time.prefs_loaded
    })
    .await;
}

fn edit_snapshot(
    id: &str,
    title: &str,
    profiles: Option<Value>,
    profile_choices: Option<Value>,
    session_id: &str,
    dedicated: bool,
    sync_pending: bool,
) -> crate::missions::detail::Snapshot {
    let mut root = json!({
        "id": id,
        "projectID": "project",
        "projectCanonical": "/fixture",
        "title": title,
        "excerpt": title,
        "template": "custom",
        "status": "active",
        "runState": "running",
        "edit": { "title": title, "status": "running", "inProgress": true },
        "coordinatorSessionId": session_id,
        "hasRecordedSession": true,
        "coordinatorDedicated": dedicated,
        "coordinatorSyncPending": sync_pending,
        "revision": 3,
        "bodies": { "objective": { "characters": 0 } }
    });
    if let Some(profiles) = profiles {
        root["profiles"] = profiles;
    }
    if let Some(choices) = profile_choices {
        root["profileChoices"] = choices;
    }
    let header: MapHeader = serde_json::from_value(json!({ "root": root })).unwrap();
    crate::missions::detail::Snapshot::new(MissionMap {
        header,
        tasks: vec![],
        reports: vec![],
        through: 2.0,
    })
}

fn sample_catalog() -> MissionCatalog {
    MissionCatalog {
        directory: "/fixture".into(),
        agents: vec![
            ProfileAgent {
                id: "plan".into(),
                name: "Plan".into(),
                description: String::new(),
                mode: "primary".into(),
                hidden: false,
            },
            ProfileAgent {
                id: "build".into(),
                name: "Build".into(),
                description: String::new(),
                mode: "primary".into(),
                hidden: false,
            },
        ],
        models: vec![
            ProfileModel {
                provider_id: "p".into(),
                provider_name: "Provider".into(),
                id: "sonnet".into(),
                name: "Sonnet".into(),
                variants: vec!["low".into(), "high".into()],
            },
            ProfileModel {
                provider_id: "p".into(),
                provider_name: "Provider".into(),
                id: "manual".into(),
                name: "Manual".into(),
                variants: vec!["low".into()],
            },
            ProfileModel {
                provider_id: "p".into(),
                provider_name: "Provider".into(),
                id: "beta".into(),
                name: "Beta".into(),
                variants: vec!["low".into()],
            },
        ],
        all_model_names: BTreeMap::new(),
    }
}

fn render_panel(
    panel: Panel,
) -> Runtime<(
    Panel,
    TextEdit,
    std::rc::Rc<std::cell::RefCell<crate::settings::Preferences>>,
)> {
    Runtime::new(
        (
            panel,
            TextEdit::new(""),
            crate::settings::fixture_model_preferences(json!({})),
        ),
        |s, _| {
            crate::strings::with_locale("en", || {
                crate::missions::panel_body_with_model_prefs(
                    &s.0,
                    |s: &mut (
                        Panel,
                        TextEdit,
                        std::rc::Rc<std::cell::RefCell<crate::settings::Preferences>>,
                    )| (Some(&mut s.0), &mut s.1),
                    None,
                    None,
                    false,
                    |_, _| {},
                    crate::missions::ModelAccess {
                        preferences: s.2.clone(),
                        open_providers: |_, _| {},
                    },
                )
            })
        },
        (420.0, 1400.0),
        Env::new(true, 1.0),
    )
}

#[test]
fn reopening_create_and_edit_refreshes_stale_preferences() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);

        panel.open_create_mission();
        answer_defaults(&http, &mut panel, defaults_with_coord("alpha", Some("low"))).await;
        assert_eq!(
            panel
                .one_time
                .create_draft_mut()
                .unwrap()
                .execution_for("coordinator")
                .and_then(|e| e.model)
                .map(|m| m.id)
                .as_deref(),
            Some("alpha")
        );

        panel.one_time.close();
        panel.open_create_mission();
        answer_defaults(&http, &mut panel, defaults_with_coord("beta", Some("high"))).await;
        assert_eq!(
            panel
                .one_time
                .create_draft_mut()
                .unwrap()
                .execution_for("coordinator")
                .and_then(|e| e.model)
                .map(|m| m.id)
                .as_deref(),
            Some("beta")
        );

        panel.one_time.close();
        panel.detail.snapshot = Some(edit_snapshot(
            "msn_edit",
            "Edit",
            Some(
                json!({ "coordinator": { "agent": "plan", "model": { "providerID": "p", "id": "alpha" } } }),
            ),
            Some(json!({})),
            "ses_shared",
            false,
            false,
        ));
        panel.open_edit_mission("msn_edit");
        answer_defaults(&http, &mut panel, defaults_with_coord("gamma", None)).await;
        let Some(Mode::Edit(edit)) = &panel.one_time.mode else {
            panic!("expected edit mode");
        };
        assert_eq!(
            edit.form
                .execution_for("coordinator")
                .and_then(|e| e.model)
                .map(|m| m.id)
                .as_deref(),
            Some("gamma")
        );
    });
}

#[test]
fn create_inherits_model_when_only_agent_changes_and_freeze_materializes_values() {
    let prefs = MissionPreferencesSnapshot::from_ui_config(&json!({
        "settings": { "missionProfileDefaults": defaults_with_coord("sonnet", Some("high")) }
    }));
    let mut draft = CreateDraft::new(&prefs);
    draft.objective = TextEdit::new("Ship feature");
    draft.set_role_agent_choice("coordinator", FieldChoice::Value("build".into()), &prefs);
    assert!(draft.choices.coordinator.model.is_inherit());
    assert_eq!(
        draft
            .execution_for("coordinator")
            .and_then(|e| e.model)
            .map(|m| (m.id, m.variant)),
        Some(("sonnet".into(), Some("high".into())))
    );
    let req = draft.build_request().unwrap();
    let wire = serde_json::to_value(&req).unwrap();
    assert_eq!(
        wire["profileChoices"],
        json!({ "coordinator": { "agent": "build" } })
    );
    assert_eq!(wire["profiles"]["coordinator"]["model"]["id"], "sonnet");

    let catalog = sample_catalog();
    let sonnet_only_low = vec![ProfileModel {
        variants: vec!["low".into()],
        ..catalog.models[0].clone()
    }];
    draft.freeze_choices(&prefs, &sonnet_only_low);
    assert!(!draft.choices.has_inheriting_field(Template::Custom));
    assert_eq!(
        draft.choices.coordinator.agent,
        FieldChoice::Value("build".into())
    );
    assert_eq!(draft.choices.coordinator.variant, FieldChoice::Default);
}

#[test]
fn edit_drifted_header_resave_and_stale_conflicts_preserve_user_edits() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.one_time.catalog = Some(sample_catalog());
        panel.summaries = vec![summary("msn_1", "Alpha", 3)];
        panel.detail.snapshot = Some(edit_snapshot(
            "msn_1",
            "Alpha",
            Some(json!({
                "coordinator": { "agent": "plan", "model": { "providerID": "p", "id": "alpha" } }
            })),
            Some(json!({})),
            "ses_ded",
            true,
            true,
        ));
        panel.selected = Some("msn_1".into());
        panel.open_edit_mission("msn_1");

        let mut got_prefs = false;
        let mut got_session = false;
        while !got_prefs || !got_session {
            let req = http.accept().await;
            if req.header.starts_with("GET /api/storage/config/ui ") {
                got_prefs = true;
                req.reply(
                    200,
                    json!({ "settings": { "missionProfileDefaults": defaults_with_coord("beta", None) } }),
                )
                .await;
            } else if req
                .header
                .starts_with("GET /workspaces/fixture/instance/api/session/ses_ded ")
            {
                got_session = true;
                req.reply(
                    200,
                    json!({
                        "agent": "plan",
                        "model": { "providerID": "p", "id": "manual", "variant": "default" }
                    }),
                )
                .await;
            } else {
                panic!("unexpected request: {}", req.header);
            }
        }
        poll_until(&mut panel, |p| {
            matches!(&p.one_time.mode, Some(Mode::Edit(d)) if d.live_coordinator_loaded && p.one_time.prefs_loaded)
        })
        .await;

        let Some(Mode::Edit(edit)) = &mut panel.one_time.mode else {
            panic!("expected edit mode");
        };
        edit.form.objective = TextEdit::new("Keep this objective");

        let mut rt = render_panel(panel);
        rt.frame(0.0);
        let tree = rt.accessibility_json().to_string();
        assert!(
            tree.contains("Manual") && tree.contains("→") && tree.contains("Beta"),
            "{tree}"
        );
        panel = rt.state.0;

        panel.submit_one_time();
        let patch1 = http.accept().await;
        assert!(
            patch1
                .header
                .starts_with("PATCH /api/workspaces/fixture/missions/msn_1 ")
        );
        let first_id = patch1.body["requestId"].as_str().unwrap().to_owned();
        assert_eq!(patch1.body["profileChoices"], json!({}));
        assert_eq!(
            patch1.body["expectedResolvedCoordinator"]["model"]["id"],
            "beta"
        );
        assert_eq!(patch1.body["expectedCoordinator"]["model"]["id"], "manual");
        patch1.reply(409, json!({ "code": "profiles-stale" })).await;
        poll_until(&mut panel, |p| {
            !p.one_time.busy
                && p.one_time.prefs_loading
                && p.one_time.error == Some("missions.control.profiles.staleDefaults")
        })
        .await;
        let prefs_reload = http.accept().await;
        assert!(
            prefs_reload
                .header
                .starts_with("GET /api/storage/config/ui ")
        );
        prefs_reload
            .reply(
                200,
                json!({ "settings": { "missionProfileDefaults": defaults_with_coord("beta", None) } }),
            )
            .await;
        poll_until(&mut panel, |p| {
            !p.one_time.busy
                && !p.one_time.prefs_loading
                && p.one_time.error == Some("missions.control.profiles.staleDefaults")
        })
        .await;
        assert_eq!(
            panel.one_time.form_mut().unwrap().objective.text,
            "Keep this objective"
        );

        panel.submit_one_time();
        let patch2 = http.accept().await;
        let second_id = patch2.body["requestId"].as_str().unwrap().to_owned();
        assert_ne!(first_id, second_id);
        patch2
            .reply(409, json!({ "code": "session-selection-stale" }))
            .await;
        poll_until(&mut panel, |p| {
            !p.one_time.busy && p.one_time.error == Some("missions.control.profiles.staleSession")
        })
        .await;
        let session_reload = http.accept().await;
        assert!(
            session_reload
                .header
                .starts_with("GET /workspaces/fixture/instance/api/session/ses_ded ")
        );
        session_reload
            .reply(
                200,
                json!({ "agent": "plan", "model": { "providerID": "p", "id": "beta" } }),
            )
            .await;
        poll_until(&mut panel, |p| {
            !p.one_time.busy
                && p.one_time.error == Some("missions.control.profiles.staleSession")
                && matches!(
                    &p.one_time.mode,
                    Some(Mode::Edit(d))
                        if d.live_coordinator
                            .as_ref()
                            .and_then(|c| c.model.as_ref())
                            .map(|m| m.id.as_str())
                            == Some("beta")
                )
        })
        .await;
        assert_eq!(
            panel.one_time.form_mut().unwrap().objective.text,
            "Keep this objective"
        );
    });
}

#[test]
fn legacy_edit_preserves_profiles_and_shared_coordinator_shows_note() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.one_time.prefs_loaded = true;
        panel.one_time.catalog = Some(sample_catalog());
        panel.summaries = vec![summary("msn_old", "Old", 3)];
        panel.detail.snapshot = Some(edit_snapshot(
            "msn_old",
            "Old",
            Some(json!({ "coordinator": { "agent": "plan" } })),
            None,
            "ses_shared",
            false,
            false,
        ));
        panel.open_edit_mission("msn_old");
        let Some(Mode::Edit(edit)) = &mut panel.one_time.mode else {
            panic!("expected edit mode");
        };
        assert!(!edit.form.uses_choices);
        assert_eq!(edit.form.choices.coordinator.model, FieldChoice::Default);
        assert!(edit.has_recorded_session && !edit.coordinator_dedicated);
        edit.form.objective = TextEdit::new("Edited objective");
        edit.form.title = TextEdit::new("Renamed");
        let req = edit.build_request().unwrap();
        let wire = serde_json::to_value(&req).unwrap();
        assert_eq!(wire["title"], "Renamed");
        assert!(wire.get("profiles").is_none());
        assert!(wire.get("profileChoices").is_none());

        edit.form.profiles_open = true;
        let mut rt = render_panel(panel);
        rt.frame(0.0);
        assert!(rt.find("mission-one-time-shared-coordinator").is_some());
        assert!(rt.find("mission-one-time-profiles-freeze").is_some());
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("Native default")
        );
    });
}

#[test]
fn empty_brief_stays_inheriting() {
    let prefs = MissionPreferencesSnapshot::from_ui_config(&json!({
        "settings": { "missionProfileDefaults": defaults_with_coord("sonnet", Some("low")) }
    }));
    let models = normalize_mission_models(Some(&json!([{
        "version": 1,
        "id": "004633fb-53c4-477c-8b01-4cc5c177724b",
        "name": "Empty profiles brief",
        "objective": "Run default",
        "notes": "",
        "template": "custom",
        "profiles": {}
    }])));
    let mut draft = CreateDraft::new(&prefs);
    draft.apply_brief(models[0].clone(), &prefs);
    assert!(!draft.profiles_custom);
    assert!(!draft.choices.has_any());
    assert!(draft.brief().profiles.is_none());
    assert_eq!(
        draft
            .execution_for("coordinator")
            .and_then(|e| e.model)
            .map(|m| m.id)
            .as_deref(),
        Some("sonnet")
    );
}

#[test]
fn form_opens_prompt_agent_and_thinking_pickers_and_freezes() {
    let rt_io = tokio::runtime::Runtime::new().unwrap();
    let http = rt_io.block_on(Http::new());
    let mut panel = make_panel(&http);
    panel.one_time.prefs_loaded = true;
    panel.one_time.prefs = MissionPreferencesSnapshot::from_ui_config(&json!({
        "settings": { "missionProfileDefaults": defaults_with_coord("sonnet", Some("low")) }
    }));
    panel.one_time.catalog = Some(sample_catalog());
    let mut draft = CreateDraft::new(&panel.one_time.prefs);
    draft.profiles_open = true;
    panel.one_time.mode = Some(Mode::Create(Box::new(draft)));

    let mut rt = render_panel(panel);
    rt.frame(0.0);
    rt.click("mission-one-time-agent-coordinator-trigger");
    rt.frame(0.02);
    assert!(rt.find("mission-form-agent-menu").is_some());
    rt.click("agent-option-build");
    rt.frame(0.02);

    rt.click("mission-one-time-variant-coordinator-trigger");
    rt.frame(0.02);
    assert!(rt.find("mission-form-thinking-menu").is_some());
    rt.click("thinking-option-1");
    rt.frame(0.02);

    let draft = rt.state.0.one_time.create_draft_mut().unwrap();
    assert_eq!(
        draft.choices.coordinator.agent,
        FieldChoice::Value("build".into())
    );
    assert!(draft.choices.coordinator.model.is_inherit());
    assert_eq!(
        draft.choices.coordinator.variant,
        FieldChoice::Value("high".into())
    );

    rt.click("mission-one-time-profiles-freeze");
    rt.frame(0.02);
    assert!(
        !rt.state
            .0
            .one_time
            .create_draft_mut()
            .unwrap()
            .choices
            .has_inheriting_field(Template::Custom)
    );
}

#[test]
fn round_one_review_fixes_hold_across_thinking_legacy_template_brief_and_loading_header() {
    crate::platform::block_on(async {
        // 1. Legacy Edit without model hides Thinking picker (never enabled with no model).
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.one_time.prefs_loaded = true;
        panel.one_time.catalog = Some(sample_catalog());
        panel.detail.snapshot = Some(edit_snapshot(
            "msn_legacy",
            "Legacy",
            Some(json!({ "coordinator": { "agent": "plan" } })),
            None,
            "ses_shared",
            false,
            false,
        ));
        panel.open_edit_mission("msn_legacy");
        let Some(Mode::Edit(edit)) = &mut panel.one_time.mode else {
            panic!("expected edit mode");
        };
        edit.form.profiles_open = true;
        let mut rt = render_panel(panel);
        rt.frame(0.0);
        assert!(
            rt.find("mission-one-time-variant-coordinator-trigger")
                .is_none()
        );

        // 2. Switching template on a legacy Mission keeps new playbook roles inheriting.
        let prefs = MissionPreferencesSnapshot::from_ui_config(&json!({
            "settings": { "missionProfileDefaults": defaults_with_coord("sonnet", Some("low")) }
        }));
        let Some(Mode::Edit(edit)) = &mut rt.state.0.one_time.mode else {
            panic!("expected edit mode");
        };
        edit.form.set_template(Template::Debug, &prefs);
        assert_eq!(
            edit.form.choices.coordinator.agent,
            FieldChoice::Value("plan".into())
        );
        assert!(
            edit.form
                .choices
                .role_or_default("diagnostician")
                .model
                .is_inherit()
        );
        assert_eq!(
            edit.form
                .execution_for("diagnostician")
                .and_then(|e| e.model)
                .map(|m| m.id)
                .as_deref(),
            Some("task-m")
        );

        // 3. Partial brief omitting `coordinator` keeps coordinator inheriting Global.
        let models = normalize_mission_models(Some(&json!([{
            "version": 1,
            "id": "004633fb-53c4-477c-8b01-4cc5c177724c",
            "name": "Partial role brief",
            "objective": "Run debug",
            "notes": "",
            "template": "debug",
            "profiles": { "roles": { "diagnostician": { "agent": "general" } } }
        }])));
        let mut draft = CreateDraft::new(&prefs);
        draft.apply_brief(models[0].clone(), &prefs);
        assert!(draft.choices.coordinator.agent.is_inherit());
        assert!(draft.choices.coordinator.model.is_inherit());
        assert_eq!(
            draft
                .execution_for("coordinator")
                .and_then(|e| e.model)
                .map(|m| m.id)
                .as_deref(),
            Some("sonnet")
        );
        assert_eq!(
            draft.choices.role_or_default("diagnostician").agent,
            FieldChoice::Value("general".into())
        );
        assert!(
            draft
                .choices
                .role_or_default("diagnostician")
                .model
                .is_inherit()
        );

        // 4. Before preferences finish loading, Edit header does not flash `→ None`.
        let mut loading_panel = make_panel(&http);
        loading_panel.one_time.catalog = Some(sample_catalog());
        loading_panel.detail.snapshot = Some(edit_snapshot(
            "msn_wait",
            "Waiting",
            Some(
                json!({ "coordinator": { "agent": "plan", "model": { "providerID": "p", "id": "sonnet" } } }),
            ),
            Some(json!({})),
            "ses_shared",
            false,
            false,
        ));
        loading_panel.open_edit_mission("msn_wait");
        let mut rt_wait = render_panel(loading_panel);
        rt_wait.frame(0.0);
        let tree = rt_wait.accessibility_json().to_string();
        assert!(
            tree.contains("Sonnet") && !tree.contains("→ None"),
            "{tree}"
        );
    });
}
