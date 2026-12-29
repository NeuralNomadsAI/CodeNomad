use super::{
    CreateMissionOutcome, CreatedMission, CreationReceipt, DeleteMissionOutcome,
    MissionPreferencesSnapshot, UpdateMissionOutcome,
};
use crate::{
    missions::{ExecutionProfile, ModelRef, directory::panel_id, lifecycle::LifecycleTarget},
    settings::missions::{normalize_mission_defaults, valid_mission_defaults},
};
use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::Value;

fn parse_created_mission(body: &Value) -> Option<CreatedMission> {
    let mission = body.get("mission")?;
    let id = mission.get("id")?.as_str()?.to_owned();
    if !panel_id(&id) {
        return None;
    }
    let revision = mission.get("revision").and_then(Value::as_u64).unwrap_or(1);
    let fresh = body
        .get("acknowledgement")
        .and_then(Value::as_str)
        .is_none_or(|ack| ack == "fresh");
    let lifecycle_target = (|| {
        let project = mission.get("projectID")?.as_str()?.to_owned();
        let canonical = mission.get("projectCanonical")?.as_str()?.to_owned();
        let coordinator = mission.get("coordinatorSessionId")?.as_str()?.to_owned();
        let coordinator_location =
            mission
                .get("actors")
                .and_then(Value::as_array)
                .and_then(|actors| {
                    actors.iter().find_map(|actor| {
                        if actor.get("kind").and_then(Value::as_str) == Some("coordinator")
                            && actor.get("sessionId").and_then(Value::as_str)
                                == Some(coordinator.as_str())
                        {
                            let loc = actor.get("location")?;
                            Some((
                                loc.get("directory")?.as_str()?.to_owned(),
                                loc.get("workspaceID")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                            ))
                        } else {
                            None
                        }
                    })
                });
        Some(LifecycleTarget {
            mission: id.clone(),
            project,
            canonical,
            coordinator,
            coordinator_location,
        })
    })();
    Some(CreatedMission {
        id,
        revision,
        fresh,
        lifecycle_target,
    })
}

fn error_code(body: &Value) -> Option<String> {
    body.get("code").and_then(Value::as_str).map(str::to_owned)
}

pub(crate) fn settle_create(status: StatusCode, body: &Value) -> CreateMissionOutcome {
    if status == StatusCode::UNAUTHORIZED {
        return CreateMissionOutcome::AuthExpired;
    }
    if status.is_success() {
        return parse_created_mission(body)
            .map(CreateMissionOutcome::Created)
            .unwrap_or(CreateMissionOutcome::Uncertain);
    }
    let code = error_code(body);
    match code.as_deref() {
        Some("creation-uncertain" | "creation-conflict") => CreateMissionOutcome::Uncertain,
        Some(
            "creation-capacity"
            | "creation-unavailable"
            | "creation-worktree-deleting"
            | "compare-models-required"
            | "compare-models-identical"
            | "invalid-input"
            | "request-conflict"
            | "revision-conflict"
            | "forbidden",
        ) => CreateMissionOutcome::Rejected { code },
        _ if matches!(
            status,
            StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
        ) =>
        {
            CreateMissionOutcome::Rejected {
                code: (status == StatusCode::FORBIDDEN).then(|| "forbidden".to_owned()),
            }
        }
        _ => CreateMissionOutcome::Uncertain,
    }
}

pub(crate) fn settle_creation_receipt(
    expected_request_id: &str,
    status: StatusCode,
    body: &Value,
) -> CreationReceipt {
    if status == StatusCode::UNAUTHORIZED {
        return CreationReceipt::AuthExpired;
    }
    if !status.is_success() {
        return CreationReceipt::Unknown;
    }
    if body.get("requestId").and_then(Value::as_str) != Some(expected_request_id) {
        return CreationReceipt::Unknown;
    }
    match body.get("state").and_then(Value::as_str) {
        Some("created") => parse_created_mission(body)
            .map(CreationReceipt::Created)
            .unwrap_or(CreationReceipt::Unknown),
        Some("rejected") => CreationReceipt::Rejected,
        Some("unknown") | _ => CreationReceipt::Unknown,
    }
}

pub(crate) fn settle_update(status: StatusCode, body: &Value) -> UpdateMissionOutcome {
    if status == StatusCode::UNAUTHORIZED {
        return UpdateMissionOutcome::AuthExpired;
    }
    if status.is_success() {
        if let Some(revision) = body
            .get("mission")
            .and_then(|m| m.get("revision"))
            .and_then(Value::as_u64)
        {
            return UpdateMissionOutcome::Saved { revision };
        }
        return UpdateMissionOutcome::Failed;
    }
    match status {
        StatusCode::FORBIDDEN => UpdateMissionOutcome::Forbidden,
        StatusCode::CONFLICT => match error_code(body).as_deref() {
            Some("request-conflict") => UpdateMissionOutcome::RequestConflict,
            Some("profiles-stale") => UpdateMissionOutcome::ProfilesStale,
            Some("session-selection-stale") => UpdateMissionOutcome::SessionSelectionStale,
            _ => UpdateMissionOutcome::Conflict,
        },
        _ => UpdateMissionOutcome::Failed,
    }
}

/// Normalizes OpenCode's live session selection (`""` and `"default"` variant map to `None`).
pub(crate) fn parse_session_selection(record: &Value) -> ExecutionProfile {
    let text = |value: &Value| {
        value
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let agent = record.get("agent").and_then(text);
    let model = record
        .get("model")
        .and_then(Value::as_object)
        .and_then(|m| {
            let provider_id = m.get("providerID").and_then(text)?;
            let id = m.get("id").and_then(text)?;
            let variant = m.get("variant").and_then(text).filter(|v| v != "default");
            Some(ModelRef {
                provider_id,
                id,
                variant,
            })
        });
    ExecutionProfile { agent, model }
}

pub(crate) fn settle_delete(status: StatusCode, body: &Value) -> DeleteMissionOutcome {
    if status == StatusCode::UNAUTHORIZED {
        return DeleteMissionOutcome::AuthExpired;
    }
    if status.is_success() {
        if body.get("deleted").and_then(Value::as_bool) == Some(true) {
            let pending = body
                .get("cleanup")
                .and_then(|c| c.get("pending"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let doc_pending = body
                .get("cleanup")
                .and_then(|c| c.get("documentPending"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            return if pending > 0 || doc_pending {
                DeleteMissionOutcome::PendingCleanup
            } else {
                DeleteMissionOutcome::Deleted
            };
        }
        return DeleteMissionOutcome::Unconfirmed;
    }
    match status {
        StatusCode::FORBIDDEN => DeleteMissionOutcome::Forbidden,
        // A 404 without these codes (an unavailable workspace) proves nothing about the Mission.
        StatusCode::NOT_FOUND => match error_code(body).as_deref() {
            Some("mission-not-found" | "mission-deleted") => DeleteMissionOutcome::Missing,
            _ => DeleteMissionOutcome::Unconfirmed,
        },
        StatusCode::CONFLICT => match error_code(body).as_deref() {
            Some("request-conflict") => DeleteMissionOutcome::RequestConflict,
            Some("control-pending") => DeleteMissionOutcome::ControlPending,
            Some("revision-conflict") => DeleteMissionOutcome::RevisionConflict,
            _ => DeleteMissionOutcome::Unconfirmed,
        },
        StatusCode::SERVICE_UNAVAILABLE => match error_code(body).as_deref() {
            Some("control-pending") => DeleteMissionOutcome::ControlPending,
            // `cleanup-pending` can precede the deletion itself: retry the same request.
            Some("cleanup-pending") => DeleteMissionOutcome::RetryPending,
            _ => DeleteMissionOutcome::Unconfirmed,
        },
        _ => DeleteMissionOutcome::Unconfirmed,
    }
}

pub(crate) fn parse_preferences_snapshot(body: &Value) -> MissionPreferencesSnapshot {
    let settings = &body["settings"];
    let raw_defaults = settings
        .get("missionProfileDefaults")
        .filter(|value| !value.is_null());
    MissionPreferencesSnapshot {
        delete_managed_sessions: bool::deserialize(&settings["missionDeleteSessions"])
            .unwrap_or(false),
        defaults: normalize_mission_defaults(raw_defaults),
        defaults_valid: valid_mission_defaults(raw_defaults),
    }
}
