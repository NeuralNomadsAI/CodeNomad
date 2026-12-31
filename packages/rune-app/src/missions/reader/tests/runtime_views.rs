use super::{header_with, header_with_reports, spawn_http, task_and_report, text_reply};
use crate::{files::test_http::wait, missions::directory::Panel, platform::reads::Reads};
use codenomad_client::{Wake, bounded};
use rune::{Env, Runtime};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn runtime_renders_overview_navigates_to_task_and_closes() {
    crate::platform::block_on(async {
        let brief_requests = Arc::new(AtomicUsize::new(0));
        let artifact_requests = Arc::new(AtomicUsize::new(0));
        let brief_c = brief_requests.clone();
        let artifact_c = artifact_requests.clone();
        let backend = spawn_http(move |params| {
            let field = params.get("field").map(String::as_str).unwrap_or_default();
            let owner = (
                params.get("step").map(String::as_str),
                params.contains_key("result"),
            );
            match (field, owner) {
                ("objective", (None, false)) => text_reply(5, "Mission objective markdown"),
                ("brief", (Some("task-a"), false)) => {
                    brief_c.fetch_add(1, Ordering::SeqCst);
                    text_reply(5, "Task brief!!")
                }
                ("summary", (None, true)) => text_reply(5, "All passed!"),
                ("evidence", (None, true)) => text_reply(5, json!(["cargo test ok"])),
                ("next", (None, true)) => text_reply(5, json!(["ship it!"])),
                ("artifact", (None, true)) => {
                    artifact_c.fetch_add(1, Ordering::SeqCst);
                    text_reply(5, json!({ "artifactMarker": true }))
                }
                _ => (404, json!({})),
            }
        })
        .await;

        let (wake_tx, wake_rx) = bounded(64);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut panel = Panel::new(backend, Some("project".into()), Reads::default(), wake);
        panel.detail.observe("msn_1", 5);
        let (task_a, rep_a) = task_and_report(
            "tsk_a",
            "task-a",
            "Build Reader",
            "completed",
            "completed",
            &["task-b"],
            0,
        );
        let (task_b, rep_b) = task_and_report(
            "tsk_b",
            "task-b",
            "Wire Client",
            "completed",
            "completed",
            &[],
            1,
        );
        panel.detail.snapshot = Some(header_with_reports(
            "msn_1",
            5,
            json!({
                "objective": { "characters": 26 },
            }),
            vec![task_a, task_b],
            vec![rep_a, rep_b],
        ));
        panel.selected = Some("msn_1".into());
        panel.reader.open_overview("msn_1".into());

        let mut rt = Runtime::new(
            super::TestState::new(panel),
            |p, _| {
                crate::strings::with_locale("en", || {
                    super::super::view::view(
                        p,
                        super::TestState::owner,
                        |p: &mut super::TestState, _| {
                            let _ = p.close_reader();
                        },
                    )
                })
            },
            (960.0, 720.0),
            Env::new(false, 1.0),
        );

        wait(async {
            loop {
                rt.update(|p, _| {
                    p.poll();
                });
                for _ in 0..4 {
                    rt.frame(1.0 / 60.0);
                }
                let tree = rt.accessibility_json().to_string();
                if tree.contains("All passed!") && tree.contains("Mission objective markdown") {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;

        let (x, y) = rt
            .find("mission-reader-progress-recorded-task-a")
            .expect("progress task link");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        wait(async {
            loop {
                rt.update(|p, _| {
                    p.poll();
                });
                for _ in 0..4 {
                    rt.frame(1.0 / 60.0);
                }
                let tree = rt.accessibility_json().to_string();
                if tree.contains("All passed!")
                    && tree.contains("cargo test ok")
                    && tree.contains("ship it!")
                {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;

        // Task brief and report artifact must stay closed and unrequested until opened.
        assert_eq!(brief_requests.load(Ordering::SeqCst), 0);
        assert_eq!(artifact_requests.load(Ordering::SeqCst), 0);

        let (x, y) = rt
            .find("mission-reader-toggle-task-brief")
            .expect("brief disclosure");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        let (x, y) = rt
            .find("mission-reader-toggle-task-technical")
            .expect("technical details disclosure");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        wait(async {
            loop {
                rt.update(|p, _| {
                    p.poll();
                });
                for _ in 0..4 {
                    rt.frame(1.0 / 60.0);
                }
                let tree = rt.accessibility_json().to_string();
                if tree.contains("Task brief!!") && tree.contains("artifactMarker") {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;
        assert_eq!(brief_requests.load(Ordering::SeqCst), 1);
        assert_eq!(artifact_requests.load(Ordering::SeqCst), 1);

        let (x, y) = rt
            .find("mission-reader-dep-task-b")
            .expect("dependency link");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.state.reader.is_task_open("msn_1", "tsk_b"));

        let (x, y) = rt.find("mission-reader-close").expect("close button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        assert!(!rt.state.has_reader());
    });
}

#[test]
fn pagination_controls_and_hidden_panel_keep_reader_alive() {
    crate::platform::block_on(async {
        let page_one_marker = "START_MARKER_PAGE_ONE ";
        let page_two_marker = " END_MARKER_PAGE_TWO";
        let full = format!("{page_one_marker}{}{page_two_marker}", "word ".repeat(2200));
        let total_units = full.encode_utf16().count();
        let requests = Arc::new(AtomicUsize::new(0));
        let requests_c = requests.clone();
        let full_c = full.clone();
        let backend = spawn_http(move |_| {
            requests_c.fetch_add(1, Ordering::SeqCst);
            text_reply(2, full_c.as_str())
        })
        .await;

        let (wake_tx, wake_rx) = bounded(64);
        let wake: Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut panel = Panel::new(backend, Some("project".into()), Reads::default(), wake);
        panel.detail.observe("msn_1", 2);
        panel.detail.snapshot = Some(header_with(
            "msn_1",
            2,
            json!({ "objective": { "characters": total_units } }),
            vec![],
        ));
        panel.selected = Some("msn_1".into());
        panel.reader.open_overview("msn_1".into());
        // Hiding the right panel must keep the open Mission reader and its detail snapshot alive.
        panel.show(false);
        assert!(panel.has_reader());
        assert!(panel.detail.snapshot.is_some());

        let mut rt = Runtime::new(
            super::TestState::new(panel),
            |p, _| {
                crate::strings::with_locale("en", || {
                    super::super::view::view(
                        p,
                        super::TestState::owner,
                        |p: &mut super::TestState, _| {
                            let _ = p.close_reader();
                        },
                    )
                })
            },
            (960.0, 720.0),
            Env::new(false, 1.0),
        );

        wait(async {
            loop {
                rt.update(|p, _| {
                    p.poll();
                });
                for _ in 0..4 {
                    rt.frame(1.0 / 60.0);
                }
                if rt
                    .accessibility_json()
                    .to_string()
                    .contains("START_MARKER_PAGE_ONE")
                {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;

        let page1 = rt.accessibility_json().to_string();
        assert!(page1.contains("START_MARKER_PAGE_ONE"));
        assert!(!page1.contains("END_MARKER_PAGE_TWO"));

        let (x, y) = rt
            .find("mission-reader-next-objective")
            .expect("next page button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        wait(async {
            loop {
                rt.update(|p, _| {
                    p.poll();
                });
                for _ in 0..4 {
                    rt.frame(1.0 / 60.0);
                }
                if rt
                    .accessibility_json()
                    .to_string()
                    .contains("END_MARKER_PAGE_TWO")
                {
                    break;
                }
                wake_rx.recv().await.unwrap();
            }
        })
        .await;

        let (x, y) = rt
            .find("mission-reader-prev-objective")
            .expect("prev page button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("START_MARKER_PAGE_ONE")
        );

        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        let (x, y) = rt
            .find("mission-reader-copy-objective")
            .expect("copy button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert_eq!(clipboard.text().map(|text| text.to_string()), Some(full));
        assert_eq!(requests.load(Ordering::SeqCst), 1);
    });
}

#[test]
fn mission_reader_markdown_links_share_transcript_external_filter() {
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let wake: Wake = Arc::new(|| {});
    let panel = Panel::new(backend, Some("project".into()), Reads::default(), wake);

    const CASES: &[(&str, Option<&str>)] = &[
        ("https://example.org/spec", Some("https://example.org/spec")),
        (
            "http://127.0.0.1:8123/view?a=1#top",
            Some("http://127.0.0.1:8123/view?a=1#top"),
        ),
        (
            "https://[::1]:8080/?filter[]=open",
            Some("https://[::1]:8080/?filter%5B%5D=open"),
        ),
        ("mailto:team@example.org", Some("mailto:team@example.org")),
        ("javascript:alert(1)", None),
        ("data:text/html,payload", None),
        ("file:///etc/passwd", None),
        ("file:///C:/secret.txt", None),
        ("http://alice:demo@example.org/", None),
        ("http://@example.org/", None),
        ("https://.example.org/", None),
        ("https://a..b.org/", None),
        ("https://example.org/%00", None),
        ("https://example.org/%ZZ", None),
        ("mailto:", None),
        ("mailto://evil.example/team", None),
        ("mailto:team@example.org%00", None),
    ];

    let markdown = CASES
        .iter()
        .enumerate()
        .map(|(i, (href, _))| format!("[link-{i}](<{href}>)"))
        .collect::<Vec<_>>()
        .join(" · ");

    struct Harness {
        panel: Panel,
        fallback: rune::edit::TextEdit,
        markdown: String,
    }

    let mut rt = Runtime::new(
        Harness {
            panel,
            fallback: rune::edit::TextEdit::new(""),
            markdown,
        },
        |h, _| {
            crate::strings::with_locale("en", || {
                let scoped = super::super::view::Scoped::new(
                    |h: &mut Harness| (Some(&mut h.panel), &mut h.fallback),
                    h.panel.scope.clone(),
                );
                super::super::sections::local_section(
                    &h.panel,
                    &scoped,
                    "links",
                    "missions.control.summary",
                    &h.markdown,
                    false,
                    true,
                )
            })
        },
        (960.0, 720.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.take_url_requests().is_empty());

    for (href, expected) in CASES {
        let node = rt
            .elements()
            .into_iter()
            .find(|node| node.role == "link" && node.key.as_deref() == Some(*href))
            .unwrap_or_else(|| panic!("missing rendered mission link {href:?}"));
        let [x, y, w, h] = node.rect;
        rt.pointer_down(x + w / 2.0, y + h / 2.0);
        rt.pointer_up(x + w / 2.0, y + h / 2.0);
        rt.frame(0.02);
        let expected_urls: Vec<String> = expected.map(str::to_owned).into_iter().collect();
        assert_eq!(rt.take_url_requests(), expected_urls, "href={href:?}");
    }
}
