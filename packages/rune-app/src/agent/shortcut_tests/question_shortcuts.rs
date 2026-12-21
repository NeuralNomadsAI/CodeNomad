use super::*;
use crate::agent_api::{FormKind, ToolSource};

pub(super) fn question_form(id: &str, fields: Vec<serde_json::Value>) -> Form {
    Form {
        id: id.into(),
        title: "Questions".into(),
        fields,
        tool: Some(ToolSource {
            message: "msg_q1".into(),
            call: "call_q1".into(),
        }),
        kind: Some(FormKind::Question),
        infer_websearch: false,
        owner: FormOwner::Session,
    }
}

pub(super) fn single_choice_field(key: &str) -> serde_json::Value {
    json!({
        "key": key,
        "title": "Mode",
        "description": "Pick a mode",
        "type": "string",
        "custom": true,
        "options": [
            {"value": "fast", "label": "Fast"},
            {"value": "deep", "label": "Deep"}
        ]
    })
}

pub(super) fn multi_choice_field(key: &str) -> serde_json::Value {
    json!({
        "key": key,
        "title": "Targets",
        "description": "Pick targets",
        "type": "multiselect",
        "custom": true,
        "options": [
            {"value": "web", "label": "Web"},
            {"value": "desktop", "label": "Desktop"}
        ]
    })
}

pub(super) fn send_key(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    rt.frame(0.02);
}

pub(super) fn focused_key(rt: &mut Runtime<State>) -> Option<String> {
    let mut out = None;
    rt.update(|_, tx| out = tx.focused().map(str::to_owned));
    out
}

#[test]
fn single_choice_question_arrival_guard_blocks_early_submit_and_allows_after_delay_or_interaction()
{
    let (mut rt, _perm_rx, form_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form("q-1", vec![single_choice_field("q0")])];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-1".into();
        },
        view_en,
    );
    let fast_key = crate::agent_forms::string_option_key("q0", "fast");
    rt.update(|_, tx| tx.focus(fast_key.clone(), true));
    rt.frame(0.02);

    // Within 800 ms with no prior dock interaction: 1, bare Enter and Ctrl+Enter do not submit.
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    send_key(&mut rt, Key::Enter, Mods::default());
    send_key(
        &mut rt,
        Key::Enter,
        Mods {
            ctrl: true,
            ..Mods::default()
        },
    );
    assert!(
        form_rx.try_recv().is_err(),
        "arrival guard must block submit keys within 800 ms"
    );
    assert!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-1".into(), "q0".into())]
            .choice
            .is_none(),
        "guarded digit must not mutate single-choice selection"
    );

    // After 800 ms, pressing 2 selects option 2 and submits the single-question choice.
    rt.frame(0.80);
    send_key(&mut rt, Key::Text("2".into()), Mods::default());
    match form_rx.try_recv() {
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, expected_kind), _)) => {
            assert_eq!(id, "q-1");
            assert_eq!(answer, json!({"q0": "deep"}));
            assert_eq!(expected_kind, Some(FormKind::Question));
        }
        other => panic!("expected Answer after 800 ms, got {}", other.is_ok()),
    }

    // Explicit dock interaction inside 800 ms clears the guard immediately.
    let (mut rt_fast, _, fast_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form("q-2", vec![single_choice_field("q0")])];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-2".into();
        },
        view_en,
    );
    click(&mut rt_fast, &fast_key);
    assert!(
        fast_rx.try_recv().is_err(),
        "clicking an option selects without submitting"
    );
    send_key(&mut rt_fast, Key::Enter, Mods::default());
    match fast_rx.try_recv() {
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, expected_kind), _)) => {
            assert_eq!(id, "q-2");
            assert_eq!(answer, json!({"q0": "fast"}));
            assert_eq!(expected_kind, Some(FormKind::Question));
        }
        other => panic!(
            "expected Enter submit after interaction, got {}",
            other.is_ok()
        ),
    }
}

#[test]
fn multiselect_question_digits_toggle_custom_jumps_and_enter_requires_selection() {
    let (mut rt, _perm_rx, form_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form("q-multi", vec![multi_choice_field("q0")])];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-multi".into();
        },
        view_en,
    );
    let web_key = crate::agent_forms::multi_option_key("q0", "web");
    let desktop_key = crate::agent_forms::multi_option_key("q0", "desktop");
    let custom_key = crate::agent_forms::custom_editor_key("q0");
    rt.update(|_, tx| tx.focus(web_key.clone(), true));
    rt.frame(0.02);

    // Digits 1 and 2 toggle options without submitting (even within 800 ms).
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    send_key(&mut rt, Key::Text("2".into()), Mods::default());
    assert!(form_rx.try_recv().is_err());
    assert_eq!(focused_key(&mut rt).as_deref(), Some(desktop_key.as_str()));
    assert_eq!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-multi".into(), "q0".into())].selected,
        std::collections::BTreeSet::from(["desktop".to_owned(), "web".to_owned()])
    );

    // Shift+Enter toggles focused option without submitting.
    send_key(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert!(form_rx.try_recv().is_err());
    assert_eq!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-multi".into(), "q0".into())].selected,
        std::collections::BTreeSet::from(["web".to_owned()])
    );

    // Untoggle remaining option -> bare Enter must not submit an empty single-question answer.
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    assert!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-multi".into(), "q0".into())]
            .selected
            .is_empty()
    );
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(
        form_rx.try_recv().is_err(),
        "bare Enter must not submit an unanswered multiselect question"
    );

    // Digit n+1 (3) focuses the custom input without submitting.
    send_key(&mut rt, Key::Text("3".into()), Mods::default());
    assert!(form_rx.try_recv().is_err());
    assert!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-multi".into(), "q0".into())]
            .custom
            .focused
            || focused_key(&mut rt).as_deref() == Some(custom_key.as_str())
    );

    // Refocus checkbox, select option 2, then bare Enter submits.
    rt.update(|s, tx| {
        s.agent
            .as_mut()
            .unwrap()
            .drafts
            .get_mut(&("q-multi".into(), "q0".into()))
            .unwrap()
            .custom
            .focused = false;
        tx.focus(desktop_key.clone(), true);
    });
    rt.frame(0.02);
    send_key(&mut rt, Key::Text("2".into()), Mods::default());
    send_key(&mut rt, Key::Enter, Mods::default());
    match form_rx.try_recv() {
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, expected_kind), _)) => {
            assert_eq!(id, "q-multi");
            assert_eq!(answer, json!({"q0": ["desktop"]}));
            assert_eq!(expected_kind, Some(FormKind::Question));
        }
        other => panic!(
            "expected multiselect Answer on Enter, got {}",
            other.is_ok()
        ),
    }
}

#[test]
fn multi_question_digits_and_enter_advance_without_premature_submit_or_ambiguous_guess() {
    let (mut rt, _perm_rx, form_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form(
                "q-pair",
                vec![single_choice_field("q0"), single_choice_field("q1")],
            )];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-pair".into();
        },
        view_en,
    );
    rt.frame(0.85);

    // Focus on dock toggle (not inside a field): digit 1 must not guess between q0 and q1.
    rt.update(|_, tx| tx.focus("pending-toggle", true));
    rt.frame(0.02);
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    assert!(form_rx.try_recv().is_err());
    assert!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-pair".into(), "q0".into())]
            .choice
            .is_none()
    );
    assert!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-pair".into(), "q1".into())]
            .choice
            .is_none()
    );

    // Focus q0 option 1 -> pressing 1 selects q0 and advances focus to q1 without submitting.
    let q0_fast = crate::agent_forms::string_option_key("q0", "fast");
    let q1_fast = crate::agent_forms::string_option_key("q1", "fast");
    let q1_deep = crate::agent_forms::string_option_key("q1", "deep");
    rt.update(|_, tx| tx.focus(q0_fast.clone(), true));
    rt.frame(0.02);
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    assert!(form_rx.try_recv().is_err());
    assert_eq!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-pair".into(), "q0".into())]
            .choice
            .as_deref(),
        Some("fast")
    );
    assert_eq!(focused_key(&mut rt).as_deref(), Some(q1_fast.as_str()));

    // Pressing 2 on the last question selects deep and keeps focus without auto-submitting.
    send_key(&mut rt, Key::Text("2".into()), Mods::default());
    assert!(form_rx.try_recv().is_err());
    assert_eq!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-pair".into(), "q1".into())]
            .choice
            .as_deref(),
        Some("deep")
    );
    assert_eq!(focused_key(&mut rt).as_deref(), Some(q1_deep.as_str()));

    // Bare Enter on the last question submits both answers.
    send_key(&mut rt, Key::Enter, Mods::default());
    match form_rx.try_recv() {
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, expected_kind), _)) => {
            assert_eq!(id, "q-pair");
            assert_eq!(answer, json!({"q0": "fast", "q1": "deep"}));
            assert_eq!(expected_kind, Some(FormKind::Question));
        }
        other => panic!(
            "expected multi-question Answer on Enter, got {}",
            other.is_ok()
        ),
    }
}

#[test]
fn question_shortcuts_guard_text_input_ime_repeat_modifiers_buttons_and_non_question_requests() {
    let (mut rt, _perm_rx, form_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form("q-guard", vec![single_choice_field("q0")])];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-guard".into();
        },
        view_en,
    );
    rt.frame(0.85);

    // Typing digits and Enter inside scalar Question custom editor inserts a newline and does not submit.
    let custom_key = crate::agent_forms::custom_editor_key("q0");
    click(&mut rt, &custom_key);
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(form_rx.try_recv().is_err());
    assert_eq!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-guard".into(), "q0".into())]
            .custom
            .text,
        "1\n"
    );

    // IME preedit blocks digit, Enter and Ctrl+Enter.
    rt.update(|s, _| {
        s.agent
            .as_mut()
            .unwrap()
            .drafts
            .get_mut(&("q-guard".into(), "q0".into()))
            .unwrap()
            .custom
            .ime(&rune::edit::Ime::Preedit("ni".into(), None, Vec::new()));
    });
    rt.frame(0.02);
    send_key(
        &mut rt,
        Key::Enter,
        Mods {
            ctrl: true,
            ..Mods::default()
        },
    );
    assert!(form_rx.try_recv().is_err());

    // Clear IME and focus option 1: held repeat and modified digits/Enter must not submit.
    let fast_key = crate::agent_forms::string_option_key("q0", "fast");
    rt.update(|s, tx| {
        let d = s
            .agent
            .as_mut()
            .unwrap()
            .drafts
            .get_mut(&("q-guard".into(), "q0".into()))
            .unwrap();
        d.custom = TextEdit::new("");
        tx.focus(fast_key.clone(), true);
    });
    rt.frame(0.02);
    rt.repeat_key(KeyEvent {
        key: Key::Text("1".into()),
        mods: Mods::default(),
    });
    rt.repeat_key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.repeat_key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    send_key(
        &mut rt,
        Key::Text("1".into()),
        Mods {
            ctrl: true,
            ..Mods::default()
        },
    );
    send_key(
        &mut rt,
        Key::Text("1".into()),
        Mods {
            alt: true,
            ..Mods::default()
        },
    );
    send_key(
        &mut rt,
        Key::Enter,
        Mods {
            alt: true,
            ..Mods::default()
        },
    );
    rt.frame(0.02);
    assert!(
        form_rx.try_recv().is_err(),
        "repeat and modified keys must not submit"
    );

    // Focus on Cancel button + Enter cancels rather than submitting.
    rt.update(|_, tx| tx.focus("cancel-question", true));
    rt.frame(0.02);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(matches!(
        form_rx.try_recv(),
        Ok(PendingJob::Act(Action::Cancel(id, _), _)) if id == "q-guard"
    ));

    // WebSearch provider Form, Global Form, and Permission never trigger Question shortcuts.
    let websearch_form = Form {
        id: "ws-1".into(),
        title: "Web Search".into(),
        fields: vec![json!({
            "key": "choice",
            "type": "string",
            "required": true,
            "custom": false,
            "options": [
                {"value": "allow", "label": "Allow"},
                {"value": "choose", "label": "Choose"},
                {"value": "disable", "label": "Disable"}
            ]
        })],
        tool: None,
        kind: None,
        infer_websearch: true,
        owner: FormOwner::Session,
    };
    let global_form = Form {
        owner: FormOwner::Global(None),
        ..question_form("global-1", vec![single_choice_field("q0")])
    };
    for non_question in [websearch_form, global_form] {
        let id = non_question.id.clone();
        let (mut nrt, _, nrx) = runtime_with_channels(
            |ui| {
                ui.forms = vec![non_question];
                crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
                ui.selected = id.clone();
            },
            view_en,
        );
        nrt.frame(0.85);
        nrt.update(|_, tx| tx.focus("pending-toggle", true));
        nrt.frame(0.02);
        send_key(&mut nrt, Key::Text("1".into()), Mods::default());
        assert!(
            nrx.try_recv().is_err(),
            "non-question form {id} must ignore digit shortcuts"
        );
    }

    let (mut prt, perm_rx, _) = runtime_with_channels(
        |ui| {
            ui.permissions = vec![permission("perm-no-digit", true)];
            ui.reasons.insert("perm-no-digit".into(), TextEdit::new(""));
            ui.selected = "perm-no-digit".into();
        },
        view_en,
    );
    prt.frame(0.85);
    prt.update(|_, tx| tx.focus("pending-toggle", true));
    prt.frame(0.02);
    send_key(&mut prt, Key::Text("1".into()), Mods::default());
    assert!(
        perm_rx.try_recv().is_err(),
        "digit key must never approve or reject a permission"
    );
}

#[test]
fn early_bare_enter_pair_on_multi_question_never_mutates_or_submits_while_shift_enter_stays_intentional()
 {
    let (mut rt, perm_rx, form_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form(
                "q-early",
                vec![single_choice_field("q0"), single_choice_field("q1")],
            )];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-early".into();
        },
        view_en,
    );
    let q0_fast = crate::agent_forms::string_option_key("q0", "fast");
    rt.update(|_, tx| tx.focus(q0_fast.clone(), true));
    rt.frame(0.02);

    // Two bare Enter presses inside 800 ms must neither mutate q0/q1, advance focus nor submit.
    send_key(&mut rt, Key::Enter, Mods::default());
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(
        perm_rx.try_recv().is_err() && form_rx.try_recv().is_err(),
        "two early bare Enter presses within 800 ms must not submit a multi-field Question"
    );
    assert!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-early".into(), "q0".into())]
            .choice
            .is_none(),
        "guarded bare Enter on non-final field must not mutate q0"
    );
    assert!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-early".into(), "q1".into())]
            .choice
            .is_none(),
        "guarded bare Enter pair must not mutate q1"
    );
    assert_eq!(focused_key(&mut rt).as_deref(), Some(q0_fast.as_str()));

    // Intentional Shift+Enter within 800 ms still selects without submitting.
    send_key(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert!(perm_rx.try_recv().is_err() && form_rx.try_recv().is_err());
    assert_eq!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-early".into(), "q0".into())]
            .choice
            .as_deref(),
        Some("fast")
    );
}

#[test]
fn same_id_and_size_replacement_accepts_first_key_after_800ms_without_prior_key_or_poll() {
    let (mut rt, perm_rx, form_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form(
                "q-same-size",
                vec![single_choice_field("q0")],
            )];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-same-size".into();
        },
        view_en,
    );
    rt.frame(0.85);
    let fast_key = crate::agent_forms::string_option_key("q0", "fast");
    rt.update(|_, tx| tx.focus(fast_key.clone(), true));
    rt.frame(0.02);

    // Replace with identical id, title, fields and options (unchanged layout height), changing only
    // tool provenance; paint once without any prior key press or poll, wait > 800 ms, then send
    // the very first key.
    rt.update(|s, _| {
        let a = s.agent.as_mut().unwrap();
        let mut next = question_form("q-same-size", vec![single_choice_field("q0")]);
        next.tool = Some(ToolSource {
            message: "msg_q2".into(),
            call: "call_q2".into(),
        });
        a.forms = vec![next];
        crate::agent_forms::seed(&a.forms, &mut a.drafts);
    });
    rt.frame(0.02);
    rt.frame(0.85);
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    assert!(perm_rx.try_recv().is_err());
    assert!(matches!(
        form_rx.try_recv(),
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, Some(FormKind::Question)), _))
            if id == "q-same-size" && answer == json!({"q0": "fast"})
    ));
}

#[test]
fn enter_on_dock_disclosures_toggles_collapse_and_external_preview_without_submitting_ready_question()
 {
    let ext_form = Form {
        id: "ext-1".into(),
        title: "Project request".into(),
        fields: vec![json!({
            "key": "note",
            "type": "string",
            "title": "Note",
            "required": false
        })],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::Global(None),
    };
    let (mut rt, perm_rx, form_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![
                question_form("q-ready", vec![single_choice_field("q0")]),
                ext_form,
            ];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.drafts
                .get_mut(&("q-ready".into(), "q0".into()))
                .unwrap()
                .choose_option("fast");
            ui.selected = "q-ready".into();
        },
        view_en,
    );
    rt.frame(0.85);

    // Enter on pending-toggle collapses and re-expands the dock without Answer or Cancel.
    rt.update(|_, tx| tx.focus("pending-toggle", true));
    rt.frame(0.02);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(
        rt.state.agent.as_ref().unwrap().dock_collapsed,
        "Enter on pending-toggle must collapse the dock"
    );
    assert!(
        perm_rx.try_recv().is_err() && form_rx.try_recv().is_err(),
        "Enter on pending-toggle must not submit or cancel a ready Question"
    );
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(
        !rt.state.agent.as_ref().unwrap().dock_collapsed,
        "Enter on collapsed pending-toggle must re-expand the dock"
    );
    assert!(perm_rx.try_recv().is_err() && form_rx.try_recv().is_err());

    // Enter on pending-external-preview opens the external request without Answer or Cancel.
    rt.frame(0.85);
    rt.update(|_, tx| tx.focus("pending-external-preview", true));
    rt.frame(0.02);
    assert_eq!(
        focused_key(&mut rt).as_deref(),
        Some("pending-external-preview")
    );
    send_key(&mut rt, Key::Enter, Mods::default());
    assert_eq!(
        rt.state.agent.as_ref().unwrap().selected,
        "ext-1",
        "Enter on pending-external-preview must switch to the external request"
    );
    assert!(
        perm_rx.try_recv().is_err() && form_rx.try_recv().is_err(),
        "Enter on pending-external-preview must not submit or cancel a ready Question"
    );
}

fn a11y_node<'a>(
    tree: &'a rune::rune_json::Value,
    key: &str,
) -> Option<&'a rune::rune_json::Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| a11y_node(child, key))
}

#[test]
fn scalar_question_custom_editor_is_multiline_and_keeps_guard_ime_and_multiselect_intact() {
    // 1. Verified scalar Question uses multiline Custom answer with Enter/Shift+Enter newlines,
    //    verbatim commas/newlines, caret scroll past 6 lines, and Mod+Enter dock submit.
    let (mut rt, _perm_rx, form_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form("q-custom", vec![single_choice_field("q0")])];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-custom".into();
        },
        view_en,
    );
    let custom_key = crate::agent_forms::custom_editor_key("q0");

    // Accessibility exposes multiline-text-input and localized Custom answer label.
    let tree = rt.accessibility_json();
    let custom_input = a11y_node(
        a11y_node(&tree, &custom_key).expect("custom-q0 node"),
        "input",
    )
    .expect("custom-q0 inner input");
    assert_eq!(custom_input["role"], "multiline-text-input");
    assert_eq!(custom_input["name"], "Mode · Custom answer");

    // Digit n+1 (3) jumps focus into the multiline custom editor and lifts the arrival guard.
    let fast_key = crate::agent_forms::string_option_key("q0", "fast");
    rt.update(|_, tx| tx.focus(fast_key.clone(), true));
    rt.frame(0.02);
    send_key(&mut rt, Key::Text("3".into()), Mods::default());
    assert!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-custom".into(), "q0".into())]
            .custom
            .focused
    );
    send_key(&mut rt, Key::Text("alpha, beta".into()), Mods::default());
    send_key(&mut rt, Key::Enter, Mods::default());
    send_key(&mut rt, Key::Text("line 2".into()), Mods::default());
    send_key(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    rt.paste("line 3\r\nline 4\nline 5\nline 6\nline 7\nline 8");
    for _ in 0..35 {
        rt.frame(0.02);
    }
    assert!(form_rx.try_recv().is_err());

    let expected = "alpha, beta\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7\nline 8";
    assert_eq!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-custom".into(), "q0".into())]
            .custom
            .text,
        expected
    );

    // Caret past 6 lines scrolls the editor's own internal viewport rather than growing unboundedly.
    let scroll_path = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("scroll") && e.path.contains(&format!("/{custom_key}/")))
        .expect("custom-q0 internal scroll viewport")
        .path;
    let (_, max_y) = rt
        .scroll_max_f64(&scroll_path)
        .expect("custom-q0 inner vertical scroll range");
    let (_, offset_y) = rt
        .scroll_offset_f64(&scroll_path)
        .expect("custom-q0 inner vertical scroll offset");
    assert!(max_y > 0.0, "overflowing custom answer must scroll");
    assert!(
        offset_y > 0.0,
        "caret on line 8 must scroll internal custom viewport down"
    );

    // Mod+Enter dispatches the verbatim multiline/comma answer through the dock.
    send_key(
        &mut rt,
        Key::Enter,
        Mods {
            ctrl: true,
            ..Mods::default()
        },
    );
    match form_rx.try_recv() {
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, expected_kind), _)) => {
            assert_eq!(id, "q-custom");
            assert_eq!(answer, json!({"q0": expected}));
            assert_eq!(expected_kind, Some(FormKind::Question));
        }
        other => panic!("expected verbatim multiline Answer, got {}", other.is_ok()),
    }

    // 2. Arrival guard (800 ms) still blocks early Ctrl+Enter from a prefilled scalar custom
    //    editor without inserting a stray newline, and IME blocks both Enter and Ctrl+Enter.
    let (mut rt_guard, _, guard_rx) = runtime_with_channels(
        |ui| {
            let mut field = single_choice_field("q0");
            field["default"] = json!("prefilled");
            ui.forms = vec![question_form("q-early", vec![field])];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-early".into();
        },
        view_en,
    );
    rt_guard.update(|s, tx| {
        let d = s
            .agent
            .as_mut()
            .unwrap()
            .drafts
            .get_mut(&("q-early".into(), "q0".into()))
            .unwrap();
        d.custom.focused = true;
        tx.focus(custom_key.clone(), false);
    });
    rt_guard.frame(0.02);
    send_key(
        &mut rt_guard,
        Key::Enter,
        Mods {
            ctrl: true,
            ..Mods::default()
        },
    );
    assert!(
        guard_rx.try_recv().is_err(),
        "800 ms arrival guard must still block Ctrl+Enter from custom textarea"
    );
    assert_eq!(
        rt_guard.state.agent.as_ref().unwrap().drafts[&("q-early".into(), "q0".into())]
            .custom
            .text,
        "prefilled",
        "guarded Ctrl+Enter must not insert a newline"
    );
    rt_guard.frame(0.85);
    rt_guard.update(|s, _| {
        s.agent
            .as_mut()
            .unwrap()
            .drafts
            .get_mut(&("q-early".into(), "q0".into()))
            .unwrap()
            .custom
            .ime(&rune::edit::Ime::Preedit("ni".into(), None, Vec::new()));
    });
    rt_guard.frame(0.02);
    send_key(&mut rt_guard, Key::Enter, Mods::default());
    send_key(
        &mut rt_guard,
        Key::Enter,
        Mods {
            ctrl: true,
            ..Mods::default()
        },
    );
    assert!(
        guard_rx.try_recv().is_err(),
        "IME preedit must block Ctrl+Enter submission"
    );
    assert_eq!(
        rt_guard.state.agent.as_ref().unwrap().drafts[&("q-early".into(), "q0".into())]
            .custom
            .text,
        "prefilled",
        "IME preedit must block Enter newline insertion"
    );

    // 3. Multiselect Question keeps single-line custom input (comma/newline separator contract).
    let (mut rt_multi, _, _) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form("q-multi", vec![multi_choice_field("q0")])];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-multi".into();
        },
        view_en,
    );
    let multi_tree = rt_multi.accessibility_json();
    let multi_input = a11y_node(
        a11y_node(&multi_tree, &custom_key).expect("multiselect custom-q0"),
        "input",
    )
    .expect("multiselect inner input");
    assert_ne!(multi_input["role"], "multiline-text-input");
    assert_eq!(multi_input["name"], "Targets · Other values");
    click(&mut rt_multi, &custom_key);
    rt_multi.paste("one\ntwo");
    rt_multi.frame(0.02);
    send_key(&mut rt_multi, Key::Enter, Mods::default());
    assert_eq!(
        rt_multi.state.agent.as_ref().unwrap().drafts[&("q-multi".into(), "q0".into())]
            .custom
            .text,
        "one two"
    );

    // 4. Unmarked same-shape Form (kind: None) keeps single-line custom input.
    let (mut rt_plain, _, _) = runtime_with_channels(
        |ui| {
            let mut unmarked = question_form("f-plain", vec![single_choice_field("q0")]);
            unmarked.kind = None;
            ui.forms = vec![unmarked];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "f-plain".into();
        },
        view_en,
    );
    let plain_tree = rt_plain.accessibility_json();
    let plain_input = a11y_node(
        a11y_node(&plain_tree, &custom_key).expect("unmarked custom-q0"),
        "input",
    )
    .expect("unmarked inner input");
    assert_ne!(plain_input["role"], "multiline-text-input");
    assert_eq!(plain_input["name"], "Mode · Other values");
    click(&mut rt_plain, &custom_key);
    rt_plain.paste("a\nb");
    rt_plain.frame(0.02);
    assert_eq!(
        rt_plain.state.agent.as_ref().unwrap().drafts[&("f-plain".into(), "q0".into())]
            .custom
            .text,
        "a b"
    );
}

fn find_a11y_role<'a>(
    tree: &'a rune::rune_json::Value,
    role: &str,
) -> Option<&'a rune::rune_json::Value> {
    if tree["role"] == role {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_a11y_role(child, role))
}

fn has_a11y_action(node: &rune::rune_json::Value, action: &str) -> bool {
    node["actions"]
        .as_array()
        .is_some_and(|actions| actions.iter().any(|a| a == action))
}

#[test]
fn verified_question_renders_safe_prompt_markdown_and_keeps_shortcuts_while_unmarked_form_stays_plain()
 {
    let mount_prompt = |id: &str, desc: &str, kind: Option<FormKind>| {
        runtime_with_channels(
            |ui| {
                let mut field = single_choice_field("q0");
                field["description"] = json!(desc);
                let mut form = question_form(id, vec![field]);
                form.kind = kind;
                ui.forms = vec![form];
                crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
                ui.selected = id.into();
            },
            view_en,
        )
    };

    let safe_desc = "Choose mode:\n\n- [ ] Use `fast` or **deep**";
    let (mut rt, _perm_rx, form_rx) = mount_prompt("q-md", safe_desc, Some(FormKind::Question));
    let tree = rt.accessibility_json();
    let fields = a11y_node(&tree, "pending-fields").expect("pending-fields");
    assert!(find_a11y_role(fields, "list").is_some());
    let task = find_a11y_role(fields, "check-box").expect("read-only task check-box");
    assert!(
        !has_a11y_action(task, "click") && !has_a11y_action(task, "focus"),
        "rendered Question task checkbox must stay read-only"
    );
    assert!(find_a11y_role(fields, "link").is_none());

    // Keyboard choice shortcuts remain unaffected with rendered Markdown above the options.
    let fast_key = crate::agent_forms::string_option_key("q0", "fast");
    rt.update(|_, tx| tx.focus(fast_key.clone(), true));
    rt.frame(0.85);
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    match form_rx.try_recv() {
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, expected_kind), _)) => {
            assert_eq!(id, "q-md");
            assert_eq!(answer, json!({"q0": "fast"}));
            assert_eq!(expected_kind, Some(FormKind::Question));
        }
        other => panic!("expected Question Answer, got {}", other.is_ok()),
    }

    // Verified Question preserves leading indentation before admission (4-space indented code
    // block), and same-ID replacement with unsafe link + 2 leading spaces invalidates memo and
    // falls back to exact untrimmed raw text.
    let (mut rt_replace, _, _) =
        mount_prompt("q-md-same", "    cargo test", Some(FormKind::Question));
    let indent_tree = rt_replace.accessibility_json();
    let indent_fields = a11y_node(&indent_tree, "pending-fields").expect("pending-fields");
    assert!(find_a11y_role(indent_fields, "code").is_some());

    let unsafe_desc = "  **See** [docs](https://example.com/guide)  ";
    rt_replace.update(|s, _| {
        let a = s.agent.as_mut().unwrap();
        let mut field = single_choice_field("q0");
        field["description"] = json!(unsafe_desc);
        a.forms = vec![question_form("q-md-same", vec![field])];
        crate::agent_forms::seed(&a.forms, &mut a.drafts);
    });
    rt_replace.frame(0.02);
    let fb_tree = rt_replace.accessibility_json();
    let fb_fields = a11y_node(&fb_tree, "pending-fields").expect("pending-fields");
    assert!(find_a11y_role(fb_fields, "code").is_none());
    assert!(find_a11y_role(fb_fields, "link").is_none());
    assert!(
        rt_replace
            .elements()
            .iter()
            .any(|e| e.text.as_deref() == Some(unsafe_desc))
    );

    // Unmarked Form (kind: None) with identical Markdown keeps plain text unchanged.
    let (rt_plain, _, _) = mount_prompt("f-md-plain", safe_desc, None);
    let plain_tree = rt_plain.accessibility_json();
    let plain_fields = a11y_node(&plain_tree, "pending-fields").expect("pending-fields");
    assert!(find_a11y_role(plain_fields, "list").is_none());
    assert!(find_a11y_role(plain_fields, "check-box").is_none());
    assert!(
        rt_plain
            .elements()
            .iter()
            .any(|e| e.text.as_deref() == Some(safe_desc))
    );
}
