use super::super::super::{State, Tab};
use super::super::hints::entry_knows_root;
use super::super::{
    MAX_RETRY_REMAINING_SECS, MAX_TRACKED_SESSIONS, SessionRowStatus, Tracker,
    retry_seconds_and_wake,
};
use crate::workspace::{self, Snapshot, Workspace};
use serde_json::json;

#[test]
fn subagent_idle_marker_respects_keep_unseen_preference_and_timeout() {
    let mut tracker = Tracker::default();
    // Starting idle never shows an indicator.
    tracker.observe_idle("ses_root", Some(None), 1.0);
    assert!(!tracker.tab_idle_visible(1.0, true));

    // Subagent finishes work at t = 10.0s.
    tracker.observe_working("ses_child", Some(Some("ses_root")), 9.0, true);
    tracker.observe_idle("ses_child", Some(Some("ses_root")), 10.0);

    // With keepUnseenSubagentIdleStatus = true, marker persists past 5s without wake timer.
    assert_eq!(tracker.idle_presentation(12.0, true), (true, None));
    assert_eq!(tracker.idle_presentation(30.0, true), (true, None));

    // Viewing the parent keeps the unseen subagent marker when keep = true.
    tracker.mark_viewed("ses_root", true, true);
    assert_eq!(tracker.idle_presentation(30.0, true), (true, None));

    // With keepUnseenSubagentIdleStatus = false, marker ages out at t + 5.0s and arms wake_at.
    assert_eq!(tracker.idle_presentation(12.0, false), (true, Some(15.0)));
    assert_eq!(tracker.idle_presentation(15.0, false), (false, None));

    // Viewing the parent clears descendant subagents when keep = false.
    tracker.observe_working("ses_child", Some(Some("ses_root")), 19.0, false);
    tracker.observe_idle("ses_child", Some(Some("ses_root")), 20.0);
    tracker.observe_working("ses_grand", Some(Some("ses_child")), 19.0, false);
    tracker.observe_idle("ses_grand", Some(Some("ses_child")), 20.0);
    tracker.mark_viewed("ses_root", false, true);
    assert_eq!(tracker.idle_presentation(21.0, false), (false, None));

    // Viewing the subagent itself clears its marker even when keep = true.
    tracker.observe_working("ses_child", Some(Some("ses_root")), 24.0, true);
    tracker.observe_idle("ses_child", Some(Some("ses_root")), 25.0);
    tracker.mark_viewed("ses_child", true, false);
    assert_eq!(tracker.idle_presentation(26.0, true), (false, None));
}

#[test]
fn shell_restore_idle_rows_wake_at_first_expiry_even_with_idle_root() {
    let mut tracker = Tracker::default();
    for (id, at) in [("ses_first", 10.0), ("ses_second", 12.0)] {
        tracker.observe_working(id, Some(Some("ses_root")), at - 1.0, false);
        tracker.observe_idle(id, Some(Some("ses_root")), at);
    }
    assert_eq!(tracker.idle_presentation(13.0, false), (true, Some(15.0)));
    tracker.observe_working("ses_root", Some(None), 12.0, false);
    tracker.observe_idle("ses_root", Some(None), 13.0);
    assert_eq!(tracker.idle_presentation(13.0, false), (true, Some(15.0)));
    assert_eq!(tracker.idle_presentation(15.0, false), (true, Some(17.0)));
    assert_eq!(tracker.idle_presentation(17.0, false), (true, None));
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn review_window_idle_follows_attested_server_across_profiles() {
    use crate::files::test_http::{Http, wait};
    use codenomad_client::settings::servers::{RemoteServerProfile, admit_profile};

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut state = crate::init();
        state.show_chat();
        let mut ui = workspace::Ui::new();
        ui.entries.clear();
        for (id, server) in [("studio", "a"), ("alias", "a"), ("other", "b")] {
            let profile: RemoteServerProfile = serde_json::from_value(json!({
                "id":id, "name":id, "baseUrl":format!("https://{id}.test")
            }))
            .unwrap();
            let host = http.backend.clone();
            let admit = tokio::spawn(async move { admit_profile(&host, &profile).await });
            let body = json!({"apiContract":1,"serverId":server}).to_string();
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nX-CodeNomad-Backend-Authority: {}\r\nConnection: close\r\n\r\n",
                body.len(),
                "a".repeat(43)
            );
            http.accept().await.send(&headers, body.as_bytes()).await;
            let mut binding = wait(admit).await.unwrap().unwrap();
            assert_eq!(binding.client.server_identity(), Some(server));
            binding.workspace = format!("ws_{id}");
            binding.session = "ses_shared".into();
            let saved = Workspace {
                backend_id: Some(id.into()),
                server_id: Some(server.into()),
                folder: "/repo".into(),
                project_name: None,
                temporary: false,
                occurrence: 0,
                workspace_id: Some(binding.workspace.clone()),
                active_session_id: Some(binding.session.clone()),
                drafts: Default::default(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            };
            let mut entry = super::super::super::entry(id.into(), Tab::Workspace(saved));
            entry.binding = Some(binding);
            entry
                .idle_markers
                .observe_working("ses_shared", Some(None), 1.0, true);
            entry
                .idle_markers
                .observe_idle("ses_shared", Some(None), 2.0);
            assert!(entry.idle_markers.tab_idle_visible(2.0, true));
            ui.entries.push(entry);
        }

        let alias = ui.entries[1].binding.take();
        super::super::poll(&mut state, &mut ui, 2.5, &mut rune::Tx::default());
        assert!(
            ui.entries[1].idle_markers.tab_idle_visible(2.5, true),
            "a saved identity alone cannot acknowledge another profile"
        );
        ui.entries[1].binding = alias;
        super::super::poll(&mut state, &mut ui, 3.0, &mut rune::Tx::default());
        let idle = |index: usize| ui.entries[index].idle_markers.tab_idle_visible(3.0, true);
        assert!(!idle(0), "the focused tab has seen the conversation");
        assert!(
            idle(2),
            "another server owns its own copy of the session ID"
        );
        assert!(!idle(1), "the second profile reaches the same server");
    });
}

#[test]
fn resuming_work_clears_idle_marker_until_next_completion() {
    let mut tracker = Tracker::default();
    tracker.observe_working("ses_child", Some(Some("ses_root")), 0.5, true);
    tracker.observe_idle("ses_child", Some(Some("ses_root")), 1.0);
    assert!(tracker.tab_idle_visible(2.0, true));

    tracker.observe_working("ses_child", Some(Some("ses_root")), 2.5, true);
    assert!(!tracker.tab_idle_visible(3.0, true));
}

#[test]
fn subagent_in_sessions_list_only_is_not_misclassified_as_root() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let ui = workspace::Ui::new();
    if let Some(l) = state.screen.launcher_mut() {
        l.sessions.push(crate::catalog::Session {
            id: "ses_child_opened".into(),
            title: "Child".into(),
        });
        l.listed_sessions.insert("ses_listed_root".into());
    }
    assert!(!entry_knows_root(
        &ui.entries[0],
        true,
        &state,
        "ses_child_opened"
    ));
    assert!(entry_knows_root(
        &ui.entries[0],
        true,
        &state,
        "ses_listed_root"
    ));
}

#[test]
fn tracker_enforces_max_tracked_sessions_cap() {
    let mut tracker = Tracker::default();
    for i in 0..(MAX_TRACKED_SESSIONS + 20) {
        let id = format!("ses_idle_{i}");
        tracker.observe_working(&id, Some(Some("ses_root")), i as f64, false);
        tracker.observe_idle(&id, Some(Some("ses_root")), i as f64 + 1.0);
    }
    assert!(tracker.sessions.len() <= MAX_TRACKED_SESSIONS);

    let mut busy_tracker = Tracker::default();
    for i in 0..(MAX_TRACKED_SESSIONS + 10) {
        busy_tracker.observe_working(&format!("ses_busy_{i}"), Some(None), 1.0, true);
    }
    assert_eq!(busy_tracker.sessions.len(), MAX_TRACKED_SESSIONS);
}

#[test]
fn project_tab_displays_idle_status_for_subagent_and_expires_after_five_seconds_when_disabled() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let mut ui = workspace::Ui::new();
    ui.fixture_hydrate(Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(Workspace {
            backend_id: None,
            server_id: None,
            folder: "/repo".into(),
            project_name: None,
            temporary: false,
            occurrence: 0,
            workspace_id: Some("ws1".into()),
            active_session_id: Some("ses_root".into()),
            drafts: Default::default(),
            attachment_drafts: Default::default(),
            attachment_parts: Default::default(),
            view: Default::default(),
        })],
        active: Some(0),
    });
    ui.fixture_ready();
    ui.entries[0]
        .idle_markers
        .observe_working("ses_child", Some(Some("ses_root")), 9.0, true);
    ui.entries[0]
        .idle_markers
        .observe_idle("ses_child", Some(Some("ses_root")), 10.0);
    state.workspace = Some(ui);
    state.show_chat();
    crate::settings::fixture_config_doc(
        &mut state,
        json!({"settings": {"keepUnseenSubagentIdleStatus": true}}),
    );

    let mut rt = rune::Runtime::new(
        state,
        |s, cx| crate::shell::tab_strip::strip(s, cx.touch_controls(), false),
        (800.0, 80.0),
        rune::Env::new(false, 1.0),
    );
    rt.poll = Some(workspace::poll);
    crate::strings::with_locale("en", || {
        rt.frame(12.0);
        let idle_label = crate::strings::t("instanceTab.status.idle");
        let working_label = crate::strings::t("instanceTab.status.working");
        let has_label = |rt: &rune::Runtime<State>, label: &str| {
            rt.elements()
                .iter()
                .any(|el| el.description.as_deref().is_some_and(|d| d.contains(label)))
        };
        assert!(
            has_label(&rt, idle_label),
            "kept subagent idle marker must remain visible on the project tab while viewing parent"
        );

        // While another subagent in the same tab is actively working, Working takes priority over Idle.
        rt.update(|s, _tx| {
            s.workspace.as_mut().unwrap().entries[0]
                .idle_markers
                .observe_working("ses_child_2", Some(Some("ses_root")), 12.1, true);
        });
        rt.frame(0.1);
        assert!(has_label(&rt, working_label));
        assert!(!has_label(&rt, idle_label));
        rt.update(|s, _tx| {
            s.workspace.as_mut().unwrap().entries[0]
                .idle_markers
                .remove("ses_child_2");
        });

        // Toggle off keepUnseenSubagentIdleStatus while unfocused: tab keeps Idle until 15.0s, arms wake_at(15.0).
        rt.update(|s, _tx| {
            crate::shell::notifications::set_focus_for_test(s, false);
            crate::settings::fixture_config_doc(
                s,
                json!({"settings": {"keepUnseenSubagentIdleStatus": false}}),
            );
        });
        rt.frame(0.4); // clock = 12.5
        assert!(has_label(&rt, idle_label));
        let due = rt
            .wake_deadline()
            .expect("expiring subagent idle marker must arm tx.wake_at");
        assert!(
            (due - 15.0).abs() < 1e-6,
            "expected wake at 15.0, got {due}"
        );

        rt.frame(2.6); // clock = 15.1 > 15.0
        assert!(
            !has_label(&rt, idle_label),
            "subagent idle marker must expire after 5 seconds when keepUnseenSubagentIdleStatus is false"
        );
    });
}

#[test]
fn reset_workspace_clears_working_markers_and_moved_removes_stale_marker() {
    let mut tracker = Tracker::default();
    tracker.observe_working("ses_busy", None, 1.0, true);
    assert!(tracker.any_working());
    assert!(!tracker.pending_parents.is_empty());

    tracker.reset_working_on_reconnect();
    assert!(!tracker.any_working());
    assert!(tracker.pending_parents.is_empty());

    tracker.observe_working("ses_moved", Some(Some("ses_root")), 2.0, true);
    tracker.observe_idle("ses_moved", Some(Some("ses_root")), 3.0);
    assert!(tracker.tab_idle_visible(4.0, true));
    tracker.remove("ses_moved");
    assert!(!tracker.tab_idle_visible(4.0, true));
}

#[test]
fn inactive_sessions_track_pending_permissions_forms_and_reconcile_with_agent() {
    let mut tracker = Tracker::default();
    tracker.observe_permission_asked("ses_other", "perm-1".into(), None, 1.0, true);
    assert_eq!(
        tracker.row_status("ses_other", 1.5, true),
        Some(SessionRowStatus::NeedsPermission)
    );
    assert!(tracker.any_needs_input());

    tracker.observe_form_created("ses_other", "form-1".into(), None, 1.5, true);
    assert_eq!(
        tracker.row_status("ses_other", 2.0, true),
        Some(SessionRowStatus::NeedsPermission),
        "permission takes priority over question when both are pending"
    );

    tracker.observe_permission_replied("ses_other", "perm-1");
    assert_eq!(
        tracker.row_status("ses_other", 2.5, true),
        Some(SessionRowStatus::NeedsInput)
    );

    tracker.observe_form_resolved("ses_other", "form-1");
    assert_eq!(tracker.row_status("ses_other", 3.0, true), None);
    assert!(!tracker.any_needs_input());

    // Before a complete workspace scan settles (rev == 0), reconciling is additive only:
    // SSE-observed hints on inactive sessions survive without being clobbered.
    let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("ses_active"));
    agent.mark_pending_known();
    agent.permissions.push(crate::agent_api::Permission {
        id: "perm-ext".into(),
        session_id: "ses_bg_perm".into(),
        action: "bash".into(),
        resources: vec![],
        message: String::new(),
        diff: None,
        tool: None,
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    agent.forms.push(crate::agent_api::Form {
        id: "form-ext".into(),
        owner: crate::agent_api::FormOwner::OtherSession("ses_bg_form".into()),
        title: "Question".into(),
        fields: vec![],
        tool: None,
        kind: None,
        infer_websearch: false,
    });

    tracker.observe_permission_asked("ses_sse_live", "perm-live".into(), None, 3.0, true);
    assert!(tracker.reconcile_agent_pending(&agent, 4.0, true));
    assert_eq!(
        tracker.row_status("ses_bg_perm", 4.0, true),
        Some(SessionRowStatus::NeedsPermission)
    );
    assert_eq!(
        tracker.row_status("ses_bg_form", 4.0, true),
        Some(SessionRowStatus::NeedsInput)
    );
    assert_eq!(
        tracker.row_status("ses_sse_live", 4.0, true),
        Some(SessionRowStatus::NeedsPermission),
        "incomplete or in-flight scan must not wipe real-time SSE hints"
    );

    // Once a brand-new complete workspace scan arrives, stale hints are pruned,
    // and subsequent SSE hints arriving after that revision survive until the next scan.
    agent.external_permissions_complete_rev = 1;
    agent.forms_complete_rev = 1;
    assert!(tracker.reconcile_agent_pending(&agent, 4.5, true));
    assert_eq!(
        tracker.row_status("ses_sse_live", 4.5, true),
        None,
        "new complete scan must prune stale pending hints"
    );
    tracker.observe_permission_asked("ses_sse_after", "perm-after".into(), None, 5.0, true);
    assert!(!tracker.reconcile_agent_pending(&agent, 5.1, true));
    assert_eq!(
        tracker.row_status("ses_sse_after", 5.1, true),
        Some(SessionRowStatus::NeedsPermission),
        "subsequent frames on the same scan revision must preserve new SSE hints"
    );

    // Session-scoped own_permissions_rev / own_forms_rev prune own_session independently
    // even when workspace-wide complete scans have not advanced.
    tracker.observe_permission_asked("ses_active", "perm-own-stale".into(), None, 5.2, true);
    tracker.observe_form_created("ses_active", "form-own-stale".into(), None, 5.2, true);
    agent.own_permissions_rev = 1;
    agent.own_forms_rev = 1;
    assert!(tracker.reconcile_agent_pending(&agent, 5.3, true));
    assert_eq!(
        tracker.row_status("ses_active", 5.3, true),
        None,
        "session-scoped HTTP snapshot must clear stale active-session pending markers"
    );
    assert_eq!(
        tracker.row_status("ses_sse_after", 5.3, true),
        Some(SessionRowStatus::NeedsPermission),
        "session-scoped pruning must leave inactive-session SSE hints intact"
    );

    // Replacing agent::Ui for the same session (e.g. reauthenticate) must reset revision
    // tracking so a fresh rev == 1 snapshot still prunes stale markers.
    tracker.observe_permission_asked("ses_active", "perm-post-reauth".into(), None, 5.4, true);
    let mut reauth_agent =
        crate::agent::Ui::new(crate::agent::Handle::test_for_session("ses_active"));
    reauth_agent.own_permissions_rev = 1;
    assert!(tracker.reconcile_agent_pending(&reauth_agent, 5.5, true));
    assert_eq!(
        tracker.row_status("ses_active", 5.5, true),
        None,
        "fresh agent::Ui instance for the same session must not collide on rev == 1"
    );

    // Extreme retry timestamps must clamp cleanly without spinning on sub-millisecond wakes.
    let (clamped_secs, clamped_wake) = retry_seconds_and_wake(f64::MAX, 10.0);
    assert!(clamped_secs <= MAX_RETRY_REMAINING_SECS as u64);
    assert!(clamped_wake.is_some_and(|w| w >= 10.05));
}

#[test]
fn active_streaming_session_preserves_retrying_and_wake_lock_ignores_external_interruptions() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    state.phase = crate::Phase::Streaming;
    let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("ses_root"));
    agent.online = true;
    agent.running = true;
    agent.permissions.push(crate::agent_api::Permission {
        id: "perm-other".into(),
        session_id: "ses_other".into(),
        action: "bash".into(),
        resources: vec![],
        message: String::new(),
        diff: None,
        tool: None,
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    assert!(
        crate::workspace::cache::has_wake_lock_eligible_work(&state.phase, Some(&agent)),
        "external session permission must not release wake lock while active session streams"
    );
    state.agent = Some(agent);

    let mut ui = workspace::Ui::new();
    ui.fixture_hydrate(Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(Workspace {
            backend_id: None,
            server_id: None,
            folder: "/repo".into(),
            project_name: None,
            temporary: false,
            occurrence: 0,
            workspace_id: Some("ws1".into()),
            active_session_id: Some("ses_root".into()),
            drafts: Default::default(),
            attachment_drafts: Default::default(),
            attachment_parts: Default::default(),
            view: Default::default(),
        })],
        active: Some(0),
    });
    ui.fixture_ready();
    ui.entries[0].idle_markers.observe_retrying(
        "ses_root",
        20.0,
        2,
        Default::default(),
        Some(None),
        10.0,
        true,
    );
    state.workspace = Some(ui);
    state.show_chat();

    let mut rt = rune::Runtime::new(
        state,
        |s, cx| crate::shell::tab_strip::strip(s, cx.touch_controls(), false),
        (800.0, 80.0),
        rune::Env::new(false, 1.0),
    );
    rt.poll = Some(workspace::poll);
    rt.frame(10.5);

    let status = crate::workspace::session_badge_state(&rt.state, "ses_root");
    assert!(
        matches!(
            status,
            Some(SessionRowStatus::Retrying {
                seconds,
                attempt: 2,
                ..
            }) if seconds >= 9
        ),
        "observe_bound_tab must preserve active session Retrying status across polls: {status:?}"
    );
}

#[test]
fn older_http_read_cannot_remove_a_new_hint_or_resurrect_a_settled_permission() {
    let mut tracker = Tracker::default();
    let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("ses_active"));
    let observation = codenomad_client::stream::pending_observation;
    agent.external_permissions_complete_rev = observation();
    tracker.observe_permission_asked("ses_other", "perm-live".into(), None, 1.0, true);
    tracker.stamp_pending_hint(false, "ses_other", "perm-live", observation());
    assert!(!tracker.reconcile_agent_pending(&agent, 2.0, true));
    assert_eq!(
        tracker.row_status("ses_other", 2.0, true),
        Some(SessionRowStatus::NeedsPermission)
    );

    agent.external_permissions_complete_rev = observation();
    assert!(tracker.reconcile_agent_pending(&agent, 3.0, true));
    assert_eq!(tracker.row_status("ses_other", 3.0, true), None);

    tracker.observe_permission_replied("ses_other", "perm-settled");
    agent.own_permissions_rev = observation();
    agent.permissions.push(crate::agent_api::Permission {
        id: "perm-settled".into(),
        session_id: "ses_other".into(),
        action: "edit".into(),
        resources: vec![],
        message: String::new(),
        diff: None,
        tool: None,
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    });
    assert!(!tracker.reconcile_agent_pending(&agent, 4.0, true));
    assert_eq!(tracker.row_status("ses_other", 4.0, true), None);
}

#[test]
fn reconnect_retains_the_observed_retry_until_its_deadline() {
    let mut tracker = Tracker::default();
    tracker.observe_retrying("ses_retry", 15.0, 2, Default::default(), None, 10.0, true);
    tracker.reset_working_on_reconnect();
    assert!(matches!(
        tracker.row_status("ses_retry", 12.0, true),
        Some(SessionRowStatus::Retrying {
            seconds: 3,
            attempt: 2,
            ..
        })
    ));
    assert_eq!(tracker.poll_retry_deadlines(14.9).1, Some(15.0));
    assert_eq!(tracker.poll_retry_deadlines(15.0), (true, None));
    assert_eq!(tracker.row_status("ses_retry", 15.0, true), None);
}

#[test]
fn retrying_status_ticks_countdown_via_wake_at_and_clears_on_working_or_idle() {
    let mut tracker = Tracker::default();
    tracker.observe_retrying(
        "ses_retry",
        15.0,
        2,
        codenomad_client::stream::RetryDetails {
            message: "Rate limited".into(),
            quota: true,
            ..Default::default()
        },
        None,
        10.0,
        true,
    );
    let status = tracker.row_status("ses_retry", 10.0, true);
    match status {
        Some(SessionRowStatus::Retrying {
            seconds,
            attempt,
            details,
        }) => {
            assert_eq!(seconds, 5);
            assert_eq!(attempt, 2);
            assert_eq!(details.message, "Rate limited");
            assert!(details.quota);
        }
        other => panic!("expected Retrying status, got {other:?}"),
    }

    let (_, wake) = tracker.poll_retry_deadlines(10.0);
    assert!(
        wake.is_some_and(|d| d > 10.0 && d <= 12.0),
        "retry countdown must arm a wake deadline for the next second boundary: {wake:?}"
    );

    let (changed, wake_after_expiry) = tracker.poll_retry_deadlines(20.0);
    assert!(changed);
    assert!(wake_after_expiry.is_none());
    assert!(matches!(
        tracker.row_status("ses_retry", 20.0, true),
        Some(SessionRowStatus::Retrying { seconds: 0, .. })
    ));

    tracker.observe_working("ses_retry", Some(None), 21.0, true);
    assert_eq!(
        tracker.row_status("ses_retry", 21.0, true),
        Some(SessionRowStatus::Working)
    );
    tracker.observe_idle("ses_retry", Some(None), 22.0);
    assert_eq!(
        tracker.row_status("ses_retry", 22.0, true),
        Some(SessionRowStatus::Idle)
    );
}
