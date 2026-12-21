use super::*;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn final_input_confirmed_external_reply_unlocks_despite_a_truncated_owner_read() {
    use crate::files::test_http::{Http, wait};

    crate::platform::block_on(async {
        for (reply_status, read_status) in [(503, 503), (503, 200), (204, 503), (204, 200)] {
            let http = Http::new().await;
            let (mut ui, requests, out) = permission_queue();
            let mut rows: Vec<_> = (0..130)
                .map(|i| {
                    json!({"id":format!("p{i}"),"sessionID":"other","action":"read","resources":["a.rs"]})
                })
                .collect();
            let backend = http.backend.clone();
            let scan = tokio::spawn(async move { backend.global_forms_only_snapshot().await });
            http.accept()
                .await
                .reply(200, json!({"worktrees":[{"directory":"/repo"}]}))
                .await;
            http.accept()
                .await
                .reply(
                    200,
                    json!({"supported":true,"directories":[{
                        "directory":"/repo","status":"ok","locations":[{
                            "location":{"directory":"/repo"},"forms":[],"permissions":rows
                        }]
                    }]}),
                )
                .await;
            ui.apply_forms_with_authority(Some(wait(scan).await.unwrap()), None, false);
            assert!(!ui.blocked() && !ui.navigation_blocked());

            let worker = start(http.backend.clone(), std::sync::Arc::new(|| {}));
            ui.handle.permission_mutations = worker.permission_mutations;
            assert!(ui.reply_permission("p0".into(), "reject"));
            let reply = http.accept().await;
            assert!(reply.header.contains("/session/other/permission/p0/reply "));
            reply.reply(reply_status, json!({})).await;
            let active = http.accept().await;
            assert!(active.header.contains("/session/session/permission "));
            active.reply(200, json!({"data":[]})).await;
            let owner = http.accept().await;
            assert!(owner.header.contains("/session/other/permission "));
            // Same partial read after either POST: only the acknowledgement proves settlement.
            rows.remove(0);
            rows.rotate_left(1); // p1 is beyond the owner read's limit.
            owner.reply(read_status, json!({"data":rows})).await;
            out.try_send(wait(worker.results.recv()).await.unwrap())
                .unwrap();
            assert!(ui.poll());

            let uncertain = reply_status != 204;
            assert_eq!(ui.permissions.iter().any(|p| p.id == "p0"), uncertain);
            if read_status == 503 {
                assert!(ui.blocked() && ui.navigation_blocked());
                assert!(!ui.can_reject_permission());
                ui.refresh_permissions();
                let PendingJob::ReadSession(session, generation) = requests.try_recv().unwrap()
                else {
                    panic!("recovery must only read the owner");
                };
                let backend = http.backend.clone();
                let read =
                    tokio::spawn(async move { backend.permissions_snapshot_for("other").await });
                http.accept().await.reply(200, json!({"data":rows})).await;
                out.try_send(Result::ExternalPermissionRead(
                    session,
                    Some(PermissionList::default()),
                    wait(read).await.unwrap(),
                    generation,
                ))
                .unwrap();
                assert!(ui.poll());
                assert_eq!(ui.permissions.iter().any(|p| p.id == "p0"), uncertain);
            }
            let sibling = ui.permissions.iter().find(|p| p.id == "p1").unwrap();
            assert_eq!(
                (
                    ui.blocked(),
                    ui.navigation_blocked(),
                    ui.can_reply_permission(sibling, "reject")
                ),
                (uncertain, uncertain, !uncertain),
                "reply {reply_status}, owner read {read_status}"
            );
        }
    });
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn review_input_active_permission_keeps_its_reason_across_a_truncated_refresh() {
    crate::platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let (mut ui, requests, out) = permission_queue();
        ui.external_permissions_complete = true;
        let rows: Vec<_> = (0..129)
            .map(|i| {
                json!({"id":format!("p{i}"),"sessionID":"session","action":"read","resources":["a.rs"]})
            })
            .collect();
        let last = json!({"data":[rows[128]]});
        let snapshots = [last.clone(), json!({"data":rows}), last];
        for (index, body) in snapshots.into_iter().enumerate() {
            let backend = http.backend.clone();
            let read = tokio::spawn(async move { backend.permissions_snapshot().await });
            http.accept().await.reply(200, body).await;
            out.try_send(Result::PermissionRead(
                read.await.unwrap(),
                ui.permissions_lane.generation,
            ))
            .unwrap();
            ui.poll();
            if index == 0 {
                ui.reasons.get_mut("p128").unwrap().insert("unfinished");
            } else if index == 1 {
                assert_eq!(ui.permissions.len(), 128);
                assert!(ui.can_reply_permission(&ui.permissions[0], "once"));
                assert!(ui.can_reply_permission(&ui.permissions[127], "reject"));
                assert!(!ui.pending_known);
                assert_eq!(ui.own_permissions_rev, 0);
                assert!(requests.is_empty());
            }
        }
        assert_eq!(ui.reasons["p128"].text, "unfinished");
        assert!(ui.pending_known);
        assert_ne!(ui.own_permissions_rev, 0);
    });
}

#[test]
fn permission_notice_survives_a_queued_diff_read() {
    let (mut ui, requests, out) = permission_queue();
    let mut first = permission("one", true);
    first.diff = Some(PermissionDiff::Deferred);
    ui.apply_permissions(Some(vec![first]));

    // The detail request still occupies the worker's single slot when the notice arrives.
    ui.notice_request(false, "two".into());
    for _ in 0..3 {
        let Ok(job) = requests.try_recv() else { break };
        let detail = with_diff("one", "-old\n+new\n");
        let result = match job {
            PendingJob::PermissionDetail {
                id,
                generation,
                request_id,
                ..
            } => Result::PermissionDetail(id, generation, request_id, Some(detail)),
            PendingJob::Read(generation) => {
                Result::Permissions(Some(vec![detail, permission("two", true)]), generation)
            }
            _ => panic!("unexpected permission mutation"),
        };
        out.try_send(result).unwrap();
        ui.poll();
    }
    assert!(ui.permissions.iter().any(|request| request.id == "two"));
}

#[test]
fn late_project_scan_cannot_undo_newer_permission_owner_recovery() {
    let (mut ui, requests, out) = permission_queue();
    let (forms, scans) = bounded(1);
    ui.handle.forms = forms;
    let external = |id| Permission {
        session_id: "other".into(),
        ..permission(id, true)
    };
    let old = FormsSnapshot {
        external_permissions_known: true,
        external_permissions_complete: true,
        external_permissions: vec![external("old")],
        ..FormsSnapshot::complete(vec![])
    };
    ui.apply_forms_with_authority(Some(old.clone()), None, false);
    assert!(ui.reply_permission("old".into(), "once"));
    let PendingJob::Act(_, generation) = requests.try_recv().unwrap() else {
        panic!("expected permission reply");
    };
    out.try_send(Result::ActPermission(
        false,
        Some(("old".into(), "other".into(), None)),
        Some(vec![]),
        generation,
    ))
    .unwrap();
    ui.poll();
    let PendingJob::Read(scan) = scans.try_recv().unwrap() else {
        panic!("expected project scan");
    };
    let mut tx = rune::Tx::default();
    ui.poll_recovery_reads(0.0, &mut tx);
    ui.poll_recovery_reads(1.1, &mut tx);
    let PendingJob::ReadSession(owner, retry) = requests.try_recv().unwrap() else {
        panic!("expected targeted recovery");
    };
    out.try_send(Result::ExternalSessionPermissions(
        owner,
        Some(vec![]),
        Some(vec![external("new")]),
        retry,
    ))
    .unwrap();
    ui.poll();
    ui.reasons.get_mut("new").unwrap().insert("unfinished");
    out.try_send(Result::GlobalForms(old, scan)).unwrap();
    ui.poll();
    assert_eq!(ui.ids(), ["new"]);
    assert_eq!(ui.reasons["new"].text, "unfinished");
}

#[test]
fn passive_queue_reads_and_failures_keep_a_known_request_rejectable() {
    let patch = "-old\n+new\n".repeat(1_100);
    for reading in [true, false] {
        let (mutations, dispatched) = bounded(1);
        let (mut rt, replies, _) = runtime_with_channels(
            |ui| {
                ui.handle.permission_mutations = Some(mutations);
                ui.apply_permissions(Some(vec![with_diff("one", &patch)]));
                if !reading {
                    ui.apply_permissions(None);
                }
            },
            view_en,
        );
        if reading {
            rt.update(|s, _| {
                let ui = s.agent.as_mut().unwrap();
                for _ in 0..replies.capacity().unwrap() {
                    ui.handle
                        .permissions
                        .try_send(PendingJob::Read(0))
                        .ok()
                        .unwrap();
                }
                ui.permissions_lane.reading = true;
            });
        }
        click(&mut rt, "allow_once");
        assert!(dispatched.try_recv().is_err());
        click(&mut rt, "reject");
        assert!(matches!(
            dispatched.try_recv(),
            Ok(PendingJob::Act(Action::Permission(id, decision, _, None, _), _))
                if id == "one" && decision == "reject"
        ));
    }
}
