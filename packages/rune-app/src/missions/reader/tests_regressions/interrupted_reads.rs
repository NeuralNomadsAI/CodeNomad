use super::*;

fn with_wake(backend: Backend) -> (Panel, Receiver<()>) {
    let (wake, ready) = bounded(8);
    let panel = Panel::new(
        backend,
        Some("project".into()),
        Reads::default(),
        Arc::new(move || {
            let _ = wake.try_send(());
        }),
    );
    (panel, ready)
}

fn render(panel: Panel) -> Runtime<Panel> {
    let mut rt = Runtime::new(
        panel,
        |p, _| {
            crate::strings::with_locale("en", || {
                super::super::view::view(p, |p: &mut Panel| Some(p), |_, _| {})
            })
        },
        (960.0, 720.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt
}

#[test]
fn suspending_the_reader_disconnects_an_unfinished_playbook_read() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut panel = Panel::new(http.backend.clone(), None, Reads::default(), noop_wake());
        panel.reader.open_playbook(Template::Debug);
        panel.poll();
        let read = http.accept().await;
        assert!(read.header.starts_with("GET /api/missions/playbooks?"));
        panel.suspend();
        tokio::time::timeout(Duration::from_secs(2), read.disconnected())
            .await
            .expect("inactive tab kept the playbook transfer open");
    });
}

#[test]
fn a_playbook_error_queued_before_rebind_cannot_park_the_new_reader() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (mut panel, ready) = with_wake(http.backend.clone());
        panel.reader.open_playbook(Template::Debug);
        panel.poll();
        http.accept().await.reply(503, json!({})).await;
        wait(ready.recv()).await.unwrap();
        panel.rebind(http.backend.clone());
        panel.poll();
        assert!(
            !panel.reader.playbook_failed(),
            "pre-rebind error published"
        );
        let fresh = http.accept().await;
        assert!(fresh.header.starts_with("GET /api/missions/playbooks?"));
    });
}

#[test]
fn retrying_a_failed_map_refresh_keeps_the_offpage_dependency_requested() {
    crate::platform::block_on(async {
        let mock = MockHttp::spawn(|_, _| (503, json!({}))).await;
        let (mut panel, ready) = with_wake(mock.backend.clone());
        let (task, report) = task_and_report(
            "here",
            "here",
            "Here",
            "completed",
            "completed",
            &["far"],
            0,
        );
        panel.selected = Some("msn_1".into());
        panel.detail.observe("msn_1", 5);
        panel.detail.snapshot = Some(header_with_reports(
            "msn_1",
            5,
            json!({}),
            vec![task],
            vec![report],
            Some(51),
        ));
        panel.toggle_task("msn_1", "here", "here");
        panel.detail.refresh();
        wait_until(&ready, || {
            panel.poll();
            panel.detail.failed.then_some(())
        })
        .await;
        let mut rt = render(panel);
        assert!(rt.find("mission-reader-dep-far").is_some());
        rt.click("mission-reader-dep-far");
        rt.update(|p, _| {
            p.poll();
        });
        rt.frame(0.02);
        assert!(rt.find("mission-reader-detail-retry").is_some());
        rt.click("mission-reader-detail-retry");
        assert!(rt.state.detail.busy());
        assert_eq!(rt.state.reader.pending_lookup(), Some(("msn_1", "far")));
    });
}

#[test]
fn a_newer_body_than_the_header_still_loads_enough_to_render_its_first_page() {
    crate::platform::block_on(async {
        let notes = "x".repeat(32_769);
        let digest = content_digest(&notes);
        for expected in [digest.clone(), content_digest(&"y".repeat(notes.len()))] {
            let http = Http::new().await;
            let (mut panel, ready) = with_wake(http.backend.clone());
            let snapshot = header_with(
                "msn_1",
                5,
                json!({"notes":{"digest":expected,"characters":notes.len()}}),
                vec![],
            );
            panel.reader.open_overview("msn_1".into());
            let mut poll = || {
                panel.reader.poll(
                    &panel.backend,
                    Some("project"),
                    Some(&snapshot),
                    &panel.reads,
                    &panel.wake,
                );
            };
            poll();
            for offset in [0, 32_768] {
                let req = wait(http.accept()).await;
                let (_, body) = slice_reply(
                    6,
                    "mission",
                    "notes",
                    json!({}),
                    &digest,
                    &notes,
                    offset,
                    32_768,
                    false,
                );
                req.reply(200, body).await;
                wait(ready.recv()).await.unwrap();
                poll();
            }
            let selector = ContentSelector::mission("notes");
            let view = panel.reader.body_view("project", "msn_1", &selector);
            assert_eq!(view.body.unwrap().text, notes);
        }
    });
}

#[test]
fn a_complete_unrecognized_comparator_artifact_is_not_still_loading() {
    crate::platform::block_on(async {
        let raw = r#"{"kind":"comparison","version":2}"#;
        let digest = content_digest(raw);
        let mock = MockHttp::spawn_query(move |_| {
            slice_reply(
                5,
                "report",
                "artifact",
                json!({"reportId":"r"}),
                &content_digest(raw),
                raw,
                0,
                6000,
                true,
            )
        })
        .await;
        let (mut panel, ready) = with_wake(mock.backend.clone());
        let report = json!({
            "id":"r","taskKey":"judge","sessionId":"ses_task","outcome":"completed",
            "createdAt":2,"excerpt":"Verdict",
            "bodies":{"artifact":{"characters":raw.len(),"digest":digest}}
        });
        let task = serde_json::from_value(json!({
            "id":"t","key":"judge","title":"Judge","role":"comparator","status":"completed",
            "blockedBy":[],"order":0,"createdAt":1,"updatedAt":2,"dependents":0,
            "reportCount":1,"outstandingExecution":false,"report":report
        }))
        .unwrap();
        panel.detail.observe("msn_1", 5);
        panel.detail.snapshot = Some(header_with_reports(
            "msn_1",
            5,
            json!({}),
            vec![task],
            vec![serde_json::from_value(report).unwrap()],
            None,
        ));
        panel.selected = Some("msn_1".into());
        panel.toggle_task("msn_1", "t", "judge");
        let selector = ContentSelector::report("r", "artifact");
        wait_until(&ready, || {
            panel.poll();
            let view = panel.reader.body_view("project", "msn_1", &selector);
            (view.status == BodyStatus::Ready && view.body.is_some_and(|b| b.text == raw))
                .then_some(())
        })
        .await;
        let rt = render(panel);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Verdict"));
        assert!(
            !tree.contains("Reading content"),
            "completed artifact still reports loading"
        );
    });
}
