use super::super::{
    tests::{page, panel, summary},
    *,
};
use codenomad_client::missions::{DirectoryChanged, Status};

#[test]
fn keeps_selection_until_complete_coverage_and_filters_search_rows() {
    let mut panel = panel();
    let kind = Kind::Summaries;
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "first", 0, 2, vec![summary("a", "Alpha")])
    ));
    assert!(panel.accept(
        kind,
        Read::More,
        page("project", "first", 1, 2, vec![summary("b", "Beta")])
    ));
    panel.select("b");
    panel.filter = TextEdit::new("Alpha");
    assert_eq!(
        panel
            .shown_rows()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        ["a"]
    );
    assert_eq!(panel.selected.as_deref(), Some("b"));
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "first", 0, 2, vec![summary("a", "Alpha")])
    ));
    assert_eq!(
        panel.summaries.len(),
        2,
        "same snapshot keeps previously loaded rows"
    );
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "changed", 0, 2, vec![summary("a", "Alpha")])
    ));
    assert_eq!(panel.selected.as_deref(), Some("b"));
    assert!(!panel.accept(
        kind,
        Read::More,
        page("other", "changed", 1, 2, vec![summary("c", "Other")])
    ));
    assert!(!panel.accept(
        kind,
        Read::More,
        page("project", "first", 1, 2, vec![summary("c", "Other")])
    ));
    assert_eq!(
        panel.summaries.len(),
        2,
        "partial refresh retains last-good rows"
    );
    assert!(!panel.covered(kind));
    assert!(panel.accept(
        kind,
        Read::More,
        page("project", "changed", 1, 2, vec![summary("c", "Gamma")])
    ));
    assert!(panel.selected.is_none());
    assert_eq!(
        panel
            .summaries
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "c"]
    );
}

#[test]
fn an_older_parent_loading_keeps_the_selected_child_visible_without_undoing_a_fold() {
    let mut panel = panel();
    let child = || {
        let mut row = summary("child", "Child");
        row.parent_id = Some("parent".into());
        row
    };
    let kind = Kind::Summaries;
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "v1", 0, 2, vec![child()])
    ));
    panel.select("child");
    let parent = || summary("parent", "Parent");
    assert!(panel.accept(
        kind,
        Read::More,
        page("project", "v1", 1, 2, vec![parent()])
    ));
    assert!(panel.is_mission_expanded("parent"));
    panel.toggle_mission_expanded("parent");
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "v2", 0, 2, vec![child(), parent()])
    ));
    assert!(!panel.is_mission_expanded("parent"));
}

#[test]
fn interrupted_initial_load_preserves_new_completions_and_rejects_a_deleted_prefix() {
    let mut panel = panel();
    let kind = Kind::Summaries;
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "first", 0, 2, vec![summary("a", "Alpha")])
    ));
    panel.summaries.clear();
    assert!(!panel.accept(
        kind,
        Read::More,
        page("project", "first", 1, 2, vec![summary("b", "Beta")])
    ));
    assert!(panel.summaries.is_empty());

    let mut completed = summary("a", "Alpha");
    completed.status = Status::Completed;
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "new", 0, 1, vec![completed])
    ));
    assert!(!panel.seen_completed.contains_key("a"));
}

#[test]
fn automatic_paging_seeds_only_the_initial_completions() {
    let mut panel = panel();
    let completed = |id| {
        let mut row = summary(id, id);
        row.status = Status::Completed;
        row
    };
    let mut load = |order, first, last| {
        assert!(panel.accept(
            Kind::Summaries,
            Read::Refresh,
            page("project", order, 0, 3, vec![first]),
        ));
        assert!(panel.accept(
            Kind::Summaries,
            Read::More,
            page("project", order, 1, 3, vec![completed("old"), last]),
        ));
    };
    load(
        "initial",
        summary("first", "First"),
        summary("last", "Last"),
    );
    load("refresh", completed("first"), completed("last"));
    assert!(panel.seen_completed.contains_key("old"));
    assert!(!panel.seen_completed.contains_key("first"));
    assert!(!panel.seen_completed.contains_key("last"));
    panel.select("last");
    assert!(panel.seen_completed.contains_key("last"));
}

#[test]
fn filtering_reaches_the_last_mission_without_manual_paging() {
    use codenomad_client::missions::content_digest;
    use serde_json::json;
    crate::platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let mut panel = Panel::new(
            http.backend.clone(),
            Some("project".into()),
            Reads::default(),
            Arc::new(|| {}),
        );
        panel.visible = true;
        panel.filter = TextEdit::new("Mission 104");
        panel.lanes[Kind::Summaries as usize].failed = true;
        panel.start(Kind::Summaries, Read::Refresh);
        let order = "a".repeat(43);
        for offset in [0, 50, 100] {
            let request = http.accept().await;
            assert_eq!(request.body["window"]["offset"], offset);
            if offset > 0 {
                assert_eq!(request.body["window"]["order"], order);
            }
            let end = (offset + 50).min(105);
            let rows: Vec<_> = (offset..end)
                .map(|i| {
                    json!({
                "id":format!("m-{i}"), "title":format!("Mission {i}"), "objective":"Demo",
                "status":"active","runState":"running","coordinatorSessionId":format!("ses_{i}"),
                "actorCount":1,"taskCount":0,"updatedAt":1,"revision":3
            }).to_string()
                })
                .collect();
            let pieces: Vec<_> = rows.iter().enumerate().map(|(index, text)| {
                json!({"index":index,"offset":0,"characters":text.encode_utf16().count(),"text":text})
            }).collect();
            request.reply(200, json!({
                "available":true,"version":1,"projectID":"project","source":"summaries",
                "discardedEvents":0,"controlUnavailable":false,"notificationUnavailable":false,
                "cleanupUnavailable":false,"finishHighWater":(offset == 0).then_some(0),
                "window":{"order":order,"offset":offset,"end":end,"total":105},
                "page":{"total":rows.len(),"digest":content_digest(&format!("[{}]", rows.join(","))),"pieces":pieces}
            })).await;
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                while panel.summaries.len() < end {
                    panel.poll();
                    assert!(panel.busy(Kind::Summaries) || !panel.failed(Kind::Summaries));
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert!(!panel.failed(Kind::Summaries));
        }
        assert!(panel.covered(Kind::Summaries));
        assert_eq!(panel.shown_rows().next().unwrap().id, "m-104");
    });
}

#[test]
fn a_changed_order_queues_a_fresh_read_without_a_sticky_error() {
    let mut panel = panel();
    panel.visible = true;
    let kind = Kind::Summaries;
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "first", 0, 2, vec![summary("a", "Alpha")])
    ));
    let (cancel, _) = CancelToken::new();
    panel.lanes[kind as usize].active = Some((1, cancel));
    panel
        .out
        .try_send(Completion {
            kind,
            read: Read::More,
            serial: 1,
            page: Err(DirectoryChanged.into()),
        })
        .unwrap();
    assert!(panel.poll());
    assert!(!panel.failed(kind));
    assert!(panel.refresh_due.is_some());
    assert_eq!(panel.summaries.len(), 1);
}

#[test]
fn hide_cancels_reads_and_rejects_stale_completions() {
    let mut panel = panel();
    panel.visible = true;
    let (cancel, cancelled) = CancelToken::new();
    panel.lanes[Kind::Summaries as usize].active = Some((3, cancel));
    panel.show(false);
    assert!(cancelled.is_cancelled());
    let (cancel, _) = CancelToken::new();
    panel.lanes[Kind::Summaries as usize].active = Some((4, cancel));
    panel
        .out
        .try_send(Completion {
            kind: Kind::Summaries,
            read: Read::Refresh,
            serial: 3,
            page: Ok(page(
                "project",
                "old",
                0,
                1,
                vec![summary("other", "Stale")],
            )),
        })
        .unwrap();
    assert!(!panel.poll());
    assert!(panel.summaries.is_empty());
    assert!(panel.busy(Kind::Summaries));
}
