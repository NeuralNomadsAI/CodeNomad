use super::*;
use crate::shell::command_palette;

#[test]
fn untouched_temporary_tab_discards_silently_without_second_delete_and_opens_dialog_on_refusal() {
    let server = MockServer::start(vec![
        // 1. Untouched close -> quiet discard succeeds (NO DELETE after!)
        MockReply {
            status: "204 No Content",
            body: String::new(),
        },
        // 2. Untouched close -> server refuses temporary_not_empty -> restore & open choice dialog
        MockReply {
            status: "409 Conflict",
            body: r#"{"error":"temporary_not_empty"}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);
    rt.update(workspace::new_tab);
    open_fixture_tab(&mut rt, "ws-temp-a", "/tmp/cn-a", true, vec![]);
    let temp_a_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();

    // Close untouched temp A -> yields immediately to ws-base, then finishes discard without DELETE
    rt.update(|s, tx| strings::with_locale("en", || workspace::close(s, &temp_a_key, tx)));
    assert_eq!(
        workspace::active_workspace(&rt.state).unwrap().1.folder,
        "/repo/base",
        "discard must yield active tab to neighbour before server reply"
    );
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 1);
    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].0, "POST /api/workspaces/ws-temp-a/discard HTTP/1.1");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&reqs[0].1).unwrap(),
        json!({"onlyIfEmpty": true})
    );

    // Second untouched tab -> server refuses temporary_not_empty -> tab restored & dialog opened (no error!)
    rt.update(workspace::new_tab);
    open_fixture_tab(&mut rt, "ws-temp-b", "/tmp/cn-b", true, vec![]);
    let temp_b_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();

    rt.update(|s, tx| strings::with_locale("en", || workspace::close(s, &temp_b_key, tx)));
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        temp_b_key,
        "refused quiet discard must restore tab in place"
    );
    assert!(
        is_open(&rt.state),
        "refused quiet discard must open Keep/Discard/Cancel dialog"
    );
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(theme::CANCEL),
        "choice dialog must focus Cancel initially"
    );
    // Pressing Enter while Cancel is focused cancels without discarding!
    send_key(&mut rt, Key::Enter, Mods::default());
    assert!(!is_open(&rt.state));
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);
}

#[test]
fn non_empty_dialog_handles_keep_discard_refusal_and_standalone_palette_keep() {
    let server = MockServer::start(vec![
        // 1. Standalone Keep from command palette
        MockReply {
            status: "204 No Content",
            body: String::new(),
        },
        // 2. Dialog Discard refused with temporary_running -> restored in place with error
        MockReply {
            status: "409 Conflict",
            body: r#"{"error":"temporary_running"}"#.into(),
        },
        // 3. Dialog Keep -> succeeds, then ordinary release DELETE /api/workspaces/:id
        MockReply {
            status: "204 No Content",
            body: String::new(),
        },
        MockReply {
            status: "204 No Content",
            body: String::new(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);

    // Open temporary tab 1 with a conversation -> keep-temporary-instance appears in command palette
    rt.update(workspace::new_tab);
    open_fixture_tab(
        &mut rt,
        "ws-temp-keep-open",
        "/tmp/cn-keep-open",
        true,
        vec![Session {
            id: "s-1".into(),
            title: "Work".into(),
        }],
    );
    assert!(can_keep_active(&rt.state));
    assert_eq!(
        strings::with_locale("en", || command_palette::item_disabled(
            &rt.state,
            "keep-temporary-instance"
        )),
        Some(false)
    );
    rt.update(|s, tx| {
        assert!(strings::with_locale("en", || keep_active(s, tx)));
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert!(
        !workspace::active_workspace(&rt.state).unwrap().1.temporary,
        "standalone keep must clear temporary flag while keeping tab open"
    );
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);

    // Open temporary tab 2 with a conversation -> close opens dialog
    rt.update(workspace::new_tab);
    open_fixture_tab(
        &mut rt,
        "ws-temp-dialog",
        "/tmp/cn-dialog",
        true,
        vec![Session {
            id: "s-2".into(),
            title: "Active".into(),
        }],
    );
    let dialog_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| strings::with_locale("en", || workspace::close(s, &dialog_key, tx)));
    settle(&mut rt);
    assert!(is_open(&rt.state));
    assert_eq!(focused_key(&rt).as_deref(), Some(theme::CANCEL));

    // Click Discard -> yields to neighbour, then temporary_running restores tab in place
    tap(&mut rt, theme::DISCARD);
    assert_ne!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        dialog_key,
        "explicit discard must yield active tab before awaiting server"
    );
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        dialog_key,
        "temporary_running refusal must restore tab in place"
    );
    assert!(workspace::active_workspace(&rt.state).unwrap().1.temporary);

    // Close again and choose Keep -> keeps folder on server and closes tab ordinarily
    rt.update(|s, tx| strings::with_locale("en", || workspace::close(s, &dialog_key, tx)));
    settle(&mut rt);
    assert!(is_open(&rt.state));
    tap(&mut rt, theme::KEEP);
    wait_until(&mut rt, |s| {
        !s.temporary.in_flight()
            && server
                .requests()
                .iter()
                .any(|(req, _)| req == "DELETE /api/workspaces/ws-temp-dialog HTTP/1.1")
    });
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);
}

#[test]
fn projects_active_quiet_refusal_preserves_neighbour_modal() {
    let server = MockServer::start(vec![MockReply {
        status: "409 Conflict",
        body: r#"{"error":"temporary_not_empty"}"#.into(),
    }]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);
    rt.update(workspace::new_tab);
    open_fixture_tab(&mut rt, "ws-temp", "/tmp/quiet", true, vec![]);
    let key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        workspace::close(s, &key, tx);
        assert!(s.temporary.discarding.is_some());
        command_palette::open(s, tx);
        assert!(command_palette::is_open(s));
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert!(command_palette::is_open(&rt.state));
    assert!(!close_dialog_open(&rt.state));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-0");
    assert!(workspace::has_tab_key(&rt.state, &key));
}

#[test]
fn quiet_discard_busy_neighbour_and_inactive_explicit_refusal_focus() {
    let server = MockServer::start(vec![
        // 1. Quiet discard refusal while active neighbour is busy
        MockReply {
            status: "409 Conflict",
            body: r#"{"error":"temporary_not_empty"}"#.into(),
        },
        // 2a. Explicit discard refusal on an inactive tab while active neighbour is idle (no focus taken)
        MockReply {
            status: "500 Internal Server Error",
            body: r#"{"message":"disk busy"}"#.into(),
        },
        // 2b. Explicit discard refusal on an inactive tab while active neighbour is idle (user focused neighbour)
        MockReply {
            status: "500 Internal Server Error",
            body: r#"{"message":"disk busy"}"#.into(),
        },
        // 3. Explicit discard refusal on an inactive tab while active neighbour is busy
        MockReply {
            status: "500 Internal Server Error",
            body: r#"{"message":"disk busy"}"#.into(),
        },
        // 4. Quiet discard refusal while another modal (command palette) is open on an idle neighbour
        MockReply {
            status: "409 Conflict",
            body: r#"{"error":"temporary_not_empty"}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);
    let base_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();

    rt.update(workspace::new_tab);
    open_fixture_tab(&mut rt, "ws-temp-q", "/tmp/cn-quiet-busy", true, vec![]);
    let temp_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    let focused_key = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|el| el.focused)
            .and_then(|el| el.key)
    };

    // 1. Quiet discard fails while active neighbour (ws-base) becomes busy:
    //    must restore tab to the strip, emit error notification, and NOT open the modal.
    assert!(rt.find("notification-bubbles").is_none());
    rt.update(|s, tx| {
        strings::with_locale("en", || workspace::close(s, &temp_key, tx));
        assert!(s.temporary.discarding.is_some());
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = true;
            l.pending_restore_intent = None;
        }
        tx.focus(format!("t-{base_key}"), true);
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        base_key,
        "busy neighbour must remain active on quiet discard refusal"
    );
    assert!(
        !is_open(&rt.state),
        "quiet discard refusal must not open the close modal over a busy neighbour"
    );
    assert_ne!(
        focused_key(&rt).as_deref(),
        Some(theme::CANCEL),
        "quiet discard refusal must not steal focus to modal Cancel over a busy neighbour"
    );
    let expected_title =
        strings::with_locale("en", || strings::t("temporaryInstance.discard.failedTitle"));
    assert!(
        rt.find("notification-bubbles").is_some()
            && rt.elements().into_iter().any(|el| {
                el.text.as_deref() == Some(expected_title)
                    || el
                        .label
                        .as_deref()
                        .is_some_and(|l| l.contains(expected_title))
            }),
        "quiet discard refusal over a busy neighbour must present a failure notification"
    );
    assert!(
        workspace::temporary_tab_info(&rt.state, &temp_key).is_some(),
        "stashed temporary tab must be restored into the tab strip"
    );

    // 2a. Explicit discard refusal on an INACTIVE temporary tab while active neighbour is idle
    //     and focus is empty after modal dismissal (the originating inactive tab was stashed):
    //     focus returns to the originating tab control.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = false;
        }
        tx.focus(format!("t-{temp_key}"), true);
    });
    settle(&mut rt);
    rt.update(|s, tx| {
        strings::with_locale("en", || {
            assert!(open_dialog(s, &temp_key, Some(format!("t-{temp_key}")), tx));
        });
    });
    settle(&mut rt);
    assert_eq!(focused_key(&rt).as_deref(), Some(theme::CANCEL));
    rt.update(|s, tx| {
        strings::with_locale("en", || choose_discard(s, tx));
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), base_key);
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(format!("t-{temp_key}").as_str()),
        "explicit refusal on an inactive tab must return focus when active neighbour is idle and nothing took focus"
    );

    // 2b. Explicit discard refusal on an INACTIVE temporary tab while active neighbour is idle,
    //     but the user actively moved focus onto the neighbour in flight: never steal focus.
    rt.update(|s, tx| {
        strings::with_locale("en", || {
            assert!(open_dialog(s, &temp_key, Some(format!("t-{temp_key}")), tx));
        });
    });
    settle(&mut rt);
    rt.update(|s, tx| {
        strings::with_locale("en", || choose_discard(s, tx));
        tx.focus(format!("t-{base_key}"), true);
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), base_key);
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(format!("t-{base_key}").as_str()),
        "async refusal must never steal focus taken by the user in the meantime"
    );

    // 3. Explicit discard refusal on an INACTIVE temporary tab while active neighbour is busy:
    //    focus must stay on the busy neighbour instead of being stolen back to the inactive tab.
    rt.update(|s, tx| {
        tx.focus(format!("t-{base_key}"), true);
        strings::with_locale("en", || {
            let _ = open_dialog(s, &temp_key, Some(format!("t-{temp_key}")), tx);
            choose_discard(s, tx);
        });
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = true;
            l.pending_restore_intent = None;
        }
        tx.focus(format!("t-{base_key}"), true);
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), base_key);
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(format!("t-{base_key}").as_str()),
        "explicit refusal on an inactive tab must not steal focus from a busy neighbour"
    );

    // 4. Quiet discard refusal while another modal (command palette) is open on an IDLE neighbour:
    //    must restore the tab, keep the other modal open, NOT open the temporary close modal,
    //    and emit a failure notification.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = false;
        }
        strings::with_locale("en", || {
            workspace::close(s, &temp_key, tx);
            assert!(s.temporary.discarding.is_some());
            command_palette::open(s, tx);
            assert!(command_palette::is_open(s));
        });
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        command_palette::is_open(&rt.state),
        "other open modal must remain undisturbed on quiet discard refusal"
    );
    assert!(
        !is_open(&rt.state),
        "quiet discard refusal must not stack the temporary close modal over another open modal"
    );
    assert!(
        workspace::temporary_tab_info(&rt.state, &temp_key).is_some(),
        "stashed temporary tab must still be restored into the strip"
    );
    assert!(
        rt.find("notification-bubbles").is_some(),
        "quiet discard refusal suppressed by another open modal must present a failure notification"
    );
}

#[test]
fn finish_discarded_cleans_up_session_snapshots_and_recall() {
    let server = MockServer::start(vec![
        MockReply {
            status: "200 OK",
            body: r#"{"ok":true}"#.into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"ok":true}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-temp-cleanup", "/tmp/cn-cleanup", true, vec![]);
    let first_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        workspace::new_tab(s, tx);
    });
    open_fixture_tab(&mut rt, "ws-temp-cleanup", "/tmp/cn-cleanup", true, vec![]);
    let second_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    assert_ne!(first_key, second_key);
    let row: crate::history::Row = crate::history::decode_message(&json!({
        "id": "m-1",
        "type": "assistant",
        "time": { "completed": 1 },
        "content": [{ "type": "text", "text": "hello cached snapshot" }]
    }))
    .unwrap()
    .into();
    rt.update(|s, _| {
        let mut draft = crate::composer::draft::Draft::default();
        draft.attach(crate::composer::draft::Attachment::Pasted {
            id: 1,
            text: std::sync::Arc::from("pasted recall payload"),
        });
        s.prompt_history
            .fixture_push_with_draft(&first_key, "ses-1", String::new(), draft);
        s.session_snapshots
            .fixture_save_warm("ws-temp-cleanup", "ses-1", &[row]);
    });
    assert!(rt.state.session_snapshots.retained_bytes() > 0);
    assert!(rt.state.prompt_history.retained_bytes() > 0);

    // Discarding the first tab forgets its recall entry while keeping snapshots for its sibling.
    rt.update(|s, tx| {
        strings::with_locale("en", || workspace::close(s, &first_key, tx));
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.prompt_history.retained_bytes(),
        0,
        "finish_discarded must forget composer recall entries for the discarded tab"
    );
    assert!(
        rt.state.session_snapshots.retained_bytes() > 0,
        "finish_discarded must keep session snapshots while a sibling tab still references the workspace"
    );

    // Discarding the last tab for that workspace removes its cached session snapshots.
    rt.update(|s, tx| {
        strings::with_locale("en", || workspace::close(s, &second_key, tx));
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.session_snapshots.retained_bytes(),
        0,
        "finish_discarded must remove cached session snapshots once the last tab for the workspace closes"
    );
}
