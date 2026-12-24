use super::super::{BodyStatus, Reader, body_cache::MAX_WHOLE_BODY_UNITS};
use super::{header_with, header_with_reports, spawn_http, task_and_report, text_reply};
use crate::{files::test_http::wait, platform::reads::Reads};
use codenomad_client::{Wake, backend::Backend, bounded, missions::ContentSelector};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn only_a_changed_text_is_read_again_while_the_old_one_stays_shown() {
    crate::platform::block_on(async {
        let objectives = Arc::new(AtomicUsize::new(0));
        let summaries = Arc::new(AtomicUsize::new(0));
        let objectives_c = objectives.clone();
        let summaries_c = summaries.clone();
        let backend = spawn_http(move |params| {
            if params.contains_key("result") {
                summaries_c.fetch_add(1, Ordering::SeqCst);
                return text_reply(1, "All passed!");
            }
            match objectives_c.fetch_add(1, Ordering::SeqCst) {
                0 => text_reply(1, "First text"),
                _ => text_reply(3, "Other text"),
            }
        })
        .await;

        let (wake_tx, wake_rx) = bounded(16);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut reader = Reader::default();
        reader.open_overview("msn_1".into());
        let reads = Reads::default();
        let snapshot = |revision: u64, updated_at: u64| {
            let (task, report) =
                task_and_report("tsk_a", "task-a", "Build", "completed", "completed", &[], 0);
            let mut snap = header_with_reports(
                "msn_1",
                revision,
                json!({ "objective": { "characters": 10 } }),
                vec![task],
                vec![report],
            );
            snap.header.root.updated_at = updated_at;
            snap
        };
        let objective = ContentSelector::mission("objective");
        let summary = ContentSelector::report("rep_tsk_a", "summary");

        let first = snapshot(1, 10);
        wait(async {
            loop {
                reader.poll(&backend, Some("project"), Some(&first), &reads, &wake);
                if reader.body_view("project", "msn_1", &objective).text == Some("First text")
                    && reader.body_view("project", "msn_1", &summary).text == Some("All passed!")
                {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;

        // A newer revision alone starts no read.
        let revised = snapshot(2, 10);
        assert!(!reader.poll(&backend, Some("project"), Some(&revised), &reads, &wake));

        let updated = snapshot(3, 20);
        assert!(reader.poll(&backend, Some("project"), Some(&updated), &reads, &wake));
        wait(async {
            loop {
                let view = reader.body_view("project", "msn_1", &objective);
                assert_eq!(view.status, BodyStatus::Ready);
                if view.text == Some("Other text") {
                    break;
                }
                assert_eq!(view.text, Some("First text"));
                wake_rx.recv().await.unwrap();
                reader.poll(&backend, Some("project"), Some(&updated), &reads, &wake);
            }
        })
        .await;
        assert_eq!(objectives.load(Ordering::SeqCst), 2);
        assert_eq!(summaries.load(Ordering::SeqCst), 1);
    });
}

#[test]
fn an_oversized_text_is_refused_without_a_read() {
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let wake: Wake = Arc::new(|| {});
    let mut reader = Reader::default();
    reader.open_overview("msn_1".into());
    let snap = header_with(
        "msn_1",
        1,
        json!({ "objective": { "characters": MAX_WHOLE_BODY_UNITS + 1 } }),
        vec![],
    );
    reader.poll(
        &backend,
        Some("project"),
        Some(&snap),
        &Reads::default(),
        &wake,
    );
    let objective = ContentSelector::mission("objective");
    let view = reader.body_view("project", "msn_1", &objective);
    assert_eq!(view.status, BodyStatus::TooLarge);
}

#[test]
fn unauthorized_content_surfaces_auth_expired_and_parks() {
    crate::platform::block_on(async {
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
            json!({ "objective": { "characters": 5 } }),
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
