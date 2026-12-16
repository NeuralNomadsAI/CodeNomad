use super::PluginsPanel;
use crate::{files::test_http::Http, platform};
use codenomad_client::plugins::{
    self, ActivationControl, ActivationResult, ControlTarget, Scope, ScopeRuleState, Snapshot,
};
use rune::Tx;
use serde_json::json;
use std::time::{Duration, Instant};

const REV_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REV_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn missions_snapshot_json(dir: &str, enabled: bool, rev: &str) -> serde_json::Value {
    let state = if enabled { "enabled" } else { "disabled" };
    json!({
        "location": { "directory": dir },
        "targets": [
            {
                "scope": "global",
                "path": "/home/u/.config/opencode/opencode.json",
                "exists": true,
                "expectedRevision": rev
            }
        ],
        "runtime": [],
        "configured": { "rules": [], "sources": [] },
        "controls": [
            {
                "id": plugins::MISSIONS_PLUGIN_ID,
                "builtin": false,
                "orphan": false,
                "managedBy": "codenomad",
                "effective": state,
                "global": state,
                "project": "default"
            }
        ]
    })
}

fn missions_snapshot(dir: &str, enabled: bool, rev: &str) -> Snapshot {
    let state = if enabled {
        ScopeRuleState::Enabled
    } else {
        ScopeRuleState::Disabled
    };
    Snapshot {
        directory: dir.to_owned(),
        controls_available: true,
        runtime: Vec::new(),
        configured_rules: Vec::new(),
        configured_sources: Vec::new(),
        controls: vec![ActivationControl {
            id: plugins::MISSIONS_PLUGIN_ID.to_owned(),
            builtin: false,
            orphan: false,
            managed_by_codenomad: true,
            effective: state,
            global: state,
            project: ScopeRuleState::Default,
            controlling_rule: None,
            runtime: None,
        }],
        targets: vec![ControlTarget {
            scope: Scope::Global,
            path: "/home/u/.config/opencode/opencode.json".to_owned(),
            exists: true,
            expected_revision: Some(rev.to_owned()),
        }],
    }
}

#[test]
fn apply_missions_activation_cancels_inflight_get_and_respects_write_unconfirmed() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo".into());

        let reads = platform::reads::Reads::default();
        let wake: rune::Waker = std::sync::Arc::new(|| {});
        let mut tx = Tx::default();
        let mut panel = PluginsPanel::default();
        panel.bind(&backend);
        panel.online(true);
        panel.show(true);

        // 1. Complete initial GET so snapshot holds REV_A with Missions enabled and write_unconfirmed == false.
        assert!(panel.poll(1.0, &reads, &wake, &mut tx));
        let initial_get = http.accept().await;
        assert!(
            initial_get
                .header
                .starts_with("GET /api/workspaces/owned/plugin-controls?directory=%2Frepo ")
        );
        initial_get
            .reply(200, missions_snapshot_json("/repo", true, REV_A))
            .await;

        let deadline = Instant::now() + Duration::from_secs(3);
        while panel.snapshot.is_none() {
            let _ = panel.poll(1.1, &reads, &wake, &mut tx);
            assert!(
                Instant::now() < deadline,
                "initial plugin snapshot timed out"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(!panel.write_unconfirmed);
        assert_eq!(
            panel.snapshot.as_ref().unwrap().targets[0]
                .expected_revision
                .as_deref(),
            Some(REV_A)
        );

        // 2. Start a concurrent GET (simulating switching back to Status while Missions PATCH is in flight).
        panel.show(false);
        panel.show(true);
        assert!(panel.poll(2.0, &reads, &wake, &mut tx));
        assert!(panel.read.is_some());
        assert!(!panel.dirty);
        let stale_get = http.accept().await;
        assert!(
            stale_get
                .header
                .starts_with("GET /api/workspaces/owned/plugin-controls?directory=%2Frepo ")
        );

        // 3. Missions PATCH settles before the pre-PATCH GET finishes.
        panel.apply_missions_activation(
            &backend,
            false,
            Ok(ActivationResult {
                snapshot: missions_snapshot("/repo", false, REV_B),
                reload_pending: false,
            }),
        );
        assert!(
            panel.read.is_none(),
            "apply_missions_activation must cancel pre-settlement in-flight read"
        );
        assert_eq!(
            panel.snapshot.as_ref().unwrap().targets[0]
                .expected_revision
                .as_deref(),
            Some(REV_B)
        );
        assert_eq!(
            panel.snapshot.as_ref().unwrap().controls[0].effective,
            ScopeRuleState::Disabled
        );

        // 4. Stale pre-PATCH GET now replies with REV_A / enabled -> must NOT overwrite REV_B / disabled.
        // The cancelled client socket may already be closed, so ignore write-side EOF/reset.
        let _ = stale_get
            .try_reply(200, missions_snapshot_json("/repo", true, REV_A))
            .await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        let _ = panel.poll(2.1, &reads, &wake, &mut tx);
        assert_eq!(
            panel.snapshot.as_ref().unwrap().targets[0]
                .expected_revision
                .as_deref(),
            Some(REV_B)
        );
        assert_eq!(
            panel.snapshot.as_ref().unwrap().controls[0].effective,
            ScopeRuleState::Disabled
        );

        // 5. When write_unconfirmed is already set, apply_missions_activation must fall through to dirty=true
        //    without stranding write_unconfirmed or replacing snapshot directly.
        panel.write_unconfirmed = true;
        panel.dirty = false;
        panel.apply_missions_activation(
            &backend,
            true,
            Ok(ActivationResult {
                snapshot: missions_snapshot("/repo", true, REV_A),
                reload_pending: false,
            }),
        );
        assert!(panel.dirty);
        assert!(panel.write_unconfirmed);
        assert_eq!(
            panel.snapshot.as_ref().unwrap().targets[0]
                .expected_revision
                .as_deref(),
            Some(REV_B)
        );
    });
}
