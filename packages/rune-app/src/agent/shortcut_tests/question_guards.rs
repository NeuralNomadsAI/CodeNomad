use super::question_shortcuts::{
    focused_key, multi_choice_field, question_form, send_key, single_choice_field,
};
use super::*;
use crate::agent_api::{FormKind, ToolSource};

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

    // Each stale key queued after replacing q-old -> q-new via rt.update runs on the next frame
    // BEFORE q-new paints and must emit nothing on either channel.
    for key in [Key::Text("1".into()), Key::Enter] {
        let (mut rrt, rperm_rx, rform_rx) = runtime_with_channels(
            |ui| {
                ui.forms = vec![question_form("q-old", vec![single_choice_field("q0")])];
                crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
                ui.selected = "q-old".into();
            },
            view_en,
        );
        rrt.frame(0.85);
        rrt.update(|_, tx| tx.focus(fast_key.clone(), true));
        rrt.frame(0.02);
        rrt.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            a.forms = vec![question_form("q-new", vec![single_choice_field("q0")])];
            crate::agent_forms::seed(&a.forms, &mut a.drafts);
            a.selected = "q-new".into();
        });
        rrt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rrt.frame(0.02);
        assert!(
            rperm_rx.try_recv().is_err() && rform_rx.try_recv().is_err(),
            "unrendered replacement request must block stale submit key on frame drain"
        );
    }

    // Restore settled generation, replace with q-new and paint: newly painted replacement arms
    // a fresh 800 ms guard.
    rt.update(|s, _| {
        let a = s.agent.as_mut().unwrap();
        a.forms_lane.reading = false;
        a.confirmed_forms_generation = a.forms_lane.generation;
        a.forms = vec![question_form("q-new", vec![single_choice_field("q0")])];
        crate::agent_forms::seed(&a.forms, &mut a.drafts);
        a.selected = "q-new".into();
    });
    rt.frame(0.02);
    rt.update(|_, tx| tx.focus(fast_key.clone(), true));
    rt.frame(0.02);
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    assert!(
        _perm_rx.try_recv().is_err() && form_rx.try_recv().is_err(),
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
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, expected_kind), _)) => {
            assert_eq!(id, "q-new");
            assert_eq!(answer, json!({"q0": "fast"}));
            assert_eq!(expected_kind, Some(FormKind::Question));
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

    // Before next render: each individual stale key (1, Enter, Ctrl+Enter) drained on the next
    // frame must emit nothing on either channel.
    for (key, mods) in [
        (Key::Text("1".into()), Mods::default()),
        (Key::Enter, Mods::default()),
        (
            Key::Enter,
            Mods {
                ctrl: true,
                ..Mods::default()
            },
        ),
    ] {
        let (mut prt, pperm_rx, pform_rx) = runtime_with_channels(
            |ui| {
                ui.forms = vec![question_form("q-same", vec![single_choice_field("q0")])];
                crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
                ui.selected = "q-same".into();
            },
            view_en,
        );
        prt.frame(0.85);
        prt.update(|_, tx| tx.focus(fast_key.clone(), true));
        prt.frame(0.02);
        prt.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            a.forms = vec![question_form("q-same", vec![updated_field.clone()])];
            crate::agent_forms::seed(&a.forms, &mut a.drafts);
        });
        prt.key(KeyEvent { key, mods });
        prt.frame(0.02);
        assert!(
            pperm_rx.try_recv().is_err() && pform_rx.try_recv().is_err(),
            "prompt replacement with identical id/options must block stale key on frame drain"
        );
    }

    // After rendering the updated prompt, a fresh 800 ms guard must block immediate submit.
    rt.update(|s, _| {
        let a = s.agent.as_mut().unwrap();
        a.forms = vec![question_form("q-same", vec![updated_field.clone()])];
        crate::agent_forms::seed(&a.forms, &mut a.drafts);
    });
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
        _perm_rx.try_recv().is_err() && form_rx.try_recv().is_err(),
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
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, expected_kind), _)) => {
            assert_eq!(id, "q-same");
            assert_eq!(answer, json!({"q0": "fast"}));
            assert_eq!(expected_kind, Some(FormKind::Question));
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
    rt.update(|_, tx| tx.focus("composer", true));
    rt.frame(0.02);
    let mut in_composer = false;
    rt.update(|_, tx| in_composer = tx.focus_within("composer"));
    assert!(
        in_composer,
        "focus must land inside composer, not dock custom input"
    );
    assert_eq!(focused_key(&mut rt).as_deref(), Some("input"));
    assert!(rt.state.draft.focused);
    assert!(
        !rt.state.agent.as_ref().unwrap().drafts[&("q-scope".into(), "q0".into())]
            .custom
            .focused
    );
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
    assert!(
        rt.state.agent.as_ref().unwrap().drafts[&("q-scope".into(), "q0".into())]
            .custom
            .text
            .is_empty()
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
        kind: None,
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
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, expected_kind), _)) => {
            assert_eq!(id, "ws-ctrl");
            assert_eq!(answer, json!({"choice": "allow"}));
            assert_eq!(expected_kind, None);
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
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, Some(FormKind::Question)), _))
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
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, Some(FormKind::Question)), _))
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

    // Bare Enter on the actionless form-header anchor must never submit {} or hijack focus.
    rt.update(|_, tx| tx.focus(rune_theme_codenomad::form_controls::FORM_FOCUS_ANCHOR, true));
    rt.frame(0.02);
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(
        form_rx.try_recv().is_err(),
        "bare Enter on container must never submit an empty multi-field Question"
    );
    assert_eq!(
        focused_key(&mut rt).as_deref(),
        Some(rune_theme_codenomad::form_controls::FORM_FOCUS_ANCHOR)
    );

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
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, Some(FormKind::Question)), _))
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
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, Some(FormKind::Question)), _))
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
    let clipboard = rune::clipboard::memory();
    clipboard.set_text("pasted-mac");
    rt.use_clipboard(&clipboard);
    let custom_key = crate::agent_forms::custom_editor_key("q0");
    rt.update(|_, tx| tx.focus(custom_key.clone(), true));
    rt.frame(0.02);

    // Within 800 ms: macOS Cmd+Enter is caught by the arrival guard.
    send_key(&mut rt, Key::Enter, mac_cmd);
    assert!(form_rx.try_recv().is_err());

    // macOS Cmd+V (cmd + logo) in custom text input lifts the guard immediately; on macOS,
    // the memory clipboard settles the real paste request synchronously before later keys.
    send_key(&mut rt, Key::Command('v'), mac_cmd);
    assert!(!rt.has_pending_paste());
    rt.frame(0.0);

    // Windows Logo+Enter and Ctrl+Logo+Enter never submit.
    send_key(&mut rt, Key::Enter, win_logo);
    send_key(&mut rt, Key::Enter, ctrl_win);
    assert!(form_rx.try_recv().is_err());

    // macOS Cmd+Enter submits after the Cmd+V interaction lifted the guard.
    send_key(&mut rt, Key::Enter, mac_cmd);
    let expected_answer = if cfg!(target_os = "macos") {
        json!({"q0": "pasted-mac"})
    } else {
        json!({})
    };
    assert!(matches!(
        form_rx.try_recv(),
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, Some(FormKind::Question)), _))
            if id == "q-mac" && answer == expected_answer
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
        kind: None,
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
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, None), _))
            if id == "form-mac" && answer == json!({"choice": "allow"})
    ));

    // Permissions keep their existing contract: macOS Cmd+Enter (cmd + logo) adds no new approval.
    let (mut prt, perm_rx, _) = runtime_with_channels(
        |ui| {
            ui.permissions = vec![permission("perm-mac", true)];
            ui.reasons.insert("perm-mac".into(), TextEdit::new(""));
            ui.selected = "perm-mac".into();
        },
        view_en,
    );
    prt.update(|_, tx| tx.focus("pending-toggle", true));
    prt.frame(0.02);
    send_key(&mut prt, Key::Enter, mac_cmd);
    assert!(
        perm_rx.try_recv().is_err(),
        "Cmd+Enter (cmd + logo) must not introduce a new permission approval path"
    );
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
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, Some(FormKind::Question)), _))
            if id == "q-phys" && answer == json!({"q0": "fast"})
    ));
}

#[test]
fn unmarked_same_shape_form_and_question_to_form_requalification_block_accidental_submit() {
    let unmarked = Form {
        kind: None,
        ..question_form("q-req", vec![single_choice_field("q0")])
    };
    // Direct render of a non-Question Form with identical id/title/tool/fields/options ignores 1-9.
    let (mut urt, _, urx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![unmarked.clone()];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-req".into();
        },
        view_en,
    );
    urt.frame(0.85);
    let fast_key = crate::agent_forms::string_option_key("q0", "fast");
    urt.update(|_, tx| tx.focus(fast_key.clone(), true));
    urt.frame(0.02);
    send_key(&mut urt, Key::Text("1".into()), Mods::default());
    assert!(
        urx.try_recv().is_err(),
        "unmarked Form with identical Questions title/shape must never trigger Question digits"
    );
    assert!(
        urt.state.agent.as_ref().unwrap().drafts[&("q-req".into(), "q0".into())]
            .choice
            .is_none()
    );

    // Requalifying a rendered Question into a non-Question Form (same id/title/fields/options,
    // kind: None) before the next render: each individual stale key drained on the next frame
    // emits nothing on either channel, and only a deliberate action on the newly painted Form acts.
    for (key, mods) in [
        (Key::Text("1".into()), Mods::default()),
        (Key::Enter, Mods::default()),
        (Key::Text(" ".into()), Mods::default()),
        (
            Key::Enter,
            Mods {
                ctrl: true,
                ..Mods::default()
            },
        ),
        (
            Key::Enter,
            Mods {
                cmd: true,
                logo: true,
                ..Mods::default()
            },
        ),
    ] {
        let (mut rt, perm_rx, form_rx) = runtime_with_channels(
            |ui| {
                ui.forms = vec![question_form("q-req", vec![single_choice_field("q0")])];
                crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
                ui.selected = "q-req".into();
            },
            view_en,
        );
        rt.frame(0.85);
        rt.update(|_, tx| tx.focus("answer-question", true));
        rt.frame(0.02);

        rt.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            a.forms = vec![unmarked.clone()];
            crate::agent_forms::seed(&a.forms, &mut a.drafts);
        });
        rt.key(KeyEvent { key, mods });
        rt.frame(0.02);
        assert!(
            perm_rx.try_recv().is_err() && form_rx.try_recv().is_err(),
            "Question -> Form requalification must block stale submit key on frame drain"
        );

        // Once the frame has painted the non-Question Form, digits stay inert and Ctrl+Enter
        // submits deliberately with expected_kind == None.
        rt.update(|_, tx| tx.focus(fast_key.clone(), true));
        rt.frame(0.02);
        send_key(&mut rt, Key::Text("1".into()), Mods::default());
        assert!(perm_rx.try_recv().is_err() && form_rx.try_recv().is_err());
        send_key(
            &mut rt,
            Key::Enter,
            Mods {
                ctrl: true,
                ..Mods::default()
            },
        );
        assert!(perm_rx.try_recv().is_err());
        assert!(matches!(
            form_rx.try_recv(),
            Ok(PendingJob::Act(Action::Answer(id, _, _, _, None), _)) if id == "q-req"
        ));
    }
}

#[test]
fn closed_choice_question_without_tool_or_question_title_supports_digits_and_enter() {
    let closed = Form {
        id: "q-closed".into(),
        title: "Choose release channel".into(),
        fields: vec![json!({
            "key": "channel",
            "title": "Channel",
            "type": "string",
            "custom": false,
            "options": [
                {"value": "stable", "label": "Stable"},
                {"value": "beta", "label": "Beta"}
            ]
        })],
        tool: None,
        kind: Some(FormKind::Question),
        infer_websearch: false,
        owner: FormOwner::Session,
    };
    let (mut rt, _, form_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![closed];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-closed".into();
        },
        view_en,
    );
    rt.frame(0.85);
    let stable_key = crate::agent_forms::string_option_key("channel", "stable");
    rt.update(|_, tx| tx.focus(stable_key, true));
    rt.frame(0.02);

    // Closed choices (custom: false) ignore n + 1 (digit 3).
    send_key(&mut rt, Key::Text("3".into()), Mods::default());
    assert!(form_rx.try_recv().is_err());

    // Digit 2 selects beta and submits without requiring title "Questions", key q0 or tool.is_some().
    send_key(&mut rt, Key::Text("2".into()), Mods::default());
    assert!(matches!(
        form_rx.try_recv(),
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, Some(FormKind::Question)), _))
            if id == "q-closed" && answer == json!({"channel": "beta"})
    ));
}

#[test]
fn question_replaced_by_permission_before_paint_never_approves_or_denies_permission() {
    for (key, mods) in [
        (
            Key::Enter,
            Mods {
                ctrl: true,
                ..Mods::default()
            },
        ),
        (
            Key::Enter,
            Mods {
                cmd: true,
                ..Mods::default()
            },
        ),
        (Key::Enter, Mods::default()),
        (Key::Text(" ".into()), Mods::default()),
        (Key::Text("1".into()), Mods::default()),
        (Key::Text("y".into()), Mods::default()),
        (Key::Text("a".into()), Mods::default()),
        (
            Key::Text("A".into()),
            Mods {
                shift: true,
                ..Mods::default()
            },
        ),
        (Key::Text("n".into()), Mods::default()),
        (Key::Text("d".into()), Mods::default()),
        (Key::Escape, Mods::default()),
    ] {
        let (mut rt, perm_rx, form_rx) = runtime_with_channels(
            |ui| {
                ui.forms = vec![question_form("q-live", vec![single_choice_field("q0")])];
                ui.permissions = vec![permission("perm-wait", true)];
                ui.reasons.insert("perm-wait".into(), TextEdit::new(""));
                crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
                ui.selected = "q-live".into();
            },
            view_en,
        );
        rt.frame(0.85);
        rt.update(|_, tx| tx.focus("answer-question", true));
        rt.frame(0.02);

        // Settle the Question via forget_pending_request so reconcile_selected promotes perm-wait
        // BEFORE the next frame paints perm-wait, then inject ONE stale key and advance one frame.
        rt.update(|s, _| {
            s.agent
                .as_mut()
                .unwrap()
                .forget_pending_request(true, "q-live");
        });
        assert_eq!(rt.state.agent.as_ref().unwrap().selected, "perm-wait");
        rt.key(KeyEvent { key, mods });
        rt.frame(0.02);
        assert!(
            perm_rx.try_recv().is_err() && form_rx.try_recv().is_err(),
            "stale key addressed to Question must never approve or deny newly selected Permission"
        );
        assert!(
            !rt.state.agent.as_ref().unwrap().dock_collapsed,
            "stale key on rescued dock focus must never collapse newly selected Permission"
        );

        // Once the frame has painted perm-wait, a deliberate permission shortcut works normally.
        rt.update(|_, tx| tx.focus("allow_once", true));
        rt.frame(0.02);
        send_key(&mut rt, Key::Text("y".into()), Mods::default());
        assert!(form_rx.try_recv().is_err());
        assert!(matches!(
            perm_rx.try_recv(),
            Ok(PendingJob::Act(Action::Permission(id, decision, _, _, _), _))
                if id == "perm-wait" && decision == "once"
        ));
    }
}

#[test]
fn stale_form_action_clicks_block_on_reused_id_selection_collapse_and_homonymous_permission() {
    let mut replaced_field = single_choice_field("q0");
    replaced_field["description"] = json!("Approve production deploy?");
    let replaced = Form {
        kind: None,
        ..question_form("q-reuse", vec![replaced_field])
    };

    for button in ["answer-question", "cancel-question"] {
        // 1. Reused Form ID with changed kind/prompt before paint: stale click blocks, then
        //    deliberate click on the newly painted Form performs the expected action.
        let (mut rt, perm_rx, form_rx) = runtime_with_channels(
            |ui| {
                ui.forms = vec![question_form("q-reuse", vec![single_choice_field("q0")])];
                crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
                ui.selected = "q-reuse".into();
            },
            view_en,
        );
        rt.frame(0.02);
        let (bx, by) = rt
            .find(button)
            .unwrap_or_else(|| panic!("missing {button}"));
        rt.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            a.forms = vec![replaced.clone()];
            crate::agent_forms::seed(&a.forms, &mut a.drafts);
        });
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(0.02);
        assert!(
            perm_rx.try_recv().is_err() && form_rx.try_recv().is_err(),
            "stale {button} click on reused Form id must block before replacement paints"
        );
        click(&mut rt, button);
        assert!(perm_rx.try_recv().is_err());
        match (button, form_rx.try_recv()) {
            ("answer-question", Ok(PendingJob::Act(Action::Answer(id, _, _, _, None), _)))
                if id == "q-reuse" => {}
            ("cancel-question", Ok(PendingJob::Act(Action::Cancel(id, _), _)))
                if id == "q-reuse" => {}
            other => panic!(
                "expected deliberate {button} action after paint, got {}",
                other.1.is_ok()
            ),
        }

        // 2. Old Form stays queued in a.forms, but active selection moved, dock collapsed, or a
        //    homonymous Permission took priority before paint -> stale click must be ignored.
        let mutations: [fn(&mut Ui); 3] = [
            |a| {
                a.forms
                    .push(question_form("q-other", vec![single_choice_field("q0")]));
                crate::agent_forms::seed(&a.forms, &mut a.drafts);
                a.selected = "q-other".into();
            },
            |a| {
                a.dock_collapsed = true;
            },
            |a| {
                a.permissions.push(permission("q-reuse", true));
                a.reasons.insert("q-reuse".into(), TextEdit::new(""));
            },
        ];
        for mutate in mutations {
            let (mut mrt, mperm_rx, mform_rx) = runtime_with_channels(
                |ui| {
                    ui.forms = vec![question_form("q-reuse", vec![single_choice_field("q0")])];
                    crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
                    ui.selected = "q-reuse".into();
                },
                view_en,
            );
            mrt.frame(0.02);
            let (mx, my) = mrt
                .find(button)
                .unwrap_or_else(|| panic!("missing {button}"));
            mrt.update(|s, _| mutate(s.agent.as_mut().unwrap()));
            mrt.pointer_down(mx, my);
            mrt.pointer_up(mx, my);
            mrt.frame(0.02);
            assert!(
                mperm_rx.try_recv().is_err() && mform_rx.try_recv().is_err(),
                "stale {button} click must block when selection, dock state or homonymous permission changed"
            );
        }
    }
}
