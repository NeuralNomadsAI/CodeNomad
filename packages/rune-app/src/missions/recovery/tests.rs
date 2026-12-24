use super::*;
use crate::{
    files::test_http::{Http, wait},
    platform::reads::Reads,
};
use codenomad_client::missions::Task;
use serde_json::json;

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

fn task() -> Task {
    serde_json::from_value(json!({
        "id":"task","key":"worker","title":"Worker","role":"specialist","status":"dispatching",
        "blockedBy":[],"order":0,"createdAt":1,"updatedAt":1,"dependents":0,
        "actorSessionId":"worker-session","reportCount":0,"outstandingExecution":false
    }))
    .unwrap()
}

#[test]
fn recovery_posts_the_coordinator_and_retries_the_same_native_identity() {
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
            tasks: Rc::new(super::super::task_rows::TaskRows::new(vec![task()])),
            reports: Default::default(),
            end: 1,
        });
        let mut recovery = Recovery::default();
        let lifecycle = Lifecycle::default();
        let (source, _) = panel.control_source("tab").unwrap();
        let acknowledged = |revision| {
            json!({"admitted":true,"mission":{
                "id":"mission","projectID":"project","projectCanonical":"/fixture","coordinatorSessionId":"coord",
                "actors":[{"kind":"coordinator","sessionId":"coord","location":{"directory":"/fixture"}}],
                "revision":revision
            }})
        };
        assert!(!panel.recovery_eligible(&header("active", 7)));
        assert!(panel.recovery_eligible(&header("failed", 7)));

        panel.recover("tab", &lifecycle, &mut recovery, &source, 7);
        panel.recover("tab", &lifecycle, &mut recovery, &source, 7);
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
        let key = Key::new(&source, &header("failed", 7));
        let attempt = &recovery.attempts[&key];
        assert_eq!(attempt.outcome, Some(RecoveryOutcome::Unconfirmed));
        let mission = header("failed", 7).lifecycle_target();
        assert!(!attempt.blocks(&header("failed", 7), &mission));
        assert!(attempt.blocks(&header("failed", 8), &mission));

        panel.recover("tab", &lifecycle, &mut recovery, &source, 7);
        let retry = http.accept().await;
        assert_eq!(retry.body, identity);
        retry.reply(200, acknowledged(8)).await;
        wait(ready.recv()).await.unwrap();
        assert_eq!(recovery.poll(Some(&source)), (true, true));
        assert_eq!(
            recovery.attempts[&key].outcome,
            Some(RecoveryOutcome::Admitted(8))
        );
        panel.recover("tab", &lifecycle, &mut recovery, &source, 7);
        http.quiet().await;

        // A selected task, on or off the page, offers no recovery.
        let mut recovery = Recovery::default();
        for task in ["off-page", "task"] {
            panel.select_task("mission", task, "worker");
            panel.recover("tab", &lifecycle, &mut recovery, &source, 7);
            http.quiet().await;
        }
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
        let key_for = |i: usize| Key(source.mission_key().clone(), format!("project-{i}"));

        // Fill to CAPACITY with settled entries (flight: None).
        for i in 0..CAPACITY {
            let slot = recovery
                .prepare_slot(key_for(i), mission.clone(), 1)
                .expect("slot available");
            slot.outcome = Some(RecoveryOutcome::Admitted(1));
        }
        assert_eq!(recovery.attempts.len(), CAPACITY);

        // Inserting one more evicts the oldest settled entry (project-0).
        recovery
            .prepare_slot(key_for(CAPACITY), mission.clone(), 1)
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
                .prepare_slot(key_for(CAPACITY + 1), mission, 1)
                .is_none()
        );
        assert_eq!(recovery.attempts.len(), CAPACITY);
    });
}
