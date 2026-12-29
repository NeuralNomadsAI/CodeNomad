use super::{
    Cache, DESKTOP_WARM_MAX_BYTES, DESKTOP_WARM_MIN_BYTES, MAX_SESSIONS,
    MAX_WARM_BYTES_PER_SESSION, MAX_WARM_ROWS, Scope, warm_bytes_for_desktop_ram, warm_weight,
};
#[cfg(not(target_arch = "wasm32"))]
use super::{MAX_DISK_SESSIONS, disk};
use crate::{Message, backend::Backend, history::Row};

fn scope(root: &str, session: &str) -> Scope {
    Scope {
        server: "server".into(),
        root: root.into(),
        session: session.into(),
        placement: "a".repeat(64),
    }
}

fn row(id: &str, body: String) -> Row {
    Message {
        id: id.into(),
        role: "user".into(),
        body,
        parts: Vec::new(),
        usage: None,
        completed: true,
    }
    .into()
}

#[test]
fn bounded_cache_needs_the_attested_server_project_session_and_undo_boundary() {
    let mut cache = Cache::default();
    let target = scope("/repo", "ses-0");
    cache.save(
        target.clone(),
        "owned",
        None,
        &[row("message", "current".into())],
        false,
        None,
        crate::chat::reading::Bookmark::Latest,
    );
    assert!(cache.get(&scope("/other", "ses-0")).is_none());
    assert!(cache.get(&scope("/repo", "ses-1")).is_none());
    assert!(
        cache
            .get(&Scope {
                server: "another".into(),
                ..target.clone()
            })
            .is_none()
    );
    assert!(
        cache
            .get(&Scope {
                placement: "b".repeat(64),
                ..target.clone()
            })
            .is_none()
    );
    assert_eq!(cache.get(&target).unwrap().messages[0].body, "current");
    let mut counted = Cache::with_limits(Some(MAX_SESSIONS), 24 * 1024 * 1024);
    counted.save(
        target.clone(),
        "owned",
        None,
        &[row("message", "current".into())],
        false,
        None,
        crate::chat::reading::Bookmark::Latest,
    );
    for id in 1..=MAX_SESSIONS {
        counted.save(
            scope("/repo", &format!("ses-{id}")),
            "owned",
            None,
            &[row("m", "ok".into())],
            false,
            None,
            crate::chat::reading::Bookmark::Latest,
        );
    }
    assert!(counted.get(&target).is_none());
    cache.save(
        scope("/repo", "ses-1"),
        "owned",
        None,
        &[row("m", "ok".into())],
        false,
        None,
        crate::chat::reading::Bookmark::Latest,
    );
    cache.remove_session("owned", "ses-1");
    assert!(cache.get(&scope("/repo", "ses-1")).is_none());
    let large: Vec<_> = (0..(MAX_WARM_ROWS + 20))
        .map(|id| row(&format!("row-{id}"), "x".repeat(4096)))
        .collect();
    let last_id = format!("row-{}", MAX_WARM_ROWS + 19);
    cache.save(
        target.clone(),
        "owned",
        None,
        &large,
        false,
        None,
        crate::chat::reading::Bookmark::Latest,
    );
    let preview = cache.get(&target).unwrap();
    assert!(preview.hydrated);
    assert!(preview.can_older);
    assert!(preview.messages.len() <= MAX_WARM_ROWS);
    assert!(preview.messages.iter().map(warm_weight).sum::<usize>() <= MAX_WARM_BYTES_PER_SESSION);
    assert_eq!(preview.messages.last().unwrap().id, last_id);
    cache.remove_workspace("owned");
    assert!(cache.entries.is_empty());
}

#[test]
fn warm_cache_preserves_parts_tool_only_rows_and_empty_sessions_while_disk_stays_prose_only() {
    let mut cache = Cache::default();
    let hydrated_scope = scope("/repo", "ses-rich");
    let tool_only: Row = crate::history::decode_message(&serde_json::json!({
        "id": "a1",
        "type": "assistant",
        "time": { "completed": 1 },
        "content": [{ "type": "reasoning", "text": "inspecting history" }]
    }))
    .unwrap()
    .into();
    let with_prose: Row = crate::history::decode_message(&serde_json::json!({
        "id": "a2",
        "type": "assistant",
        "time": { "completed": 1 },
        "content": [
            { "type": "reasoning", "text": "verified" },
            { "type": "text", "text": "Done." }
        ]
    }))
    .unwrap()
    .into();
    cache.save(
        hydrated_scope.clone(),
        "owned",
        None,
        &[tool_only.clone(), with_prose.clone()],
        false,
        Some(1200),
        crate::chat::reading::Bookmark::Message {
            id: "a1".into(),
            offset: -12.0,
        },
    );
    let snap = cache.get(&hydrated_scope).unwrap();
    assert!(snap.hydrated);
    assert_eq!(snap.messages.len(), 2);
    assert_eq!(snap.messages[0].id, "a1");
    assert!(snap.messages[0].body.is_empty());
    assert_eq!(snap.messages[0].parts.len(), 1);
    assert!(!snap.messages[1].parts.is_empty());
    assert_eq!(
        snap.bookmark,
        crate::chat::reading::Bookmark::Message {
            id: "a1".into(),
            offset: -12.0,
        }
    );

    let empty_scope = scope("/repo", "ses-empty");
    cache.save(
        empty_scope.clone(),
        "owned",
        None,
        &[],
        false,
        None,
        crate::chat::reading::Bookmark::Latest,
    );
    let empty = cache.get(&empty_scope).unwrap();
    assert!(empty.hydrated);
    assert!(empty.messages.is_empty());
    assert!(!empty.can_older);

    #[cfg(not(target_arch = "wasm32"))]
    {
        let encoded = cache.encode_disk_bytes_for_test();
        let decoded = disk::decode(&encoded);
        // Disk format strips parts, omits tool-only rows and empty sessions, and marks stubs non-hydrated.
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].scope.session, "ses-rich");
        assert!(decoded[0].warm.is_none());
        let disk_snap = decoded[0].disk.as_ref().unwrap();
        assert!(!disk_snap.hydrated);
        assert_eq!(disk_snap.messages.len(), 1);
        assert_eq!(disk_snap.messages[0].id, "a2");
        assert!(disk_snap.messages[0].parts.is_empty());
        assert!(disk_snap.can_older);
    }
}

#[test]
fn oversized_warm_tool_payload_still_retains_prose_for_disk_and_fallback() {
    let mut cache = Cache::default();
    let target = scope("/repo", "ses-huge-tool");
    let huge_tool_with_short_prose: Row = crate::history::decode_message(&serde_json::json!({
        "id": "a-huge",
        "type": "assistant",
        "time": { "completed": 1 },
        "content": [
            { "type": "reasoning", "text": "x".repeat(MAX_WARM_BYTES_PER_SESSION + 4096) },
            { "type": "text", "text": "Compact final answer." }
        ]
    }))
    .unwrap()
    .into();
    cache.save(
        target.clone(),
        "owned",
        None,
        &[huge_tool_with_short_prose],
        false,
        Some(900),
        crate::chat::reading::Bookmark::Latest,
    );
    let fallback = cache.get(&target).expect("prose fits disk budget");
    assert!(!fallback.hydrated);
    assert_eq!(fallback.messages.len(), 1);
    assert_eq!(fallback.messages[0].body, "Compact final answer.");
    assert!(fallback.messages[0].parts.is_empty());

    #[cfg(not(target_arch = "wasm32"))]
    {
        let encoded = cache.encode_disk_bytes_for_test();
        let decoded = disk::decode(&encoded);
        assert_eq!(decoded.len(), 1);
        let disk_snap = decoded[0].disk.as_ref().unwrap();
        assert_eq!(disk_snap.messages.len(), 1);
        assert_eq!(disk_snap.messages[0].body, "Compact final answer.");
    }
}

#[test]
fn peek_warm_session_fences_workspace_base_and_connection() {
    let mut cache = Cache::default();
    let b1 = Backend {
        workspace: "ws-1".into(),
        session: "ses-1".into(),
        ..Backend::unauthenticated("http://127.0.0.1:4101").unwrap()
    };
    let b1_same = Backend {
        session: "ses-1".into(),
        ..b1.clone()
    };
    let b1_other_ws = Backend {
        workspace: "ws-2".into(),
        ..b1.clone()
    };
    let b1_reauthed = Backend {
        workspace: "ws-1".into(),
        session: "ses-1".into(),
        ..Backend::unauthenticated("http://127.0.0.1:4101").unwrap()
    };
    let b1_other_base = Backend {
        base: "http://127.0.0.1:4102/".into(),
        ..b1.clone()
    };
    cache.save(
        scope("/repo", "ses-1"),
        "ws-1",
        Some(b1.history_fence()),
        &[row("m1", "warm body".into())],
        false,
        None,
        crate::chat::reading::Bookmark::Latest,
    );
    assert!(
        cache
            .peek_warm_session(&b1_same, "server", "/repo", "ses-1")
            .is_some(),
        "matching workspace, base, and connection must hit warm peek"
    );
    assert!(
        cache
            .peek_warm_session(&b1_other_ws, "server", "/repo", "ses-1")
            .is_none(),
        "different workspace ID for same (server, root, session) must not hit warm peek"
    );
    assert!(
        cache
            .peek_warm_session(&b1_reauthed, "server", "/repo", "ses-1")
            .is_none(),
        "distinct Client connection after re-auth must not hit warm peek"
    );
    assert!(
        cache
            .peek_warm_session(&b1_other_base, "server", "/repo", "ses-1")
            .is_none(),
        "different base URL must not hit warm peek"
    );
}

#[test]
fn warm_cache_isolates_filtered_and_unfiltered_snapshots() {
    let mut cache = Cache::default();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9100").unwrap();
    backend.workspace = "ws-1".into();
    backend.session = "ses-1".into();
    let nothing = Some("tools=all;reasoning=1;system=1".to_owned());
    backend.set_window_filter(nothing.clone());
    cache.save_filtered(
        scope("/repo", "ses-1"),
        "ws-1",
        Some(backend.history_fence()),
        &[row("m1", "filtered body".into())],
        false,
        None,
        crate::chat::reading::Bookmark::Latest,
        nothing.clone(),
        None,
        false,
    );
    assert!(
        cache
            .peek_warm_session(&backend, "server", "/repo", "ses-1")
            .is_some(),
        "matching window filter must hit warm peek"
    );
    assert!(
        cache
            .get_for_filter(&scope("/repo", "ses-1"), nothing.as_deref())
            .is_some_and(|(snap, _)| snap.hydrated),
        "matching window filter must hit hydrated warm snapshot"
    );
    backend.set_window_filter(None);
    assert!(
        cache
            .peek_warm_session(&backend, "server", "/repo", "ses-1")
            .is_none(),
        "switching from filtered to unfiltered preset must not reuse stripped warm snapshot"
    );
    assert!(
        cache
            .get_for_filter(&scope("/repo", "ses-1"), None)
            .is_some_and(|(snap, _)| !snap.hydrated),
        "mismatched warm filter falls back to prose-only disk stub instead of stripped warm snapshot"
    );
}

#[test]
fn retained_bytes_and_pressure_eviction_drop_oldest_warm_snapshots() {
    let mut cache = Cache::default();
    let tool_row = |id: &str| -> Row {
        crate::history::decode_message(&serde_json::json!({
            "id": id,
            "type": "assistant",
            "time": { "completed": 1 },
            "content": [
                { "type": "reasoning", "text": "r".repeat(64 * 1024) },
                { "type": "text", "text": format!("prose-{id}") }
            ]
        }))
        .unwrap()
        .into()
    };
    for idx in 1..=3 {
        cache.save(
            scope("/repo", &format!("ses-{idx}")),
            "owned",
            None,
            &[tool_row(&format!("m-{idx}"))],
            false,
            None,
            crate::chat::reading::Bookmark::Latest,
        );
    }
    let before = cache.retained_bytes();
    assert!(before > 3 * 64 * 1024);
    let freed = cache.evict_warm_under_pressure(80 * 1024);
    assert!(freed >= 80 * 1024);
    assert_eq!(cache.retained_bytes(), before - freed);
    // Oldest two warm snapshots shed their hydrated warm payloads, newest stays hydrated.
    let s1 = cache.get(&scope("/repo", "ses-1")).unwrap();
    assert!(!s1.hydrated, "oldest warm snapshot should be evicted first");
    let s3 = cache.get(&scope("/repo", "ses-3")).unwrap();
    assert!(s3.hydrated, "newest warm snapshot should remain hydrated");
}

#[test]
fn desktop_warm_budget_scales_with_ram_and_drops_fixed_session_count() {
    let gib = 1024u64 * 1024 * 1024;
    assert_eq!(warm_bytes_for_desktop_ram(None), DESKTOP_WARM_MIN_BYTES);
    assert_eq!(warm_bytes_for_desktop_ram(Some(0)), DESKTOP_WARM_MIN_BYTES);
    assert_eq!(
        warm_bytes_for_desktop_ram(Some(2 * gib)),
        DESKTOP_WARM_MIN_BYTES
    );
    assert_eq!(
        warm_bytes_for_desktop_ram(Some(16 * gib)),
        ((16 * gib as u128) * 3 / 200) as usize
    );
    assert_eq!(
        warm_bytes_for_desktop_ram(Some(64 * gib)),
        DESKTOP_WARM_MAX_BYTES
    );

    let mut cache = Cache::with_limits(None, 2 * 1024 * 1024);
    for id in 0..24 {
        cache.save(
            scope("/repo", &format!("ses-{id}")),
            "owned",
            None,
            &[row("m", "x".repeat(4096))],
            false,
            None,
            crate::chat::reading::Bookmark::Latest,
        );
    }
    assert_eq!(
        cache.entry_count(),
        24,
        "desktop byte-bounded cache must hold more than 12 conversations while under budget"
    );
    assert!(cache.get(&scope("/repo", "ses-0")).is_some());

    #[cfg(not(target_arch = "wasm32"))]
    {
        let encoded = cache.encode_disk_bytes_for_test();
        let decoded = disk::decode(&encoded);
        assert_eq!(
            decoded.len(),
            MAX_DISK_SESSIONS,
            "disk persistence remains capped to the 12 newest conversations"
        );
        // Reading "ses-0" above made it the most recent.
        assert_eq!(decoded.first().unwrap().scope.session, "ses-13");
        assert_eq!(decoded.last().unwrap().scope.session, "ses-0");
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn peek_warm_session_serves_disk_entries_after_restart_and_after_pressure_eviction() {
    let mut b1 = Backend::unauthenticated("http://127.0.0.1:4101").unwrap();
    b1.workspace = "ws-1".into();
    b1.session = "ses-disk".into();
    let mut cache = Cache::default();
    let target = scope("/repo", "ses-disk");
    let rich_row: Row = crate::history::decode_message(&serde_json::json!({
        "id": "a1",
        "type": "assistant",
        "time": { "completed": 1 },
        "content": [
            { "type": "reasoning", "text": "r".repeat(64 * 1024) },
            { "type": "text", "text": "Settled prose answer." }
        ]
    }))
    .unwrap()
    .into();
    cache.save(
        target.clone(),
        "ws-1",
        Some(b1.history_fence()),
        &[rich_row],
        false,
        Some(1500),
        crate::chat::reading::Bookmark::Latest,
    );

    // 1. After warm eviction under memory pressure, peek falls back to the fenced disk stub.
    assert!(cache.evict_warm_under_pressure(usize::MAX) > 0);
    let after_evict = cache
        .peek_warm_session(&b1, "server", "/repo", "ses-disk")
        .expect("evicted entry must still paint its prose disk stub on Frame 0");
    assert!(!after_evict.hydrated);
    assert_eq!(after_evict.messages[0].body, "Settled prose answer.");

    let mut other_ws = b1.clone();
    other_ws.workspace = "ws-2".into();
    assert!(
        cache
            .peek_warm_session(&other_ws, "server", "/repo", "ses-disk")
            .is_none(),
        "live evicted stub must still fence workspace"
    );

    // 2. After restart (decoded from disk with workspace=None, fence=None), peek serves the stub
    //    for matching (server, root, session) and rejects other servers or roots.
    let encoded = cache.encode_disk_bytes_for_test();
    let mut restarted = Cache::default();
    restarted.load_disk_bytes_for_test(&encoded);
    let from_disk = restarted
        .peek_warm_session(&other_ws, "server", "/repo", "ses-disk")
        .expect("disk-loaded entry must paint on Frame 0 across ephemeral workspace IDs");
    assert!(!from_disk.hydrated);
    assert_eq!(from_disk.messages[0].body, "Settled prose answer.");
    assert!(
        restarted
            .peek_warm_session(&other_ws, "other-server", "/repo", "ses-disk")
            .is_none()
    );
    assert!(
        restarted
            .peek_warm_session(&other_ws, "server", "/other-repo", "ses-disk")
            .is_none()
    );

    // 3. Mismatched placement invalidation drops stale disk entries after move/revert.
    restarted.invalidate_mismatched_placement(&Scope {
        placement: "b".repeat(64),
        ..target
    });
    assert!(
        restarted
            .peek_warm_session(&other_ws, "server", "/repo", "ses-disk")
            .is_none()
    );
}

impl Cache {
    pub(crate) fn fixture_save_warm(&mut self, workspace: &str, session: &str, rows: &[Row]) {
        self.save(
            Scope {
                server: "fixture-server".into(),
                root: "/repo".into(),
                session: session.into(),
                placement: "a".repeat(64),
            },
            workspace,
            None,
            rows,
            false,
            None,
            crate::chat::reading::Bookmark::Latest,
        );
    }
}

/// An OpenCode whose event stream writes each frame it is given.
async fn events() -> (Backend, codenomad_client::Sender<String>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut backend =
        Backend::unauthenticated(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    backend.workspace = "ws-1".into();
    backend.session = "ses-1".into();
    let (frames, queued) = codenomad_client::bounded::<String>(8);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let queued = queued.clone();
            tokio::spawn(async move {
                let mut request = [0; 4096];
                let n = socket.read(&mut request).await.unwrap_or(0);
                if String::from_utf8_lossy(&request[..n]).starts_with("GET /api/events") {
                    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
                    let _ = socket.write_all(head.as_bytes()).await;
                    while let Ok(frame) = queued.recv().await {
                        let data = format!("data: {frame}\n\n");
                        let _ = socket.write_all(data.as_bytes()).await;
                    }
                } else {
                    let body = r#"{"apiContract":1,"serverId":"test","data":{"id":"ses-1"}}"#;
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                }
            });
        }
    });
    (backend, frames)
}

async fn until(done: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "timed out");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

#[test]
fn a_lost_connection_keeps_a_conversation_and_an_undo_keeps_only_its_position() {
    use crate::chat::reading::Bookmark;
    crate::platform::block_on(async {
        let (backend, frames) = events().await;
        let (out, _events) = codenomad_client::bounded(64);
        let (_commands, input) = codenomad_client::bounded(4);
        let run = tokio::spawn(crate::transport::run_backend(
            backend.clone(),
            out,
            input,
            std::sync::Arc::new(|| {}),
        ));
        let status = |status: &str| {
            format!(r#"{{"type":"instance.eventStatus","instanceId":"ws-1","status":"{status}"}}"#)
        };
        let connected =
            r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"server.connected"}}"#;
        frames.send(status("connected")).await.unwrap();
        frames.send(connected.into()).await.unwrap();
        until(|| {
            backend
                .history_fence()
                .prefetched_window_fence()
                .is_current()
        })
        .await;

        let at = Bookmark::Message {
            id: "m1".into(),
            offset: -12.0,
        };
        let mut cache = Cache::default();
        let rows = [row("m1", "one".into()), row("m2", "two".into())];
        let save = |cache: &mut Cache, fence| {
            cache.save(
                scope("/repo", "ses-1"),
                "ws-1",
                Some(fence),
                &rows,
                false,
                None,
                at.clone(),
            );
        };

        let read = backend.history_fence();
        save(&mut cache, read.clone());
        frames.send(status("error")).await.unwrap();
        until(|| !read.placement_current()).await;
        let peek = cache.peek_warm_session(&backend, "server", "/repo", "ses-1");
        assert_eq!(peek.map(|snap| snap.bookmark), Some(at.clone()));
        let hit = cache.get_for_filter(&scope("/repo", "ses-1"), None);
        assert!(hit.is_some_and(|(snap, current)| !current && snap.bookmark == at));

        let undone = backend.history_fence();
        save(&mut cache, undone.clone());
        frames.send(status("connected")).await.unwrap();
        let undo = r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"session.revert.staged","data":{"sessionID":"ses-1"}}}"#;
        frames.send(undo.into()).await.unwrap();
        frames.send(status("error")).await.unwrap();
        until(|| !undone.placement_current()).await;
        assert!(
            cache
                .peek_warm_session(&backend, "server", "/repo", "ses-1")
                .is_none()
        );
        let hit = cache.get_for_filter(&scope("/repo", "ses-1"), None);
        assert!(hit.is_some_and(|(snap, _)| snap.messages.is_empty() && snap.bookmark == at));
        run.abort();
    });
}

#[test]
fn only_the_screen_showing_a_saved_copy_moves_its_position() {
    use crate::chat::{reader::Reader, reading::Bookmark};
    let at = Bookmark::Message {
        id: "m1".into(),
        offset: -12.0,
    };
    let mut s = crate::init();
    let filter = crate::settings::window_filter_header(&s);
    let saved = scope("/repo", "ses-1");
    s.session_snapshots.save_filtered(
        saved.clone(),
        "ws-1",
        None,
        &[row("m1", "one".into())],
        false,
        None,
        at.clone(),
        filter.clone(),
        None,
        false,
    );
    s.messages = vec![row("m1", "one".into())];
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    s.transcript_display.bind(&backend.base, "ws-1", "ses-1");
    let screen = |s: &mut crate::State, scope: Scope| {
        let mut reader = Reader::fixture_open().0;
        reader.snapshot_scope = Some(Box::new((scope, backend.history_fence())));
        s.reader = Some(reader);
        (s.history_detached, s.history_error) = (false, false);
    };
    let left_at = |s: &mut crate::State| {
        super::remember(s);
        let hit = s
            .session_snapshots
            .get_for_filter(&saved, filter.as_deref());
        hit.map(|(snapshot, _)| snapshot.bookmark)
    };

    screen(&mut s, saved.clone());
    s.history_detached = true;
    assert_eq!(left_at(&mut s), Some(at.clone()));
    screen(&mut s, saved.clone());
    s.history_error = true;
    assert_eq!(left_at(&mut s), Some(at.clone()));
    screen(&mut s, saved.clone());
    s.reader.as_mut().unwrap().anchor_in_place(Bookmark::Latest);
    assert_eq!(left_at(&mut s), Some(at.clone()));
    let mut moved = saved.clone();
    moved.placement = "b".repeat(64);
    screen(&mut s, moved);
    assert_eq!(left_at(&mut s), Some(at));

    screen(&mut s, saved.clone());
    assert_eq!(left_at(&mut s), Some(Bookmark::Latest));
}

#[test]
fn an_answer_still_being_written_is_kept_where_the_reader_stopped_on_it() {
    let at = crate::chat::reading::Bookmark::Message {
        id: "reply".into(),
        offset: -12.0,
    };
    // Still being written.
    let reply: Row = Message {
        completed: false,
        ..(*row("reply", "so far".into())).clone()
    }
    .into();
    let mut cache = Cache::default();
    cache.save(
        scope("/repo", "ses-1"),
        "ws-1",
        None,
        &[row("prompt", "go".into()), reply],
        false,
        None,
        at.clone(),
    );
    let copy = cache.get(&scope("/repo", "ses-1")).unwrap();
    assert!(copy.holds_place(), "it is shown at once on coming back");
    assert_eq!(copy.bookmark, at);
}

#[test]
fn an_older_page_left_at_the_end_gives_way_to_the_messages_kept_on_disk() {
    use crate::chat::reading::Bookmark;
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let fence = backend.history_fence();
    let target = scope("/repo", "ses-1");
    let at = Bookmark::Message {
        id: "m1".into(),
        offset: 0.0,
    };
    let mut cache = Cache::default();
    for (id, place, older) in [("m9", Bookmark::Latest, false), ("m1", at, true)] {
        cache.save_filtered(
            target.clone(),
            "ws-1",
            Some(fence.clone()),
            &[row(id, id.into())],
            true,
            None,
            place,
            None,
            None,
            older,
        );
    }
    cache.keep_position(&target, "ws-1", &fence, Bookmark::Latest);
    let (copy, _) = cache.get_for_filter(&target, None).unwrap();
    assert!(copy.holds_place());
    assert_eq!(copy.messages[0].id, "m9");
}

#[cfg(not(target_arch = "wasm32"))]
fn inside() -> crate::chat::reading::Bookmark {
    crate::chat::reading::Bookmark::Message {
        id: "msg-1".into(),
        offset: -4.0,
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_browser_tab_keeps_the_position_and_picture_size_without_message_text() {
    let mut cache = Cache::default();
    let here = scope("/checkout", "ses-a");
    cache.save(
        here.clone(),
        "owned",
        None,
        &[row("msg-1", "private body".into())],
        false,
        None,
        inside(),
    );
    cache.keep_sizes(&here, vec![(7, [320, 160])]);
    let bytes = disk::encode(disk::DiskPayload::from_entries(&cache.entries, true));
    assert!(!String::from_utf8_lossy(&bytes).contains("private body"));
    let mut tab = Cache::default();
    tab.load_disk_bytes_for_test(&bytes);
    let saved = tab.get(&here).unwrap();
    assert!(saved.messages.is_empty());
    assert_eq!(saved.bookmark, inside());
    assert_eq!(tab.entries[0].sizes, [(7, [320, 160])]);
    assert!(tab.get(&scope("/other", "ses-a")).is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_change_of_history_drops_only_the_rows_of_the_conversation_read() {
    let (here, elsewhere) = (scope("/checkout", "ses-a"), scope("/other", "ses-a"));
    let mut written = Cache::default();
    for scope in [&here, &elsewhere] {
        let rows = [row("msg-1", "words".into())];
        written.save(scope.clone(), "owned", None, &rows, false, None, inside());
    }
    // Read back from disk, an entry belongs to no workspace yet.
    let mut cache = Cache::default();
    cache.load_disk_bytes_for_test(&written.encode_disk_bytes_for_test());

    cache.drop_rows("owned", "ses-a", Some(&here));
    assert!(cache.get(&here).unwrap().messages.is_empty());
    assert_eq!(cache.get(&elsewhere).unwrap().messages.len(), 1);
    // Put back, its position is no more this workspace's than before.
    assert!(cache.entries.iter().all(|entry| entry.workspace.is_none()));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_position_already_kept_is_not_written_again() {
    let mut cache = Cache::default();
    let scope = scope("/checkout", "ses-a");
    let latest = crate::chat::reading::Bookmark::Latest;
    cache.keep_position_only(&scope, Some("owned"), latest);
    assert_eq!(cache.disk_changes(), 0);
    for _ in 0..3 {
        cache.keep_position_only(&scope, Some("owned"), inside());
    }
    assert_eq!(cache.disk_changes(), 1);
}
