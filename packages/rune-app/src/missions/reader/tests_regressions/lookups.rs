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
fn tampered_body_digest_fails_closed_and_older_not_found_unparks_on_restore() {
    crate::platform::block_on(async {
        let genuine = "Restored notes body";
        let genuine_digest = content_digest(genuine);
        let phase = Arc::new(AtomicUsize::new(0));
        let phase_c = phase.clone();
        let d_c = genuine_digest.clone();
        let mock = MockHttp::spawn_query(move |_| match phase_c.load(Ordering::SeqCst) {
            0 => slice_reply(
                3,
                "mission",
                "notes",
                json!({}),
                &d_c,
                "TAMPERED notes body",
                0,
                6000,
                false,
            ),
            1 => (
                200,
                json!({
                    "available": true,
                    "version": 1,
                    "projectID": "project",
                    "missionID": "msn_1",
                    "revision": 4,
                    "refused": "content-not-found"
                }),
            ),
            _ => slice_reply(
                5,
                "mission",
                "notes",
                json!({}),
                &d_c,
                genuine,
                0,
                6000,
                false,
            ),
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
        let snap_v3 = header_with(
            "msn_1",
            3,
            json!({ "notes": { "characters": genuine.len() } }),
            vec![],
        );

        wait_until(&wake_rx, || {
            reader.poll(&backend, Some("project"), Some(&snap_v3), &reads, &wake);
            (reader.body_view("project", "msn_1", &sel).status == BodyStatus::Error).then_some(())
        })
        .await;
        assert!(reader.body_view("project", "msn_1", &sel).body.is_none());
        assert!(
            reader
                .request_copy(
                    key.clone(),
                    Some(genuine_digest.clone()),
                    genuine.len() as u64
                )
                .is_none()
        );

        phase.store(1, Ordering::SeqCst);
        let snap_v4 = header_with(
            "msn_1",
            4,
            json!({ "notes": { "characters": genuine.len() } }),
            vec![],
        );
        reader.retry(&key);
        wait_until(&wake_rx, || {
            reader.poll(&backend, Some("project"), Some(&snap_v4), &reads, &wake);
            (reader.body_view("project", "msn_1", &sel).status == BodyStatus::Missing).then_some(())
        })
        .await;

        phase.store(2, Ordering::SeqCst);
        let snap_v5 = header_with(
            "msn_1",
            5,
            json!({ "notes": { "characters": genuine.len() } }),
            vec![],
        );
        wait_until(&wake_rx, || {
            reader.poll(&backend, Some("project"), Some(&snap_v5), &reads, &wake);
            reader
                .body_view("project", "msn_1", &sel)
                .body
                .is_some_and(|b| b.text == genuine)
                .then_some(())
        })
        .await;
        assert_eq!(
            reader
                .request_copy(key, Some(genuine_digest), genuine.len() as u64)
                .as_deref(),
            Some(genuine)
        );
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
