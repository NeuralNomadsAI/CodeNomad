use super::super::*;
use super::settle;

#[test]
fn rail_reasoning_ordinals_count_visible_runs_not_fragments() {
    use serde_json::json;
    let row = crate::history::decode_message(&json!({"id":"step","type":"assistant","content":[
        {"type":"reasoning","text":""},
        {"type":"reasoning","text":"A"},
        {"type":"text","text":"Reply"},
        {"type":"reasoning","text":"B"}
    ]}))
    .unwrap();
    assert_eq!(run_anchor(&row, 0..0, 0, false), Some(block_key("step", 1)));
    assert_eq!(run_anchor(&row, 0..0, 1, false), Some(block_key("step", 2)));
    assert_eq!(run_anchor(&row, 0..2, 0, false), None);
}

#[test]
fn collapsed_cross_message_reasoning_anchors_and_search_expand_the_shared_group() {
    use codenomad_client::search::{Hit, Kind as SearchKind};
    use rune::{Env, Runtime};
    use serde_json::json;
    let m1 = crate::history::decode_message(&json!({
        "id":"m1","type":"assistant","time":{"completed":1000},"content":[
            {"type":"reasoning","text":"First thought","time":{"created":0,"completed":1000}}
        ]
    }))
    .unwrap();
    let m2 = crate::history::decode_message(&json!({
        "id":"m2","type":"assistant","time":{"completed":2000},"content":[
            {"type":"reasoning","text":"Needle in second step","time":{"created":1000,"completed":2000}}
        ]
    }))
    .unwrap();
    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"showThinkingBlocks":true}));
    s.messages = vec![m1.into(), m2.into()];
    s.phase = crate::Phase::Ready;

    // Collapsed jump targeting the second message's reasoning resolves to the shared group header.
    assert_eq!(
        crate::chat::anchors::collapsed_group_target(&s, &s.messages, 1, 0, 0),
        Some(("m1".into(), block_key("m1", 0)))
    );

    // Search restoration expands the shared group in shared state so the user can collapse it
    // again even while the search highlight remains active.
    let mut hit = crate::chat::search_hit::SearchHit::new(
        &Hit {
            session: "s1".into(),
            message: "m2".into(),
            role: "assistant".into(),
            kind: SearchKind::Reasoning,
            part: 0,
            excerpt: "Needle".into(),
        },
        "Needle",
        false,
    );
    hit.restore_pending = true;
    s.transcript_display.search_highlight = Some(hit);
    crate::timeline::restore_search(&mut s);
    assert!(crate::chat::anchors::collapsed_group_target(&s, &s.messages, 1, 0, 0).is_none());

    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 820.0),
        Env::new(false, 1.0),
    );
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find(&block_key("m2", 0)).is_some());
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Needle in second step")
    );

    // Clicking the group toggle collapses the group even while search_highlight stays active,
    // and clearing search_highlight keeps a search-opened group closed.
    let (x, y) = rt.find("toggle-reasoning-m1:0").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find(&block_key("m2", 0)).is_none());

    // A trailing reasoning fragment inside an active assistant message stays Thinking even if
    // its fragment provenance is closed, until message completion or a following visible part.
    let mut streaming = crate::history::decode_message(&json!({
        "id":"live","type":"assistant","content":[
            {"type":"reasoning","text":"Still streaming"}
        ]
    }))
    .unwrap();
    if let crate::content::Part::Reasoning(fragment) = &mut streaming.parts[0] {
        fragment.provenance = TextProvenance::Closed;
    }
    rt.update(|s, _| {
        s.transcript_display.search_highlight = None;
        s.messages = vec![streaming.into()];
        s.revision += 1;
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Thinking") && !tree.contains("\"Thought\""));
}

#[test]
fn search_hit_force_expands_collapsed_subcard_without_permanent_override() {
    use codenomad_client::search::{Hit, Kind as SearchKind};
    use rune::{Env, Runtime};
    use serde_json::json;

    let m1 = crate::history::decode_message(&json!({
        "id":"m1","type":"assistant","time":{"completed":2000},"content":[
            {"type":"reasoning","text":"**Step one**\n\nAlpha body","time":{"created":0,"completed":1000}},
            {"type":"reasoning","text":"**Step two**\n\nNeedle inside step two","time":{"created":1000,"completed":2000}}
        ]
    }))
    .unwrap();
    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"showThinkingBlocks":true}));
    s.messages = vec![m1.into()];
    s.phase = crate::Phase::Ready;
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 820.0),
        Env::new(false, 1.0),
    );
    settle(&mut rt);

    // Open the group, then manually collapse sub-card 2.
    let (x, y) = rt.find("toggle-reasoning-m1:0").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    let (x, y) = rt.find("toggle-card-reasoning-m1:1").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("Needle inside step two")
    );

    // Selecting a search hit on sub-card 2 force-expands it.
    rt.update(|s, _| {
        s.transcript_display.search_highlight = Some(crate::chat::search_hit::SearchHit::new(
            &Hit {
                session: "s1".into(),
                message: "m1".into(),
                role: "assistant".into(),
                kind: SearchKind::Reasoning,
                part: 1,
                excerpt: "Needle".into(),
            },
            "Needle",
            false,
        ));
        s.revision += 1;
    });
    settle(&mut rt);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Needle inside step two")
    );

    // User can still collapse and re-open the sub-card during search, and clearing search restores
    // its pre-search collapsed state.
    let (x, y) = rt.find("toggle-card-reasoning-m1:1").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("Needle inside step two")
    );
    let (x, y) = rt.find("toggle-card-reasoning-m1:1").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Needle inside step two")
    );
    rt.update(|s, _| {
        s.transcript_display.search_highlight = None;
        s.revision += 1;
    });
    settle(&mut rt);
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("Needle inside step two")
    );
}

#[test]
fn reasoning_card_claims_single_search_anchor_and_stops_live_timer_when_ready() {
    use codenomad_client::search::{Hit, Kind as SearchKind};
    use rune::{Env, Runtime};
    use serde_json::json;

    let msg = crate::history::decode_message(&json!({
        "id":"m1","type":"assistant","content":[
            {"type":"reasoning","text":"**Plan**\n\nPlan details","time":{"created":1_000}}
        ]
    }))
    .unwrap();
    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        json!({"showThinkingBlocks":true,"thinkingBlocksExpansion":"expanded"}),
    );
    s.messages = vec![msg.into()];
    s.phase = crate::Phase::Ready;
    s.transcript_display.search_highlight = Some(crate::chat::search_hit::SearchHit::new(
        &Hit {
            session: "s1".into(),
            message: "m1".into(),
            role: "assistant".into(),
            kind: SearchKind::Reasoning,
            part: 0,
            excerpt: "Plan".into(),
        },
        "Plan",
        false,
    ));

    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 820.0),
        Env::new(false, 1.0),
    );
    settle(&mut rt);

    // When both title and body match, the title claims the single active search anchor and the
    // body receives claimed=true so it cannot emit a duplicate `history-search-match` key.
    let elements = rt.elements();
    let matches: Vec<_> = elements
        .iter()
        .filter(|el| el.key.as_deref() == Some("history-search-match"))
        .collect();
    assert_eq!(matches.len(), 1);
    let body_prefix = format!(
        "{}/",
        elements
            .iter()
            .find(|el| el.key.as_deref() == Some("reasoning-m1:0-body-content"))
            .unwrap()
            .path
    );
    assert!(
        !matches[0].path.starts_with(&body_prefix),
        "title must claim the single active search anchor instead of body: {:?}",
        matches[0].path
    );

    let mut body_rt = Runtime::new(
        crate::init(),
        |s, _| {
            let claimed = std::cell::Cell::new(true);
            let part = Reasoning {
                part_index: Some(0),
                run_ordinal: None,
                ordinal: 0,
                text: "**Plan**\n\nPlan details".into(),
                units: 22,
                retained_units: 22,
                provenance: TextProvenance::Closed,
                bounded: false,
                created: None,
                completed: None,
            };
            let terms = vec!["Plan".to_owned()];
            let q = Query {
                terms: &terms,
                ranked: false,
                active: true,
                claimed: Some(&claimed),
            };
            body(
                s,
                "m1",
                "reasoning-m1:0",
                &part,
                true,
                "Plan details",
                (12, 12),
                Some(q),
            )
        },
        (960.0, 200.0),
        Env::new(false, 1.0),
    );
    settle(&mut body_rt);
    assert!(body_rt.find("history-search-match").is_none());

    // On a Ready session, an interrupted incomplete reasoning fragment must not register a live timer.
    let has_duration_observer = rt.elements().into_iter().any(|el| {
        el.key
            .as_deref()
            .is_some_and(|key| key.starts_with("reasoning-m1:0-duration-"))
    });
    assert!(!has_duration_observer);

    // While Streaming, the same incomplete fragment does register its live timer.
    rt.update(|s, _| {
        s.phase = crate::Phase::Streaming;
        s.revision += 1;
    });
    settle(&mut rt);
    let has_duration_observer = rt.elements().into_iter().any(|el| {
        el.key
            .as_deref()
            .is_some_and(|key| key.starts_with("reasoning-m1:0-duration-"))
    });
    assert!(has_duration_observer);
}

#[test]
fn run_anchor_honors_native_reasoning_run_ordinal_under_filtered_window() {
    use serde_json::json;

    // Simulate windowFilteredV1 stripping hidden tools between reasoning runs and tagging
    // subsequent reasoning parts with their native reasoningRunOrdinal.
    let msg = crate::history::decode_message(&json!({
        "id": "step",
        "type": "assistant",
        "time": {"completed": 10},
        "content": [
            {"type": "reasoning", "text": "Run 0"},
            {"type": "reasoning", "text": "Run 1 first", "partIndex": 2, "reasoningRunOrdinal": 1},
            {"type": "reasoning", "text": "Run 1 second", "partIndex": 3, "reasoningRunOrdinal": 1},
            {"type": "reasoning", "text": "Run 3", "partIndex": 6, "reasoningRunOrdinal": 3}
        ]
    }))
    .unwrap();

    assert_eq!(run_anchor(&msg, 0..0, 0, false), Some(block_key("step", 0)));
    assert_eq!(run_anchor(&msg, 0..0, 1, false), Some(block_key("step", 1)));
    assert_eq!(run_anchor(&msg, 0..0, 2, false), None);
    assert_eq!(run_anchor(&msg, 0..0, 3, false), Some(block_key("step", 3)));
}
