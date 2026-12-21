use super::{
    Dashboard, Failure, LIST_MAX_RENDERED, LIST_PAGE_SIZE,
    tests::{filtered_snapshot, proof},
    view,
};
use crate::strings::with_locale;
use codenomad_client::settings::stats::{DAY, Snapshot, StatsQuery, StatsScope, ToolMode};
use rune::{Env, Runtime, col, rune_json::Value};
use rune_theme_codenomad::layout;
use serde_json::json;

fn find_key<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node["key"] == key {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_key(child, key))
}

fn count_role(node: &Value, role: &str) -> usize {
    let here = usize::from(node["role"] == role);
    let kids = node["children"]
        .as_array()
        .map_or(0, |list| list.iter().map(|c| count_role(c, role)).sum());
    here + kids
}

fn find_table<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
    if node["role"] == "table" && node["name"] == name {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_table(child, name))
}

fn render_dashboard(dashboard: Dashboard, locale: &'static str, width: f32) -> Runtime<Dashboard> {
    let mut rt = Runtime::new(
        dashboard,
        move |s, cx| {
            layout::render(cx, |cx| {
                with_locale(locale, || {
                    let mut layers = Vec::new();
                    let body = view(cx, s, &mut layers, |s: &mut Dashboard| Some(s));
                    col().w_full().child(body).children(layers)
                })
            })
        },
        (width, 900.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt
}

fn large_snapshot(query: StatsQuery, count: usize) -> Snapshot {
    let tokens =
        json!({"input": 100, "output": 50, "reasoning": 0, "cache": {"read": 10, "write": 5}});
    let models: Vec<_> = (0..count)
        .map(|i| {
            json!({
                "model": {"providerID": "provider", "id": format!("model-{i}")},
                "steps": 1,
                "tokens": tokens,
                "cost": 0.01
            })
        })
        .collect();
    let tools: Vec<_> = (0..count)
        .map(|i| {
            json!({
                "name": format!("tool-{i}"),
                "calls": 2,
                "succeeded": 2,
                "failed": 0,
                "unfinished": 0,
                "durationP50": if i == 0 {
                    json!(0.0)
                } else if i == 1 {
                    json!(null)
                } else {
                    json!(12.0)
                }
            })
        })
        .collect();
    let mut snap: Snapshot = serde_json::from_value(json!({
        "scope": query.scope.as_str(),
        "projectId": "proj_1",
        "stats": {
            "range": {"from": query.from, "to": query.to},
            "sessions": 1,
            "subagents": 0,
            "prompts": 1,
            "steps": count,
            "tokens": tokens,
            "cost": 1.0,
            "tools": {
                "mode": "detail",
                "totals": {"calls": count * 2, "succeeded": count * 2, "failed": 0, "unfinished": 0},
                "usage": tools
            },
            "activeDays": 1,
            "streak": 1,
            "models": models,
            "activity": [{"date": "2026-12-21", "steps": 1}]
        }
    }))
    .unwrap();
    snap.proof = proof("owner", Some("root"), "live");
    snap
}

#[test]
fn view_distinguishes_zero_tools_from_none_and_hides_stats_after_403() {
    let to = 1_800_000_000_000u64;
    let from = to - 7 * DAY;

    // ToolMode::None renders no Tools metrics or table.
    let q_none = StatsQuery {
        from,
        to,
        scope: StatsScope::Service,
        tools: ToolMode::None,
    };
    let rt_none = render_dashboard(
        Dashboard {
            scope: Some(("http://127.0.0.1:9/".into(), "ws-1".into())),
            visible: true,
            zone: Some("UTC".into()),
            snapshot: Some(filtered_snapshot(
                q_none,
                None,
                json!({"mode": "none"}),
                proof("owner", Some("root"), "live"),
            )),
            ..Dashboard::default()
        },
        "en",
        720.0,
    );
    let tree_none = rt_none.accessibility_json();
    assert!(find_key(&tree_none, "stats-tool-metrics").is_none());

    // ToolMode::Summary with zero totals renders the Tools metrics section.
    let q_summary = StatsQuery {
        tools: ToolMode::Summary,
        ..q_none
    };
    let rt_summary = render_dashboard(
        Dashboard {
            scope: Some(("http://127.0.0.1:9/".into(), "ws-1".into())),
            visible: true,
            tools: ToolMode::Summary,
            zone: Some("UTC".into()),
            snapshot: Some(filtered_snapshot(
                q_summary,
                None,
                json!({"mode": "summary", "totals": {"calls": 0, "succeeded": 0, "failed": 0, "unfinished": 0}}),
                proof("owner", Some("root"), "live"),
            )),
            ..Dashboard::default()
        },
        "en",
        720.0,
    );
    let tree_summary = rt_summary.accessibility_json();
    assert!(find_key(&tree_summary, "stats-tool-metrics").is_some());

    // ToolMode::Detail with zero totals & empty usage renders totals + empty tools note.
    let q_detail = StatsQuery {
        tools: ToolMode::Detail,
        ..q_none
    };
    let rt_detail = render_dashboard(
        Dashboard {
            scope: Some(("http://127.0.0.1:9/".into(), "ws-1".into())),
            visible: true,
            tools: ToolMode::Detail,
            zone: Some("UTC".into()),
            snapshot: Some(filtered_snapshot(
                q_detail,
                None,
                json!({"mode": "detail", "totals": {"calls": 0, "succeeded": 0, "failed": 0, "unfinished": 0}, "usage": []}),
                proof("owner", Some("root"), "live"),
            )),
            ..Dashboard::default()
        },
        "en",
        720.0,
    );
    let tree_detail = rt_detail.accessibility_json();
    assert!(find_key(&tree_detail, "stats-tool-metrics").is_some());
    assert!(find_key(&tree_detail, "stats-tools-empty").is_some());

    // 403 GlobalScopeNotAllowed shows alert error and zero metrics.
    let rt_403 = render_dashboard(
        Dashboard {
            scope: Some(("http://127.0.0.1:9/".into(), "ws-1".into())),
            visible: true,
            scope_filter: StatsScope::Project,
            failure: Some(Failure::GlobalScopeNotAllowed),
            zone: Some("UTC".into()),
            ..Dashboard::default()
        },
        "en",
        720.0,
    );
    let tree_403 = rt_403.accessibility_json();
    let err = find_key(&tree_403, "stats-error").expect("403 alert");
    assert_eq!(err["role"], "alert");
    assert!(find_key(&tree_403, "stats-metrics").is_none());
}

#[test]
fn view_bounds_large_model_and_tool_lists_and_paginates_to_cap() {
    let to = 1_800_000_000_000u64;
    let query = StatsQuery {
        from: to - 7 * DAY,
        to,
        scope: StatsScope::Project,
        tools: ToolMode::Detail,
    };
    let mut rt = render_dashboard(
        Dashboard {
            scope: Some(("http://127.0.0.1:9/".into(), "ws-1".into())),
            visible: true,
            scope_filter: StatsScope::Project,
            tools: ToolMode::Detail,
            zone: Some("UTC".into()),
            snapshot: Some(large_snapshot(query, 250)),
            ..Dashboard::default()
        },
        "en",
        760.0,
    );

    let initial = rt.accessibility_json();
    let models_table = find_table(&initial, "By model").expect("models table");
    let tools_table = find_table(&initial, "Tools").expect("tools table");
    assert_eq!(count_role(models_table, "row-header"), LIST_PAGE_SIZE);
    assert_eq!(count_role(tools_table, "row-header"), LIST_PAGE_SIZE);
    assert!(find_key(&initial, "stats-models-more").is_some());
    assert!(find_key(&initial, "stats-tools-more").is_some());

    // Repeatedly expanding hits LIST_MAX_RENDERED (200) and never mounts all 250 rows.
    for _ in 0..12 {
        rt.state.show_more_models();
        rt.state.show_more_tools();
    }
    rt.frame(0.02);
    let capped = rt.accessibility_json();
    let models_capped = find_table(&capped, "By model").expect("models table");
    let tools_capped = find_table(&capped, "Tools").expect("tools table");
    assert_eq!(count_role(models_capped, "row-header"), LIST_MAX_RENDERED);
    assert_eq!(count_role(tools_capped, "row-header"), LIST_MAX_RENDERED);
    assert!(find_key(&capped, "stats-models-more").is_none());
    assert!(find_key(&capped, "stats-tools-more").is_none());
    assert!(find_key(&capped, "stats-models-less").is_some());
    assert!(find_key(&capped, "stats-tools-less").is_some());

    rt.state.show_less_models();
    rt.state.show_less_tools();
    rt.frame(0.02);
    let collapsed = rt.accessibility_json();
    assert_eq!(
        count_role(find_table(&collapsed, "By model").unwrap(), "row-header"),
        LIST_PAGE_SIZE
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn hide_cancels_filtered_flight_and_return_revalidates_without_workspace_leak() {
    use super::{Flight, FlightKind};
    use crate::settings::providers::Target;
    use codenomad_client::{TryRecvError, bounded, settings::stats::Proof};
    use std::sync::Arc;

    let target = Target::fixture_online();
    let wake: rune::Waker = Arc::new(|| {});
    let mut rt = render_dashboard(Dashboard::default(), "en", 720.0);

    // Mount active Stats, then switch to Project + Detail + past window.
    let anchor = 1_800_000_000_000u64;
    let query = StatsQuery {
        from: anchor - 14 * DAY,
        to: anchor - 7 * DAY,
        scope: StatsScope::Project,
        tools: ToolMode::Detail,
    };
    let (cancel, cancelled) = bounded(1);
    let mut cancel = Some(cancel);
    rt.update(|d, tx| {
        d.poll(Some(&target), true, &wake, 1.0, tx);
        d.select_scope(StatsScope::Project);
        d.select_tools(ToolMode::Detail);
        d.window_anchor_to = Some(anchor);
        d.window_offset = 1;
        let (_, replies) = bounded(2);
        d.busy = true;
        d.flight = Some(Flight {
            cancel: cancel.take().unwrap(),
            replies,
            observed: d.invalidation,
            fresh: false,
            rejected: false,
            proof: Proof::default(),
            kind: FlightKind::Filtered(query),
        });
        // Hiding Stats cancels the flight while preserving active filters and anchored window.
        assert!(d.poll(Some(&target), false, &wake, 2.0, tx));
    });
    assert_eq!(cancelled.try_recv(), Err(TryRecvError::Closed));
    assert!(!rt.state.busy);
    assert!(rt.state.flight.is_none());
    assert!(!rt.state.visible);
    assert!(!rt.state.restore);
    assert_eq!(rt.state.scope_filter, StatsScope::Project);
    assert_eq!(rt.state.tools, ToolMode::Detail);
    assert_eq!(rt.state.window_offset, 1);

    // Returning schedules revalidation of the active filtered view.
    rt.update(|d, tx| {
        assert!(d.poll(Some(&target), true, &wake, 3.0, tx));
    });
    assert!(rt.state.visible);
    assert!(rt.state.due.is_some());
    assert!(!rt.state.restore);

    // Switching workspace resets filters back to the default Service view.
    let other_backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let other_target = Target::fixture(other_backend, "ws-other", None);
    rt.update(|d, tx| {
        assert!(d.poll(Some(&other_target), true, &wake, 4.0, tx));
        d.suspend();
    });
    assert_eq!(rt.state.scope_filter, StatsScope::Service);
    assert_eq!(rt.state.tools, ToolMode::None);
    assert_eq!(rt.state.window_offset, 0);
}

#[test]
fn view_renders_rtl_hebrew_and_past_window_latest_action() {
    let anchor = 1_800_000_000_000u64;
    let query = StatsQuery {
        from: anchor - 14 * DAY,
        to: anchor - 7 * DAY,
        scope: StatsScope::Project,
        tools: ToolMode::Detail,
    };
    let rt = render_dashboard(
        Dashboard {
            scope: Some(("http://127.0.0.1:9/".into(), "ws-1".into())),
            visible: true,
            scope_filter: StatsScope::Project,
            tools: ToolMode::Detail,
            filtered_days: Some(7),
            window_offset: 1,
            window_anchor_to: Some(anchor),
            zone: Some("UTC".into()),
            snapshot: Some(large_snapshot(query, 2)),
            ..Dashboard::default()
        },
        "he",
        360.0,
    );
    let tree = rt.accessibility_json();
    assert!(find_key(&tree, "stats-period-prev").is_some());
    assert!(find_key(&tree, "stats-period-next").is_some());
    assert!(find_key(&tree, "stats-period-latest").is_some());
    assert!(find_key(&tree, "stats-tool-metrics").is_some());
}
