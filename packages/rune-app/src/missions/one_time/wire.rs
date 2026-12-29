use super::ReadFieldError;
use codenomad_client::{
    backend::Backend,
    missions::{
        BodyDescriptor, ContentOutcome, ContentSelector, DeleteMissionOutcome, ExecutionProfile,
        MISSION_OBJECTIVE_MAX, ModelRef, Profiles, Template,
    },
    settings::missions::{MissionExecution, MissionModelRef, MissionProfiles},
};
use std::collections::BTreeMap;

/// The Mission text whose length its latest read announced; another length means it changed.
pub(in crate::missions) async fn read_brief_field(
    backend: &Backend,
    mission: &str,
    field: &str,
    descriptor: &BodyDescriptor,
) -> Result<String, ReadFieldError> {
    if descriptor.characters > MISSION_OBJECTIVE_MAX as u64 {
        return Err(ReadFieldError::Failed);
    }
    let text = if descriptor.characters == 0 {
        String::new()
    } else {
        read_whole_field(backend, mission, field, true).await?
    };
    (text.encode_utf16().count() as u64 == descriptor.characters)
        .then_some(text)
        .ok_or(ReadFieldError::Changed)
}

pub(super) async fn read_whole_field(
    backend: &Backend,
    mission: &str,
    field: &str,
    allow_not_found: bool,
) -> Result<String, ReadFieldError> {
    let selector = ContentSelector::mission(field);
    match backend.mission_text(mission, &selector).await {
        Ok(ContentOutcome::Text { text, .. }) => Ok(text),
        Ok(ContentOutcome::Missing) if allow_not_found => Ok(String::new()),
        Ok(ContentOutcome::AuthExpired) => Err(ReadFieldError::AuthExpired),
        Ok(ContentOutcome::Missing) | Err(_) => Err(ReadFieldError::Failed),
    }
}
pub(super) fn create_error_key(code: Option<&str>) -> &'static str {
    match code {
        Some("compare-models-required") => "missions.compare.compare-models-required",
        Some("compare-models-identical") => "missions.compare.compare-models-identical",
        Some("creation-capacity") => "missions.control.creation.capacity",
        Some("creation-unavailable") => "missions.control.creation.unavailable",
        Some("creation-worktree-deleting") => "missions.control.creation.worktreeDeleting",
        Some("forbidden") => "missions.control.mutation.forbidden",
        Some("request-conflict") => "missions.control.mutation.requestConflict",
        _ => "missions.control.mutation.error",
    }
}

pub(super) fn delete_error_key(outcome: DeleteMissionOutcome) -> &'static str {
    match outcome {
        DeleteMissionOutcome::PendingCleanup | DeleteMissionOutcome::RetryPending => {
            "missions.cleanup.error.pending"
        }
        DeleteMissionOutcome::RevisionConflict => "missions.cleanup.error.revisionConflict",
        DeleteMissionOutcome::RequestConflict => "missions.cleanup.error.requestConflict",
        DeleteMissionOutcome::ControlPending => "missions.cleanup.error.controlPending",
        DeleteMissionOutcome::Forbidden => "missions.cleanup.error.forbidden",
        DeleteMissionOutcome::Missing => "missions.cleanup.error.missing",
        DeleteMissionOutcome::Deleted
        | DeleteMissionOutcome::AuthExpired
        | DeleteMissionOutcome::Unconfirmed => "missions.cleanup.error.unconfirmed",
    }
}

pub(in crate::missions) fn to_wire_exec(exec: &MissionExecution) -> ExecutionProfile {
    ExecutionProfile {
        agent: exec.agent.clone(),
        model: exec.model.as_ref().map(|m| ModelRef {
            provider_id: m.provider_id.clone(),
            id: m.id.clone(),
            variant: m.variant.clone(),
        }),
    }
}

pub(in crate::missions) fn from_wire_exec(execution: &ExecutionProfile) -> MissionExecution {
    MissionExecution {
        agent: execution.agent.clone(),
        model: execution.model.as_ref().map(|model| MissionModelRef {
            provider_id: model.provider_id.clone(),
            id: model.id.clone(),
            variant: model.variant.clone(),
        }),
    }
}

pub(super) fn from_wire_profiles(profiles: &Profiles) -> MissionProfiles {
    MissionProfiles {
        coordinator: profiles.coordinator.as_ref().map(from_wire_exec),
        roles: profiles
            .roles
            .iter()
            .flatten()
            .map(|(role, execution)| (role.clone(), from_wire_exec(execution)))
            .collect(),
    }
}

pub(in crate::missions) fn to_wire_profiles(
    template: Template,
    profiles: &MissionProfiles,
) -> Option<Profiles> {
    let coordinator = profiles.coordinator.as_ref().map(to_wire_exec);
    let allowed = template.allowed_roles();
    let mut roles = BTreeMap::new();
    for (role, exec) in &profiles.roles {
        if allowed.contains(&role.as_str()) {
            roles.insert(role.clone(), to_wire_exec(exec));
        }
    }
    if coordinator.is_none() && roles.is_empty() {
        return None;
    }
    Some(Profiles {
        coordinator,
        roles: (!roles.is_empty()).then_some(roles),
    })
}
