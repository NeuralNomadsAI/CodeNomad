use super::*;
use rune::{Cx, El, Tx, col};
use rune_theme_codenomad::{
    layout::{self, Layout},
    status_panel,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

mod a11y_and_modals;
mod folding_and_location;
mod integrations;
mod pending_installs_and_removal;
mod plugins_mutations;
mod reconnect_and_recovery;
mod reload_backoff;

const REV_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REV_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn render(s: &State, cx: &mut Cx<State>) -> El {
    layout::render(cx, |_| {
        let (content, overlays) = status_panel::collect_overlays(&Default::default(), || {
            col().full_width().full_height().children(view(s))
        });
        layout::with_overlays(content, overlays)
    })
}

fn init_folded() -> State {
    let mut s = crate::init();
    s.status_services.mcp.expanded = false;
    s.status_services.plugins.expanded = false;
    s
}

fn poll_at(s: &mut State, now: f64) -> bool {
    let mut tx = Tx::default();
    let mcp = s.status_services.mcp.poll(now, &s.reads, &s.wake, &mut tx);
    let plugins = s
        .status_services
        .plugins
        .poll(now, &s.reads, &s.wake, &mut tx);
    mcp || plugins
}

fn poll_until(s: &mut State, now: f64, cond: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let _ = poll_at(s, now);
        if cond(s) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for status_services state"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn sample_controls_snapshot(
    dir: &str,
    project_enabled: bool,
    outdated: bool,
    rev: Option<&str>,
) -> Value {
    let runtime_entry = json!({
        "key": "acme-plugin",
        "id": "acme-plugin",
        "source": {
            "type": "package",
            "target": "@acme/plugin",
            "version": "1.0.0",
            "outdated": outdated
        },
        "features": { "server": true },
        "state": { "status": "active" }
    });
    let target = |scope: &str, path: String| {
        let mut obj = json!({ "scope": scope, "path": path, "exists": true });
        if let Some(r) = rev {
            obj["expectedRevision"] = json!(r);
        }
        obj
    };
    let mut src = json!({
        "scope": "global",
        "path": "/home/u/.config/opencode/opencode.json",
        "target": "@acme/plugin",
        "entryIndex": 0,
        "hasOptions": false,
        "pluginId": "acme-plugin"
    });
    if let Some(r) = rev {
        src["expectedRevision"] = json!(r);
    }
    json!({
        "location": { "directory": dir },
        "targets": [
            target("global", "/home/u/.config/opencode/opencode.json".into()),
            target("project", format!("{dir}/opencode.json"))
        ],
        "runtime": [runtime_entry],
        "configured": { "rules": [], "sources": [src] },
        "controls": [
            {
                "id": "acme-plugin",
                "builtin": false,
                "orphan": false,
                "effective": "enabled",
                "global": "enabled",
                "project": if project_enabled { "enabled" } else { "default" },
                "runtime": runtime_entry
            }
        ]
    })
}

fn node<'a>(tree: &'a rune::rune_json::Value, key: &str) -> Option<&'a rune::rune_json::Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}
