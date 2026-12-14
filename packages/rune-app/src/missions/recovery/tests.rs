use super::*;
use crate::{
    files::test_http::{Http, wait},
    platform::reads::Reads,
};
use codenomad_client::missions::{Activity, Actor, Coverage, Task, Window};
use serde_json::{Value, json};

fn header(status: &str, revision: u64) -> MapHeader {
    serde_json::from_value(json!({
        "root":{"version":1,"id":"mission","projectID":"project","projectCanonical":"/fixture",
            "excerpt":"Fixture","template":"custom","status":status,"runState":"running","coordinatorSessionId":"coord",
            "revision":revision,"createdAt":1,"updatedAt":1,"historyTruncated":false,"bodies":{}},
        "coordinator":{"location":{"directory":"/fixture"}},
        "collections":{},"tasks":{"page":{"order":"","offset":0,"end":1,"total":1,"counts":{},"reports":0},
            "pins":[],"reportPins":[],"version":""}
    })).unwrap()
}

fn task(overrides: Value) -> Task {
    let mut task = json!({
        "id":"task","key":"worker","title":"Worker","role":"specialist","status":"queued","blockedBy":[],
        "order":0,"createdAt":1,"updatedAt":1,"dependents":0,"actorSessionId":"worker-session",
        "reportCount":0,"outstandingExecution":false,"admissionId":"assignment"
    });
    task.as_object_mut()
        .unwrap()
        .extend(overrides.as_object().unwrap().clone());
    serde_json::from_value(task).unwrap()
}

fn observe(panel: &mut Panel, coord: ActorState, worker: ActorState) {
    panel.observation.fixture_page(Activity {
        revision: 7,
        observed_at: 4.0,
        window: Window {
            order: "order".into(),
            offset: 0,
            end: 2,
            total: 2,
        },
        coverage: Coverage::Observed,
        requests: Coverage::Observed,
        questions: vec![],
        actors: [("coord", coord), ("worker-session", worker)]
            .into_iter()
            .map(|(id, state)| Actor {
                session_id: id.into(),
                title: id.into(),
                state,
                request: None,
            })
            .collect(),
        family_sessions: None,
        native_children: vec![],
    });
}

#[test]
fn report_recovery_requires_missing_report_and_qualified_activity() {
    let report = task(json!({}));
    assert!(report.can_recover_report(Some(ActorState::Unknown)));
    assert!(report.can_recover_report(Some(ActorState::IdleWithoutReport)));
    for state in [
        ActorState::Running,
        ActorState::Background,
        ActorState::Queued,
        ActorState::Form,
        ActorState::Permission,
        ActorState::Missing,
    ] {
        assert!(!report.can_recover_report(Some(state)));
    }
    assert!(!task(json!({"reportCount":1})).can_recover_report(None));
    assert!(
        !task(json!({"admissionId":null,"outstandingExecution":true})).can_recover_report(None)
    );
    let binding = json!({"generation":2,"parentSessionID":"coord","parentMessageID":"message","toolCallID":"tool"});
    let native = |ended, generation| {
        task(
            json!({"executionMode":{"kind":"native"},"nativeBinding":binding,
        "contractGeneration":generation,"nativeExecution":{"binding":binding,"ended":ended}}),
        )
    };
    assert!(!native("returned", 2).can_recover_report(Some(ActorState::IdleWithoutReport)));
}

#[test]
fn recovery_posts_the_exact_target_and_retries_the_same_reopened_native_identity() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let attest = tokio::spawn(async move { backend.attest_server().await });
        http.accept()
            .await
            .reply(200, json!({"serverId":"server","apiContract":1}))
            .await;
        assert_eq!(attest.await.unwrap().unwrap(), "server");
        let (wake, ready) = bounded(1);
        let mut panel = Panel::new(
            http.backend.clone(),
            Some("project".into()),
            Reads::default(),
            std::sync::Arc::new(move || {
                let _ = wake.try_send(());
            }),
        );
        panel.selected = Some("mission".into());
        panel.detail.snapshot = Some(super::super::detail::Snapshot {
            header: header("failed", 7),
            tasks: Rc::new(super::super::task_rows::TaskRows::new(vec![task(
                json!({}),
            )])),
            reports: Default::default(),
            end: 1,
            attention_end: 0,
        });
        let mut recovery = Recovery::default();
        let lifecycle = Lifecycle::default();
        let (source, _) = panel.control_source("tab").unwrap();
        let coordinator = RecoveryTarget::Coordinator;
        let report = RecoveryTarget::Report("worker".into());
        let acknowledged = |revision| {
            json!({"admitted":true,"mission":{
                "id":"mission","projectID":"project","projectCanonical":"/fixture","coordinatorSessionId":"coord",
                "actors":[{"kind":"coordinator","sessionId":"coord","location":{"directory":"/fixture"}}],
                "revision":revision
            }})
        };
        assert!(!panel.recovery_eligible(&header("active", 7), &coordinator));
        assert!(panel.recovery_eligible(&header("failed", 7), &coordinator));
        observe(
            &mut panel,
            ActorState::IdleWithoutReport,
            ActorState::Running,
        );
        assert!(!panel.recovery_eligible(&header("active", 7), &coordinator));
        assert!(!panel.recovery_eligible(&header("active", 7), &report));
        panel.observation = Default::default();
        observe(
            &mut panel,
            ActorState::IdleWithoutReport,
            ActorState::Unknown,
        );
        assert!(panel.recovery_eligible(&header("active", 7), &coordinator));
        assert!(panel.recovery_eligible(&header("active", 7), &report));

        panel.recover("tab", &lifecycle, &mut recovery, &source, &coordinator, 7);
        panel.recover("tab", &lifecycle, &mut recovery, &source, &coordinator, 7);
        let first = http.accept().await;
        assert!(
            first
                .header
                .starts_with("POST /api/workspaces/owned/missions/mission/recover ")
        );
        let identity = json!({"target":"coordinator","expectedRevision":7});
        assert_eq!(first.body, identity);
        drop(first);
        wait(ready.recv()).await.unwrap();
        assert_eq!(recovery.poll(Some(&source)), (true, true));
        http.quiet().await;
        let key = Key::new(&source, &header("failed", 7), &coordinator);
        let attempt = &recovery.attempts[&key];
        assert_eq!(attempt.outcome, Some(RecoveryOutcome::Unconfirmed));
        let mission = header("active", 8).lifecycle_target();
        assert!(attempt.blocks(&header("failed", 8), &mission));
        assert!(attempt.blocks(&header("active", 9), &mission));

        panel.detail.snapshot.as_mut().unwrap().header = header("active", 8);
        panel.recover("tab", &lifecycle, &mut recovery, &source, &coordinator, 8);
        let retry = http.accept().await;
        // The native nudge from revision 7 was derived from the reopen at 8.
        assert_eq!(
            retry.body,
            json!({"target":"coordinator","expectedRevision":8})
        );
        retry.reply(200, acknowledged(8)).await;
        wait(ready.recv()).await.unwrap();
        assert_eq!(recovery.poll(Some(&source)), (true, true));
        assert_eq!(
            recovery.attempts[&key].outcome,
            Some(RecoveryOutcome::Admitted(8))
        );
        panel.recover("tab", &lifecycle, &mut recovery, &source, &coordinator, 8);
        http.quiet().await;

        panel.observation = Default::default();
        // The selected ID may still be off page while its old key is already reused.
        let snapshot = panel.detail.snapshot.as_mut().unwrap();
        snapshot.header.tasks.page.total = 2;
        panel.select_task("mission", "off-page", "worker");
        panel.recover("tab", &lifecycle, &mut recovery, &source, &report, 8);
        http.quiet().await;

        panel.select_task("mission", "task", "worker");
        panel.recover("tab", &lifecycle, &mut recovery, &source, &report, 8);
        let request = http.accept().await;
        assert_eq!(
            request.body,
            json!({"target":"report","taskKey":"worker","expectedRevision":8})
        );
        request.reply(200, acknowledged(8)).await;
        wait(ready.recv()).await.unwrap();
        assert_eq!(recovery.poll(Some(&source)), (true, true));
        assert_eq!(
            recovery.attempts[&Key::new(&source, &header("active", 8), &report)].outcome,
            Some(RecoveryOutcome::Admitted(8))
        );
    });
}

#[test]
fn recovery_attempts_stay_bounded_at_capacity_evicting_oldest_settled() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let attest = tokio::spawn(async move { backend.attest_server().await });
        http.accept()
            .await
            .reply(200, json!({"serverId":"srv","apiContract":1}))
            .await;
        assert_eq!(attest.await.unwrap().unwrap(), "srv");

        let mut recovery = Recovery::default();
        let hdr = header("active", 1);
        let mission = hdr.lifecycle_target();
        let source = Source::new("tab", &http.backend, &hdr).unwrap();
        let key_for =
            |i: usize| Key::new(&source, &hdr, &RecoveryTarget::Report(format!("task-{i}")));

        // Fill to CAPACITY with settled entries (flight: None).
        for i in 0..CAPACITY {
            let slot = recovery
                .prepare_slot(key_for(i), mission.clone(), 1, false)
                .expect("slot available");
            slot.outcome = Some(RecoveryOutcome::Admitted(1));
        }
        assert_eq!(recovery.attempts.len(), CAPACITY);

        // Inserting one more evicts the oldest settled entry (task-0).
        recovery
            .prepare_slot(key_for(CAPACITY), mission.clone(), 1, false)
            .expect("oldest settled should be evicted");
        assert_eq!(recovery.attempts.len(), CAPACITY);
        assert!(!recovery.attempts.contains_key(&key_for(0)));
        assert!(recovery.attempts.contains_key(&key_for(1)));
        assert!(recovery.attempts.contains_key(&key_for(CAPACITY)));

        // Active flights are never evicted: if all slots have active flights, new inserts refuse.
        let mut held_senders = Vec::new();
        for attempt in recovery.attempts.values_mut() {
            let (tx, rx) = bounded(1);
            attempt.flight = Some(rx);
            held_senders.push(tx);
        }
        assert!(recovery.at_capacity(&key_for(CAPACITY + 1)));
        assert!(
            recovery
                .prepare_slot(key_for(CAPACITY + 1), mission, 1, false)
                .is_none()
        );
        assert_eq!(recovery.attempts.len(), CAPACITY);
    });
}
