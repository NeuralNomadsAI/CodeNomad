use super::*;
use serde_json::json;

#[test]
fn draining_one_frame_cannot_publish_before_a_later_revocation_in_the_same_chunk() {
    use futures_lite::{
        StreamExt,
        future::{poll_once, zip},
    };
    use std::sync::{Mutex, atomic::AtomicBool};
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            backend.workspace = "project".into();
            let (out, recovery) = crate::bounded(1);
            let (events, _display) = crate::bounded(4);
            let watch = crate::provider_usage::Watch::default();
            let ready = Arc::new(Mutex::new(None));
            let published = Arc::new(AtomicBool::new(false));
            let wake = {
                let (watch, ready, published) = (watch.clone(), ready.clone(), published.clone());
                Arc::new(move || {
                    if let Some(stamp) = *ready.lock().unwrap() {
                        // Reproduce a display wake at exactly the point the reader offers its next frame.
                        watch.publish_if_current(stamp, || published.store(true, SeqCst));
                    }
                })
            };
            let state =
                State::observing_preferences(events, wake).with_provider_usage(Some(watch.clone()));
            let frame = |kind| {
                format!(
                    "data: {}\n\n",
                    json!({
                        "type":"instance.event","instanceId":"project","event":{"type":kind}
                    })
                )
            };
            let (send, chunks) = crate::bounded(1);
            let mut wire = std::pin::pin!(native::read_frames(
                &backend,
                1,
                &out,
                &state,
                "stream",
                chunks.map(Ok),
            ));
            send.send(frame("provider.updated").into_bytes())
                .await
                .unwrap();
            assert!(poll_once(&mut wire).await.is_none());
            assert!(out.is_full());
            let expected = watch.current();
            send.send(
                [
                    frame("irrelevant"),
                    frame("irrelevant"),
                    frame("credential.switched"),
                ]
                .concat()
                .into_bytes(),
            )
            .await
            .unwrap();
            assert!(poll_once(&mut wire).await.is_none());
            assert_eq!(
                watch.current(),
                expected,
                "the revocation is later in the received chunk"
            );
            *ready.lock().unwrap() = Some(expected);
            assert_eq!(watch.publish_if_current(expected, || ()), None);
            assert!(matches!(recovery.try_recv().unwrap(), Input::Opened(1)));
            let drain = async {
                assert!(matches!(
                    recovery.recv().await.unwrap(),
                    Input::Workspace(_, WorkspaceEvent::ProviderUsageRefresh(_))
                ));
                for _ in 0..2 {
                    assert!(matches!(
                        recovery.recv().await.unwrap(),
                        Input::Workspace(_, WorkspaceEvent::ProvidersChanged { .. })
                    ));
                }
                assert_eq!(watch.current().0, expected.0 + 1);
                drop(send);
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(2), zip(wire, drain))
                .await
                .unwrap();
            assert_eq!(result.unwrap_err().to_string(), "event stream ended");
            assert!(!published.load(SeqCst));
        });
}

#[test]
fn received_credentials_revoke_quota_authority_before_a_full_recovery_queue() {
    use futures_lite::{
        StreamExt,
        future::{poll_once, zip},
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            backend.workspace = "project".into();
            let (out, recovery) = crate::bounded(1);
            let (events, _display) = crate::bounded(4);
            let watch = crate::provider_usage::Watch::default();
            let state = State::observing_preferences(events, Arc::new(|| {}))
                .with_provider_usage(Some(watch.clone()));
            let payload = |kind| {
                json!({
                    "type":"instance.event", "instanceId":"project", "event":{"type":kind}
                })
            };
            let chunk = |kind| format!("data: {}\n\n", payload(kind));
            let (bytes, chunks) = crate::bounded(1);
            let mut routed = std::pin::pin!(native::read_frames(
                &backend,
                1,
                &out,
                &state,
                "stream",
                chunks.map(Ok),
            ));
            bytes
                .send(chunk("provider.updated").into_bytes())
                .await
                .unwrap();
            assert!(poll_once(&mut routed).await.is_none());
            assert!(out.is_full());
            let before = watch.current();
            assert!(before.1);
            bytes
                .send(chunk("credential.switched").into_bytes())
                .await
                .unwrap();
            assert!(poll_once(&mut routed).await.is_none());
            assert_eq!(watch.current(), (before.0 + 1, true, before.2));
            let switched = watch.current();
            bytes.send(chunk("irrelevant").into_bytes()).await.unwrap();
            assert!(poll_once(&mut routed).await.is_none());
            assert!(watch.backpressured());
            assert_eq!(watch.current(), switched);
            drop(bytes);
            assert!(matches!(recovery.try_recv().unwrap(), Input::Opened(1)));
            let drain = async {
                assert!(matches!(
                    recovery.recv().await.unwrap(),
                    Input::Workspace(_, WorkspaceEvent::ProviderUsageRefresh(_))
                ));
                for _ in 0..2 {
                    assert!(matches!(
                        recovery.recv().await.unwrap(),
                        Input::Workspace(_, WorkspaceEvent::ProvidersChanged { .. })
                    ));
                }
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(2), zip(routed, drain))
                .await
                .unwrap();
            assert_eq!(result.unwrap_err().to_string(), "event stream ended");
            assert!(!watch.backpressured() && !watch.current().1);
        });
}

#[test]
fn valid_frame_preceding_invalid_utf8_in_same_chunk_is_delivered() {
    use futures_lite::{StreamExt, future::poll_once};
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            backend.workspace = "project".into();
            let (out, recovery) = crate::bounded(1);
            let (events, _display) = crate::bounded(4);
            let watch = crate::provider_usage::Watch::default();
            let state = State::observing_preferences(events, Arc::new(|| {}))
                .with_provider_usage(Some(watch.clone()));
            let (send, chunks) = crate::bounded(2);
            let mut wire = std::pin::pin!(native::read_frames(
                &backend,
                1,
                &out,
                &state,
                "stream",
                chunks.map(Ok),
            ));
            // Fill the bounded downstream queue first so the next chunk hits backpressure.
            let ok_frame = format!("data: {}\n\n", json!({"type": "memory.changed"})).into_bytes();
            send.send(ok_frame.clone()).await.unwrap();
            assert!(poll_once(&mut wire).await.is_none());
            assert!(out.is_full());
            let before = watch.current();

            // Send two valid frames followed by invalid UTF-8 in one chunk: quota authority must
            // revoke immediately while backpressured, AND every preceding valid frame must still
            // be delivered once `recovery` drains.
            let mut chunk = [ok_frame.as_slice(), ok_frame.as_slice()].concat();
            chunk.extend_from_slice(b"data: \xff\xfe\n\n");
            send.send(chunk).await.unwrap();
            assert!(poll_once(&mut wire).await.is_none());
            assert_eq!(
                watch.current().0,
                before.0 + 1,
                "quota authority must revoke immediately upon chunk decode error"
            );

            drop(send);
            let drain = async {
                assert!(matches!(recovery.recv().await.unwrap(), Input::Opened(1)));
                for _ in 0..3 {
                    assert!(matches!(
                        recovery.recv().await.unwrap(),
                        Input::Workspace(1, WorkspaceEvent::MemoryChanged)
                    ));
                }
            };
            let (result, ()) = tokio::time::timeout(
                Duration::from_secs(2),
                futures_lite::future::zip(wire, drain),
            )
            .await
            .unwrap();
            assert!(result.is_err(), "invalid UTF-8 line must fail the stream");
        });
}
