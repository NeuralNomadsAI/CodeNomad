use super::{
    CHILD_CONCURRENCY, COORDINATOR_PAGE_LIMIT, assignments::short_assignment, children, observe,
};
use crate::{files::test_http::Http, missions::detail::CancelToken, platform::reads::Reads};
use codenomad_client::missions::{ActorState, NativeChild, TaskMark};
use serde_json::json;
use std::collections::{HashMap, HashSet};

mod pending;

#[test]
fn direct_child_discovery_can_recover_when_the_family_projection_is_unavailable() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let server = tokio::spawn(async move {
            let request = http.accept().await;
            assert!(
                request
                    .header
                    .contains("parentID=ses%5Fcoord&project=project&limit=50")
            );
            request
                .reply(
                    200,
                    json!({"data":[
                        {"id":"ses_ours","parentID":"ses_coord","projectID":"project"},
                        {"id":"ses_foreign","parentID":"ses_coord","projectID":"foreign"},
                        {"id":"ses_grandchild","parentID":"ses_ours","projectID":"project"}
                    ]}),
                )
                .await;
        });
        let (_cancel, signal) = CancelToken::new();
        let direct = children(&backend, "project", "ses_coord", &Reads::default(), &signal).await;
        assert_eq!(
            direct
                .iter()
                .map(|child| child.session_id.as_str())
                .collect::<Vec<_>>(),
            ["ses_ours"]
        );
        server.await.unwrap();
    });
}

#[test]
fn a_verified_native_worker_without_declared_actor_propagates_work_and_input() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let server = tokio::spawn(async move {
            for worker in ["ses_running", "ses_waiting"] {
                let request = http.accept().await;
                assert!(request.header.starts_with(&format!(
                    "GET /workspaces/owned/instance/api/session/{worker}/message?limit=1&order=asc&type=user "
                )));
                request.reply(200, json!({"data":[{"type":"user","text":
                    "# CodeNomad Mission Assignment\n\nYou are a native task actor in mission msn.\n\nPlaybook: Custom\nRole: Specialist\nTask key: run\nBlocked by: none"
                }]})).await;
                let request = http.accept().await;
                assert!(
                    request
                        .header
                        .starts_with("GET /workspaces/owned/instance/api/session/active ")
                );
                request
                    .reply(
                        200,
                        json!({"data":{"ses_running":true,"ses_unrelated":true}}),
                    )
                    .await;
            }
        });
        let task =
            serde_json::from_value(json!({"id":"t","key":"run","status":"ready","updatedAt":1}))
                .unwrap();
        let (_cancel, signal) = CancelToken::new();
        for (id, request, expected) in [
            ("ses_running", None, ActorState::Running),
            ("ses_waiting", Some(ActorState::Form), ActorState::Form),
        ] {
            let children = [NativeChild {
                session_id: id.into(),
                request,
                requests_observed: true,
            }];
            assert_eq!(
                observe(
                    &backend,
                    "msn",
                    "ses_coord",
                    std::slice::from_ref(&task),
                    &children,
                    &HashMap::new(),
                    &Reads::default(),
                    &signal
                )
                .await
                .states,
                HashMap::from([("run".into(), expected)]),
            );
        }
        server.await.unwrap();
    });
}

#[test]
fn native_call_short_assignment_is_scoped_to_the_exact_mission_and_task() {
    let keys = HashSet::from(["run", "run.more"]);
    for prompt in [
        "Mission msn task run.",
        "New Declared mission task run (msn)",
        "Declared task run mission msn",
    ] {
        assert_eq!(
            short_assignment(prompt, "msn", &keys).as_deref(),
            Some("run")
        );
    }
    for prompt in [
        "Mission foreign task run",
        "Mission msn task run-more",
        "task run (msn)",
        "Heading\nMission msn task run",
    ] {
        assert_eq!(short_assignment(prompt, "msn", &keys), None);
    }
}

#[test]
fn a_new_child_without_a_coordinator_call_cannot_displace_a_linked_task() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let server = tokio::spawn(async move {
            let request = http.accept().await;
            assert!(
                request
                    .header
                    .contains("/ses_coord/message?limit=100&order=desc")
            );
            request.reply(200, json!({"data":[]})).await;
            let request = http.accept().await;
            assert!(request.header.contains("/session/active "));
            request.reply(200, json!({"data":{"ses_new":true}})).await;
        });
        let task =
            serde_json::from_value(json!({"id":"t","key":"run","status":"ready","updatedAt":1}))
                .unwrap();
        let children = [
            NativeChild {
                session_id: "ses_old".into(),
                request: Some(ActorState::Form),
                requests_observed: true,
            },
            NativeChild {
                session_id: "ses_new".into(),
                request: None,
                requests_observed: true,
            },
        ];
        let (_cancel, signal) = CancelToken::new();
        let evidence = observe(
            &backend,
            "msn",
            "ses_coord",
            &[task],
            &children,
            &HashMap::from([("run".into(), "ses_old".into())]),
            &Reads::default(),
            &signal,
        )
        .await;
        assert_eq!(
            evidence.states,
            HashMap::from([("run".into(), ActorState::Form)])
        );
        server.await.unwrap();
    });
}

#[test]
fn a_new_native_call_can_resume_either_child() {
    const ASSIGNMENT: &str = "# CodeNomad Mission Assignment\n\nYou are a native task actor in mission msn.\n\nPlaybook: Custom\nRole: Specialist\nTask key: run\nBlocked by: none";
    for (resumed, distinct) in [("ses_old", false), ("ses_new", false), ("ses_new", true)] {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let backend = http.backend.clone();
            let server = tokio::spawn(async move {
                for _ in 0..2 {
                    let request = http.accept().await;
                    if request.header.contains("/ses_old/") {
                        request
                            .reply(
                                200,
                                json!({"data":[{"type":"user","createdAt":10,"text":ASSIGNMENT}]}),
                            )
                            .await;
                    } else {
                        assert!(request.header.contains("/ses_new/"));
                        let text = if distinct {
                            ASSIGNMENT.replace("Task key: run", "Task key: other")
                        } else if resumed == "ses_old" {
                            ASSIGNMENT.to_owned()
                        } else {
                            "Work on the new part.".to_owned()
                        };
                        request
                            .reply(
                                200,
                                json!({"data":[{"type":"user","createdAt":20,"text":text}]}),
                            )
                            .await;
                    }
                }
                let request = http.accept().await;
                assert!(
                    request
                        .header
                        .contains("/ses_coord/message?limit=100&order=desc")
                );
                request.reply(200, json!({"data":[{"type":"assistant","createdAt":30,"content":[{
                "type":"tool","name":"subagent","state":{"input":{"prompt":"Mission msn task run"},"metadata":{"sessionID":resumed}}
            }]}]})).await;
                let request = http.accept().await;
                assert!(request.header.contains("/session/active "));
                request.reply(200, json!({"data":{(resumed):true}})).await;
            });
            let mut tasks = vec![
                serde_json::from_value(
                    json!({"id":"t","key":"run","status":"ready","updatedAt":1}),
                )
                .unwrap(),
            ];
            let mut expected = HashMap::from([("run".into(), ActorState::Running)]);
            if distinct {
                tasks.push(
                    serde_json::from_value(
                        json!({"id":"u","key":"other","status":"ready","updatedAt":1}),
                    )
                    .unwrap(),
                );
                expected.insert("other".into(), ActorState::Running);
            }
            let children = ["ses_old", "ses_new"].map(|id| NativeChild {
                session_id: id.into(),
                request: None,
                requests_observed: true,
            });
            let (_cancel, signal) = CancelToken::new();
            assert_eq!(
                observe(
                    &backend,
                    "msn",
                    "ses_coord",
                    &tasks,
                    &children,
                    &HashMap::new(),
                    &Reads::default(),
                    &signal
                )
                .await
                .states,
                expected,
            );
            server.await.unwrap();
        });
    }
}

#[test]
fn child_reads_run_in_bounded_parallel_batches_and_coordinator_scan_caps_at_4_pages() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let server = tokio::spawn(async move {
            // Accept 8 child first-message requests concurrently, verifying >1 in flight and <= CHILD_CONCURRENCY.
            let mut child_reqs = Vec::new();
            let mut max_in_flight = 0usize;
            let mut accepted = 0usize;
            let reply_child = |req: crate::files::test_http::Request| async move {
                let id = req
                    .header
                    .split("/session/")
                    .nth(1)
                    .unwrap()
                    .split('/')
                    .next()
                    .unwrap()
                    .to_owned();
                let key = id.strip_prefix("ses_").unwrap();
                let text = format!(
                    "# CodeNomad Mission Assignment\n\nYou are a native task actor in mission msn.\n\nPlaybook: Custom\nRole: Specialist\nTask key: {key}\nBlocked by: none"
                );
                req.reply(
                    200,
                    json!({"data":[{"type":"user","createdAt":10,"text":text}]}),
                )
                .await;
            };
            while accepted < 8 {
                let req = http.accept().await;
                assert!(req.header.contains("/message?limit=1&order=asc&type=user"));
                child_reqs.push(req);
                accepted += 1;
                // Drain any immediately queued parallel requests before replying to the first batch.
                while accepted < 8 && child_reqs.len() < CHILD_CONCURRENCY + 1 {
                    match tokio::time::timeout(std::time::Duration::from_millis(25), http.accept())
                        .await
                    {
                        Ok(next) => {
                            assert!(next.header.contains("/message?limit=1&order=asc&type=user"));
                            child_reqs.push(next);
                            accepted += 1;
                        }
                        Err(_) => break,
                    }
                }
                max_in_flight = max_in_flight.max(child_reqs.len());
                if let Some(req) = child_reqs.pop() {
                    reply_child(req).await;
                }
            }
            while let Some(req) = child_reqs.pop() {
                reply_child(req).await;
            }
            assert!(
                max_in_flight >= 2 && max_in_flight <= CHILD_CONCURRENCY,
                "expected bounded parallelism (2..={CHILD_CONCURRENCY}), observed {max_in_flight}"
            );

            // Coordinator message scan: keep returning cursors and verify it stops at COORDINATOR_PAGE_LIMIT (4 pages).
            for page in 1..=COORDINATOR_PAGE_LIMIT {
                let req = http.accept().await;
                assert!(req.header.contains("/ses_coord/message?limit=100"));
                req.reply(
                    200,
                    json!({"data": [], "cursor": {"next": format!("cur_{page}")}}),
                )
                .await;
            }
            let active_req = http.accept().await;
            assert!(
                active_req.header.contains("/session/active "),
                "coordinator scan must stop after {COORDINATOR_PAGE_LIMIT} pages"
            );
            active_req.reply(200, json!({"data":{"ses_t1":true}})).await;
        });

        let tasks: Vec<TaskMark> = (1..=8)
            .map(|i| {
                serde_json::from_value(
                    json!({"id":format!("id_{i}"),"key":format!("t{i}"),"status":"ready","updatedAt":1}),
                )
                .unwrap()
            })
            .collect();
        let children: Vec<NativeChild> = (1..=8)
            .map(|i| NativeChild {
                session_id: format!("ses_t{i}"),
                request: None,
                requests_observed: true,
            })
            .collect();
        let (_cancel, signal) = CancelToken::new();
        let evidence = observe(
            &backend,
            "msn",
            "ses_coord",
            &tasks,
            &children,
            &HashMap::new(),
            &Reads::default(),
            &signal,
        )
        .await;
        assert_eq!(evidence.links.len(), 8);
        assert_eq!(evidence.states.get("t1"), Some(&ActorState::Running));
        server.await.unwrap();
    });
}
