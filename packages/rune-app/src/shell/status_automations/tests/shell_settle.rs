use super::super::AutomationsPanel;
use super::{active_shell_list, sample_shell, settle_list_at};
use crate::{
    State,
    files::test_http::{Http, wait},
    platform,
};
use codenomad_client::automations::{Action, AutomationOutcome, AutomationStatus};
use rune::Tx;

#[test]
fn debug_shell_status_r2_delete_preserves_shell_settle_read() {
    shell_settle_after_delete(false, AutomationStatus::Done, false);
}

#[test]
fn debug_shell_status_r2_bulk_clear_preserves_shell_settle_read() {
    shell_settle_after_delete(true, AutomationStatus::Done, false);
}

#[test]
fn review_window_deleting_an_active_shell_preserves_the_other_shells_settle_read() {
    shell_settle_after_delete(false, AutomationStatus::Active, false);
}

#[test]
fn convergence_shell_read_observing_delete_before_ack_still_checks_remaining_output() {
    shell_settle_after_delete(false, AutomationStatus::Active, true);
}

#[test]
fn final_window_manual_run_updates_count_before_shell_output_arrives() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        let p = &mut s.status_services.automations;
        p.bind(&http.backend);
        p.online(true);
        p.show(true);
        p.loaded = true;
        p.can_run_now = true;
        p.items = vec![sample_shell(
            "aut_active",
            AutomationStatus::Active,
            None,
            None,
        )];
        p.run_action("aut_active".into(), Action::Run, &s.wake);
        let run = http.accept().await;
        assert!(run.header.contains("/automations/aut_active/run "));
        let mut tx = Tx::default();
        p.note_shell_exited();
        p.poll_at(1000.0, false, &s.reads, &s.wake, &mut tx);
        let old = http.accept().await;
        assert!(old.header.starts_with("GET "));
        let mut list = active_shell_list();
        list["automations"][0]["runCount"] = 2.into();
        list["automations"][0]["updatedAt"] = 1001.into();
        run.reply(
            200,
            serde_json::json!({"status":"ok","automation":list["automations"][0]}),
        )
        .await;
        wait(async {
            while p.is_busy("aut_active") {
                p.poll_at(1002.0, false, &s.reads, &s.wake, &mut tx);
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(p.items[0].run_count, 2);
        drop(old);
        expect_delayed_shell_output(&mut s, &http, list).await;
    });
}

fn shell_settle_after_delete(bulk: bool, removed_status: AutomationStatus, list_first: bool) {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        let p = &mut s.status_services.automations;
        p.bind(&http.backend);
        p.online(true);
        p.show(true);
        p.loaded = true;
        let removed = if removed_status == AutomationStatus::Active {
            sample_shell("aut_b", removed_status, None, None)
        } else {
            sample_shell(
                "aut_done",
                removed_status,
                Some(AutomationOutcome::Fired),
                Some("ok"),
            )
        };
        let target = removed.id.clone();
        p.items = vec![
            sample_shell("aut_active", AutomationStatus::Active, None, None),
            removed,
        ];
        let mut tx = Tx::default();
        p.note_shell_exited();
        p.poll_at(1000.0, false, &s.reads, &s.wake, &mut tx);
        let old = http.accept().await;
        if bulk {
            p.clear_done(&s.wake);
        } else {
            p.run_action(target.clone(), Action::Delete, &s.wake);
        }
        let delete = http.accept().await;
        assert!(delete.header.starts_with("DELETE "));
        let old = if list_first {
            old.reply(200, active_shell_list()).await;
            settle_list_at(&mut s, 1003.0).await;
            assert_eq!(s.status_services.automations.items.len(), 1);
            None
        } else {
            Some(old)
        };
        let p = &mut s.status_services.automations;
        delete
            .reply(
                200,
                serde_json::json!({"status":"ok","deleted":1,"failed":0}),
            )
            .await;
        wait(async {
            while p.is_busy(&target) {
                p.poll_at(1003.0, false, &s.reads, &s.wake, &mut tx);
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(p.items.len(), 1);
        drop(old);
        expect_delayed_shell_output(&mut s, &http, active_shell_list()).await;
    });
}

async fn expect_delayed_shell_output(s: &mut State, http: &Http, mut settled: serde_json::Value) {
    let replacement = http.accept().await;
    assert!(replacement.header.starts_with("GET "));
    replacement.reply(200, settled.clone()).await;
    settle_list_at(s, 1003.0).await;
    let mut tx = Tx::default();
    let p = &mut s.status_services.automations;
    p.poll_at(2502.0, false, &s.reads, &s.wake, &mut tx);
    assert!(p.read.is_none());
    p.poll_at(2503.0, false, &s.reads, &s.wake, &mut tx);
    assert!(
        p.read.is_some(),
        "missing shell result refresh 1.5 s after replacement GET"
    );
    let followup = http.accept().await;
    assert!(followup.header.starts_with("GET "));
    settled["automations"][0]["lastOutput"] = "finished".into();
    followup.reply(200, settled).await;
    settle_list_at(s, 2504.0).await;
    assert_eq!(
        s.status_services.automations.items[0]
            .last_output
            .as_deref(),
        Some("finished")
    );
}

#[test]
fn shell_exited_filters_relevant_automations_and_coalesces_settle_bursts() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_shell".into();

        let mut panel = AutomationsPanel::default();
        panel.online(true);
        panel.show(true);
        panel.bind(&backend);
        panel.dirty = false;
        panel.loaded = true;

        // Paused and already-finished shell automations are ignored.
        panel.items = vec![
            sample_shell("aut_paused", AutomationStatus::Paused, None, None),
            sample_shell(
                "aut_done",
                AutomationStatus::Done,
                Some(AutomationOutcome::Fired),
                Some("ok"),
            ),
        ];
        panel.note_shell_exited();
        assert!(
            !panel.dirty,
            "paused or completed shell automations with output must not refresh"
        );

        // Pending-result done shell automation (no outcome/output yet) DOES refresh.
        panel.items = vec![sample_shell(
            "aut_pending",
            AutomationStatus::Done,
            None,
            None,
        )];
        panel.note_shell_exited();
        assert!(
            panel.dirty,
            "done shell automation with pending result must refresh on shell.exited"
        );

        // Active shell automation: immediate refresh + 1.5s coalesced settle timer.
        let active_row = sample_shell("aut_active", AutomationStatus::Active, None, None);
        let server = tokio::spawn({
            let body = active_shell_list();
            async move {
                // 1. Immediate refresh on first shell.exited.
                let r1 = http.accept().await;
                assert!(r1.header.contains("/sessions/ses_shell/automations"));
                r1.reply(200, body.clone()).await;
                // 2. Single coalesced follow-up after 1.5s settle delay.
                let r2 = http.accept().await;
                assert!(r2.header.contains("/sessions/ses_shell/automations"));
                r2.reply(200, body).await;
            }
        });

        panel.dirty = false;
        panel.shell_exit_pending = None;
        panel.shell_settle_at_ms = None;
        panel.items = vec![active_row];
        let reads = crate::platform::reads::Reads::default();
        let wake: rune::Waker = std::sync::Arc::new(|| {});
        let mut tx = Tx::default();

        panel.note_shell_exited();
        assert!(panel.dirty);
        panel.poll_at(10_000.0, false, &reads, &wake, &mut tx);
        assert!(panel.read.is_some());

        // Rapid burst while immediate refresh is in flight coalesces cleanly.
        panel.note_shell_exited();
        assert!(!panel.dirty);

        // Wait for immediate read to complete with unchanged signature -> arms 1.5s settle timer.
        for _ in 0..50 {
            if panel.poll_at(10_050.0, false, &reads, &wake, &mut tx) && panel.read.is_none() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(panel.read.is_none());
        assert_eq!(panel.shell_settle_at_ms, Some(11_550.0));

        // Second shell.exited while settle timer is armed must NOT trigger an immediate read.
        panel.note_shell_exited();
        assert!(!panel.dirty);
        panel.poll_at(11_000.0, false, &reads, &wake, &mut tx);
        assert!(
            panel.read.is_none(),
            "before 1.5s settle deadline, no read starts"
        );

        // At +1.5s, fires the single coalesced follow-up read.
        panel.poll_at(11_550.0, false, &reads, &wake, &mut tx);
        assert!(
            panel.read.is_some(),
            "single coalesced follow-up fires at +1.5s"
        );
        assert!(panel.shell_settle_at_ms.is_none());

        for _ in 0..50 {
            if panel.poll_at(11_600.0, false, &reads, &wake, &mut tx) && panel.read.is_none() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(panel.read.is_none());
        assert!(
            panel.shell_settle_at_ms.is_none(),
            "follow-up does not arm an unbounded chain"
        );
        server.await.unwrap();
    });
}
