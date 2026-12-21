use super::{
    full_res::StepOutcome,
    gallery::{AuthorityStamp, PreviewItem, PreviewOrigin},
    navigation_tests::{focused_key, has_dialog_named, pump_until, send_key, tagged_png_b64},
    poll_in_view,
    view::item_authorized,
};
use crate::{
    Phase, State,
    chat::{actions::Display, tools},
    content::{Part, PictureSource},
    history, init,
};
use codenomad_client::{inbox::QueuedPrompt, prompt::Delivery};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use rune_theme_codenomad::attachment;
use serde_json::json;
use std::rc::Rc;

fn decode_inline(s: &mut State, key: &str, src: &PictureSource) -> Rc<()> {
    let lease = Rc::new(());
    s.transcript_display
        .pictures
        .visibility(key, src, "image/png", None, &lease, true);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    while !s.transcript_display.pictures.images[key].settled {
        assert!(std::time::Instant::now() < deadline);
        s.transcript_display.pictures.poll(&s.reads, &s.wake);
        std::thread::yield_now();
    }
    lease
}

fn parent_task_row(id: &str, task_id: &str) -> history::Row {
    history::decode_message(&json!({
        "id": id,
        "type": "assistant",
        "time": {"completed": 1},
        "content": [{
            "id": task_id,
            "type": "tool",
            "name": "subagent",
            "state": {"status": "completed", "metadata": {"sessionID": "child"}}
        }]
    }))
    .unwrap()
    .into()
}

fn child_read_page(files: serde_json::Value) -> history::Page {
    history::decode(json!({
        "status": "window",
        "latest": true,
        "messages": [{
            "id": "msg",
            "type": "assistant",
            "time": {"completed": 1},
            "content": [{
                "type": "tool",
                "id": "read",
                "name": "read",
                "state": {"status": "completed", "content": files}
            }]
        }]
    }))
    .unwrap()
}

fn child_deferred_page() -> history::Page {
    let uri = format!(
        "/api/workspaces/owned/session-media/child/msg/0/0/{}",
        "b".repeat(64)
    );
    child_read_page(json!([{"type": "file", "mime": "image/png", "uri": uri}]))
}

fn deferred_source(source: &PictureSource) -> PictureSource {
    match source {
        PictureSource::Deferred(_) => source.clone(),
        other => panic!("expected deferred child source, got {other:?}"),
    }
}

fn queued_pair(
    prompt_id: &str,
    img_key: &str,
    src_ready: PictureSource,
    src_remote: PictureSource,
) -> (QueuedPrompt, Vec<PreviewItem>) {
    let prompt = QueuedPrompt {
        id: prompt_id.into(),
        delivery: Delivery::Queue,
        text: "Queued".into(),
        parts: vec![
            Part::File(crate::content::File {
                id: format!("{prompt_id}-file-0"),
                reference: None,
                picture: Some(src_ready.clone()),
                mime: "image/png".into(),
                name: Some("Q1.png".into()),
            }),
            Part::File(crate::content::File {
                id: format!("{prompt_id}-file-1"),
                reference: None,
                picture: Some(src_remote.clone()),
                mime: "image/png".into(),
                name: Some("QRemote.png".into()),
            }),
        ],
        created: Some(1),
        editable: false,
    };
    let items = vec![
        PreviewItem::new(
            img_key.into(),
            "Q1.png".into(),
            src_ready,
            "image/png".into(),
            None,
            PreviewOrigin::QueuedFile {
                prompt_id: prompt_id.into(),
                file_id: format!("{prompt_id}-file-0"),
            },
        ),
        PreviewItem::new(
            format!("{prompt_id}-remote"),
            "QRemote.png".into(),
            src_remote,
            "image/png".into(),
            None,
            PreviewOrigin::QueuedFile {
                prompt_id: prompt_id.into(),
                file_id: format!("{prompt_id}-file-1"),
            },
        ),
    ];
    (prompt, items)
}

fn enlarge_first(s: &mut State, items: Vec<PreviewItem>, anchor: &str) {
    let stamp = AuthorityStamp::capture(s);
    s.transcript_display
        .pictures
        .enlarge_items(items, 0, anchor, stamp);
}

fn step_with_authority(s: &mut State, dir: isize) -> StepOutcome {
    let stamp = AuthorityStamp::capture(s);
    let rows = s.transcript_display.messages.visible(&s.messages);
    let queue = s.transcript_display.queue.items();
    let children = &*s.transcript_display.children;
    let detached = s.history_detached;
    let mut verify = |item: &PreviewItem| item_authorized(rows, queue, detached, children, item);
    s.transcript_display
        .pictures
        .step_preview(dir, stamp, &mut verify)
}

#[test]
fn mounted_child_tool_gallery_is_isolated_from_parent_and_closes_on_revocation() {
    use crate::files::test_http::Http;

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut s = init();
        s.phase = Phase::Ready;
        s.transcript_display.pictures.bind(http.backend.clone());
        s.transcript_display.children.bind(http.backend.clone());

        let parent = history::decode_message(&json!({
            "id": "parent",
            "type": "assistant",
            "time": {"completed": 1},
            "content": [
                {
                    "type": "tool",
                    "id": "root_img",
                    "name": "image",
                    "state": {
                        "status": "completed",
                        "content": [{
                            "type": "file",
                            "name": "ParentOnly.png",
                            "mime": "image/png",
                            "uri": format!("data:image/png;base64,{}", tagged_png_b64(1))
                        }]
                    }
                },
                {
                    "type": "tool",
                    "id": "launch",
                    "name": "subagent",
                    "state": {
                        "status": "completed",
                        "metadata": {"sessionID": "child", "status": "running"}
                    }
                }
            ]
        }))
        .unwrap();
        s.messages = vec![parent.into()];

        let child_page = child_read_page(json!([
            {"type": "file", "name": "Child1.png", "mime": "image/png", "uri": format!("data:image/png;base64,{}", tagged_png_b64(2))},
            {"type": "file", "name": "Child2.png", "mime": "image/png", "uri": format!("data:image/png;base64,{}", tagged_png_b64(3))},
            {"type": "file", "name": "Child3.png", "mime": "image/png", "uri": format!("data:image/png;base64,{}", tagged_png_b64(4))}
        ]));
        let _lease = s.transcript_display.children.install("child", child_page);
        assert!(s.transcript_display.children.poll());

        let root_tool = tools::tool_key("parent", "root_img");
        let task = tools::tool_key("parent", "launch");
        let step = tools::tool_key(&format!("{task}-task-steps-child:child:msg"), "read");
        Display::set_expanded(&mut s, &root_tool, true);
        Display::set_expanded(&mut s, &task, true);
        Display::set_expanded(&mut s, &step, true);

        let mut rt = Runtime::new(
            s,
            |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
            (1100.0, 900.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);

        let root_prefix = format!("{root_tool}-image-0-");
        let child1_prefix = format!("{step}-image-0-");
        let child2_prefix = format!("{step}-image-1-");
        let child3_prefix = format!("{step}-image-2-");
        pump_until(&mut rt, |rt| {
            let keys: Vec<String> = rt.elements().into_iter().filter_map(|el| el.key).collect();
            [&root_prefix, &child1_prefix, &child2_prefix, &child3_prefix]
                .into_iter()
                .all(|prefix| {
                    keys.iter()
                        .any(|k| k.starts_with(prefix) && k.ends_with("-enlarge"))
                })
        });

        let child1_key = rt
            .elements()
            .into_iter()
            .filter_map(|el| el.key)
            .find(|k| k.starts_with(&child1_prefix) && k.ends_with("-enlarge"))
            .unwrap();

        // Real virtualized child-tool gallery steps only within Child1..Child3, never ParentOnly.
        rt.update(|_, tx| tx.focus(child1_key.clone(), true));
        rt.frame(1.0 / 60.0);
        send_key(&mut rt, Key::Enter, Mods::default());
        assert!(has_dialog_named(&rt.accessibility_json(), "Child1.png"));
        send_key(&mut rt, Key::Left, Mods::default());
        assert!(has_dialog_named(&rt.accessibility_json(), "Child1.png"));
        send_key(&mut rt, Key::Right, Mods::default());
        assert!(has_dialog_named(&rt.accessibility_json(), "Child2.png"));
        send_key(&mut rt, Key::Right, Mods::default());
        assert!(has_dialog_named(&rt.accessibility_json(), "Child3.png"));
        send_key(&mut rt, Key::Right, Mods::default());
        assert!(has_dialog_named(&rt.accessibility_json(), "Child3.png"));
        send_key(&mut rt, Key::Escape, Mods::default());
        assert!(rt.find(attachment::PREVIEW_CLOSE_KEY).is_none());
        assert_eq!(focused_key(&rt).as_deref(), Some(child1_key.as_str()));

        // Re-open Child1.png, then revoke the child session: poll closes the preview cleanly.
        send_key(&mut rt, Key::Enter, Mods::default());
        assert!(has_dialog_named(&rt.accessibility_json(), "Child1.png"));
        rt.state.transcript_display.children.clear();
        assert!(poll_in_view(&mut rt.state));
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.transcript_display.pictures.preview_open());
        assert!(rt.find(attachment::PREVIEW_CLOSE_KEY).is_none());
        http.quiet().await;

        // Unverified child deferred, inline and HTTP images stay unavailable with zero requests.
        let base = http.backend.base.trim_end_matches('/');
        let deferred_page = child_deferred_page();
        let Part::Tool(deferred_tool) = &deferred_page.rows[0].parts[0] else {
            panic!("expected decoded child read tool");
        };
        let unverified = vec![
            crate::content::Picture {
                name: Some("UnverifiedDeferred.png".into()),
                mime: "image/png".into(),
                source: deferred_source(&deferred_tool.pictures[0].source),
            },
            crate::content::Picture {
                name: Some("UnverifiedInline.png".into()),
                mime: "image/png".into(),
                source: PictureSource::Inline(tagged_png_b64(5).into()),
            },
            crate::content::Picture {
                name: Some("UnverifiedHttp.png".into()),
                mime: "image/png".into(),
                source: PictureSource::Http(format!("{base}/unverified-child.png").into()),
            },
        ];
        let mut unverified_rt = Runtime::new(
            (rt.state, step, unverified),
            |(s, key, pics), _| {
                crate::strings::with_locale("en", || {
                    rune::col().children(super::tool(s, key, pics))
                })
            },
            (640.0, 240.0),
            Env::new(false, 1.0),
        );
        unverified_rt.frame(0.0);
        poll_in_view(&mut unverified_rt.state.0);
        assert!(
            !unverified_rt
                .elements()
                .into_iter()
                .filter_map(|el| el.key)
                .any(|key| key.ends_with("-enlarge"))
        );
        http.quiet().await;
    });
}

#[test]
fn revoking_pending_child_before_second_right_arrow_lands_on_next_item_without_double_advance() {
    use crate::files::test_http::{Http, wait};

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut s = init();
        s.phase = Phase::Ready;
        s.transcript_display.pictures.bind(http.backend.clone());
        s.transcript_display.children.bind(http.backend.clone());

        s.messages = vec![parent_task_row("p1", "task1")];
        let _child_lease = s
            .transcript_display
            .children
            .install("child", child_deferred_page());
        assert!(s.transcript_display.children.poll());

        let parent_tool_key = tools::tool_key("p1", "task1");
        let child_tool_key = tools::tool_key(
            &format!("{parent_tool_key}-task-steps-child:child:msg"),
            "read",
        );
        let (steps, _) = s
            .transcript_display
            .children
            .verified_file_steps(None, "child")
            .expect("verified child steps");
        let child_source = deferred_source(&steps[0].1.pictures[0].source);
        let chain = super::tool_file_owner(&s, &child_tool_key, 0, "image/png", &child_source)
            .expect("verified child owner")
            .chain;

        let src_a = PictureSource::Inline(tagged_png_b64(1).into());
        let src_c = PictureSource::Inline(tagged_png_b64(3).into());
        let src_d = PictureSource::Inline(tagged_png_b64(4).into());
        let _lease_a = decode_inline(&mut s, "a", &src_a);
        let _lease_c = decode_inline(&mut s, "c", &src_c);
        let _lease_d = decode_inline(&mut s, "d", &src_d);

        let items = vec![
            PreviewItem::new(
                "a".into(),
                "A.png".into(),
                src_a.clone(),
                "image/png".into(),
                None,
                PreviewOrigin::Standalone,
            ),
            PreviewItem::new(
                "child-b".into(),
                "ChildB.png".into(),
                child_source.clone(),
                "image/png".into(),
                Some(Rc::from("child")),
                PreviewOrigin::Tool {
                    tool_key: child_tool_key.clone(),
                    index: 0,
                    chain: chain.clone(),
                },
            ),
            PreviewItem::new(
                "c".into(),
                "C.png".into(),
                src_c,
                "image/png".into(),
                None,
                PreviewOrigin::Standalone,
            ),
            PreviewItem::new(
                "d".into(),
                "D.png".into(),
                src_d,
                "image/png".into(),
                None,
                PreviewOrigin::Standalone,
            ),
        ];
        enlarge_first(&mut s, items, "a-enlarge");

        let mut rt = Runtime::new(
            s,
            |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
            (960.0, 720.0),
            Env::new(false, 1.0),
        );
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        assert!(has_dialog_named(&rt.accessibility_json(), "A.png"));

        // First Right starts pending fetch for verified ChildB.png.
        rt.key(KeyEvent {
            key: Key::Right,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        poll_in_view(&mut rt.state);
        let child_req = http.accept().await;
        assert!(
            child_req
                .header
                .starts_with("GET /api/workspaces/owned/session-media/child/")
        );

        // Revoke ChildB before the second Right keypress: must cancel ChildB and land on C (not D).
        rt.state.transcript_display.children.clear();
        rt.key(KeyEvent {
            key: Key::Right,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        child_req.disconnected().await;
        assert_eq!(
            rt.state
                .transcript_display
                .pictures
                .preview
                .as_ref()
                .unwrap()
                .current_name(),
            "C.png"
        );
        assert!(has_dialog_named(&rt.accessibility_json(), "C.png"));

        // Left from C skips revoked ChildB straight back to A with zero HTTP requests.
        rt.key(KeyEvent {
            key: Key::Left,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state
                .transcript_display
                .pictures
                .preview
                .as_ref()
                .unwrap()
                .current_name(),
            "A.png"
        );
        assert!(
            rt.state
                .transcript_display
                .pictures
                .preview
                .as_ref()
                .unwrap()
                .items[1]
                .unavailable
        );
        http.quiet().await;

        // Post-failure fallback re-verifies and skips a revoked child without fetching it.
        let mut s = rt.state;
        let base = http.backend.base.trim_end_matches('/');
        let src_missing = PictureSource::Http(format!("{base}/child-skip-missing.png").into());
        let fallback_items = vec![
            PreviewItem::new(
                "a".into(),
                "A.png".into(),
                src_a,
                "image/png".into(),
                None,
                PreviewOrigin::Standalone,
            ),
            PreviewItem::new(
                "missing".into(),
                "Missing.png".into(),
                src_missing,
                "image/png".into(),
                None,
                PreviewOrigin::Standalone,
            ),
            PreviewItem::new(
                "child-img".into(),
                "Child.png".into(),
                child_source,
                "image/png".into(),
                Some(Rc::from("child")),
                PreviewOrigin::Tool {
                    tool_key: child_tool_key,
                    index: 0,
                    chain,
                },
            ),
        ];
        enlarge_first(&mut s, fallback_items, "a-enlarge");
        assert!(matches!(
            step_with_authority(&mut s, 1),
            StepOutcome::Pending
        ));
        poll_in_view(&mut s);
        let missing_req = http.accept().await;
        assert!(
            missing_req
                .header
                .starts_with("GET /child-skip-missing.png ")
        );
        missing_req
            .send(
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                &[],
            )
            .await;
        wait(async {
            loop {
                poll_in_view(&mut s);
                if s.transcript_display
                    .pictures
                    .preview
                    .as_ref()
                    .is_some_and(|p| p.pending.is_none())
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        let preview = s.transcript_display.pictures.preview.as_ref().unwrap();
        assert_eq!(preview.current_name(), "A.png");
        assert!(preview.items[1].unavailable);
        assert!(preview.items[2].unavailable);
        http.quiet().await;

        // Stashing the tab releases the open preview and cancels any pending navigation state.
        let stashed = crate::workspace::Cache::take(&mut s);
        stashed.apply(&mut s);
        assert!(!s.transcript_display.pictures.preview_open());
    });
}

#[test]
fn root_source_and_queued_prompt_removal_blocks_late_reads_closes_preview_and_restores_focus() {
    use crate::files::test_http::Http;

    crate::platform::block_on(async {
        let http = Http::new().await;
        let base = http.backend.base.trim_end_matches('/');

        // 1. Real Runtime root attachment deletion closes open preview and restores initial focus.
        let full_user = history::decode_message(&json!({
            "id": "u1",
            "type": "user",
            "text": "Root attachments",
            "files": [
                {"name": "RootA.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(1)},
                {"name": "RootB.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(2)}
            ]
        }))
        .unwrap();
        let trimmed_user = history::decode_message(&json!({
            "id": "u1",
            "type": "user",
            "text": "Root attachments",
            "files": [
                {"name": "RootA.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(1)}
            ]
        }))
        .unwrap();

        let mut rt_state = init();
        rt_state.phase = Phase::Ready;
        rt_state.messages = vec![full_user.into()];
        let mut rt = Runtime::new(
            rt_state,
            |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
            (960.0, 900.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        pump_until(&mut rt, |rt| {
            rt.elements()
                .into_iter()
                .filter_map(|el| el.key)
                .filter(|k| k.ends_with("-enlarge"))
                .count()
                >= 2
        });
        let root_a_key = rt
            .elements()
            .into_iter()
            .filter_map(|el| el.key)
            .find(|k| k.starts_with("u1-file-0-image-") && k.ends_with("-enlarge"))
            .unwrap();
        rt.update(|_, tx| tx.focus(root_a_key.clone(), true));
        rt.frame(1.0 / 60.0);
        send_key(&mut rt, Key::Enter, Mods::default());
        assert!(has_dialog_named(&rt.accessibility_json(), "RootA.png"));
        send_key(&mut rt, Key::Right, Mods::default());
        assert!(has_dialog_named(&rt.accessibility_json(), "RootB.png"));

        // Removing RootB.png from the root message closes preview and returns focus to RootA.png.
        rt.state.messages[0] = trimmed_user.into();
        rt.state.revision += 1;
        send_key(&mut rt, Key::Right, Mods::default());
        assert!(!rt.state.transcript_display.pictures.preview_open());
        assert!(rt.find(attachment::PREVIEW_CLOSE_KEY).is_none());
        assert_eq!(focused_key(&rt).as_deref(), Some(root_a_key.as_str()));

        // Deleting the entire root message closes an open preview on the next poll.
        send_key(&mut rt, Key::Enter, Mods::default());
        assert!(has_dialog_named(&rt.accessibility_json(), "RootA.png"));
        rt.state.messages.clear();
        rt.state.revision += 1;
        assert!(poll_in_view(&mut rt.state));
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.transcript_display.pictures.preview_open());

        // 2. Removed root MessageFile, replaced root Tool, and cancelled/detached QueuedFile
        // never issue late HTTP requests.
        let mut s = init();
        s.phase = Phase::Ready;
        s.transcript_display.pictures.bind(http.backend.clone());

        let remote_msg_url = format!("{base}/removed-root-msg.png");
        let remote_tool_url = format!("{base}/replaced-root-tool.png");
        let remote_queue_url = format!("{base}/cancelled-queued.png");
        let user_with_remote = history::decode_message(&json!({
            "id": "m1",
            "type": "user",
            "text": "Remote root",
            "files": [
                {"name": "A.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(1)},
                {"name": "Gone.png", "mime": "image/png", "source": {"type": "uri", "uri": remote_msg_url}},
                {"name": "C.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(3)}
            ]
        }))
        .unwrap();
        let user_without_remote = history::decode_message(&json!({
            "id": "m1",
            "type": "user",
            "text": "Remote root",
            "files": [
                {"name": "A.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(1)},
                {"name": "Replaced.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(5)},
                {"name": "C.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(3)}
            ]
        }))
        .unwrap();
        let assistant_tool = history::decode_message(&json!({
            "id": "r1",
            "type": "assistant",
            "time": {"completed": 1},
            "content": [{
                "id": "t1",
                "type": "tool",
                "name": "image",
                "state": {
                    "status": "completed",
                    "content": [
                        {"type": "file", "name": "ToolA.png", "mime": "image/png", "uri": format!("data:image/png;base64,{}", tagged_png_b64(1))},
                        {"type": "file", "name": "ToolRemote.png", "mime": "image/png", "uri": remote_tool_url}
                    ]
                }
            }]
        }))
        .unwrap();
        let assistant_tool_replaced = history::decode_message(&json!({
            "id": "r1",
            "type": "assistant",
            "time": {"completed": 1},
            "content": [{
                "id": "t1",
                "type": "tool",
                "name": "image",
                "state": {
                    "status": "completed",
                    "content": [
                        {"type": "file", "name": "ToolA.png", "mime": "image/png", "uri": format!("data:image/png;base64,{}", tagged_png_b64(1))},
                        {"type": "file", "name": "ToolRemote.png", "mime": "image/png", "uri": format!("data:image/png;base64,{}", tagged_png_b64(5))}
                    ]
                }
            }]
        }))
        .unwrap();
        s.messages = vec![user_with_remote.into(), assistant_tool.into()];

        let src_a = PictureSource::Inline(tagged_png_b64(1).into());
        let src_c = PictureSource::Inline(tagged_png_b64(3).into());
        let src_gone = PictureSource::Http(remote_msg_url.into());
        let src_tool_remote = PictureSource::Http(remote_tool_url.into());
        let src_queue_remote = PictureSource::Http(remote_queue_url.into());
        let _lease_a = decode_inline(&mut s, "a", &src_a);
        let _lease_c = decode_inline(&mut s, "c", &src_c);

        // Root MessageFile removed before stepping: skipped with zero HTTP fetch.
        let msg_items = vec![
            PreviewItem::new(
                "a".into(),
                "A.png".into(),
                src_a.clone(),
                "image/png".into(),
                None,
                PreviewOrigin::MessageFile {
                    file_id: "m1-file-0".into(),
                },
            ),
            PreviewItem::new(
                "gone".into(),
                "Gone.png".into(),
                src_gone,
                "image/png".into(),
                None,
                PreviewOrigin::MessageFile {
                    file_id: "m1-file-1".into(),
                },
            ),
            PreviewItem::new(
                "c".into(),
                "C.png".into(),
                src_c,
                "image/png".into(),
                None,
                PreviewOrigin::MessageFile {
                    file_id: "m1-file-2".into(),
                },
            ),
        ];
        enlarge_first(&mut s, msg_items, "a-enlarge");
        s.messages[0] = user_without_remote.into();
        s.revision += 1;
        assert!(matches!(
            step_with_authority(&mut s, 1),
            StepOutcome::Switched { .. }
        ));
        let preview = s.transcript_display.pictures.preview.as_ref().unwrap();
        assert_eq!(preview.current_name(), "C.png");
        assert!(preview.items[1].unavailable);
        assert!(!item_authorized(
            s.transcript_display.messages.visible(&s.messages),
            s.transcript_display.queue.items(),
            s.history_detached,
            &s.transcript_display.children,
            &preview.items[1],
        ));
        http.quiet().await;

        // Root Tool image replaced under the same key while in flight: cancels request cleanly.
        let root_tool_key = tools::tool_key("r1", "t1");
        let tool_items = vec![
            PreviewItem::new(
                "a".into(),
                "ToolA.png".into(),
                src_a.clone(),
                "image/png".into(),
                None,
                PreviewOrigin::Tool {
                    tool_key: root_tool_key.clone(),
                    index: 0,
                    chain: Vec::new(),
                },
            ),
            PreviewItem::new(
                "tool-remote".into(),
                "ToolRemote.png".into(),
                src_tool_remote,
                "image/png".into(),
                None,
                PreviewOrigin::Tool {
                    tool_key: root_tool_key,
                    index: 1,
                    chain: Vec::new(),
                },
            ),
        ];
        enlarge_first(&mut s, tool_items, "tool-a-enlarge");
        assert!(matches!(
            step_with_authority(&mut s, 1),
            StepOutcome::Pending
        ));
        poll_in_view(&mut s);
        let tool_req = http.accept().await;
        assert!(tool_req.header.starts_with("GET /replaced-root-tool.png "));
        s.messages[1] = assistant_tool_replaced.into();
        s.revision += 1;
        assert!(poll_in_view(&mut s));
        tool_req.disconnected().await;
        let preview = s.transcript_display.pictures.preview.as_ref().unwrap();
        assert_eq!(preview.current_name(), "ToolA.png");
        assert!(preview.pending.is_none());
        assert!(preview.items[1].unavailable);
        http.quiet().await;

        // Queued prompt cancellation and detached history close preview with zero HTTP fetches.
        let (queued, queue_items) = queued_pair("q1", "a", src_a, src_queue_remote);
        s.transcript_display
            .queue
            .fixture_set(Some(http.backend.clone()), vec![queued.clone()]);
        s.revision += 1;
        enlarge_first(&mut s, queue_items.clone(), "q1-enlarge");
        s.transcript_display.queue.fixture_set(None, Vec::new());
        s.revision += 1;
        assert!(poll_in_view(&mut s));
        assert!(!s.transcript_display.pictures.preview_open());
        http.quiet().await;

        s.transcript_display
            .queue
            .fixture_set(Some(http.backend.clone()), vec![queued]);
        s.revision += 1;
        enlarge_first(&mut s, queue_items, "q1-enlarge");
        s.history_detached = true;
        assert!(super::preview(&s, true).is_none());
        assert!(poll_in_view(&mut s));
        assert!(!s.transcript_display.pictures.preview_open());
        http.quiet().await;
    });
}

#[test]
fn same_epoch_child_loaded_replacement_closes_preview_in_single_poll_chat_turn() {
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = vec![parent_task_row("p1", "task1")];
    let child_with_image = child_read_page(json!([{
        "type": "file",
        "name": "ChildOnly.png",
        "mime": "image/png",
        "uri": format!("data:image/png;base64,{}", tagged_png_b64(1))
    }]));
    let child_without_image = child_read_page(json!([]));
    let _lease = s
        .transcript_display
        .children
        .install("child", child_with_image);
    assert!(s.transcript_display.children.poll());

    let task_key = tools::tool_key("p1", "task1");
    let step_key = tools::tool_key(&format!("{task_key}-task-steps-child:child:msg"), "read");
    let src = PictureSource::Inline(tagged_png_b64(1).into());
    let chain = super::tool_file_owner(&s, &step_key, 0, "image/png", &src)
        .expect("verified child owner")
        .chain;
    let _img_lease = decode_inline(&mut s, "child-img", &src);
    enlarge_first(
        &mut s,
        vec![PreviewItem::new(
            "child-img".into(),
            "ChildOnly.png".into(),
            src,
            "image/png".into(),
            Some(Rc::from("child")),
            PreviewOrigin::Tool {
                tool_key: step_key,
                index: 0,
                chain,
            },
        )],
        "child-img-enlarge",
    );
    assert!(s.transcript_display.pictures.preview_open());

    // Real drain.rs sequence: Children::poll_and_promote loads a replacement snapshot with the
    // exact same file_epoch before s.revision += 1; one single poll_chat turn closes the preview.
    s.transcript_display
        .children
        .fixture_replace_same_epoch("child", child_without_image);
    assert!(crate::chat::events::poll_chat(&mut s, 4));
    assert!(!s.transcript_display.pictures.preview_open());
    assert!(super::preview(&s, true).is_none());
}

#[test]
fn common_poll_reconciles_queue_removal_deferred_snapshot_and_revert_same_turn() {
    use crate::files::test_http::Http;
    use codenomad_client::inbox::InboxFence;
    use std::sync::{Arc, atomic::AtomicU64};

    crate::platform::block_on(async {
        let http = Http::new().await;
        let base = http.backend.base.trim_end_matches('/');
        let mut s = init();
        s.phase = Phase::Ready;
        s.transcript_display.pictures.bind(http.backend.clone());

        let src_q1 = PictureSource::Inline(tagged_png_b64(1).into());
        let src_remote = PictureSource::Http(format!("{base}/deferred-queued.png").into());
        let _lease = decode_inline(&mut s, "q1-img", &src_q1);
        let (queued, items) = queued_pair("q1", "q1-img", src_q1.clone(), src_remote);
        let mut tx = rune::Tx::default();

        // 1. Real main.rs common poll: poll_chat_for_window runs before queue::poll, then
        // end-of-poll reconcile_preview closes Outcome::Removed in the same turn (no second poll).
        s.transcript_display
            .queue
            .fixture_set(Some(http.backend.clone()), vec![queued.clone()]);
        enlarge_first(&mut s, items.clone(), "q1-enlarge");
        s.transcript_display
            .queue
            .fixture_settle_remove("q1".into());
        assert!(crate::poll(&mut s, 0.0, &mut tx));
        assert!(s.transcript_display.queue.items().is_empty());
        assert!(!s.transcript_display.pictures.preview_open());
        assert!(super::preview(&s, true).is_none());

        // 2. deferred_snapshot removes the queued prompt while a remote queued image is in flight:
        // one crate::poll turn closes pictures.preview and cancels the pending HTTP read.
        s.transcript_display
            .queue
            .fixture_set(Some(http.backend.clone()), vec![queued]);
        enlarge_first(&mut s, items, "q1-enlarge");
        assert!(matches!(
            step_with_authority(&mut s, 1),
            StepOutcome::Pending
        ));
        let _ = crate::poll(&mut s, 0.0, &mut tx);
        let req = http.accept().await;
        assert!(req.header.starts_with("GET /deferred-queued.png "));
        let fence = InboxFence::from_revision(Arc::new(AtomicU64::new(0)), 0);
        s.transcript_display
            .queue
            .fixture_defer_snapshot(Vec::new(), fence);
        assert!(crate::poll(&mut s, 0.0, &mut tx));
        req.disconnected().await;
        assert!(!s.transcript_display.pictures.preview_open());
        assert!(super::preview(&s, true).is_none());

        // 3. A revert boundary hiding an open root attachment cancels an in-flight read and
        // clears pictures.preview (not only presentation) in one crate::poll turn.
        let revert_url = format!("{base}/reverted-root.png");
        let reverted_msg = history::decode_message(&json!({
            "id": "m1",
            "type": "user",
            "text": "Revert target",
            "files": [
                {"name": "A.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(1)},
                {"name": "Remote.png", "mime": "image/png", "source": {"type": "uri", "uri": revert_url}}
            ]
        }))
        .unwrap();
        s.messages = vec![reverted_msg.into()];
        let root_items = vec![
            PreviewItem::new(
                "q1-img".into(),
                "A.png".into(),
                src_q1,
                "image/png".into(),
                None,
                PreviewOrigin::MessageFile {
                    file_id: "m1-file-0".into(),
                },
            ),
            PreviewItem::new(
                "rev-remote".into(),
                "Remote.png".into(),
                PictureSource::Http(revert_url.into()),
                "image/png".into(),
                None,
                PreviewOrigin::MessageFile {
                    file_id: "m1-file-1".into(),
                },
            ),
        ];
        enlarge_first(&mut s, root_items, "a-enlarge");
        assert!(matches!(
            step_with_authority(&mut s, 1),
            StepOutcome::Pending
        ));
        let _ = crate::poll(&mut s, 0.0, &mut tx);
        let rev_req = http.accept().await;
        assert!(rev_req.header.starts_with("GET /reverted-root.png "));
        s.transcript_display
            .messages
            .confirm_revert(Some("m1".into()));
        assert!(crate::poll(&mut s, 0.0, &mut tx));
        rev_req.disconnected().await;
        assert!(!s.transcript_display.pictures.preview_open());
        assert!(super::preview(&s, true).is_none());
        http.quiet().await;
    });
}
