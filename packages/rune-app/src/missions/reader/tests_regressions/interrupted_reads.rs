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

fn render(panel: Panel) -> Runtime<super::super::tests::TestState> {
    let mut rt = Runtime::new(
        super::super::tests::TestState::new(panel),
        |p, _| {
            crate::strings::with_locale("en", || {
                super::super::view::view(p, super::super::tests::TestState::owner, |_, _| {})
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
fn a_complete_unrecognized_comparator_artifact_is_not_still_loading() {
    crate::platform::block_on(async {
        let raw = r#"{"kind":"comparison","version":2}"#;
        let mock = MockHttp::spawn_query(move |_| {
            text_reply(5, serde_json::from_str::<Value>(raw).unwrap())
        })
        .await;
        let (mut panel, ready) = with_wake(mock.backend.clone());
        let report = json!({
            "id":"r","taskKey":"judge","sessionId":"ses_task","outcome":"completed",
            "createdAt":2,"excerpt":"Verdict",
            "bodies":{"artifact":{"characters":raw.len()}}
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
        ));
        panel.selected = Some("msn_1".into());
        panel.toggle_task("msn_1", "t", "judge");
        let selector = ContentSelector::report("r", "artifact");
        wait_until(&ready, || {
            panel.poll();
            let view = panel.reader.body_view("project", "msn_1", &selector);
            (view.status == BodyStatus::Ready && view.text == Some(raw)).then_some(())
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
