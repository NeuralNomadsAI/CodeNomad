use super::{missions::next_request, *};
use crate::settings::view;

mod authority_and_location;
mod config_serialization;
mod depth_audit;

pub(super) fn depth_snapshot_json(directory: &str, depth: Option<u64>, expectation: &str) -> Value {
    json!({
        "location": { "directory": directory },
        "capability": { "minimum": 1, "maximum": 5, "default": 2 },
        "effectiveDepth": depth.unwrap_or(2),
        "nesting": { "effect": "allow", "hidden": false },
        "origin": format!("{directory}/opencode.jsonc"),
        "project": {
            "path": format!("{directory}/opencode.jsonc"),
            "depth": depth,
            "expectation": expectation,
            "nestingSkipped": false,
            "emptyExperimental": false
        }
    })
}

pub(super) async fn drain_location_catalog_and_depth(
    listener: &TcpListener,
    rt: &mut rune::Runtime<view::Window>,
    expected_dir: &str,
    encoded_dir: &str,
    depth: Option<u64>,
    expectation: &str,
    expect_session_lookup: bool,
) {
    let mut got_session = !expect_session_lookup;
    let mut got_catalog = 0usize;
    let mut got_depth = false;
    while !(got_session && got_catalog == 3 && got_depth) {
        let req = next_request(listener, rt).await;
        let url = req.first.split_whitespace().nth(1).unwrap();
        if url == "/workspaces/captured/instance/api/session/session" {
            assert!(
                !got_session,
                "unexpected duplicate session lookup: {}",
                req.first
            );
            got_session = true;
            req.reply(
                200,
                json!({"data":{"id":"session","location":{"directory":expected_dir}}}),
            )
            .await;
        } else if url == format!("/api/workspaces/captured/subagent-depth?directory={encoded_dir}")
        {
            got_depth = true;
            req.reply(200, depth_snapshot_json(expected_dir, depth, expectation))
                .await;
        } else if url.starts_with("/workspaces/captured/instance/api/")
            && url.contains(&format!("location%5Bdirectory%5D={encoded_dir}"))
        {
            got_catalog += 1;
            req.reply(
                200,
                json!({"location":{"directory":expected_dir},"data":[]}),
            )
            .await;
        } else {
            panic!("unexpected request for {expected_dir}: {}", req.first);
        }
    }
}
