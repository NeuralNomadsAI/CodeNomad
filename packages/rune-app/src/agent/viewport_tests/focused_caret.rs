use super::{composer_element, element_rect, resize, reveal_element, seed_passages, settle, state};
use crate::{
    agent_api::{Form, Permission},
    agent_forms, view,
};
use rune::{Env, Runtime, edit::TextEdit};
use serde_json::json;

#[test]
fn focused_interruption_and_composer_caret_follow_viewport_changes() {
    // 18. Focused interruption question field near the bottom of pending-content must stay visible
    // inside both its inner dock scroller and the viewport when the keyboard shrinks 320x720 -> 320x420.
    let mut s = state();
    seed_passages(&mut s, 16);
    let form = Form {
        tool: None,
        kind: None, infer_websearch: false, owner: Default::default(),
        id: "q-focus".into(),
        title: "Scrollable question with multiple fields".into(),
        fields: (0..6)
            .map(|i| {
                json!({
                    "key": format!("q{i}"),
                    "title": format!("Question field {i} with enough label text to stretch the dock."),
                    "type": "string"
                })
            })
            .collect(),
    };
    let ui = s.agent.as_mut().unwrap();
    ui.selected = "q-focus".into();
    ui.forms.push(form);
    agent_forms::seed(&ui.forms, &mut ui.drafts);
    let mut rt = Runtime::new(s, view, (320.0, 720.0), Env::new(false, 1.0));
    settle(&mut rt);
    reveal_element(&mut rt, "field-q5");
    let (fx, fy) = rt.find("field-q5").unwrap();
    rt.pointer_down(fx, fy);
    rt.pointer_up(fx, fy);
    settle(&mut rt);
    assert!(
        rt.state
            .agent
            .as_ref()
            .unwrap()
            .drafts
            .get(&("q-focus".into(), "q5".into()))
            .is_some_and(|d| d.edit.focused),
        "field-q5 should be focused before keyboard shrink"
    );
    resize(&mut rt, (320.0, 420.0));
    assert!(
        rt.state
            .agent
            .as_ref()
            .unwrap()
            .drafts
            .get(&("q-focus".into(), "q5".into()))
            .is_some_and(|d| d.edit.focused),
        "field-q5 should retain focus across keyboard shrink"
    );
    let region_420 = element_rect(&rt, "pending-content-q-focus");
    let field_420 = element_rect(&rt, "field-q5");
    assert!(
        field_420[1] >= region_420[1] - 1.0
            && field_420[1] + field_420[3] <= region_420[1] + region_420[3] + 1.0
            && field_420[1] + field_420[3] <= 420.5,
        "focused interruption field must stay visible after keyboard shrink: field={field_420:?}, region={region_420:?}"
    );

    // 19. A live permission arriving while the keyboard is already open on a scrolling 720x173 stack
    // (160 + 13 px for the 49 px project tab strip) must re-reveal the focused composer even when
    // session-stack dimensions do not change.
    let mut s = state();
    seed_passages(&mut s, 16);
    let mut rt = Runtime::new(s, view, (720.0, 173.0), Env::new(false, 1.0));
    settle(&mut rt);
    assert!(rt.scroll_at_bottom("session-stack").is_some());
    reveal_element(&mut rt, "composer");
    let (cx, cy) = rt.find("composer").unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    settle(&mut rt);
    assert!(rt.state.draft.focused);
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.selected = "perm-live".into();
        ui.permissions.push(Permission {
            session_id: String::new(),
            tool: None,
            diff: None,
            id: "perm-live".into(),
            action: "edit".into(),
            resources: (0..4).map(|i| format!("/synthetic/live-{i}.rs")).collect(),
            message: "Live permission arriving while keyboard is open".into(),
            supported: true,
            save: vec!["*".into()],
            can_save: true,
            detail: None,
            review_v2: false,
        });
        ui.reasons.insert("perm-live".into(), TextEdit::new(""));
        s.revision += 1;
    });
    settle(&mut rt);
    assert!(rt.state.draft.focused);
    let stack_live = element_rect(&rt, "session-stack");
    let comp_live = element_rect(&rt, "composer");
    assert!(
        comp_live[1] < stack_live[1] + stack_live[3] - 20.0
            && comp_live[1] + comp_live[3] > stack_live[1] + 20.0,
        "live permission arriving with open keyboard must keep focused composer visible: comp={comp_live:?}, stack={stack_live:?}"
    );

    // 20. Ctrl+Home arriving in the exact frame that executes the deferred composer-caret probe
    // must keep line 1 visible instead of being overwritten by the stale bottom scroll_to_y.
    let mut s = state();
    seed_passages(&mut s, 20);
    let mut rt = Runtime::new(s, view, (720.0, 560.0), Env::new(false, 1.0));
    settle(&mut rt);
    let (cx, cy) = rt.find("composer").unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    settle(&mut rt);
    let ten_lines = (1..=10)
        .map(|i| format!("Caret race line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    rt.paste(&ten_lines);
    settle(&mut rt);
    let comp_tall_20 = element_rect(&rt, "composer");
    let header_20 = 560.0 - element_rect(&rt, "session-stack")[3];
    let comp_chrome_20 = element_rect(&rt, "session-composer")[3] - comp_tall_20[3];
    let short_h_20 = header_20 + comp_chrome_20 + 90.0;
    rt.set_viewport((720.0, short_h_20), 1.0);
    rt.frame(0.02); // Frame 1: relayout composer to 44px, queues Action::Layout("composer")
    rt.frame(0.02); // Frame 2: composer_field_layout arms reveal_composer_caret & mounts probe
    let ctrl_home = rune::KeyEvent {
        key: rune::Key::Home,
        mods: rune::Mods {
            ctrl: true,
            ..rune::Mods::default()
        },
    };
    rt.key(ctrl_home.clone());
    rt.key_up(ctrl_home);
    // Verify on the very first frame processing Ctrl+Home (zero 1-frame jump to bottom).
    rt.frame(0.02);
    assert_eq!(rt.state.draft.range(), (0, 0));
    let (scroll_top_f3, scroll_max_f3) = rt.state.tool_diff_preferences.composer_scroll.get();
    let comp_f3 = element_rect(&rt, "composer");
    let caret_f3 = composer_element(&rt, "input")
        .caret
        .expect("focused composer input must expose a drawn caret on Ctrl+Home frame");
    assert!(
        scroll_max_f3 > 80.0
            && scroll_top_f3 <= 10.0
            && caret_f3[1] >= comp_f3[1] - 1.0
            && caret_f3[1] + caret_f3[3] <= comp_f3[1] + comp_f3[3] + 1.0,
        "Ctrl+Home during caret probe must keep line 1 caret visible on its very first frame: scroll_y={scroll_top_f3}, scroll_max={scroll_max_f3}, caret={caret_f3:?}, comp={comp_f3:?}"
    );
    settle(&mut rt);
    let (scroll_top, scroll_max_20) = rt.state.tool_diff_preferences.composer_scroll.get();
    let comp_20 = element_rect(&rt, "composer");
    let caret_20 = composer_element(&rt, "input")
        .caret
        .expect("focused composer input must expose a drawn caret");
    assert!(
        scroll_max_20 > 80.0
            && scroll_top <= 10.0
            && caret_20[1] >= comp_20[1] - 1.0
            && caret_20[1] + caret_20[3] <= comp_20[1] + comp_20[3] + 1.0,
        "Ctrl+Home during caret probe must keep line 1 caret visible at top: scroll_y={scroll_top}, scroll_max={scroll_max_20}, caret={caret_20:?}, comp={comp_20:?}"
    );

    // 21. Shrinking session-stack below the 44px composer height (to 28px) must keep the caret
    // unclipped on resize AND across subsequent Ctrl+End / Ctrl+Home navigation without fighting
    // manual session-stack scrolling.
    let mut s = state();
    seed_passages(&mut s, 16);
    let ui = s.agent.as_mut().unwrap();
    ui.selected = "perm-ultra-caret".into();
    ui.permissions.push(Permission {
        session_id: String::new(),
        tool: None,
        diff: None,
        id: "perm-ultra-caret".into(),
        action: "edit".into(),
        resources: vec!["/synthetic/ultra.rs".into()],
        message: "Approve synthetic ultra-short caret test".into(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    ui.reasons
        .insert("perm-ultra-caret".into(), TextEdit::new(""));
    let mut rt = Runtime::new(s, view, (720.0, 320.0), Env::new(false, 1.0));
    settle(&mut rt);
    reveal_element(&mut rt, "composer");
    let (cx, cy) = rt.find("composer").unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    settle(&mut rt);
    let ten_lines_21 = (1..=10)
        .map(|i| format!("Ultra caret line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    rt.paste(&ten_lines_21);
    settle(&mut rt);
    let ctrl_home = rune::KeyEvent {
        key: rune::Key::Home,
        mods: rune::Mods {
            ctrl: true,
            ..rune::Mods::default()
        },
    };
    let ctrl_end = rune::KeyEvent {
        key: rune::Key::End,
        mods: rune::Mods {
            ctrl: true,
            ..rune::Mods::default()
        },
    };
    rt.key(ctrl_home.clone());
    rt.key_up(ctrl_home.clone());
    settle(&mut rt);
    assert_eq!(rt.state.draft.range(), (0, 0));
    let header_21 = 320.0 - element_rect(&rt, "session-stack")[3];
    resize(&mut rt, (720.0, header_21 + 28.0));
    assert!(rt.state.draft.focused);
    let stack_28 = element_rect(&rt, "session-stack");
    assert!(
        stack_28[3] <= 30.0,
        "expected ~28px stack, got {stack_28:?}"
    );
    let caret_28 = composer_element(&rt, "input")
        .caret
        .expect("focused composer input must expose a drawn caret");
    assert!(
        caret_28[1] >= stack_28[1] - 1.0
            && caret_28[1] + caret_28[3] <= stack_28[1] + stack_28[3] + 1.0,
        "line-1 caret must stay unclipped inside 28px session-stack: caret={caret_28:?}, stack={stack_28:?}"
    );
    // Navigate to line 10 after stabilization: session-stack must follow the caret.
    rt.key(ctrl_end.clone());
    rt.key_up(ctrl_end);
    settle(&mut rt);
    let end_len = rt.state.draft.text.len();
    assert_eq!(rt.state.draft.range(), (end_len, end_len));
    let caret_end_28 = composer_element(&rt, "input")
        .caret
        .expect("focused composer input must expose a drawn caret after Ctrl+End");
    assert!(
        caret_end_28[1] >= stack_28[1] - 1.0
            && caret_end_28[1] + caret_end_28[3] <= stack_28[1] + stack_28[3] + 1.0,
        "line-10 caret after Ctrl+End must stay unclipped inside 28px session-stack: caret={caret_end_28:?}, stack={stack_28:?}"
    );
    // Navigate back to line 1: session-stack must follow back up.
    rt.key(ctrl_home.clone());
    rt.key_up(ctrl_home);
    settle(&mut rt);
    assert_eq!(rt.state.draft.range(), (0, 0));
    let caret_home_28 = composer_element(&rt, "input")
        .caret
        .expect("focused composer input must expose a drawn caret after Ctrl+Home");
    assert!(
        caret_home_28[1] >= stack_28[1] - 1.0
            && caret_home_28[1] + caret_home_28[3] <= stack_28[1] + stack_28[3] + 1.0,
        "line-1 caret after Ctrl+Home must stay unclipped inside 28px session-stack: caret={caret_home_28:?}, stack={stack_28:?}"
    );
    // Manual wheel scrolling up on session-stack's outer 1px composer border must not be fought by caret follow.
    let stack_y_before_wheel = rt.state.tool_diff_preferences.stack_scroll.get().0;
    rt.wheel(stack_28[0] + 0.5, stack_28[1] + 4.0, 80.0);
    settle(&mut rt);
    let stack_y_after_wheel = rt.state.tool_diff_preferences.stack_scroll.get().0;
    assert!(
        stack_y_after_wheel < stack_y_before_wheel - 20.0,
        "manual stack wheel must stay scrolled up: before={stack_y_before_wheel}, after={stack_y_after_wheel}"
    );
    // Wrapping IME preedit composition (without committing) must also keep the caret unclipped
    // inside the 28px session-stack.
    let preedit =
        "日本語の変換前テキストが複数行に折り返される長い入力候補の検証用文字列です。".repeat(3);
    let end = preedit.len();
    rt.ime(rune::Ime::Preedit(preedit, Some((end, end)), vec![]));
    settle(&mut rt);
    let stack_ime = element_rect(&rt, "session-stack");
    let caret_ime = composer_element(&rt, "input")
        .caret
        .expect("focused composer input must expose a drawn caret during IME preedit");
    assert!(
        caret_ime[1] >= stack_ime[1] - 1.0
            && caret_ime[1] + caret_ime[3] <= stack_ime[1] + stack_ime[3] + 1.0,
        "wrapping IME preedit caret must stay unclipped inside 28px session-stack: caret={caret_ime:?}, stack={stack_ime:?}"
    );
    // Commit / clear preedit, then test selection inversion (Ctrl+End -> Ctrl+Shift+Home -> Select All):
    // sorted range() stays (0, len) while active caret moves from line 1 to line 10.
    rt.ime(rune::Ime::Preedit(String::new(), None, vec![]));
    settle(&mut rt);
    let ctrl_end_2 = rune::KeyEvent {
        key: rune::Key::End,
        mods: rune::Mods {
            ctrl: true,
            ..rune::Mods::default()
        },
    };
    let ctrl_shift_home = rune::KeyEvent {
        key: rune::Key::Home,
        mods: rune::Mods {
            ctrl: true,
            shift: true,
            ..rune::Mods::default()
        },
    };
    let select_all = rune::KeyEvent {
        key: rune::Key::Command('a'),
        mods: rune::Mods {
            cmd: true,
            ctrl: !cfg!(target_os = "macos"),
            logo: cfg!(target_os = "macos"),
            ..rune::Mods::default()
        },
    };
    rt.key(ctrl_end_2.clone());
    rt.key_up(ctrl_end_2);
    settle(&mut rt);
    rt.key(ctrl_shift_home.clone());
    rt.key_up(ctrl_shift_home);
    settle(&mut rt);
    let len_inv = rt.state.draft.text.len();
    assert_eq!((rt.state.draft.anchor, rt.state.draft.focus), (len_inv, 0));
    rt.key(select_all.clone());
    rt.key_up(select_all.clone());
    settle(&mut rt);
    assert_eq!((rt.state.draft.anchor, rt.state.draft.focus), (0, len_inv));
    let stack_inv = element_rect(&rt, "session-stack");
    let caret_inv = composer_element(&rt, "input")
        .caret
        .expect("focused composer must expose drawn caret after Select All inversion");
    assert!(
        caret_inv[1] >= stack_inv[1] - 1.0
            && caret_inv[1] + caret_inv[3] <= stack_inv[1] + stack_inv[3] + 1.0,
        "Select All selection inversion must scroll 28px session-stack to reveal line-10 caret: caret={caret_inv:?}, stack={stack_inv:?}"
    );

    // Same-length single-operation replacement ("abcdefghi" -> "abcd\nefgh", cursor stays at 9)
    // must still trigger outer stack caret reveal when caret moves to line 2.
    rt.key(select_all.clone());
    rt.key_up(select_all.clone());
    settle(&mut rt);
    rt.paste("abcdefghi");
    settle(&mut rt);
    assert_eq!(rt.state.draft.text, "abcdefghi");
    assert_eq!((rt.state.draft.anchor, rt.state.draft.focus), (9, 9));
    let comp_same = element_rect(&rt, "composer");
    let stack_same0 = element_rect(&rt, "session-stack");
    let cur_sy = rt.state.tool_diff_preferences.stack_scroll.get().0;
    // Align composer top near stack top so only line 1 fits inside the 28px stack.
    let align_dy = comp_same[1] - stack_same0[1];
    rt.update(move |_, tx| {
        tx.instant();
        tx.scroll_to_y("session-stack", (cur_sy + align_dy).max(0.0));
    });
    settle(&mut rt);
    rt.key(select_all.clone());
    rt.key_up(select_all);
    rt.paste("abcd\nefgh");
    settle(&mut rt);
    assert_eq!(rt.state.draft.text, "abcd\nefgh");
    assert_eq!((rt.state.draft.anchor, rt.state.draft.focus), (9, 9));
    let stack_same = element_rect(&rt, "session-stack");
    let caret_same = composer_element(&rt, "input")
        .caret
        .expect("focused composer must expose drawn caret after same-length newline replacement");
    assert!(
        caret_same[1] >= stack_same[1] - 1.0
            && caret_same[1] + caret_same[3] <= stack_same[1] + stack_same[3] + 1.0,
        "same-length replacement moving caret to line 2 must stay unclipped in 28px session-stack: caret={caret_same:?}, stack={stack_same:?}"
    );
}
