use super::super::{Backend, SeqCst};
use super::{
    CatalogueChanges, CatalogueWatch, ProviderMoves, SessionActivityHint, SessionActivityKind,
    Signals,
};
use crate::transport::WorkspaceEvent;
use serde_json::json;
use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, Mutex},
};

#[test]
fn workspace_observer_keeps_attention_from_unselected_sessions() {
    let (watch, _task) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
        Arc::new(|| {}),
    );
    for event in [
        json!({"type":"form.created","data":{"form":{"sessionID":"ses_other","id":"form-1"}}}),
        json!({"type":"permission.replied","data":{"sessionID":"ses_other","requestID":"perm-1"}}),
        json!({"type":"session.execution.succeeded","id":"evt-1","data":{"sessionID":"ses_another"}}),
    ] {
        watch
            .signals
            .observe(&json!({"type":"instance.event","instanceId":"workspace","event":event}));
    }
    let (_, pending) = watch.take_attention();
    assert_eq!(pending.len(), 3);
    assert!(pending.iter().all(|hint| hint.workspace == "workspace"));
    assert!(
        matches!(&pending[0].event, WorkspaceEvent::SessionRequest { form: true, id } if id == "form-1")
    );
    assert_eq!(pending[0].session, "ses_other");
    assert!(
        matches!(&pending[1].event, WorkspaceEvent::SessionRequestResolved { form: false, id } if id == "perm-1")
    );
    assert!(
        matches!(&pending[2].event, WorkspaceEvent::SessionExecution { notice: Some(id) } if id == "evt-1")
    );
    assert_eq!(pending[2].session, "ses_another");
}

#[test]
fn workspace_observer_forwards_files_changed_events() {
    let (watch, _task) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
        Arc::new(|| {}),
    );
    watch.signals.observe(&json!({
        "type": "workspace.filesChanged",
        "workspaceId": "proj-1",
        "changes": [{"directory": "/repo", "path": "new.txt"}]
    }));
    watch.signals.observe(&json!({
        "type": "instance.event",
        "instanceId": "proj-1",
        "event": {"type": "vcs.branch.updated"}
    }));
    watch.signals.observe(&json!({
        "type": "instance.event",
        "instanceId": "proj-1",
        "event": {"type": "filesystem.changed"}
    }));
    watch.signals.observe(&json!({
        "type": "storage.configChanged",
        "owner": "ui"
    }));
    let (generation, overflow, events) = watch.take_workspace_events();
    assert_eq!(generation, 0);
    assert!(!overflow);
    assert_eq!(events.len(), 4);
    assert!(matches!(
        &events[0],
        WorkspaceEvent::FilesChanged { workspace_id, changes }
            if workspace_id == "proj-1"
                && changes.len() == 1
                && changes[0].directory == "/repo"
                && changes[0].path == "new.txt"
    ));
    assert!(matches!(
        &events[1],
        WorkspaceEvent::WorktreesChanged { workspace_id } if workspace_id == "proj-1"
    ));
    assert!(matches!(
        &events[2],
        WorkspaceEvent::NativeFilesystemChanged { workspace_id } if workspace_id == "proj-1"
    ));
    assert!(matches!(&events[3], WorkspaceEvent::UiPreferencesChanged));
    watch.signals.reconnected();
    assert_eq!(watch.take_workspace_events().0, 1);
    watch.signals.observe(&json!({
        "type": "workspace.stopped",
        "workspaceId": "proj-1"
    }));
    watch.signals.disconnected();
    let (generation, _, events) = watch.take_workspace_events();
    assert_eq!(generation, 2);
    assert!(matches!(
        events.front(),
        Some(WorkspaceEvent::Stopped { workspace_id, .. }) if workspace_id == "proj-1"
    ));
    for _ in 0..260 {
        watch.signals.observe(&json!({
            "type": "instance.event",
            "instanceId": "proj-1",
            "event": {"type": "filesystem.changed"}
        }));
    }
    let (_, overflow, events) = watch.take_workspace_events();
    assert!(overflow);
    assert_eq!(events.len(), 256);
    watch.signals.reconnected();
    assert_eq!(watch.take_workspace_events().0, 3);
    watch.signals.observe(&json!({
        "type": "instance.eventStatus",
        "instanceId": "proj-1",
        "status": "disconnected"
    }));
    let (_, _, events) = watch.take_workspace_events();
    assert!(matches!(
        events.front(),
        Some(WorkspaceEvent::NativeStreamStatus {
            workspace_id,
            connected: false
        }) if workspace_id == "proj-1"
    ));
    watch.signals.observe(&json!({
        "type": "instance.eventStatus",
        "instanceId": "proj-1",
        "status": "connected"
    }));
    let (_, _, events) = watch.take_workspace_events();
    assert!(matches!(
        events.front(),
        Some(WorkspaceEvent::NativeStreamStatus {
            workspace_id,
            connected: true
        }) if workspace_id == "proj-1"
    ));

    watch.signals.observe(&json!({
        "type": "instance.event",
        "instanceId": "proj-1",
        "event": {"type": "worktree.updated"}
    }));
    let (_, _, events) = watch.take_workspace_events();
    assert!(matches!(
        events.front(),
        Some(WorkspaceEvent::WorktreesChanged { workspace_id }) if workspace_id == "proj-1"
    ));

    assert!(
        watch.take_session_favorites_changed(),
        "reconnecting the event stream must trigger a favorites refresh"
    );
    assert!(!watch.take_session_favorites_changed());
    watch.signals.observe(&json!({
        "type": "storage.stateChanged",
        "owner": "sessionFavorites",
        "value": {}
    }));
    assert!(
        watch.take_session_favorites_changed(),
        "storage.stateChanged for sessionFavorites must trigger a cross-window favorites refresh"
    );
    assert!(!watch.take_session_favorites_changed());

    let (failed_watch, _) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
        Arc::new(|| {}),
    );
    failed_watch.signals.disconnected();
    assert!(failed_watch.take_disconnect());
    assert_eq!(failed_watch.take_workspace_events().0, 2);
    assert_eq!(failed_watch.take_attention().0, 0);
    assert_eq!(failed_watch.take_provider_changes().2, 0);
    // Subsequent disconnects while still offline still raise disconnect_notice for Web pairing checks.
    failed_watch.signals.disconnected();
    assert!(failed_watch.take_disconnect());
    assert_eq!(failed_watch.take_workspace_events().0, 2);
    failed_watch.signals.reconnected();
    assert_eq!(failed_watch.take_workspace_events().0, 3);
    assert_eq!(failed_watch.take_attention().0, 1);
    assert_eq!(failed_watch.take_provider_changes().2, 1);
}

#[test]
fn dropped_frame_invalidates_both_catalogues_without_changing_connection() {
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let wakes = count.clone();
    let signals = Signals {
        pending: Mutex::default(),
        providers: Mutex::default(),
        provider_locations: Mutex::default(),
        provider_moves: Mutex::default(),
        mission_catalog: Mutex::default(),
        integrations: Mutex::default(),
        integration_sessions: Mutex::default(),
        stopped: Mutex::default(),
        stats: Mutex::default(),
        attention: Mutex::default(),
        session_activity: Mutex::default(),
        workspace_events: Mutex::default(),
        workspace_stopped: Mutex::default(),
        temporary_folders: Mutex::default(),
        workspace_overflow: std::sync::atomic::AtomicBool::new(false),
        session_favorites: std::sync::atomic::AtomicBool::new(false),
        ui_state: Default::default(),
        quota_waits: Default::default(),
        disconnect_notice: std::sync::atomic::AtomicBool::new(false),
        authentication_required: std::sync::atomic::AtomicBool::new(false),
        generation: 3.into(),
        workspace_generation: 3.into(),
        wake: Arc::new(move || {
            wakes.fetch_add(1, SeqCst);
        }),
    };
    signals.invalidate_all();
    signals.invalidate_all();
    assert!(matches!(
        *signals.pending.lock().unwrap(),
        CatalogueChanges::All
    ));
    assert!(matches!(
        *signals.providers.lock().unwrap(),
        CatalogueChanges::All
    ));
    assert!(matches!(
        *signals.stopped.lock().unwrap(),
        CatalogueChanges::None
    ));
    assert!(signals.workspace_overflow.load(SeqCst));
    assert!(signals.session_favorites.load(SeqCst));
    assert!(signals.session_activity.lock().unwrap().1);
    assert_eq!(signals.generation.load(SeqCst), 3);
    assert_eq!(count.load(SeqCst), 1);

    // Clearing only session_favorites and invalidating again must flip it back and wake once.
    assert!(signals.session_favorites.swap(false, SeqCst));
    signals.invalidate_all();
    assert!(signals.session_favorites.load(SeqCst));
    assert_eq!(count.load(SeqCst), 2);
    signals.invalidate_all();
    assert_eq!(count.load(SeqCst), 2);

    // Clearing only session_activity overflow and invalidating again must flip it back and wake once.
    {
        let mut activity = signals.session_activity.lock().unwrap();
        assert!(activity.1);
        activity.1 = false;
    }
    signals.invalidate_all();
    assert!(signals.session_activity.lock().unwrap().1);
    assert_eq!(count.load(SeqCst), 3);
    signals.invalidate_all();
    assert_eq!(count.load(SeqCst), 3);
}

#[test]
fn invalidate_all_emits_activity_overflow_and_watch_ids_are_distinct() {
    let (watch_a, _task_a) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
        Arc::new(|| {}),
    );
    let (watch_b, _task_b) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
        Arc::new(|| {}),
    );
    assert!(watch_a.id() > 0 && watch_b.id() > 0);
    assert_ne!(watch_a.id(), watch_b.id());

    watch_a.signals.invalidate_all();
    let (_, hints) = watch_a.take_session_activity();
    assert!(
        hints
            .iter()
            .any(|hint| matches!(hint.kind, SessionActivityKind::ActivityOverflow)),
        "invalidate_all must surface ActivityOverflow so idle_markers schedules active hydration"
    );
}

#[test]
fn workspace_event_queue_bounds_bytes_and_flags_overflow() {
    let (watch, _task) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
        Arc::new(|| {}),
    );
    let batch: Vec<_> = (0..2500)
        .map(|i| json!({"directory": "/repo", "path": format!("src/module/file_{i:04}.rs")}))
        .collect();
    for index in 0..4 {
        watch.signals.observe(&json!({
            "type": "workspace.filesChanged",
            "workspaceId": format!("ws-{index}"),
            "changes": batch,
        }));
    }
    let (_, overflow, events) = watch.take_workspace_events();
    assert!(overflow);
    assert!(!events.is_empty() && events.len() < 4);
    assert!(
        watch.signals.workspace_events.lock().unwrap().bytes == 0,
        "draining must reset tracked queue bytes"
    );
    // A single valid event larger than the queue byte budget is dropped and flags overflow.
    let huge_batch: Vec<_> = (0..7000)
        .map(|i| json!({"directory": "/repo", "path": format!("src/module/file_{i:04}.rs")}))
        .collect();
    watch.signals.observe(&json!({
        "type": "workspace.filesChanged",
        "workspaceId": "ws-huge",
        "changes": huge_batch,
    }));
    let (_, overflow, events) = watch.take_workspace_events();
    assert!(overflow);
    assert!(events.is_empty());
}

#[test]
fn provider_updates_and_project_stops_keep_separate_scopes() {
    let signals = Signals {
        pending: Mutex::default(),
        providers: Mutex::default(),
        provider_locations: Mutex::default(),
        provider_moves: Mutex::default(),
        mission_catalog: Mutex::default(),
        integrations: Mutex::default(),
        integration_sessions: Mutex::default(),
        stopped: Mutex::default(),
        stats: Mutex::default(),
        attention: Mutex::default(),
        session_activity: Mutex::default(),
        workspace_events: Mutex::default(),
        workspace_stopped: Mutex::default(),
        temporary_folders: Mutex::default(),
        workspace_overflow: std::sync::atomic::AtomicBool::new(false),
        session_favorites: std::sync::atomic::AtomicBool::new(false),
        ui_state: Default::default(),
        quota_waits: Default::default(),
        disconnect_notice: std::sync::atomic::AtomicBool::new(false),
        authentication_required: std::sync::atomic::AtomicBool::new(false),
        generation: Default::default(),
        workspace_generation: Default::default(),
        wake: Arc::new(|| {}),
    };
    for frame in [
        json!({"type":"instance.event","instanceId":"first","event":{"type":"credential.switched"}}),
        json!({"type":"instance.event","instanceId":"ignored","event":{"type":"session.text.delta"}}),
        json!({"type":"workspace.stopped","workspaceId":"second"}),
    ] {
        signals.observe(&frame);
    }
    assert!(
        matches!(&*signals.providers.lock().unwrap(), CatalogueChanges::Workspaces(ids) if ids == &HashSet::from(["first".into()]))
    );
    assert!(matches!(
        *signals.provider_locations.lock().unwrap(),
        CatalogueChanges::None
    ));
    signals.observe(
        &json!({"type":"instance.event","instanceId":"first","event":{"type":"session.moved"}}),
    );
    assert!(matches!(
        *signals.provider_locations.lock().unwrap(),
        CatalogueChanges::None
    ));
    assert!(matches!(
        &*signals.provider_moves.lock().unwrap(),
        ProviderMoves::Sessions(entries) if entries.contains(&("first".into(), String::new()))
    ));
    *signals.provider_moves.lock().unwrap() = ProviderMoves::None;
    signals.observe(
        &json!({"type":"instance.eventStatus","instanceId":"first","status":"disconnected"}),
    );
    assert!(
        matches!(&*signals.provider_locations.lock().unwrap(), CatalogueChanges::Workspaces(ids) if ids == &HashSet::from(["first".into()]))
    );
    *signals.provider_locations.lock().unwrap() = CatalogueChanges::None;
    signals
        .observe(&json!({"type":"instance.eventStatus","instanceId":"first","status":"connected"}));
    assert!(
        matches!(&*signals.provider_locations.lock().unwrap(), CatalogueChanges::Workspaces(ids) if ids == &HashSet::from(["first".into()]))
    );
    *signals.provider_locations.lock().unwrap() = CatalogueChanges::None;
    signals.observe(
        &json!({"type":"instance.event","instanceId":"first","event":{"type":"server.connected"}}),
    );
    assert!(
        matches!(&*signals.provider_locations.lock().unwrap(), CatalogueChanges::Workspaces(ids) if ids == &HashSet::from(["first".into()]))
    );
    assert!(
        matches!(&*signals.stopped.lock().unwrap(), CatalogueChanges::Workspaces(ids) if ids == &HashSet::from(["second".into()]))
    );
}

#[test]
fn independent_catalogue_signals_coalesce_and_ignore_transcript_frames() {
    let signals = Signals {
        pending: Mutex::default(),
        providers: Mutex::default(),
        provider_locations: Mutex::default(),
        provider_moves: Mutex::default(),
        mission_catalog: Mutex::default(),
        integrations: Mutex::default(),
        integration_sessions: Mutex::default(),
        stopped: Mutex::default(),
        stats: Mutex::default(),
        attention: Mutex::default(),
        session_activity: Mutex::default(),
        workspace_events: Mutex::default(),
        workspace_stopped: Mutex::default(),
        temporary_folders: Mutex::default(),
        workspace_overflow: std::sync::atomic::AtomicBool::new(false),
        session_favorites: std::sync::atomic::AtomicBool::new(false),
        ui_state: Default::default(),
        quota_waits: Default::default(),
        disconnect_notice: std::sync::atomic::AtomicBool::new(false),
        authentication_required: std::sync::atomic::AtomicBool::new(false),
        generation: Default::default(),
        workspace_generation: Default::default(),
        wake: Arc::new(|| {}),
    };
    for (id, kind) in [
        ("a", "session.created"),
        ("a", "session.renamed"),
        ("b", "worktree.updated"),
        ("c", "session.text.delta"),
    ] {
        signals.observe(&json!({"type":"instance.event","instanceId":id,"event":{"type":kind}}));
    }
    let mut pending = signals.pending.lock().unwrap();
    assert!(
        matches!(&*pending, CatalogueChanges::Workspaces(ids) if ids == &HashSet::from(["a".into(), "b".into()]))
    );
    *pending = CatalogueChanges::None;
    drop(pending);
    signals.reconnected();
    assert!(matches!(
        *signals.pending.lock().unwrap(),
        CatalogueChanges::All
    ));
}

#[test]
fn workspace_stopped_overflow_flags_reconciliation() {
    let signals = Signals {
        pending: Mutex::default(),
        providers: Mutex::default(),
        provider_locations: Mutex::default(),
        provider_moves: Mutex::default(),
        mission_catalog: Mutex::default(),
        integrations: Mutex::default(),
        integration_sessions: Mutex::default(),
        stopped: Mutex::default(),
        stats: Mutex::default(),
        attention: Mutex::default(),
        session_activity: Mutex::default(),
        workspace_events: Mutex::default(),
        workspace_stopped: Mutex::default(),
        temporary_folders: Mutex::default(),
        workspace_overflow: std::sync::atomic::AtomicBool::new(false),
        session_favorites: std::sync::atomic::AtomicBool::new(false),
        ui_state: Default::default(),
        quota_waits: Default::default(),
        disconnect_notice: std::sync::atomic::AtomicBool::new(false),
        authentication_required: std::sync::atomic::AtomicBool::new(false),
        generation: Default::default(),
        workspace_generation: Default::default(),
        wake: Arc::new(|| {}),
    };
    for i in 0..128 {
        signals.observe(&json!({"type":"workspace.stopped","workspaceId":format!("w-{i}")}));
    }
    assert!(!signals.workspace_overflow.load(SeqCst));
    signals.observe(&json!({"type":"workspace.stopped","workspaceId":"w-0"}));
    assert!(!signals.workspace_overflow.load(SeqCst));
    signals.observe(&json!({"type":"workspace.stopped","workspaceId":"w-128"}));
    assert!(signals.workspace_overflow.load(SeqCst));
}

#[test]
fn temporary_changed_coalesces_latest_folders_and_clears_on_disconnect() {
    let signals = Signals {
        pending: Mutex::default(),
        providers: Mutex::default(),
        provider_locations: Mutex::default(),
        mission_catalog: Mutex::default(),
        provider_moves: Mutex::default(),
        integrations: Mutex::default(),
        integration_sessions: Mutex::default(),
        stopped: Mutex::default(),
        stats: Mutex::default(),
        attention: Mutex::default(),
        session_activity: Mutex::default(),
        workspace_events: Mutex::default(),
        workspace_stopped: Mutex::default(),
        temporary_folders: Mutex::default(),
        workspace_overflow: std::sync::atomic::AtomicBool::new(false),
        session_favorites: std::sync::atomic::AtomicBool::new(false),
        ui_state: Default::default(),
        quota_waits: Default::default(),
        disconnect_notice: std::sync::atomic::AtomicBool::new(false),
        authentication_required: std::sync::atomic::AtomicBool::new(false),
        generation: Default::default(),
        workspace_generation: Default::default(),
        wake: Arc::new(|| {}),
    };
    signals.observe(&json!({
        "type": "workspace.temporaryChanged",
        "folders": ["/tmp/cn-a", "/tmp/cn-b"]
    }));
    signals.observe(&json!({
        "type": "workspace.temporaryChanged",
        "folders": ["/tmp/cn-b"]
    }));
    assert_eq!(
        signals.temporary_folders.lock().unwrap().take(),
        Some(vec!["/tmp/cn-b".to_owned()])
    );
    signals.observe(&json!({
        "type": "workspace.temporaryChanged",
        "folders": ["relative/invalid"]
    }));
    assert_eq!(*signals.temporary_folders.lock().unwrap(), None);
    signals.observe(&json!({
        "type": "workspace.temporaryChanged",
        "folders": ["/tmp/cn-c"]
    }));
    signals.disconnected();
    assert_eq!(*signals.temporary_folders.lock().unwrap(), None);
}

#[test]
fn session_moved_records_provider_move_and_provider_accounts_config_invalidates_all() {
    let (watch, _task) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
        Arc::new(|| {}),
    );
    watch.signals.observe(&json!({
        "type": "instance.event",
        "instanceId": "ws1",
        "event": { "type": "session.moved", "data": { "sessionID": "ses1" } }
    }));
    assert!(matches!(
        watch.take_provider_moves(),
        ProviderMoves::Sessions(entries) if entries == vec![("ws1".to_owned(), "ses1".to_owned())]
    ));
    let (changes, _, _) = watch.take_provider_changes();
    assert!(
        matches!(changes, CatalogueChanges::Workspaces(ids) if ids == HashSet::from(["ws1".into()]))
    );

    watch.signals.observe(&json!({
        "type": "storage.configChanged",
        "owner": "providerAccounts"
    }));
    let (changes, _, _) = watch.take_provider_changes();
    assert!(matches!(changes, CatalogueChanges::All));

    watch.signals.observe(&json!({
        "type": "storage.configChanged",
        "owner": "*"
    }));
    let (changes, _, _) = watch.take_provider_changes();
    assert!(matches!(changes, CatalogueChanges::All));
}

#[test]
fn stopped_workspace_drops_earlier_events_in_same_batch() {
    let (watch, _task) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
        Arc::new(|| {}),
    );
    watch.signals.observe(&json!({
        "type": "instance.eventStatus",
        "instanceId": "proj-1",
        "status": "connected"
    }));
    watch.signals.observe(&json!({
        "type": "workspace.stopped",
        "workspaceId": "proj-1"
    }));
    watch.signals.observe(&json!({
        "type": "instance.eventStatus",
        "instanceId": "proj-2",
        "status": "connected"
    }));
    let (_, overflow, events) = watch.take_workspace_events();
    assert!(!overflow);
    assert!(events.iter().any(|ev| matches!(
        ev,
        WorkspaceEvent::Stopped { workspace_id, .. } if workspace_id == "proj-1"
    )));
    assert!(!events.iter().any(|ev| matches!(
        ev,
        WorkspaceEvent::NativeStreamStatus { workspace_id, .. } if workspace_id == "proj-1"
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        WorkspaceEvent::NativeStreamStatus { workspace_id, connected: true } if workspace_id == "proj-2"
    )));
}

#[test]
fn compaction_events_transition_session_activity_working_then_idle() {
    let (watch, _task) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
        Arc::new(|| {}),
    );
    watch.signals.observe(&json!({
        "type": "instance.event",
        "instanceId": "ws1",
        "event": { "type": "session.compaction.started", "data": { "sessionID": "ses_cmp1" } }
    }));
    watch.signals.observe(&json!({
        "type": "instance.event",
        "instanceId": "ws1",
        "event": { "type": "session.compaction.ended", "data": { "sessionID": "ses_cmp1" } }
    }));
    watch.signals.observe(&json!({
        "type": "instance.event",
        "instanceId": "ws1",
        "event": { "type": "session.compaction.started", "data": { "sessionID": "ses_cmp2" } }
    }));
    watch.signals.observe(&json!({
        "type": "instance.event",
        "instanceId": "ws1",
        "event": { "type": "session.compaction.failed", "data": { "sessionID": "ses_cmp2" } }
    }));
    watch.signals.observe(&json!({
        "type": "instance.event",
        "instanceId": "ws1",
        "event": { "type": "session.execution.interrupted", "data": { "sessionID": "ses_int1" } }
    }));
    let (_, hints) = watch.take_session_activity();
    assert_eq!(
        activity_rows(hints),
        vec![
            ("ses_cmp1".into(), SessionActivityKind::Compacting),
            ("ses_cmp1".into(), SessionActivityKind::Idle),
            ("ses_cmp2".into(), SessionActivityKind::Compacting),
            ("ses_cmp2".into(), SessionActivityKind::Idle),
            ("ses_int1".into(), SessionActivityKind::Interrupted),
        ]
    );

    watch.signals.observe(&json!({
        "type": "instance.event",
        "instanceId": "ws1",
        "event": { "type": "session.archived", "data": { "sessionID": "ses_arch1" } }
    }));
    watch.signals.observe(&json!({
        "type": "instance.event",
        "instanceId": "ws1",
        "event": { "type": "session.unarchived", "data": { "sessionID": "ses_arch1" } }
    }));
    let (_, arch_hints) = watch.take_session_activity();
    assert_eq!(
        activity_rows(arch_hints),
        vec![
            ("ses_arch1".into(), SessionActivityKind::Archived),
            ("ses_arch1".into(), SessionActivityKind::Unarchived),
        ]
    );
}

#[test]
fn located_global_form_and_id_only_settlements_reach_activity_without_a_session() {
    let (watch, _task) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
        Arc::new(|| {}),
    );
    for event in [
        json!({"type":"form.created","location":{"directory":"/repo/sub"},"data":{"form":{"id":"q","sessionID":"global"}}}),
        json!({"type":"form.replied","data":{"id":"q"}}),
        json!({"type":"form.cancelled","data":{"id":"r","sessionID":"global"}}),
        json!({"type":"form.created","location":{"directory":"relative"},"data":{"form":{"id":"x","sessionID":"global"}}}),
        json!({"type":"form.replied","data":{"id":"x","sessionID":false}}),
        json!({"type":"form.replied","data":{"id":"bad/id"}}),
        json!({"type":"form.cancelled","location":{"workspaceID":"other"},"data":{"id":"x","sessionID":"global"}}),
    ] {
        watch
            .signals
            .observe(&json!({"type":"instance.event","instanceId":"child","event":event}));
    }
    let (_, hints) = watch.take_session_activity();
    assert_eq!(hints.len(), 3);
    assert!(
        hints
            .iter()
            .all(|h| h.workspace == "child" && h.session.is_empty())
    );
    assert_eq!(hints[0].directory.as_deref(), Some("/repo/sub"));
    assert_eq!(hints[0].kind, SessionActivityKind::FormCreated("q".into()));
    assert_eq!(hints[1].kind, SessionActivityKind::FormResolved("q".into()));
    assert_eq!(hints[2].kind, SessionActivityKind::FormResolved("r".into()));
}

#[test]
fn session_activity_tracks_pending_permissions_forms_and_retry_schedule() {
    let (watch, _task) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
        Arc::new(|| {}),
    );
    for event in [
        json!({"type": "permission.asked", "data": {"sessionID": "ses_p", "id": "perm-1"}}),
        json!({"type": "permission.replied", "data": {"sessionID": "ses_p", "requestID": "perm-1"}}),
        json!({"type": "form.created", "data": {"form": {"sessionID": "ses_f", "id": "form-1"}}}),
        json!({"type": "form.replied", "data": {"sessionID": "ses_f", "id": "form-1"}}),
        json!({"type": "form.cancelled", "data": {"sessionID": "ses_f", "id": "form-2"}}),
        json!({"type": "session.retry.scheduled", "data": {"sessionID": "ses_r", "assistantMessageID":"msg_retry", "at": 1_800_000_000_000u64, "attempt": 3, "error": {"type":"provider.rate-limit","status":429,"message": "Rate limited"}}}),
    ] {
        watch.signals.observe(&json!({
            "type": "instance.event",
            "instanceId": "ws1",
            "event": event
        }));
    }
    let (_, hints) = watch.take_session_activity();
    assert_eq!(
        activity_rows(hints),
        vec![
            (
                "ses_p".into(),
                SessionActivityKind::PermissionAsked("perm-1".into())
            ),
            (
                "ses_p".into(),
                SessionActivityKind::PermissionReplied("perm-1".into())
            ),
            (
                "ses_f".into(),
                SessionActivityKind::FormCreated("form-1".into())
            ),
            (
                "ses_f".into(),
                SessionActivityKind::FormResolved("form-1".into())
            ),
            (
                "ses_f".into(),
                SessionActivityKind::FormResolved("form-2".into())
            ),
            (
                "ses_r".into(),
                SessionActivityKind::Retrying {
                    attempt: 3,
                    details: super::RetryDetails {
                        next_ms: 1_800_000_000_000,
                        assistant_id: Some("msg_retry".into()),
                        message: "Rate limited".into(),
                        quota: false,
                    },
                },
            ),
        ]
    );
}

#[test]
fn only_a_recovered_workspace_stream_requests_a_catalogue_catch_up() {
    let (watch, _task) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
        Arc::new(|| {}),
    );
    for (status, generation, catch_up) in [
        ("connected", 1, false),
        ("error", 1, false),
        ("error", 1, false),
        ("connected", 1, true),
        ("connected", 1, false),
        ("connected", 2, true),
    ] {
        watch.signals.observe(&json!({
            "type":"instance.eventStatus", "instanceId":"ws1", "status":status, "generation":generation,
        }));
        let (_, hints) = watch.take_session_activity();
        assert_eq!(
            hints
                .iter()
                .any(|h| matches!(h.kind, SessionActivityKind::Reconnect { connected: true })),
            catch_up
        );
    }
}

#[test]
fn session_activity_overflow_emits_activity_overflow_hint() {
    let (watch, _task) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
        Arc::new(|| {}),
    );
    for i in 0..4100 {
        watch.signals.push_session_activity(
            "ws1",
            &format!("ses_{i}"),
            SessionActivityKind::Idle,
            None,
            None,
        );
    }
    let (_, hints) = watch.take_session_activity();
    assert_eq!(
        hints.front().map(|h| &h.kind),
        Some(&SessionActivityKind::ActivityOverflow),
        "evicting an activity hint must prepend ActivityOverflow so in-flight hydration is invalidated"
    );
}

#[test]
fn fork_refreshes_the_catalogue_without_registering_a_child() {
    let (watch, _task) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
        Arc::new(|| {}),
    );
    watch.signals.observe(&json!({
        "type": "instance.event", "instanceId": "ws1",
        "event": {
            "type": "session.forked", "location": {"directory": "/repo"},
            "data": {"sessionID": "ses_fork", "parentID": "ses_root",
                     "boundary": {"type": "through", "messageID": "msg_answer"}}
        }
    }));
    assert!(matches!(
        watch.take(),
        CatalogueChanges::Workspaces(ids) if ids == HashSet::from(["ws1".into()])
    ));
    let (_, hints) = watch.take_session_activity();
    assert_eq!(hints.len(), 1);
    assert_eq!(hints[0].session, "ses_fork");
    assert_eq!(hints[0].kind, SessionActivityKind::Forked);
}

#[test]
fn creation_and_rename_hints_respect_location_and_id_guards() {
    let (watch, _task) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
        Arc::new(|| {}),
    );
    for frame in [
        json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.created","created":100,"location":{"directory":"/repo"},"data":{"sessionID":"ses_child","parentID":"ses_root","title":"Explore"}}}),
        json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.renamed","location":{"directory":"/repo"},"data":{"sessionID":"ses_child","title":"Renamed child"}}}),
        json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.created","created":101,"location":{"directory":"/repo"},"data":{"sessionID":"ses_mission","title":"Review"}}}),
        json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.created","created":102,"location":{"directory":"/repo"},"data":{"sessionID":"ses_blank","parentID":null}}}),
        // A malformed parent must not turn a child into a root.
        json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.created","location":{"directory":"/repo"},"data":{"sessionID":"ses_invalid","parentID":0}}}),
        json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.created","location":{"directory":"/repo"},"data":{"sessionID":"ses_cn_schedule_2"}}}),
        json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.created","location":{"directory":"/repo","workspaceID":"other"},"data":{"sessionID":"ses_remote_root"}}}),
        json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.created","location":{"directory":"/repo"},"data":{"sessionID":"ses_self","parentID":"ses_self"}}}),
        json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.created","location":{"directory":"/repo"},"data":{"sessionID":"ses_cn_schedule_1","parentID":"ses_root"}}}),
        json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.created","location":{"directory":"/repo","workspaceID":"remote-1"},"data":{"sessionID":"ses_foreign","parentID":"ses_root"}}}),
        json!({"type":"instance.event","instanceId":"ws1","event":{"type":"session.renamed","location":{"directory":"/repo","workspaceID":"remote-1"},"data":{"sessionID":"ses_child","title":"Foreign rename"}}}),
    ] {
        watch.signals.observe(&frame);
    }
    let (_, hints) = watch.take_session_activity();
    let observed: Vec<_> = hints
        .into_iter()
        .map(|h| (h.workspace, h.session, h.kind, h.directory))
        .collect();
    assert_eq!(
        observed,
        vec![
            (
                "ws1".into(),
                "ses_child".into(),
                SessionActivityKind::ChildCreated {
                    parent_id: "ses_root".into(),
                    title: "Explore".into(),
                    updated: 100,
                    created: 100,
                },
                Some("/repo".into()),
            ),
            (
                "ws1".into(),
                "ses_child".into(),
                SessionActivityKind::Renamed("Renamed child".into()),
                Some("/repo".into()),
            ),
            (
                "ws1".into(),
                "ses_mission".into(),
                SessionActivityKind::RootCreated {
                    title: "Review".into(),
                    updated: 101,
                    created: 101,
                },
                Some("/repo".into()),
            ),
            (
                "ws1".into(),
                "ses_blank".into(),
                SessionActivityKind::RootCreated {
                    title: String::new(),
                    updated: 102,
                    created: 102,
                },
                Some("/repo".into()),
            ),
        ]
    );
}

#[test]
fn session_favorites_state_changed_and_offline_track_wakes_and_owners() {
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let wakes = count.clone();
    let (watch, _task) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
        Arc::new(move || {
            wakes.fetch_add(1, SeqCst);
        }),
    );

    // Changes to the server's UI state only invalidate that document.
    watch.signals.observe(&json!({
        "type": "storage.stateChanged",
        "owner": "ui"
    }));
    assert!(!watch.take_session_favorites_changed());
    assert!(watch.take_ui_state_changed());
    assert!(!watch.take_ui_state_changed());
    assert_eq!(count.swap(0, SeqCst), 1);

    // owner: "sessionFavorites" marks and wakes once; duplicate before take does not re-wake.
    watch.signals.observe(&json!({
        "type": "storage.stateChanged",
        "owner": "sessionFavorites"
    }));
    watch.signals.observe(&json!({
        "type": "storage.stateChanged",
        "owner": "sessionFavorites"
    }));
    assert_eq!(count.load(SeqCst), 1);
    assert!(watch.take_session_favorites_changed());
    assert!(!watch.take_session_favorites_changed());

    // owner: "*" marks and wakes once.
    watch.signals.observe(&json!({
        "type": "storage.stateChanged",
        "owner": "*"
    }));
    assert_eq!(count.load(SeqCst), 2);
    assert!(watch.take_session_favorites_changed());
    assert!(!watch.take_session_favorites_changed());
    assert!(watch.take_ui_state_changed());

    // Offline/online transitions track workspace_generation.
    assert!(!watch.is_offline());
    watch.signals.disconnected();
    assert!(watch.is_offline());
    watch.signals.reconnected();
    assert!(!watch.is_offline());
    assert!(watch.take_session_favorites_changed());
    assert!(watch.take_ui_state_changed());
}

fn activity_rows(hints: VecDeque<SessionActivityHint>) -> Vec<(String, SessionActivityKind)> {
    let mut previous = 0;
    hints
        .into_iter()
        .map(|hint| {
            assert_eq!(hint.workspace, "ws1");
            assert!(hint.observed > previous);
            previous = hint.observed;
            (hint.session, hint.kind)
        })
        .collect()
}

#[test]
fn quota_waits_are_the_latest_announced_and_end_with_the_connection() {
    let (watch, _task) = CatalogueWatch::new(
        Backend::unauthenticated("http://127.0.0.1:1/").unwrap(),
        Arc::new(|| {}),
    );
    let announce = |value| {
        let frame = json!({"type": "storage.stateChanged", "owner": "quotaWaits", "value": value});
        watch.signals.observe(&frame);
    };
    announce(json!({"ses_1": {"at": 7, "due": 7, "integration": "openai"}}));
    assert!(watch.take_quota_waits_changed());
    assert_eq!(watch.quota_wait("ses_1").unwrap().at, 7);
    assert!(!watch.take_quota_waits_changed());
    watch.signals.disconnected();
    assert!(watch.take_quota_waits_changed());
    assert!(watch.quota_wait("ses_1").is_none());
}
