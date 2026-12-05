use super::*;
use serde_json::json;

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
