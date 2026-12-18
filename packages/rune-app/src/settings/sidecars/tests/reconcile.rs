use super::*;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn uncertain_sidecar_write_waits_for_post_mutation_read_and_preserves_newer_draft() {
    use std::io::{Read, Write};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let list_calls = Arc::new(AtomicUsize::new(0));
    let list_calls_bg = list_calls.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(16) {
            let Ok(mut stream) = stream else {
                break;
            };
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            let (status, body) = if first_line.starts_with("GET /api/meta") {
                (
                    "200 OK",
                    r#"{"serverId":"srv-sc","apiContract":1,"serverVersion":"1.2.0-dev","capabilities":["sidecars"],"localRequest":true}"#.to_owned(),
                )
            } else {
                let call = list_calls_bg.fetch_add(1, Ordering::SeqCst);
                if call == 0 {
                    ("200 OK", r#"{"sidecars":[]}"#.to_owned())
                } else {
                    (
                        "200 OK",
                        r#"{"sidecars":[{"id":"docs","name":"Docs","port":4000,"insecure":false,"prefixMode":"strip","status":"running","createdAt":"t","updatedAt":"t"}]}"#.to_owned(),
                    )
                }
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });

    let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    crate::platform::block_on(backend.attest_server()).unwrap();
    let mut prefs = Preferences::default();
    prefs.bind(Some(backend.clone()));
    prefs.sidecars.owner = Some(backend.client_id.clone());
    let owner = super::super::super::ServerOwner::from_backend(&backend);
    let epoch = prefs.binding_epoch();

    // Simulate an older GET already in flight before the uncertain mutation settles.
    let (old_tx, old_rx) = bounded(1);
    prefs.sidecars.next_load_seq = 1;
    prefs.sidecars.loading = true;
    prefs.sidecars.flight = Some((LoadStamp::for_backend(&backend, 1), old_rx));

    // Simulate an uncertain mutation whose HTTP reply dropped while SSE stayed healthy.
    let mut section = SideCarsSection::default();
    section.name = TextEdit::new("Docs");
    section.port = TextEdit::new("4000");
    section.form_binding = Some((owner.clone(), epoch));
    section.sync_form_draft_rev();
    let submitted_rev = section.form_draft_rev;
    let (mut_tx, mut_rx) = bounded(1);
    section.submitting = true;
    section.flight = Some(MutationFlight {
        owner: owner.clone(),
        remote: false,
        binding_epoch: epoch,
        prefs_gen: prefs.authority_handle().load(Ordering::SeqCst),
        drop_generation: backend.client.drop_generation(),
        stream_drop_epoch: backend.client.stream_drop_epoch(),
        is_form: true,
        draft_rev: Some(submitted_rev),
        expected_op: ExpectedSideCarOp::Saved {
            id: None,
            input: SideCarInput {
                name: "Docs".into(),
                port: 4000,
                insecure: false,
                prefix_mode: PrefixMode::Strip,
            },
        },
        rx: mut_rx,
        _guard: None,
    });
    let _ = mut_tx.try_send(MutationOutcome::Uncertain {
        is_form: true,
        message: "connection reset".into(),
        #[cfg(target_arch = "wasm32")]
        unauthorized: false,
    });

    // Poll settles the uncertain flight: because older GET #1 is still in flight,
    // reconciliation must stay PendingStart and NOT settle against GET #1.
    section.poll(&mut prefs, false);
    assert!(prefs.sidecars.has_unconfirmed());
    assert!(matches!(
        prefs.sidecars.uncertain.as_ref().map(|u| &u.reconcile),
        Some(ReconcileState::PendingStart)
    ));

    // While uncertain reconciliation is pending, a second submit or delete must be refused
    // without clobbering the unresolved first mutation.
    section.submit(&prefs, Some((owner.clone(), epoch)));
    assert!(
        section.flight.is_none(),
        "second SideCar submit must be gated while an unconfirmed write is reconciling"
    );
    section.delete(&prefs, "docs".into(), (owner.clone(), epoch));
    assert!(
        section.flight.is_none(),
        "second SideCar delete must be gated while an unconfirmed write is reconciling"
    );
    assert!(prefs.sidecars.has_unconfirmed());
    assert!(prefs.sidecars.has_unacknowledged_unconfirmed());
    // Closing Settings and confirming the warning only dismisses the close prompt;
    // uncertain reconciliation and mutation gating must remain armed across reopen
    // (including a freshly constructed desktop Preferences SideCarsSection).
    prefs.sidecars.acknowledge_close_warning();
    assert!(!prefs.sidecars.has_unacknowledged_unconfirmed());
    assert!(prefs.sidecars.has_unconfirmed());
    let mut reopened_section = SideCarsSection {
        name: TextEdit::new("Reopen Attempt"),
        port: TextEdit::new("4500"),
        form_binding: Some((owner.clone(), epoch)),
        ..SideCarsSection::default()
    };
    reopened_section.submit(&prefs, Some((owner.clone(), epoch)));
    assert!(
        reopened_section.flight.is_none(),
        "reopening Preferences must not unlock SideCar mutations before readback"
    );

    // Complete the older pre-mutation GET #1 with an empty list: uncertain write MUST NOT
    // settle against that older list.
    let _ = old_tx.try_send(complete_read(Vec::new()));
    prefs.sidecars.poll(Some(&backend));
    assert_eq!(prefs.sidecars.ok_load_seq_for(&backend), Some(1));

    // User edits the form to a newer draft while readback is pending.
    section.name = TextEdit::new("Newer Draft");
    section.port = TextEdit::new("5000");

    // Next poll starts fresh post-mutation GET #2.
    section.poll(&mut prefs, false);
    assert!(matches!(
        prefs.sidecars.uncertain.as_ref().map(|u| &u.reconcile),
        Some(ReconcileState::Waiting { seq: 2, .. })
    ));
    crate::platform::block_on(async {
        for _ in 0..40 {
            prefs.sidecars.poll(Some(&backend));
            if prefs.sidecars.ok_load_seq_for(&backend) == Some(2) {
                break;
            }
            crate::platform::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    assert_eq!(prefs.sidecars.ok_load_seq_for(&backend), Some(2));
    // Poll after GET #2 (empty list): because the server has NOT confirmed Docs yet,
    // uncertain must remain armed and mutations must stay gated.
    section.poll(&mut prefs, false);
    assert!(
        prefs.sidecars.has_unconfirmed(),
        "disagreeing readback must keep uncertain armed instead of unlocking mutations"
    );
    section.submit(&prefs, Some((owner.clone(), epoch)));
    assert!(
        section.flight.is_none(),
        "mutations must stay gated after a disagreeing readback"
    );
    // Now trigger fresh GET #3 which returns Docs and verify confirmation preserves the newer draft.
    let seq3 = prefs
        .sidecars
        .request_fresh_load(Some(&backend), None)
        .expect("fresh GET #3 must start");
    assert_eq!(seq3, 3);
    crate::platform::block_on(async {
        for _ in 0..40 {
            prefs.sidecars.poll(Some(&backend));
            if prefs.sidecars.ok_load_seq_for(&backend) == Some(3) {
                break;
            }
            crate::platform::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    assert_eq!(prefs.sidecars.ok_load_seq_for(&backend), Some(3));
    section.poll(&mut prefs, false);
    assert!(!prefs.sidecars.has_unconfirmed());
    assert_eq!(
        section.name.text, "Newer Draft",
        "delayed readback confirmation must never erase a newer draft edited during reconciliation"
    );
    assert_eq!(section.port.text, "5000");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sidecar_reconcile_fences_transport_drop_and_delete_preserves_newer_draft() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::Ordering;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let meta = r#"{"serverId":"srv-del","apiContract":1,"serverVersion":"1.2.0-dev","capabilities":["sidecars"],"localRequest":true}"#;
        for _ in 0..16 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let body = if req.starts_with("GET /api/meta") {
                meta
            } else {
                r#"{"sidecars":[]}"#
            };
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });

    let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    crate::platform::block_on(backend.attest_server()).unwrap();
    let mut prefs = Preferences::default();
    prefs.bind(Some(backend.clone()));
    prefs.sidecars.owner = Some(backend.client_id.clone());
    let owner = super::super::super::ServerOwner::from_backend(&backend);
    let epoch = prefs.binding_epoch();

    // Start editing "docs", then simulate a delete flight that turns uncertain.
    let mut section = SideCarsSection::default();
    section.begin_edit(
        &SideCar {
            id: "docs".into(),
            name: "Docs".into(),
            port: 4000,
            insecure: false,
            prefix_mode: PrefixMode::Strip,
            status: SideCarStatus::Stopped,
            created_at: "t".into(),
            updated_at: "t".into(),
        },
        (owner.clone(), epoch),
    );
    let delete_draft_rev = section.form_draft_rev;
    let (mut_tx, mut_rx) = bounded(1);
    section.busy_id = Some("docs".into());
    section.flight = Some(MutationFlight {
        owner: owner.clone(),
        remote: false,
        binding_epoch: epoch,
        prefs_gen: prefs.authority_handle().load(Ordering::SeqCst),
        drop_generation: backend.client.drop_generation(),
        stream_drop_epoch: backend.client.stream_drop_epoch(),
        is_form: false,
        draft_rev: Some(delete_draft_rev),
        expected_op: ExpectedSideCarOp::Deleted { id: "docs".into() },
        rx: mut_rx,
        _guard: None,
    });
    let _ = mut_tx.try_send(MutationOutcome::Uncertain {
        is_form: false,
        message: "connection reset".into(),
        #[cfg(target_arch = "wasm32")]
        unauthorized: false,
    });

    // Settle uncertain delete -> enters Waiting on pre-drop transport generation.
    section.poll(&mut prefs, false);
    assert!(prefs.sidecars.has_unconfirmed());
    // Simulate an in-flight GET stamped from an earlier transport generation (pre-drop).
    let pre_drop_stamp = LoadStamp {
        owner: backend.client_id.clone(),
        expected_server: backend.client.server_identity().map(str::to_owned),
        drop_generation: backend.client.drop_generation().wrapping_sub(1),
        stream_drop_epoch: backend.client.stream_drop_epoch(),
        seq: 99,
    };
    let (pre_tx, pre_rx) = bounded(1);
    prefs.sidecars.flight = Some((pre_drop_stamp.clone(), pre_rx));
    prefs.sidecars.uncertain.as_mut().unwrap().reconcile = ReconcileState::Waiting {
        seq: 99,
        drop_generation: pre_drop_stamp.drop_generation,
        stream_drop_epoch: pre_drop_stamp.stream_drop_epoch,
    };
    let _ = pre_tx.try_send(complete_read(Vec::new()));
    // Polling SharedSideCars must discard the pre-drop GET response completely.
    prefs.sidecars.poll(Some(&backend));
    assert_eq!(
        prefs.sidecars.ok_load_seq_for(&backend),
        None,
        "pre-drop GET response must not be accepted as a post-drop authoritative list"
    );

    // User edits the form for "docs" while reconciliation is still pending.
    section.name = TextEdit::new("Docs Revised");
    section.port = TextEdit::new("4100");

    // Poll detects transport generation drift and starts a fresh post-drop GET.
    section.poll(&mut prefs, false);
    assert!(prefs.sidecars.has_unconfirmed());
    assert!(matches!(
        prefs.sidecars.uncertain.as_ref().map(|u| &u.reconcile),
        Some(ReconcileState::Waiting { drop_generation, .. })
            if *drop_generation == backend.client.drop_generation()
    ));

    crate::platform::block_on(async {
        for _ in 0..40 {
            prefs.sidecars.poll(Some(&backend));
            if prefs.sidecars.ok_load_seq_for(&backend).is_some() {
                break;
            }
            crate::platform::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    assert!(prefs.sidecars.ok_load_seq_for(&backend).is_some());

    // Post-drop empty list confirms the delete: newer draft must be preserved, editing_id cleared,
    // and form_error set to not-found.
    section.poll(&mut prefs, false);
    assert!(!prefs.sidecars.has_unconfirmed());
    assert_eq!(section.editing_id, None);
    assert_eq!(section.name.text, "Docs Revised");
    assert_eq!(section.port.text, "4100");
    assert_eq!(
        section.form_error.as_deref(),
        Some(t("sidecars.open.notFound"))
    );

    // Editing a SideCar BEFORE clicking Delete must also preserve the dirty edit draft
    // even when no additional edits happen after Delete is dispatched.
    section.begin_edit(
        &SideCar {
            id: "docs".into(),
            name: "Docs".into(),
            port: 4000,
            insecure: false,
            prefix_mode: PrefixMode::Strip,
            status: SideCarStatus::Stopped,
            created_at: "t".into(),
            updated_at: "t".into(),
        },
        (owner, epoch),
    );
    section.name = TextEdit::new("Edited Before Delete");
    section.sync_form_draft_rev();
    let pre_delete_rev = section.form_draft_rev;
    section.on_deleted_confirmed("docs", Some(pre_delete_rev));
    assert_eq!(section.editing_id, None);
    assert_eq!(
        section.name.text, "Edited Before Delete",
        "deleting a SideCar must not discard a dirty edit draft entered before clicking Delete"
    );
    assert_eq!(
        section.form_error.as_deref(),
        Some(t("sidecars.open.notFound"))
    );
}
