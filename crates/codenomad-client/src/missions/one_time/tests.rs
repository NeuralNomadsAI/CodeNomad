use super::*;
use crate::missions::{ExecutionProfile, ModelRef};
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn sample_model(provider: &str, id: &str) -> ExecutionProfile {
    ExecutionProfile {
        agent: None,
        model: Some(ModelRef {
            provider_id: provider.into(),
            id: id.into(),
            variant: None,
        }),
    }
}

#[test]
fn create_request_validates_fields_and_compare_distinct_models() {
    let mut req = CreateMissionRequest {
        request_id: "req-1".into(),
        objective: "Ship feature".into(),
        title: Some("Ship feature".into()),
        notes: Some("Keep it simple".into()),
        template: Template::Custom,
        profiles: None,
        profile_choices: None,
        task_mode: Some(TaskMode::Native),
        directory: None,
        parent_id: None,
        unattended: None,
    };
    req.validate().unwrap();
    let raw_root = serde_json::to_value(&req).unwrap();
    assert!(raw_root.get("parentID").is_none());

    req.parent_id = Some("msn_parent_1".into());
    req.validate().unwrap();
    let raw_child = serde_json::to_value(&req).unwrap();
    assert_eq!(raw_child["parentID"], "msn_parent_1");

    req.parent_id = Some(String::new());
    assert!(req.validate().is_err());
    req.parent_id = None;

    req.objective = "   ".into();
    assert!(req.validate().is_err());
    req.objective = "Ship feature".into();
    req.title = Some("Line 1\nLine 2".into());
    assert!(req.validate().is_err());
    req.title = Some("A".repeat(MISSION_TITLE_MAX + 1));
    assert!(req.validate().is_err());
    req.title = None;

    // Compare requires distinct model-a and model-b.
    req.template = Template::Compare;
    assert!(req.validate().is_err());
    req.profiles = Some(Profiles {
        coordinator: None,
        roles: Some(BTreeMap::from([
            ("model-a".into(), sample_model("anthropic", "claude-opus")),
            ("model-b".into(), sample_model("anthropic", "claude-opus")),
        ])),
    });
    assert!(req.validate().is_err());
    req.profiles = Some(Profiles {
        coordinator: None,
        roles: Some(BTreeMap::from([
            ("model-a".into(), sample_model("anthropic", "claude-opus")),
            ("model-b".into(), sample_model("openai", "gpt-5")),
        ])),
    });
    req.validate().unwrap();
}

#[test]
fn settle_create_update_delete_and_preferences_decode_wire_shapes() {
    let created = settle_create(
        StatusCode::OK,
        &json!({
            "acknowledgement": "fresh",
            "mission": {
                "id": "msn_123",
                "revision": 1,
                "projectID": "prj_1",
                "projectCanonical": "/repo",
                "coordinatorSessionId": "ses_coord",
                "actors": [{
                    "kind": "coordinator",
                    "sessionId": "ses_coord",
                    "location": { "directory": "/repo" }
                }]
            }
        }),
    );
    let CreateMissionOutcome::Created(c) = created else {
        panic!("expected Created");
    };
    assert_eq!(c.id, "msn_123");
    assert!(c.fresh);
    assert!(c.lifecycle_target.is_some());

    assert_eq!(
        settle_create(
            StatusCode::BAD_REQUEST,
            &json!({"code": "compare-models-identical", "error": "identical"})
        ),
        CreateMissionOutcome::Rejected {
            code: Some("compare-models-identical".into())
        }
    );
    assert_eq!(
        settle_create(
            StatusCode::CONFLICT,
            &json!({"code": "creation-uncertain", "error": "uncertain"})
        ),
        CreateMissionOutcome::Uncertain
    );
    assert_eq!(
        settle_create(
            StatusCode::CONFLICT,
            &json!({"code": "creation-conflict", "error": "conflict"})
        ),
        CreateMissionOutcome::Uncertain
    );
    assert_eq!(
        settle_create(StatusCode::CONFLICT, &json!({})),
        CreateMissionOutcome::Uncertain
    );
    assert_eq!(
        settle_create(
            StatusCode::SERVICE_UNAVAILABLE,
            &json!({"code": "creation-capacity"})
        ),
        CreateMissionOutcome::Rejected {
            code: Some("creation-capacity".into())
        }
    );
    assert_eq!(
        settle_delete(
            StatusCode::SERVICE_UNAVAILABLE,
            &json!({"code": "control-pending"})
        ),
        DeleteMissionOutcome::ControlPending
    );
    assert_eq!(
        settle_delete(StatusCode::CONFLICT, &json!({})),
        DeleteMissionOutcome::Unconfirmed
    );
    assert_eq!(
        settle_update(StatusCode::OK, &json!({"mission": {"revision": 4}})),
        UpdateMissionOutcome::Saved { revision: 4 }
    );
    assert_eq!(
        settle_update(StatusCode::CONFLICT, &json!({"code": "request-conflict"})),
        UpdateMissionOutcome::RequestConflict
    );
    assert_eq!(
        settle_delete(StatusCode::OK, &json!({"deleted": true})),
        DeleteMissionOutcome::Deleted
    );
    assert_eq!(
        settle_delete(
            StatusCode::OK,
            &json!({"deleted": true, "cleanup": {"pending": 2}})
        ),
        DeleteMissionOutcome::PendingCleanup
    );
    assert_eq!(
        settle_delete(StatusCode::CONFLICT, &json!({"code": "control-pending"})),
        DeleteMissionOutcome::ControlPending
    );
    let prefs = parse_preferences_snapshot(&json!({
        "settings": { "missionDeleteSessions": true }
    }));
    assert!(prefs.delete_managed_sessions);
    assert!(prefs.defaults_valid);

    assert_eq!(
        settle_creation_receipt(
            "req-1",
            StatusCode::OK,
            &json!({"requestId": "req-1", "state": "unknown"})
        ),
        CreationReceipt::Unknown
    );
    assert_eq!(
        settle_creation_receipt(
            "req-1",
            StatusCode::OK,
            &json!({"requestId": "req-1", "state": "rejected"})
        ),
        CreationReceipt::Rejected
    );
    assert_eq!(
        settle_creation_receipt(
            "req-1",
            StatusCode::OK,
            &json!({"requestId": "req-other", "state": "rejected"})
        ),
        CreationReceipt::Unknown
    );
    assert!(matches!(
        settle_creation_receipt(
            "req-1",
            StatusCode::OK,
            &json!({
                "requestId": "req-1",
                "state": "created",
                "mission": { "id": "msn_9", "revision": 1 }
            })
        ),
        CreationReceipt::Created(CreatedMission { id, .. }) if id == "msn_9"
    ));
    assert_eq!(
        settle_creation_receipt("req-1", StatusCode::UNAUTHORIZED, &Value::Null),
        CreationReceipt::AuthExpired
    );
    assert_eq!(
        settle_update(StatusCode::CONFLICT, &json!({"code": "profiles-stale"})),
        UpdateMissionOutcome::ProfilesStale
    );
    assert_eq!(
        settle_update(
            StatusCode::CONFLICT,
            &json!({"code": "session-selection-stale"})
        ),
        UpdateMissionOutcome::SessionSelectionStale
    );
}

#[test]
fn session_selection_and_profile_choice_fields_match_server_contract() {
    assert_eq!(
        parse_session_selection(&json!({
            "agent": "  plan ",
            "model": { "providerID": "anthropic", "id": "claude", "variant": "default" }
        })),
        ExecutionProfile {
            agent: Some("plan".into()),
            model: Some(ModelRef {
                provider_id: "anthropic".into(),
                id: "claude".into(),
                variant: None,
            }),
        }
    );
    assert_eq!(
        parse_session_selection(
            &json!({ "agent": "   ", "model": { "providerID": "", "id": "x" } })
        ),
        ExecutionProfile::default()
    );
    let mut update = UpdateMissionRequest::new(2, "Obj".into(), None).unwrap();
    update.profile_choices = Some(Default::default());
    update.expected_coordinator = Some(ExecutionProfile::default());
    update.expected_resolved_coordinator = Some(sample_model("p", "m"));
    let wire = serde_json::to_value(&update).unwrap();
    assert_eq!(wire["profileChoices"], json!({}));
    assert_eq!(wire["expectedCoordinator"], json!({}));
    assert_eq!(
        wire["expectedResolvedCoordinator"],
        json!({"model": {"providerID": "p", "id": "m"}})
    );
}
