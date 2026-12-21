use super::*;

#[test]
fn hub_broadcast_ignores_delayed_same_directory_session_moved_and_revokes_moves_away() {
    let hub = Arc::new(Hub::default());
    let (stop_tx, _stop_rx) = bounded(1);
    let (_done_tx, done_rx) = bounded(1);
    let (ev_tx, _ev_rx) = bounded(4);

    let make_state_and_sub = |id: u64, dir: Option<&str>| {
        let state = State::observing_preferences(ev_tx.clone(), Arc::new(|| {}));
        let sub = Subscriber::with_signals(
            id,
            None,
            None,
            SubscriberSignals {
                conversation: Some(("ws-1".into(), "ses-1".into())),
                session_directory: dir.map(str::to_owned),
                closed: Some(state.closed_signal()),
                auth_expired: state.auth_expired.clone(),
                placement: state.placement_signal(),
                inbox: Some(state.inbox.clone()),
                session_deleted: None,
                history_revision: Some(state.history_revision.clone()),
                upstream: Some(state.upstream.clone()),
                disconnect_mark: Some(state.disconnect_mark.clone()),
                fence_watch: Some(state.fence_watch.clone()),
            },
        );
        (state, sub)
    };

    // Subscriber already bound to review worktree vs subscriber still on main vs unbound directory.
    let (state_review, sub_review) = make_state_and_sub(1, Some(r"D:\repo\review"));
    let (state_main, sub_main) = make_state_and_sub(2, Some(r"D:\repo\main"));
    let (state_unbound, sub_unbound) = make_state_and_sub(3, None);

    let shared = Arc::new(SharedStream {
        base: "http://127.0.0.1:6/".into(),
        inner: Mutex::new(StreamInner {
            phase: Phase::Connecting,
            subscribers: vec![sub_review.clone(), sub_main.clone(), sub_unbound.clone()],
            replays: HashMap::new(),
            replays_overflowed: false,
            chunk_active: false,
            stop: Some(stop_tx),
        }),
        done: done_rx,
    });
    assert!(shared.mark_open());
    for sub in [&sub_review, &sub_main, &sub_unbound] {
        assert!(matches!(sub.pop(), Some(HubItem::Opened)));
    }

    // Delayed session.moved targeting review (with different Windows case/separator spelling).
    let moved_to_review = r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"session.moved","location":{"directory":"D:\\repo\\main"},"data":{"sessionID":"ses-1","location":{"directory":"d:/repo/review/"}}}}"#;
    shared.broadcast_frame(&hub, "message".into(), moved_to_review.into());

    assert!(
        !state_review.is_placement_changed() && !state_review.placement_closed(),
        "delayed session.moved into the bound directory must not revoke placement on the hub"
    );
    assert_eq!(state_review.history_revision.load(SeqCst), 0);
    assert_eq!(state_review.inbox.ingress(), 0);
    assert!(state_review.inbox.applied_caught_up());

    assert!(
        state_main.is_placement_changed() && state_main.placement_closed(),
        "subscriber bound to old directory must have placement revoked immediately"
    );
    assert!(state_main.history_revision.load(SeqCst) > 0);
    assert!(
        state_unbound.is_placement_changed() && state_unbound.placement_closed(),
        "subscriber without bound session_directory must fail-safely revoke placement"
    );

    // Popping and dispatching the queued frame on sub_review leaves placement open and emits no Native move.
    let (item, mark) = sub_review.pop_marked().expect("queued frame");
    assert_eq!(mark, 0);
    let HubItem::Frame(frame) = item else {
        panic!("expected frame");
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut backend = Backend::connect("http://127.0.0.1:6/", "").await.unwrap();
            backend.workspace = "ws-1".into();
            backend.session = "ses-1".into();
            backend.session_directory = Some(r"D:\repo\review".into());
            let (out, inbox) = bounded(4);
            crate::stream::routing::dispatch_marked(
                &backend,
                1,
                &out,
                &state_review,
                "stream-1",
                &frame.0,
                &frame.1,
                mark,
            )
            .await
            .unwrap();
            assert!(!state_review.placement_closed());
            assert_eq!(state_review.history_revision.load(SeqCst), 0);
            while let Ok(input) = inbox.try_recv() {
                assert!(
                    !matches!(input, crate::recovery::Input::Native(_, _, _, ref native) if native["type"] == "session.moved")
                );
            }
        });

    // Foreign workspaceID or missing destination directory still revokes sub_review immediately.
    for (label, frame) in [
        (
            "foreign-workspace",
            r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"session.moved","data":{"sessionID":"ses-1","location":{"directory":"D:\\repo\\review","workspaceID":"ws-foreign"}}}}"#,
        ),
        (
            "missing-directory",
            r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"session.moved","data":{"sessionID":"ses-1","location":{}}}}"#,
        ),
    ] {
        let (state_case, sub_case) = make_state_and_sub(10, Some(r"D:\repo\review"));
        let (stop_c, _stop_c_rx) = bounded(1);
        let (_done_c, done_c_rx) = bounded(1);
        let shared_case = Arc::new(SharedStream {
            base: "http://127.0.0.1:7/".into(),
            inner: Mutex::new(StreamInner {
                phase: Phase::Connecting,
                subscribers: vec![sub_case.clone()],
                replays: HashMap::new(),
                replays_overflowed: false,
                chunk_active: false,
                stop: Some(stop_c),
            }),
            done: done_c_rx,
        });
        assert!(shared_case.mark_open());
        shared_case.broadcast_frame(&hub, "message".into(), frame.into());
        assert!(
            state_case.is_placement_changed() && state_case.placement_closed(),
            "{label}: hub must fail-safely revoke placement"
        );
        shared_case.finish(&hub, false);
    }

    shared.finish(&hub, false);
}

#[test]
fn broadcast_frame_prefilters_cross_workspace_and_streaming_deltas_per_scope() {
    let hub = Arc::new(Hub::default());
    let (stop_tx, _stop_rx) = bounded(1);
    let (_done_tx, done_rx) = bounded(1);
    let ws_a = Subscriber::with_scope(
        1,
        None,
        None,
        SubscriberSignals::default(),
        SubscriberScope::Conversation {
            workspace: "ws-a".into(),
            session: "ses-a".into(),
        },
    );
    let ws_b = Subscriber::with_scope(
        2,
        None,
        None,
        SubscriberSignals::default(),
        SubscriberScope::Conversation {
            workspace: "ws-b".into(),
            session: "ses-b".into(),
        },
    );
    let catalogue = Subscriber::with_scope(
        3,
        None,
        None,
        SubscriberSignals::default(),
        SubscriberScope::Catalogue,
    );
    let prefs = Subscriber::with_scope(
        4,
        None,
        None,
        SubscriberSignals::default(),
        SubscriberScope::Preferences,
    );
    let workspace_a = Subscriber::with_scope(
        5,
        None,
        None,
        SubscriberSignals::default(),
        SubscriberScope::Workspace("ws-a".into()),
    );
    let shared = Arc::new(SharedStream {
        base: "http://127.0.0.1:8/".into(),
        inner: Mutex::new(StreamInner {
            phase: Phase::Connecting,
            subscribers: vec![
                ws_a.clone(),
                ws_b.clone(),
                catalogue.clone(),
                prefs.clone(),
                workspace_a.clone(),
            ],
            replays: HashMap::new(),
            replays_overflowed: false,
            chunk_active: false,
            stop: Some(stop_tx),
        }),
        done: done_rx,
    });
    assert!(shared.mark_open());
    for sub in [&ws_a, &ws_b, &catalogue, &prefs, &workspace_a] {
        assert!(matches!(sub.pop(), Some(HubItem::Opened)));
    }

    // Flood streaming deltas for ws-b (> MAX_SUBSCRIBER_FRAMES): ws-a, catalogue, prefs,
    // and workspace_a must receive ZERO of them and stay completely open with empty queues.
    let delta_b = r#"{"type":"instance.event","instanceId":"ws-b","event":{"type":"session.text.delta","data":{"sessionID":"ses-b","assistantMessageID":"m1","delta":"tok"}}}"#;
    for _ in 0..(MAX_SUBSCRIBER_FRAMES + 100) {
        shared.broadcast_frame(&hub, "message".into(), delta_b.into());
        assert!(matches!(ws_b.pop(), Some(HubItem::Frame(_))));
    }
    assert!(
        ws_a.pop().is_none(),
        "ws-a must skip ws-b instance.event frames"
    );
    assert!(
        catalogue.pop().is_none(),
        "catalogue must skip session.text.delta"
    );
    assert!(
        prefs.pop().is_none(),
        "preferences must skip instance.event frames"
    );
    assert!(
        workspace_a.pop().is_none(),
        "workspace_a must skip cross-workspace streaming deltas"
    );

    // Same-workspace sibling text delta is skipped by ws_a (ses-a) and workspace_a,
    // while sibling tool event is kept.
    let sibling_delta = r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.text.delta","data":{"sessionID":"ses-other","assistantMessageID":"m2","delta":"sib"}}}"#;
    shared.broadcast_frame(&hub, "message".into(), sibling_delta.into());
    assert!(
        ws_a.pop().is_none(),
        "ws-a must skip same-workspace sibling text delta"
    );
    assert!(
        workspace_a.pop().is_none(),
        "workspace_a must skip same-workspace streaming deltas"
    );
    let own_delta = r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.text.delta","data":{"sessionID":"ses-a","assistantMessageID":"m1","delta":"own"}}}"#;
    shared.broadcast_frame(&hub, "message".into(), own_delta.into());
    assert!(matches!(ws_a.pop(), Some(HubItem::Frame(f)) if f.1 == own_delta));
    assert!(
        workspace_a.pop().is_none(),
        "workspace_a must skip streaming deltas even for ws-a"
    );
    let tool_delta = r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.input.delta","data":{"sessionID":"ses-other","id":"call-1","delta":"tok"}}}"#;
    shared.broadcast_frame(&hub, "message".into(), tool_delta.into());
    assert!(workspace_a.pop().is_none());
    assert!(ws_a.pop().is_none());
    assert!(catalogue.pop().is_none());
    let sibling_tool = r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.called","data":{"sessionID":"ses-child","id":"call-1"}}}"#;
    shared.broadcast_frame(&hub, "message".into(), sibling_tool.into());
    assert!(matches!(ws_a.pop(), Some(HubItem::Frame(f)) if f.1 == sibling_tool));
    assert!(matches!(catalogue.pop(), Some(HubItem::Frame(f)) if f.1 == sibling_tool));
    assert!(matches!(workspace_a.pop(), Some(HubItem::Frame(f)) if f.1 == sibling_tool));
    assert!(ws_b.pop().is_none());
    assert!(prefs.pop().is_none());

    // Lifecycle instance.event on ws-a reaches ws-a, catalogue, and workspace_a, not ws-b or prefs.
    let created_a = r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.created","data":{"sessionID":"ses-a"}}}"#;
    shared.broadcast_frame(&hub, "message".into(), created_a.into());
    assert!(matches!(ws_a.pop(), Some(HubItem::Frame(f)) if f.1 == created_a));
    assert!(matches!(catalogue.pop(), Some(HubItem::Frame(f)) if f.1 == created_a));
    assert!(matches!(workspace_a.pop(), Some(HubItem::Frame(f)) if f.1 == created_a));
    assert!(ws_b.pop().is_none());
    assert!(prefs.pop().is_none());

    // Global storage.configChanged reaches every subscriber.
    let cfg = r#"{"type":"storage.configChanged","owner":"ui"}"#;
    shared.broadcast_frame(&hub, "message".into(), cfg.into());
    for sub in [&ws_a, &ws_b, &catalogue, &prefs, &workspace_a] {
        assert!(matches!(sub.pop(), Some(HubItem::Frame(f)) if f.1 == cfg));
    }
    shared.finish(&hub, false);
}

#[test]
fn hub_filters_tool_deltas_from_inactive_tabs_and_catalogue_while_keeping_own_and_watched_child() {
    let hub = Arc::new(Hub::default());
    let (stop_tx, _stop_rx) = bounded(1);
    let (_done_tx, done_rx) = bounded(1);
    let mut backend_a = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend_a.workspace = "ws-a".into();
    backend_a.session = "ses-a".into();
    let http = backend_a.client.clone();

    let hook = |http: &crate::http::Http| {
        Some(GuardHook {
            http: http.clone(),
            guard: Arc::new(http.track_stream("sub")),
            count_open_stream: false,
        })
    };
    let ws_a = Subscriber::with_scope(
        1,
        None,
        hook(&http),
        SubscriberSignals::default(),
        SubscriberScope::Conversation {
            workspace: "ws-a".into(),
            session: "ses-a".into(),
        },
    );
    let ws_a_idle = Subscriber::with_scope(
        2,
        None,
        hook(&http),
        SubscriberSignals::default(),
        SubscriberScope::Conversation {
            workspace: "ws-a".into(),
            session: "ses-idle".into(),
        },
    );
    let ws_b = Subscriber::with_scope(
        3,
        None,
        hook(&http),
        SubscriberSignals::default(),
        SubscriberScope::Conversation {
            workspace: "ws-b".into(),
            session: "ses-b".into(),
        },
    );
    let catalogue = Subscriber::with_scope(
        4,
        None,
        None,
        SubscriberSignals::default(),
        SubscriberScope::Catalogue,
    );
    let prefs = Subscriber::with_scope(
        5,
        None,
        None,
        SubscriberSignals::default(),
        SubscriberScope::Preferences,
    );
    let shared = Arc::new(SharedStream {
        base: "http://127.0.0.1:9/".into(),
        inner: Mutex::new(StreamInner {
            phase: Phase::Connecting,
            subscribers: vec![
                ws_a.clone(),
                ws_a_idle.clone(),
                ws_b.clone(),
                catalogue.clone(),
                prefs.clone(),
            ],
            replays: HashMap::new(),
            replays_overflowed: false,
            chunk_active: false,
            stop: Some(stop_tx),
        }),
        done: done_rx,
    });
    assert!(shared.mark_open());
    for sub in [&ws_a, &ws_a_idle, &ws_b, &catalogue, &prefs] {
        assert!(matches!(sub.pop(), Some(HubItem::Opened)));
    }

    // Tool streaming deltas for ws-a/ses-a reach only ws_a (including unicode-escaped payloads).
    let tool_deltas_a = [
        r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.input.started","data":{"sessionID":"ses-a","id":"call-1","name":"write"}}}"#,
        r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.input.delta","data":{"sessionID":"ses-a","id":"call-1","delta":"\u0041chunk"}}}"#,
        r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.input.ended","data":{"sessionID":"ses-a","id":"call-1"}}}"#,
        r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.progress","data":{"sessionID":"ses-a","id":"call-1","output":"line"}}}"#,
    ];
    for frame in &tool_deltas_a {
        shared.broadcast_frame(&hub, "message".into(), (*frame).into());
        assert!(matches!(ws_a.pop(), Some(HubItem::Frame(f)) if f.1 == *frame));
    }
    assert!(
        ws_a_idle.pop().is_none(),
        "inactive sibling tab must skip tool deltas"
    );
    assert!(
        ws_b.pop().is_none(),
        "other workspace tab must skip tool deltas"
    );
    assert!(catalogue.pop().is_none(), "catalogue must skip tool deltas");
    assert!(prefs.pop().is_none(), "preferences must skip tool deltas");

    // Unwatched child session tool deltas are skipped by every tab and catalogue.
    let child_deltas = [
        r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.input.started","data":{"sessionID":"ses-child","id":"c1","name":"bash"}}}"#,
        r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.input.delta","data":{"sessionID":"ses-child","id":"c1","delta":"echo hi"}}}"#,
        r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.input.ended","data":{"sessionID":"ses-child","id":"c1"}}}"#,
        r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.progress","data":{"sessionID":"ses-child","id":"c1","output":"hi\n"}}}"#,
    ];
    for frame in &child_deltas {
        shared.broadcast_frame(&hub, "message".into(), (*frame).into());
    }
    for sub in [&ws_a, &ws_a_idle, &ws_b, &catalogue, &prefs] {
        assert!(
            sub.pop().is_none(),
            "unwatched child tool deltas must be filtered"
        );
    }

    // Once ws_a actively watches ses-child, its live child tool deltas are delivered to ws_a only.
    let watch = backend_a
        .watch_child("ses-child")
        .expect("child watch must register");
    for frame in &child_deltas {
        shared.broadcast_frame(&hub, "message".into(), (*frame).into());
        assert!(matches!(ws_a.pop(), Some(HubItem::Frame(f)) if f.1 == *frame));
    }
    assert!(
        ws_a_idle.pop().is_none(),
        "non-watching sibling tab must still skip child tool deltas"
    );
    assert!(ws_b.pop().is_none());
    assert!(
        catalogue.pop().is_none(),
        "catalogue must still skip watched child tool deltas"
    );
    assert!(prefs.pop().is_none());

    // Dropping the child watch restores filtering immediately.
    drop(watch);
    shared.broadcast_frame(&hub, "message".into(), child_deltas[1].into());
    shared.broadcast_frame(&hub, "message".into(), child_deltas[3].into());
    for sub in [&ws_a, &ws_a_idle, &ws_b, &catalogue, &prefs] {
        assert!(
            sub.pop().is_none(),
            "dropped child watch must restore tool delta filtering"
        );
    }

    // Structural tool events (session.tool.called) remain unfiltered for same workspace & catalogue.
    let called = r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.called","data":{"sessionID":"ses-child","id":"c1"}}}"#;
    shared.broadcast_frame(&hub, "message".into(), called.into());
    assert!(matches!(ws_a.pop(), Some(HubItem::Frame(f)) if f.1 == called));
    assert!(matches!(ws_a_idle.pop(), Some(HubItem::Frame(f)) if f.1 == called));
    assert!(matches!(catalogue.pop(), Some(HubItem::Frame(f)) if f.1 == called));
    assert!(ws_b.pop().is_none());
    assert!(prefs.pop().is_none());

    shared.finish(&hub, false);
}
