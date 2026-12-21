use super::{composer_element, reveal_element, runtime, settle, state, visible};
use crate::{
    agent_api::{Form, Model, Permission, Snapshot},
    agent_forms,
};
use codenomad_client::bounded;
use rune::edit::TextEdit;
use serde_json::json;

#[test]
fn permissions_keep_actions_visible_and_reason_reachable_across_viewports() {
    for right_wanted in [false, true] {
        for size in [
            (1400.0, 900.0),
            (390.0, 740.0),
            (390.0, 320.0),
            (240.0, 400.0),
        ] {
            let mut state = state();
            crate::gallery::shell::fixture(&mut state);
            state.shell.wanted = [Some([false, right_wanted]); 2];
            let ui = state.agent.as_mut().unwrap();
            ui.selected = "permission-fixture".into();
            ui.permissions.push(Permission {
                session_id: String::new(),
                tool: None,
                diff: None,
                id: ui.selected.clone(),
                action: "read".into(),
                resources: (0..40)
                    .map(|i| format!("/synthetic/resource-{i}"))
                    .collect(),
                message: String::new(),
                supported: true,
                save: vec!["*".into()],
                can_save: true,
                detail: None,
                review_v2: false,
            });
            ui.reasons.insert(ui.selected.clone(), TextEdit::new(""));
            let mut rt = runtime(state, size);
            assert_eq!(
                rt.find("right-panel").is_some(),
                right_wanted && size.0 > 390.0
            );
            for key in ["allow_once", "allow_always", "reject"] {
                if size.1 == 320.0 || size.0 < 390.0 {
                    reveal_element(&mut rt, key);
                } else {
                    visible(&rt, key);
                }
            }
            reveal_element(&mut rt, "reason-permission-fixture");
            rt.update(|_, tx| tx.scroll_to_bottom_instant("session-stack"));
            settle(&mut rt);
            visible(&rt, "composer");
            let (x, y) = rt.find("composer").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.paste("draft through the dock");
            rt.frame(0.02);
            assert_eq!(rt.state.draft.text, "draft through the dock");
            if size == (390.0, 320.0) && right_wanted {
                let long = "Long draft line\n".repeat(60);
                let (commands, received) = bounded(1);
                rt.update(|s, _| {
                    s.commands = Some(commands);
                    s.draft.replace_text(&long);
                });
                settle(&mut rt);
                let editor = composer_element(&rt, "input");
                let viewport = composer_element(&rt, "scroll");
                assert!(editor.rect[3] > 320.0, "fixture must overflow the editor");
                assert!(
                    viewport.rect[3] <= 320.0,
                    "long draft must not grow the viewport"
                );
                rt.update(|_, tx| tx.scroll_to_bottom_instant(&viewport.path));
                rt.frame(0.02);
                assert_eq!(rt.scroll_at_bottom(&viewport.path), Some(true));
                reveal_element(&mut rt, "send");
                let (x, y) = rt.find("send").unwrap();
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(0.02);
                assert!(
                    matches!(received.try_recv().unwrap(), crate::transport::Command::Prompt(prompt) if prompt.text == long.trim_end())
                );
            }
            reveal_element(&mut rt, "history");
            reveal_element(&mut rt, "allow_once");
        }
    }
}
#[test]
fn question_fields_model_list_and_composer_remain_scroll_reachable() {
    for size in [(1400.0, 900.0), (390.0, 740.0), (390.0, 320.0)] {
        let mut state = state();
        let ui = state.agent.as_mut().unwrap();
        ui.selected = "form-fixture".into();
        ui.forms.push(Form { tool: None, kind: None, infer_websearch: false, owner: Default::default(), id: ui.selected.clone(), title: "Synthetic question".into(), fields: (0..24).map(|i| json!({"key":format!("field{i}"),"type":"string","title":format!("Synthetic field {i}")})).collect() });
        agent_forms::seed(&ui.forms, &mut ui.drafts);
        let mut rt = runtime(state, size);
        reveal_element(&mut rt, "field-field23");
        let (x, y) = rt.find("field-field23").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.paste("draft");
        rt.frame(0.0);
        assert_eq!(
            rt.state.agent.as_ref().unwrap().drafts[&("form-fixture".into(), "field23".into())]
                .edit
                .text,
            "draft"
        );
        reveal_element(&mut rt, "answer-question");
        reveal_element(&mut rt, "cancel-question");
        reveal_element(&mut rt, "composer");
        rt.update(|state, tx| {
            let ui = state.agent.as_mut().unwrap();
            ui.forms.clear();
            ui.picker = true;
            ui.models = (0..40)
                .map(|i| Model {
                    reference: json!(format!("model{i}")),
                    label: format!("Synthetic model {i}"),
                    included: false,
                    limit: None,
                })
                .collect();
            tx.instant();
        });
        settle(&mut rt);
        reveal_element(&mut rt, "model-\"model39\"");
        reveal_element(&mut rt, "composer-stop");
        reveal_element(&mut rt, "composer");
    }
}

fn settlement_during_edit(permission: bool) {
    let mut initial = state();
    let ui = initial.agent.as_mut().unwrap();
    ui.selected = "settled_pending".into();
    let key;
    if permission {
        ui.permissions.push(Permission {
            session_id: String::new(),
            tool: None,
            diff: None,
            id: ui.selected.clone(),
            action: "read".into(),
            resources: vec!["/synthetic".into()],
            message: String::new(),
            supported: true,
            save: vec!["*".into()],
            can_save: true,
            detail: None,
            review_v2: false,
        });
        ui.reasons.insert(ui.selected.clone(), TextEdit::new(""));
        key = "reason-settled_pending";
    } else {
        ui.forms.push(Form {
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
            id: ui.selected.clone(),
            title: "Synthetic question".into(),
            fields: vec![json!({"key":"answer","type":"string"})],
        });
        agent_forms::seed(&ui.forms, &mut ui.drafts);
        key = "field-answer";
    }
    let (native, results) = bounded(4);
    ui.handle.results = results;
    let mut rt = runtime(initial, (960.0, 760.0));
    rt.poll = Some(crate::poll);
    reveal_element(&mut rt, key);
    let (x, y) = rt.find(key).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.paste("draft before settlement");
    rt.frame(0.02);
    assert!(
        native
            .try_send(super::super::Result::Read(
                Snapshot {
                    models: None,
                    current: None,
                    agent: None,
                    is_child: false,
                    directory: None,
                    session_known: true,
                    root_directory: None,
                    usage: None,
                    running: false,
                    permissions: Some(vec![]),
                    forms: Some(vec![]),
                },
                false,
                0
            ))
            .is_ok()
    );
    // One queued edit races with the authoritative snapshot, as during real recovery.
    rt.paste(" late edit");
    rt.frame(0.02);
    for _ in 0..12 {
        rt.frame(0.02);
    }
    let ui = rt.state.agent.as_ref().unwrap();
    assert!(ui.permissions.is_empty() && ui.forms.is_empty());
    assert!(ui.reasons.is_empty() && ui.drafts.is_empty());
    // Also cover focus reconciliation on removal after the queued edit.
    rt.key(rune::KeyEvent {
        key: rune::Key::Tab,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
}
#[test]
fn permission_settled_while_reason_focused() {
    settlement_during_edit(true);
}
#[test]
fn question_settled_while_answer_focused() {
    settlement_during_edit(false);
}
#[test]
fn late_editor_event_cannot_change_a_replacement_session_with_the_same_request_id() {
    let mut initial = state();
    let ui = initial.agent.as_mut().unwrap();
    ui.selected = "reused-request".into();
    ui.permissions.push(Permission {
        session_id: String::new(),
        tool: None,
        diff: None,
        id: ui.selected.clone(),
        action: "read".into(),
        resources: vec![],
        message: String::new(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    ui.reasons
        .insert(ui.selected.clone(), TextEdit::new("first session"));
    let mut rt = runtime(initial, (960.0, 760.0));
    reveal_element(&mut rt, "reason-reused-request");
    let (x, y) = rt.find("reason-reused-request").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.paste(" active edit");
    rt.frame(0.02);
    assert!(
        rt.state.agent.as_ref().unwrap().reasons["reused-request"]
            .text
            .contains("active edit"),
        "Control: the real inner editor must accept input before its owner changes"
    );
    // Replace the session before reconciling the rendered editor and its captured accessor.
    rt.state.show_chat();
    let mut replacement = state().agent.unwrap();
    replacement.reasons.insert(
        "reused-request".into(),
        TextEdit::new("replacement session"),
    );
    rt.state.agent = Some(replacement);
    rt.state.draft = TextEdit::new("replacement composer");
    rt.paste(" late event");
    rt.frame(0.02);
    assert_eq!(
        rt.state.agent.as_ref().unwrap().reasons["reused-request"].text,
        "replacement session"
    );
    assert_eq!(rt.state.draft.text, "replacement composer");
}

#[test]
fn multiple_pending_requests_show_navigation_controls() {
    let mut s = state();
    let ui = s.agent.as_mut().unwrap();
    ui.selected = "perm-a".into();
    for id in ["perm-a", "perm-b"] {
        ui.permissions.push(Permission {
            session_id: String::new(),
            tool: None,
            diff: None,
            id: id.into(),
            action: "read".into(),
            resources: vec!["/synthetic/a".into()],
            message: String::new(),
            supported: true,
            save: vec!["*".into()],
            can_save: true,
            detail: None,
            review_v2: false,
        });
        ui.reasons.insert(id.into(), TextEdit::new(""));
    }
    let rt = runtime(s, (390.0, 740.0));
    visible(&rt, "pending-prev");
    visible(&rt, "pending-next");
}
