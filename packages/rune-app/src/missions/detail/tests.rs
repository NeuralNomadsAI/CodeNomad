use super::*;
use serde_json::json;

#[test]
fn selected_mission_loads_remaining_tasks_without_another_click() {
    crate::platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let mut detail = Detail::default();
        detail.observe("mission", 1);
        let order = "a".repeat(43);
        let header = serde_json::from_value(json!({
            "root":{"version":1,"id":"mission","projectID":"project","projectCanonical":"/repo",
                "status":"active","template":"custom","coordinatorSessionId":"session","revision":1,"excerpt":"",
                "createdAt":1,"updatedAt":1,"historyTruncated":false,"bodies":{}},
            "collections":{},
            "tasks":{"page":{"order":order,"offset":0,"end":50,"total":51,"counts":{"ready":51},"reports":0},
                "pins":[],"reportPins":[],"version":"v1"}
        })).unwrap();
        let task = |i| {
            json!({
                "id":format!("n-{i}"),"key":format!("task-{i}"),"title":"Task","role":"worker",
                "status":"ready","order":i,"blockedBy":[],"reportCount":0,"createdAt":1,"updatedAt":1,
                "dependents":0,"outstandingExecution":false
            })
        };
        let rows = (0..50)
            .map(|i| serde_json::from_value(task(i)).unwrap())
            .collect();
        detail.staged = Some((
            Demand::Refresh,
            Ok(Answer::New(header, rows, HashMap::new(), 50)),
        ));
        let reads = Reads::default();
        let wake: Wake = std::sync::Arc::new(|| {});
        let poll = |d: &mut Detail| {
            d.poll(&http.backend, "project", "mission", Some(1), &reads, &wake);
            if d.continue_tasks() {
                d.poll(&http.backend, "project", "mission", None, &reads, &wake);
            }
        };
        poll(&mut detail);
        let request = http.accept().await;
        assert_eq!(request.body["task"]["offset"], 50);
        assert!(detail.header_authoritative());
        request.reply(503, json!({})).await;
        tokio::time::timeout(Duration::from_secs(3), async {
            while detail.busy() {
                poll(&mut detail);
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(detail.failed && detail.header_authoritative());
        detail.lookup_task(None, Some("task-50"));
        assert!(
            detail.busy(),
            "a failed continuation must not block a reader link"
        );
        poll(&mut detail);
        let request = http.accept().await;
        assert_eq!(request.body["task"]["keys"], json!(["task-50"]));
        let text = json!({
            "taskPage":{"order":order,"offset":0,"end":0,"total":51,"counts":{"ready":51},"reports":0},
            "tasks":[task(50)],"reports":[]
        }).to_string();
        request.reply(200, json!({
            "available":true,"version":1,"projectID":"project","missionID":"mission","source":"tasks","revision":1,
            "discardedEvents":0,"controlUnavailable":false,"notificationUnavailable":false,"cleanupUnavailable":false,
            "page":{"total":1,"digest":codenomad_client::missions::content_digest(&format!("[{text}]")),
                "pieces":[{"index":0,"offset":0,"characters":text.len(),"text":text}]}
        })).await;
        tokio::time::timeout(Duration::from_secs(3), async {
            while detail.busy() {
                poll(&mut detail);
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(!detail.failed && detail.header_authoritative());
        detail.observe("mission", 2);
        assert!(!detail.header_authoritative());
        assert_eq!(detail.snapshot.unwrap().tasks.len(), 51);
    });
}

#[test]
fn changed_task_order_keeps_the_unverified_tail_visible_through_failure_and_retry() {
    use crate::files::test_http::{Http, wait};
    use codenomad_client::missions::TaskStatus;

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut detail = Detail::default();
        detail.observe("mission", 1);
        let reads = Reads::default();
        let wake: Wake = Arc::new(|| {});
        let poll = |d: &mut Detail| {
            d.poll(&http.backend, "project", "mission", None, &reads, &wake);
        };
        let header = |revision, order: &str| {
            serde_json::from_value(json!({
                "root":{"version":1,"id":"mission","projectID":"project","projectCanonical":"/repo",
                    "status":"active","template":"custom","coordinatorSessionId":"session","revision":revision,
                    "excerpt":"","createdAt":1,"updatedAt":2,"historyTruncated":false,"bodies":{}},
                "collections":{},
                "tasks":{"page":{"order":order.repeat(43),"offset":0,"end":50,"total":105,
                    "counts":{"ready":104,"completed":1},"reports":0},"pins":[],"reportPins":[],"version":"v1"}
            })).unwrap()
        };
        let task = |i, done| {
            json!({
                "id":format!("n-{i}"),"key":format!("task-{i}"),"title":"Task","role":"worker",
                "status":if done {"completed"} else {"ready"},"order":i,"blockedBy":[],"reportCount":0,
                "createdAt":1,"updatedAt":2,"dependents":0,"outstandingExecution":false
            })
        };
        let rows = |end, completed| {
            (0..end)
                .map(|i| serde_json::from_value(task(i, i == completed)).unwrap())
                .collect()
        };
        detail.snapshot = Some(Snapshot {
            header: header(1, "a"),
            tasks: Rc::new(TaskRows::new(rows(105, 104))),
            reports: HashMap::new(),
            end: 105,
            attention_end: 0,
        });
        detail.staged = Some((
            Demand::Refresh,
            Ok(Answer::New(header(2, "b"), rows(50, 0), HashMap::new(), 50)),
        ));
        poll(&mut detail);
        assert!(detail.continue_tasks());
        poll(&mut detail);
        let request = http.accept().await;
        assert_eq!(request.body["task"]["offset"], 50);
        assert_eq!(request.body["task"]["order"], "b".repeat(43));
        let check_tail = |detail: &Detail| {
            let snap = detail.snapshot.as_ref().unwrap();
            assert_eq!(snap.end, 50);
            assert_eq!(snap.tasks.len(), 50);
            assert_eq!(snap.tasks.iter().count(), 50);
            assert!(!snap.tasks.contains("task-104"));
            assert!(snap.tasks.find_by_id_or_key("n-104", "task-104").is_none());
            let displayed = snap.tasks.displayed();
            assert_eq!(displayed.len(), 105);
            assert_eq!(displayed[0].status, TaskStatus::Completed);
            assert_eq!(displayed[104].status, TaskStatus::Completed);
        };
        check_tail(&detail);
        request.reply(503, json!({})).await;
        wait(async {
            while detail.busy() {
                poll(&mut detail);
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(detail.failed);
        check_tail(&detail);
        detail.retry();
        for (start, end) in [(50_u64, 100), (100, 105)] {
            poll(&mut detail);
            let request = http.accept().await;
            assert_eq!(request.body["task"]["offset"], start);
            let text = json!({
                "taskPage":{"order":"b".repeat(43),"offset":start,"end":end,"total":105,
                    "counts":{"ready":104,"completed":1},"reports":0},
                "tasks":(start..end).map(|i| task(i, false)).collect::<Vec<_>>(),"reports":[]
            })
            .to_string();
            request.reply(200, json!({
                "available":true,"version":1,"projectID":"project","missionID":"mission","source":"tasks","revision":2,
                "discardedEvents":0,"controlUnavailable":false,"notificationUnavailable":false,"cleanupUnavailable":false,
                "page":{"total":1,"digest":codenomad_client::missions::content_digest(&format!("[{text}]")),
                    "pieces":[{"index":0,"offset":0,"characters":text.len(),"text":text}]}
            })).await;
            wait(async {
                while detail.busy() {
                    poll(&mut detail);
                    tokio::task::yield_now().await;
                }
            })
            .await;
            let snap = detail.snapshot.as_ref().unwrap();
            assert_eq!(snap.tasks.len(), end);
            assert_eq!(snap.tasks.displayed().len(), 105);
            assert_eq!(detail.continue_tasks(), end < 105);
        }
        let snap = detail.snapshot.unwrap();
        assert_eq!(snap.tasks.displayed()[104].status, TaskStatus::Ready);
        assert!(snap.tasks.contains("task-104"));
    });
}

#[test]
fn never_publishes_a_header_or_task_page_below_an_observed_revision() {
    let mut detail = Detail::default();
    detail.observe("mission", 8);
    detail.observe("mission", 7);
    let descriptor = json!({"characters":0,"digest":"","total":0,"array":true});
    let header = |revision| {
        serde_json::from_value(json!({
        "root":{"version":1,"id":"mission","projectID":"project","projectCanonical":"/fixture",
            "excerpt":"Fixture","template":"custom","status":"active","coordinatorSessionId":"session",
            "revision":revision,"createdAt":1,"updatedAt":1,"historyTruncated":false,"bodies":{}},
        "collections":{"actors":descriptor,"history":descriptor,"reports":descriptor},
        "tasks":{"page":{"order":"","offset":0,"end":0,"total":0,"counts":{},"reports":0},
            "pins":[],"reportPins":[],"version":""}
    })).unwrap()
    };
    let backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
    let reads = Reads::default();
    let wake: Wake = std::sync::Arc::new(|| {});
    for revision in [7, 8] {
        let (send, inbox) = bounded(1);
        send.try_send(Ok(Answer::New(header(revision), vec![], HashMap::new(), 0)))
            .ok()
            .unwrap();
        detail.active = Some((Demand::Refresh, CancelToken::new().0, inbox));
        assert!(detail.poll(&backend, "project", "mission", None, &reads, &wake));
        assert_eq!(
            detail
                .snapshot
                .as_ref()
                .map(|snapshot| snapshot.header.root.revision),
            (revision == 8).then_some(8)
        );
    }
    detail.observe("mission", 9);
    let (send, inbox) = bounded(1);
    let page = serde_json::from_value(json!({
        "taskPage":{"order":"","offset":0,"end":1,"total":1,"counts":{"ready":1},"reports":0},
        "tasks":[],"reports":[]
    }))
    .unwrap();
    send.try_send(Ok(Answer::More(page, 8))).ok().unwrap();
    detail.active = Some((Demand::More, CancelToken::new().0, inbox));
    assert!(detail.poll(&backend, "project", "mission", None, &reads, &wake));
    assert_eq!(detail.snapshot.as_ref().unwrap().end, 0);
    assert!(detail.failed && matches!(detail.retry, Some(Demand::Refresh)));
    let (send, inbox) = bounded(1);
    send.try_send(Err(RevisionChanged(10).into())).ok().unwrap();
    detail.active = Some((Demand::More, CancelToken::new().0, inbox));
    assert_eq!(detail.revision_floor("mission", Some(8)), Some(10));
    assert_eq!(detail.revision_floor("other", Some(8)), Some(8));
    assert!(detail.poll(&backend, "project", "mission", None, &reads, &wake));
    assert_eq!(detail.revision_floor("mission", Some(8)), Some(10));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn marked_cancel_signal_skips_queued_background_work_when_permit_frees() {
    crate::platform::block_on(async {
        use std::{future::poll_fn, task::Poll};

        let reads = Reads::with_shared_limit(2);
        let (_hold, alive) = bounded(1);
        let p1 = reads.background(&alive).await.unwrap();
        let _p2 = reads.background(&alive).await.unwrap();
        let (token, signal) = CancelToken::new();
        let never_run = async { panic!("marked read must stay cancelled") };
        let mut waiting = std::pin::pin!(signal.with_background(&reads, never_run));
        poll_fn(|cx| {
            assert!(waiting.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;

        // Wake the queued read with a permit while its cancellation channel is still open.
        token.mark_aborted();
        drop(p1);
        let result: Option<()> = tokio::time::timeout(Duration::from_secs(5), &mut waiting)
            .await
            .expect("queued task must settle once a permit frees");
        assert!(result.is_none());
        token.cancel();
    });
}
