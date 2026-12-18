use super::run;
use crate::{backend::Backend, bounded};
use std::{sync::Arc, time::Duration};

#[test]
fn oversized_prompt_is_refused_before_dispatch() {
    run(async {
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.workspace = "workspace".into();
        backend.session = "session".into();
        let oversized = backend
            .prompt(&crate::prompt::Prompt {
                id: Some("msg_00000000000000000000000000000003".into()),
                text: "x".repeat(crate::prompt::MAX_BODY_BYTES + 1),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert!(oversized.is::<crate::prompt::EncodeError>());
        assert!(oversized.to_string().contains("request body"));
        let (out, _events) = bounded(4);
        let wire = Arc::new(crate::stream::State::default());
        let wake: crate::Wake = Arc::new(|| {});
        let outcome = crate::recovery::receipts::prompt(
            &backend,
            &out,
            &wake,
            &wire,
            true,
            "msg_00000000000000000000000000000003",
            &crate::prompt::Prompt {
                id: Some("msg_00000000000000000000000000000003".into()),
                text: "x".repeat(crate::prompt::MAX_BODY_BYTES + 1),
                ..Default::default()
            },
        )
        .await;
        assert!(matches!(
            outcome,
            crate::recovery::receipts::PromptReceipt::Outcome(
                crate::transport::PromptOutcome::Rejected
            )
        ));
    });
}

#[test]
fn prompt_pre_send_502_session_environment_failed_is_rejected_not_unconfirmed() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                    .await
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let server = tokio::spawn(async move {
                for (before_dispatch, body) in [
                    (true, r#"{"error":"session_environment_failed"}"#),
                    (false, r#"{"error":"opencode_unavailable_before_send"}"#),
                    (false, r#"{"error":"upstream_gateway_timeout"}"#),
                ] {
                    let (socket, _) = listener.accept().await.unwrap();
                    let mut req = BufReader::new(socket);
                    let mut content_length = 0usize;
                    loop {
                        let mut line = String::new();
                        assert!(req.read_line(&mut line).await.unwrap() > 0);
                        if line == "\r\n" {
                            break;
                        }
                        if let Some(rest) = line
                            .strip_prefix("content-length:")
                            .or_else(|| line.strip_prefix("Content-Length:"))
                        {
                            content_length = rest.trim().parse().unwrap_or(0);
                        }
                    }
                    if content_length > 0 {
                        let mut discard = vec![0; content_length];
                        req.read_exact(&mut discard).await.unwrap();
                    }
                    let marker = if before_dispatch {
                        "x-codenomad-before-dispatch: 1\r\n"
                    } else {
                        ""
                    };
                    let reply = format!(
                        "HTTP/1.1 502 Bad Gateway\r\n{marker}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    req.get_mut().write_all(reply.as_bytes()).await.unwrap();
                }
            });
            let first = backend
                .prompt(&crate::prompt::Prompt {
                    id: Some("msg_00000000000000000000000000000005".into()),
                    text: "env failed".into(),
                    ..Default::default()
                })
                .await
                .unwrap_err();
            assert_eq!(
                first.downcast_ref::<crate::prompt::PromptError>(),
                Some(&crate::prompt::PromptError::Rejected)
            );
            let unmarked_spoof = backend
                .prompt(&crate::prompt::Prompt {
                    id: Some("msg_00000000000000000000000000000006".into()),
                    text: "unmarked 502 with pre-dispatch body".into(),
                    ..Default::default()
                })
                .await
                .unwrap_err();
            assert_eq!(
                unmarked_spoof.downcast_ref::<crate::prompt::PromptError>(),
                Some(&crate::prompt::PromptError::Unconfirmed)
            );
            let third = backend
                .prompt(&crate::prompt::Prompt {
                    id: Some("msg_00000000000000000000000000000007".into()),
                    text: "ambiguous 502".into(),
                    ..Default::default()
                })
                .await
                .unwrap_err();
            assert_eq!(
                third.downcast_ref::<crate::prompt::PromptError>(),
                Some(&crate::prompt::PromptError::Unconfirmed)
            );
            server.await.unwrap();
        })
        .await
        .expect("502 error classification must complete");
    });
}

#[test]
fn prompt_501_prototype_is_rejected_and_native_401_is_unconfirmed() {
    use crate::transport::{Event, PromptOutcome};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                    .await
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let server = tokio::spawn(async move {
                let responses = [
                    (
                        "501 Not Implemented",
                        true,
                        r#"{"error":"Route not implemented in this prototype"}"#,
                    ),
                    ("401 Unauthorized", false, r#"{"error":"unauthorized"}"#),
                    ("200 OK", false, r#"{"authenticated":false}"#),
                ];
                for (status, before_dispatch, body) in responses {
                    let (socket, _) = listener.accept().await.unwrap();
                    let mut req = BufReader::new(socket);
                    let mut len = 0usize;
                    loop {
                        let mut line = String::new();
                        assert!(req.read_line(&mut line).await.unwrap() > 0);
                        if line == "\r\n" {
                            break;
                        }
                        if let Some(rest) = line
                            .strip_prefix("content-length:")
                            .or_else(|| line.strip_prefix("Content-Length:"))
                        {
                            len = rest.trim().parse().unwrap_or(0);
                        }
                    }
                    if len > 0 {
                        let mut discard = vec![0; len];
                        req.read_exact(&mut discard).await.unwrap();
                    }
                    let marker = if before_dispatch {
                        "x-codenomad-before-dispatch: 1\r\n"
                    } else {
                        ""
                    };
                    req.get_mut()
                        .write_all(
                            format!(
                                "HTTP/1.1 {status}\r\n{marker}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            )
                            .as_bytes(),
                        )
                        .await
                        .unwrap();
                }
            });
            let first = backend
                .prompt(&crate::prompt::Prompt {
                    id: Some("msg_00000000000000000000000000000010".into()),
                    text: "prototype 501".into(),
                    ..Default::default()
                })
                .await
                .unwrap_err();
            assert_eq!(
                first.downcast_ref::<crate::prompt::PromptError>(),
                Some(&crate::prompt::PromptError::Rejected)
            );
            let (out, events) = bounded(4);
            let wake: crate::Wake = Arc::new(|| {});
            let wire = crate::stream::State::default();
            let id = "msg_00000000000000000000000000000011";
            let settled = crate::recovery::receipts::prompt(
                &backend,
                &out,
                &wake,
                &wire,
                true,
                id,
                &crate::prompt::Prompt {
                    id: Some(id.into()),
                    text: "detached 401".into(),
                    ..Default::default()
                },
            )
            .await;
            assert!(matches!(
                settled,
                crate::recovery::receipts::PromptReceipt::AuthenticationRequired {
                    confirmed: true
                }
            ));
            assert!(matches!(
                events.recv().await.unwrap(),
                Event::PromptAcknowledged {
                    attempted,
                    outcome: PromptOutcome::Unconfirmed,
                } if attempted == id
            ));
            server.await.unwrap();
        })
        .await
        .expect("501 prototype rejection and 401 unconfirmed settlement must complete");
    });
}

#[test]
fn pre_dispatch_401_rejects_prompt_while_detached_401_stays_unconfirmed() {
    use crate::transport::{Event, PromptOutcome};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                for (index, headers) in [
                    "x-codenomad-before-dispatch: 1\r\n",
                    "",
                ]
                .into_iter()
                .enumerate()
                {
                    let (socket, _) = listener.accept().await.unwrap();
                    let mut req = BufReader::new(socket);
                    let mut line = String::new();
                    assert!(req.read_line(&mut line).await.unwrap() > 0);
                    assert!(line.starts_with("POST /workspaces/workspace/instance/api/session/session/prompt "));
                    let body = r#"{"error":"Unauthorized"}"#;
                    req.get_mut()
                        .write_all(
                            format!(
                                "HTTP/1.1 401 Unauthorized\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            )
                            .as_bytes(),
                        )
                        .await
                        .unwrap();

                    let (status_socket, _) = listener.accept().await.unwrap();
                    let mut status_req = BufReader::new(status_socket);
                    let mut status_line = String::new();
                    assert!(status_req.read_line(&mut status_line).await.unwrap() > 0);
                    assert!(
                        status_line.starts_with("GET /api/auth/status "),
                        "attempt {index}: {status_line}"
                    );
                    let status_body = r#"{"authenticated":false}"#;
                    status_req
                        .get_mut()
                        .write_all(
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{status_body}",
                                status_body.len()
                            )
                            .as_bytes(),
                        )
                        .await
                        .unwrap();
                }
            });

            let mut backend = Backend::unauthenticated(&format!("http://{address}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let wake: crate::Wake = Arc::new(|| {});

            for (id, expected) in [
                ("msg_00000000000000000000000000000021", PromptOutcome::Rejected),
                ("msg_00000000000000000000000000000022", PromptOutcome::Unconfirmed),
            ] {
                let (out, events) = bounded(4);
                let wire = crate::stream::State::default();
                let settled = crate::recovery::receipts::prompt(
                    &backend,
                    &out,
                    &wake,
                    &wire,
                    true,
                    id,
                    &crate::prompt::Prompt {
                        id: Some(id.into()),
                        text: "401 receipt test".into(),
                        ..Default::default()
                    },
                )
                .await;
                assert!(matches!(
                    settled,
                    crate::recovery::receipts::PromptReceipt::AuthenticationRequired {
                        confirmed: true
                    }
                ));
                assert!(matches!(
                    events.recv().await.unwrap(),
                    Event::PromptAcknowledged { attempted, outcome }
                        if attempted == id && std::mem::discriminant(&outcome) == std::mem::discriminant(&expected)
                ));
            }
            server.await.unwrap();
        })
        .await
        .expect("pre-dispatch vs detached 401 settlement must complete");
    });
}

#[test]
fn unmarked_401_with_live_auth_stays_unconfirmed_and_marked_401_with_failed_status_rejects() {
    use crate::transport::{Event, PromptOutcome};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                // Case 1: unmarked 401 + /api/auth/status => authenticated: true -> Outcome(Unconfirmed)
                let (socket, _) = listener.accept().await.unwrap();
                let mut req = BufReader::new(socket);
                let mut line = String::new();
                assert!(req.read_line(&mut line).await.unwrap() > 0);
                let body = r#"{"error":"Unauthorized"}"#;
                req.get_mut()
                    .write_all(
                        format!(
                            "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                let (status_socket, _) = listener.accept().await.unwrap();
                let mut status_req = BufReader::new(status_socket);
                let mut status_line = String::new();
                assert!(status_req.read_line(&mut status_line).await.unwrap() > 0);
                let status_body = r#"{"authenticated":true}"#;
                status_req
                    .get_mut()
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{status_body}",
                            status_body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();

                // Case 2: marked before-dispatch 401 + /api/auth/status fails (500) -> AuthenticationRequired{confirmed:false} + Rejected
                let (socket2, _) = listener.accept().await.unwrap();
                let mut req2 = BufReader::new(socket2);
                let mut line2 = String::new();
                assert!(req2.read_line(&mut line2).await.unwrap() > 0);
                req2.get_mut()
                    .write_all(
                        format!(
                            "HTTP/1.1 401 Unauthorized\r\nx-codenomad-before-dispatch: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                let (status_socket2, _) = listener.accept().await.unwrap();
                let mut status_req2 = BufReader::new(status_socket2);
                let mut status_line2 = String::new();
                assert!(status_req2.read_line(&mut status_line2).await.unwrap() > 0);
                let err_body = r#"{"error":"boom"}"#;
                status_req2
                    .get_mut()
                    .write_all(
                        format!(
                            "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{err_body}",
                            err_body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            });

            let mut backend = Backend::unauthenticated(&format!("http://{address}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let wake: crate::Wake = Arc::new(|| {});

            let (out1, _events1) = bounded(4);
            let wire1 = crate::stream::State::default();
            let id1 = "msg_00000000000000000000000000000023";
            let settled1 = crate::recovery::receipts::prompt(
                &backend,
                &out1,
                &wake,
                &wire1,
                true,
                id1,
                &crate::prompt::Prompt {
                    id: Some(id1.into()),
                    text: "unmarked 401 live auth".into(),
                    ..Default::default()
                },
            )
            .await;
            assert!(matches!(
                settled1,
                crate::recovery::receipts::PromptReceipt::Outcome(PromptOutcome::Unconfirmed)
            ));

            let (out2, events2) = bounded(4);
            let wire2 = crate::stream::State::default();
            let id2 = "msg_00000000000000000000000000000024";
            let settled2 = crate::recovery::receipts::prompt(
                &backend,
                &out2,
                &wake,
                &wire2,
                true,
                id2,
                &crate::prompt::Prompt {
                    id: Some(id2.into()),
                    text: "marked 401 failed status".into(),
                    ..Default::default()
                },
            )
            .await;
            assert!(matches!(
                settled2,
                crate::recovery::receipts::PromptReceipt::AuthenticationRequired { confirmed: false }
            ));
            assert!(matches!(
                events2.recv().await.unwrap(),
                Event::PromptAcknowledged {
                    attempted,
                    outcome: PromptOutcome::Rejected
                } if attempted == id2
            ));

            server.await.unwrap();
        })
        .await
        .expect("401 edge cases must complete");
    });
}

#[test]
fn unmarked_native_4xx_501_503_are_unconfirmed_while_marked_pre_dispatch_are_rejected() {
    use crate::prompt::PromptError;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                    .await
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let cases = [
                ("400 Bad Request", true, r#"{"error":"Invalid session ID"}"#, PromptError::Rejected),
                ("400 Bad Request", false, r#"{"error":"Invalid session ID"}"#, PromptError::Unconfirmed),
                ("404 Not Found", true, r#"{"error":"Session not found"}"#, PromptError::Rejected),
                ("404 Not Found", false, r#"{"error":"Session not found"}"#, PromptError::Unconfirmed),
                ("409 Conflict", true, r#"{"error":"Session move is in progress"}"#, PromptError::Rejected),
                ("409 Conflict", false, r#"{"error":"Session move is in progress"}"#, PromptError::Unconfirmed),
                (
                    "501 Not Implemented",
                    true,
                    r#"{"error":"Route not implemented in this prototype"}"#,
                    PromptError::Rejected,
                ),
                (
                    "501 Not Implemented",
                    false,
                    r#"{"error":"Route not implemented in this prototype"}"#,
                    PromptError::Unconfirmed,
                ),
                (
                    "503 Service Unavailable",
                    true,
                    r#"{"error":"Conversation permissions unavailable"}"#,
                    PromptError::Rejected,
                ),
                (
                    "503 Service Unavailable",
                    false,
                    r#"{"error":"Conversation permissions unavailable"}"#,
                    PromptError::Unconfirmed,
                ),
                (
                    "502 Bad Gateway",
                    true,
                    r#"{"error":"Workspace instance proxy failed"}"#,
                    PromptError::Rejected,
                ),
            ];
            let server_cases: Vec<_> = cases.iter().map(|(s, m, b, _)| (*s, *m, *b)).collect();
            let server = tokio::spawn(async move {
                for (status, before_dispatch, body) in server_cases {
                    let (socket, _) = listener.accept().await.unwrap();
                    let mut req = BufReader::new(socket);
                    let mut len = 0usize;
                    loop {
                        let mut line = String::new();
                        assert!(req.read_line(&mut line).await.unwrap() > 0);
                        if line == "\r\n" {
                            break;
                        }
                        if let Some(rest) = line
                            .strip_prefix("content-length:")
                            .or_else(|| line.strip_prefix("Content-Length:"))
                        {
                            len = rest.trim().parse().unwrap_or(0);
                        }
                    }
                    if len > 0 {
                        let mut discard = vec![0; len];
                        req.read_exact(&mut discard).await.unwrap();
                    }
                    let marker = if before_dispatch {
                        "x-codenomad-before-dispatch: 1\r\n"
                    } else {
                        ""
                    };
                    req.get_mut()
                        .write_all(
                            format!(
                                "HTTP/1.1 {status}\r\n{marker}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            )
                            .as_bytes(),
                        )
                        .await
                        .unwrap();
                }
            });
            for (index, (status, before_dispatch, _, expected)) in cases.iter().enumerate() {
                let err = backend
                    .prompt(&crate::prompt::Prompt {
                        id: Some(format!("msg_0000000000000000000000000000003{index}")),
                        text: format!("{status} marked={before_dispatch}"),
                        ..Default::default()
                    })
                    .await
                    .unwrap_err();
                assert_eq!(
                    err.downcast_ref::<PromptError>(),
                    Some(expected),
                    "unexpected classification for {status} (before_dispatch={before_dispatch})"
                );
            }
            server.await.unwrap();
        })
        .await
        .expect("pre-dispatch vs unmarked native error classification must complete");
    });
}
