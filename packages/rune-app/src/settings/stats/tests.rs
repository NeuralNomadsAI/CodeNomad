use super::*;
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
        Reply::Fresh(Some(snapshot(30, proof("owner", Some("root-a"), "old")))),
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
            a.receive(Reply::Fresh(None), 2.0);
        } else {
            a.receive(Reply::Fresh(None), 1.0);
            assert_eq!(a.days, Some(7));
            assert_eq!(a.snapshot.as_ref().unwrap().days(), 7);
            a.receive(cache, 2.0);
        }
        assert!(a.failed);
        assert_eq!(a.days, Some(90));
        assert_eq!(a.snapshot.as_ref().unwrap().days(), 90);
        assert_eq!(
            a.snapshot.as_ref().unwrap().proof.connection.as_deref(),
            Some("new")
        );
    }
}

fn proof(owner: &str, identity: Option<&str>, connection: &str) -> Proof {
    Proof {
        owner: Some(owner.into()),
        identity: identity.map(str::to_owned),
        connection: Some(connection.into()),
    }
}

fn snapshot(days: u32, proof: Proof) -> Snapshot {
    let mut value: Snapshot = serde_json::from_value(json!({
        "scope": "service",
        "stats": {
            "range": {"from": 1, "to": 1 + stats::DAY * u64::from(days)},
            "sessions": 2, "subagents": 1, "prompts": 2, "steps": 3,
            "tokens": {"input": 12345, "output": 8, "reasoning": 4, "cache": {"read": 1, "write": 2}},
            "cost": 0.0025, "activeDays": 1, "streak": 1, "models": [], "activity": []
        }
    })).unwrap();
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
        }),
        ..Dashboard::default()
    }
}

#[test]
fn stats_fresh_wins_and_only_same_connection_can_enrich_identity() {
    let mut d = pending();
    d.receive(
        Reply::Fresh(Some(snapshot(90, proof("same", None, "live")))),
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
        Reply::Fresh(Some(snapshot(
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
    assert!(d.failed && d.stale && !d.busy && d.snapshot.is_none());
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
    d.receive(Reply::Fresh(None), 5.0);
    assert_eq!(d.days, Some(7));
    assert_eq!(d.due, Some(10.0));
    assert!(d.failed && d.stale && d.snapshot.is_some());
    d.select(365);
    assert_eq!(d.days, Some(365));
    assert_eq!(d.due, Some(0.0));
    assert!(d.flight.is_none() && d.snapshot.is_none());
}

#[test]
fn stats_view_renders_metrics_and_error_alert_in_both_themes() {
    for dark in [false, true] {
        let mut dashboard = Dashboard::default();
        dashboard.scope = Some(("owner".into(), "ws-1".into()));
        dashboard.days = Some(30);
        dashboard.failed = true;
        dashboard.snapshot = Some(snapshot(30, proof("owner", Some("root"), "live")));
        let mut rt = rune::Runtime::new(
            (dark, dashboard),
            |(dark, stats), cx| {
                rune_theme_codenomad::settings::render(cx, *dark, None, |cx| {
                    crate::strings::with_locale("en", || {
                        let mut layers = Vec::new();
                        let body = view::view(cx, stats, &mut layers, |s| Some(&mut s.1));
                        rune_theme_codenomad::layout::with_overlays(body, layers)
                    })
                })
            },
            (840.0, 760.0),
            rune::Env::new(dark, 1.0),
        );
        rt.frame(0.02);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("\"role\":\"alert\""), "dark={dark}");
        assert!(tree.contains("\"role\":\"table\""), "dark={dark}");
        assert!(rt.find("stats-refresh").is_some(), "dark={dark}");
    }
}

#[test]
fn stats_view_renders_model_and_daily_activity_bar_charts_across_themes_and_viewports() {
    let build_rich = || {
        let mut rich: Snapshot = serde_json::from_value(json!({
            "scope": "service",
            "stats": {
                "range": {"from": 1_760_000_000_000u64, "to": 1_762_592_000_000u64},
                "sessions": 18, "subagents": 7, "prompts": 94, "steps": 310,
                "tokens": {"input": 420_000, "output": 92_000, "reasoning": 45_000, "cache": {"read": 1_200_000, "write": 88_000}},
                "cost": 4.82, "activeDays": 12, "streak": 5,
                "models": [
                    {
                        "model": {"providerID": "anthropic", "id": "claude-opus-4-1", "variant": "high"},
                        "steps": 180,
                        "tokens": {"input": 260_000, "output": 58_000, "reasoning": 30_000, "cache": {"read": 800_000, "write": 50_000}},
                        "cost": 3.40
                    },
                    {
                        "model": {"providerID": "google", "id": "gemini-4-neon"},
                        "steps": 130,
                        "tokens": {"input": 160_000, "output": 34_000, "reasoning": 15_000, "cache": {"read": 400_000, "write": 38_000}},
                        "cost": 1.42
                    }
                ],
                "activity": [
                    {"date": "2026-11-26", "steps": 65},
                    {"date": "2026-11-27", "steps": 145},
                    {"date": "2026-11-28", "steps": 100}
                ]
            }
        }))
        .unwrap();
        rich.proof = proof("owner", Some("root"), "live");
        rich
    };

    for dark in [false, true] {
        for (width, height) in [(1280.0, 800.0), (411.0, 914.0)] {
            let mut dashboard = Dashboard::default();
            dashboard.scope = Some(("owner".into(), "ws-1".into()));
            dashboard.days = Some(30);
            dashboard.snapshot = Some(build_rich());
            let mut rt = rune::Runtime::new(
                (dark, dashboard),
                |(dark, stats), cx| {
                    rune_theme_codenomad::settings::render(cx, *dark, None, |cx| {
                        crate::strings::with_locale("en", || {
                            let mut layers = Vec::new();
                            let body = view::view(cx, stats, &mut layers, |s| Some(&mut s.1));
                            rune_theme_codenomad::layout::with_overlays(body, layers)
                        })
                    })
                },
                (width, height),
                rune::Env::new(dark, 1.0),
            );
            rt.frame(0.02);
            let elements = rt.elements();
            assert!(
                !elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some("stats-model-bars")),
                "By model must render only the table without an extra bar chart (PR32)"
            );
            let activity_chart = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("stats-activity-chart"))
                .expect("daily activity bar chart");
            assert!(
                activity_chart.rect[0] + activity_chart.rect[2] <= width + 1.0,
                "activity chart overflow at {width}: {:?}",
                activity_chart.rect
            );
            let tree = rt.accessibility_json().to_string();
            assert!(tree.contains("anthropic/claude-opus-4-1 · high"));
            assert!(tree.contains("2026-11-27 · Steps: 145"));
        }
    }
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
        }),
        ..Dashboard::default()
    };
    assert!(!dashboard.drain_flight(1.0));
    assert!(dashboard.busy && dashboard.flight.is_some() && !dashboard.failed);

    drop(out);
    assert!(dashboard.drain_flight(2.0));
    assert!(!dashboard.busy && dashboard.flight.is_none() && dashboard.failed && dashboard.stale);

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
        }),
        ..Dashboard::default()
    };
    out.try_send(Reply::Fresh(Some(snapshot(
        7,
        proof("owner", None, "live"),
    ))))
    .unwrap();
    drop(out);
    assert!(completed.drain_flight(3.0));
    assert!(
        !completed.busy
            && completed.flight.is_none()
            && !completed.failed
            && completed.snapshot.is_some()
    );
}
