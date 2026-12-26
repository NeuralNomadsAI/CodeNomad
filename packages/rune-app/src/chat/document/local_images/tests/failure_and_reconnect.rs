use super::*;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn replacing_failed_local_image_while_visible_recovers_in_short_and_memoized_prose() {
    // Valid PNG magic + 1x1 IHDR so `PictureSource::inline` admits it, followed by truncated IDAT
    // so decoding settles to `LocalImageState::Failed`.
    const CORRUPT_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8";
    for long_prose in [false, true] {
        let padding = if long_prose {
            format!("{}\n\n", "padding text ".repeat(900))
        } else {
            String::new()
        };
        let prose_text = format!("{padding}![Corrupt `inner` chart](/tmp/out.png)");
        let bad_tool = history::decode_message(&json!({
            "id":"m1","type":"assistant","time":{"completed":1},
            "content":[{
                "type":"tool","id":"call-bad","name":"read",
                "state":{
                    "status":"completed",
                    "input":{"filePath":"/tmp/out.png"},
                    "content":[{"type":"file","filename":"/tmp/out.png","mime":"image/png","uri":format!("data:image/png;base64,{CORRUPT_PNG}")}]
                }
            }]
        }))
        .unwrap();
        let prose_msg = history::decode_message(&json!({
            "id":"m2","type":"assistant","time":{"completed":2},
            "content":[{"type":"text","text":prose_text}]
        }))
        .unwrap();
        let mut state = init();
        state.phase = Phase::Ready;
        state.messages = vec![bad_tool.into(), prose_msg.into()];
        let mut rt = Runtime::new(
            state,
            |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
            (800.0, 500.0),
            Env::new(false, 1.0),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            rt.update(|s, tx| {
                if crate::chat::events::poll_chat(s, 4) {
                    tx.instant();
                }
            });
            rt.frame(1.0 / 60.0);
            let mut failed = false;
            rt.update(|s, _| {
                failed = matches!(
                    s.transcript_display
                        .pictures
                        .local_slot(
                            "fragment-m2:0-local-image-0",
                            &PictureSource::Inline(CORRUPT_PNG.into()),
                            "image/png",
                        )
                        .3,
                    LocalImageState::Failed
                );
            });
            if failed {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "failed image did not settle (long={long_prose})"
            );
            std::thread::yield_now();
        }
        // Extra frames must keep the failed lease settled without re-queuing.
        for _ in 0..4 {
            rt.update(|s, tx| {
                if crate::chat::events::poll_chat(s, 4) {
                    tx.instant();
                }
            });
            rt.frame(1.0 / 60.0);
        }
        rt.update(|s, _| {
            assert!(
                matches!(
                    s.transcript_display
                        .pictures
                        .local_slot(
                            "fragment-m2:0-local-image-0",
                            &PictureSource::Inline(CORRUPT_PNG.into()),
                            "image/png",
                        )
                        .3,
                    LocalImageState::Failed
                ),
                "retained failure lease must keep entry settled (long={long_prose})"
            );
        });
        // Failed matched image must fall back to searchable plain text, not an image block,
        // and paint `history-search-match` even when alt text contains inline code.
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Corrupt inner chart"), "{tree}");
        assert_eq!(tree.matches("\"role\":\"image\"").count(), 0, "{tree}");
        rt.update(|s, tx| {
            let terms = vec!["Corrupt inner".into()];
            let query = rune_theme_codenomad::timeline::search::Query {
                terms: &terms,
                ranked: false,
                active: true,
                claimed: None,
            };
            assert!(
                super::super::super::bounded_prose_matches(
                    s,
                    "fragment-m2:0",
                    &prose_text,
                    super::super::super::PROSE_LIMIT,
                    Conversation::Root,
                    query,
                ),
                "settled failed fallback text must match prose search (long={long_prose})"
            );
            let hit = codenomad_client::search::Hit {
                session: "s".into(),
                message: "m2".into(),
                role: "assistant".into(),
                part: 0,
                kind: codenomad_client::search::Kind::Text,
                excerpt: String::new(),
            };
            s.transcript_display.search_highlight = Some(crate::chat::search_hit::SearchHit::new(
                &hit,
                "Corrupt inner",
                false,
            ));
            tx.instant();
        });
        rt.frame(1.0 / 60.0);
        assert!(
            rt.find("history-search-match").is_some(),
            "settled failed fallback with inline code must paint history-search-match (long={long_prose})"
        );
        rt.update(|s, tx| {
            s.transcript_display.search_highlight = None;
            tx.instant();
        });

        // Replace the failed image with a valid later completed tool at the same path while visible.
        let good_tool = history::decode_message(&json!({
            "id":"m3","type":"assistant","time":{"completed":3},
            "content":[{
                "type":"tool","id":"call-good","name":"read",
                "state":{
                    "status":"completed",
                    "input":{"filePath":"/tmp/out.png"},
                    "content":[{"type":"file","filename":"/tmp/out.png","mime":"image/png","uri":format!("data:image/png;base64,{PNG_A}")}]
                }
            }]
        }))
        .unwrap();
        rt.update(|s, tx| {
            s.messages.push(good_tool.into());
            tx.instant();
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            rt.update(|s, tx| {
                if crate::chat::events::poll_chat(s, 4) {
                    tx.instant();
                }
            });
            rt.frame(1.0 / 60.0);
            let tree = rt.accessibility_json().to_string();
            if tree.matches("\"role\":\"image\"").count() == 1 {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "replacement image stayed stuck on alt text (long={long_prose}): {tree}"
            );
            std::thread::yield_now();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn offscreen_failed_image_is_not_requeued_on_reconnect_while_other_prose_stays_visible() {
    let tool_msg = history::decode_message(&json!({
        "id":"m1","type":"assistant","time":{"completed":1},
        "content":[{
            "type":"tool","id":"call-http","name":"read",
            "state":{
                "status":"completed",
                "input":{"filePath":"/tmp/net.png"},
                "content":[{"type":"file","filename":"/tmp/net.png","mime":"image/png","uri":"https://127.0.0.1:1/net.png"}]
            }
        }]
    }))
    .unwrap();
    let short_prose = history::decode_message(&json!({
        "id":"m2","type":"assistant","time":{"completed":2},
        "content":[{"type":"text","text":"![Offscreen failed](/tmp/net.png)"}]
    }))
    .unwrap();
    let source = PictureSource::Http("https://127.0.0.1:1/net.png".into());
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![tool_msg.into(), short_prose.into()];
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (800.0, 320.0),
        Env::new(false, 1.0),
    );
    // Let the visible HTTP image fail and settle first.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        rt.update(|s, tx| {
            if crate::chat::events::poll_chat(s, 4) {
                tx.instant();
            }
        });
        rt.frame(1.0 / 60.0);
        let mut failed = false;
        let origin = Some(candidate_origin("m1", "call-http", 0));
        rt.update(|s, _| {
            failed = matches!(
                s.transcript_display
                    .pictures
                    .local_slot_for("fragment-m2:0-local-image-0", &source, "image/png", origin)
                    .3,
                LocalImageState::Failed
            );
        });
        if failed {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "http failure did not settle"
        );
        std::thread::yield_now();
    }
    // Grow the message tail so the failed image moves offscreen while the rest of the message
    // remains visible in the stick-bottom viewport.
    let spacer = "visible tail line\n\n".repeat(120);
    let tall_prose = history::decode_message(&json!({
        "id":"m2","type":"assistant","time":{"completed":2},
        "content":[{"type":"text","text":format!("![Offscreen failed](/tmp/net.png)\n\n{spacer}")}]
    }))
    .unwrap();
    rt.update(|s, tx| {
        s.messages[1] = tall_prose.into();
        tx.instant();
    });
    for _ in 0..4 {
        rt.update(|s, tx| {
            if crate::chat::events::poll_chat(s, 4) {
                tx.instant();
            }
        });
        rt.frame(1.0 / 60.0);
    }
    // Reconnect while the failed image is offscreen and the tail of m2 is visible:
    // the offscreen failed image must NOT be re-queued.
    rt.update(|s, _| {
        let bounds = s.tool_diff_preferences.history_bounds.get();
        let origin = Some(candidate_origin("m1", "call-http", 0));
        s.transcript_display
            .pictures
            .retry_interrupted_in_view(&s.transcript_display.tool_clock, bounds);
        assert!(
            !s.transcript_display.pictures.local_visible_or_queued_for(
                "fragment-m2:0-local-image-0",
                &source,
                "image/png",
                origin,
                &s.transcript_display.tool_clock,
                bounds,
            ),
            "offscreen failed image must stay unqueued across reconnect while tail prose is visible"
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn clipped_tool_pane_keeps_failed_image_unqueued_across_reconnect() {
    fn view_short(s: &State, _: &mut rune::Cx<State>) -> rune::El {
        let filler = "pane line\n\n".repeat(40);
        crate::strings::with_locale("en", || {
            super::super::super::clipped_tool_pane(s, "skill-pane-clip", false, || {
                super::super::super::prose_search(
                    s,
                    "m1",
                    "skill-card",
                    "skill-doc".into(),
                    &format!("{filler}![Clipped image](/tmp/pane.png)"),
                    Conversation::Root,
                    None,
                )
            })
        })
    }
    fn view_memoized(s: &State, _: &mut rune::Cx<State>) -> rune::El {
        let filler = format!("{}\n\n", "pane memoized line ".repeat(600));
        crate::strings::with_locale("en", || {
            super::super::super::clipped_tool_pane(s, "skill-pane-clip", false, || {
                super::super::super::prose_search(
                    s,
                    "m1",
                    "skill-card",
                    "skill-doc".into(),
                    &format!("{filler}![Clipped image](/tmp/pane.png)"),
                    Conversation::Root,
                    None,
                )
            })
        })
    }
    let source = PictureSource::Http("https://127.0.0.1:1/pane.png".into());
    for (label, view_fn) in [
        (
            "short",
            view_short as fn(&State, &mut rune::Cx<State>) -> rune::El,
        ),
        (
            "memoized",
            view_memoized as fn(&State, &mut rune::Cx<State>) -> rune::El,
        ),
    ] {
        let tool_msg = history::decode_message(&json!({
            "id":"m1","type":"assistant","time":{"completed":1},
            "content":[{
                "type":"tool","id":"call-http","name":"read",
                "state":{
                    "status":"completed",
                    "input":{"filePath":"/tmp/pane.png"},
                    "content":[{"type":"file","filename":"/tmp/pane.png","mime":"image/png","uri":"https://127.0.0.1:1/pane.png"}]
                }
            }]
        }))
        .unwrap();
        let mut state = init();
        state.phase = Phase::Ready;
        state.messages = vec![tool_msg.into()];
        let mut rt = Runtime::new(state, view_fn, (800.0, 900.0), Env::new(false, 1.0));
        for _ in 0..5 {
            rt.update(|s, tx| {
                if crate::chat::events::poll_chat(s, 4) {
                    tx.instant();
                }
            });
            rt.frame(1.0 / 60.0);
        }
        let origin = Some(candidate_origin("m1", "call-http", 0));
        // Initially inside the 900px window but clipped below the 15-line pane -> must not queue.
        rt.update(|s, _| {
            let bounds = s.tool_diff_preferences.history_bounds.get();
            assert!(
                !s.transcript_display.pictures.local_visible_or_queued_for(
                    "skill-doc-local-image-0",
                    &source,
                    "image/png",
                    origin,
                    &s.transcript_display.tool_clock,
                    bounds,
                ),
                "{label}: clipped image below pane must stay unqueued initially"
            );
        });
        // Scroll the pane down so the image enters the pane, loads, and settles to Failed.
        for _ in 0..8 {
            rt.wheel(200.0, 80.0, -4000.0);
            rt.frame(1.0 / 60.0);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            rt.update(|s, tx| {
                if crate::chat::events::poll_chat(s, 4) {
                    tx.instant();
                }
            });
            rt.frame(1.0 / 60.0);
            let mut failed = false;
            rt.update(|s, _| {
                failed = matches!(
                    s.transcript_display
                        .pictures
                        .local_slot_for("skill-doc-local-image-0", &source, "image/png", origin)
                        .3,
                    LocalImageState::Failed
                );
            });
            if failed {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{label}: scrolled-in pane image did not settle to Failed"
            );
            std::thread::yield_now();
        }
        // Verify preserved DrawnRect + glide/clip-only geometry checks:
        // 1. Scroll the pane back to the top (mid-glide, single frame) and reconnect immediately:
        //    live geometry must refuse retry while the failed image is behind the pane clip edge.
        for _ in 0..8 {
            rt.wheel(200.0, 80.0, 4000.0);
        }
        rt.frame(1.0 / 60.0);
        rt.update(|s, _| {
            let bounds = s.tool_diff_preferences.history_bounds.get();
            s.transcript_display
                .pictures
                .retry_interrupted_in_view(&s.transcript_display.tool_clock, bounds);
            assert!(
                !s.transcript_display.pictures.local_visible_or_queued_for(
                    "skill-doc-local-image-0",
                    &source,
                    "image/png",
                    origin,
                    &s.transcript_display.tool_clock,
                    bounds,
                ),
                "{label}: failed image scrolled behind pane clip must stay unqueued across reconnect"
            );
        });
        // 2. Clip-only resize expanding the pane rect to intersect the image (even if cached
        //    on_visible is false) must make the pending entry eligible on poll_in_view without
        //    needing a fresh on_visible(true) callback.
        rt.update(|s, _| {
            let bounds = s.tool_diff_preferences.history_bounds.get();
            let (_, _, drawn, _) = s.transcript_display.pictures.local_slot_for(
                "skill-doc-local-image-0",
                &source,
                "image/png",
                origin,
            );
            let rect = drawn.get();
            assert!(
                rect[2] > 0.0 && rect[3] > 0.0,
                "{label}: preserved local_slot DrawnRect must stay bound to live layout"
            );
            let pane_clip = s.transcript_display.tool_clock.clip_rect("skill-pane-clip");
            pane_clip.set([0.0, 0.0, 800.0, rect[1] + rect[3] + 4.0]);
            assert!(
                s.transcript_display.pictures.local_visible_or_queued_for(
                    "skill-doc-local-image-0",
                    &source,
                    "image/png",
                    origin,
                    &s.transcript_display.tool_clock,
                    bounds,
                ),
                "{label}: clip-only resize intersecting the image must admit it via live geometry"
            );
        });
    }
}
