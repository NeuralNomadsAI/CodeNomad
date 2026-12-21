use super::question_shortcuts::{focused_key, question_form, send_key, single_choice_field};
use super::*;
use crate::agent_api::FormKind;
use std::rc::Rc;

fn same_id_permission_variants() -> Vec<(&'static str, Permission)> {
    let mut changed_resources = permission("perm-same", true);
    changed_resources.resources = vec!["rm -rf /tmp/prod".into()];

    let mut changed_message = permission("perm-same", true);
    changed_message.message = "Deploy to production".into();

    let mut changed_target = permission("perm-same", true);
    changed_target.session_id = "ses-other".into();

    let mut changed_save = permission("perm-same", true);
    changed_save.save = vec!["bash:deploy".into()];

    vec![
        ("resources", changed_resources),
        ("message", changed_message),
        ("target_session", changed_target),
        ("save", changed_save),
    ]
}

#[test]
fn stale_permission_button_clicks_block_on_same_id_change_selection_collapse_role_and_scope() {
    for button in ["reject", "allow_always", "allow_once"] {
        let expected_decision = match button {
            "reject" => "reject",
            "allow_always" => "always",
            _ => "once",
        };

        // 1. Same-ID permission replacement (resources, message, target_session, save) before
        //    paint blocks stale pointer click; deliberate click after paint acts immediately.
        for (label, replacement) in same_id_permission_variants() {
            let (mut rt, perm_rx, form_rx) = runtime_with_channels(
                |ui| {
                    ui.permissions = vec![permission("perm-same", true)];
                    ui.reasons.insert("perm-same".into(), TextEdit::new(""));
                    ui.selected = "perm-same".into();
                },
                view_en,
            );
            let (bx, by) = rt
                .find(button)
                .unwrap_or_else(|| panic!("missing {button}"));
            rt.update(|s, _| {
                s.agent.as_mut().unwrap().permissions = vec![replacement.clone()];
            });
            rt.pointer_down(bx, by);
            rt.pointer_up(bx, by);
            rt.frame(0.02);
            assert!(
                perm_rx.try_recv().is_err() && form_rx.try_recv().is_err(),
                "stale {button} click must block when same-ID permission {label} changed before paint"
            );

            click(&mut rt, button);
            assert!(form_rx.try_recv().is_err());
            assert!(
                matches!(
                    perm_rx.try_recv(),
                    Ok(PendingJob::Act(Action::Permission(id, decision, _, _, _), _))
                        if id == "perm-same" && decision == expected_decision
                ),
                "deliberate {button} click must succeed after same-ID replacement ({label}) mounts"
            );
        }

        // 2. Selection move, dock collapse, role switch (Permission -> homonymous Form) and
        //    scope rotation before paint all make the pending button click inert.
        let mutations: [(&'static str, fn(&mut State)); 4] = [
            ("selection", |s| {
                let a = s.agent.as_mut().unwrap();
                a.permissions.push(permission("perm-other", true));
                a.reasons.insert("perm-other".into(), TextEdit::new(""));
                a.selected = "perm-other".into();
            }),
            ("collapse", |s| {
                s.agent.as_mut().unwrap().dock_collapsed = true;
            }),
            ("role_switch", |s| {
                let a = s.agent.as_mut().unwrap();
                a.permissions.clear();
                a.forms = vec![question_form("perm-same", vec![single_choice_field("q0")])];
                crate::agent_forms::seed(&a.forms, &mut a.drafts);
            }),
            ("scope", |s| {
                s.input_scope = Rc::new(());
            }),
        ];
        for (label, mutate) in mutations {
            let (mut mrt, mperm_rx, mform_rx) = runtime_with_channels(
                |ui| {
                    ui.permissions = vec![permission("perm-same", true)];
                    ui.reasons.insert("perm-same".into(), TextEdit::new(""));
                    ui.selected = "perm-same".into();
                },
                view_en,
            );
            let (mx, my) = mrt
                .find(button)
                .unwrap_or_else(|| panic!("missing {button}"));
            mrt.update(|s, _| mutate(s));
            mrt.pointer_down(mx, my);
            mrt.pointer_up(mx, my);
            mrt.frame(0.02);
            assert!(
                mperm_rx.try_recv().is_err() && mform_rx.try_recv().is_err(),
                "stale {button} click must stay inert after {label} change before paint"
            );
        }
    }
}

#[test]
fn same_id_permission_replacement_before_paint_blocks_stale_keys_and_allows_after_mount() {
    let mut replacement = permission("perm-same", true);
    replacement.resources = vec!["git push --force".into()];
    replacement.message = "Force push to main".into();

    for (key, mods, repeat) in [
        (Key::Text("y".into()), Mods::default(), false),
        (Key::Text("a".into()), Mods::default(), false),
        (
            Key::Text("A".into()),
            Mods {
                shift: true,
                ..Mods::default()
            },
            false,
        ),
        (Key::Text("n".into()), Mods::default(), false),
        (Key::Text("d".into()), Mods::default(), false),
        (Key::Escape, Mods::default(), false),
        (
            Key::Enter,
            Mods {
                ctrl: true,
                ..Mods::default()
            },
            false,
        ),
        (Key::Enter, Mods::default(), false),
        (Key::Text(" ".into()), Mods::default(), false),
        (Key::Text("y".into()), Mods::default(), true),
        (Key::Enter, Mods::default(), true),
    ] {
        let (mut rt, perm_rx, form_rx) = runtime_with_channels(
            |ui| {
                ui.permissions = vec![permission("perm-same", true)];
                ui.reasons.insert("perm-same".into(), TextEdit::new(""));
                ui.selected = "perm-same".into();
            },
            view_en,
        );
        rt.update(|_, tx| tx.focus("allow_once", true));
        rt.frame(0.02);

        rt.update(|s, _| {
            s.agent.as_mut().unwrap().permissions = vec![replacement.clone()];
        });
        if repeat {
            rt.repeat_key(KeyEvent { key, mods });
        } else {
            rt.key(KeyEvent { key, mods });
        }
        rt.frame(0.02);
        assert!(
            perm_rx.try_recv().is_err() && form_rx.try_recv().is_err(),
            "same-ID permission replacement must block stale key before mount"
        );

        // Once mounted on that frame, a deliberate shortcut acts immediately (no 800 ms delay).
        rt.update(|_, tx| tx.focus("allow_once", true));
        rt.frame(0.02);
        send_key(&mut rt, Key::Text("y".into()), Mods::default());
        assert!(form_rx.try_recv().is_err());
        assert!(matches!(
            perm_rx.try_recv(),
            Ok(PendingJob::Act(Action::Permission(id, decision, _, _, _), _))
                if id == "perm-same" && decision == "once"
        ));
    }
}

#[test]
fn question_to_permission_rescued_reject_and_cancel_question_requalification_block_before_paint() {
    // Question -> Permission where focus rescues onto `reject`: neither approval nor denial acts
    // before paint (including repeat keys), then deliberate action works immediately after mount.
    for (key, mods, repeat) in [
        (Key::Enter, Mods::default(), false),
        (Key::Text(" ".into()), Mods::default(), false),
        (Key::Enter, Mods::default(), true),
        (Key::Text(" ".into()), Mods::default(), true),
        (Key::Text("n".into()), Mods::default(), false),
        (Key::Escape, Mods::default(), false),
        (Key::Text("y".into()), Mods::default(), false),
    ] {
        let (mut rt, perm_rx, form_rx) = runtime_with_channels(
            |ui| {
                ui.forms = vec![question_form("q-old", vec![single_choice_field("q0")])];
                ui.permissions = vec![permission("perm-next", true)];
                ui.reasons.insert("perm-next".into(), TextEdit::new(""));
                crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
                ui.selected = "q-old".into();
            },
            view_en,
        );
        rt.frame(0.85);
        rt.update(|_, tx| tx.focus("cancel-question", true));
        rt.frame(0.02);

        rt.update(|s, _| {
            s.agent
                .as_mut()
                .unwrap()
                .forget_pending_request(true, "q-old");
        });
        if repeat {
            rt.repeat_key(KeyEvent { key, mods });
        } else {
            rt.key(KeyEvent { key, mods });
        }
        rt.frame(0.02);
        assert!(
            perm_rx.try_recv().is_err() && form_rx.try_recv().is_err(),
            "stale Question key must neither approve nor deny even when focus rescues onto reject"
        );
        assert!(
            !rt.state.agent.as_ref().unwrap().dock_collapsed,
            "stale Question key on rescued pending-toggle must not collapse the permission dock"
        );
        assert!(
            matches!(
                focused_key(&mut rt).as_deref(),
                Some("reject" | "allow_always" | "allow_once" | "pending-toggle")
            ),
            "focus must remain inside the painted permission dock"
        );

        rt.update(|_, tx| tx.focus("reject", true));
        rt.frame(0.02);
        send_key(&mut rt, Key::Text(" ".into()), Mods::default());
        assert!(form_rx.try_recv().is_err());
        assert!(matches!(
            perm_rx.try_recv(),
            Ok(PendingJob::Act(Action::Permission(id, decision, _, _, _), _))
                if id == "perm-next" && decision == "reject"
        ));
    }

    // Question -> ordinary Form requalification with focus retained on `cancel-question`:
    // Space/Enter/repeat before paint stay inert, then deliberate Space after mount cancels.
    let unmarked = Form {
        kind: None,
        ..question_form("q-cancel-req", vec![single_choice_field("q0")])
    };
    for (key, repeat) in [
        (Key::Text(" ".into()), false),
        (Key::Enter, false),
        (Key::Text(" ".into()), true),
        (Key::Enter, true),
    ] {
        let (mut crt, cperm_rx, cform_rx) = runtime_with_channels(
            |ui| {
                ui.forms = vec![Form {
                    kind: Some(FormKind::Question),
                    ..unmarked.clone()
                }];
                crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
                ui.selected = "q-cancel-req".into();
            },
            view_en,
        );
        crt.frame(0.85);
        crt.update(|_, tx| tx.focus("cancel-question", true));
        crt.frame(0.02);
        crt.update(|s, _| {
            let a = s.agent.as_mut().unwrap();
            a.forms = vec![unmarked.clone()];
            crate::agent_forms::seed(&a.forms, &mut a.drafts);
        });
        if repeat {
            crt.repeat_key(KeyEvent {
                key,
                mods: Mods::default(),
            });
        } else {
            crt.key(KeyEvent {
                key,
                mods: Mods::default(),
            });
        }
        crt.frame(0.02);
        assert!(
            cperm_rx.try_recv().is_err() && cform_rx.try_recv().is_err(),
            "Question -> Form requalification must block stale cancel-question key on frame drain"
        );

        send_key(&mut crt, Key::Text(" ".into()), Mods::default());
        assert!(cperm_rx.try_recv().is_err());
        assert!(matches!(
            cform_rx.try_recv(),
            Ok(PendingJob::Act(Action::Cancel(id, _), _)) if id == "q-cancel-req"
        ));
    }
}

fn agent_ui_with_channels(
    setup: impl FnOnce(&mut Ui),
) -> (Ui, Receiver<PendingJob>, Receiver<PendingJob>) {
    let (jobs, _jobs_rx) = bounded(4);
    let (permissions, perm_rx) = bounded(4);
    let (forms, form_rx) = bounded(4);
    let (catalog, _cat_rx) = bounded(4);
    let (stop, _stop_rx) = bounded(4);
    let (_results_tx, results) = bounded(4);
    let mut ui = Ui::new(Handle {
        connection: None,
        workspace_id: None,
        session_id: String::new(),
        jobs,
        permissions,
        permission_mutations: None,
        form_mutations: None,
        session_forms: None,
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
    (ui, perm_rx, form_rx)
}

#[test]
fn swapping_agent_instances_without_empty_frame_fences_pre_mount_and_mounts_fresh_instance() {
    // Agent A mounts at epoch 1; swapping directly to a brand-new Agent B (also starting at
    // epoch 1) without an empty frame must fence queued keys before paint and still fire on_mount
    // for Agent B so deliberate shortcuts work immediately on the next frame.
    let (mut rt, perm_a_rx, _) = runtime_with_channels(
        |ui| {
            ui.permissions = vec![permission("perm-a", true)];
            ui.reasons.insert("perm-a".into(), TextEdit::new(""));
            ui.selected = "perm-a".into();
        },
        view_en,
    );
    rt.update(|_, tx| tx.focus("allow_once", true));
    rt.frame(0.02);

    let (agent_b, perm_b_rx, _) = agent_ui_with_channels(|ui| {
        ui.permissions = vec![permission("perm-b", true)];
        ui.reasons.insert("perm-b".into(), TextEdit::new(""));
        ui.selected = "perm-b".into();
    });
    rt.update(|s, _| {
        s.agent = Some(agent_b);
        s.renew_scope();
    });
    rt.key(KeyEvent {
        key: Key::Text("y".into()),
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert!(
        perm_a_rx.try_recv().is_err() && perm_b_rx.try_recv().is_err(),
        "stale key across direct agent swap must not act before the new instance mounts"
    );

    // Deliberate shortcut works immediately once the swapped instance has mounted.
    rt.update(|_, tx| tx.focus("allow_once", true));
    rt.frame(0.02);
    send_key(&mut rt, Key::Text("y".into()), Mods::default());
    assert!(perm_a_rx.try_recv().is_err());
    assert!(
        matches!(
            perm_b_rx.try_recv(),
            Ok(PendingJob::Act(Action::Permission(id, decision, _, _, _), _))
                if id == "perm-b" && decision == "once"
        ),
        "fresh agent instance must mount without NodeId collision and accept deliberate shortcut"
    );
}

#[test]
fn cached_agent_restore_and_scope_rotation_rearm_guard_and_drop_cached_review_detail() {
    use crate::agent_api::{ArtifactPublishReview, ArtifactVisibility, PermissionReviewDetail};
    use crate::workspace::Cache;

    // 1. Restoring a cached agent (even one parked with presented=true, interacted=true) across
    //    `s.renew_scope()` without an empty frame must fence stale keys and re-arm the Question
    //    800 ms window.
    let (mut rt, _, form_a_rx) = runtime_with_channels(
        |ui| {
            ui.forms = vec![question_form("q-tab-a", vec![single_choice_field("q0")])];
            crate::agent_forms::seed(&ui.forms, &mut ui.drafts);
            ui.selected = "q-tab-a".into();
        },
        view_en,
    );
    let fast_key = crate::agent_forms::string_option_key("q0", "fast");
    rt.frame(0.85);
    rt.update(|_, tx| tx.focus(fast_key.clone(), true));
    rt.frame(0.02);
    send_key(&mut rt, Key::Down, Mods::default());

    let mut parked_a = None;
    let (agent_b, perm_b_rx, _) = agent_ui_with_channels(|ui| {
        ui.permissions = vec![permission("perm-tab-b", true)];
        ui.reasons.insert("perm-tab-b".into(), TextEdit::new(""));
        ui.selected = "perm-tab-b".into();
    });
    rt.update(|s, _| {
        parked_a = Some(Cache::park_for_test(s));
        s.agent = Some(agent_b);
        s.renew_scope();
    });
    rt.frame(0.02);

    rt.update(|s, _| {
        parked_a.take().unwrap().apply(s);
        s.renew_scope();
    });
    rt.key(KeyEvent {
        key: Key::Text("1".into()),
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert!(
        perm_b_rx.try_recv().is_err() && form_a_rx.try_recv().is_err(),
        "stale key on restored cached tab must not act before mount"
    );

    // Restored Question must also re-arm its 800 ms window despite prior interaction before park.
    rt.update(|_, tx| tx.focus(fast_key.clone(), true));
    rt.frame(0.02);
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    assert!(
        form_a_rx.try_recv().is_err(),
        "restored cached Question must re-arm its 800 ms arrival guard"
    );
    rt.frame(0.85);
    send_key(&mut rt, Key::Text("1".into()), Mods::default());
    assert!(matches!(
        form_a_rx.try_recv(),
        Ok(PendingJob::Act(Action::Answer(id, answer, _, _, Some(FormKind::Question)), _))
            if id == "q-tab-a" && answer == json!({"q0": "fast"})
    ));

    // 2. Direct input_scope rotation (without renew_scope) also rearms presentation via probe
    //    binding, and Cache::take / renew_scope clear rendered permission identity immediately so
    //    no PermissionReviewDetail lingers in the guard.
    let mut guarded = permission("perm-detail", true);
    guarded.review_v2 = true;
    guarded.detail = Some(PermissionReviewDetail::ArtifactPublish(Box::new(
        ArtifactPublishReview {
            title: "Secret".into(),
            provider: "gist".into(),
            destination: "gist".into(),
            visibility: ArtifactVisibility::Private,
        },
    )));
    let (mut prt, perm_rx, _) = runtime_with_channels(
        |ui| {
            ui.permissions = vec![guarded.clone()];
            ui.reasons.insert("perm-detail".into(), TextEdit::new(""));
            ui.selected = "perm-detail".into();
        },
        view_en,
    );
    prt.update(|_, tx| tx.focus("reject", true));
    prt.frame(0.02);
    assert!(
        prt.state
            .agent
            .as_ref()
            .unwrap()
            .rendered_permission_matches(&guarded)
    );

    prt.update(|s, _| {
        s.input_scope = Rc::new(());
    });
    prt.key(KeyEvent {
        key: Key::Text("n".into()),
        mods: Mods::default(),
    });
    prt.frame(0.02);
    assert!(
        perm_rx.try_recv().is_err(),
        "direct input_scope rotation must fence stale key before fresh probe mount"
    );
    assert!(
        prt.state
            .agent
            .as_ref()
            .unwrap()
            .rendered_permission_matches(&guarded),
        "fresh probe mount after direct input_scope rotation must restore presented state"
    );

    // renew_scope() drops rendered permission identity immediately (before any frame).
    prt.update(|s, _| s.renew_scope());
    assert!(
        !prt.state.agent.as_ref().unwrap().has_rendered_request()
            && !prt
                .state
                .agent
                .as_ref()
                .unwrap()
                .rendered_permission_matches(&guarded),
        "renew_scope must drop rendered permission identity and review detail immediately"
    );
    prt.frame(0.02);
    assert!(
        prt.state
            .agent
            .as_ref()
            .unwrap()
            .rendered_permission_matches(&guarded)
    );

    // Cache::take() drops rendered permission identity immediately so no review detail stays in cache.
    let mut taken = None;
    prt.update(|s, _| {
        taken = Some(Cache::take(s));
    });
    let mut scratch = crate::init();
    taken.unwrap().apply(&mut scratch);
    assert!(
        !scratch.agent.as_ref().unwrap().has_rendered_request()
            && !scratch
                .agent
                .as_ref()
                .unwrap()
                .rendered_permission_matches(&guarded),
        "Cache::take must drop rendered permission identity before caching"
    );
}
