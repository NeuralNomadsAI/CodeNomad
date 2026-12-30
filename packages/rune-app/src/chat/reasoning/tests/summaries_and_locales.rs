use super::super::*;
use super::settle;

#[test]
fn standalone_and_title_only_reasoning_cards_match_solid_summary_rules() {
    use rune::{Env, Runtime};
    use serde_json::json;

    let still = parse_summary("**Still thinking**");
    assert_eq!((still.title, still.body), (Some("Still thinking"), ""));
    let inspecting = parse_summary("**Inspecting**\n\nChecking timeline.");
    assert_eq!(
        (inspecting.title, inspecting.body),
        (Some("Inspecting"), "Checking timeline.")
    );
    let mixed_crlf = parse_summary("**Mixed**\r\n\nBody after crlf-lf");
    assert_eq!(
        (mixed_crlf.title, mixed_crlf.body),
        (Some("Mixed"), "Body after crlf-lf")
    );
    let mixed_lf_crlf = parse_summary("**Mixed2**\n\r\nBody after lf-crlf");
    assert_eq!(
        (mixed_lf_crlf.title, mixed_lf_crlf.body),
        (Some("Mixed2"), "Body after lf-crlf")
    );
    let plain = parse_summary("Plain reasoning");
    assert_eq!((plain.title, plain.body), (None, "Plain reasoning"));

    // Titles longer than 250 chars stay intact so suffixes remain visible and searchable.
    let long_title_text = format!("**{} TAIL_NEEDLE**", "a".repeat(280));
    let long_title = parse_summary(&long_title_text);
    assert!(long_title.title.unwrap().ends_with("TAIL_NEEDLE"));
    assert_eq!(long_title.body, "");

    // Truncated reasoning with a stripped title preserves the exact unretained tail count.
    let truncated = Reasoning {
        part_index: Some(0),
        run_ordinal: None,
        ordinal: 0,
        text: "**Title**\n\nBody".into(),
        units: 1015,
        retained_units: 15,
        provenance: TextProvenance::Closed,
        bounded: false,
        created: None,
        completed: None,
    };
    let summary = parse_summary(&truncated.text);
    assert_eq!(body_totals(&truncated, &summary), (4, 1004));

    let standalone = crate::history::decode_message(&json!({
        "id":"single","type":"assistant","time":{"completed":5000},"content":[
            {"type":"reasoning","text":"**Single title**\n\nSingle body","time":{"created":1000,"completed":5000}}
        ]
    }))
    .unwrap();
    let title_only = crate::history::decode_message(&json!({
        "id":"only","type":"assistant","time":{"completed":2000},"content":[
            {"type":"reasoning","text":"**Title only**","time":{"created":0,"completed":2000}}
        ]
    }))
    .unwrap();
    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        json!({"showThinkingBlocks":true,"thinkingBlocksExpansion":"expanded"}),
    );
    s.messages = vec![
        standalone.into(),
        crate::history::decode_message(&json!({
            "id":"sep","type":"assistant","time":{"completed":2000},"content":[{"type":"text","text":"Split"}]
        }))
        .unwrap()
        .into(),
        title_only.into(),
    ];
    s.phase = crate::Phase::Ready;
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 820.0),
        Env::new(false, 1.0),
    );
    settle(&mut rt);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Single title") && tree.contains("4s") && tree.contains("Single body"));
    assert!(!tree.contains("**Single title**"));
    assert!(!tree.contains("1 step"));
    assert!(rt.find("toggle-reasoning-single:0").is_some());
    assert!(rt.find("toggle-card-reasoning-single:0").is_none());
    assert!(tree.contains("Title only") && tree.contains("2s"));
    let single_toggle = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("toggle-reasoning-single:0"))
        .unwrap();
    let only_toggle = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("toggle-reasoning-only:0"))
        .unwrap();
    assert!(!only_toggle.focusable);
    assert_eq!(only_toggle.expanded, Some(false));
    let [x, y, w, h] = only_toggle.rect;
    assert!(!rt.elements().iter().any(|el| {
        el.key.as_deref() == Some("disclosure-chevron")
            && (x..x + w).contains(&el.rect[0])
            && (y..y + h).contains(&el.rect[1])
    }));
    let [sx, sy, sw, sh] = single_toggle.rect;
    let label_x = |rect: [f32; 4]| {
        rt.elements()
            .into_iter()
            .filter(|el| {
                el.text.as_deref() == Some("Thinking")
                    && (rect[0]..rect[0] + rect[2]).contains(&el.rect[0])
                    && (rect[1]..rect[1] + rect[3]).contains(&el.rect[1])
            })
            .map(|el| el.rect[0])
            .next()
            .unwrap()
    };
    assert!(
        (label_x([x, y, w, h]) - label_x([sx, sy, sw, sh])).abs() < 0.5,
        "title-only Thinking row must align with expandable Thinking row via spacer"
    );
    assert!(tree.contains("\"disabled\""));
}

#[test]
fn tr26_reasoning_header_omits_duplicate_prefix_on_fallback_and_keeps_distinct_title() {
    use rune::{Env, Runtime};
    use serde_json::json;

    fn render_fr(s: &State, cx: &mut rune::Cx<State>) -> rune::El {
        crate::strings::with_locale("fr", || crate::view(s, cx))
    }
    fn render_en(s: &State, cx: &mut rune::Cx<State>) -> rune::El {
        crate::strings::with_locale("en", || crate::view(s, cx))
    }

    let render_locale = |loc: &'static str, messages: Vec<crate::Message>| {
        let mut s = crate::init();
        crate::settings::fixture_transcript(&mut s, json!({"showThinkingBlocks": true}));
        s.messages = messages.into_iter().map(Into::into).collect();
        s.phase = crate::Phase::Ready;
        let view_fn: fn(&State, &mut rune::Cx<State>) -> rune::El =
            if loc == "fr" { render_fr } else { render_en };
        let mut rt = Runtime::new(s, view_fn, (960.0, 820.0), Env::new(false, 1.0));
        settle(&mut rt);
        rt
    };

    // 1. Single completed reasoning without extracted title (FR): "Réflexions" + "3s",
    //    never repeating "Réflexion" as a duplicate prefix.
    let fallback_single = crate::history::decode_message(&json!({
        "id": "m_fallback",
        "type": "assistant",
        "time": {"completed": 4_000},
        "content": [
            {"type": "reasoning", "text": "Analyse interne sans titre", "time": {"created": 1_000, "completed": 4_000}}
        ]
    }))
    .unwrap();
    let rt = render_locale("fr", vec![fallback_single]);
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("\"Réflexions\"") && tree.contains("\"· 3s\""),
        "FR fallback single reasoning must show Réflexions + 3s: {tree}"
    );
    assert!(
        !tree.contains("\"Réflexion\""),
        "FR fallback single reasoning must not emit duplicate Réflexion prefix: {tree}"
    );

    // 2. Single completed reasoning whose bold title only repeats the generic label
    //    ("**Réflexion**" or "**Thinking**") still collapses to "Réflexions" + "3s" without duplication.
    for heading in ["**Réflexion**", "**Thinking**"] {
        let generic_bold = crate::history::decode_message(&json!({
            "id": "m_generic",
            "type": "assistant",
            "time": {"completed": 4_000},
            "content": [
                {"type": "reasoning", "text": format!("{heading}\n\nCorps détaillé"), "time": {"created": 1_000, "completed": 4_000}}
            ]
        }))
        .unwrap();
        let rt = render_locale("fr", vec![generic_bold]);
        let tree = rt.accessibility_json().to_string();
        assert!(
            tree.contains("\"Réflexions\"") && tree.contains("\"· 3s\""),
            "FR generic bold title {heading} must collapse to Réflexions + 3s: {tree}"
        );
        assert!(
            !tree.contains("\"Réflexion\""),
            "FR generic bold title {heading} must not duplicate Réflexion prefix: {tree}"
        );
    }

    // 3. Single completed reasoning with a real distinct bold title keeps Legacy `thinkingLabel`
    //    prefix + title + duration (`message-block.tsx:1745`).
    let distinct_single = crate::history::decode_message(&json!({
        "id": "m_distinct",
        "type": "assistant",
        "time": {"completed": 4_000},
        "content": [
            {"type": "reasoning", "text": "**Inspecting state**\n\nDetails", "time": {"created": 1_000, "completed": 4_000}}
        ]
    }))
    .unwrap();
    let rt = render_locale("fr", vec![distinct_single.clone()]);
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("\"Réflexion\"")
            && tree.contains("\"Inspecting state\"")
            && tree.contains("\"· 3s\""),
        "FR distinct reasoning title must keep prefix + title + duration: {tree}"
    );
    let rt_en = render_locale("en", vec![distinct_single]);
    let tree_en = rt_en.accessibility_json().to_string();
    assert!(
        tree_en.contains("\"Thinking\"")
            && tree_en.contains("\"Inspecting state\"")
            && tree_en.contains("\"· 3s\""),
        "EN distinct reasoning card must keep Legacy Thinking + title + duration: {tree_en}"
    );

    // 4. Multi-step completed reasoning group without extracted title (FR):
    //    "Réflexions · 3s · 2 étapes" without duplicate "Réflexion" prefix.
    let fallback_group = crate::history::decode_message(&json!({
        "id": "m_group",
        "type": "assistant",
        "time": {"completed": 4_000},
        "content": [
            {"type": "reasoning", "text": "Étape 1", "time": {"created": 1_000, "completed": 2_000}},
            {"type": "reasoning", "text": "Étape 2", "time": {"created": 2_000, "completed": 4_000}}
        ]
    }))
    .unwrap();
    let rt = render_locale("fr", vec![fallback_group]);
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("\"Réflexions\"")
            && tree.contains("2 étapes")
            && tree.contains("3s")
            && !tree.contains("\"Réflexion\""),
        "FR fallback multi-step reasoning group must show Réflexions without duplicate prefix: {tree}"
    );
}

#[test]
fn tr26_multi_step_reasoning_group_uses_plural_fallback_across_all_locales() {
    use rune::{Env, Runtime};
    use serde_json::json;

    // Multi-step reasoning group (both active/incomplete and completed) without a distinct title
    // must use the plural `thoughtsFallback` label rather than singular `thinkingLabel` / `thoughtLabel`.
    let active_group = crate::history::decode_message(&json!({
        "id": "m_group_live",
        "type": "assistant",
        "content": [
            {"type": "reasoning", "text": "Step 1", "time": {"created": 1_000, "completed": 6_000}},
            {"type": "reasoning", "text": "Step 2", "time": {"created": 6_000, "completed": 13_000}}
        ]
    }))
    .unwrap();
    let completed_group = crate::history::decode_message(&json!({
        "id": "m_group_done",
        "type": "assistant",
        "time": {"completed": 13_000},
        "content": [
            {"type": "reasoning", "text": "Step 1", "time": {"created": 1_000, "completed": 6_000}},
            {"type": "reasoning", "text": "**Thinking**\n\nStep 2", "time": {"created": 6_000, "completed": 13_000}}
        ]
    }))
    .unwrap();

    for (loc, plural, steps_two, singular) in [
        ("en", "Thoughts", "2 steps", Some("Thinking")),
        ("fr", "Réflexions", "2 étapes", Some("Réflexion")),
        ("de", "Gedanken", "2 Schritte", Some("Denken")),
        ("es", "Pensamientos", "2 pasos", Some("Pensamiento")),
        ("pt-BR", "Pensamentos", "2 etapas", Some("Pensamento")),
        ("he", "מחשבות", "2 שלבים", Some("חשיבה")),
        ("ja", "思考", "2 ステップ", None),
        ("ne", "विचारहरू", "2 चरणहरू", Some("सोच्दै")),
        ("ru", "Мысли", "2 шагов", Some("Размышления")),
        ("tr", "Düşünceler", "2 adım", Some("Düşünme")),
        ("zh-Hans", "思考", "2 个步骤", None),
    ] {
        for (label, row) in [("active", &active_group), ("completed", &completed_group)] {
            let mut s = crate::init();
            crate::settings::fixture_transcript(&mut s, json!({"showThinkingBlocks": true}));
            s.messages = vec![row.clone().into()];
            s.phase = crate::Phase::Ready;
            let mut rt = Runtime::new(s, crate::view, (960.0, 820.0), Env::new(false, 1.0));
            crate::strings::with_locale(loc, || settle(&mut rt));
            let expected_duration = crate::strings::with_locale(loc, || {
                crate::chat::tools::duration::caption(12_000, false)
            })
            .expect("12s caption");
            if matches!(loc, "en" | "fr") {
                assert_eq!(expected_duration, "12s");
            }
            let tree = rt.accessibility_json().to_string();
            assert!(
                tree.contains(&format!("\"{plural}\""))
                    && tree.contains(steps_two)
                    && tree.contains(&expected_duration),
                "locale {loc} ({label}) multi-step reasoning group must show {plural} · {expected_duration} · {steps_two}: {tree}"
            );
            if let Some(singular) = singular {
                assert!(
                    !tree.contains(&format!("\"{singular}\"")),
                    "locale {loc} ({label}) multi-step reasoning group must not emit singular {singular}: {tree}"
                );
            }
        }
    }
}
