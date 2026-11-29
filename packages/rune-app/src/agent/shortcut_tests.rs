use super::*;
use crate::{
    State,
    agent_api::{Form, FormOwner, Permission},
};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, edit::TextEdit};
use serde_json::json;

fn view_en(s: &State, cx: &mut Cx<State>) -> El {
    crate::strings::with_locale("en", || crate::view(s, cx))
}

fn view_he(s: &State, cx: &mut Cx<State>) -> El {
    crate::strings::with_locale("he", || crate::view(s, cx))
}

fn permission(id: &str, supported: bool) -> Permission {
    Permission {
        id: id.into(),
        action: "bash".into(),
        resources: vec!["cargo test".into()],
        message: "Run tests".into(),
        supported,
        tool: None,
    }
}

fn form(id: &str) -> Form {
    Form {
        id: id.into(),
        title: "Confirm target".into(),
        fields: vec![json!({
            "key": "note",
            "type": "string",
            "title": "Note",
            "required": true
        })],
        tool: None,
        infer_websearch: false,
        owner: FormOwner::default(),
    }
}

fn runtime_with_channels(
    setup: impl FnOnce(&mut Ui),
    view_fn: fn(&State, &mut Cx<State>) -> El,
) -> (Runtime<State>, Receiver<PendingJob>, Receiver<PendingJob>) {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    let (jobs, _jobs_rx) = bounded(4);
    let (permissions, perm_rx) = bounded(4);
    let (forms, form_rx) = bounded(4);
    let (catalog, _cat_rx) = bounded(4);
    let (stop, _stop_rx) = bounded(4);
    let (_results_tx, results) = bounded(4);
    let mut ui = Ui::new(Handle {
        connection: None,
        workspace_id: None,
        jobs,
        permissions,
        forms,
        catalog,
        stop,
        results,
    });
    ui.online = true;
    ui.known = true;
    ui.permissions_lane.known = true;
    ui.permissions_lane.reading = false;
    ui.forms_lane.known = true;
    ui.forms_lane.reading = false;
    while perm_rx.try_recv().is_ok() {}
    while form_rx.try_recv().is_ok() {}
    setup(&mut ui);
    s.agent = Some(ui);
    let mut rt = Runtime::new(s, view_fn, (1000.0, 900.0), Env::new(false, 1.0));
    for _ in 0..8 {
        rt.frame(0.02);
    }
    (rt, perm_rx, form_rx)
}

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
            Ok(PendingJob::Act(Action::Permission(id, decision, _), _)) => {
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

    // Ctrl+Enter submits even from the reason textarea.
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    rt.frame(0.02);
    match perm_rx.try_recv() {
        Ok(PendingJob::Act(Action::Permission(id, decision, msg), _)) => {
            assert_eq!(id, "perm-2");
            assert_eq!(decision, "once");
            assert_eq!(msg, "yan");
        }
        _ => panic!("Ctrl+Enter from reason field must submit permission once"),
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
        Ok(PendingJob::Act(Action::Permission(id, d, _), _)) if id == "perm-unsup" && d == "reject"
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
        Ok(PendingJob::Act(Action::Answer(id, _, _, _), _)) if id == "form-1"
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
