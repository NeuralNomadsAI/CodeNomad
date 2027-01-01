use super::*;
use crate::missions::{ExecutionProfile, ModelRef};

mod configuration;
#[cfg(not(target_arch = "wasm32"))]
mod http_tests;
mod launch_policy;
mod views;

fn explicit_profile(agent: &str, provider: &str, model: &str) -> ExecutionProfile {
    ExecutionProfile {
        agent: Some(agent.into()),
        model: Some(ModelRef {
            provider_id: provider.into(),
            id: model.into(),
            variant: None,
        }),
    }
}

fn custom_profiles() -> Profiles {
    let profile = explicit_profile("build", "anthropic", "claude-sonnet");
    Profiles {
        coordinator: Some(profile.clone()),
        roles: Some(BTreeMap::from([("specialist".into(), profile)])),
    }
}

fn sample_summary(id: &str, status: Status, run_state: Option<RunState>) -> Summary {
    Summary {
        id: id.into(),
        parent_id: None,
        title: Some("Daily review".into()),
        objective: "Review open changes".into(),
        status,
        run_state,
        coordinator_session_id: "ses_coord_1".into(),
        updated_at: 1000.0,
        revision: 1,
        finish_sequence: None,
        task_count: Some(0),
        waiting_input: false,
    }
}

fn sample_configuration(when: Vec<LaunchCriterion>) -> CalendarConfiguration {
    CalendarConfiguration {
        title: Some("Daily review".into()),
        objective: Some("Review open changes".into()),
        notes: None,
        template: Some(Template::Custom),
        profiles: Some(custom_profiles()),
        profile_choices: None,
        task_mode: Some(TaskMode::Native),
        coordinator_session_id: None,
        parent_id: None,
        launch: Some(LaunchPolicy { when }),
        unattended: None,
    }
}

fn cron(expr: &str, zone: &str) -> LaunchCriterion {
    LaunchCriterion::Cron {
        expression: expr.into(),
        zone: zone.into(),
    }
}
