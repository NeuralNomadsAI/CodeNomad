use super::super::view;
use super::{sample_active, sample_shell, settle_list};
use crate::{
    State,
    files::test_http::{Http, settle_until, wait, wake_signal},
    platform,
    strings::t,
};
use codenomad_client::automations::{
    Action, AutomationOutcome, AutomationStatus, AutomationTrigger,
};
use rune::{Tx, col};
use rune_theme_codenomad::layout::{self, Layout};

#[test]
fn debug_shell_status_r2_older_unsupported_list_keeps_newer_command_error() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        let p = &mut s.status_services.automations;
        p.bind(&http.backend);
        p.online(true);
        p.show(true);
        p.loaded = true;
        p.items = vec![sample_active(None)];
        let mut tx = Tx::default();
        p.poll_at(1000.0, false, &s.reads, &s.wake, &mut tx);
        let old = http.accept().await;
        p.run_action("aut_1".into(), Action::Pause, &s.wake);
        let pause = http.accept().await;
        assert!(pause.header.contains("/automations/aut_1/pause "));
        pause
            .reply(
                409,
                serde_json::json!({"upstream":true,"error":"Pause refused"}),
            )
            .await;
        wait(async {
            while p.is_busy("aut_1") {
                p.poll_at(1001.0, false, &s.reads, &s.wake, &mut tx);
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(p.error.as_deref(), Some("Pause refused"));
        let _ = old
            .try_reply(200, serde_json::json!({"status":"unsupported"}))
            .await;
        settle_list(&mut s).await;
        assert_eq!(
            s.status_services.automations.error.as_deref(),
            Some("Pause refused")
        );
        let mut rt = rune::Runtime::new(
            s,
            |s, cx| layout::render(cx, |_| view(s).unwrap_or_else(col)),
            (360.0, 420.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("Pause refused")
        );
    });
}

#[test]
fn debug_shell_status_s4_late_list_cannot_restore_deleted_automation() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        let p = &mut s.status_services.automations;
        p.bind(&http.backend);
        p.online(true);
        p.show(true);
        p.loaded = true;
        p.items = vec![sample_active(None)];
        let mut tx = Tx::default();
        p.poll_at(1000.0, false, &s.reads, &s.wake, &mut tx);
        let old = http.accept().await;
        assert!(
            old.header
                .starts_with("GET /api/workspaces/owned/sessions/session/automations ")
        );
        p.confirm_delete_id = Some("aut_1".into());
        p.run_action("aut_1".into(), Action::Delete, &s.wake);
        let delete = http.accept().await;
        assert!(
            delete
                .header
                .starts_with("DELETE /api/workspaces/owned/sessions/session/automations/aut_1 ")
        );
        delete.reply(200, serde_json::json!({"status":"ok"})).await;
        wait(async {
            while p.is_busy("aut_1") {
                p.poll_at(1001.0, false, &s.reads, &s.wake, &mut tx);
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(p.items.is_empty());
        let _ = old
            .try_reply(
                200,
                serde_json::json!({
                    "status":"ok", "automations":[{
                        "id":"aut_1", "name":"Check", "status":"active",
                        "trigger":{"type":"every","every":"5 minutes"},
                        "action":{"type":"prompt","prompt":"Ping"},
                        "runCount":1, "createdAt":1000, "updatedAt":1000
                    }]
                }),
            )
            .await;
        let followup = tokio::spawn(async move {
            let req = http.accept().await;
            assert!(req.header.starts_with("GET "));
            req.reply(200, serde_json::json!({"status":"unavailable"}))
                .await;
        });
        settle_list(&mut s).await;
        followup.await.unwrap();
        assert!(
            s.status_services.automations.items.is_empty(),
            "old GET resurrected the deleted automation"
        );
    });
}

#[test]
fn debug_shell_status_s5_unavailable_first_list_shows_load_error() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        let p = &mut s.status_services.automations;
        p.bind(&http.backend);
        p.online(true);
        p.show(true);
        let mut tx = Tx::default();
        p.poll_at(1000.0, false, &s.reads, &s.wake, &mut tx);
        http.accept()
            .await
            .reply(200, serde_json::json!({"status":"unavailable"}))
            .await;
        settle_list(&mut s).await;
        let mut rt = rune::Runtime::new(
            s,
            |s, cx| layout::render(cx, |_| view(s).unwrap_or_else(col)),
            (360.0, 420.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(
            rt.elements().iter().any(|e| e.role == "alert"),
            "missing load error"
        );
    });
}

#[test]
fn debug_shell_status_s5_unavailable_list_blocks_bulk_clear_until_recovery() {
    use serde_json::json;

    async fn refresh(s: &mut State, http: &Http, body: serde_json::Value) {
        let p = &mut s.status_services.automations;
        p.invalidate();
        p.poll_at(1000.0, false, &s.reads, &s.wake, &mut Tx::default());
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("GET /api/workspaces/owned/sessions/ses_bulk/automations ")
        );
        req.reply(200, body).await;
        settle_list(s).await;
    }

    platform::block_on(async {
        let mut http = Http::new().await;
        http.backend.session = "ses_bulk".into();
        let mut s = crate::init();
        s.status_services.bind(&http.backend);
        s.status_services.online(true);
        s.status_services.show(true);
        let valid = json!({"status":"ok","automations":[{
            "id":"aut_done", "name":"Check", "status":"done",
            "trigger":{"type":"every","every":"5 minutes"},
            "action":{"type":"prompt","prompt":"Ping"},
            "runCount":1, "createdAt":1000, "updatedAt":1000
        }]});
        refresh(&mut s, &http, valid.clone()).await;
        let mut rt = rune::Runtime::new(
            s,
            |s, cx| layout::render(cx, |_| col().full_width().full_height().children(view(s))),
            (360.0, 640.0),
            rune::Env::new(true, 1.0),
        );
        let click = |rt: &mut rune::Runtime<State>, key: &str| {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.1);
        };
        rt.frame(0.0);
        click(&mut rt, "status-automations-clear-done");
        assert!(rt.find("automation-clear-done-accept").is_some());

        // An incomplete envelope is rejected as Unavailable before the user confirms.
        refresh(&mut rt.state, &http, json!({"status":"ok"})).await;
        rt.update(|s, _| s.status_services.automations.clear_done(&s.wake));
        http.quiet().await;
        rt.update(|s, tx| {
            s.status_services.automations.cancel_clear_done_confirm(tx);
        });

        refresh(&mut rt.state, &http, valid).await;
        rt.update(|_, _| {});
        rt.frame(0.1);
        click(&mut rt, "status-automations-clear-done");
        click(&mut rt, "automation-clear-done-accept");
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("DELETE /api/workspaces/owned/sessions/ses_bulk/automations/done ")
        );
        req.reply(200, json!({"status":"ok","deleted":1,"failed":0}))
            .await;
    });
}

#[test]
fn debug_shell_status_s6_unsupported_list_releases_delete_modal() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.status_services.bind(&http.backend);
        s.status_services.online(true);
        s.status_services.show(true);
        let p = &mut s.status_services.automations;
        p.items = vec![sample_active(None)];
        p.loaded = true;
        p.confirm_delete_id = Some("aut_1".into());
        assert!(crate::shell::shortcuts::modal_open(&s));
        let p = &mut s.status_services.automations;
        let mut tx = Tx::default();
        p.poll_at(1000.0, false, &s.reads, &s.wake, &mut tx);
        http.accept()
            .await
            .reply(200, serde_json::json!({"status":"unsupported"}))
            .await;
        settle_list(&mut s).await;
        assert!(view(&s).is_none());
        assert!(
            !crate::shell::shortcuts::modal_open(&s),
            "invisible confirmation still blocks shortcuts"
        );
    });
}

#[test]
fn debug_shell_status_s9_folded_active_count_excludes_paused() {
    let mut s = crate::init();
    let mut paused = sample_active(None);
    paused.id = "aut_paused".into();
    paused.status = AutomationStatus::Paused;
    s.status_services.automations.items = vec![sample_active(Some(10_000.0)), paused];
    crate::strings::with_locale("en", || {
        let mut rt = rune::Runtime::new(
            s,
            |s, cx| layout::render(cx, |_| view(s).unwrap()),
            (360.0, 420.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let (x, y) = rt.find("trigger").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.1);
        assert!(!rt.state.status_services.automations.expanded);
        let header = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("trigger"))
            .unwrap();
        let active = t(AutomationStatus::Active.i18n_key());
        assert!(
            header
                .label
                .as_deref()
                .is_some_and(|label| label.contains(&format!("1 {active}"))),
            "expected one active automation, got {:?}",
            header.label
        );
    });
}

#[test]
fn confirm_delete_card_is_modal_autofocuses_cancel_dismisses_on_escape_and_restores_focus() {
    let mut state = crate::init();
    state.status_services.automations.items = vec![sample_active(Some(10_000.0))];
    state.status_services.automations.confirm_delete_id = Some("aut_1".into());
    let mut rt = rune::Runtime::new(
        state,
        |s, cx| {
            crate::strings::with_locale("en", || {
                layout::render(cx, |_| view(s).unwrap_or_else(col))
            })
        },
        (360.0, 420.0),
        rune::Env::new(true, 1.0),
    );
    let focused_key = |rt: &mut rune::Runtime<State>| -> Option<String> {
        let mut out = None;
        rt.update(|_, tx| out = tx.focused().map(str::to_owned));
        out
    };
    rt.frame(0.0);
    rt.frame(0.016);

    let elements = rt.elements();
    let dialog = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("automation-delete-confirm"))
        .expect("delete confirmation dialog");
    assert_eq!(dialog.role, "alertdialog");
    let cancel = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("automation-delete-cancel"))
        .expect("cancel button");
    let expected_cancel = crate::strings::with_locale("en", || t("alertDialog.actions.cancel"));
    assert_eq!(
        cancel.label.as_deref(),
        Some(expected_cancel),
        "cancel button must use alertDialog.actions.cancel"
    );
    assert_eq!(
        focused_key(&mut rt).as_deref(),
        Some("automation-delete-cancel"),
        "modal alertdialog must autofocus cancel button"
    );

    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    rt.frame(0.016);
    rt.frame(0.016);
    assert_eq!(
        rt.state.status_services.automations.confirm_delete_id, None,
        "Escape must dismiss delete confirmation"
    );
    assert_eq!(
        focused_key(&mut rt).as_deref(),
        Some("automation-delete-aut_1"),
        "dismissing delete confirmation must restore focus to triggering delete button"
    );
}

#[test]
fn automations_section_bulk_clears_done() {
    use rune::{Env, Runtime, col};
    use rune_theme_codenomad::layout::{self, Layout};

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_bulk".into();

        let mut s = crate::init();
        s.show_chat();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.automations.dirty = false;
        s.status_services.automations.items = vec![
            sample_active(None),
            sample_shell(
                "aut_done_1",
                AutomationStatus::Done,
                Some(AutomationOutcome::Fired),
                None,
            ),
            sample_shell(
                "aut_done_2",
                AutomationStatus::Done,
                Some(AutomationOutcome::Fired),
                None,
            ),
        ];

        let render = |s: &State, cx: &mut rune::Cx<State>| {
            layout::render(cx, |_| {
                crate::strings::with_locale("en", || {
                    col().full_width().full_height().children(view(s))
                })
            })
        };

        let mut rt = Runtime::new(s, render, (360.0, 640.0), Env::new(true, 1.0));
        rt.frame(0.0);
        let elements = rt.elements();

        // Clicking the clear-done button opens the confirmation alertdialog; Escape cancels it.
        let clear_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("status-automations-clear-done"))
            .expect("clear-done button on Done toggle row");
        let cx = clear_btn.rect[0] + clear_btn.rect[2] * 0.5;
        let cy = clear_btn.rect[1] + clear_btn.rect[3] * 0.5;
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.1);
        rt.frame(0.1);
        assert!(rt.state.status_services.automations.confirm_delete_done);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("automation-clear-done-confirm"))
        );

        // Escape cancels the confirmation and restores focus to the clear-done button.
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: rune::Mods::default(),
        });
        rt.frame(0.2);
        rt.frame(0.2);
        assert!(!rt.state.status_services.automations.confirm_delete_done);

        // Confirming bulk clear sends DELETE .../automations/done and removes done items.
        let server = tokio::spawn(async move {
            let req = http.accept().await;
            assert!(
                req.header.starts_with(
                    "DELETE /api/workspaces/owned/sessions/ses_bulk/automations/done "
                ),
                "{}",
                req.header
            );
            req.reply(
                200,
                serde_json::json!({ "status": "ok", "deleted": 2, "failed": 0 }),
            )
            .await;
        });
        let (wake, wake_notify) = wake_signal();
        rt.update(|s, _| {
            s.wake = wake;
            let wake = s.wake.clone();
            s.status_services.automations.clear_done(&wake);
        });
        settle_until(&wake_notify, "bulk clear done automations", || {
            let mut tx = Tx::default();
            let done = rt.state.status_services.automations.poll_at(
                1000.0,
                false,
                &rt.state.reads,
                &rt.state.wake,
                &mut tx,
            );
            done && rt.state.status_services.automations.clearing_done.is_none()
        })
        .await;
        server.await.unwrap();
        assert_eq!(rt.state.status_services.automations.items.len(), 1);
        assert_eq!(rt.state.status_services.automations.items[0].id, "aut_1");
    });
}

#[test]
fn run_now_button_renders_only_for_active_non_event_automations_when_supported() {
    let mut active_timer = sample_active(None);
    active_timer.id = "aut_timer".into();
    let mut paused_timer = sample_active(None);
    paused_timer.id = "aut_paused".into();
    paused_timer.status = AutomationStatus::Paused;
    let mut event_item = sample_active(None);
    event_item.id = "aut_event".into();
    event_item.trigger = AutomationTrigger::Event {
        server: "git".into(),
        event: "push".into(),
    };

    let render = |s: &State, cx: &mut rune::Cx<State>| {
        crate::strings::with_locale("en", || layout::render(cx, |_| view(s).unwrap_or_else(col)))
    };

    let mut unsupported = crate::init();
    unsupported.status_services.automations.can_run_now = false;
    unsupported.status_services.automations.items = vec![active_timer.clone()];
    let mut rt = rune::Runtime::new(
        unsupported,
        render,
        (360.0, 420.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.find("automation-run-aut_timer").is_none());

    let mut supported = crate::init();
    supported.status_services.automations.can_run_now = true;
    supported.status_services.automations.items = vec![active_timer, paused_timer, event_item];
    let mut rt = rune::Runtime::new(supported, render, (360.0, 420.0), rune::Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(rt.find("automation-run-aut_timer").is_some());
    assert!(rt.find("automation-run-aut_paused").is_none());
    assert!(rt.find("automation-run-aut_event").is_none());
}
