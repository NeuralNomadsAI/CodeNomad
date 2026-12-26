use super::*;
use crate::{
    files::test_http::{Http, wait},
    missions::test_map::{answer, step},
};
use serde_json::json;

#[test]
fn an_older_answer_is_read_once_more_and_a_failed_read_keeps_the_plan() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut detail = Detail::default();
        let reads = Reads::default();
        let wake: Wake = Arc::new(|| {});
        let poll = |d: &mut Detail| {
            d.poll(&http.backend, "project", "mission", Some(2), &reads, &wake);
        };
        let map = |revision| -> serde_json::Value {
            let plan = json!([step("run", "running", json!({}))]);
            serde_json::from_str(&answer("project", "mission", revision, json!({}), plan)).unwrap()
        };
        poll(&mut detail);
        let request = http.accept().await;
        assert!(
            request
                .header
                .starts_with("GET /api/workspaces/owned/missions/v3/mission/map ")
        );
        request.reply(200, map(1)).await;
        http.accept().await.reply(200, map(2)).await;
        wait(async {
            while detail.busy() {
                poll(&mut detail);
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(!detail.failed && detail.header_authoritative());
        assert_eq!(detail.snapshot.as_ref().unwrap().header.root.revision, 2);

        detail.refresh();
        poll(&mut detail);
        http.accept().await.reply(503, json!({})).await;
        wait(async {
            while detail.busy() {
                poll(&mut detail);
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(detail.failed && !detail.header_authoritative());
        let snapshot = detail.snapshot.as_ref().unwrap();
        assert!(snapshot.tasks.find_by_key("run").is_some());

        detail.retry();
        poll(&mut detail);
        http.accept().await.reply(200, map(2)).await;
        wait(async {
            while detail.busy() {
                poll(&mut detail);
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(!detail.failed && detail.header_authoritative());
        http.quiet().await;
    });
}

#[test]
fn never_publishes_a_map_below_an_observed_revision() {
    let mut detail = Detail::default();
    detail.observe("mission", 8);
    detail.observe("mission", 7);
    let map = |revision| MissionMap {
        header: serde_json::from_value(json!({
            "root":{"id":"mission","projectID":"project","projectCanonical":"/fixture",
                "excerpt":"Fixture","template":"custom","status":"active",
                "coordinatorSessionId":"session","revision":revision}
        }))
        .unwrap(),
        tasks: vec![],
        reports: vec![],
        through: 1.0,
    };
    let backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
    let reads = Reads::default();
    let wake: Wake = Arc::new(|| {});
    for revision in [7, 8] {
        let (send, inbox) = bounded(1);
        send.try_send(Ok(map(revision))).ok().unwrap();
        detail.active = Some((CancelToken::new().0, inbox));
        assert!(detail.poll(&backend, "project", "mission", None, &reads, &wake));
        assert_eq!(
            detail
                .snapshot
                .as_ref()
                .map(|snapshot| snapshot.header.root.revision),
            (revision == 8).then_some(8)
        );
    }
    assert!(detail.header_authoritative());
    detail.observe("mission", 9);
    assert!(!detail.header_authoritative());
    assert!(detail.live_actors().is_none());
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
        let result: Option<()> = tokio::time::timeout(Duration::from_secs(30), &mut waiting)
            .await
            .expect("queued task must settle once a permit frees");
        assert!(result.is_none());
        token.cancel();
    });
}
