use super::*;
use crate::agent_api::ToolSource;

fn question_form(id: &str, fields: Vec<serde_json::Value>) -> Form {
    Form {
        id: id.into(),
        title: "Questions".into(),
        fields,
        tool: Some(ToolSource {
            message: "msg_q1".into(),
            call: "call_q1".into(),
        }),
        infer_websearch: false,
        owner: FormOwner::Session,
    }
}

fn single_choice_field(key: &str) -> serde_json::Value {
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

fn multi_choice_field(key: &str) -> serde_json::Value {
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

fn send_key(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    rt.frame(0.02);
}

fn focused_key(rt: &mut Runtime<State>) -> Option<String> {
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
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _), _)) => {
            assert_eq!(id, "q-1");
            assert_eq!(answer, json!({"q0": "deep"}));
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
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _), _)) => {
            assert_eq!(id, "q-2");
            assert_eq!(answer, json!({"q0": "fast"}));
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
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _), _)) => {
            assert_eq!(id, "q-multi");
            assert_eq!(answer, json!({"q0": ["desktop"]}));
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
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _), _)) => {
            assert_eq!(id, "q-pair");
            assert_eq!(answer, json!({"q0": "fast", "q1": "deep"}));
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
fn question_shortcuts_reject_stale_locked_collapsed_and_replaced_requests() {
    let (mut rt, _perm_rx, form_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form("q-old", vec![single_choice_field("q0")])];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-old".into();
        },
        view_en,
    );
    rt.frame(0.85);
    let fast_key = crate::agent_forms::string_option_key("q0", "fast");
    rt.update(|_, tx| tx.focus(fast_key.clone(), true));
    rt.frame(0.02);

    // Stale read (reading newer generation) locks Question shortcuts.
    rt.update(|s, _| {
        let a = s.agent.as_mut().unwrap();
        a.forms_lane.generation += 1;
        a.forms_lane.reading = true;
    });
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(
        form_rx.try_recv().is_err(),
        "stale reading generation must block question shortcuts"
    );

    // Restore settled generation, then replace the form BEFORE rendering a new frame.
    rt.update(|s, _| {
        let a = s.agent.as_mut().unwrap();
        a.forms_lane.reading = false;
        a.confirmed_forms_generation = a.forms_lane.generation;
        a.forms = vec![question_form("q-new", vec![single_choice_field("q0")])];
        crate::agent_forms::seed(&a.forms, &mut a.drafts);
        a.selected = "q-new".into();
    });
    rt.key(KeyEvent {
        key: Key::Text("1".into()),
        mods: Mods::default(),
    });
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    assert!(
        form_rx.try_recv().is_err(),
        "unrendered replacement request must block stale submit keys"
    );

    // Rendering the replacement arms a fresh 800 ms guard.
    rt.frame(0.02);
    rt.update(|_, tx| tx.focus(fast_key.clone(), true));
    rt.frame(0.02);
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    assert!(
        form_rx.try_recv().is_err(),
        "newly rendered replacement must start a fresh 800 ms guard"
    );

    // Collapsing clears the guard; re-expanding starts a fresh 800 ms window.
    rt.frame(0.85);
    rt.update(|s, _| s.agent.as_mut().unwrap().dock_collapsed = true);
    rt.frame(0.02);
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    assert!(
        form_rx.try_recv().is_err(),
        "collapsed dock must ignore digit shortcuts"
    );
    rt.update(|s, _| s.agent.as_mut().unwrap().dock_collapsed = false);
    rt.frame(0.02);
    rt.update(|_, tx| tx.focus(fast_key.clone(), true));
    rt.frame(0.02);
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    assert!(
        form_rx.try_recv().is_err(),
        "re-expanded question must re-arm the 800 ms guard"
    );
    rt.frame(0.85);
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    match form_rx.try_recv() {
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _), _)) => {
            assert_eq!(id, "q-new");
            assert_eq!(answer, json!({"q0": "fast"}));
        }
        other => panic!(
            "expected replacement Answer after fresh 800 ms window, got {}",
            other.is_ok()
        ),
    }
}

#[test]
fn question_same_id_and_options_with_changed_prompt_or_tool_rearms_guard() {
    let (mut rt, _perm_rx, form_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form("q-same", vec![single_choice_field("q0")])];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-same".into();
        },
        view_en,
    );
    rt.frame(0.85);
    let fast_key = crate::agent_forms::string_option_key("q0", "fast");
    rt.update(|_, tx| tx.focus(fast_key.clone(), true));
    rt.frame(0.02);

    // Replace prompt text (description) while keeping identical id, tool and options.
    let mut updated_field = single_choice_field("q0");
    updated_field["description"] = json!("Deploy to production now?");
    rt.update(|s, _| {
        let a = s.agent.as_mut().unwrap();
        a.forms = vec![question_form("q-same", vec![updated_field.clone()])];
        crate::agent_forms::seed(&a.forms, &mut a.drafts);
    });
    // Before next render: Enter, Ctrl+Enter and 1 must be blocked.
    rt.key(KeyEvent {
        key: Key::Text("1".into()),
        mods: Mods::default(),
    });
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    assert!(
        form_rx.try_recv().is_err(),
        "prompt replacement with identical id/options must block stale keys before render"
    );

    // After rendering the updated prompt, a fresh 800 ms guard must block immediate submit.
    rt.frame(0.02);
    rt.update(|_, tx| tx.focus(fast_key.clone(), true));
    rt.frame(0.02);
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
        "rendered prompt change with same id/options must re-arm the 800 ms guard"
    );

    // Changing tool identity with identical id/options/prompt also re-arms the guard.
    rt.frame(0.85);
    rt.update(|s, _| {
        let a = s.agent.as_mut().unwrap();
        let mut next = question_form("q-same", vec![updated_field]);
        next.tool = Some(ToolSource {
            message: "msg_q2".into(),
            call: "call_q2".into(),
        });
        a.forms = vec![next];
        crate::agent_forms::seed(&a.forms, &mut a.drafts);
    });
    rt.frame(0.02);
    rt.update(|_, tx| tx.focus(fast_key.clone(), true));
    rt.frame(0.02);
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    assert!(
        form_rx.try_recv().is_err(),
        "tool source change with same id/options must re-arm the 800 ms guard"
    );

    // After the fresh 800 ms window, bare Enter submits the updated Question.
    rt.frame(0.85);
    send_key(&mut rt, Key::Enter, Mods::default());
    match form_rx.try_recv() {
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _), _)) => {
            assert_eq!(id, "q-same");
            assert_eq!(answer, json!({"q0": "fast"}));
        }
        other => panic!(
            "expected Answer after tool-change 800 ms window, got {}",
            other.is_ok()
        ),
    }
}

#[test]
fn question_keys_stay_scoped_to_dock_and_keep_other_forms_ctrl_enter() {
    // Focus in composer input (outside dock): typing 1 or Enter never triggers Question.
    let (mut rt, _perm_rx, form_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form("q-scope", vec![single_choice_field("q0")])];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-scope".into();
        },
        view_en,
    );
    rt.frame(0.85);
    rt.update(|_, tx| tx.focus("input", true));
    rt.frame(0.02);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("input"));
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
        "digits and Enter typed in composer must never reach Question shortcuts"
    );
    assert!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-scope".into(), "q0".into())]
            .choice
            .is_none()
    );

    // Non-Question provider Form still supports Ctrl+Enter when valid while ignoring 1-9.
    let ws_form = Form {
        id: "ws-ctrl".into(),
        title: "Web Search".into(),
        fields: vec![json!({
            "key": "choice",
            "type": "string",
            "required": true,
            "custom": false,
            "default": "allow",
            "options": [
                {"value": "allow", "label": "Allow"},
                {"value": "choose", "label": "Choose"},
                {"value": "disable", "label": "Disable"}
            ]
        })],
        tool: None,
        infer_websearch: true,
        owner: FormOwner::Session,
    };
    let (mut wrt, _, wrx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![ws_form];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "ws-ctrl".into();
        },
        view_en,
    );
    wrt.update(|_, tx| tx.focus("pending-toggle", true));
    wrt.frame(0.02);
    send_key(&mut wrt, Key::Text("2".into()), Mods::default());
    assert!(wrx.try_recv().is_err());
    send_key(
        &mut wrt,
        Key::Enter,
        Mods {
            ctrl: true,
            ..Mods::default()
        },
    );
    match wrx.try_recv() {
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _), _)) => {
            assert_eq!(id, "ws-ctrl");
            assert_eq!(answer, json!({"choice": "allow"}));
        }
        other => panic!(
            "expected non-question Form Ctrl+Enter to keep submitting, got {}",
            other.is_ok()
        ),
    }
}
