use super::{
    Dashboard, Failure, LIST_PAGE_SIZE,
    tests::{filtered_snapshot, proof},
    view,
};
use crate::strings::with_locale;
use codenomad_client::settings::stats::{DAY, Snapshot, StatsQuery, StatsScope, ToolMode};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, col, rune_json::Value};
use rune_theme_codenomad::layout::{self, Layout};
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

fn collect_row_headers(node: &Value, out: &mut Vec<String>) {
    if node["role"] == "row-header"
        && let Some(name) = node["name"].as_str()
    {
        out.push(name.to_owned());
    }
    if let Some(children) = node["children"].as_array() {
        for child in children {
            collect_row_headers(child, out);
        }
    }
}

fn focused_key(rt: &Runtime<Dashboard>) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|el| el.focused)
        .and_then(|el| el.key)
}

fn press_enter(rt: &mut Runtime<Dashboard>) {
    press(rt, Key::Enter);
}

fn press(rt: &mut Runtime<Dashboard>, key: Key) {
    let ev = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(ev.clone());
    rt.key_up(ev);
    rt.frame(0.02);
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

fn render_dashboard_frame(locale: &'static str, s: &Dashboard, cx: &mut Cx<Dashboard>) -> El {
    layout::render(cx, |cx| {
        with_locale(locale, || {
            let mut layers = Vec::new();
            let body = view(cx, s, &mut layers, |s: &mut Dashboard| Some(s));
            col().full_width().child(body).children(layers)
        })
    })
}

fn render_dashboard_en(s: &Dashboard, cx: &mut Cx<Dashboard>) -> El {
    render_dashboard_frame("en", s, cx)
}

fn render_dashboard_he(s: &Dashboard, cx: &mut Cx<Dashboard>) -> El {
    render_dashboard_frame("he", s, cx)
}

fn render_dashboard(dashboard: Dashboard, locale: &'static str, width: f32) -> Runtime<Dashboard> {
    let view_fn: fn(&Dashboard, &mut Cx<Dashboard>) -> El = match locale {
        "en" => render_dashboard_en,
        "he" => render_dashboard_he,
        other => panic!("unsupported test locale: {other}"),
    };
    let mut rt = Runtime::new(dashboard, view_fn, (width, 900.0), Env::new(false, 1.0));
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
fn keyboard_selection_stays_within_the_focused_filter() {
    let mut rt = render_dashboard(
        Dashboard {
            scope: Some(("http://127.0.0.1:9/".into(), "ws-1".into())),
            visible: true,
            ..Dashboard::default()
        },
        "en",
        720.0,
    );
    rt.update(|_, tx| tx.focus("stats-tools-0", true));
    rt.frame(0.02);
    press(&mut rt, Key::Right);
    assert_eq!(focused_key(&rt).as_deref(), Some("stats-tools-1"));
    assert_eq!(rt.state.tools, ToolMode::None);
    press_enter(&mut rt);
    assert_eq!(rt.state.tools, ToolMode::Summary);
    assert_eq!(rt.state.scope_filter, StatsScope::Service);
    rt.update(|_, tx| tx.focus("stats-scope-0", true));
    rt.frame(0.02);
    press(&mut rt, Key::Right);
    assert_eq!(focused_key(&rt).as_deref(), Some("stats-scope-1"));
    press_enter(&mut rt);
    assert_eq!(rt.state.scope_filter, StatsScope::Project);
    assert_eq!(rt.state.tools, ToolMode::Summary);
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
fn view_paginates_all_2000_models_and_tools_to_last_item_and_back_with_keyboard_focus() {
    let anchor = 1_800_000_000_000u64;
    let query = StatsQuery {
        from: anchor - 14 * DAY,
        to: anchor - 7 * DAY,
        scope: StatsScope::Project,
        tools: ToolMode::Detail,
    };
    let mut rt = render_dashboard(
        Dashboard {
            scope: Some(("http://127.0.0.1:9/".into(), "ws-1".into())),
            visible: true,
            scope_filter: StatsScope::Project,
            tools: ToolMode::Detail,
            filtered_days: Some(7),
            window_offset: 1,
            window_anchor_to: Some(anchor),
            zone: Some("UTC".into()),
            snapshot: Some(large_snapshot(query, 2_000)),
            ..Dashboard::default()
        },
        "en",
        760.0,
    );

    let initial = rt.accessibility_json();
    let mut model_rows = Vec::new();
    collect_row_headers(
        find_table(&initial, "By model").expect("models table"),
        &mut model_rows,
    );
    let mut tool_rows = Vec::new();
    collect_row_headers(
        find_table(&initial, "Tools").expect("tools table"),
        &mut tool_rows,
    );
    assert_eq!(model_rows.len(), LIST_PAGE_SIZE);
    assert_eq!(
        model_rows.first().map(String::as_str),
        Some("provider/model-0")
    );
    assert_eq!(
        model_rows.last().map(String::as_str),
        Some("provider/model-24")
    );
    assert_eq!(tool_rows.len(), LIST_PAGE_SIZE);
    assert_eq!(tool_rows.first().map(String::as_str), Some("tool-0"));
    assert_eq!(tool_rows.last().map(String::as_str), Some("tool-24"));

    // Keyboard activation of Last reaches the 2,000th item and transfers focus to enabled Previous.
    rt.update(|_, tx| tx.focus("stats-models-last", true));
    rt.frame(0.02);
    press_enter(&mut rt);
    assert_eq!(focused_key(&rt).as_deref(), Some("stats-models-prev"));

    rt.update(|_, tx| tx.focus("stats-tools-last", true));
    rt.frame(0.02);
    press_enter(&mut rt);
    assert_eq!(focused_key(&rt).as_deref(), Some("stats-tools-prev"));

    // Paging never resets active scope, tools filter, or anchored period window.
    assert_eq!(rt.state.scope_filter, StatsScope::Project);
    assert_eq!(rt.state.tools, ToolMode::Detail);
    assert_eq!(rt.state.window_offset, 1);
    assert_eq!(rt.state.window_anchor_to, Some(anchor));

    let last_tree = rt.accessibility_json();
    model_rows.clear();
    collect_row_headers(find_table(&last_tree, "By model").unwrap(), &mut model_rows);
    tool_rows.clear();
    collect_row_headers(find_table(&last_tree, "Tools").unwrap(), &mut tool_rows);
    assert_eq!(model_rows.len(), LIST_PAGE_SIZE);
    assert_eq!(
        model_rows.first().map(String::as_str),
        Some("provider/model-1975")
    );
    assert_eq!(
        model_rows.last().map(String::as_str),
        Some("provider/model-1999")
    );
    assert_eq!(tool_rows.len(), LIST_PAGE_SIZE);
    assert_eq!(tool_rows.first().map(String::as_str), Some("tool-1975"));
    assert_eq!(tool_rows.last().map(String::as_str), Some("tool-1999"));

    // Stepping Previous from the last page lands on 1950..1974 while keeping focus on Previous.
    rt.update(|_, tx| tx.focus("stats-models-prev", true));
    rt.frame(0.02);
    press_enter(&mut rt);
    let prev_tree = rt.accessibility_json();
    model_rows.clear();
    collect_row_headers(find_table(&prev_tree, "By model").unwrap(), &mut model_rows);
    assert_eq!(
        model_rows.first().map(String::as_str),
        Some("provider/model-1950")
    );
    assert_eq!(
        model_rows.last().map(String::as_str),
        Some("provider/model-1974")
    );

    // Keyboard activation of First returns to the start and moves focus to enabled Next.
    rt.update(|_, tx| tx.focus("stats-models-first", true));
    rt.frame(0.02);
    press_enter(&mut rt);
    assert_eq!(focused_key(&rt).as_deref(), Some("stats-models-next"));

    rt.update(|_, tx| tx.focus("stats-tools-first", true));
    rt.frame(0.02);
    press_enter(&mut rt);
    assert_eq!(focused_key(&rt).as_deref(), Some("stats-tools-next"));

    let back_tree = rt.accessibility_json();
    model_rows.clear();
    collect_row_headers(find_table(&back_tree, "By model").unwrap(), &mut model_rows);
    tool_rows.clear();
    collect_row_headers(find_table(&back_tree, "Tools").unwrap(), &mut tool_rows);
    assert_eq!(
        model_rows.first().map(String::as_str),
        Some("provider/model-0")
    );
    assert_eq!(tool_rows.first().map(String::as_str), Some("tool-0"));
}

#[test]
fn next_period_to_initial_window_keeps_anchor_and_latest_action_with_focus() {
    let anchor = 1_800_000_000_000u64;
    let query = StatsQuery {
        from: anchor - 14 * DAY,
        to: anchor - 7 * DAY,
        scope: StatsScope::Service,
        tools: ToolMode::None,
    };
    let mut rt = render_dashboard(
        Dashboard {
            scope: Some(("http://127.0.0.1:9/".into(), "ws-1".into())),
            visible: true,
            filtered_days: Some(7),
            window_offset: 1,
            window_anchor_to: Some(anchor),
            zone: Some("UTC".into()),
            snapshot: Some(filtered_snapshot(
                query,
                None,
                json!({"mode": "none"}),
                proof("owner", Some("root"), "live"),
            )),
            ..Dashboard::default()
        },
        "en",
        760.0,
    );

    rt.update(|_, tx| tx.focus("stats-period-next", true));
    rt.frame(0.02);
    press_enter(&mut rt);
    assert_eq!(rt.state.window_offset, 0);
    assert_eq!(rt.state.window_anchor_to, Some(anchor));
    assert!(!rt.state.is_default_view());
    assert_eq!(focused_key(&rt).as_deref(), Some("stats-period-latest"));
    assert!(find_key(&rt.accessibility_json(), "stats-period-latest").is_some());

    // Explicit Latest releases the anchor and transfers focus to Previous period.
    press_enter(&mut rt);
    assert_eq!(rt.state.window_offset, 0);
    assert_eq!(rt.state.window_anchor_to, None);
    assert!(rt.state.is_default_view());
    assert_eq!(focused_key(&rt).as_deref(), Some("stats-period-prev"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn hide_cancels_filtered_flight_and_return_revalidates_without_workspace_leak() {
    use super::{EVENT_DEBOUNCE, Flight, FlightKind};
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

    // Returning redraws immediately for control activation and schedules debounced revalidation.
    rt.update(|d, tx| {
        assert!(d.poll(Some(&target), true, &wake, 3.0, tx));
    });
    assert!(rt.state.visible);
    assert!(rt.state.due.is_some());
    assert_eq!(rt.state.due, Some(3.0 + EVENT_DEBOUNCE));
    assert!(!rt.state.busy);
    assert!(rt.state.flight.is_none());
    assert!(!rt.state.restore);

    // A second poll before the debounce deadline keeps the scheduled read without repainting again.
    rt.update(|d, tx| {
        assert!(!d.poll(Some(&target), true, &wake, 3.0 + EVENT_DEBOUNCE / 2.0, tx));
    });
    assert!(rt.state.visible);
    assert_eq!(rt.state.due, Some(3.0 + EVENT_DEBOUNCE));
    assert!(!rt.state.busy);
    assert!(rt.state.flight.is_none());

    // Switching workspace resets filters back to the default Service view.
    let other_backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let other_target = Target::fixture(other_backend, "ws-other", None);
    rt.update(|d, tx| {
        assert!(d.poll(Some(&other_target), true, &wake, 4.0, tx));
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
