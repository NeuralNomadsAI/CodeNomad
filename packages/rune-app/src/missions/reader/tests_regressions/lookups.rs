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
            json!({ "notes": { "characters": genuine.len(), "digest": genuine_digest } }),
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
            json!({ "notes": { "characters": genuine.len(), "digest": genuine_digest } }),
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
            json!({ "notes": { "characters": genuine.len(), "digest": genuine_digest } }),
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
fn rebind_preserves_open_reader_and_missing_offpage_lookup_keeps_current_view() {
    crate::platform::block_on(async {
        const EMPTY_TASKS: &str = r#"{"taskPage":{"order":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","offset":0,"end":0,"total":60,"reports":2,"counts":{"completed":60}},"tasks":[],"reports":[]}"#;
        const EMPTY_DIGEST: &str = "mJ1imXdP_i7bo88sVwOZGOR9y0Xazue3EWYDorWcORs";
        let mock = MockHttp::spawn(move |header, body| {
            if header.contains("/missions/panel") && body["source"] == "tasks" {
                (
                    200,
                    json!({
                        "available": true,
                        "version": 1,
                        "source": "tasks",
                        "projectID": "project",
                        "missionID": "msn_1",
                        "revision": 5,
                        "discardedEvents": 0,
                        "controlUnavailable": false,
                        "notificationUnavailable": false,
                        "cleanupUnavailable": false,
                        "page": {
                            "digest": EMPTY_DIGEST,
                            "total": 1,
                            "pieces": [{
                                "index": 0,
                                "offset": 0,
                                "characters": EMPTY_TASKS.encode_utf16().count(),
                                "text": EMPTY_TASKS
                            }]
                        }
                    }),
                )
            } else {
                (503, json!({}))
            }
        })
        .await;
        let backend_a = mock.backend.clone();
        let backend_b = backend_a.clone();

        let (wake_tx, wake_rx) = bounded(32);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut panel = Panel::new(backend_a, Some("project".into()), Reads::default(), wake);
        panel.summaries = vec![summary_row("msn_1", "Alpha")];
        panel.detail.observe("msn_1", 5);
        let (done_task, done_rep) = task_and_report(
            "tsk_done",
            "task-done",
            "Completed Work",
            "completed",
            "completed",
            &["task-ghost"],
            0,
        );
        let (other_task, other_rep) = task_and_report(
            "tsk_other",
            "task-other",
            "Other Work",
            "completed",
            "completed",
            &[],
            1,
        );
        panel.detail.snapshot = Some(header_with_reports(
            "msn_1",
            5,
            json!({}),
            vec![done_task, other_task],
            vec![done_rep, other_rep],
            Some(60),
        ));
        panel.selected = Some("msn_1".into());
        panel.reader.open_overview("msn_1".into());

        // Non-destructive off-page lookup for a missing task must keep the overview open and
        // never mark the shared Detail failed.
        panel
            .reader
            .request_task_lookup("msn_1".into(), "task-ghost".into());
        wait_until(&wake_rx, || {
            panel.poll();
            (panel.reader.lookup_missing() == Some("task-ghost")).then_some(())
        })
        .await;
        assert!(panel.reader.is_overview_open("msn_1"));
        assert!(!panel.detail.failed);

        // Rebinding after sign-in on the same workspace preserves the open reader target.
        assert!(panel.same_workspace(&backend_b));
        panel.rebind(backend_b);
        assert!(panel.reader.is_overview_open("msn_1"));
    });
}

#[test]
fn cross_page_report_id_collision_cannot_substitute_foreign_report() {
    let (task_a, _) = task_and_report(
        "tsk_a",
        "task-a",
        "Task A",
        "completed",
        "completed",
        &[],
        0,
    );
    // Foreign top-level report reusing rep_tsk_a under another taskKey must not substitute.
    let foreign_rep: codenomad_client::missions::Report = serde_json::from_value(json!({
        "id": "rep_tsk_a",
        "taskKey": "task-foreign",
        "sessionId": "ses_other",
        "outcome": "completed",
        "excerpt": "Foreign excerpt",
        "createdAt": 9,
        "bodies": { "summary": { "characters": 7, "digest": content_digest("Foreign") } }
    }))
    .unwrap();
    let snap = header_with_reports("msn_1", 2, json!({}), vec![task_a], vec![foreign_rep], None);
    let task = snap.tasks.find_by_key("task-a").unwrap();
    let resolved = current_task_report(&snap, task).expect("nested fallback");
    assert_eq!(resolved.task_key, "task-a");
    assert!(resolved.body("summary").is_none());
}

#[test]
fn failed_offpage_lookup_stays_retryable_instead_of_caching_missing() {
    crate::platform::block_on(async {
        const OFFPAGE_TASKS: &str = r#"{"taskPage":{"order":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","offset":0,"end":0,"total":60,"reports":2,"counts":{"completed":60}},"tasks":[{"id":"tsk_far","key":"task-far","title":"Offpage Task","role":"specialist","status":"completed","blockedBy":[],"order":55,"createdAt":1,"updatedAt":1,"dependents":0,"reportCount":1,"outstandingExecution":false,"bodies":{"brief":{"characters":12,"digest":"mPPnWrHj4vEFmX9TRzV2jvYMian4OZjG3wx189MckAU"}},"report":{"id":"rep_tsk_far","taskKey":"task-far","sessionId":"ses_task","outcome":"completed","excerpt":"Excerpt for task-far","createdAt":2}}],"reports":[{"id":"rep_tsk_far","taskKey":"task-far","sessionId":"ses_task","outcome":"completed","excerpt":"Excerpt for task-far","createdAt":2,"bodies":{"summary":{"characters":24,"digest":"mwKfd7N-_i81PRfQA3tUMgTlcMxZN6otlkuGGAlVLFo"},"evidence":{"characters":20,"digest":"miBWWG3jJlR9rjbI4TGbcmpBlZ8cwEvRfQCGUzUiU-Y"},"next":{"characters":2,"digest":"XukXOxtWTmGv0jWaiXwYC16oOHWpGihTffQgKq1LOqc"}}}]}"#;
        const OFFPAGE_DIGEST: &str = "Ef_gOvbQNxC9Ft1k1PBB0ll16tmt2zrK-4Zg5L9e0QY";
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = calls.clone();
        let mock = MockHttp::spawn(move |header, body| {
            if header.contains("/missions/panel") && body["source"] == "tasks" {
                let n = calls_c.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    (503, json!({"error": "temporary"}))
                } else {
                    (
                        200,
                        json!({
                            "available": true,
                            "version": 1,
                            "source": "tasks",
                            "projectID": "project",
                            "missionID": "msn_1",
                            "revision": 5,
                            "discardedEvents": 0,
                            "controlUnavailable": false,
                            "notificationUnavailable": false,
                            "cleanupUnavailable": false,
                            "page": {
                                "digest": OFFPAGE_DIGEST,
                                "total": 1,
                                "pieces": [{
                                    "index": 0,
                                    "offset": 0,
                                    "characters": OFFPAGE_TASKS.encode_utf16().count(),
                                    "text": OFFPAGE_TASKS
                                }]
                            }
                        }),
                    )
                }
            } else {
                (503, json!({}))
            }
        })
        .await;
        let backend = mock.backend.clone();

        let (wake_tx, wake_rx) = bounded(32);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut panel = Panel::new(backend, Some("project".into()), Reads::default(), wake);
        panel.summaries = vec![summary_row("msn_1", "Alpha")];
        panel.detail.observe("msn_1", 5);
        let (done_task, done_rep) = task_and_report(
            "tsk_done",
            "task-done",
            "Completed Work",
            "completed",
            "completed",
            &["task-far"],
            0,
        );
        let (other_task, other_rep) = task_and_report(
            "tsk_other",
            "task-other",
            "Other Work",
            "completed",
            "completed",
            &[],
            1,
        );
        panel.detail.snapshot = Some(header_with_reports(
            "msn_1",
            5,
            json!({}),
            vec![done_task, other_task],
            vec![done_rep, other_rep],
            Some(60),
        ));
        panel.selected = Some("msn_1".into());
        panel.reader.open_overview("msn_1".into());

        // Transient 503 must report lookup_failed (never cached as lookup_missing).
        panel
            .reader
            .request_task_lookup("msn_1".into(), "task-far".into());
        wait_until(&wake_rx, || {
            panel.poll();
            (panel.reader.lookup_failed() == Some("task-far")).then_some(())
        })
        .await;
        assert!(panel.reader.lookup_missing().is_none());
        assert!(!panel.detail.lookup_settled("", "task-far"));
        assert!(panel.reader.is_overview_open("msn_1"));

        // Clicking again retries the lookup and opens the task once the server recovers.
        panel
            .reader
            .request_task_lookup("msn_1".into(), "task-far".into());
        wait_until(&wake_rx, || {
            panel.poll();
            panel.reader.is_task_open("msn_1", "tsk_far").then_some(())
        })
        .await;
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(panel.reader.lookup_failed().is_none());
    });
}

#[test]
fn failed_offpage_lookup_with_open_reader_and_selected_task_stops_after_one_request() {
    crate::platform::block_on(async {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = calls.clone();
        let mock = MockHttp::spawn(move |header, body| {
            if header.contains("/missions/panel") && body["source"] == "tasks" {
                calls_c.fetch_add(1, Ordering::SeqCst);
                (503, json!({"error": "persistent"}))
            } else {
                (503, json!({}))
            }
        })
        .await;
        let backend = mock.backend.clone();

        let (wake_tx, wake_rx) = bounded(32);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut panel = Panel::new(backend, Some("project".into()), Reads::default(), wake);
        panel.summaries = vec![summary_row("msn_1", "Alpha")];
        panel.detail.observe("msn_1", 5);
        let (done_task, done_rep) = task_and_report(
            "tsk_done",
            "task-done",
            "Completed Work",
            "completed",
            "completed",
            &[],
            0,
        );
        panel.detail.snapshot = Some(header_with_reports(
            "msn_1",
            5,
            json!({}),
            vec![done_task],
            vec![done_rep],
            Some(60),
        ));
        panel.selected = Some("msn_1".into());
        // Open AND select an off-page task simultaneously so both ReaderTarget::Task and
        // selected_task observe the same failing off-page lookup.
        panel.toggle_task("msn_1", "tsk_far", "task-far");
        assert!(panel.selected_task.is_some());
        assert!(panel.reader.is_task_open("msn_1", "tsk_far"));

        wait_until(&wake_rx, || {
            panel.poll();
            (panel.reader.lookup_failed() == Some("task-far")).then_some(())
        })
        .await;
        assert!(
            panel.selected_task.is_some(),
            "transient 503 lookup error must preserve selected_task instead of treating it as disappeared"
        );

        // Subsequent polls must NOT re-dispatch lookup_task in a loop.
        for _ in 0..5 {
            panel.poll();
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "failing off-page lookup must stay bounded to one request"
        );

        // Hiding the panel and closing the reader must not start orphaned off-page lookups.
        panel.show(false);
        let _ = panel.close_reader();
        panel.select_task("msn_1", "tsk_far2", "task-far-2");
        for _ in 0..3 {
            panel.poll();
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "hidden panel with closed reader must not dispatch orphaned off-page lookups"
        );
    });
}

#[test]
fn reselecting_same_mission_cancels_pending_offpage_lookup() {
    crate::platform::block_on(async {
        let mock = MockHttp::spawn(move |_, _| (503, json!({}))).await;
        let backend = mock.backend.clone();

        let mut panel = Panel::new(
            backend,
            Some("project".into()),
            Reads::default(),
            noop_wake(),
        );
        panel.summaries = vec![summary_row("msn_1", "Alpha")];
        panel.detail.observe("msn_1", 5);
        let (done_task, done_rep) = task_and_report(
            "tsk_done",
            "task-done",
            "Completed Work",
            "completed",
            "completed",
            &["task-far"],
            0,
        );
        panel.detail.snapshot = Some(header_with_reports(
            "msn_1",
            5,
            json!({}),
            vec![done_task],
            vec![done_rep],
            Some(60),
        ));
        panel.selected = Some("msn_1".into());
        panel.reader.open_overview("msn_1".into());
        panel
            .reader
            .request_task_lookup("msn_1".into(), "task-far".into());
        assert!(panel.reader.pending_lookup().is_some());

        // Re-selecting the same mission revokes the pending off-page lookup so a late
        // task resolution cannot hijack selection or reopen the task reader.
        panel.select("msn_1");
        assert!(panel.reader.pending_lookup().is_none());

        let (far_task, far_rep) = task_and_report(
            "tsk_far",
            "task-far",
            "Offpage Task",
            "completed",
            "completed",
            &[],
            1,
        );
        let (done_task2, done_rep2) = task_and_report(
            "tsk_done",
            "task-done",
            "Completed Work",
            "completed",
            "completed",
            &["task-far"],
            0,
        );
        panel.detail.snapshot = Some(header_with_reports(
            "msn_1",
            5,
            json!({}),
            vec![done_task2, far_task],
            vec![done_rep2, far_rep],
            Some(2),
        ));
        panel.poll();
        assert!(panel.selected_task.is_none());
        assert!(panel.reader.is_overview_open("msn_1"));
    });
}

#[test]
fn task_reader_shows_coordinator_readout_and_replaced_predecessor_links() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.workspace = "project".into();
        let mut panel = Panel::new(
            backend,
            Some("project".into()),
            Reads::default(),
            noop_wake(),
        );
        panel.summaries = vec![summary_row("msn_1", "Alpha")];
        panel.detail.observe("msn_1", 5);

        let old_task: codenomad_client::missions::Task = serde_json::from_value(json!({
            "id": "tsk_old",
            "key": "task-old",
            "title": "Previous Attempt",
            "role": "developer",
            "status": "withdrawn",
            "replacedByTaskKey": "task-new",
            "blockedBy": [],
            "order": 0,
            "createdAt": 1,
            "updatedAt": 1,
            "dependents": 0,
            "reportCount": 0,
            "outstandingExecution": false
        }))
        .unwrap();
        let new_task: codenomad_client::missions::Task = serde_json::from_value(json!({
            "id": "tsk_new",
            "key": "task-new",
            "title": "Replacement Task",
            "role": "developer",
            "status": "completed",
            "replacesTaskKey": "task-old",
            "blockedBy": [],
            "order": 1,
            "createdAt": 2,
            "updatedAt": 3,
            "dependents": 0,
            "reportCount": 1,
            "outstandingExecution": false
        }))
        .unwrap();
        let readout: codenomad_client::missions::Report = serde_json::from_value(json!({
            "id": "rep_readout",
            "taskKey": "task-new",
            "sessionId": "ses_coord",
            "outcome": "completed",
            "delivery": "coordinator-readout",
            "excerpt": "Coordinator recorded completion cleanly.",
            "createdAt": 3
        }))
        .unwrap();

        panel.detail.snapshot = Some(header_with_reports(
            "msn_1",
            5,
            json!({}),
            vec![old_task, new_task],
            vec![readout],
            None,
        ));
        panel.selected = Some("msn_1".into());
        panel.toggle_task("msn_1", "tsk_new", "task-new");

        let mut rt = Runtime::new(
            panel,
            |p, _| {
                crate::strings::with_locale("en", || {
                    super::view::view(
                        p,
                        |p: &mut Panel| Some(p),
                        |p: &mut Panel, _| {
                            let _ = p.close_reader();
                        },
                    )
                })
            },
            (960.0, 720.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);

        let body_tree = rt.accessibility_json().to_string();
        assert!(
            body_tree.contains("Coordinator note")
                && body_tree.contains("Coordinator recorded completion cleanly."),
            "completed task without own report must show coordinator readout: {body_tree}"
        );

        let (tx, ty) = rt
            .find("mission-reader-toggle-task-technical")
            .expect("technical details disclosure");
        rt.pointer_down(tx, ty);
        rt.pointer_up(tx, ty);
        rt.frame(0.02);

        let tech_tree = rt.accessibility_json().to_string();
        assert!(
            tech_tree.contains("Before") && tech_tree.contains("Previous Attempt"),
            "technical details must list replaced predecessor tasks: {tech_tree}"
        );
        assert!(
            rt.find("mission-reader-predecessor-task-old").is_some(),
            "replaced predecessor must mount a clickable task link"
        );
    });
}
