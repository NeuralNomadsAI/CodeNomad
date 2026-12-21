use super::{composer_element, element_rect, resize, reveal_element, seed_passages, settle, state};
use crate::{
    agent_api::{Form, Model, Permission},
    view,
};
use rune::{Env, Runtime, edit::TextEdit};

pub(super) fn wheel_after_bottom_clamped_resize_cases_26_to_30() {
    // 26. Boolean field "q" must not collide with a text field named "q-true" when revealing the
    // focused question field on dock shrink.
    let mut s = state();
    seed_passages(&mut s, 16);
    let ui = s.agent.as_mut().unwrap();
    ui.selected = "form-r2m1".into();
    let mut fields = vec![serde_json::json!({
        "key": "q",
        "title": "Boolean q",
        "type": "boolean"
    })];
    for i in 0..6 {
        fields.push(serde_json::json!({
            "key": format!("pad{i}"),
            "title": format!("Padding field {i}"),
            "type": "string"
        }));
    }
    fields.push(serde_json::json!({
        "key": "q-true",
        "title": "Text field named q-true",
        "type": "string"
    }));
    ui.forms.push(Form {
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: Default::default(),
        id: "form-r2m1".into(),
        title: "Key collision check".into(),
        fields,
    });
    crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
    let mut rt = Runtime::new(s, view, (320.0, 720.0), Env::new(false, 1.0));
    settle(&mut rt);
    assert!(
        rt.find("bool-q-true").is_some(),
        "boolean Yes button must use bool-q-true key"
    );
    reveal_element(&mut rt, "field-q-true");
    let (fx, fy) = rt.find("field-q-true").unwrap();
    rt.pointer_down(fx, fy);
    rt.pointer_up(fx, fy);
    settle(&mut rt);
    assert!(
        rt.state
            .agent
            .as_ref()
            .unwrap()
            .drafts
            .get(&("form-r2m1".into(), "q-true".into()))
            .is_some_and(|d| d.edit.focused),
        "field-q-true text editor must be focused"
    );
    resize(&mut rt, (320.0, 420.0));
    let content_26 = element_rect(&rt, "pending-content-form-r2m1");
    let field_26 = element_rect(&rt, "field-q-true");
    assert!(
        field_26[1] >= content_26[1] - 1.0
            && field_26[1] + field_26[3] <= content_26[1] + content_26[3] + 1.0,
        "field-q-true text editor (not bool-q-true) must stay visible in pending-content on shrink: field={field_26:?}, content={content_26:?}"
    );

    // 27. Width-only resize with 2 pending requests and open model picker must keep focused
    // model-search visible inside session-stack instead of scrolling agent-panel over it.
    let mut s = state();
    seed_passages(&mut s, 16);
    let ui = s.agent.as_mut().unwrap();
    ui.picker = true;
    ui.models = (0..10)
        .map(|i| Model {
            reference: serde_json::json!(format!("m27-{i}")),
            label: format!("Model 27-{i}"),
            included: true,
            limit: None,
        })
        .collect();
    ui.selected = "perm-27a".into();
    ui.permissions.push(Permission {
        session_id: String::new(),
        tool: None,
        diff: None,
        id: "perm-27a".into(),
        action: "edit".into(),
        resources: vec!["/synthetic/27a.rs".into()],
        message: "First pending permission for model-search width resize check.".into(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    ui.permissions.push(Permission {
        session_id: String::new(),
        tool: None,
        diff: None,
        id: "perm-27b".into(),
        action: "edit".into(),
        resources: vec!["/synthetic/27b.rs".into()],
        message: "Second pending permission for model-search width resize check.".into(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    ui.reasons.insert("perm-27a".into(), TextEdit::new(""));
    ui.reasons.insert("perm-27b".into(), TextEdit::new(""));
    let mut rt = Runtime::new(s, view, (720.0, 220.0), Env::new(false, 1.0));
    settle(&mut rt);
    let header_27 = element_rect(&rt, "session-stack")[1];
    resize(&mut rt, (720.0, header_27 + 145.0));
    reveal_element(&mut rt, "model-search");
    let (mx27, my27) = rt.find("model-search").unwrap();
    rt.pointer_down(mx27, my27);
    rt.pointer_up(mx27, my27);
    settle(&mut rt);
    // Place session-stack top just above agent-panel so model-search sits near the top of the stack.
    let stack_27_before = element_rect(&rt, "session-stack");
    let panel_27_before = element_rect(&rt, "agent-panel");
    let cur_stack_y_27 = rt.state.tool_diff_preferences.stack_scroll.get().0;
    let delta_27 = (panel_27_before[1] - stack_27_before[1] - 4.0).max(-cur_stack_y_27);
    rt.update(move |_, tx| {
        tx.instant();
        tx.scroll_to_y("session-stack", (cur_stack_y_27 + delta_27).max(0.0));
    });
    settle(&mut rt);
    assert!(rt.state.agent.as_ref().unwrap().search.focused);
    resize(&mut rt, (730.0, header_27 + 145.0));
    assert!(rt.state.agent.as_ref().unwrap().search.focused);
    let search_27 = element_rect(&rt, "model-search");
    assert!(
        search_27[1] >= -1.0 && search_27[1] + search_27[3] <= header_27 + 145.0 + 1.0,
        "focused floating model-search must stay visible in viewport on width resize with 2 pending requests: search={search_27:?}, height={}",
        header_27 + 145.0
    );

    // 28. Focusing an off-screen composer via Tab in a short 56px session-stack without resizing
    // again must scroll session-stack so the composer caret becomes visible immediately.
    let mut s = state();
    seed_passages(&mut s, 16);
    let mut rt = Runtime::new(s, view, (390.0, 400.0), Env::new(false, 1.0));
    settle(&mut rt);
    let header_28 = element_rect(&rt, "session-stack")[1];
    resize(&mut rt, (390.0, header_28 + 56.0));
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_to_y("session-stack", 0.0);
    });
    settle(&mut rt);
    assert!(!rt.state.draft.focused);
    let tab = rune::KeyEvent {
        key: rune::Key::Tab,
        mods: rune::Mods::default(),
    };
    for _ in 0..48 {
        if rt.state.draft.focused {
            break;
        }
        rt.key(tab.clone());
        rt.key_up(tab.clone());
        settle(&mut rt);
    }
    assert!(
        rt.state.draft.focused,
        "Tab navigation must reach the composer on a 56px session-stack"
    );
    let stack_28 = element_rect(&rt, "session-stack");
    let caret_28 = composer_element(&rt, "input")
        .caret
        .expect("Tab-focused composer must expose a drawn caret");
    assert!(
        caret_28[1] >= stack_28[1] - 1.0
            && caret_28[1] + caret_28[3] <= stack_28[1] + stack_28[3] + 1.0,
        "Tab focusing an off-screen composer must scroll session-stack to reveal its caret: caret={caret_28:?}, stack={stack_28:?}"
    );

    // 29. Tab focusing an off-screen interruption reason field on a 56px session-stack must
    // scroll session-stack so the reason field becomes visible immediately.
    let mut s = state();
    seed_passages(&mut s, 16);
    let ui = s.agent.as_mut().unwrap();
    ui.selected = "perm-29".into();
    ui.permissions.push(Permission {
        session_id: String::new(),
        tool: None,
        diff: None,
        id: "perm-29".into(),
        action: "edit".into(),
        resources: vec!["/synthetic/perm-29.rs".into()],
        message: "Approve edit for Tab-focus interruption reveal check.".into(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    ui.reasons.insert("perm-29".into(), TextEdit::new(""));
    let mut rt = Runtime::new(s, view, (390.0, 400.0), Env::new(false, 1.0));
    settle(&mut rt);
    let header_29 = element_rect(&rt, "session-stack")[1];
    resize(&mut rt, (390.0, header_29 + 56.0));
    // Place agent-panel top just above the bottom edge of session-stack so reason-perm-29 is off-screen below.
    let stack_29_0 = element_rect(&rt, "session-stack");
    let panel_29 = element_rect(&rt, "agent-panel");
    let cur_sy_29 = rt.state.tool_diff_preferences.stack_scroll.get().0;
    let target_sy_29 = (cur_sy_29 + panel_29[1] - (stack_29_0[1] + stack_29_0[3]) + 8.0).max(0.0);
    rt.update(move |_, tx| {
        tx.instant();
        tx.scroll_to_y("session-stack", target_sy_29);
    });
    settle(&mut rt);
    let tab_29 = rune::KeyEvent {
        key: rune::Key::Tab,
        mods: rune::Mods::default(),
    };
    for _ in 0..48 {
        if rt
            .state
            .agent
            .as_ref()
            .and_then(|a| a.reasons.get("perm-29"))
            .is_some_and(|r| r.focused)
        {
            break;
        }
        rt.key(tab_29.clone());
        rt.key_up(tab_29.clone());
        settle(&mut rt);
    }
    assert!(
        rt.state
            .agent
            .as_ref()
            .and_then(|a| a.reasons.get("perm-29"))
            .is_some_and(|r| r.focused),
        "Tab must reach reason-perm-29 on a 56px session-stack"
    );
    let stack_29 = element_rect(&rt, "session-stack");
    let reason_29 = element_rect(&rt, "reason-perm-29");
    assert!(
        reason_29[1] >= stack_29[1] - 1.0
            && reason_29[1] + reason_29[3] <= stack_29[1] + stack_29[3] + 1.0,
        "Tab focusing off-screen reason-perm-29 must reveal it inside 56px session-stack: reason={reason_29:?}, stack={stack_29:?}"
    );

    // 30. Typing in a focused dock field after manually scrolling session-stack away must reveal it.
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_to_y("session-stack", 0.0);
    });
    settle(&mut rt);
    let reason_30_hidden = element_rect(&rt, "reason-perm-29");
    assert!(
        reason_30_hidden[1] + reason_30_hidden[3] > stack_29[1] + stack_29[3] + 1.0,
        "manual stack scroll must move focused reason-perm-29 off-screen: reason={reason_30_hidden:?}, stack={stack_29:?}"
    );
    rt.paste("more");
    settle(&mut rt);
    let stack_30 = element_rect(&rt, "session-stack");
    let reason_30 = element_rect(&rt, "reason-perm-29");
    assert!(
        reason_30[1] >= stack_30[1] - 1.0
            && reason_30[1] + reason_30[3] <= stack_30[1] + stack_30[3] + 1.0,
        "typing in an off-screen focused dock field must reveal it inside session-stack: reason={reason_30:?}, stack={stack_30:?}"
    );
}

pub(super) fn wheel_after_bottom_clamped_resize_cases_31_to_34() {
    // 31. Adding resources to an already capped permission dock must re-reveal focused reason-* inside pending-content.
    let mut s = state();
    seed_passages(&mut s, 16);
    let ui = s.agent.as_mut().unwrap();
    ui.selected = "perm-31".into();
    ui.permissions.push(Permission {
        session_id: String::new(),
        tool: None,
        diff: None,
        id: "perm-31".into(),
        action: "edit".into(),
        resources: (0..8)
            .map(|i| format!("/synthetic/saturated/resource-{i}.rs"))
            .collect(),
        message: "Saturated permission dock.".into(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    ui.reasons.insert("perm-31".into(), TextEdit::new(""));
    let mut rt = Runtime::new(s, view, (320.0, 420.0), Env::new(false, 1.0));
    settle(&mut rt);
    rt.update(|s, tx| {
        tx.instant();
        tx.scroll_into_view("reason-perm-31");
        tx.focus("reason-perm-31", false);
        s.agent
            .as_mut()
            .unwrap()
            .reasons
            .get_mut("perm-31")
            .unwrap()
            .focused = true;
    });
    settle(&mut rt);
    let dock_h_before = element_rect(&rt, "agent-panel")[3];
    rt.update(|s, _| {
        let p = &mut s.agent.as_mut().unwrap().permissions[0];
        for i in 8..18 {
            p.resources
                .push(format!("/synthetic/saturated/resource-{i}.rs"));
        }
    });
    settle(&mut rt);
    let dock_h_after = element_rect(&rt, "agent-panel")[3];
    assert!(
        (dock_h_after - dock_h_before).abs() <= 1.0,
        "dock height must remain capped when extra resources arrive: before={dock_h_before}, after={dock_h_after}"
    );
    let pc_31 = element_rect(&rt, "pending-content-perm-31");
    let reason_31 = element_rect(&rt, "reason-perm-31");
    assert!(
        reason_31[1] >= pc_31[1] - 1.0 && reason_31[1] + reason_31[3] <= pc_31[1] + pc_31[3] + 1.0,
        "extra resources in a capped dock must keep focused reason-perm-31 visible inside pending-content: reason={reason_31:?}, pending={pc_31:?}"
    );

    // 32. Manual margin wheel on a 28px stack between Ctrl+End mounting stack-caret-pin and its on_layout_tx must win.
    let mut s = state();
    seed_passages(&mut s, 12);
    // Keep headerless controls + attachment error above the composer so stack scroll exceeds 40px
    // on a 28px stack even without the removed agent-actions bar.
    s.chat_title.clear();
    s.attachments.error = true;
    s.draft = TextEdit::new(
        &(0..8)
            .map(|i| format!("Line {i} of ultra-short stack wheel test"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let mut rt = Runtime::new(s, view, (390.0, 400.0), Env::new(false, 1.0));
    settle(&mut rt);
    let header_32 = element_rect(&rt, "session-stack")[1];
    resize(&mut rt, (390.0, header_32 + 28.0));
    let comp_32 = element_rect(&rt, "composer");
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_into_view("composer");
        tx.focus("composer", false);
    });
    settle(&mut rt);
    let home_32 = rune::KeyEvent {
        key: rune::Key::Home,
        mods: rune::Mods {
            ctrl: true,
            ..Default::default()
        },
    };
    rt.key(home_32.clone());
    rt.key_up(home_32);
    settle(&mut rt);
    let end_32 = rune::KeyEvent {
        key: rune::Key::End,
        mods: rune::Mods {
            ctrl: true,
            ..Default::default()
        },
    };
    // Frame 1: Ctrl+End mounts stack-caret-pin and queues its on_layout_tx.
    rt.key(end_32.clone());
    rt.key_up(end_32);
    rt.frame(0.02);
    let before_wheel_32 = rt.state.tool_diff_preferences.stack_scroll.get().0;
    assert!(before_wheel_32 > 40.0);
    // Queue a manual upward wheel on session-stack's outer 1px composer border BEFORE Frame 2 drains on_layout_tx.
    let stack_32 = element_rect(&rt, "session-stack");
    let margin_x = stack_32[0] + 0.5;
    let margin_y = stack_32[1] + stack_32[3] * 0.5;
    assert!(margin_x < comp_32[0]);
    rt.wheel_event(rune::WheelEvent::new(0.0, 80.0).at(margin_x, margin_y));
    settle(&mut rt);
    let after_wheel_32 = rt.state.tool_diff_preferences.stack_scroll.get().0;
    assert!(
        after_wheel_32 < before_wheel_32 - 30.0,
        "manual margin wheel before stack-caret-pin on_layout_tx must not be undone: before={before_wheel_32}, after={after_wheel_32}"
    );

    // 33. Tab focusing a boolean answer button inside pending-content on a 56px two-level
    // scrolling session-stack must scroll session-stack so the focused button is visible.
    let mut s = state();
    seed_passages(&mut s, 16);
    let ui = s.agent.as_mut().unwrap();
    ui.error = true;
    ui.selected = "form-33".into();
    let form_33 = Form {
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: Default::default(),
        id: "form-33".into(),
        title: "Confirm deployment target?".into(),
        fields: vec![serde_json::json!({
            "key": "confirm",
            "title": "Proceed with deployment?",
            "type": "boolean"
        })],
    };
    ui.drafts.insert(
        ("form-33".into(), "confirm".into()),
        crate::agent_forms::Draft::default(),
    );
    ui.forms.push(form_33);
    let mut rt = Runtime::new(s, view, (390.0, 400.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    settle(&mut rt);
    let header_33 = element_rect(&rt, "session-stack")[1];
    resize(&mut rt, (390.0, header_33 + 56.0));
    // Scroll session-stack to top so bool-confirm-true sits off-screen below.
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_to_y("session-stack", 0.0);
        tx.focus("controls-refresh", true);
    });
    settle(&mut rt);
    let stack_33_before = element_rect(&rt, "session-stack");
    let bool_33_before = element_rect(&rt, "bool-confirm-true");
    assert!(
        bool_33_before[1] >= stack_33_before[1] + stack_33_before[3] - 1.0,
        "bool-confirm-true must start off-screen below 56px session-stack: bool={bool_33_before:?}, stack={stack_33_before:?}"
    );
    let tab_33 = rune::KeyEvent {
        key: rune::Key::Tab,
        mods: rune::Mods::default(),
    };
    let mut reached_bool = false;
    for _ in 0..32 {
        rt.key(tab_33.clone());
        rt.key_up(tab_33.clone());
        settle(&mut rt);
        rt.update(|_, tx| {
            reached_bool = tx.focused() == Some("bool-confirm-true");
        });
        if reached_bool {
            break;
        }
    }
    assert!(
        reached_bool,
        "Tab from Agent controls must reach bool-confirm-true"
    );
    let stack_33 = element_rect(&rt, "session-stack");
    let bool_33 = element_rect(&rt, "bool-confirm-true");
    assert!(
        bool_33[1] >= stack_33[1] - 1.0
            && bool_33[1] + bool_33[3] <= stack_33[1] + stack_33[3] + 1.0,
        "Tab focusing bool-confirm-true inside pending-content must reveal it in 56px session-stack: bool={bool_33:?}, stack={stack_33:?}"
    );

    // 34. Shrinking the viewport while a direct agent-panel footer button (reject) holds Tab
    // focus must keep reject focused and reveal it inside the narrowed 56px session-stack.
    let mut s = state();
    seed_passages(&mut s, 16);
    let ui = s.agent.as_mut().unwrap();
    ui.error = true;
    ui.selected = "perm-34".into();
    ui.permissions.push(Permission {
        session_id: String::new(),
        tool: None,
        diff: None,
        id: "perm-34".into(),
        action: "edit".into(),
        resources: vec!["/synthetic/footer-focus.rs".into()],
        message: "Keep footer action visible when viewport shrinks.".into(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    ui.reasons.insert("perm-34".into(), TextEdit::new(""));
    let mut rt = Runtime::new(s, view, (390.0, 600.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    settle(&mut rt);
    rt.update(|_, tx| {
        tx.focus("controls-refresh", true);
    });
    settle(&mut rt);
    let tab_34 = rune::KeyEvent {
        key: rune::Key::Tab,
        mods: rune::Mods::default(),
    };
    let mut reached_reject = false;
    for _ in 0..32 {
        rt.key(tab_34.clone());
        rt.key_up(tab_34.clone());
        settle(&mut rt);
        rt.update(|_, tx| {
            reached_reject = tx.focused() == Some("reject");
        });
        if reached_reject {
            break;
        }
    }
    assert!(reached_reject, "Tab navigation must reach reject button");
    assert_eq!(
        rt.state.tool_diff_preferences.focused_agent_control_key(),
        Some("reject"),
        "sync_focused_agent_control must record direct dock footer button reject"
    );
    let header_34 = element_rect(&rt, "session-stack")[1];
    resize(&mut rt, (390.0, header_34 + 56.0));
    let mut still_reject = false;
    rt.update(|_, tx| {
        still_reject = tx.focused() == Some("reject");
    });
    assert!(
        still_reject,
        "viewport shrink must keep Tab focus on reject"
    );
    let stack_34 = element_rect(&rt, "session-stack");
    let reject_34 = element_rect(&rt, "reject");
    assert!(
        reject_34[1] >= stack_34[1] - 1.0
            && reject_34[1] + reject_34[3] <= stack_34[1] + stack_34[3] + 1.0,
        "shrinking viewport with Tab focus on reject must scroll reject into 56px session-stack: reject={reject_34:?}, stack={stack_34:?}"
    );
}
