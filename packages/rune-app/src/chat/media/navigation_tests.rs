use super::{
    HoverPreview, Pictures,
    full_res::StepOutcome,
    gallery::{AuthorityStamp, PreviewItem, PreviewOrigin},
};
use crate::{Phase, State, chat::tools, content::PictureSource, history, init};
use base64::{Engine, engine::general_purpose::STANDARD};
use rune::{Env, Key, KeyEvent, Mods, Runtime, rune_json::Value};
use rune_theme_codenomad::attachment;
use serde_json::json;
use std::{rc::Rc, sync::Arc};

pub(super) fn tagged_png_bytes(tag: u8) -> Vec<u8> {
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

pub(super) fn tagged_png_b64(tag: u8) -> String {
    STANDARD.encode(tagged_png_bytes(tag))
}

pub(super) fn has_dialog_named(node: &Value, expected: &str) -> bool {
    if node["role"].as_str() == Some("dialog") && node["name"].as_str() == Some(expected) {
        return true;
    }
    node["children"].as_array().is_some_and(|children| {
        children
            .iter()
            .any(|child| has_dialog_named(child, expected))
    })
}

pub(super) fn send_key(rt: &mut Runtime<State>, key: Key, mods: Mods) {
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

pub(super) fn pump_until(rt: &mut Runtime<State>, mut done: impl FnMut(&Runtime<State>) -> bool) {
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

pub(super) fn focused_key(rt: &Runtime<State>) -> Option<String> {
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
    crate::chat::actions::Display::set_expanded(&mut state, &tools::tool_key("r1", "c1"), true);
    crate::chat::actions::Display::set_expanded(&mut state, &tools::tool_key("r1", "c3"), true);
    crate::chat::actions::Display::set_expanded(&mut state, &tools::tool_key("r2", "c4"), true);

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
                PreviewOrigin::Standalone,
            ),
            PreviewItem::new(
                "slow".into(),
                "Slow.png".into(),
                src_slow,
                "image/png".into(),
                None,
                PreviewOrigin::Standalone,
            ),
            PreviewItem::new(
                "c".into(),
                "C.png".into(),
                src_c.clone(),
                "image/png".into(),
                None,
                PreviewOrigin::Standalone,
            ),
        ];
        pictures.enlarge_items(items, 0, "a-enlarge", AuthorityStamp::default());
        pictures.poll(&reads, &wake);
        // Opening on A.png must not proactively fetch Slow.png.
        http.quiet().await;

        // Stepping right starts an on-demand fetch for Slow.png while keeping A.png displayed.
        assert!(matches!(
            pictures.step_preview(1, AuthorityStamp::default(), &mut |_| true),
            StepOutcome::Pending
        ));
        assert_eq!(pictures.preview.as_ref().unwrap().current_name(), "A.png");
        pictures.poll(&reads, &wake);
        let slow_req = http.accept().await;
        assert!(slow_req.header.starts_with("GET /slow.png "));

        // Reversing direction back to A.png cancels the in-flight request immediately.
        assert!(matches!(
            pictures.step_preview(-1, AuthorityStamp::default(), &mut |_| true),
            StepOutcome::Unchanged
        ));
        assert_eq!(pictures.preview.as_ref().unwrap().current_name(), "A.png");
        assert!(pictures.preview.as_ref().unwrap().pending.is_none());
        slow_req.disconnected().await;

        // Stepping right again starts a fresh fetch, then jumping to C.png cancels it and fences stale reads.
        assert!(matches!(
            pictures.step_preview(1, AuthorityStamp::default(), &mut |_| true),
            StepOutcome::Pending
        ));
        pictures.poll(&reads, &wake);
        let slow_req = http.accept().await;
        assert!(slow_req.header.starts_with("GET /slow.png "));
        assert!(matches!(
            pictures.step_preview(1, AuthorityStamp::default(), &mut |_| true),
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
                PreviewOrigin::Standalone,
            ),
            PreviewItem::new(
                "shared".into(),
                "Shared.png".into(),
                src_shared,
                "image/png".into(),
                None,
                PreviewOrigin::Standalone,
            ),
        ];
        pictures.enlarge_items(shared_items, 0, "a-enlarge", AuthorityStamp::default());
        assert!(matches!(
            pictures.step_preview(1, AuthorityStamp::default(), &mut |_| true),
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
                PreviewOrigin::Standalone,
            ),
            PreviewItem::new(
                "fail".into(),
                "Missing.png".into(),
                src_fail,
                "image/png".into(),
                None,
                PreviewOrigin::Standalone,
            ),
            PreviewItem::new(
                "c".into(),
                "C.png".into(),
                src_c,
                "image/png".into(),
                None,
                PreviewOrigin::Standalone,
            ),
        ];
        pictures.enlarge_items(items, 0, "a-enlarge", AuthorityStamp::default());
        assert!(matches!(
            pictures.step_preview(1, AuthorityStamp::default(), &mut |_| true),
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
            pictures.step_preview(-1, AuthorityStamp::default(), &mut |_| true),
            StepOutcome::Switched { .. }
        ));
        assert_eq!(pictures.preview.as_ref().unwrap().current_name(), "A.png");
        http.quiet().await;
    });
}

#[test]
fn hebrew_rtl_attachment_group_uses_left_to_advance_right_to_step_back_and_restores_focus() {
    let user = history::decode_message(&json!({
        "id": "u1",
        "type": "user",
        "text": "תמונות מצורפות",
        "files": [
            {"id": "f1", "name": "First.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(1)},
            {"id": "f2", "name": "Second.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(2)},
            {"id": "f3", "name": "Third.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(3)}
        ]
    }))
    .unwrap();

    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![user.into()];
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("he", || crate::view(s, cx)),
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
            >= 3
    });

    let first_key = rt
        .elements()
        .into_iter()
        .filter_map(|el| el.key)
        .find(|key| key.starts_with("u1-file-0-image-") && key.ends_with("-enlarge"))
        .unwrap();

    rt.update(|_, tx| tx.focus(first_key.clone(), true));
    rt.frame(1.0 / 60.0);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "First.png"));

    // In Hebrew (RTL), Right steps backward (does not wrap at First.png) and Left advances.
    send_key(&mut rt, Key::Right, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "First.png"));
    send_key(&mut rt, Key::Left, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "Second.png"));

    // While zoomed, both bare Left and Right are consumed without changing the image.
    send_key(
        &mut rt,
        Key::Command('='),
        Mods {
            cmd: true,
            ..Mods::default()
        },
    );
    assert!(rt.state.transcript_display.pictures.zoom.owns_escape());
    send_key(&mut rt, Key::Left, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "Second.png"));
    send_key(&mut rt, Key::Right, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "Second.png"));
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.transcript_display.pictures.zoom.owns_escape());
    assert!(has_dialog_named(&rt.accessibility_json(), "Second.png"));

    // At fit scale, Left advances to Third.png and stops, Right returns to Second.png.
    send_key(&mut rt, Key::Left, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "Third.png"));
    send_key(&mut rt, Key::Left, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "Third.png"));
    send_key(&mut rt, Key::Right, Mods::default());
    assert!(has_dialog_named(&rt.accessibility_json(), "Second.png"));

    // Escape closes and restores initial focus to First.png.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.find(attachment::PREVIEW_CLOSE_KEY).is_none());
    assert_eq!(focused_key(&rt).as_deref(), Some(first_key.as_str()));
}

#[test]
fn pending_selection_and_show_launcher_cancel_gallery_reads_and_prevent_reappearing() {
    use crate::files::test_http::Http;

    crate::platform::block_on(async {
        let http = Http::new().await;
        let base = http.backend.base.trim_end_matches('/');
        let slow_url = format!("{base}/switch-slow.png");
        let msg = history::decode_message(&json!({
            "id": "m1",
            "type": "user",
            "text": "Session A images",
            "files": [
                {"name": "A.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(1)},
                {"name": "Slow.png", "mime": "image/png", "source": {"type": "uri", "uri": slow_url}}
            ]
        }))
        .unwrap();

        let mut s = init();
        s.phase = Phase::Ready;
        s.screen = crate::screen::Screen::Chat {
            launcher: Some(Box::new(crate::launcher::Launcher::fixture())),
        };
        s.transcript_display.pictures.bind(http.backend.clone());
        s.messages = vec![msg.into()];

        let src_a = PictureSource::Inline(tagged_png_b64(1).into());
        let src_slow = PictureSource::Http(slow_url.into());
        let lease_a = Rc::new(());
        s.transcript_display
            .pictures
            .visibility("a", &src_a, "image/png", None, &lease_a, true);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
        while !s.transcript_display.pictures.images["a"].settled {
            assert!(std::time::Instant::now() < deadline);
            s.transcript_display.pictures.poll(&s.reads, &s.wake);
            std::thread::yield_now();
        }

        let items = vec![
            PreviewItem::new(
                "a".into(),
                "A.png".into(),
                src_a,
                "image/png".into(),
                None,
                PreviewOrigin::MessageFile {
                    file_id: "m1-file-0".into(),
                },
            ),
            PreviewItem::new(
                "slow".into(),
                "Slow.png".into(),
                src_slow.clone(),
                "image/png".into(),
                None,
                PreviewOrigin::MessageFile {
                    file_id: "m1-file-1".into(),
                },
            ),
        ];

        // 1. Entering pending_selection cancels active gallery fetches, clears overlays, preserves
        // decoded thumbnails, and blocks new reads for session A while waiting for session B.
        let stamp = AuthorityStamp::capture(&s);
        s.transcript_display
            .pictures
            .enlarge_items(items.clone(), 0, "a-enlarge", stamp);
        assert!(matches!(
            s.transcript_display
                .pictures
                .step_preview(1, stamp, &mut |_| true),
            StepOutcome::Pending
        ));
        let mut tx = rune::Tx::default();
        let _ = crate::poll(&mut s, 0.0, &mut tx);
        let slow_req = http.accept().await;
        assert!(slow_req.header.starts_with("GET /switch-slow.png "));
        s.transcript_display.pictures.hover = Some(HoverPreview::new("a", "a", "A.png"));

        crate::launcher::fixture_pending_selection(&mut s, "b", "Session B");
        assert!(super::preview(&s, true).is_none());
        let _ = crate::poll(&mut s, 0.0, &mut tx);
        slow_req.disconnected().await;
        assert!(!s.transcript_display.pictures.preview_open());
        assert!(s.transcript_display.pictures.hover.is_none());
        assert!(s.transcript_display.pictures.full_res.is_none());
        assert!(s.transcript_display.pictures.images["a"].image.is_some());
        let extra_lease = Rc::new(());
        s.transcript_display.pictures.visibility(
            "extra",
            &src_slow,
            "image/png",
            None,
            &extra_lease,
            true,
        );
        assert!(!super::poll_in_view(&mut s));
        let _ = crate::poll(&mut s, 0.0, &mut tx);
        http.quiet().await;
        drop(extra_lease);

        // Returning to Chat without selecting B must not resurrect the dismissed gallery.
        s.screen = crate::screen::Screen::Chat {
            launcher: Some(Box::new(crate::launcher::Launcher::fixture())),
        };
        assert!(!s.transcript_display.pictures.preview_open());

        // 2. show_launcher cancels active gallery reads immediately via renew_scope, keeps
        // thumbnails intact, and returning via show_chat does not reopen the old gallery.
        let stamp = AuthorityStamp::capture(&s);
        s.transcript_display
            .pictures
            .enlarge_items(items, 0, "a-enlarge", stamp);
        assert!(matches!(
            s.transcript_display
                .pictures
                .step_preview(1, stamp, &mut |_| true),
            StepOutcome::Pending
        ));
        let _ = crate::poll(&mut s, 0.0, &mut tx);
        let slow_req = http.accept().await;
        assert!(slow_req.header.starts_with("GET /switch-slow.png "));
        s.transcript_display.pictures.hover = Some(HoverPreview::new("a", "a", "A.png"));

        s.show_launcher();
        slow_req.disconnected().await;
        assert!(!s.transcript_display.pictures.preview_open());
        assert!(s.transcript_display.pictures.hover.is_none());
        assert!(s.transcript_display.pictures.full_res.is_none());
        assert!(s.transcript_display.pictures.images["a"].image.is_some());
        let _ = crate::poll(&mut s, 0.0, &mut tx);
        http.quiet().await;

        s.show_chat();
        assert!(!s.transcript_display.pictures.preview_open());
        assert!(super::preview(&s, true).is_none());
        assert!(s.transcript_display.pictures.images["a"].image.is_some());
        http.quiet().await;
    });
}

#[test]
fn reconcile_preview_starts_full_res_upgrade_same_pass_when_revoked_pending_promotes_thumbnail() {
    use crate::files::test_http::{Http, wait};

    crate::platform::block_on(async {
        let http = Http::new().await;
        let base = http.backend.base.trim_end_matches('/');
        let revoked_url = format!("{base}/revoked-mid.png");
        let fallback_url = format!("{base}/fallback-full.png");
        let big_png =
            rune_theme_codenomad::automation::encode_png_bytes(128, 64, &vec![255u8; 128 * 64 * 4])
                .unwrap();

        let msg_initial = history::decode_message(&json!({
            "id": "m1",
            "type": "user",
            "text": "Fallback upgrade",
            "files": [
                {"name": "A.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(1)},
                {"name": "Revoked.png", "mime": "image/png", "source": {"type": "uri", "uri": revoked_url}},
                {"name": "FallbackThumb.png", "mime": "image/png", "source": {"type": "uri", "uri": fallback_url}}
            ]
        }))
        .unwrap();
        let msg_revoked = history::decode_message(&json!({
            "id": "m1",
            "type": "user",
            "text": "Fallback upgrade",
            "files": [
                {"name": "A.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(1)},
                {"name": "Replaced.png", "mime": "image/png", "source": {"type": "inline"}, "data": tagged_png_b64(5)},
                {"name": "FallbackThumb.png", "mime": "image/png", "source": {"type": "uri", "uri": fallback_url}}
            ]
        }))
        .unwrap();

        let mut s = init();
        s.phase = Phase::Ready;
        s.transcript_display.pictures.bind(http.backend.clone());
        s.messages = vec![msg_initial.into()];

        let src_a = PictureSource::Inline(tagged_png_b64(1).into());
        let src_revoked = PictureSource::Http(revoked_url.into());
        let src_thumb = PictureSource::Http(fallback_url.into());
        let lease_a = Rc::new(());
        let lease_thumb = Rc::new(());
        s.transcript_display
            .pictures
            .visibility("a", &src_a, "image/png", None, &lease_a, true);
        s.transcript_display.pictures.visibility_with_scale(
            "thumb",
            &src_thumb,
            "image/png",
            None,
            &lease_thumb,
            true,
            Some(super::THUMBNAIL_MAX_EDGE),
        );
        s.transcript_display.pictures.poll(&s.reads, &s.wake);
        let thumb_req = http.accept().await;
        assert!(thumb_req.header.starts_with("GET /fallback-full.png "));
        thumb_req
            .send(
                &format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    big_png.len()
                ),
                &big_png,
            )
            .await;
        wait(async {
            loop {
                s.transcript_display.pictures.poll(&s.reads, &s.wake);
                if s.transcript_display.pictures.images["a"].settled
                    && s.transcript_display.pictures.images["thumb"].settled
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(
            attachment::decoded_size(
                s.transcript_display.pictures.images["thumb"]
                    .image
                    .as_ref()
                    .unwrap()
            ),
            Some([64, 32])
        );

        let items = vec![
            PreviewItem::new(
                "a".into(),
                "A.png".into(),
                src_a,
                "image/png".into(),
                None,
                PreviewOrigin::MessageFile {
                    file_id: "m1-file-0".into(),
                },
            ),
            PreviewItem::new(
                "revoked".into(),
                "Revoked.png".into(),
                src_revoked,
                "image/png".into(),
                None,
                PreviewOrigin::MessageFile {
                    file_id: "m1-file-1".into(),
                },
            ),
            PreviewItem::new(
                "thumb".into(),
                "FallbackThumb.png".into(),
                src_thumb,
                "image/png".into(),
                None,
                PreviewOrigin::MessageFile {
                    file_id: "m1-file-2".into(),
                },
            ),
        ];
        let stamp = AuthorityStamp::capture(&s);
        s.transcript_display
            .pictures
            .enlarge_items(items, 0, "a-enlarge", stamp);
        assert!(matches!(
            s.transcript_display
                .pictures
                .step_preview(1, stamp, &mut |_| true),
            StepOutcome::Pending
        ));
        super::poll_in_view(&mut s);
        let revoked_req = http.accept().await;
        assert!(revoked_req.header.starts_with("GET /revoked-mid.png "));

        // Revoke Revoked.png, then run end-of-poll reconcile_preview once: it cancels Revoked.png,
        // promotes FallbackThumb.png, and immediately starts the full-res upgrade in the same pass.
        s.messages[0] = msg_revoked.into();
        s.revision += 1;
        assert!(super::reconcile_preview(&mut s));
        revoked_req.disconnected().await;
        assert_eq!(
            s.transcript_display
                .pictures
                .preview
                .as_ref()
                .unwrap()
                .current_name(),
            "FallbackThumb.png"
        );
        let upgrade_req = http.accept().await;
        assert!(upgrade_req.header.starts_with("GET /fallback-full.png "));

        // A follow-up poll_in_view must not start a duplicate upgrade request.
        super::poll_in_view(&mut s);
        http.quiet().await;

        upgrade_req
            .send(
                &format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    big_png.len()
                ),
                &big_png,
            )
            .await;
        wait(async {
            loop {
                super::poll_in_view(&mut s);
                if s.transcript_display
                    .pictures
                    .preview
                    .as_ref()
                    .and_then(|p| attachment::decoded_size(&p.image))
                    == Some([128, 64])
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        http.quiet().await;
    });
}
