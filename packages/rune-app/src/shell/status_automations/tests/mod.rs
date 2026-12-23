mod integration;
mod logic;
mod shell_settle;

use crate::{State, files::test_http::wait};
use codenomad_client::automations::{
    AutomationAction, AutomationOutcome, AutomationStatus, AutomationTrigger, SessionAutomation,
};
use rune::Tx;

fn sample_active(due_ms: Option<f64>) -> SessionAutomation {
    SessionAutomation {
        id: "aut_1".into(),
        name: "Check".into(),
        status: AutomationStatus::Active,
        trigger: AutomationTrigger::Every {
            every: "5 minutes".into(),
            tz: None,
        },
        tz: "UTC".into(),
        action: AutomationAction::Prompt {
            prompt: "Ping".into(),
            target_session: None,
            target_subagent: None,
            target_model: None,
        },
        run_count: 1,
        next_due_at: due_ms,
        last_run_at: None,
        last_outcome: None,
        last_output: None,
        expires: None,
        timeout: None,
        state_json: None,
        running: false,
        editable: false,
        expires_local: None,
        created_at: 1000.0,
        updated_at: 1000.0,
    }
}

async fn settle_list(s: &mut State) {
    settle_list_at(s, 1003.0).await;
}

async fn settle_list_at(s: &mut State, wall_ms: f64) {
    let p = &mut s.status_services.automations;
    let mut tx = Tx::default();
    wait(async {
        while p.read.is_some() {
            p.poll_at(wall_ms, false, &s.reads, &s.wake, &mut tx);
            tokio::task::yield_now().await;
        }
    })
    .await;
}

fn sample_shell(
    id: &str,
    status: AutomationStatus,
    last_outcome: Option<AutomationOutcome>,
    last_output: Option<&str>,
) -> SessionAutomation {
    SessionAutomation {
        id: id.into(),
        name: "Shell".into(),
        status,
        trigger: AutomationTrigger::Every {
            every: "5 minutes".into(),
            tz: None,
        },
        tz: "UTC".into(),
        action: AutomationAction::Shell {
            command: "npm test".into(),
        },
        run_count: 1,
        next_due_at: None,
        last_run_at: None,
        last_outcome,
        last_output: last_output.map(str::to_owned),
        expires: None,
        timeout: None,
        state_json: None,
        running: false,
        editable: false,
        expires_local: None,
        created_at: 1000.0,
        updated_at: 1000.0,
    }
}

fn active_shell_list() -> serde_json::Value {
    serde_json::json!({
        "status": "ok",
        "automations": [{
            "id": "aut_active",
            "name": "Shell",
            "status": "active",
            "trigger": { "type": "every", "every": "5 minutes" },
            "tz": "UTC",
            "action": { "type": "shell", "command": "npm test" },
            "runCount": 1,
            "createdAt": 1000.0,
            "updatedAt": 1000.0
        }]
    })
}
