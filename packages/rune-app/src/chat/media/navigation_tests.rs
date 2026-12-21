use super::{
    Pictures,
    full_res::StepOutcome,
    gallery::{ChildOwnerCheck, PreviewItem},
    poll_in_view,
};
use crate::{Phase, State, chat::tools, content::PictureSource, history, init};
use base64::{Engine, engine::general_purpose::STANDARD};
use rune::{Env, Key, KeyEvent, Mods, Runtime, rune_json::Value};
use rune_theme_codenomad::attachment;
use serde_json::json;
use std::{rc::Rc, sync::Arc};

fn tagged_png_bytes(tag: u8) -> Vec<u8> {
    let base = STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAgAAAAECAYAAACzzX7wAAAACXBIWXMAAAPoAAAD6AG1e1JrAAAAEklEQVQImWNQSFjwHx9moL0CAFNzQ+EMxFw9AAAAAElFTkSuQmCC")
        .unwrap();
    let mut out = Vec::with_capacity(base.len() + 15);
    out.extend_from_slice(&base[..base.len() - 12]);
    let payload = [b't', b'E', b'X', b't', b'k', 0, b'0' + tag];
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in &payload {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    out.extend_from_slice(&3u32.to_be_bytes());
    out.extend_from_slice(&payload);
    out.extend_from_slice(&(!crc).to_be_bytes());
    out.extend_from_slice(&base[base.len() - 12..]);
    out
}

fn tagged_png_b64(tag: u8) -> String {
    STANDARD.encode(tagged_png_bytes(tag))
}

fn has_dialog_named(node: &Value, expected: &str) -> bool {
    if node["role"].as_str() == Some("dialog") && node["name"].as_str() == Some(expected) {
        return true;
    }
    node["children"].as_array().is_some_and(|children| {
        children
            .iter()
            .any(|child| has_dialog_named(child, expected))
    })
}

fn send_key(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    for _ in 0..4 {
        rt.update(|s, tx| {
            if crate::chat::events::poll_chat(s, 4) {
                tx.instant();
            }
        });
        rt.frame(1.0 / 60.0);
    }
}

fn pump_until(rt: &mut Runtime<State>, mut done: impl FnMut(&Runtime<State>) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    loop {
        rt.update(|s, tx| {
            if crate::chat::events::poll_chat(s, 4) {
                tx.instant();
            }
        });
        rt.frame(1.0 / 60.0);
        if done(rt) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for media condition: {}",
            rt.accessibility_json()
        );
        std::thread::yield_now();
    }
}

fn focused_key(rt: &Runtime<State>) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key)
}

#[test]
fn user_attachment_group_steps_with_bare_arrows_respects_zoom_and_restores_initial_focus() {
    let user_one = history::decode_message(&json!({
        "id": "u1",
        "type": "user",
        "text": "Three attached images",
        "files": [
            {"id": "f1", "name": "First.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(1)},
            {"id": "fnote", "name": "Notes.txt", "mime": "text/plain", "source": {"type": "uri", "uri": "file:///notes.txt"}},
            {"id": "f2", "name": "Second.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(2)},
            {"id": "f3", "name": "Third.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(3)}
        ]
    }))
    .unwrap();
    let user_two = history::decode_message(&json!({
        "id": "u2",
        "type": "user",
        "text": "Separate message",
        "files": [
            {"id": "fother", "name": "OtherMessage.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(4)}
        ]
    }))
    .unwrap();

    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![user_one.into(), user_two.into()];
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 900.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);

    pump_until(&mut rt, |rt| {
        rt.elements()
            .into_iter()
            .filter_map(|el| el.key)
            .filter(|key| key.ends_with("-enlarge"))
            .count()
            >= 4
    });

    let first_key = rt
        .elements()
        .into_iter()
        .filter_map(|el| el.key)
        .find(|key| key.starts_with("u1-file-0-image-") && key.ends_with("-enlarge"))
        .unwrap();

    // Activate via keyboard Enter on the initial attachment trigger.
    rt.update(|_, tx| tx.focus(first_key.clone(), true));
    rt.frame(1.0 / 60.0);
    send_key(&mut rt, Key::Enter, Mods::default());

    assert!(rt.find(attachment::PREVIEW_CLOSE_KEY).is_some());
    assert!(has_dialog_named(&rt.accessibility_json(), "First.png"));

    // Bare Left at the first image does not wrap or close.
    send_key(&mut rt, Key::Left, Mods::default());
    assert!(rt.find(attachment::PREVIEW_CLOSE_KEY).is_some());
    assert!(has_dialog_named(&rt.accessibility_json(), "First.png"));

    // Bare Right skips Notes.txt and moves to Second.png.
    send_key(&mut rt, Key::Right, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "Second.png"));

    // Zoom in: bare arrows are consumed without changing the image.
    send_key(
        &mut rt,
        Key::Command('='),
        Mods {
            cmd: true,
            ..Mods::default()
        },
    );
    assert!(rt.state.transcript_display.pictures.zoom.owns_escape());
    send_key(&mut rt, Key::Right, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "Second.png"));
    assert!(rt.state.transcript_display.pictures.zoom.owns_escape());
    send_key(&mut rt, Key::Left, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "Second.png"));
    assert!(rt.state.transcript_display.pictures.zoom.owns_escape());

    // First Escape fits zoom without closing the preview.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.find(attachment::PREVIEW_CLOSE_KEY).is_some());
    assert!(!rt.state.transcript_display.pictures.zoom.owns_escape());
    assert!(has_dialog_named(&rt.accessibility_json(), "Second.png"));

    // At fit scale, Right advances to Third.png and stops there (no wrap, no other message).
    send_key(&mut rt, Key::Right, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "Third.png"));
    send_key(&mut rt, Key::Right, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "Third.png"));

    // Modified arrow does not navigate.
    send_key(
        &mut rt,
        Key::Left,
        Mods {
            ctrl: true,
            ..Mods::default()
        },
    );
    assert!(has_dialog_named(&rt.accessibility_json(), "Third.png"));

    // Bare Left returns to Second.png, then Escape closes and restores initial focus to First.png.
    send_key(&mut rt, Key::Left, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "Second.png"));
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.find(attachment::PREVIEW_CLOSE_KEY).is_none());
    assert_eq!(focused_key(&rt).as_deref(), Some(first_key.as_str()));
}

#[test]
fn tool_images_in_same_response_enlarge_by_click_and_keyboard_skip_unavailable_and_collapsed() {
    let reply_one = history::decode_message(&json!({
        "id": "r1",
        "type": "assistant",
        "time": {"completed": 1},
        "content": [
            {
                "id": "c1",
                "type": "tool",
                "name": "image",
                "state": {
                    "status": "completed",
                    "content": [
                        {"type": "file", "name": "ToolA.png", "mime": "image/png", "uri": format!("data:image/png;base64,{}", tagged_png_b64(1))},
                        {"type": "file", "name": "Broken.png", "mime": "image/png", "uri": "data:image/png;base64,PGh0bWw+"},
                        {"type": "file", "name": "report.pdf", "mime": "application/pdf", "uri": "data:application/pdf;base64,JVBERg=="},
                        {"type": "file", "name": "ToolB.png", "mime": "image/png", "uri": format!("data:image/png;base64,{}", tagged_png_b64(2))}
                    ]
                }
            },
            {
                "id": "c2",
                "type": "tool",
                "name": "image",
                "state": {
                    "status": "completed",
                    "content": [
                        {"type": "file", "name": "Collapsed.png", "mime": "image/png", "uri": format!("data:image/png;base64,{}", tagged_png_b64(3))}
                    ]
                }
            },
            {
                "id": "c3",
                "type": "tool",
                "name": "image",
                "state": {
                    "status": "completed",
                    "content": [
                        {"type": "file", "name": "ToolC.png", "mime": "image/png", "uri": format!("data:image/png;base64,{}", tagged_png_b64(4))}
                    ]
                }
            }
        ]
    }))
    .unwrap();
    let reply_two = history::decode_message(&json!({
        "id": "r2",
        "type": "assistant",
        "time": {"completed": 2},
        "content": [
            {
                "id": "c4",
                "type": "tool",
                "name": "image",
                "state": {
                    "status": "completed",
                    "content": [
                        {"type": "file", "name": "NextReply.png", "mime": "image/png", "uri": format!("data:image/png;base64,{}", tagged_png_b64(5))}
                    ]
                }
            }
        ]
    }))
    .unwrap();

    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![reply_one.into(), reply_two.into()];
    crate::chat::actions::Display::toggle(&mut state, &tools::tool_key("r1", "c1"));
    crate::chat::actions::Display::toggle(&mut state, &tools::tool_key("r1", "c3"));
    crate::chat::actions::Display::toggle(&mut state, &tools::tool_key("r2", "c4"));

    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 900.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);

    let tool_a_prefix = format!("{}-image-0-", tools::tool_key("r1", "c1"));
    let tool_b_prefix = format!("{}-image-3-", tools::tool_key("r1", "c1"));
    let tool_c_prefix = format!("{}-image-0-", tools::tool_key("r1", "c3"));
    let next_prefix = format!("{}-image-0-", tools::tool_key("r2", "c4"));

    pump_until(&mut rt, |rt| {
        let keys: Vec<String> = rt.elements().into_iter().filter_map(|el| el.key).collect();
        keys.iter()
            .any(|k| k.starts_with(&tool_a_prefix) && k.ends_with("-enlarge"))
            && keys
                .iter()
                .any(|k| k.starts_with(&tool_b_prefix) && k.ends_with("-enlarge"))
            && keys
                .iter()
                .any(|k| k.starts_with(&tool_c_prefix) && k.ends_with("-enlarge"))
            && keys
                .iter()
                .any(|k| k.starts_with(&next_prefix) && k.ends_with("-enlarge"))
    });

    let tool_a_key = rt
        .elements()
        .into_iter()
        .filter_map(|el| el.key)
        .find(|k| k.starts_with(&tool_a_prefix) && k.ends_with("-enlarge"))
        .unwrap();
    let tool_b_key = rt
        .elements()
        .into_iter()
        .filter_map(|el| el.key)
        .find(|k| k.starts_with(&tool_b_prefix) && k.ends_with("-enlarge"))
        .unwrap();

    // Pointer click opens ToolA.png.
    let (x, y) = rt.find(&tool_a_key).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find(attachment::PREVIEW_CLOSE_KEY).is_some());
    assert!(has_dialog_named(&rt.accessibility_json(), "ToolA.png"));

    // Right skips Broken.png and report.pdf -> ToolB.png, then skips Collapsed.png -> ToolC.png.
    send_key(&mut rt, Key::Right, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "ToolB.png"));
    send_key(&mut rt, Key::Right, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "ToolC.png"));
    // Does not cross into reply_two (NextReply.png).
    send_key(&mut rt, Key::Right, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "ToolC.png"));

    // Escape closes and returns focus to the initial tool image (ToolA.png).
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.find(attachment::PREVIEW_CLOSE_KEY).is_none());
    assert_eq!(focused_key(&rt).as_deref(), Some(tool_a_key.as_str()));

    // Keyboard Space activates ToolB.png and returns focus to ToolB.png on close.
    rt.update(|_, tx| tx.focus(tool_b_key.clone(), true));
    rt.frame(1.0 / 60.0);
    send_key(&mut rt, Key::Text(" ".into()), Mods::default());
    assert!(rt.find(attachment::PREVIEW_CLOSE_KEY).is_some());
    assert!(has_dialog_named(&rt.accessibility_json(), "ToolB.png"));
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.find(attachment::PREVIEW_CLOSE_KEY).is_none());
    assert_eq!(focused_key(&rt).as_deref(), Some(tool_b_key.as_str()));
}

#[test]
fn on_demand_navigation_fetches_only_when_navigated_skips_failed_and_fences_stale_reads() {
    use crate::files::test_http::{Http, wait};

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut pictures = Pictures::default();
        pictures.bind(http.backend.clone());
        let reads = crate::platform::reads::Reads::default();
        let wake: rune::Waker = Arc::new(|| {});

        let src_a = PictureSource::Inline(tagged_png_b64(1).into());
        let src_c = PictureSource::Inline(tagged_png_b64(3).into());
        let base = http.backend.base.trim_end_matches('/');
        let slow_url = format!("{base}/slow.png");
        let fail_url = format!("{base}/missing.png");
        let src_slow = PictureSource::Http(slow_url.into());
        let src_fail = PictureSource::Http(fail_url.into());

        let lease_a = Rc::new(());
        let lease_c = Rc::new(());
        pictures.visibility("a", &src_a, "image/png", None, &lease_a, true);
        pictures.visibility("c", &src_c, "image/png", None, &lease_c, true);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
        while !(pictures.images["a"].settled && pictures.images["c"].settled) {
            assert!(std::time::Instant::now() < deadline);
            pictures.poll(&reads, &wake);
            std::thread::yield_now();
        }

        let items = vec![
            PreviewItem::new(
                "a".into(),
                "A.png".into(),
                src_a.clone(),
                "image/png".into(),
                None,
                None,
            ),
            PreviewItem::new(
                "slow".into(),
                "Slow.png".into(),
                src_slow,
                "image/png".into(),
                None,
                None,
            ),
            PreviewItem::new(
                "c".into(),
                "C.png".into(),
                src_c.clone(),
                "image/png".into(),
                None,
                None,
            ),
        ];
        pictures.enlarge_items(items, 0, "a-enlarge", 0);
        pictures.poll(&reads, &wake);
        // Opening on A.png must not proactively fetch Slow.png.
        http.quiet().await;

        // Stepping right starts an on-demand fetch for Slow.png while keeping A.png displayed.
        assert!(matches!(
            pictures.step_preview(1, 0, &mut |_| true),
            StepOutcome::Pending
        ));
        assert_eq!(pictures.preview.as_ref().unwrap().current_name(), "A.png");
        pictures.poll(&reads, &wake);
        let slow_req = http.accept().await;
        assert!(slow_req.header.starts_with("GET /slow.png "));

        // Reversing direction back to A.png cancels the in-flight request immediately.
        assert!(matches!(
            pictures.step_preview(-1, 0, &mut |_| true),
            StepOutcome::Unchanged
        ));
        assert_eq!(pictures.preview.as_ref().unwrap().current_name(), "A.png");
        assert!(pictures.preview.as_ref().unwrap().pending.is_none());
        slow_req.disconnected().await;

        // Stepping right again starts a fresh fetch, then jumping to C.png cancels it and fences stale reads.
        assert!(matches!(
            pictures.step_preview(1, 0, &mut |_| true),
            StepOutcome::Pending
        ));
        pictures.poll(&reads, &wake);
        let slow_req = http.accept().await;
        assert!(slow_req.header.starts_with("GET /slow.png "));
        assert!(matches!(
            pictures.step_preview(1, 0, &mut |_| true),
            StepOutcome::Switched { .. }
        ));
        assert_eq!(pictures.preview.as_ref().unwrap().current_name(), "C.png");
        slow_req.disconnected().await;
        for _ in 0..8 {
            pictures.poll(&reads, &wake);
            tokio::task::yield_now().await;
        }
        assert_eq!(pictures.preview.as_ref().unwrap().current_name(), "C.png");
        assert!(pictures.preview.as_ref().unwrap().pending.is_none());

        // Visible entry already fetching in `images` must not trigger a duplicate HTTP fetch on navigation.
        let shared_url = format!("{base}/shared.png");
        let src_shared = PictureSource::Http(shared_url.into());
        let lease_shared = Rc::new(());
        pictures.visibility(
            "shared",
            &src_shared,
            "image/png",
            None,
            &lease_shared,
            true,
        );
        pictures.poll(&reads, &wake);
        let shared_req = http.accept().await;
        assert!(shared_req.header.starts_with("GET /shared.png "));
        let shared_items = vec![
            PreviewItem::new(
                "a".into(),
                "A.png".into(),
                src_a.clone(),
                "image/png".into(),
                None,
                None,
            ),
            PreviewItem::new(
                "shared".into(),
                "Shared.png".into(),
                src_shared,
                "image/png".into(),
                None,
                None,
            ),
        ];
        pictures.enlarge_items(shared_items, 0, "a-enlarge", 0);
        assert!(matches!(
            pictures.step_preview(1, 0, &mut |_| true),
            StepOutcome::Pending
        ));
        pictures.poll(&reads, &wake);
        http.quiet().await;
        let shared_png = tagged_png_bytes(5);
        shared_req
            .send(
                &format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    shared_png.len()
                ),
                &shared_png,
            )
            .await;
        wait(async {
            loop {
                pictures.poll(&reads, &wake);
                if pictures.preview.as_ref().unwrap().current_name() == "Shared.png" {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;

        // Unavailable remote item skips cleanly to C.png and stays skipped when stepping back.
        let items = vec![
            PreviewItem::new(
                "a".into(),
                "A.png".into(),
                src_a,
                "image/png".into(),
                None,
                None,
            ),
            PreviewItem::new(
                "fail".into(),
                "Missing.png".into(),
                src_fail,
                "image/png".into(),
                None,
                None,
            ),
            PreviewItem::new(
                "c".into(),
                "C.png".into(),
                src_c,
                "image/png".into(),
                None,
                None,
            ),
        ];
        pictures.enlarge_items(items, 0, "a-enlarge", 0);
        assert!(matches!(
            pictures.step_preview(1, 0, &mut |_| true),
            StepOutcome::Pending
        ));
        pictures.poll(&reads, &wake);
        let fail_req = http.accept().await;
        assert!(fail_req.header.starts_with("GET /missing.png "));
        fail_req
            .send(
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                &[],
            )
            .await;
        wait(async {
            loop {
                pictures.poll(&reads, &wake);
                if pictures.preview.as_ref().unwrap().current_name() == "C.png" {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(pictures.preview.as_ref().unwrap().items[1].unavailable);
        assert!(matches!(
            pictures.step_preview(-1, 0, &mut |_| true),
            StepOutcome::Switched { .. }
        ));
        assert_eq!(pictures.preview.as_ref().unwrap().current_name(), "A.png");
        http.quiet().await;
    });
}

#[test]
fn unverified_and_revoked_child_images_are_never_fetched_and_tab_stash_cancels_pending() {
    use crate::files::test_http::Http;

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut s = init();
        s.phase = Phase::Ready;
        s.transcript_display.pictures.bind(http.backend.clone());

        let uri = format!(
            "/api/workspaces/owned/session-media/child/msg/0/0/{}",
            "b".repeat(64)
        );
        let parent_row = history::decode_message(&json!({
            "id": "p1",
            "type": "assistant",
            "time": {"completed": 1},
            "content": [{
                "id": "task1",
                "type": "tool",
                "name": "task",
                "state": {"status": "completed", "metadata": {"sessionId": "child"}}
            }]
        }))
        .unwrap();
        s.messages = vec![parent_row.into()];

        let child_page = history::decode(json!({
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
                    "state": {
                        "status": "completed",
                        "content": [{"type": "file", "mime": "image/png", "uri": uri}]
                    }
                }]
            }]
        }))
        .unwrap();
        let _lease = s.transcript_display.children.install("child", child_page);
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
        let child_source = match &steps[0].1.pictures[0].source {
            source @ PictureSource::Deferred(_) => source.clone(),
            other => panic!("expected deferred child source, got {other:?}"),
        };
        let owner = super::tool_file_owner(&s, &child_tool_key, 0, "image/png", &child_source)
            .expect("verified child owner");
        let chain = owner.chain;

        // Ready parent inline image + failing remote image + verified child deferred image.
        let src_parent = PictureSource::Inline(tagged_png_b64(1).into());
        let base = http.backend.base.trim_end_matches('/');
        let src_missing = PictureSource::Http(format!("{base}/child-skip-missing.png").into());
        let lease_p = Rc::new(());
        s.transcript_display.pictures.visibility(
            "parent",
            &src_parent,
            "image/png",
            None,
            &lease_p,
            true,
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
        while !s.transcript_display.pictures.images["parent"].settled {
            assert!(std::time::Instant::now() < deadline);
            s.transcript_display.pictures.poll(&s.reads, &s.wake);
            std::thread::yield_now();
        }

        let child_source_for_tool = child_source.clone();
        let child_tool_key_for_tool = child_tool_key.clone();
        let items = vec![
            PreviewItem::new(
                "parent".into(),
                "Parent.png".into(),
                src_parent,
                "image/png".into(),
                None,
                None,
            ),
            PreviewItem::new(
                "missing".into(),
                "Missing.png".into(),
                src_missing,
                "image/png".into(),
                None,
                None,
            ),
            PreviewItem::new(
                "child-img".into(),
                "Child.png".into(),
                child_source,
                "image/png".into(),
                Some(Rc::from("child")),
                Some(ChildOwnerCheck {
                    tool_key: child_tool_key,
                    index: 0,
                    chain,
                }),
            ),
        ];
        s.transcript_display
            .pictures
            .enlarge_items(items, 0, "parent-enlarge", s.revision);

        // Step right onto Missing.png, then revoke child verification before Missing.png fails:
        // advancing after failure must re-verify and skip the revoked child item without fetching it.
        assert!(matches!(
            s.transcript_display
                .pictures
                .step_preview(1, s.revision, &mut |_| true),
            StepOutcome::Pending
        ));
        poll_in_view(&mut s);
        let missing_req = http.accept().await;
        assert!(
            missing_req
                .header
                .starts_with("GET /child-skip-missing.png ")
        );
        s.transcript_display.children.clear();
        missing_req
            .send(
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                &[],
            )
            .await;
        crate::files::test_http::wait(async {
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
        assert_eq!(preview.current_name(), "Parent.png");
        assert!(preview.items[1].unavailable);
        assert!(preview.items[2].unavailable);
        http.quiet().await;

        // Rendering unverified child deferred, inline and HTTP images via `media::tool`
        // keeps all three unavailable with no enlarge triggers and no requests.
        let unverified = vec![
            crate::content::Picture {
                name: Some("UnverifiedDeferred.png".into()),
                mime: "image/png".into(),
                source: child_source_for_tool,
            },
            crate::content::Picture {
                name: Some("UnverifiedInline.png".into()),
                mime: "image/png".into(),
                source: PictureSource::Inline(tagged_png_b64(2).into()),
            },
            crate::content::Picture {
                name: Some("UnverifiedHttp.png".into()),
                mime: "image/png".into(),
                source: PictureSource::Http(format!("{base}/unverified-child.png").into()),
            },
        ];
        let mut unverified_rt = Runtime::new(
            (s, child_tool_key_for_tool, unverified),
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

        // Stashing the tab releases the open preview and cancels any pending navigation state.
        let mut s = unverified_rt.state.0;
        let stashed = crate::workspace::Cache::take(&mut s);
        stashed.apply(&mut s);
        assert!(!s.transcript_display.pictures.preview_open());
    });
}
