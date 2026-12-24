//! A dispatched session mutation owns its worktree admission through the native response.
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering::SeqCst},
    },
    time::Duration,
};

use axum::{body::Body, response::Response};
use futures_util::StreamExt;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::{
    Error, not_found,
    opencode::upstream_error,
    sessions::long_write::{LONG_WRITE, LongWrite},
    worktrees::fence::Entered,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WriteKind {
    Input,
    Mutation,
    Generation,
}

pub(super) struct ObserverGuards {
    pub principal: CancellationToken,
    pub retired: Pin<Box<dyn Future<Output = ()> + Send>>,
    pub closed: Pin<Box<dyn Future<Output = ()> + Send>>,
    pub kind: WriteKind,
    pub long: Option<LongWrite>,
}

#[cfg(test)]
impl ObserverGuards {
    fn principal_only(principal: CancellationToken) -> Self {
        Self {
            principal,
            retired: Box::pin(std::future::pending()),
            closed: Box::pin(std::future::pending()),
            kind: WriteKind::Mutation,
            long: None,
        }
    }
}

const PENDING: u8 = 0;
const ABORTED_BEFORE_SEND: u8 = 1;
const DISPATCHED: u8 = 2;

#[derive(Clone)]
pub(super) struct DispatchGate(Arc<AtomicU8>);

impl DispatchGate {
    pub(super) fn new() -> Self {
        Self(Arc::new(AtomicU8::new(PENDING)))
    }

    pub(super) fn try_dispatch(&self) -> bool {
        self.0.compare_exchange(PENDING, DISPATCHED, SeqCst, SeqCst).is_ok()
    }

    fn abort_before_send(&self) -> bool {
        self.0.compare_exchange(PENDING, ABORTED_BEFORE_SEND, SeqCst, SeqCst).is_ok()
    }
}

pub(super) async fn forward<F: Future<Output = Result<Response, Error>> + Send + 'static>(
    mut permit: Entered,
    rules: Option<tokio::sync::OwnedMutexGuard<()>>,
    cleanup: Option<crate::sessions::cleanup::MutationGuard>,
    mut guards: ObserverGuards,
    request: impl FnOnce(CancellationToken, DispatchGate) -> F + Send + 'static,
) -> Result<Response, Error> {
    let detached = CancellationToken::new();
    let observer = detached.clone().drop_guard();
    let gate = DispatchGate::new();
    let worker_gate = gate.clone();
    let kind = guards.kind;
    let long = guards.long.take();
    let drain = if long.is_some() {
        permit.release_directories();
        LONG_WRITE
    } else {
        Duration::from_secs(60)
    };
    let (head, response) = oneshot::channel();
    tokio::spawn(async move {
        let (_permit, _rules, _cleanup, _long) = (permit, rules, cleanup, long);
        let task = async {
            let (parts, body) = match request(detached.clone(), worker_gate).await {
                Ok(response) => response.into_parts(),
                Err(error) => {
                    let _ = head.send(Err(error));
                    return;
                }
            };
            let (send, receive) = mpsc::channel(2);
            let _ = head.send(Ok((parts, receive)));
            let mut stream = body.into_data_stream();
            while let Some(chunk) = stream.next().await {
                let failed = chunk.is_err();
                // Once the downstream goes away, discard rather than buffer native bytes.
                let _ = send.send(chunk).await;
                if failed {
                    break;
                }
            }
        };
        tokio::pin!(task);
        tokio::select! {
            _ = &mut task => {},
            _ = detached.cancelled() => {
                // Side generation has no durable result to settle after its window closes.
                if kind != WriteKind::Generation {
                    let _ = tokio::time::timeout(drain, task).await;
                }
            }
        }
    });
    let (parts, mut stream) = tokio::select! {
        biased;
        _ = guards.principal.cancelled() => {
            if gate.abort_before_send() {
                return Ok(crate::auth_types::unauthorized_before_dispatch());
            }
            return Err(crate::auth_types::unauthorized());
        }
        _ = &mut guards.retired => {
            if gate.abort_before_send() && kind == WriteKind::Input {
                return Ok(super::before_dispatch_error(crate::opencode::pre_dispatch_unavailable()));
            }
            return Err(upstream_error());
        }
        _ = &mut guards.closed => {
            if gate.abort_before_send() && kind == WriteKind::Input {
                return Ok(super::before_dispatch_error(not_found()));
            }
            return Err(not_found());
        }
        response = response => response.map_err(|_| upstream_error())??,
    };
    let body = Body::from_stream(async_stream::stream! {
        let _observer = observer;
        let mut guards = guards;
        loop {
            tokio::select! {
                biased;
                _ = guards.principal.cancelled() => {
                    yield Err(axum::Error::new(std::io::Error::new(
                        std::io::ErrorKind::ConnectionAborted,
                        "upstream stream aborted",
                    )));
                    return;
                }
                _ = &mut guards.retired => {
                    yield Err(axum::Error::new(std::io::Error::new(
                        std::io::ErrorKind::ConnectionAborted,
                        "upstream stream aborted",
                    )));
                    return;
                }
                _ = &mut guards.closed => {
                    yield Err(axum::Error::new(std::io::Error::new(
                        std::io::ErrorKind::ConnectionAborted,
                        "workspace closed",
                    )));
                    return;
                }
                chunk = stream.recv() => match chunk {
                    Some(chunk) => yield chunk,
                    None => return,
                }
            }
        }
    });
    Ok(Response::from_parts(parts, body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::long_write::forking;

    #[tokio::test(start_paused = true)]
    async fn a_fork_left_by_its_caller_runs_past_a_minute_and_holds_no_checkout() {
        use crate::worktrees::fence;
        let keys = ["/proxy-write-test/long".to_string(), fence::session("ses_long_fork")];
        let (started, waiting) = oneshot::channel();
        let (finish, held) = oneshot::channel::<()>();
        let (finished, done) = oneshot::channel();
        let guards = ObserverGuards {
            long: Some(LongWrite::fork("ws", "ses_long_fork")),
            ..ObserverGuards::principal_only(CancellationToken::new())
        };
        let observer = tokio::spawn(forward(fence::enter(&keys).unwrap(), None, None, guards, |_, gate| async move {
            assert!(gate.try_dispatch());
            started.send(()).unwrap();
            held.await.unwrap();
            finished.send(()).unwrap();
            Ok(Response::new(Body::empty()))
        }));
        waiting.await.unwrap();
        observer.abort();
        let _ = observer.await;
        // Its worktree can be blocked, which refuses nothing to the others; the conversation stays held.
        assert!(fence::try_block(&keys[..1]).is_some());
        assert!(fence::try_block(&keys[1..]).is_none());
        tokio::time::sleep(Duration::from_secs(600)).await;
        assert!(forking("ws", "ses_long_fork"));
        finish.send(()).unwrap();
        done.await.unwrap();
        while forking("ws", "ses_long_fork") {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn dropping_the_observer_keeps_the_deletion_fence_until_native_finishes() {
        use crate::{sessions::cleanup::Fence, worktrees::fence};
        let dirs = ["/proxy-write-test/detached".to_string()];
        let cleanup_fence = Fence::default();
        let cleanup_guard = cleanup_fence.enter_mutation("ses_proxy_write").unwrap();
        let (started, waiting) = oneshot::channel();
        let (finish, held) = oneshot::channel();
        let observer = tokio::spawn(forward(
            fence::enter(&dirs).unwrap(),
            None,
            Some(cleanup_guard),
            ObserverGuards::principal_only(CancellationToken::new()),
            |_, gate| async move {
                assert!(gate.try_dispatch());
                started.send(()).unwrap();
                held.await.unwrap();
                Ok(Response::new(Body::from("acknowledged")))
            },
        ));
        waiting.await.unwrap();
        observer.abort();
        let _ = observer.await;
        let deletion = fence::block(&dirs);
        tokio::pin!(deletion);
        assert!(futures_util::poll!(&mut deletion).is_pending());
        assert!(fence::enter(&dirs).is_none());
        assert!(cleanup_fence.enter_cleanup("ses_proxy_write").is_none());
        finish.send(()).unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(2), deletion).await.unwrap().is_ok());
        assert!(cleanup_fence.enter_cleanup("ses_proxy_write").is_some());
    }

    #[tokio::test]
    async fn dropping_the_body_after_a_chunk_still_drains_native_to_eof() {
        use crate::worktrees::fence;
        use axum::body::Bytes;
        let dirs = ["/proxy-write-test/partial-body".to_string()];
        let (finish, held) = oneshot::channel();
        let (eof, drained) = oneshot::channel();
        let response = forward(
            fence::enter(&dirs).unwrap(),
            None,
            None,
            ObserverGuards::principal_only(CancellationToken::new()),
            |_, gate| async move {
                assert!(gate.try_dispatch());
                Ok(Response::new(Body::from_stream(async_stream::stream! {
                    yield Ok::<_, std::io::Error>(Bytes::from_static(b"first"));
                    held.await.unwrap();
                    yield Ok(Bytes::from_static(b"last"));
                    eof.send(()).unwrap();
                })))
            },
        )
        .await
        .unwrap();
        let mut body = response.into_body().into_data_stream();
        assert_eq!(body.next().await.unwrap().unwrap(), "first");
        drop(body);
        tokio::task::yield_now().await;

        let deletion = fence::block(&dirs);
        tokio::pin!(deletion);
        assert!(futures_util::poll!(&mut deletion).is_pending());
        assert!(fence::enter(&dirs).is_none());
        finish.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), drained).await.unwrap().unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(2), deletion).await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn observer_invalidation_prefers_error_over_ready_headers_and_keeps_fence_until_native_finishes() {
        use crate::worktrees::fence;
        use axum::http::StatusCode as Status;

        // 1. Cancelled principal beats an already-ready native response (true race on biased select).
        let dirs = ["/proxy-write-test/biased-cancel".to_string()];
        let cancel = CancellationToken::new();
        let (ready_tx, ready_rx) = oneshot::channel();
        let mut fut = Box::pin(forward(
            fence::enter(&dirs).unwrap(),
            None,
            None,
            ObserverGuards::principal_only(cancel.clone()),
            |_, gate| async move {
                assert!(gate.try_dispatch());
                ready_tx.send(()).unwrap();
                Ok(Response::new(Body::from("too-late")))
            },
        ));
        assert!(futures_util::poll!(&mut fut).is_pending());
        ready_rx.await.unwrap();
        tokio::task::yield_now().await;
        cancel.cancel();
        let err = fut.await.unwrap_err();
        assert_eq!(err.0, Status::UNAUTHORIZED);

        // 2. Workspace close stops observing with 404 while keeping the deletion fence until native completes.
        let dirs_ws = ["/proxy-write-test/ws-closed".to_string()];
        let (started, waiting) = oneshot::channel();
        let (finish, held) = oneshot::channel();
        let (close_tx, close_rx) = oneshot::channel::<()>();
        let guards = ObserverGuards {
            principal: CancellationToken::new(),
            retired: Box::pin(std::future::pending()),
            closed: Box::pin(async move {
                let _ = close_rx.await;
            }),
            kind: WriteKind::Mutation,
            long: None,
        };
        let mut req =
            tokio::spawn(forward(fence::enter(&dirs_ws).unwrap(), None, None, guards, |_, gate| async move {
                assert!(gate.try_dispatch());
                started.send(()).unwrap();
                held.await.unwrap();
                Ok(Response::new(Body::from("acknowledged")))
            }));
        waiting.await.unwrap();
        close_tx.send(()).unwrap();
        let err = tokio::time::timeout(Duration::from_secs(2), &mut req).await.unwrap().unwrap().unwrap_err();
        assert_eq!(err.0, Status::NOT_FOUND);
        let deletion = fence::block(&dirs_ws);
        tokio::pin!(deletion);
        assert!(futures_util::poll!(&mut deletion).is_pending());
        finish.send(()).unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(2), deletion).await.unwrap().is_ok());

        // 3. Daemon retirement stops observing with 502 while keeping the deletion fence until native completes.
        let dirs_ret = ["/proxy-write-test/daemon-retired".to_string()];
        let (started, waiting) = oneshot::channel();
        let (finish, held) = oneshot::channel();
        let (retire_tx, retire_rx) = oneshot::channel::<()>();
        let guards = ObserverGuards {
            principal: CancellationToken::new(),
            retired: Box::pin(async move {
                let _ = retire_rx.await;
            }),
            closed: Box::pin(std::future::pending()),
            kind: WriteKind::Mutation,
            long: None,
        };
        let mut req =
            tokio::spawn(forward(fence::enter(&dirs_ret).unwrap(), None, None, guards, |_, gate| async move {
                assert!(gate.try_dispatch());
                started.send(()).unwrap();
                held.await.unwrap();
                Ok(Response::new(Body::from("acknowledged")))
            }));
        waiting.await.unwrap();
        retire_tx.send(()).unwrap();
        let err = tokio::time::timeout(Duration::from_secs(2), &mut req).await.unwrap().unwrap().unwrap_err();
        assert_eq!(err.0, Status::BAD_GATEWAY);
        let deletion = fence::block(&dirs_ret);
        tokio::pin!(deletion);
        assert!(futures_util::poll!(&mut deletion).is_pending());
        finish.send(()).unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(2), deletion).await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn send_input_retired_and_closed_before_dispatch_carry_before_dispatch_header() {
        use crate::worktrees::fence;
        use axum::http::StatusCode as Status;

        // 1. Daemon retirement before try_dispatch -> 503 with x-codenomad-before-dispatch: 1, worker blocked.
        let dirs_ret = ["/proxy-write-test/send-input-retired-before".to_string()];
        let (entered, waiting) = oneshot::channel();
        let (resume, proceed) = oneshot::channel();
        let (dispatched_tx, dispatched_rx) = oneshot::channel();
        let (retire_tx, retire_rx) = oneshot::channel::<()>();
        let guards = ObserverGuards {
            principal: CancellationToken::new(),
            retired: Box::pin(async move {
                let _ = retire_rx.await;
            }),
            closed: Box::pin(std::future::pending()),
            kind: WriteKind::Input,
            long: None,
        };
        let handle =
            tokio::spawn(forward(fence::enter(&dirs_ret).unwrap(), None, None, guards, |_, gate| async move {
                entered.send(()).unwrap();
                let _ = proceed.await;
                let _ = dispatched_tx.send(gate.try_dispatch());
                Ok(Response::new(Body::from("unused")))
            }));
        waiting.await.unwrap();
        retire_tx.send(()).unwrap();
        let response = tokio::time::timeout(Duration::from_secs(2), handle).await.unwrap().unwrap().unwrap();
        assert_eq!(response.status(), Status::BAD_GATEWAY);
        assert_eq!(response.headers().get("x-codenomad-before-dispatch").and_then(|v| v.to_str().ok()), Some("1"));
        let _ = resume.send(());
        assert!(!dispatched_rx.await.unwrap(), "worker must not dispatch after pre-send retirement abort");

        // 2. Workspace close before try_dispatch -> 404 with x-codenomad-before-dispatch: 1, worker blocked.
        let dirs_ws = ["/proxy-write-test/send-input-closed-before".to_string()];
        let (entered, waiting) = oneshot::channel();
        let (resume, proceed) = oneshot::channel();
        let (dispatched_tx, dispatched_rx) = oneshot::channel();
        let (close_tx, close_rx) = oneshot::channel::<()>();
        let guards = ObserverGuards {
            principal: CancellationToken::new(),
            retired: Box::pin(std::future::pending()),
            closed: Box::pin(async move {
                let _ = close_rx.await;
            }),
            kind: WriteKind::Input,
            long: None,
        };
        let handle = tokio::spawn(forward(fence::enter(&dirs_ws).unwrap(), None, None, guards, |_, gate| async move {
            entered.send(()).unwrap();
            let _ = proceed.await;
            let _ = dispatched_tx.send(gate.try_dispatch());
            Ok(Response::new(Body::from("unused")))
        }));
        waiting.await.unwrap();
        close_tx.send(()).unwrap();
        let response = tokio::time::timeout(Duration::from_secs(2), handle).await.unwrap().unwrap().unwrap();
        assert_eq!(response.status(), Status::NOT_FOUND);
        assert_eq!(response.headers().get("x-codenomad-before-dispatch").and_then(|v| v.to_str().ok()), Some("1"));
        let _ = resume.send(());
        assert!(!dispatched_rx.await.unwrap(), "worker must not dispatch after pre-send workspace close abort");

        // 3. Daemon retirement AFTER try_dispatch -> unmarked 502 error (unconfirmed).
        let dirs_after = ["/proxy-write-test/send-input-retired-after".to_string()];
        let (sent_tx, sent_rx) = oneshot::channel();
        let (done_tx, done_rx) = oneshot::channel();
        let (retire_tx, retire_rx) = oneshot::channel::<()>();
        let guards = ObserverGuards {
            principal: CancellationToken::new(),
            retired: Box::pin(async move {
                let _ = retire_rx.await;
            }),
            closed: Box::pin(std::future::pending()),
            kind: WriteKind::Input,
            long: None,
        };
        let handle_after =
            tokio::spawn(forward(fence::enter(&dirs_after).unwrap(), None, None, guards, |_, gate| async move {
                assert!(gate.try_dispatch());
                sent_tx.send(()).unwrap();
                let _ = done_rx.await;
                Ok(Response::new(Body::from("after")))
            }));
        sent_rx.await.unwrap();
        retire_tx.send(()).unwrap();
        let err = tokio::time::timeout(Duration::from_secs(2), handle_after).await.unwrap().unwrap().unwrap_err();
        assert_eq!(err.0, Status::BAD_GATEWAY);
        let _ = done_tx.send(());
    }

    #[tokio::test]
    async fn principal_cancellation_distinguishes_before_and_after_dispatch() {
        use crate::worktrees::fence;
        let dirs = ["/proxy-write-test/auth-cancel-before".to_string()];
        let principal = CancellationToken::new();
        let (entered, waiting) = oneshot::channel();
        let (resume, proceed) = oneshot::channel();
        let (dispatched_tx, dispatched_rx) = oneshot::channel();
        let handle = tokio::spawn(forward(
            fence::enter(&dirs).unwrap(),
            None,
            None,
            ObserverGuards::principal_only(principal.clone()),
            |_, gate| async move {
                entered.send(()).unwrap();
                let _ = proceed.await;
                let _ = dispatched_tx.send(gate.try_dispatch());
                Ok(Response::new(Body::from("unused")))
            },
        ));
        waiting.await.unwrap();
        principal.cancel();
        let response = handle.await.unwrap().unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers().get("x-codenomad-before-dispatch").and_then(|v| v.to_str().ok()), Some("1"));
        let _ = resume.send(());
        assert!(!dispatched_rx.await.unwrap(), "worker must not dispatch after pre-send abort");

        let dirs_after = ["/proxy-write-test/auth-cancel-after".to_string()];
        let principal_after = CancellationToken::new();
        let (sent_tx, sent_rx) = oneshot::channel();
        let (done_tx, done_rx) = oneshot::channel();
        let handle_after = tokio::spawn(forward(
            fence::enter(&dirs_after).unwrap(),
            None,
            None,
            ObserverGuards::principal_only(principal_after.clone()),
            |_, gate| async move {
                assert!(gate.try_dispatch());
                sent_tx.send(()).unwrap();
                let _ = done_rx.await;
                Ok(Response::new(Body::from("after")))
            },
        ));
        sent_rx.await.unwrap();
        principal_after.cancel();
        let err = handle_after.await.unwrap().unwrap_err();
        assert_eq!(err.0, axum::http::StatusCode::UNAUTHORIZED);
        let _ = done_tx.send(());
    }
}
