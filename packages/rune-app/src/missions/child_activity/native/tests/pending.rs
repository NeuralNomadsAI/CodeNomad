use super::super::{CHILD_CONCURRENCY, fill_unknown_actors, observe, pending::pending};
use crate::{files::test_http::Http, missions::detail::CancelToken, platform::reads::Reads};
use codenomad_client::missions::{ActorState, NativeChild, RequestIdentity, TaskMark};
use serde_json::json;
use std::{
    collections::HashMap,
    sync::atomic::{AtomicUsize, Ordering},
};

#[test]
fn pending_overlaps_permission_and_form_and_returns_none_on_cancel_after_fast_form() {
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::Notify;

    crate::platform::block_on(async {
        // 1. Prove intra-actor overlap deterministically: hold the first request until the
        //    second arrives on the server before replying to either (would deadlock if sequential).
        let http = Http::new().await;
        let backend = http.backend.clone();
        let server = tokio::spawn(async move {
            let first = http.accept().await;
            let second = http.accept().await;
            let (perm_req, form_req) = if first.header.contains("/ses_overlap/permission") {
                assert!(second.header.contains("/ses_overlap/form"));
                (first, second)
            } else {
                assert!(first.header.contains("/ses_overlap/form"));
                assert!(second.header.contains("/ses_overlap/permission"));
                (second, first)
            };
            perm_req.reply(200, json!({"data": []})).await;
            form_req
                .reply(
                    200,
                    json!({"data":[{"id":"form_1","sessionID":"ses_overlap","title":"Q","fields":[{"type":"text","name":"n","label":"N"}]}]}),
                )
                .await;
        });
        let (_cancel, signal) = CancelToken::new();
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            pending(&backend, "ses_overlap", &Reads::default(), &signal),
        )
        .await
        .expect("overlapped permission and form reads must not deadlock");
        assert_eq!(
            result,
            Some((
                ActorState::Form,
                RequestIdentity {
                    session_id: "ses_overlap".into(),
                    id: "form_1".into(),
                    form: true,
                },
            ))
        );
        server.await.unwrap();

        // 2. Fast form completion followed by cancel.cancel() while permission is in flight
        //    must return None rather than emitting ActorState::Form.
        let http = Http::new().await;
        let backend = http.backend.clone();
        let form_replied = Arc::new(Notify::new());
        let form_replied_srv = Arc::clone(&form_replied);
        let server = tokio::spawn(async move {
            let first = http.accept().await;
            let second = http.accept().await;
            let (_held_perm, form_req) = if first.header.contains("/ses_cancel/permission") {
                (first, second)
            } else {
                (second, first)
            };
            form_req
                .reply(
                    200,
                    json!({"data":[{"id":"form_c","sessionID":"ses_cancel","title":"Q","fields":[{"type":"text","name":"n","label":"N"}]}]}),
                )
                .await;
            form_replied_srv.notify_one();
            std::future::pending::<()>().await;
        });
        let (cancel, signal) = CancelToken::new();
        let cancel_task = tokio::spawn(async move {
            form_replied.notified().await;
            tokio::time::sleep(Duration::from_millis(25)).await;
            cancel.cancel();
        });
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            pending(&backend, "ses_cancel", &Reads::default(), &signal),
        )
        .await
        .expect("cancelled pending() must return promptly");
        assert_eq!(result, None);
        cancel_task.await.unwrap();
        server.abort();

        // 3. Fast form completion followed by mark_aborted() and then empty permissions
        //    completion must also return None rather than emitting ActorState::Form.
        let http = Http::new().await;
        let backend = http.backend.clone();
        let form_replied = Arc::new(Notify::new());
        let form_replied_srv = Arc::clone(&form_replied);
        let abort_marked = Arc::new(Notify::new());
        let abort_marked_srv = Arc::clone(&abort_marked);
        let server = tokio::spawn(async move {
            let first = http.accept().await;
            let second = http.accept().await;
            let (perm_req, form_req) = if first.header.contains("/ses_abort/permission") {
                (first, second)
            } else {
                (second, first)
            };
            form_req
                .reply(
                    200,
                    json!({"data":[{"id":"form_a","sessionID":"ses_abort","title":"Q","fields":[{"type":"text","name":"n","label":"N"}]}]}),
                )
                .await;
            form_replied_srv.notify_one();
            abort_marked_srv.notified().await;
            let _ = perm_req.try_reply(200, json!({"data": []})).await;
        });
        let (cancel, signal) = CancelToken::new();
        let abort_task = tokio::spawn(async move {
            form_replied.notified().await;
            tokio::time::sleep(Duration::from_millis(25)).await;
            cancel.mark_aborted();
            abort_marked.notify_one();
            cancel
        });
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            pending(&backend, "ses_abort", &Reads::default(), &signal),
        )
        .await
        .expect("aborted pending() must return promptly");
        assert_eq!(result, None);
        let _cancel = abort_task.await.unwrap();
        server.await.unwrap();
    });
}

fn spawn_acceptor(
    http: Http,
) -> (
    tokio::sync::mpsc::UnboundedReceiver<crate::files::test_http::Request>,
    tokio::task::JoinHandle<()>,
) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let handle = tokio::spawn(async move {
        loop {
            let req = http.accept().await;
            if tx.send(req).is_err() {
                break;
            }
        }
    });
    (rx, handle)
}

async fn recv_request(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::files::test_http::Request>,
) -> crate::files::test_http::Request {
    tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
        .await
        .expect("timed out waiting for expected request")
        .expect("acceptor channel closed unexpectedly")
}

#[test]
fn pending_reads_run_with_bounded_concurrency_preserving_order_and_errors() {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    crate::platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let (mut rx, acceptor) = spawn_acceptor(http);
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight_srv = Arc::clone(&max_in_flight);
        let t1_form_before_perm = Arc::new(AtomicBool::new(false));
        let t1_form_before_perm_srv = Arc::clone(&t1_form_before_perm);
        let t6_before_t4 = Arc::new(AtomicBool::new(false));
        let t6_before_t4_srv = Arc::clone(&t6_before_t4);

        let server = tokio::spawn(async move {
            let coord = recv_request(&mut rx).await;
            assert!(coord.header.contains("/ses_coord/message?limit=100"));
            coord.reply(200, json!({"data": []})).await;

            let active = recv_request(&mut rx).await;
            assert!(active.header.contains("/session/active "));
            active.reply(200, json!({"data": {"ses_t3": true}})).await;

            // Deterministically collect the full initial concurrent wave (3 workers * 2 reads).
            let mut held = Vec::with_capacity(CHILD_CONCURRENCY);
            while held.len() < CHILD_CONCURRENCY {
                held.push(recv_request(&mut rx).await);
            }
            // Cancel-safe quiet check on the channel confirms no extra request exceeded the cap.
            assert!(
                tokio::time::timeout(Duration::from_millis(50), rx.recv())
                    .await
                    .is_err(),
                "concurrent pending reads must not exceed CHILD_CONCURRENCY ({CHILD_CONCURRENCY})"
            );
            max_in_flight_srv.fetch_max(held.len(), Ordering::SeqCst);

            // Both t1/form and t1/permission must be in flight together in the initial wave;
            // reply to t1/form strictly before t1/permission to prove Permission precedence.
            assert!(
                held.iter()
                    .any(|req| req.header.contains("/ses_t1/permission"))
            );
            let t1_form_idx = held
                .iter()
                .position(|req| req.header.contains("/ses_t1/form"))
                .expect("t1/form must arrive concurrently with t1/permission");
            let t1_form = held.remove(t1_form_idx);
            let _ = t1_form
                .try_reply(
                    200,
                    json!({"data":[{"id":"form_1","sessionID":"ses_t1","title":"Q1","fields":[{"type":"text","name":"n","label":"N"}]}]}),
                )
                .await;
            let mut t1_form_replied = true;
            let mut t6_perm_replied = false;

            loop {
                while let Ok(next) = rx.try_recv() {
                    held.push(next);
                }
                max_in_flight_srv.fetch_max(held.len(), Ordering::SeqCst);
                assert!(
                    held.len() <= CHILD_CONCURRENCY,
                    "in-flight pending reads ({}) exceeded CHILD_CONCURRENCY ({CHILD_CONCURRENCY})",
                    held.len()
                );

                // Reply to other Wave-1 requests (t2/t3) before t1/permission, wait until
                // t4/form is held before replying to t6/permission, and keep t4/form held
                // until t6/permission has been replied first.
                let t4_form_held = held.iter().any(|req| req.header.contains("/ses_t4/form"));
                let pick = held
                    .iter()
                    .position(|req| {
                        !req.header.contains("/ses_t1/permission")
                            && !req.header.contains("/ses_t4/form")
                            && !req.header.contains("/ses_t6/permission")
                    })
                    .or_else(|| {
                        t1_form_replied
                            .then(|| {
                                held.iter()
                                    .position(|req| req.header.contains("/ses_t1/permission"))
                            })
                            .flatten()
                    })
                    .or_else(|| {
                        t4_form_held
                            .then(|| {
                                held.iter()
                                    .position(|req| req.header.contains("/ses_t6/permission"))
                            })
                            .flatten()
                    })
                    .or_else(|| {
                        t6_perm_replied
                            .then(|| {
                                held.iter()
                                    .position(|req| req.header.contains("/ses_t4/form"))
                            })
                            .flatten()
                    });

                let Some(pick) = pick else {
                    held.push(recv_request(&mut rx).await);
                    continue;
                };
                let req = held.remove(pick);

                let (status, body) = if req.header.contains("/ses_t1/permission") {
                    assert!(t1_form_replied);
                    t1_form_before_perm_srv.store(true, Ordering::SeqCst);
                    (
                        200,
                        json!({"data":[{"id":"perm_1","sessionID":"ses_t1","action":"edit","resources":["a.rs"]}]}),
                    )
                } else if req.header.contains("/ses_t1/form") {
                    t1_form_replied = true;
                    (
                        200,
                        json!({"data":[{"id":"form_1","sessionID":"ses_t1","title":"Q1","fields":[{"type":"text","name":"n","label":"N"}]}]}),
                    )
                } else if req.header.contains("/ses_t2/permission") {
                    (500, json!({"error":"boom"}))
                } else if req.header.contains("/ses_t2/form") {
                    (
                        200,
                        json!({"data":[{"id":"form_2","sessionID":"ses_t2","title":"Q2","fields":[{"type":"text","name":"n","label":"N"}]}]}),
                    )
                } else if req.header.contains("/ses_t3/permission") {
                    (200, json!({"data":[]}))
                } else if req.header.contains("/ses_t3/form") {
                    (500, json!({"error":"boom"}))
                } else if req.header.contains("/ses_t4/permission") {
                    (200, json!({"data":[]}))
                } else if req.header.contains("/ses_t4/form") {
                    assert!(
                        t6_perm_replied,
                        "t4/form must not be replied before t6/permission"
                    );
                    (
                        200,
                        json!({"data":[{"id":"form_4","sessionID":"ses_t4","title":"Q4","fields":[{"type":"text","name":"n","label":"N"}]}]}),
                    )
                } else if req.header.contains("/ses_t5/permission")
                    || req.header.contains("/ses_t5/form")
                {
                    (200, json!({"data":[]}))
                } else if req.header.contains("/ses_t6/permission") {
                    assert!(held.iter().any(|r| r.header.contains("/ses_t4/form")));
                    t6_before_t4_srv.store(true, Ordering::SeqCst);
                    t6_perm_replied = true;
                    (
                        200,
                        json!({"data":[{"id":"perm_6","sessionID":"ses_t6","action":"bash","resources":["ls"]}]}),
                    )
                } else if req.header.contains("/ses_t6/form") {
                    (200, json!({"data":[]}))
                } else {
                    panic!("unexpected request: {}", req.header);
                };
                let _ = req.try_reply(status, body).await;
            }
        });

        let tasks: Vec<TaskMark> = (1..=6)
            .map(|i| {
                serde_json::from_value(
                    json!({"id":format!("id_{i}"),"key":format!("t{i}"),"status":"ready","updatedAt":1}),
                )
                .unwrap()
            })
            .collect();
        let children: Vec<NativeChild> = (1..=6)
            .map(|i| NativeChild {
                session_id: format!("ses_t{i}"),
                request: None,
                requests_observed: false,
            })
            .collect();
        let prior: HashMap<String, String> = (1..=6)
            .map(|i| (format!("t{i}"), format!("ses_t{i}")))
            .collect();

        let (_cancel, signal) = CancelToken::new();
        let evidence = observe(
            &backend,
            "msn",
            "ses_coord",
            &tasks,
            &children,
            &prior,
            &Reads::default(),
            &signal,
        )
        .await;
        server.abort();
        acceptor.abort();

        let observed_max = max_in_flight.load(Ordering::SeqCst);
        assert_eq!(
            observed_max, CHILD_CONCURRENCY,
            "expected full bounded pending wave ({CHILD_CONCURRENCY}), observed {observed_max}"
        );
        assert!(
            t1_form_before_perm.load(Ordering::SeqCst),
            "test must reply t1/form strictly before t1/permission"
        );
        assert!(
            t6_before_t4.load(Ordering::SeqCst),
            "test must reply t6/permission while t4/form is still held"
        );

        assert_eq!(evidence.states.get("t1"), Some(&ActorState::Permission));
        assert_eq!(evidence.states.get("t2"), Some(&ActorState::Form));
        assert_eq!(evidence.states.get("t3"), Some(&ActorState::Running));
        assert_eq!(evidence.states.get("t4"), Some(&ActorState::Form));
        assert_eq!(evidence.states.get("t5"), None);
        assert_eq!(evidence.states.get("t6"), Some(&ActorState::Permission));

        let question_sessions: Vec<&str> = evidence
            .questions
            .iter()
            .map(|q| q.request.session_id.as_str())
            .collect();
        assert_eq!(
            question_sessions,
            vec!["ses_t1", "ses_t2", "ses_t4", "ses_t6"],
            "evidence.questions must preserve exact task order despite out-of-order completion"
        );
        let question_ids: Vec<&str> = evidence
            .questions
            .iter()
            .map(|q| q.request.id.as_str())
            .collect();
        assert_eq!(question_ids, vec!["perm_1", "form_2", "form_4", "perm_6"]);
    });
}

#[test]
fn fill_unknown_actors_runs_pending_reads_concurrently_within_reads_budget_and_cancels() {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;
    use tokio::sync::Notify;

    crate::platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let (mut rx, acceptor) = spawn_acceptor(http);
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight_srv = Arc::clone(&max_in_flight);
        let a1_form_before_perm = Arc::new(AtomicBool::new(false));
        let a1_form_before_perm_srv = Arc::clone(&a1_form_before_perm);

        let server = tokio::spawn(async move {
            let active = recv_request(&mut rx).await;
            assert!(active.header.contains("/session/active "));
            active.reply(200, json!({"data": {"ses_a3": true}})).await;

            // Deterministically collect the full Reads-budget-capped wave of 4 requests.
            let mut held = Vec::with_capacity(4);
            while held.len() < 4 {
                held.push(recv_request(&mut rx).await);
            }
            assert!(
                tokio::time::timeout(Duration::from_millis(50), rx.recv())
                    .await
                    .is_err(),
                "concurrent pending reads must not exceed Reads budget (4)"
            );
            max_in_flight_srv.fetch_max(held.len(), Ordering::SeqCst);

            let mut a1_form_replied = false;
            loop {
                while let Ok(next) = rx.try_recv() {
                    held.push(next);
                }
                max_in_flight_srv.fetch_max(held.len(), Ordering::SeqCst);
                assert!(
                    held.len() <= 4,
                    "in-flight pending reads ({}) exceeded Reads budget (4)",
                    held.len()
                );

                // Hold ses_a1/permission strictly until ses_a1/form has arrived and been
                // replied to, never silently falling back out of order.
                let pick = held
                    .iter()
                    .position(|req| req.header.contains("/ses_a1/form"))
                    .or_else(|| {
                        held.iter()
                            .position(|req| !req.header.contains("/ses_a1/permission"))
                    })
                    .or_else(|| {
                        a1_form_replied
                            .then(|| {
                                held.iter()
                                    .position(|req| req.header.contains("/ses_a1/permission"))
                            })
                            .flatten()
                    });

                let Some(pick) = pick else {
                    held.push(recv_request(&mut rx).await);
                    continue;
                };
                let req = held.remove(pick);

                let (status, body) = if req.header.contains("/ses_a1/permission") {
                    assert!(
                        a1_form_replied,
                        "ses_a1/permission must not be replied before ses_a1/form"
                    );
                    a1_form_before_perm_srv.store(true, Ordering::SeqCst);
                    (
                        200,
                        json!({"data":[{"id":"p1","sessionID":"ses_a1","action":"edit","resources":["a.rs"]}]}),
                    )
                } else if req.header.contains("/ses_a1/form") {
                    a1_form_replied = true;
                    (
                        200,
                        json!({"data":[{"id":"f1","sessionID":"ses_a1","title":"Q1","fields":[{"type":"text","name":"n","label":"N"}]}]}),
                    )
                } else if req.header.contains("/ses_a2/permission") {
                    (500, json!({"error":"err"}))
                } else if req.header.contains("/ses_a2/form") {
                    (
                        200,
                        json!({"data":[{"id":"f2","sessionID":"ses_a2","title":"Q","fields":[{"type":"text","name":"n","label":"N"}]}]}),
                    )
                } else if req.header.contains("/ses_a3/form") {
                    (500, json!({"error":"err"}))
                } else {
                    (200, json!({"data":[]}))
                };
                let _ = req.try_reply(status, body).await;
            }
        });

        let marks: Vec<TaskMark> = (1..=6)
            .map(|i| {
                serde_json::from_value(json!({
                    "id": format!("id_{i}"),
                    "key": format!("k{i}"),
                    "status": "ready",
                    "updatedAt": 1,
                    "actorSessionId": format!("ses_a{i}")
                }))
                .unwrap()
            })
            .collect();
        let mut actors = HashMap::new();
        let (_cancel, signal) = CancelToken::new();
        let reads = Reads::with_shared_limit(4);
        fill_unknown_actors(&backend, "ses_coord", &marks, &mut actors, &reads, &signal).await;
        server.abort();
        acceptor.abort();

        let observed_max = max_in_flight.load(Ordering::SeqCst);
        assert_eq!(
            observed_max, 4,
            "expected full bounded concurrency within Reads budget (4), observed {observed_max}"
        );
        assert!(
            a1_form_before_perm.load(Ordering::SeqCst),
            "test must reply ses_a1/form strictly before ses_a1/permission"
        );
        assert_eq!(actors.get("ses_a1"), Some(&ActorState::Permission));
        assert_eq!(actors.get("ses_a2"), Some(&ActorState::Form));
        assert_eq!(actors.get("ses_a3"), Some(&ActorState::Running));
        assert_eq!(actors.get("ses_a4"), None);
        assert_eq!(actors.get("ses_a5"), None);
        assert_eq!(actors.get("ses_a6"), None);

        // Verify cancellation aborts in-flight pending reads promptly once requests arrive.
        let stalled_http = Http::new().await;
        let stalled_backend = stalled_http.backend.clone();
        let pending_arrived = Arc::new(Notify::new());
        let pending_arrived_srv = Arc::clone(&pending_arrived);
        let stalled_server = tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                let req = stalled_http.accept().await;
                if req.header.contains("/session/active ") {
                    let _ = req.try_reply(200, json!({"data": {}})).await;
                } else {
                    let first = held.is_empty();
                    held.push(req);
                    if first {
                        pending_arrived_srv.notify_one();
                    }
                }
            }
        });
        let (cancel, cancel_signal) = CancelToken::new();
        let cancel_task = tokio::spawn(async move {
            pending_arrived.notified().await;
            cancel.cancel();
        });
        let mut cancelled_actors = HashMap::new();
        tokio::time::timeout(
            Duration::from_secs(5),
            fill_unknown_actors(
                &stalled_backend,
                "ses_coord",
                &marks,
                &mut cancelled_actors,
                &Reads::default(),
                &cancel_signal,
            ),
        )
        .await
        .expect("fill_unknown_actors must stop promptly when cancelled");
        assert!(cancelled_actors.is_empty());
        cancel_task.await.unwrap();
        stalled_server.abort();
    });
}
