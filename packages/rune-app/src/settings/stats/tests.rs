use super::*;
use codenomad_client::settings::stats::StatsError;
use serde_json::json;

#[test]
fn audit_prefs_stats_refreshes_after_activity_in_another_project_on_the_service() {
    use codenomad_client::stream::CatalogueChanges;

    let mut target = Target::fixture_online();
    let before = target.stats_source().3;
    let activity = CatalogueChanges::Workspaces(["ws-other".to_owned()].into());
    target.stats_catalogue(&[CatalogueChanges::None, activity], None);
    assert_ne!(target.stats_source().3, before);
}

#[test]
fn audit_prefs_stats_late_owner_conflict_retires_fresh_totals() {
    let mut dashboard = pending();
    dashboard.receive(
        Reply::DefaultFresh(Ok(snapshot(30, proof("owner", Some("root-a"), "old")))),
        1.0,
    );
    dashboard.receive(
        Reply::Owner(Some(proof("owner", Some("root-b"), "new"))),
        2.0,
    );
    assert!(dashboard.snapshot.is_none());
}

#[test]
fn stats_reconnect_adopts_the_other_windows_saved_period_and_totals_together() {
    for cache_first in [true, false] {
        let mut a = pending();
        let a_proof = proof("owner", Some("root"), "old");
        a.days = Some(7);
        a.snapshot = Some(snapshot(7, a_proof));
        let b_proof = proof("owner", Some("root"), "new");
        let cache = Reply::Cache(Some(Cached {
            days: 90,
            snapshot: Some(snapshot(90, b_proof.clone())),
            proof: b_proof,
        }));
        if cache_first {
            a.receive(cache, 1.0);
            assert_eq!(a.days, Some(90));
            assert_eq!(a.snapshot.as_ref().unwrap().days(), 90);
            a.receive(Reply::DefaultFresh(Err(Failure::Refresh)), 2.0);
        } else {
            a.receive(Reply::DefaultFresh(Err(Failure::Refresh)), 1.0);
            assert_eq!(a.days, Some(7));
            assert_eq!(a.snapshot.as_ref().unwrap().days(), 7);
            a.receive(cache, 2.0);
        }
        assert_eq!(a.failure, Some(Failure::Refresh));
        assert_eq!(a.days, Some(90));
        assert_eq!(a.snapshot.as_ref().unwrap().days(), 90);
        assert_eq!(
            a.snapshot.as_ref().unwrap().proof.connection.as_deref(),
            Some("new")
        );
    }
}

pub(super) fn proof(owner: &str, identity: Option<&str>, connection: &str) -> Proof {
    Proof {
        owner: Some(owner.into()),
        identity: identity.map(str::to_owned),
        connection: Some(connection.into()),
    }
}

pub(super) fn snapshot(days: u32, proof: Proof) -> Snapshot {
    let mut value: Snapshot = serde_json::from_value(json!({
        "scope": "service",
        "stats": {
            "range": {"from": 1, "to": 1 + stats::DAY * u64::from(days)},
            "sessions": 2, "subagents": 1, "prompts": 2, "steps": 3,
            "tokens": {"input": 12345, "output": 8, "reasoning": 4, "cache": {"read": 1, "write": 2}},
            "cost": 0.0025, "activeDays": 1, "streak": 1, "models": [], "activity": []
        }
    }))
    .unwrap();
    value.proof = proof;
    value
}

pub(super) fn filtered_snapshot(
    query: StatsQuery,
    project_id: Option<&str>,
    tools: serde_json::Value,
    proof: Proof,
) -> Snapshot {
    let mut body = json!({
        "scope": query.scope.as_str(),
        "stats": {
            "range": {"from": query.from, "to": query.to},
            "sessions": 2, "subagents": 1, "prompts": 2, "steps": 3,
            "tokens": {"input": 100, "output": 50, "reasoning": 0, "cache": {"read": 10, "write": 5}},
            "cost": 0.12,
            "tools": tools,
            "activeDays": 1,
            "streak": 1,
            "models": [],
            "activity": []
        }
    });
    if let Some(id) = project_id {
        body["projectId"] = json!(id);
    }
    let mut value: Snapshot = serde_json::from_value(body).unwrap();
    value.proof = proof;
    value
}

fn pending() -> Dashboard {
    let (cancel, _) = bounded(1);
    let (_, replies) = bounded(3);
    Dashboard {
        busy: true,
        flight: Some(Flight {
            cancel,
            replies,
            observed: 0,
            fresh: false,
            rejected: false,
            proof: Proof::default(),
            kind: FlightKind::Default,
        }),
        ..Dashboard::default()
    }
}

fn pending_filtered(query: StatsQuery, anchor: Option<u64>, offset: u32) -> Dashboard {
    let (cancel, _) = bounded(1);
    let (_, replies) = bounded(2);
    let days = ((query.to - query.from) / stats::DAY) as u32;
    Dashboard {
        busy: true,
        scope_filter: query.scope,
        tools: query.tools,
        filtered_days: Some(days),
        window_offset: offset,
        window_anchor_to: anchor,
        flight: Some(Flight {
            cancel,
            replies,
            observed: 0,
            fresh: false,
            rejected: false,
            proof: Proof::default(),
            kind: FlightKind::Filtered(query),
        }),
        ..Dashboard::default()
    }
}

#[test]
fn stats_fresh_wins_and_only_same_connection_can_enrich_identity() {
    let mut d = pending();
    d.receive(
        Reply::DefaultFresh(Ok(snapshot(90, proof("same", None, "live")))),
        8.0,
    );
    for (connection, expected) in [("old", None), ("live", Some("root"))] {
        let proof = proof("same", Some("root"), connection);
        d.receive(
            Reply::Cache(Some(Cached {
                days: 7,
                snapshot: Some(snapshot(7, proof.clone())),
                proof,
            })),
            9.0,
        );
        assert_eq!(d.days, Some(90));
        assert_eq!(d.snapshot.as_ref().unwrap().days(), 90);
        assert_eq!(
            d.snapshot.as_ref().unwrap().proof.identity.as_deref(),
            expected
        );
    }
}

#[test]
fn stats_reconnect_retires_unidentified_values_and_rejects_conflicting_fresh() {
    let mut d = pending();
    d.snapshot = Some(snapshot(30, proof("owner", None, "stopped")));
    d.receive(Reply::Owner(Some(proof("owner", None, "live"))), 1.0);
    assert!(d.snapshot.is_none());
    d.receive(
        Reply::DefaultFresh(Ok(snapshot(
            30,
            proof("foreign", Some("elsewhere"), "other"),
        ))),
        2.0,
    );
    d.receive(
        Reply::Cache(Some(Cached {
            days: 30,
            proof: proof("owner", Some("root"), "live"),
            snapshot: Some(snapshot(30, proof("owner", Some("root"), "live"))),
        })),
        3.0,
    );
    assert!(d.failure.is_some() && d.stale && !d.busy && d.snapshot.is_none());
}

#[test]
fn stats_owner_error_preserves_cache_and_activity_coalesces_after_settlement() {
    let mut d = pending();
    let proof = proof("owner", Some("root"), "live");
    d.receive(
        Reply::Cache(Some(Cached {
            days: 7,
            snapshot: Some(snapshot(7, proof.clone())),
            proof,
        })),
        2.0,
    );
    d.invalidate(3.0);
    d.invalidate(4.0);
    d.receive(Reply::DefaultFresh(Err(Failure::Refresh)), 5.0);
    assert_eq!(d.days, Some(7));
    assert_eq!(d.due, Some(10.0));
    assert_eq!(d.failure, Some(Failure::Refresh));
    assert!(d.stale && d.snapshot.is_some());
    d.select(365);
    assert_eq!(d.days, Some(365));
    assert_eq!(d.due, Some(0.0));
    assert!(d.flight.is_none() && d.snapshot.is_none());
}

#[test]
fn drain_flight_clears_busy_and_marks_failed_when_closed_before_fresh() {
    let (cancel, _cancelled) = bounded(1);
    let (out, replies) = bounded(3);
    let mut dashboard = Dashboard {
        busy: true,
        flight: Some(Flight {
            cancel,
            replies,
            observed: 0,
            fresh: false,
            rejected: false,
            proof: Proof::default(),
            kind: FlightKind::Default,
        }),
        ..Dashboard::default()
    };
    assert!(!dashboard.drain_flight(1.0));
    assert!(dashboard.busy && dashboard.flight.is_some() && dashboard.failure.is_none());

    drop(out);
    assert!(dashboard.drain_flight(2.0));
    assert!(
        !dashboard.busy
            && dashboard.flight.is_none()
            && dashboard.failure == Some(Failure::Refresh)
            && dashboard.stale
    );

    let (cancel, _cancelled) = bounded(1);
    let (out, replies) = bounded(3);
    let mut completed = Dashboard {
        busy: true,
        flight: Some(Flight {
            cancel,
            replies,
            observed: 0,
            fresh: false,
            rejected: false,
            proof: Proof::default(),
            kind: FlightKind::Default,
        }),
        ..Dashboard::default()
    };
    out.try_send(Reply::DefaultFresh(Ok(snapshot(
        7,
        proof("owner", None, "live"),
    ))))
    .unwrap();
    drop(out);
    assert!(completed.drain_flight(3.0));
    assert!(
        !completed.busy
            && completed.flight.is_none()
            && completed.failure.is_none()
            && completed.snapshot.is_some()
    );
}

#[test]
fn filtered_scope_and_tools_isolate_service_cache_and_global_period() {
    let mut d = pending();
    d.days = Some(30);
    d.snapshot = Some(snapshot(30, proof("owner", Some("root"), "live")));

    // Entering Project scope clears the service snapshot and preserves the saved default period.
    d.select_scope(StatsScope::Project);
    assert!(!d.is_default_view());
    assert!(d.snapshot.is_none());
    assert!(d.flight.is_none());
    assert_eq!(d.days, Some(30));
    assert_eq!(d.filtered_days, Some(30));
    assert!(!d.restore);

    // Changing period while filtered must never alter the global default period.
    d.select(90);
    assert_eq!(d.days, Some(30));
    assert_eq!(d.filtered_days, Some(90));
    assert_eq!(d.active_days(), 90);
    assert!(d.explicit.is_none());
    assert!(!d.restore);

    // Late service cache replies are ignored during filtered flights.
    let to = 1_800_000_000_000u64;
    let query = StatsQuery {
        from: to - 90 * stats::DAY,
        to,
        scope: StatsScope::Project,
        tools: ToolMode::None,
    };
    let (cancel, _) = bounded(1);
    let (_, replies) = bounded(2);
    d.flight = Some(Flight {
        cancel,
        replies,
        observed: d.invalidation,
        fresh: false,
        rejected: false,
        proof: Proof::default(),
        kind: FlightKind::Filtered(query),
    });
    let cache_proof = proof("owner", Some("root"), "live");
    d.receive(
        Reply::Cache(Some(Cached {
            days: 30,
            snapshot: Some(snapshot(30, cache_proof.clone())),
            proof: cache_proof,
        })),
        1.0,
    );
    assert!(d.snapshot.is_none());

    // Returning to Service + None restores default view and global period without overwriting it.
    d.select_scope(StatsScope::Service);
    assert!(d.is_default_view());
    assert_eq!(d.days, Some(30));
    assert_eq!(d.filtered_days, None);
    assert!(d.restore);
    assert!(d.explicit.is_none());
}

#[test]
fn forbidden_and_global_scope_clear_display_without_service_fallback() {
    let to = 1_800_000_000_000u64;
    let query = StatsQuery {
        from: to - 7 * stats::DAY,
        to,
        scope: StatsScope::Project,
        tools: ToolMode::Summary,
    };
    for (failure, expected_key) in [
        (
            Failure::GlobalScopeNotAllowed,
            "settings.usage.errorGlobalScope",
        ),
        (Failure::Forbidden, "settings.usage.errorForbidden"),
    ] {
        let mut d = pending_filtered(query, None, 0);
        d.snapshot = Some(filtered_snapshot(
            query,
            Some("proj_1"),
            json!({"mode": "summary", "totals": {"calls": 1, "succeeded": 1, "failed": 0, "unfinished": 0}}),
            proof("owner", Some("root"), "live"),
        ));
        d.due = Some(5.0);
        d.receive(Reply::FilteredFresh(query, Err(failure)), 2.0);
        assert!(d.snapshot.is_none(), "403 must clear any displayed stats");
        assert_eq!(
            d.scope_filter,
            StatsScope::Project,
            "403 must never fall back to service scope"
        );
        assert_eq!(d.failure, Some(failure));
        assert_eq!(d.status(), Some(expected_key));
        assert!(d.due.is_none());
        assert!(!d.busy);
    }
}

#[test]
fn unauthorized_too_large_and_unavailable_clear_snapshot_and_classify_errors() {
    assert_eq!(
        state::classify_error(&StatsError::Unauthorized.into()),
        Failure::Unauthorized
    );
    assert_eq!(
        state::classify_error(&StatsError::GlobalScopeNotAllowed.into()),
        Failure::GlobalScopeNotAllowed
    );
    assert_eq!(
        state::classify_error(&StatsError::Forbidden("no".into()).into()),
        Failure::Forbidden
    );
    assert_eq!(
        state::classify_error(&StatsError::WorkspaceUnavailable.into()),
        Failure::WorkspaceUnavailable
    );
    assert_eq!(
        state::classify_error(&StatsError::Unavailable.into()),
        Failure::Unavailable
    );
    assert_eq!(
        state::classify_error(&StatsError::TooLarge.into()),
        Failure::TooLarge
    );
    assert_eq!(
        state::classify_error(&StatsError::InvalidRequest("bad".into()).into()),
        Failure::InvalidRequest
    );
    assert_eq!(
        state::classify_error(&StatsError::UnexpectedResponse.into()),
        Failure::UnexpectedResponse
    );
    assert_eq!(
        state::classify_error(&StatsError::TemporaryUnavailable.into()),
        Failure::Refresh
    );
    assert_eq!(
        state::classify_error(&StatsError::Transport("net".into()).into()),
        Failure::Refresh
    );

    // Late cache cannot resurrect stats after 401 Unauthorized on default view.
    let mut d = pending();
    let p = proof("owner", Some("root"), "live");
    d.snapshot = Some(snapshot(7, p.clone()));
    d.receive(Reply::DefaultFresh(Err(Failure::Unauthorized)), 1.0);
    assert!(d.snapshot.is_none());
    assert_eq!(d.status(), Some("settings.usage.errorAuth"));
    d.receive(
        Reply::Cache(Some(Cached {
            days: 7,
            snapshot: Some(snapshot(7, p.clone())),
            proof: p,
        })),
        2.0,
    );
    assert!(d.snapshot.is_none());

    // TooLarge clears prior filtered snapshot and surfaces its distinct status key.
    let to = 1_800_000_000_000u64;
    let query = StatsQuery {
        from: to - 30 * stats::DAY,
        to,
        scope: StatsScope::Service,
        tools: ToolMode::Detail,
    };
    let mut large = pending_filtered(query, None, 0);
    large.snapshot = Some(filtered_snapshot(
        query,
        None,
        json!({"mode": "detail", "totals": {"calls": 1, "succeeded": 1, "failed": 0, "unfinished": 0}, "usage": []}),
        proof("owner", Some("root"), "live"),
    ));
    large.receive(Reply::FilteredFresh(query, Err(Failure::TooLarge)), 3.0);
    assert!(large.snapshot.is_none());
    assert_eq!(large.status(), Some("settings.usage.errorTooLarge"));
}

#[test]
fn filtered_replies_are_fenced_to_active_scope_tools_range_and_owner() {
    let to = 1_800_000_000_000u64;
    let query = StatsQuery {
        from: to - 7 * stats::DAY,
        to,
        scope: StatsScope::Project,
        tools: ToolMode::Detail,
    };

    // Global or missing project_id on Project scope is rejected.
    for bad_project in [None, Some("global"), Some("")] {
        let mut d = pending_filtered(query, None, 0);
        let snap = filtered_snapshot(
            query,
            bad_project,
            json!({"mode": "detail", "totals": {"calls": 0, "succeeded": 0, "failed": 0, "unfinished": 0}, "usage": []}),
            proof("owner", Some("root"), "live"),
        );
        d.receive(Reply::FilteredFresh(query, Ok(snap)), 1.0);
        assert!(d.snapshot.is_none());
        assert_eq!(d.failure, Some(Failure::UnexpectedResponse));
    }

    // Mismatched tool mode is rejected.
    let mut wrong_tools = pending_filtered(query, None, 0);
    let snap = filtered_snapshot(
        query,
        Some("proj_1"),
        json!({"mode": "summary", "totals": {"calls": 0, "succeeded": 0, "failed": 0, "unfinished": 0}}),
        proof("owner", Some("root"), "live"),
    );
    wrong_tools.receive(Reply::FilteredFresh(query, Ok(snap)), 1.0);
    assert!(wrong_tools.snapshot.is_none());
    assert_eq!(wrong_tools.failure, Some(Failure::UnexpectedResponse));

    // Late owner conflict retires a settled filtered snapshot.
    let mut owner_conflict = pending_filtered(query, None, 0);
    let snap = filtered_snapshot(
        query,
        Some("proj_1"),
        json!({"mode": "detail", "totals": {"calls": 1, "succeeded": 1, "failed": 0, "unfinished": 0}, "usage": []}),
        proof("owner", Some("root-a"), "live"),
    );
    owner_conflict.receive(Reply::FilteredFresh(query, Ok(snap)), 1.0);
    assert!(owner_conflict.snapshot.is_some());
    owner_conflict.receive(
        Reply::Owner(Some(proof("owner", Some("root-b"), "live"))),
        2.0,
    );
    assert!(owner_conflict.snapshot.is_none());
    assert_eq!(owner_conflict.failure, Some(Failure::Refresh));
}

#[test]
fn window_navigation_steps_non_overlapping_bounded_windows_without_summing() {
    let anchor = 1_800_000_000_000u64;
    for days in stats::PERIODS {
        let span = u64::from(days) * stats::DAY;
        let mut d = Dashboard {
            days: Some(days),
            snapshot: Some(filtered_snapshot(
                StatsQuery {
                    from: anchor - span,
                    to: anchor,
                    scope: StatsScope::Service,
                    tools: ToolMode::None,
                },
                None,
                json!({"mode": "none"}),
                proof("owner", Some("root"), "live"),
            )),
            ..Dashboard::default()
        };

        d.step_older(anchor + 50_000);
        assert_eq!(d.window_offset, 1);
        assert_eq!(d.window_anchor_to, Some(anchor));
        assert!(!d.is_default_view());
        assert!(!d.restore);
        let w1 = d.build_filtered_query(anchor + 50_000).unwrap();
        assert_eq!((w1.from, w1.to), (anchor - 2 * span, anchor - span));
        assert_eq!(w1.to - w1.from, span);

        d.step_older(anchor + 90_000);
        assert_eq!(d.window_offset, 2);
        let w2 = d.build_filtered_query(anchor + 90_000).unwrap();
        assert_eq!((w2.from, w2.to), (anchor - 3 * span, anchor - 2 * span));
        assert_eq!(
            w2.to, w1.from,
            "windows must be contiguous and non-overlapping"
        );

        d.step_newer();
        assert_eq!(d.window_offset, 1);
        let back_to_w1 = d.build_filtered_query(anchor + 120_000).unwrap();
        assert_eq!((back_to_w1.from, back_to_w1.to), (w1.from, w1.to));

        // Returning from offset 1 to offset 0 via Next keeps the anchor so the initial window
        // stays contiguous with w1 without drifting via Date.now() or rewriting the service cache.
        d.step_newer();
        assert_eq!(d.window_offset, 0);
        assert_eq!(d.window_anchor_to, Some(anchor));
        assert!(!d.is_default_view());
        assert!(!d.restore);
        let back_to_initial = d.build_filtered_query(anchor + 500_000).unwrap();
        assert_eq!(
            (back_to_initial.from, back_to_initial.to),
            (anchor - span, anchor)
        );
        assert_eq!(
            back_to_initial.from, w1.to,
            "returning to initial window via Next must stay contiguous with previous window"
        );

        // Only explicit Latest releases the anchor and returns to the live default service view.
        d.jump_latest();
        assert_eq!(d.window_offset, 0);
        assert_eq!(d.window_anchor_to, None);
        assert!(d.is_default_view());
        assert!(d.restore);
    }

    // Epoch underflow prevents stepping older into invalid negative bounds.
    let small_anchor = 10 * stats::DAY;
    let d = Dashboard {
        days: Some(7),
        ..Dashboard::default()
    };
    assert!(!d.can_step_older(small_anchor));
    assert!(d.can_step_older(14 * stats::DAY));
}

#[test]
fn pagination_reaches_2000th_item_preserves_page_on_refresh_and_clamps_on_shrink() {
    let to = 1_800_000_000_000u64;
    let query = StatsQuery {
        from: to - 7 * stats::DAY,
        to,
        scope: StatsScope::Project,
        tools: ToolMode::Detail,
    };
    let make_snap = |models_n: usize, tools_n: usize| {
        let tokens =
            json!({"input": 10, "output": 5, "reasoning": 0, "cache": {"read": 0, "write": 0}});
        let models: Vec<_> = (0..models_n)
            .map(|i| {
                json!({
                    "model": {"providerID": "p", "id": format!("m-{i}")},
                    "steps": 1,
                    "tokens": tokens,
                    "cost": 0.01
                })
            })
            .collect();
        let tools: Vec<_> = (0..tools_n)
            .map(|i| {
                json!({
                    "name": format!("t-{i}"),
                    "calls": 1,
                    "succeeded": 1,
                    "failed": 0,
                    "unfinished": 0,
                    "durationP50": 5.0
                })
            })
            .collect();
        let mut snap: Snapshot = serde_json::from_value(json!({
            "scope": "project",
            "projectId": "proj_1",
            "stats": {
                "range": {"from": query.from, "to": query.to},
                "sessions": 1,
                "subagents": 0,
                "prompts": 1,
                "steps": models_n,
                "tokens": tokens,
                "cost": 1.0,
                "tools": {
                    "mode": "detail",
                    "totals": {"calls": tools_n, "succeeded": tools_n, "failed": 0, "unfinished": 0},
                    "usage": tools
                },
                "activeDays": 1,
                "streak": 1,
                "models": models,
                "activity": []
            }
        }))
        .unwrap();
        snap.proof = proof("owner", Some("root"), "live");
        snap
    };

    let mut d = pending_filtered(query, Some(to), 0);
    d.receive(
        Reply::FilteredFresh(query, Ok(make_snap(2_000, 2_000))),
        1.0,
    );
    assert_eq!(d.navigate_models_page(PageNav::Last), (79, 80));
    assert_eq!(d.navigate_tools_page(PageNav::Last), (79, 80));
    let slice = state::page_slice(2_000, d.models_page, LIST_PAGE_SIZE);
    assert_eq!((slice.start, slice.end), (1_975, 2_000));

    // Same-size refresh preserves the current page without resetting.
    let (cancel, _) = bounded(1);
    let (_, replies) = bounded(2);
    d.flight = Some(Flight {
        cancel,
        replies,
        observed: d.invalidation,
        fresh: false,
        rejected: false,
        proof: Proof::default(),
        kind: FlightKind::Filtered(query),
    });
    d.receive(
        Reply::FilteredFresh(query, Ok(make_snap(2_000, 2_000))),
        2.0,
    );
    assert_eq!(d.models_page, 79);
    assert_eq!(d.tools_page, 79);

    // Shrinking snapshot clamps both pages cleanly to the new valid last page.
    let (cancel, _) = bounded(1);
    let (_, replies) = bounded(2);
    d.flight = Some(Flight {
        cancel,
        replies,
        observed: d.invalidation,
        fresh: false,
        rejected: false,
        proof: Proof::default(),
        kind: FlightKind::Filtered(query),
    });
    d.receive(Reply::FilteredFresh(query, Ok(make_snap(30, 10))), 3.0);
    assert_eq!(d.models_page, 1);
    assert_eq!(d.tools_page, 0);

    // Explicit filter change resets pages to 0.
    d.select_scope(StatsScope::Service);
    assert_eq!(d.models_page, 0);
    assert_eq!(d.tools_page, 0);
}

#[test]
fn duration_formatting_distinguishes_zero_from_none_and_localizes() {
    assert_eq!(
        state::format_duration("en", Some(0.0)),
        ("0 ms".into(), None)
    );
    assert_eq!(
        state::format_duration("en", None),
        ("–".into(), Some("Unavailable".into()))
    );
    assert_eq!(
        state::format_duration("en", Some(-1.0)),
        ("–".into(), Some("Unavailable".into()))
    );
    assert_eq!(
        state::format_duration("en", Some(15.5)),
        ("16 ms".into(), None)
    );
    assert_eq!(
        state::format_duration("en", Some(1_250.0)),
        ("1.3 s".into(), None)
    );
    assert_eq!(
        state::format_duration("fr", Some(1_500.0)),
        ("1,5 s".into(), None)
    );
    assert_eq!(
        state::format_duration("en", Some(125_000.0)),
        ("2m 5s".into(), None)
    );
}
