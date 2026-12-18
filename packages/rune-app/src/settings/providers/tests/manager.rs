mod accounts_and_location;
mod audit;
mod authority_and_hidden_tab;
mod connect_modal;
mod oauth_flows;

use super::super::*;
use crate::{files::test_http::Http, platform, strings::t};
use rune::{Env, Runtime, col};
use rune_theme_codenomad::layout::{self, Layout};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

struct Harness {
    target: Target,
    catalog: Catalog,
    wake: rune::Waker,
}

impl Harness {
    fn new(backend: Backend) -> Self {
        let mut s = crate::init();
        let mut b = backend;
        b.workspace = "ws1".into();
        b.session = "ses1".into();
        let target = Target {
            backend: b,
            workspace: "ws1".into(),
            session: Some("ses1".into()),
            owned_tab: false,
            revision: 0,
            mission_catalog: 0,
            location_epoch: 0,
            observed: None,
            observed_location_revision: 0,
            observed_upstream_healthy: true,
            authority: 0,
            native_authority: 0,
            online: true,
            native_online: true,
            stats: [0; 2],
            stats_status: None,
            integrations: 0,
            integrations_session: 0,
        };
        let wake = std::mem::replace(&mut s.wake, Arc::new(|| {}));
        Self {
            target,
            catalog: Catalog::default(),
            wake,
        }
    }
}

fn harness_view(h: &Harness, cx: &mut rune::Cx<Harness>) -> El {
    layout::with_source_palette(|| {
        layout::render(cx, |_| {
            let mut layers = Vec::new();
            let body = content(
                &h.catalog,
                h.target.online(),
                &mut layers,
                |h: &mut Harness| &mut h.catalog,
                None,
            );
            col()
                .full_width()
                .full_height()
                .child(body)
                .children(layers)
        })
    })
}

fn make_rt(backend: Backend) -> Runtime<Harness> {
    let mut rt = Runtime::new(
        Harness::new(backend),
        harness_view,
        (760.0, 960.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt
}

fn tick(rt: &mut Runtime<Harness>, now: f64) -> bool {
    tick_with_visibility(rt, now, true)
}

fn tick_with_visibility(rt: &mut Runtime<Harness>, now: f64, visible: bool) -> bool {
    let mut changed = false;
    rt.update(|h, tx| {
        changed = h.catalog.poll(
            Some(&h.target),
            now,
            Some(&h.wake),
            tx,
            visible,
            |h: &mut Harness| &mut h.catalog,
        );
    });
    rt.frame(now);
    changed
}

fn click(rt: &mut Runtime<Harness>, key: &str, now: f64) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("missing element {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(now);
}

fn is_focused(rt: &Runtime<Harness>, key: &str) -> bool {
    rt.elements()
        .iter()
        .any(|e| e.focused && e.key.as_deref() == Some(key))
}

fn has_focused_descendant(node: &rune::rune_json::Value) -> bool {
    if node["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|s| s == "focused"))
    {
        return true;
    }
    node["children"]
        .as_array()
        .is_some_and(|children| children.iter().any(has_focused_descendant))
}

fn node<'a>(tree: &'a rune::rune_json::Value, key: &str) -> Option<&'a rune::rune_json::Value> {
    if tree["key"].as_str() == Some(key) {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn poll_until(rt: &mut Runtime<Harness>, now: f64, cond: impl Fn(&Harness) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let _ = tick(rt, now);
        if cond(&rt.state) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for manager");
        std::thread::sleep(Duration::from_millis(5));
    }
}

async fn reply_catalog(
    http: &Http,
    integrations: Value,
    providers: Value,
    models: Value,
    account_selection: Option<(&str, Value)>,
) {
    let dir = "/repo/a";
    let session = http.accept().await;
    assert!(
        session
            .header
            .starts_with("GET /workspaces/ws1/instance/api/session/ses1 "),
        "{}",
        session.header
    );
    session
        .reply(
            200,
            json!({ "data": { "id": "ses1", "location": { "directory": dir } } }),
        )
        .await;

    for _ in 0..4 {
        let req = http.accept().await;
        let path = req.header.split_whitespace().nth(1).unwrap();
        let data = if path.contains("/websearch/provider?") {
            json!([])
        } else if path.contains("/integration?") {
            integrations.clone()
        } else if path.contains("/provider?") {
            providers.clone()
        } else {
            assert!(path.contains("/model?"), "{path}");
            models.clone()
        };
        req.reply(
            200,
            json!({ "location": { "directory": dir }, "data": data }),
        )
        .await;
    }

    if let Some((expected_integration, selection)) = account_selection {
        let meta = http.accept().await;
        assert!(meta.header.starts_with("GET /api/meta "), "{}", meta.header);
        meta.reply(200, json!({ "capabilities": ["integrations"] }))
            .await;
        let acc = http.accept().await;
        assert!(
            acc.header.starts_with(&format!(
                "GET /api/workspaces/ws1/provider-accounts/{expected_integration}?"
            )),
            "{}",
            acc.header
        );
        acc.reply(200, selection).await;
    }
}
