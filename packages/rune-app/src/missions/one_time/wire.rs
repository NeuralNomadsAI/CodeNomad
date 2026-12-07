use super::ReadFieldError;
use codenomad_client::{
    backend::Backend,
    missions::{
        BodyDescriptor, ContentOutcome, ContentRefusal, ContentSelector, DeleteMissionOutcome,
        ExecutionProfile, MISSION_OBJECTIVE_MAX, MissionPreferencesSnapshot, ModelRef, Profiles,
        TaskMode, Template, content_digest,
    },
    settings::missions::{
        MissionExecution, MissionModelRef, MissionProfiles, MissionTaskMode, MissionTemplate,
    },
};
use std::collections::BTreeMap;

pub(super) async fn read_whole_field(
    backend: &Backend,
    project: &str,
    mission: &str,
    field: &str,
    allow_not_found: bool,
) -> Result<String, ReadFieldError> {
    read_field(backend, project, mission, field, allow_not_found, None).await
}

pub(in crate::missions) async fn read_brief_field(
    backend: &Backend,
    project: &str,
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
        read_field(
            backend,
            project,
            mission,
            field,
            false,
            Some(&descriptor.digest),
        )
        .await?
    };
    (text.encode_utf16().count() as u64 == descriptor.characters
        && content_digest(&text) == descriptor.digest)
        .then_some(text)
        .ok_or(ReadFieldError::Changed)
}

async fn read_field(
    backend: &Backend,
    project: &str,
    mission: &str,
    field: &str,
    allow_not_found: bool,
    digest: Option<&str>,
) -> Result<String, ReadFieldError> {
    const MAX_SLICES: usize = 64;
    let selector = ContentSelector::mission(field);
    let mut offset = 0u64;
    let mut expected_digest = digest.map(str::to_owned);
    let mut out = String::new();
    for _ in 0..MAX_SLICES {
        match backend
            .mission_content(
                project,
                mission,
                &selector,
                offset,
                expected_digest.as_deref(),
            )
            .await
        {
            Ok(ContentOutcome::Slice { slice, .. }) => {
                if expected_digest.is_none() {
                    expected_digest = Some(slice.digest.clone());
                }
                out.push_str(&slice.text);
                match slice.next {
                    Some(next) if next > offset => offset = next,
                    Some(_) => return Err(ReadFieldError::Failed),
                    None => return Ok(out),
                }
            }
            Ok(ContentOutcome::Refused {
                refusal: ContentRefusal::ContentNotFound,
                ..
            }) if allow_not_found && offset == 0 => return Ok(String::new()),
            Ok(ContentOutcome::Refused {
                refusal: ContentRefusal::ContentChanged,
                ..
            }) => return Err(ReadFieldError::Changed),
            Ok(ContentOutcome::Refused { .. }) | Err(_) => return Err(ReadFieldError::Failed),
            Ok(ContentOutcome::AuthExpired) => return Err(ReadFieldError::AuthExpired),
        }
    }
    Err(ReadFieldError::Failed)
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

pub(in crate::missions) fn to_settings_template(template: Template) -> MissionTemplate {
    match template {
        Template::Custom => MissionTemplate::Custom,
        Template::Debug => MissionTemplate::Debug,
        Template::Wayfinder => MissionTemplate::Wayfinder,
        Template::Delivery => MissionTemplate::Delivery,
        Template::Compare => MissionTemplate::Compare,
    }
}

pub(in crate::missions) fn to_settings_task_mode(mode: TaskMode) -> MissionTaskMode {
    match mode {
        TaskMode::Native => MissionTaskMode::Native,
        TaskMode::Independent => MissionTaskMode::Independent,
    }
}

pub(in crate::missions) fn default_task_mode(
    prefs: &MissionPreferencesSnapshot,
    template: Template,
) -> TaskMode {
    let target = to_settings_template(template);
    let specific = prefs
        .defaults
        .iter()
        .find(|d| {
            d.template
                == codenomad_client::settings::missions::MissionDefaultScope::Template(target)
        })
        .and_then(|d| d.task_mode);
    let base = prefs
        .defaults
        .iter()
        .find(|d| d.template == codenomad_client::settings::missions::MissionDefaultScope::All)
        .and_then(|d| d.task_mode);
    match specific.or(base) {
        Some(MissionTaskMode::Independent) => TaskMode::Independent,
        _ => TaskMode::Native,
    }
}

fn to_wire_exec(exec: &MissionExecution) -> ExecutionProfile {
    ExecutionProfile {
        agent: exec.agent.clone(),
        model: exec.model.as_ref().map(|m| ModelRef {
            provider_id: m.provider_id.clone(),
            id: m.id.clone(),
            variant: m.variant.clone(),
        }),
    }
}

pub(super) fn from_wire_profiles(profiles: &Profiles) -> MissionProfiles {
    let convert = |execution: &ExecutionProfile| MissionExecution {
        agent: execution.agent.clone(),
        model: execution.model.as_ref().map(|model| MissionModelRef {
            provider_id: model.provider_id.clone(),
            id: model.id.clone(),
            variant: model.variant.clone(),
        }),
    };
    MissionProfiles {
        coordinator: profiles.coordinator.as_ref().map(convert),
        roles: profiles
            .roles
            .iter()
            .flatten()
            .map(|(role, execution)| (role.clone(), convert(execution)))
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
