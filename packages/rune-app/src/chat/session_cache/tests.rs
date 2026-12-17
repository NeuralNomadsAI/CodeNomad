#[cfg(not(target_arch = "wasm32"))]
use super::disk;
use super::{Cache, MAX_SESSIONS, MAX_WARM_BYTES_PER_SESSION, MAX_WARM_ROWS, Scope, warm_weight};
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
    for id in 1..=MAX_SESSIONS {
        cache.save(
            scope("/repo", &format!("ses-{id}")),
            "owned",
            None,
            &[row("m", "ok".into())],
            false,
            None,
            crate::chat::reading::Bookmark::Latest,
        );
    }
    assert!(cache.get(&target).is_none());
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
        let encoded = disk::encode(disk::DiskPayload::from_entries(&cache.entries));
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
        let encoded = disk::encode(disk::DiskPayload::from_entries(&cache.entries));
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
            .is_some_and(|snap| snap.hydrated),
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
            .is_some_and(|snap| !snap.hydrated),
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
