use super::super::{
    AutomationsPanel,
    model::{self, TimerDecision},
};
use super::{sample_active, sample_shell};
use crate::{backend::Backend, files::test_http::Http, platform};
use codenomad_client::automations::{
    Action, AutomationAction, AutomationOutcome, AutomationStatus, AutomationTrigger,
    DeleteDoneOutcome, ListOutcome, MutationOutcome,
};
use rune::Tx;
use std::time::Duration;

#[test]
fn bind_preserves_online_and_visible_across_session_switches() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut panel = AutomationsPanel::default();
        panel.online(true);
        panel.show(true);
        let mut b1 = http.backend.clone();
        b1.session = "ses_alpha".into();
        panel.bind(&b1);
        assert!(panel.online, "bind must preserve online state");
        assert!(panel.visible, "bind must preserve visible state");
        assert!(panel.dirty, "bind on new session must mark dirty");

        panel.dirty = false;
        let mut b2 = http.backend.clone();
        b2.session = "ses_beta".into();
        panel.bind(&b2);
        assert!(
            panel.online,
            "switching sessions must keep online=true so reads fire immediately"
        );
        assert!(panel.visible);
        assert!(panel.dirty);
    });
}

#[test]
fn due_refresh_triggers_after_grace_and_caps_retries() {
    let mut panel = AutomationsPanel::default();
    panel.items = vec![sample_active(Some(10_000.0))];
    let mut tx = Tx::default();

    // Before due + grace: schedules wake, does not mark dirty.
    panel.schedule_due_refresh(10_500.0, &mut tx);
    assert!(!panel.dirty);
    assert_eq!(panel.due_refresh_attempts, 0);

    // Past due + grace: marks dirty up to DUE_REFRESH_MAX_ATTEMPTS.
    panel.schedule_due_refresh(11_500.0, &mut tx);
    assert!(panel.dirty);
    assert_eq!(panel.due_refresh_attempts, 1);

    panel.dirty = false;
    panel.schedule_due_refresh(16_500.0, &mut tx);
    assert!(panel.dirty);
    assert_eq!(panel.due_refresh_attempts, 2);

    panel.dirty = false;
    panel.schedule_due_refresh(21_500.0, &mut tx);
    assert!(panel.dirty);
    assert_eq!(panel.due_refresh_attempts, 3);

    // Further ticks stay quiet until nextDueAt advances.
    panel.dirty = false;
    panel.schedule_due_refresh(99_000.0, &mut tx);
    assert!(!panel.dirty);
}

#[test]
fn session_scope_validation_rejects_schedule_and_invalid_ids() {
    let mut backend = Backend::unauthenticated("http://127.0.0.1:1").unwrap();
    backend.workspace = "ws_1".into();
    backend.session = "ses_valid".into();
    assert!(model::is_valid_session_scope(&backend));

    let mut schedule = backend.clone();
    schedule.session = "ses_cn_schedule_42".into();
    assert!(!model::is_valid_session_scope(&schedule));

    let mut short = backend.clone();
    short.session = "ses".into();
    assert!(!model::is_valid_session_scope(&short));

    let mut empty_ws = backend.clone();
    empty_ws.workspace.clear();
    assert!(!model::is_valid_session_scope(&empty_ws));

    let mut panel = AutomationsPanel::default();
    panel.online(true);
    panel.show(true);
    panel.expanded = false;
    panel.bind(&backend);
    assert!(panel.customizable());
    assert!(panel.dirty);

    panel.bind(&schedule);
    assert!(!panel.customizable());
    assert!(panel.online);
    assert!(panel.visible);
    assert!(!panel.expanded);
}

#[test]
fn partition_and_sort_and_collapsed_summary_separate_live_paused_and_done() {
    let mut active_timer = sample_active(Some(20_000.0));
    active_timer.id = "aut_active".into();
    let mut running_timer = sample_active(Some(15_000.0));
    running_timer.id = "aut_running".into();
    running_timer.running = true;
    let mut paused = sample_active(None);
    paused.id = "aut_paused".into();
    paused.status = AutomationStatus::Paused;
    let mut event_item = sample_active(None);
    event_item.id = "aut_event".into();
    event_item.trigger = AutomationTrigger::Event {
        server: "git".into(),
        event: "push".into(),
    };
    let done = sample_shell(
        "aut_done",
        AutomationStatus::Done,
        Some(AutomationOutcome::Fired),
        Some("ok"),
    );

    assert!(model::can_run_now_item(true, &active_timer));
    assert!(!model::can_run_now_item(false, &active_timer));
    assert!(!model::can_run_now_item(true, &running_timer));
    assert!(!model::can_run_now_item(true, &paused));
    assert!(!model::can_run_now_item(true, &event_item));
    assert!(!model::can_run_now_item(true, &done));

    let items = vec![
        done.clone(),
        paused.clone(),
        active_timer.clone(),
        running_timer,
        event_item,
    ];
    let (live, finished) = model::partition_and_sort(&items);
    assert_eq!(live.len(), 4);
    assert_eq!(finished.len(), 1);
    assert_eq!(model::done_ids(&items), vec!["aut_done"]);

    crate::strings::with_locale("en", || {
        let summary = model::collapsed_summary(&live, finished.len()).expect("summary");
        assert!(summary.contains("3 "), "summary={summary}");
        assert!(summary.contains("1"), "summary={summary}");
        assert!(model::collapsed_summary(&[paused], 0).is_none());
    });
}

#[test]
fn timer_decisions_handle_settle_running_and_due_retry_caps() {
    let mut settle = None;
    assert_eq!(
        model::shell_settle_decision(&mut settle, 1_000.0),
        TimerDecision::Idle
    );
    settle = Some(2_500.0);
    assert_eq!(
        model::shell_settle_decision(&mut settle, 2_000.0),
        TimerDecision::WakeAfter(Duration::from_millis(500))
    );
    assert_eq!(settle, Some(2_500.0));
    assert_eq!(
        model::shell_settle_decision(&mut settle, 2_500.0),
        TimerDecision::TriggerNow
    );
    assert_eq!(settle, None);

    let mut running_at = Some(5_000.0);
    assert_eq!(
        model::running_refresh_decision(false, &mut running_at, 1_000.0),
        TimerDecision::Idle
    );
    assert_eq!(running_at, None);
    assert_eq!(
        model::running_refresh_decision(true, &mut running_at, 1_000.0),
        TimerDecision::WakeAfter(Duration::from_millis(2_000))
    );
    assert_eq!(running_at, Some(3_000.0));
    assert_eq!(
        model::running_refresh_decision(true, &mut running_at, 3_000.0),
        TimerDecision::TriggerNow
    );
    assert_eq!(running_at, None);

    let mut watermark = None;
    let mut attempts = 0;
    let mut next_wall = None;
    assert_eq!(
        model::due_refresh_decision(
            Some(10_000.0),
            &mut watermark,
            &mut attempts,
            &mut next_wall,
            10_500.0
        ),
        TimerDecision::WakeAfter(Duration::from_millis(1_000))
    );
    for (wall, expected_attempts) in [(11_500.0, 1), (16_500.0, 2), (21_500.0, 3)] {
        assert_eq!(
            model::due_refresh_decision(
                Some(10_000.0),
                &mut watermark,
                &mut attempts,
                &mut next_wall,
                wall
            ),
            TimerDecision::TriggerNow
        );
        assert_eq!(attempts, expected_attempts);
    }
    assert_eq!(
        model::due_refresh_decision(
            Some(10_000.0),
            &mut watermark,
            &mut attempts,
            &mut next_wall,
            99_000.0
        ),
        TimerDecision::Idle
    );
    // Advancing due resets the attempt counter.
    assert_eq!(
        model::due_refresh_decision(
            Some(120_000.0),
            &mut watermark,
            &mut attempts,
            &mut next_wall,
            121_500.0
        ),
        TimerDecision::TriggerNow
    );
    assert_eq!(attempts, 1);
}

#[test]
fn apply_outcomes_fences_confirmations_errors_and_optimistic_updates() {
    crate::strings::with_locale("en", || {
        let mut panel = AutomationsPanel::default();
        let active = sample_active(Some(10_000.0));
        let done = sample_shell(
            "aut_done",
            AutomationStatus::Done,
            Some(AutomationOutcome::Fired),
            Some("done output"),
        );
        panel.items = vec![active.clone(), done.clone()];
        panel.detail_id = Some("aut_1".into());
        panel.confirm_delete_id = Some("aut_1".into());

        // Optimistic pause without fresh payload clears next_due_at and marks dirty.
        panel.apply_mutation_outcome("aut_1".into(), Action::Pause, MutationOutcome::Ok(None));
        assert_eq!(panel.items[0].status, AutomationStatus::Paused);
        assert_eq!(panel.items[0].next_due_at, None);
        assert!(panel.dirty);

        // Upstream errors pass through; internal errors fall back to localized copy.
        panel.apply_mutation_outcome(
            "aut_1".into(),
            Action::Resume,
            MutationOutcome::Error {
                message: Some("Rate limited".into()),
                upstream: true,
            },
        );
        assert_eq!(panel.error.as_deref(), Some("Rate limited"));
        panel.apply_mutation_outcome(
            "aut_1".into(),
            Action::Resume,
            MutationOutcome::Error {
                message: Some("raw internal".into()),
                upstream: false,
            },
        );
        assert_ne!(panel.error.as_deref(), Some("raw internal"));
        assert!(panel.error.is_some());

        // Delete removes item and clears stale detail/confirm selection.
        panel.apply_mutation_outcome("aut_1".into(), Action::Delete, MutationOutcome::Ok(None));
        assert_eq!(panel.items.len(), 1);
        assert_eq!(panel.detail_id, None);
        assert_eq!(panel.confirm_delete_id, None);

        // Bulk delete done removes finished entries and resets show_done.
        panel.show_done = true;
        panel.confirm_delete_done = true;
        panel.detail_id = Some("aut_done".into());
        panel.apply_delete_done_outcome(DeleteDoneOutcome::Ok {
            deleted: 1,
            failed: 0,
        });
        assert!(panel.items.is_empty());
        assert!(!panel.show_done);
        assert!(!panel.confirm_delete_done);
        assert_eq!(panel.detail_id, None);

        // List settle check arms settle window when tracked shell output has not arrived yet.
        let shell = sample_shell("aut_shell", AutomationStatus::Active, None, None);
        let before = model::snapshot_tracked_shells(&[shell.clone()]);
        panel.apply_list_outcome(
            ListOutcome::Ok {
                items: vec![shell],
                can_run_now: true,
                can_edit: false,
            },
            Some(before.clone()),
            10_000.0,
        );
        assert_eq!(panel.shell_settle_at_ms, Some(11_500.0));

        // Once shell output changes, settle is disarmed.
        let settled = sample_shell("aut_shell", AutomationStatus::Active, None, Some("passed"));
        panel.apply_list_outcome(
            ListOutcome::Ok {
                items: vec![settled],
                can_run_now: true,
                can_edit: false,
            },
            Some(before),
            12_000.0,
        );
        assert_eq!(panel.shell_settle_at_ms, None);

        // Unavailable keeps loaded items but marks load_failed and revokes confirmations.
        panel.confirm_delete_id = Some("aut_shell".into());
        panel.apply_list_outcome(ListOutcome::Unavailable, None, 13_000.0);
        assert!(panel.load_failed);
        assert_eq!(panel.items.len(), 1);
        assert_eq!(panel.confirm_delete_id, None);

        // Formatting helpers bound long text and include action detail.
        assert_eq!(model::bounded_text("abcdef", 4), "abcd…");
        assert_eq!(model::bounded_text("abcd", 4), "abcd");
        let mut code_item = active;
        code_item.action = AutomationAction::Code {
            code: "return 1".into(),
        };
        let rows = model::detail_rows(&code_item, "en");
        assert!(rows.iter().any(|row| row.contains("return 1")));
    });
}
