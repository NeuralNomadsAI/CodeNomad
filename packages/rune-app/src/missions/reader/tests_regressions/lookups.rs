use super::*;

#[test]
fn a_task_link_follows_its_id_through_rename_but_not_key_reuse() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut panel = Panel::new(http.backend.clone(), None, Reads::default(), noop_wake());
        panel.selected = Some("msn_1".into());
        let refresh = |panel: &mut Panel, revision, id: &str, key: &str| {
            let task = serde_json::from_value(json!({
                "id":id, "key":key, "title":key, "role":"specialist", "status":"completed",
                "blockedBy":[], "order":0, "createdAt":1, "updatedAt":revision,
                "dependents":0, "reportCount":0, "outstandingExecution":false
            }))
            .unwrap();
            panel.detail.observe("msn_1", revision);
            panel.detail.snapshot = Some(header_with("msn_1", revision, json!({}), vec![task]));
            panel.poll();
        };
        panel.toggle_task("msn_1", "", "check");
        refresh(&mut panel, 1, "tsk_a", "check");
        assert!(panel.reader.is_task_open("msn_1", "tsk_a"));
        refresh(&mut panel, 2, "tsk_a", "review");
        assert_eq!(panel.selected_task.as_ref().unwrap().task_key, "review");

        panel.invalidate(None, 1.0);
        refresh(&mut panel, 3, "tsk_b", "review");
        assert!(panel.selected_task.is_none());
        assert!(panel.reader.is_task_open("msn_1", "tsk_a"));
    });
}

#[test]
fn a_failed_or_missing_text_is_read_again_on_retry_or_a_newer_revision() {
    crate::platform::block_on(async {
        let phase = Arc::new(AtomicUsize::new(0));
        let phase_c = phase.clone();
        let mock = MockHttp::spawn_query(move |_| match phase_c.load(Ordering::SeqCst) {
            0 => (503, json!({})),
            1 => (404, json!({})),
            _ => text_reply(4, "Restored notes body"),
        })
        .await;
        let backend = mock.backend.clone();

        let (wake_tx, wake_rx) = bounded(32);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let reads = Reads::default();
        let mut reader = Reader::default();
        reader.open_overview("msn_1".into());
        let sel = ContentSelector::mission("notes");
        let key = ("project".into(), "msn_1".into(), sel.clone());
        let snapshot = |revision| {
            header_with(
                "msn_1",
                revision,
                json!({ "notes": { "characters": 19 } }),
                vec![],
            )
        };
        let snap_v3 = snapshot(3);

        wait_until(&wake_rx, || {
            reader.poll(&backend, Some("project"), Some(&snap_v3), &reads, &wake);
            (reader.body_view("project", "msn_1", &sel).status == BodyStatus::Error).then_some(())
        })
        .await;
        assert!(reader.body_view("project", "msn_1", &sel).text.is_none());
        assert!(!reader.poll(&backend, Some("project"), Some(&snap_v3), &reads, &wake));

        phase.store(1, Ordering::SeqCst);
        reader.retry(&key);
        wait_until(&wake_rx, || {
            reader.poll(&backend, Some("project"), Some(&snap_v3), &reads, &wake);
            (reader.body_view("project", "msn_1", &sel).status == BodyStatus::Missing).then_some(())
        })
        .await;

        phase.store(2, Ordering::SeqCst);
        let snap_v4 = snapshot(4);
        wait_until(&wake_rx, || {
            reader.poll(&backend, Some("project"), Some(&snap_v4), &reads, &wake);
            let view = reader.body_view("project", "msn_1", &sel);
            (view.status == BodyStatus::Ready && view.text == Some("Restored notes body"))
                .then_some(())
        })
        .await;
    });
}

#[test]
fn rebinding_after_sign_in_keeps_the_open_reader() {
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut panel = Panel::new(
        backend.clone(),
        Some("project".into()),
        Reads::default(),
        noop_wake(),
    );
    panel.selected = Some("msn_1".into());
    panel.reader.open_overview("msn_1".into());

    assert!(panel.same_workspace(&backend));
    panel.rebind(backend);
    assert!(panel.reader.is_overview_open("msn_1"));
}
