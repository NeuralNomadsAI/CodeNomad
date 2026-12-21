use super::*;

#[test]
fn permission_dock_shortcuts_approve_reject_and_respect_text_field_focus() {
    for (key, mods, expected_decision) in [
        (Key::Text("y".into()), Mods::default(), "once"),
        (Key::Text("a".into()), Mods::default(), "once"),
        (
            Key::Text("A".into()),
            Mods {
                shift: true,
                ..Mods::default()
            },
            "always",
        ),
        (Key::Text("n".into()), Mods::default(), "reject"),
        (Key::Text("d".into()), Mods::default(), "reject"),
        (Key::Escape, Mods::default(), "reject"),
        (
            Key::Enter,
            Mods {
                ctrl: true,
                ..Mods::default()
            },
            "once",
        ),
    ] {
        let (mut rt, perm_rx, _form_rx) = runtime_with_channels(
            |ui| {
                ui.permissions = vec![permission("perm-1", true)];
                ui.reasons.insert("perm-1".into(), TextEdit::new(""));
                ui.selected = "perm-1".into();
            },
            view_en,
        );
        rt.update(|_, tx| tx.focus("allow_once", true));
        rt.frame(0.02);
        rt.key(KeyEvent { key, mods });
        rt.frame(0.02);
        match perm_rx.try_recv() {
            Ok(PendingJob::Act(Action::Permission(id, decision, _, _, _), _)) => {
                assert_eq!(id, "perm-1");
                assert_eq!(decision, expected_decision);
            }
            other => panic!(
                "expected permission action {expected_decision}, got {}",
                other.is_ok()
            ),
        }
    }

    // CapsLock ("A" without Shift) must never trigger allow-always.
    let (mut rt, perm_rx, _form_rx) = runtime_with_channels(
        |ui| {
            ui.permissions = vec![permission("perm-caps", true)];
            ui.reasons.insert("perm-caps".into(), TextEdit::new(""));
            ui.selected = "perm-caps".into();
        },
        view_en,
    );
    rt.update(|_, tx| tx.focus("allow_once", true));
    rt.frame(0.02);
    rt.key(KeyEvent {
        key: Key::Text("A".into()),
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert!(
        perm_rx.try_recv().is_err(),
        "CapsLock uppercase A without Shift must never grant allow-always"
    );

    // Focusing the reason textarea fences plain character and Escape shortcuts.
    let (mut rt, perm_rx, _form_rx) = runtime_with_channels(
        |ui| {
            ui.permissions = vec![permission("perm-2", true)];
            ui.reasons.insert("perm-2".into(), TextEdit::new(""));
            ui.selected = "perm-2".into();
        },
        view_en,
    );
    let (rx, ry) = rt.find("reason-perm-2").expect("reason textarea");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(0.02);
    for key in [
        Key::Text("y".into()),
        Key::Text("a".into()),
        Key::Text("n".into()),
    ] {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rt.frame(0.02);
    }
    assert!(
        perm_rx.try_recv().is_err(),
        "typing inside reason textarea must never fire permission shortcuts"
    );
    assert_eq!(
        rt.state.agent.as_ref().unwrap().reasons["perm-2"].text,
        "yan"
    );

    // Ctrl+Enter inside the reject reason textarea submits rejection (never approval).
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    rt.frame(0.02);
    match perm_rx.try_recv() {
        Ok(PendingJob::Act(Action::Permission(id, decision, msg, _, _), _)) => {
            assert_eq!(id, "perm-2");
            assert_eq!(decision, "reject");
            assert_eq!(msg, "yan");
        }
        _ => panic!("Ctrl+Enter from reason field must submit permission reject"),
    }

    // Escape inside a focused reason textarea must not reject.
    let (mut esc_rt, esc_rx, _) = runtime_with_channels(
        |ui| {
            ui.permissions = vec![permission("perm-esc", true)];
            ui.reasons.insert("perm-esc".into(), TextEdit::new(""));
            ui.selected = "perm-esc".into();
        },
        view_en,
    );
    let (ex, ey) = esc_rt.find("reason-perm-esc").expect("reason textarea");
    esc_rt.pointer_down(ex, ey);
    esc_rt.pointer_up(ex, ey);
    esc_rt.frame(0.02);
    esc_rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    esc_rt.frame(0.02);
    assert!(
        esc_rx.try_recv().is_err(),
        "Escape inside reason textarea must not reject permission"
    );
}

#[test]
fn unsupported_permission_and_picker_block_shortcuts_safely() {
    let (mut rt, perm_rx, _) = runtime_with_channels(
        |ui| {
            ui.permissions = vec![permission("perm-unsup", false)];
            ui.reasons.insert("perm-unsup".into(), TextEdit::new(""));
            ui.selected = "perm-unsup".into();
        },
        view_en,
    );
    rt.update(|_, tx| tx.focus("reject", true));
    rt.frame(0.02);
    rt.key(KeyEvent {
        key: Key::Text("y".into()),
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert!(
        perm_rx.try_recv().is_err(),
        "unsupported permission cannot approve"
    );
    rt.key(KeyEvent {
        key: Key::Text("n".into()),
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert!(matches!(
        perm_rx.try_recv(),
        Ok(PendingJob::Act(Action::Permission(id, d, _, _, _), _)) if id == "perm-unsup" && d == "reject"
    ));

    // Model picker open must suppress interruption shortcuts.
    let (mut rt, perm_rx, _) = runtime_with_channels(
        |ui| {
            ui.picker = true;
            ui.permissions = vec![permission("perm-pick", true)];
            ui.reasons.insert("perm-pick".into(), TextEdit::new(""));
            ui.selected = "perm-pick".into();
        },
        view_en,
    );
    rt.update(|_, tx| tx.focus("allow_once", true));
    rt.frame(0.02);
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert!(
        perm_rx.try_recv().is_err(),
        "open model picker must suppress dock shortcuts"
    );
}

#[test]
fn permission_without_save_hides_always_allow_and_blocks_shift_a() {
    let mut unsavable = permission("perm-nosave", true);
    unsavable.can_save = false;
    let (mut rt, replies, _) =
        runtime_with_channels(|ui| ui.apply_permissions(Some(vec![unsavable])), view_en);
    assert!(rt.find("allow_always").is_none());
    assert!(rt.find("allow_once").is_some());
    assert!(rt.find("reject").is_some());
    rt.update(|_, tx| tx.focus("allow_once", true));
    rt.frame(0.02);
    rt.key(KeyEvent {
        key: Key::Text("A".into()),
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    });
    rt.frame(0.02);
    assert!(replies.try_recv().is_err());
    rt.key(KeyEvent {
        key: Key::Text("a".into()),
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert!(matches!(
        replies.try_recv(),
        Ok(PendingJob::Act(Action::Permission(id, decision, _, Some(review), _), _))
            if id == "perm-nosave" && decision == "once" && review.diff.is_none()
    ));
}

#[test]
fn closed_model_picker_ime_does_not_block_agent_dock_shortcuts() {
    let (mut rt, _perm_rx, _form_rx) = runtime_with_channels(
        |ui| {
            ui.permissions = vec![permission("p1", true), permission("p2", true)];
            ui.reasons.insert("p1".into(), TextEdit::new(""));
            ui.reasons.insert("p2".into(), TextEdit::new(""));
            ui.selected = "p1".into();
        },
        view_en,
    );
    rt.update(|_, tx| tx.focus("allow_once", true));
    rt.frame(0.02);

    rt.update(|s, _| {
        let a = s.agent.as_mut().unwrap();
        a.picker = true;
        a.search
            .ime(&rune::edit::Ime::Preedit("ni".into(), None, Vec::new()));
    });
    assert!(
        super::super::view::any_agent_composing(&rt.state),
        "open model picker with IME preedit must report agent composing"
    );

    rt.update(|s, _| s.agent.as_mut().unwrap().picker = false);
    assert!(rt.state.agent.as_ref().unwrap().search.is_composing());
    assert!(
        !super::super::view::any_agent_composing(&rt.state),
        "closed model picker must not report agent composing"
    );

    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods {
            alt: true,
            ..Mods::default()
        },
    });
    rt.frame(0.02);
    assert_eq!(
        rt.state.agent.as_ref().unwrap().selected,
        "p2",
        "agent dock Alt+Right must step pending requests when picker is closed even if search had IME preedit"
    );
}

#[test]
fn approval_strips_reject_reason_diff_controls_register_focus_and_dock_returns_focus() {
    let patch = "-old\n+new\n".repeat(1_100);
    let (mut rt, perm_rx, _) = runtime_with_channels(
        |ui| {
            ui.apply_permissions(Some(vec![with_diff("perm-focus", &patch)]));
            ui.reasons
                .insert("perm-focus".into(), TextEdit::new("stale reject note"));
        },
        view_en,
    );

    // Permission diff controls are registered with focused_control_key inside pending-content.
    for key in [
        "permission-diff-retry",
        "permission-diff-copy",
        "permission-diff-previous",
        "permission-diff-next",
    ] {
        assert_eq!(
            super::super::focus::focused_control_key(&rt.state, Some(key)),
            Some((key.into(), Some("pending-content-perm-focus".into()))),
            "{key} must register its pending-content focus region"
        );
    }

    // Collapsing the dock while focused inside pending-body restores focus to pending-toggle.
    rt.update(|_, tx| tx.focus("reject", true));
    rt.frame(0.02);
    rt.update(|s, _| {
        s.agent.as_mut().unwrap().dock_collapsed = true;
    });
    rt.frame(0.02);
    let mut focused = None;
    rt.update(|_, tx| focused = tx.focused().map(str::to_owned));
    assert_eq!(
        focused.as_deref(),
        Some("pending-toggle"),
        "collapsing dock while focused inside body must return focus to pending-toggle"
    );

    // Expanding and approving from outside reason-* must not send the reject reason text.
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.dock_collapsed = false;
        ui.permissions = vec![permission("perm-once", true)];
        ui.reasons
            .insert("perm-once".into(), TextEdit::new("do not send on allow"));
        ui.selected = "perm-once".into();
    });
    rt.frame(0.02);
    rt.update(|_, tx| tx.focus("allow_once", true));
    rt.frame(0.02);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    rt.frame(0.02);
    match perm_rx.try_recv() {
        Ok(PendingJob::Act(Action::Permission(id, decision, msg, _, _), _)) => {
            assert_eq!(id, "perm-once");
            assert_eq!(decision, "once");
            assert!(
                msg.is_empty(),
                "approving a permission must never attach reject reason text: {msg:?}"
            );
        }
        _ => panic!("expected once approval from allow_once"),
    }

    // Settling the last request unmounts the dock and returns focus to the composer editor.
    rt.update(|s, _| s.agent.as_mut().unwrap().apply_permissions(Some(vec![])));
    rt.frame(0.02);
    rt.update(|_, tx| focused = tx.focused().map(str::to_owned));
    assert_eq!(
        focused.as_deref(),
        Some("input"),
        "clearing the last pending request must return focus to composer"
    );
}
