use super::*;

#[test]
fn mutation_cancels_inflight_read_and_defers_passive_refresh_until_settled() {
    crate::platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let mut backend = http.backend.clone();
        backend.workspace = "ws_1".into();
        let (wake_tx, wake_rx) = bounded(16);
        let mut panel = Panel::new(
            backend,
            Some("proj_1".into()),
            Reads::default(),
            Arc::new(move || {
                let _ = wake_tx.try_send(());
            }),
        );
        panel
            .calendars
            .fixture_set_entries(vec![decode_calendar(calendar_json(
                "cal_a", "Original", false, None, None, None,
            ))]);

        // Simulate an in-flight GET started before a mutation.
        let (cancel_read, read_cancelled) = CancelToken::new();
        panel.calendars.active_read = Some((1, cancel_read));
        panel.calendars.owed_refresh = true;
        panel.calendars.serial = 1;

        // Starting a mutation cancels the older GET, clears pre-mutation owed_refresh, and holds
        // the real POST open on the fixture server so no transport error can race completion.
        panel.toggle_calendar_pause("cal_a");
        assert!(read_cancelled.is_cancelled());
        assert!(!panel.calendars.busy_read());
        assert!(!panel.calendars.owed_refresh);
        assert!(panel.calendars.busy_mutation());
        let pause_req = http.accept().await;
        assert!(
            pause_req
                .header
                .starts_with("POST /api/workspaces/ws_1/missions/calendars/cal_a/pause "),
            "unexpected mutation request: {}",
            pause_req.header
        );

        // A stale GET completion from serial 1 cannot overwrite anything while the mutation is active.
        panel
            .calendars
            .out
            .try_send(Completion {
                kind: OpKind::Read,
                serial: 1,
                outcome: Ok(CalendarOutcome::Ok(vec![decode_calendar(calendar_json(
                    "cal_a",
                    "Stale Before Mutation",
                    false,
                    None,
                    None,
                    None,
                ))])),
            })
            .unwrap();

        // A passive refresh arriving while the mutation is in flight does NOT start a concurrent GET.
        panel
            .calendars
            .refresh(&panel.backend, &panel.reads, &panel.wake);
        assert!(!panel.calendars.busy_read());
        assert!(panel.calendars.owed_refresh);
        let (changed, mutated, _) =
            panel
                .calendars
                .poll(true, &panel.backend, &panel.reads, &panel.wake);
        assert!(!changed);
        assert!(!mutated);
        assert_eq!(panel.calendars.entries[0].title, "Original");

        // Mutation settles with the authoritative paused snapshot, then dispatches the deferred GET.
        while wake_rx.try_recv().is_ok() {}
        pause_req
            .reply(
                200,
                json!({
                    "calendars": [calendar_json("cal_a", "Original", true, None, None, None)]
                }),
            )
            .await;
        crate::files::test_http::wait(wake_rx.recv()).await.unwrap();
        let (changed, mutated, _) =
            panel
                .calendars
                .poll(true, &panel.backend, &panel.reads, &panel.wake);
        assert!(changed);
        assert!(mutated);
        assert!(panel.calendars.entries[0].paused);
        assert!(
            panel.calendars.busy_read(),
            "deferred refresh runs after mutation settles"
        );
        let deferred = http.accept().await;
        assert!(
            deferred
                .header
                .starts_with("GET /api/workspaces/ws_1/missions/calendars "),
            "unexpected deferred refresh request: {}",
            deferred.header
        );
        panel.calendars.cancel();
        deferred.disconnected().await;

        // A 404 calendar-missing mutation while hidden does not start a background read.
        panel.calendars.active_mutation = Some((98, None));
        panel
            .calendars
            .out
            .try_send(Completion {
                kind: OpKind::Mutate,
                serial: 98,
                outcome: Ok(CalendarOutcome::Missing),
            })
            .unwrap();
        let (changed, mutated, _) =
            panel
                .calendars
                .poll(false, &panel.backend, &panel.reads, &panel.wake);
        assert!(changed);
        assert!(!mutated);
        assert!(!panel.calendars.busy_read());
        http.quiet().await;

        // A 404 calendar-missing mutation while visible schedules a follow-up resync read.
        panel.calendars.active_mutation = Some((99, None));
        panel
            .calendars
            .out
            .try_send(Completion {
                kind: OpKind::Mutate,
                serial: 99,
                outcome: Ok(CalendarOutcome::Missing),
            })
            .unwrap();
        let (changed, mutated, _) =
            panel
                .calendars
                .poll(true, &panel.backend, &panel.reads, &panel.wake);
        assert!(changed);
        assert!(!mutated);
        assert_eq!(
            panel.calendars.feedback,
            Some("missions.control.mutation.conflict")
        );
        assert!(
            panel.calendars.busy_read(),
            "Missing triggers follow-up read while visible"
        );
        let resync = http.accept().await;
        assert!(
            resync
                .header
                .starts_with("GET /api/workspaces/ws_1/missions/calendars "),
            "unexpected resync request: {}",
            resync.header
        );
        panel.calendars.cancel();
        resync.disconnected().await;
        http.quiet().await;
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn passive_refresh_does_not_flicker_loading_and_recovers_after_transient_first_error() {
    let mut panel = test_panel("http://127.0.0.1:1/");
    // While an initial/passive read is running with no entries, section does not flicker into view.
    let (cancel, _rx) = CancelToken::new();
    panel.calendars.active_read = Some((1, cancel));
    let mut rt = Runtime::new(
        (panel, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                panel_view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (460.0, 760.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.02);
    assert!(
        rt.find("mission-calendars-section").is_none(),
        "empty passive read must not flicker a loading section"
    );

    // With an existing snapshot, passive refresh keeps the expanded programming detail visible
    // without injecting a Loading banner or a standalone bottom calendars section.
    rt.update(|s, tx| {
        let mut keep_summary = summary("msn_keep", Status::Completed, None);
        keep_summary.title = Some("Keep visible".into());
        s.0.summaries.push(keep_summary);
        s.0.calendars
            .fixture_set_entries(vec![decode_calendar(calendar_json(
                "cal_keep",
                "Keep visible",
                false,
                Some("msn_keep"),
                None,
                None,
            ))]);
        s.0.toggle_mission_expanded("msn_keep");
        let (cancel2, _rx2) = CancelToken::new();
        s.0.calendars.active_read = Some((2, cancel2));
        tx.instant();
    });
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    assert!(find_node(&tree, "mission-calendars-section").is_none());
    let row = find_node(&tree, "mission-row-msn_keep")
        .expect("mission row stays visible")
        .to_string();
    assert!(row.contains("Keep visible"));
    let detail = find_node(&tree, "mission-calendar-detail")
        .expect("expanded programming detail stays visible")
        .to_string();
    assert!(detail.contains("Launch when"));
    assert!(detail.contains("Desired state"));
    assert!(
        !detail.contains("Loading"),
        "passive refresh must not flicker a Loading note over the snapshot"
    );

    // Reconnect retires in-flight reads without dismissing an open delete confirmation modal;
    // hiding the panel cancels both reads and the modal.
    rt.state.0.calendars.request_delete("cal_keep");
    assert!(rt.state.0.calendars.pending_delete().is_some());
    rt.state.0.calendars.on_reconnect();
    assert!(!rt.state.0.calendars.busy_read());
    assert!(
        rt.state.0.calendars.pending_delete().is_some(),
        "reconnect must not dismiss open delete modal"
    );
    rt.state.0.calendars.cancel();
    assert!(rt.state.0.calendars.pending_delete().is_none());

    // A transient initial read error keeps the empty section hidden without permanently blocking
    // subsequent passive recovery reads.
    let mut recovering = test_panel("http://127.0.0.1:1/");
    recovering.calendars.active_read = Some((3, CancelToken::new().0));
    recovering
        .calendars
        .out
        .try_send(Completion {
            kind: OpKind::Read,
            serial: 3,
            outcome: Err("transient network timeout".into()),
        })
        .unwrap();
    let _ = recovering.calendars.poll(
        true,
        &recovering.backend,
        &recovering.reads,
        &recovering.wake,
    );
    assert!(recovering.calendars.unavailable);
    assert!(!recovering.calendars.failed);

    recovering
        .calendars
        .refresh(&recovering.backend, &recovering.reads, &recovering.wake);
    assert!(
        recovering.calendars.busy_read(),
        "passive refresh must still retry and recover after a transient first-load error"
    );
    recovering.calendars.cancel();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn passive_calendar_read_refreshes_summaries_only_for_unseen_mission_id() {
    crate::platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let mut backend = http.backend.clone();
        backend.workspace = "ws_1".into();
        let (wake_tx, _wake_rx) = bounded(16);
        let mut panel = Panel::new(
            backend,
            Some("proj_1".into()),
            Reads::default(),
            Arc::new(move || {
                let _ = wake_tx.try_send(());
            }),
        );
        panel.fixture_seed_summaries(
            "proj_1",
            vec![summary("msn_existing", Status::Active, None)],
        );
        http.quiet().await;

        // 1. Passive calendar read reporting an already-known missionID must NOT refresh summaries.
        panel.calendars.active_read = Some((10, CancelToken::new().0));
        panel
            .calendars
            .out
            .try_send(Completion {
                kind: OpKind::Read,
                serial: 10,
                outcome: Ok(CalendarOutcome::Ok(vec![decode_calendar(calendar_json(
                    "cal_a",
                    "Known launch",
                    false,
                    Some("msn_existing"),
                    None,
                    None,
                ))])),
            })
            .unwrap();
        assert!(panel.poll());
        assert!(
            !panel.busy(crate::missions::directory::Kind::Summaries),
            "passive read whose missionID is already in summaries must not refresh summaries"
        );
        http.quiet().await;

        // 2. Passive calendar read discovering a new missionID absent from summaries MUST refresh summaries.
        panel.calendars.active_read = Some((11, CancelToken::new().0));
        panel
            .calendars
            .out
            .try_send(Completion {
                kind: OpKind::Read,
                serial: 11,
                outcome: Ok(CalendarOutcome::Ok(vec![decode_calendar(calendar_json(
                    "cal_a",
                    "New launch",
                    false,
                    Some("msn_new_launch"),
                    None,
                    None,
                ))])),
            })
            .unwrap();
        assert!(panel.poll());
        assert!(
            panel.busy(crate::missions::directory::Kind::Summaries),
            "passive read discovering a new missionID must refresh summaries"
        );
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("POST /api/workspaces/ws_1/missions/panel-page"),
            "expected summaries refresh request, got: {}",
            req.header
        );

        // 3. A repeat passive calendar read reporting the exact same missionID must NOT loop-refresh summaries.
        panel.fixture_seed_summaries(
            "proj_1",
            vec![summary("msn_existing", Status::Active, None)],
        );
        req.disconnected().await;
        panel.calendars.active_read = Some((12, CancelToken::new().0));
        panel
            .calendars
            .out
            .try_send(Completion {
                kind: OpKind::Read,
                serial: 12,
                outcome: Ok(CalendarOutcome::Ok(vec![decode_calendar(calendar_json(
                    "cal_a",
                    "New launch",
                    false,
                    Some("msn_new_launch"),
                    None,
                    None,
                ))])),
            })
            .unwrap();
        assert!(panel.poll());
        assert!(
            !panel.busy(crate::missions::directory::Kind::Summaries),
            "unchanged passive calendar read must not loop-refresh summaries"
        );
        http.quiet().await;
    });
}
