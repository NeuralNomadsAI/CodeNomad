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
        session_id: String::new(),
        action: "bash".into(),
        resources: vec!["cargo test".into()],
        message: "Run tests".into(),
        supported,
        can_save: true,
        tool: None,
        diff: None,
    }
}

fn with_diff(id: &str, text: &str) -> Permission {
    let mut request = permission(id, true);
    request.diff = Some(crate::agent_api::PermissionDiff::Source {
        text: text.into(),
        path: Some("src/main.rs".into()),
    });
    request
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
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
fn unreviewed_patch_blocks_buttons_and_every_approval_shortcut_but_allows_rejection() {
    let patch = "@@ -1 +1 @@\n-old\n+new\n".repeat(1_000);
    let (mut rt, replies, _) = runtime_with_channels(
        |ui| ui.apply_permissions(Some(vec![with_diff("one", &patch)])),
        view_en,
    );
    for key in ["allow_once", "allow_always"] {
        click(&mut rt, key);
        assert!(replies.try_recv().is_err(), "{key}");
    }

    rt.update(|_, tx| tx.focus("reject", true));
    rt.frame(0.02);
    for (key, mods) in [
        (Key::Text("a".into()), Mods::default()),
        (Key::Text("y".into()), Mods::default()),
        (
            Key::Text("A".into()),
            Mods {
                shift: true,
                ..Mods::default()
            },
        ),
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
    ] {
        rt.key(KeyEvent { key, mods });
        rt.frame(0.02);
        assert!(replies.try_recv().is_err());
    }
    rt.key(KeyEvent {
        key: Key::Text("n".into()),
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert!(matches!(
        replies.try_recv(),
        Ok(PendingJob::Act(Action::Permission(id, decision, _, None, _), _))
            if id == "one" && decision == "reject"
    ));
}

#[test]
fn final_diff_page_enables_approval_only_for_the_reviewed_request() {
    let patch = "𐐷".repeat(10_001);
    let (mut rt, replies, _) = runtime_with_channels(
        |ui| {
            ui.apply_permissions(Some(vec![
                with_diff("one", &patch),
                with_diff("two", &patch),
            ]))
        },
        view_en,
    );
    click(&mut rt, "permission-diff-next");
    click(&mut rt, "allow_once");
    assert!(replies.try_recv().is_err());
    click(&mut rt, "permission-diff-next");
    click(&mut rt, "pending-next");
    click(&mut rt, "allow_once");
    assert!(replies.try_recv().is_err());
    click(&mut rt, "pending-prev");
    click(&mut rt, "permission-diff-previous");
    rt.update(|ui, _| {
        ui.agent
            .as_mut()
            .unwrap()
            .apply_permissions(Some(vec![with_diff("one", &patch)]));
    });
    rt.frame(0.02);
    click(&mut rt, "allow_always");
    assert!(matches!(
        replies.try_recv(),
        Ok(PendingJob::Act(Action::Permission(id, decision, _, Some(diff), _), _))
            if id == "one" && decision == "always" && Some(&diff) == with_diff("one", &patch).diff.as_ref()
    ));
}

#[test]
fn only_successful_full_copy_unlocks_the_current_diff() {
    let patch = "-old\n+new\n".repeat(2_500);
    let replacement = format!("{patch}+changed\n");
    let (mut rt, replies, _) = runtime_with_channels(
        |ui| ui.apply_permissions(Some(vec![with_diff("one", &patch)])),
        view_en,
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    clipboard.fail_writes(Some("unavailable"));
    click(&mut rt, "permission-diff-copy");
    rt.frame(0.02);
    click(&mut rt, "allow_once");
    assert!(replies.try_recv().is_err());

    clipboard.fail_writes(None);
    click(&mut rt, "permission-diff-copy");
    rt.frame(0.02);
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some(patch.as_str())
    );
    assert!(
        rt.state
            .agent
            .as_ref()
            .is_some_and(|ui| ui.can_reply_permission(&ui.permissions[0], "once"))
    );

    rt.update(|s, _| {
        s.agent
            .as_mut()
            .unwrap()
            .apply_permissions(Some(vec![with_diff("one", &replacement)]));
    });
    rt.frame(0.02);
    click(&mut rt, "allow_once");
    assert!(replies.try_recv().is_err());
    click(&mut rt, "permission-diff-copy");
    rt.frame(0.02);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    rt.frame(0.02);
    assert!(matches!(
        replies.try_recv(),
        Ok(PendingJob::Act(Action::Permission(id, decision, _, Some(_), _), _))
            if id == "one" && decision == "once"
    ));
}

#[test]
fn deferred_permission_source_follows_selection_without_locking_denial() {
    let patch = "-old\n+new\n".repeat(1_100);
    let mut one = permission("one", true);
    one.diff = Some(PermissionDiff::Deferred);
    let mut two = permission("two", true);
    two.diff = Some(PermissionDiff::Deferred);
    let (mut rt, replies, _) =
        runtime_with_channels(|ui| ui.apply_permissions(Some(vec![one, two])), view_en);
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.request_permission_detail();
        assert!(ui.can_reply_permission(&ui.permissions[0], "reject"));
        assert!(!ui.can_reply_permission(&ui.permissions[0], "once"));
        ui.select_request("two".into());
    });
    let generation = match replies.try_recv() {
        Ok(PendingJob::PermissionDetail(_, id, generation)) if id == "one" => generation,
        _ => panic!("expected detail request for the first selected permission"),
    };
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.apply_permission_detail("one".into(), generation, Some(with_diff("one", &patch)));
        ui.request_permission_detail();
        assert_eq!(ui.permissions[1].diff, Some(PermissionDiff::Deferred));
    });
    let generation = match replies.try_recv() {
        Ok(PendingJob::PermissionDetail(_, id, generation)) if id == "two" => generation,
        _ => panic!("expected detail request for the second selected permission"),
    };
    rt.update(|s, _| {
        s.agent.as_mut().unwrap().apply_permission_detail(
            "two".into(),
            generation,
            Some(with_diff("two", &patch)),
        );
    });
    rt.frame(0.02);
    click(&mut rt, "permission-diff-next");
    click(&mut rt, "allow_once");
    assert!(matches!(
        replies.try_recv(),
        Ok(PendingJob::Act(Action::Permission(id, decision, _, Some(_), _), _))
            if id == "two" && decision == "once"
    ));
}

fn permission_queue() -> (Ui, Receiver<PendingJob>, Sender<Result>) {
    let mut ui = Ui::new(Handle::test_for_session("session"));
    ui.test_mark_ready();
    let (permissions, requests) = bounded(1);
    let (out, results) = bounded(1);
    ui.handle.permissions = permissions;
    ui.handle.results = results;
    (ui, requests, out)
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn final_input_confirmed_external_reply_unlocks_despite_a_truncated_owner_read() {
    use crate::files::test_http::{Http, wait};

    crate::platform::block_on(async {
        for (reply_status, read_status) in [(503, 503), (503, 200), (204, 503), (204, 200)] {
            let http = Http::new().await;
            let (mut ui, requests, out) = permission_queue();
            let mut rows: Vec<_> = (0..130)
                .map(|i| {
                    json!({"id":format!("p{i}"),"sessionID":"other","action":"read","resources":["a.rs"]})
                })
                .collect();
            let backend = http.backend.clone();
            let scan = tokio::spawn(async move { backend.global_forms_only_snapshot().await });
            http.accept()
                .await
                .reply(200, json!({"worktrees":[{"directory":"/repo"}]}))
                .await;
            http.accept()
                .await
                .reply(
                    200,
                    json!({"supported":true,"directories":[{
                        "directory":"/repo","status":"ok","locations":[{
                            "location":{"directory":"/repo"},"forms":[],"permissions":rows
                        }]
                    }]}),
                )
                .await;
            ui.apply_forms_with_authority(Some(wait(scan).await.unwrap()), None, false);
            assert!(!ui.blocked() && !ui.navigation_blocked());

            let worker = start(http.backend.clone(), std::sync::Arc::new(|| {}));
            ui.handle.permission_mutations = worker.permission_mutations;
            assert!(ui.reply_permission("p0".into(), "reject"));
            let reply = http.accept().await;
            assert!(reply.header.contains("/session/other/permission/p0/reply "));
            reply.reply(reply_status, json!({})).await;
            let active = http.accept().await;
            assert!(active.header.contains("/session/session/permission "));
            active.reply(200, json!({"data":[]})).await;
            let owner = http.accept().await;
            assert!(owner.header.contains("/session/other/permission "));
            // Same partial read after either POST: only the acknowledgement proves settlement.
            rows.remove(0);
            rows.rotate_left(1); // p1 is beyond the owner read's limit.
            owner.reply(read_status, json!({"data":rows})).await;
            out.try_send(wait(worker.results.recv()).await.unwrap())
                .unwrap();
            assert!(ui.poll());

            let uncertain = reply_status != 204;
            assert_eq!(ui.permissions.iter().any(|p| p.id == "p0"), uncertain);
            if read_status == 503 {
                assert!(ui.blocked() && ui.navigation_blocked());
                assert!(!ui.can_reject_permission());
                ui.refresh_permissions();
                let PendingJob::ReadSession(session, generation) = requests.try_recv().unwrap()
                else {
                    panic!("recovery must only read the owner");
                };
                let backend = http.backend.clone();
                let read =
                    tokio::spawn(async move { backend.permissions_snapshot_for("other").await });
                http.accept().await.reply(200, json!({"data":rows})).await;
                out.try_send(Result::ExternalPermissionRead(
                    session,
                    Some(PermissionList::default()),
                    wait(read).await.unwrap(),
                    generation,
                ))
                .unwrap();
                assert!(ui.poll());
                assert_eq!(ui.permissions.iter().any(|p| p.id == "p0"), uncertain);
            }
            let sibling = ui.permissions.iter().find(|p| p.id == "p1").unwrap();
            assert_eq!(
                (
                    ui.blocked(),
                    ui.navigation_blocked(),
                    ui.can_reply_permission(sibling, "reject")
                ),
                (uncertain, uncertain, !uncertain),
                "reply {reply_status}, owner read {read_status}"
            );
        }
    });
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn review_input_active_permission_keeps_its_reason_across_a_truncated_refresh() {
    crate::platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let (mut ui, requests, out) = permission_queue();
        ui.external_permissions_complete = true;
        let rows: Vec<_> = (0..129)
            .map(|i| {
                json!({"id":format!("p{i}"),"sessionID":"session","action":"read","resources":["a.rs"]})
            })
            .collect();
        let last = json!({"data":[rows[128]]});
        let snapshots = [last.clone(), json!({"data":rows}), last];
        for (index, body) in snapshots.into_iter().enumerate() {
            let backend = http.backend.clone();
            let read = tokio::spawn(async move { backend.permissions_snapshot().await });
            http.accept().await.reply(200, body).await;
            out.try_send(Result::PermissionRead(
                read.await.unwrap(),
                ui.permissions_lane.generation,
            ))
            .unwrap();
            ui.poll();
            if index == 0 {
                ui.reasons.get_mut("p128").unwrap().insert("unfinished");
            } else if index == 1 {
                assert_eq!(ui.permissions.len(), 128);
                assert!(ui.can_reply_permission(&ui.permissions[0], "once"));
                assert!(ui.can_reply_permission(&ui.permissions[127], "reject"));
                assert!(!ui.pending_known);
                assert_eq!(ui.own_permissions_rev, 0);
                assert!(requests.is_empty());
            }
        }
        assert_eq!(ui.reasons["p128"].text, "unfinished");
        assert!(ui.pending_known);
        assert_ne!(ui.own_permissions_rev, 0);
    });
}

#[test]
fn permission_notice_survives_a_queued_diff_read() {
    let (mut ui, requests, out) = permission_queue();
    let mut first = permission("one", true);
    first.diff = Some(PermissionDiff::Deferred);
    ui.apply_permissions(Some(vec![first]));

    // The detail request still occupies the worker's single slot when the notice arrives.
    ui.notice_request(false, "two".into());
    for _ in 0..3 {
        let Ok(job) = requests.try_recv() else { break };
        let detail = with_diff("one", "-old\n+new\n");
        let result = match job {
            PendingJob::PermissionDetail(_, id, generation) => {
                Result::PermissionDetail(id, generation, Some(detail))
            }
            PendingJob::Read(generation) => {
                Result::Permissions(Some(vec![detail, permission("two", true)]), generation)
            }
            _ => panic!("unexpected permission mutation"),
        };
        out.try_send(result).unwrap();
        ui.poll();
    }
    assert!(ui.permissions.iter().any(|request| request.id == "two"));
}

#[test]
fn late_project_scan_cannot_undo_newer_permission_owner_recovery() {
    let (mut ui, requests, out) = permission_queue();
    let (forms, scans) = bounded(1);
    ui.handle.forms = forms;
    let external = |id| Permission {
        session_id: "other".into(),
        ..permission(id, true)
    };
    let old = FormsSnapshot {
        external_permissions_known: true,
        external_permissions_complete: true,
        external_permissions: vec![external("old")],
        ..FormsSnapshot::complete(vec![])
    };
    ui.apply_forms_with_authority(Some(old.clone()), None, false);
    assert!(ui.reply_permission("old".into(), "once"));
    let PendingJob::Act(_, generation) = requests.try_recv().unwrap() else {
        panic!("expected permission reply");
    };
    out.try_send(Result::ActPermission(
        false,
        Some(("old".into(), "other".into(), None)),
        Some(vec![]),
        generation,
    ))
    .unwrap();
    ui.poll();
    let PendingJob::Read(scan) = scans.try_recv().unwrap() else {
        panic!("expected project scan");
    };
    let mut tx = rune::Tx::default();
    ui.poll_recovery_reads(0.0, &mut tx);
    ui.poll_recovery_reads(1.1, &mut tx);
    let PendingJob::ReadSession(owner, retry) = requests.try_recv().unwrap() else {
        panic!("expected targeted recovery");
    };
    out.try_send(Result::ExternalSessionPermissions(
        owner,
        Some(vec![]),
        Some(vec![external("new")]),
        retry,
    ))
    .unwrap();
    ui.poll();
    ui.reasons.get_mut("new").unwrap().insert("unfinished");
    out.try_send(Result::GlobalForms(old, scan)).unwrap();
    ui.poll();
    assert_eq!(ui.ids(), ["new"]);
    assert_eq!(ui.reasons["new"].text, "unfinished");
}

#[test]
fn passive_queue_reads_and_failures_keep_a_known_request_rejectable() {
    let patch = "-old\n+new\n".repeat(1_100);
    for reading in [true, false] {
        let (mutations, dispatched) = bounded(1);
        let (mut rt, replies, _) = runtime_with_channels(
            |ui| {
                ui.handle.permission_mutations = Some(mutations);
                ui.apply_permissions(Some(vec![with_diff("one", &patch)]));
                if !reading {
                    ui.apply_permissions(None);
                }
            },
            view_en,
        );
        if reading {
            rt.update(|s, _| {
                let ui = s.agent.as_mut().unwrap();
                for _ in 0..replies.capacity().unwrap() {
                    ui.handle
                        .permissions
                        .try_send(PendingJob::Read(0))
                        .ok()
                        .unwrap();
                }
                ui.permissions_lane.reading = true;
            });
        }
        click(&mut rt, "allow_once");
        assert!(dispatched.try_recv().is_err());
        click(&mut rt, "reject");
        assert!(matches!(
            dispatched.try_recv(),
            Ok(PendingJob::Act(Action::Permission(id, decision, _, None, _), _))
                if id == "one" && decision == "reject"
        ));
    }
}

#[test]
fn patch_with_nul_can_be_reviewed_by_paging_without_a_truncated_copy() {
    let patch = format!("-old\0still here\n{}", "+new\n".repeat(2_000));
    let (mut rt, replies, _) = runtime_with_channels(
        |ui| ui.apply_permissions(Some(vec![with_diff("one", &patch)])),
        view_en,
    );
    assert!(rt.find("permission-diff-copy").is_none());
    let review_required = crate::strings::with_locale("en", || {
        crate::strings::t("toolCall.permission.diff.reviewRequired")
    });
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains(review_required),
        "paged NUL patch must still show reviewRequired notice when copy is unavailable"
    );
    click(&mut rt, "allow_once");
    assert!(replies.try_recv().is_err());
    click(&mut rt, "permission-diff-next");
    click(&mut rt, "allow_once");
    assert!(matches!(
        replies.try_recv(),
        Ok(PendingJob::Act(Action::Permission(id, decision, _, Some(_), _), _))
            if id == "one" && decision == "once"
    ));
}

#[test]
fn copy_completed_after_replacement_cannot_review_the_new_patch() {
    let patch = "-old\n+new\n".repeat(1_100);
    let replacement = format!("{patch}+changed\n");
    let (mut rt, replies, _) = runtime_with_channels(
        |ui| ui.apply_permissions(Some(vec![with_diff("one", &patch)])),
        view_en,
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    click(&mut rt, "permission-diff-copy");
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        assert!(!ui.can_reply_permission(&ui.permissions[0], "once"));
        ui.apply_permissions(Some(vec![with_diff("one", &replacement)]));
    });
    rt.frame(0.02);
    rt.frame(0.02);
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some(patch.as_str()),
        "the old copy completed successfully"
    );
    click(&mut rt, "allow_once");
    assert!(replies.try_recv().is_err());
}

#[test]
fn approval_does_not_require_review_without_a_patch_or_at_the_utf16_limit() {
    let at_limit = with_diff("one", &"𐐷".repeat(5_000));
    for permission in [permission("one", true), at_limit] {
        let (mut rt, replies, _) =
            runtime_with_channels(|ui| ui.apply_permissions(Some(vec![permission])), view_en);
        click(&mut rt, "allow_once");
        assert!(matches!(
            replies.try_recv(),
            Ok(PendingJob::Act(Action::Permission(id, decision, _, _, _), _))
                if id == "one" && decision == "once"
        ));
    }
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
        Ok(PendingJob::Act(Action::Permission(id, decision, _, None, _), _))
            if id == "perm-nosave" && decision == "once"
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
        super::view::any_agent_composing(&rt.state),
        "open model picker with IME preedit must report agent composing"
    );

    rt.update(|s, _| s.agent.as_mut().unwrap().picker = false);
    assert!(rt.state.agent.as_ref().unwrap().search.is_composing());
    assert!(
        !super::view::any_agent_composing(&rt.state),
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
            super::focus::focused_control_key(&rt.state, Some(key)),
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
