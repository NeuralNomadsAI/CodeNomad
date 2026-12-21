use super::question_shortcuts::{
    focused_key, multi_choice_field, question_form, send_key, single_choice_field,
};
use super::*;
use crate::agent_api::ToolSource;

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

#[test]
fn answer_question_button_keyboard_obeys_arrival_guard_while_pointer_click_stays_immediate() {
    let (mut rt, _perm_rx, form_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form("q-a", vec![single_choice_field("q0")])];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-a".into();
        },
        view_en,
    );
    rt.frame(0.85);
    rt.update(|_, tx| tx.focus("answer-question", true));
    rt.frame(0.02);

    // Replace Question while focus remains on static "answer-question".
    rt.update(|s, _| {
        let a = s.agent.as_mut().unwrap();
        a.forms = vec![question_form("q-b", vec![single_choice_field("q0")])];
        crate::agent_forms::seed(&a.forms, &mut a.drafts);
        a.selected = "q-b".into();
    });
    rt.frame(0.02);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("answer-question"));

    // Within 800 ms, Space, Enter and repeats must not submit or lift the arrival guard.
    send_key(&mut rt, Key::Text(" ".into()), Mods::default());
    send_key(&mut rt, Key::Enter, Mods::default());
    rt.repeat_key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.repeat_key(KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert!(
        form_rx.try_recv().is_err(),
        "Space/Enter/repeat on answer-question must respect the 800 ms replacement guard"
    );

    // A deliberate pointer click on answer-question stays immediate within 800 ms.
    click(&mut rt, "answer-question");
    assert!(matches!(
        form_rx.try_recv(),
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _), _))
            if id == "q-b" && answer == json!({})
    ));

    // After 800 ms elapses, Space on focused answer-question submits normally.
    let (mut rt2, _, rx2) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form("q-c", vec![single_choice_field("q0")])];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-c".into();
        },
        view_en,
    );
    rt2.update(|_, tx| tx.focus("answer-question", true));
    rt2.frame(0.85);
    send_key(&mut rt2, Key::Text(" ".into()), Mods::default());
    assert!(matches!(
        rx2.try_recv(),
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _), _))
            if id == "q-c" && answer == json!({})
    ));
}

#[test]
fn bare_enter_never_submits_empty_or_partial_multi_field_question_and_keeps_button_submit() {
    let (mut rt, _perm_rx, form_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form(
                "q-mix",
                vec![single_choice_field("q0"), multi_choice_field("q1")],
            )];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-mix".into();
        },
        view_en,
    );
    rt.frame(0.85);

    let q0_fast = crate::agent_forms::string_option_key("q0", "fast");
    let q1_web = crate::agent_forms::multi_option_key("q1", "web");

    // Bare Enter on container with no answers must not submit {}; it focuses the first unanswered field.
    rt.update(|_, tx| tx.focus(rune_theme_codenomad::form_controls::FORM_FOCUS_ANCHOR, true));
    rt.frame(0.02);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(
        form_rx.try_recv().is_err(),
        "bare Enter on container must never submit an empty multi-field Question"
    );
    assert_eq!(focused_key(&mut rt).as_deref(), Some(q0_fast.as_str()));

    // Bare Enter on last multiselect while q0 is unanswered must not submit; it navigates to q0.
    rt.update(|_, tx| tx.focus(q1_web.clone(), true));
    rt.frame(0.02);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(
        form_rx.try_recv().is_err(),
        "bare Enter on last multiselect must not skip unanswered earlier fields"
    );
    assert_eq!(focused_key(&mut rt).as_deref(), Some(q0_fast.as_str()));

    // Answer q0 (advances to q1), then bare Enter with q1 still empty must not submit partial answer.
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    assert_eq!(focused_key(&mut rt).as_deref(), Some(q1_web.as_str()));
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(
        form_rx.try_recv().is_err(),
        "bare Enter on empty last multiselect must not submit partial multi-field answer"
    );

    // Toggle q1 and press bare Enter -> now every field is answered and Enter submits both.
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(matches!(
        form_rx.try_recv(),
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _), _))
            if id == "q-mix" && answer == json!({"q0": "fast", "q1": ["web"]})
    ));

    // Deliberate Submit button click still submits optional multi-field Questions when left empty.
    let (mut opt_rt, _, opt_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form(
                "q-opt",
                vec![single_choice_field("q0"), multi_choice_field("q1")],
            )];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-opt".into();
        },
        view_en,
    );
    click(&mut opt_rt, "answer-question");
    assert!(matches!(
        opt_rx.try_recv(),
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _), _))
            if id == "q-opt" && answer == json!({})
    ));
}

#[test]
fn macos_cmd_logo_works_for_questions_and_forms_while_windows_logo_never_submits() {
    let mac_cmd = Mods {
        cmd: true,
        logo: true,
        ..Mods::default()
    };
    let win_logo = Mods {
        logo: true,
        ..Mods::default()
    };
    let ctrl_win = Mods {
        ctrl: true,
        cmd: true,
        logo: true,
        ..Mods::default()
    };

    let (mut rt, _perm_rx, form_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form("q-mac", vec![single_choice_field("q0")])];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-mac".into();
        },
        view_en,
    );
    let custom_key = crate::agent_forms::custom_editor_key("q0");
    rt.update(|_, tx| tx.focus(custom_key.clone(), true));
    rt.frame(0.02);

    // Within 800 ms: macOS Cmd+Enter is caught by the arrival guard.
    send_key(&mut rt, Key::Enter, mac_cmd);
    assert!(form_rx.try_recv().is_err());

    // macOS Cmd+V (cmd + logo) in custom text input lifts the guard immediately.
    send_key(&mut rt, Key::Command('v'), mac_cmd);

    // Windows Logo+Enter and Ctrl+Logo+Enter never submit.
    send_key(&mut rt, Key::Enter, win_logo);
    send_key(&mut rt, Key::Enter, ctrl_win);
    assert!(form_rx.try_recv().is_err());

    // macOS Cmd+Enter submits after the Cmd+V interaction lifted the guard.
    send_key(&mut rt, Key::Enter, mac_cmd);
    assert!(matches!(
        form_rx.try_recv(),
        Ok(PendingJob::Act(Action::Answer(id, _, _, _), _)) if id == "q-mac"
    ));

    // Non-Question Form accepts macOS Cmd+Enter while rejecting standalone Logo and Ctrl+Logo.
    let other_form = Form {
        id: "form-mac".into(),
        title: "Web Search".into(),
        fields: vec![json!({
            "key": "choice",
            "type": "string",
            "required": true,
            "custom": false,
            "default": "allow",
            "options": [{"value": "allow", "label": "Allow"}]
        })],
        tool: None,
        infer_websearch: true,
        owner: FormOwner::Session,
    };
    let (mut frt, _, frx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![other_form];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "form-mac".into();
        },
        view_en,
    );
    frt.update(|_, tx| tx.focus("pending-toggle", true));
    frt.frame(0.02);
    send_key(&mut frt, Key::Enter, win_logo);
    send_key(&mut frt, Key::Enter, ctrl_win);
    assert!(frx.try_recv().is_err());
    send_key(&mut frt, Key::Enter, mac_cmd);
    assert!(matches!(
        frx.try_recv(),
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _), _))
            if id == "form-mac" && answer == json!({"choice": "allow"})
    ));
}

#[test]
fn physical_digit_row_selects_options_without_affecting_text_or_shifted_symbols() {
    let send_physical =
        |rt: &mut Runtime<State>, code: rune::PhysicalKeyCode, text: &str, mods: Mods| {
            rt.physical_key_input(
                rune::PhysicalInput::Key {
                    key: code,
                    mods,
                    pressed: true,
                    repeat: false,
                    text: None,
                    consumed_mods: Mods::default(),
                },
                KeyEvent {
                    key: Key::Text(text.into()),
                    mods,
                },
                text.chars().next(),
            );
            rt.frame(0.02);
        };

    let (mut rt, _perm_rx, form_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form("q-phys", vec![single_choice_field("q0")])];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-phys".into();
        },
        view_en,
    );
    rt.frame(0.85);
    let fast_key = crate::agent_forms::string_option_key("q0", "fast");
    let custom_key = crate::agent_forms::custom_editor_key("q0");

    // Shift+Digit1 producing "!" must not select option 1.
    rt.update(|_, tx| tx.focus(fast_key.clone(), true));
    rt.frame(0.02);
    send_physical(
        &mut rt,
        rune::PhysicalKeyCode::Digit1,
        "!",
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert!(form_rx.try_recv().is_err());

    // Inside custom text input, physical Digit1 ("&" on AZERTY) must stay in the field.
    click(&mut rt, &custom_key);
    send_physical(&mut rt, rune::PhysicalKeyCode::Digit1, "&", Mods::default());
    assert!(form_rx.try_recv().is_err());
    assert_eq!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-phys".into(), "q0".into())]
            .custom
            .text,
        "&"
    );

    // Outside text input, unshifted physical Digit1 ("&" on AZERTY) selects and submits option 1.
    rt.update(|s, tx| {
        let d = s
            .agent
            .as_mut()
            .unwrap()
            .drafts
            .get_mut(&("q-phys".into(), "q0".into()))
            .unwrap();
        d.custom = TextEdit::new("");
        tx.focus(fast_key.clone(), true);
    });
    rt.frame(0.02);
    send_physical(&mut rt, rune::PhysicalKeyCode::Digit1, "&", Mods::default());
    assert!(matches!(
        form_rx.try_recv(),
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _), _))
            if id == "q-phys" && answer == json!({"q0": "fast"})
    ));
}
