use super::super::{BodyStatus, Reader};
use super::{header_with, slice_reply, spawn_http};
use crate::{files::test_http::wait, platform::reads::Reads};
use codenomad_client::{
    Wake, bounded,
    missions::{ContentSelector, content_digest},
};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn multi_slice_body_pages_and_copies_whole_digest() {
    crate::platform::block_on(async {
        let full = "Alpha ".repeat(1800); // 10_800 UTF-16 units (> READER_PAGE_SIZE = 9_000)
        let digest = content_digest(&full);
        let total_units = full.encode_utf16().count();
        let requests = Arc::new(AtomicUsize::new(0));
        let req_c = requests.clone();
        let d_c = digest.clone();
        let full_c = full.clone();
        let backend = spawn_http(move |params| {
            req_c.fetch_add(1, Ordering::SeqCst);
            let offset = params
                .get("offset")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            slice_reply(
                3,
                "mission",
                "objective",
                json!({}),
                &d_c,
                &full_c,
                offset,
                6000,
                false,
            )
        })
        .await;

        let (wake_tx, wake_rx) = bounded(32);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut reader = Reader::default();
        reader.open_overview("msn_1".into());
        let snap = header_with(
            "msn_1",
            3,
            json!({ "objective": { "characters": total_units, "digest": digest } }),
            vec![],
        );
        let reads = Reads::default();
        let sel = ContentSelector::mission("objective");

        wait(async {
            loop {
                reader.poll(&backend, Some("project"), Some(&snap), &reads, &wake);
                let v = reader.body_view("project", "msn_1", &sel);
                if v.body.is_some_and(|b| b.utf16_len >= 9_000) {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;

        assert_eq!(requests.load(Ordering::SeqCst), 2);
        let key = ("project".into(), "msn_1".into(), sel);
        let copied = reader
            .request_copy(key, Some(digest), total_units as u64)
            .expect("full body loaded");
        assert_eq!(copied, full);
    });
}

#[test]
fn content_changed_refusal_stops_after_four_restarts_and_recovers_on_retry() {
    crate::platform::block_on(async {
        // Real server sequence: offset=0 succeeds with slice 1 (next=6000), then the digest-bound
        // continuation (offset=6000) is refused with `content-changed` across 1 initial + 4 bounded
        // restarts before parking in BodyStatus::Error until Retry recovers both slices.
        let full = "Recov ".repeat(1800); // 10_800 UTF-16 units (> 6000 chunk)
        let total_units = full.encode_utf16().count();
        let digest = content_digest(&full);
        let refusals = Arc::new(AtomicUsize::new(0));
        let ref_c = refusals.clone();
        let d_c = digest.clone();
        let full_c = full.clone();
        let backend = spawn_http(move |params| {
            let offset = params
                .get("offset")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            if offset > 0 {
                let n = ref_c.fetch_add(1, Ordering::SeqCst);
                if n < 5 {
                    return (
                        200,
                        json!({
                            "available": true,
                            "version": 1,
                            "projectID": "project",
                            "missionID": "msn_1",
                            "revision": 4,
                            "refused": "content-changed"
                        }),
                    );
                }
            }
            slice_reply(
                4,
                "mission",
                "objective",
                json!({}),
                &d_c,
                &full_c,
                offset,
                6000,
                false,
            )
        })
        .await;

        let (wake_tx, wake_rx) = bounded(32);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut reader = Reader::default();
        reader.open_overview("msn_1".into());
        let snap = header_with(
            "msn_1",
            4,
            json!({ "objective": { "characters": total_units, "digest": digest } }),
            vec![],
        );
        let reads = Reads::default();
        let sel = ContentSelector::mission("objective");

        wait(async {
            loop {
                reader.poll(&backend, Some("project"), Some(&snap), &reads, &wake);
                if reader.body_view("project", "msn_1", &sel).status == BodyStatus::Error {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;
        assert_eq!(
            refusals.load(Ordering::SeqCst),
            5,
            "1 initial + 4 bounded continuation restarts"
        );

        reader.poll(&backend, Some("project"), Some(&snap), &reads, &wake);
        assert_eq!(refusals.load(Ordering::SeqCst), 5);

        reader.retry(&("project".into(), "msn_1".into(), sel.clone()));
        wait(async {
            loop {
                reader.poll(&backend, Some("project"), Some(&snap), &reads, &wake);
                let v = reader.body_view("project", "msn_1", &sel);
                if v.status == BodyStatus::Ready
                    && v.body.is_some_and(|b| b.utf16_len == total_units as u64)
                {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;
        assert_eq!(
            reader
                .body_view("project", "msn_1", &sel)
                .body
                .unwrap()
                .text,
            full
        );
    });
}

#[test]
fn unauthorized_content_surfaces_auth_expired_and_parks() {
    crate::platform::block_on(async {
        let digest = "3".repeat(43);
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = calls.clone();
        let backend = spawn_http(move |_| {
            calls_c.fetch_add(1, Ordering::SeqCst);
            (401, json!({}))
        })
        .await;

        let (wake_tx, wake_rx) = bounded(16);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut reader = Reader::default();
        reader.open_overview("msn_1".into());
        let snap = header_with(
            "msn_1",
            1,
            json!({ "objective": { "characters": 5, "digest": digest } }),
            vec![],
        );
        let reads = Reads::default();

        wait(async {
            loop {
                reader.poll(&backend, Some("project"), Some(&snap), &reads, &wake);
                if reader.take_auth_expired().is_some() {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;
        reader.poll(&backend, Some("project"), Some(&snap), &reads, &wake);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    });
}
