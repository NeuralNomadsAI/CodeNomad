use super::child_steps_page;
use crate::{Phase, history, init, strings::with_locale};
use rune::{Env, Runtime};
use serde_json::json;

const WINDOW: (f32, f32) = (960.0, 800.0);

/// Mounts an expanded completed `subagent` card with one installed child step inside a
/// `tool_pane` scroller keyed `scroller`, mirrors the scroller viewport into
/// `history_bounds`, and returns the runtime plus the keys the assertions probe.
fn mount_clipped_card<const IN_PASSAGE: bool>(
    prompt: &str,
) -> (Runtime<crate::State>, String, String) {
    let parent = history::decode_message(&json!({
        "id": "parent", "type": "assistant", "time": {"completed": 1}, "content": [{
            "type": "tool", "id": "launch", "name": "subagent", "state": {
                "status": "completed",
                "input": {"prompt": prompt},
                "metadata": {"sessionID": "child", "status": "running"}
            }
        }]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    crate::settings::fixture_transcript(
        &mut state,
        json!({"toolCallExpansionDefaults": {"tools": {
            "task": "expanded", "subagent": "expanded", "read": "collapsed"
        }}}),
    );
    state.messages.push(parent.into());
    let mut rt = Runtime::new(
        state,
        |s, _| {
            with_locale("en", || {
                let Some(crate::content::Part::Tool(tool)) =
                    s.messages.first().and_then(|row| row.parts.first())
                else {
                    return rune::col();
                };
                let card = super::super::super::view(s, "parent", tool, false);
                let card = if IN_PASSAGE {
                    let key = super::super::super::tool_key("parent", &tool.id);
                    crate::chat::reading::passage(
                        s,
                        card,
                        "parent",
                        key,
                        Some(crate::settings::TranscriptRow::tool(&tool.name)),
                        Some(codenomad_client::timeline::Marker {
                            message: "parent",
                            kind: codenomad_client::timeline::MarkerKind::Tool,
                            ordinal: 0,
                            continued: false,
                            omitted_before: false,
                            tool_name: Some(&tool.name),
                        }),
                    )
                } else {
                    card
                };
                rune_theme_codenomad::markdown::tool_pane(
                    rune::col()
                        .child(card)
                        .children((0..40).map(|_| rune::text("spacer"))),
                    true,
                )
                .key("scroller")
            })
        },
        WINDOW,
        Env::new(false, 1.0),
    );
    let task_key = super::super::super::tool_key("parent", "launch");
    let step0_key = super::super::super::tool_key(
        &format!("{task_key}-task-steps-child:child:child_msg"),
        "step_0",
    );
    let mut install_lease = None;
    rt.update(|s, _| {
        install_lease = Some(
            s.transcript_display
                .children
                .install("child", child_steps_page(1, false, "ok")),
        );
        assert!(crate::chat::events::poll_chat(s, 1));
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let scroller = rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some("scroller"))
        .expect("scroller mounted");
    let [sx, sy, sw, sh] = scroller.rect;
    rt.update(|s, _| {
        s.tool_diff_preferences.history_bounds.set([sx, sy, sw, sh]);
    });
    // Drop the install lease so the card's own demand registration is the only one left:
    // a demand(false) verdict must then release the child entry outright.
    drop(install_lease);
    (rt, task_key, step0_key)
}

fn mounted_clipped_card(prompt: &str) -> (Runtime<crate::State>, String, String) {
    mount_clipped_card::<false>(prompt)
}

fn element_rect(rt: &Runtime<crate::State>, key: &str) -> Option<[f32; 4]> {
    rt.elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .map(|e| e.rect)
}

fn require_element(rt: &Runtime<crate::State>, key: &str) -> [f32; 4] {
    element_rect(rt, key).unwrap_or_else(|| {
        let keys: Vec<String> = rt.elements().into_iter().filter_map(|e| e.key).collect();
        panic!("element {key} not mounted; keys: {keys:?}")
    })
}

fn step_row_mounted(rt: &Runtime<crate::State>, key: &str) -> bool {
    rt.elements()
        .into_iter()
        .any(|e| !e.exiting && e.key.as_deref() == Some(key))
}

#[test]
fn partially_clipped_card_keeps_child_steps_stable() {
    // The long prompt makes the expanded card much taller than the scroller viewport while
    // the one-step pane stays short, so a ~180 px slice is a non-zero intersection (in
    // bounds) that is still far below half of the clipped viewport (Rune `on_visible`
    // reports the card off screen).
    let (mut rt, task_key, step0_key) = mounted_clipped_card(&"word ".repeat(900));
    // `tools::view` keys the outer shell wrapping the inner observe element.
    let scroller = require_element(&rt, "scroller");
    let card = require_element(&rt, &task_key);
    let [_, sy, _, sh] = scroller;
    let card_h = card[3];
    assert!(
        card_h > sh,
        "card {card_h} must exceed the scroller viewport {sh}"
    );
    let visible = 180.0;
    assert!(
        visible < 0.5 * sh && card_h > visible,
        "visible slice {visible} must sit below the half threshold"
    );
    rt.update(|_, tx| tx.scroll_to_y("scroller", card[1] - sy + card_h - visible));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    // Assert the achieved trigger geometry rather than trusting the scroll request: the card
    // intersects the scroller viewport (geometry keeps the entry) by less than Rune's
    // on-screen threshold, `on_screen_clipped`'s half of min(rect, clip, window) per axis.
    // The card spans the scroller width, so the width term cancels and height decides.
    let card_after = require_element(&rt, &task_key);
    let scroller_after = require_element(&rt, "scroller");
    let [_, after_sy, _, after_sh] = scroller_after;
    let shown =
        (card_after[1] + card_after[3]).min(after_sy + after_sh) - card_after[1].max(after_sy);
    let threshold = 0.5 * card_after[3].min(WINDOW.1).min(after_sh);
    assert!(
        shown > 0.0 && shown < threshold,
        "card {card_after:?} vs scroller {scroller_after:?}: shown height {shown} \
         must be non-zero and below the half threshold {threshold}"
    );
    assert!(
        step_row_mounted(&rt, &step0_key),
        "step row mounted after scroll"
    );
    for cycle in 0..10 {
        rt.update(|s, _| s.revision += 1);
        rt.frame(1.0 / 60.0);
        let restarted = rt.state.transcript_display.children.take_started_entries();
        assert!(
            restarted.is_empty(),
            "cycle {cycle}: child watcher restarted: {restarted:?}"
        );
        assert_eq!(
            rt.state.transcript_display.children.entry_count(),
            1,
            "cycle {cycle}: child entry released while the card is partially visible"
        );
        assert!(
            step_row_mounted(&rt, &step0_key),
            "cycle {cycle}: child step row unmounted while the card is partially visible"
        );
    }
}

#[test]
fn fully_scrolled_out_card_releases_child_entry() {
    let (mut rt, task_key, _) = mounted_clipped_card(&"word ".repeat(900));
    let scroller = require_element(&rt, "scroller");
    let card = require_element(&rt, &task_key);
    let [_, sy, _, _] = scroller;
    // Scroll past the card so no pixel of it intersects the viewport.
    rt.update(|_, tx| tx.scroll_to_y("scroller", card[1] - sy + card[3] + 40.0));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    for cycle in 0..3 {
        rt.update(|s, _| s.revision += 1);
        rt.frame(1.0 / 60.0);
        let restarted = rt.state.transcript_display.children.take_started_entries();
        assert!(
            restarted.is_empty(),
            "cycle {cycle}: child watcher restarted: {restarted:?}"
        );
        assert_eq!(
            rt.state.transcript_display.children.entry_count(),
            0,
            "cycle {cycle}: fully off-screen card must release its child entry"
        );
    }
}

#[test]
fn partially_clipped_card_inside_passage_and_timeline_keeps_child_steps_stable() {
    let (mut rt, task_key, step0_key) = mount_clipped_card::<true>(&"word ".repeat(900));
    let scroller = require_element(&rt, "scroller");
    let card = require_element(&rt, &task_key);
    let [_, sy, _, sh] = scroller;
    let card_h = card[3];
    assert!(
        card_h > sh,
        "card {card_h} must exceed the scroller viewport {sh}"
    );
    let visible = 180.0;
    assert!(
        visible < 0.5 * sh && card_h > visible,
        "visible slice {visible} must sit below the half threshold"
    );
    rt.update(|_, tx| tx.scroll_to_y("scroller", card[1] - sy + card_h - visible));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    let card_after = require_element(&rt, &task_key);
    let scroller_after = require_element(&rt, "scroller");
    let [_, after_sy, _, after_sh] = scroller_after;
    let shown =
        (card_after[1] + card_after[3]).min(after_sy + after_sh) - card_after[1].max(after_sy);
    let threshold = 0.5 * card_after[3].min(WINDOW.1).min(after_sh);
    assert!(
        shown > 0.0 && shown < threshold,
        "card {card_after:?} vs scroller {scroller_after:?}: shown height {shown} \
         must be non-zero and below the half threshold {threshold}"
    );
    assert!(
        step_row_mounted(&rt, &step0_key),
        "step row mounted after scroll inside reading::passage"
    );
    assert_eq!(
        rt.state.transcript_display.reading().passage_message(),
        Some("parent"),
        "reading::passage and timeline::watch_block must remain active on the outer shell"
    );
    for cycle in 0..10 {
        rt.update(|s, _| s.revision += 1);
        rt.frame(1.0 / 60.0);
        let restarted = rt.state.transcript_display.children.take_started_entries();
        assert!(
            restarted.is_empty(),
            "cycle {cycle}: child watcher restarted inside reading::passage: {restarted:?}"
        );
        assert_eq!(
            rt.state.transcript_display.children.entry_count(),
            1,
            "cycle {cycle}: child entry released while partially visible inside reading::passage"
        );
        assert!(
            step_row_mounted(&rt, &step0_key),
            "cycle {cycle}: child step row unmounted while partially visible inside reading::passage"
        );
    }
    // Scrolling fully past the card must still release the child entry.
    rt.update(|_, tx| tx.scroll_to_y("scroller", card[1] - sy + card_h + 40.0));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    for cycle in 0..3 {
        rt.update(|s, _| s.revision += 1);
        rt.frame(1.0 / 60.0);
        let restarted = rt.state.transcript_display.children.take_started_entries();
        assert!(
            restarted.is_empty(),
            "cycle {cycle}: child watcher restarted after scrolling past card: {restarted:?}"
        );
        assert_eq!(
            rt.state.transcript_display.children.entry_count(),
            0,
            "cycle {cycle}: fully off-screen card inside reading::passage must release its child entry"
        );
    }
}
