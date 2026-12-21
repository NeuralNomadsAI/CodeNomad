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

    // Typing digits and Enter inside custom text field must stay in the field.
    let custom_key = crate::agent_forms::custom_editor_key("q0");
    click(&mut rt, &custom_key);
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(form_rx.try_recv().is_err());
    assert_eq!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-guard".into(), "q0".into())]
            .custom
            .text,
        "1"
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
