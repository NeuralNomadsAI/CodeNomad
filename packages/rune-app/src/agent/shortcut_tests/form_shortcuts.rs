use super::*;

#[test]
fn form_dock_shortcuts_submit_cancel_and_navigate_multi_requests() {
    let (mut rt, _perm_rx, form_rx) = runtime_with_channels(
        |ui| {
            ui.permissions = vec![permission("perm-nav", true)];
            ui.reasons.insert("perm-nav".into(), TextEdit::new(""));
            ui.forms = vec![form("form-1")];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "perm-nav".into();
        },
        view_en,
    );
    rt.update(|_, tx| tx.focus("allow_once", true));
    rt.frame(0.02);

    // Bracket and Alt+Right step between requests.
    rt.key(KeyEvent {
        key: Key::Text("]".into()),
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.agent.as_ref().unwrap().selected, "form-1");

    rt.key(KeyEvent {
        key: Key::Left,
        mods: Mods {
            alt: true,
            ..Mods::default()
        },
    });
    rt.frame(0.02);
    assert_eq!(rt.state.agent.as_ref().unwrap().selected, "perm-nav");

    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods {
            alt: true,
            ..Mods::default()
        },
    });
    rt.frame(0.02);
    assert_eq!(rt.state.agent.as_ref().unwrap().selected, "form-1");

    // Required field empty -> Ctrl+Enter does not submit.
    rt.update(|_, tx| tx.focus("cancel-question", true));
    rt.frame(0.02);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    rt.frame(0.02);
    assert!(form_rx.try_recv().is_err());

    // Fill field and focus the form text input -> Ctrl+Enter still submits.
    let (fx, fy) = rt.find("field-note").expect("form note input");
    rt.pointer_down(fx, fy);
    rt.pointer_up(fx, fy);
    rt.frame(0.02);
    for ch in ["s", "h", "i", "p"] {
        rt.key(KeyEvent {
            key: Key::Text(ch.into()),
            mods: Mods::default(),
        });
        rt.frame(0.02);
    }
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    rt.frame(0.02);
    assert!(matches!(
        form_rx.try_recv(),
        Ok(PendingJob::Act(Action::Answer(id, _, _, _, _), _)) if id == "form-1"
    ));

    // Escape cancels form when not in a text input.
    rt.state.agent.as_mut().unwrap().forms_lane.busy = false;
    rt.update(|_, tx| tx.focus("cancel-question", true));
    rt.frame(0.02);
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert!(matches!(
        form_rx.try_recv(),
        Ok(PendingJob::Act(Action::Cancel(id, _), _)) if id == "form-1"
    ));

    // RTL Alt+Left advances forward.
    let (mut rtl, _, _) = runtime_with_channels(
        |ui| {
            ui.permissions = vec![permission("p1", true), permission("p2", true)];
            ui.reasons.insert("p1".into(), TextEdit::new(""));
            ui.reasons.insert("p2".into(), TextEdit::new(""));
            ui.selected = "p1".into();
        },
        view_he,
    );
    rtl.update(|_, tx| tx.focus("allow_once", true));
    rtl.frame(0.02);
    rtl.key(KeyEvent {
        key: Key::Left,
        mods: Mods {
            alt: true,
            ..Mods::default()
        },
    });
    rtl.frame(0.02);
    assert_eq!(rtl.state.agent.as_ref().unwrap().selected, "p2");
}

#[test]
fn numeric_form_fields_render_as_single_line_inputs() {
    let (mut rt, _, _) = runtime_with_channels(
        |ui| {
            ui.forms = vec![Form {
                id: "form-num".into(),
                title: "Numbers".into(),
                fields: vec![
                    json!({"key": "count", "type": "integer", "title": "Count", "required": true}),
                    json!({"key": "ratio", "type": "number", "title": "Ratio"}),
                ],
                tool: None,
                kind: None,
                infer_websearch: false,
                owner: FormOwner::default(),
            }];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "form-num".into();
        },
        view_en,
    );
    for key in ["count", "ratio"] {
        let field_key = crate::agent_forms::field_editor_key(key);
        let (x, y) = rt.find(&field_key).expect("numeric field");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        rt.paste("42");
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.02);
        let text = rt
            .state
            .agent
            .as_ref()
            .unwrap()
            .drafts
            .get(&("form-num".into(), key.into()))
            .unwrap()
            .edit
            .text
            .clone();
        assert_eq!(
            text, "42",
            "Enter inside single-line {key} field must not insert a newline"
        );
    }
}
