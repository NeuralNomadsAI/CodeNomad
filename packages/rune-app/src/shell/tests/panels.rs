use super::*;
use crate::{backend::Backend, files::test_http::Http, platform};
use codenomad_client::panel_scripts::Package;
use rune::Tx;
use serde_json::json;

#[test]
fn overflow_unmount_releases_preview_without_status_pill() {
    let mut s = init();
    fixture(&mut s);
    let mut rt = Runtime::new(s, english, (411.0, 900.0), Env::new(false, 1.0));
    rt.poll = Some(|s, _, tx| crate::shell::poll(s, tx));
    settle(&mut rt);
    assert!(!crate::preview::is_occluded(&rt.state));
    click(&mut rt, "session-header-actions-menu");
    assert!(rt.find("session-header-actions-popover").is_some());
    rt.set_viewport((500.0, 900.0), 1.0);
    settle(&mut rt);
    assert!(rt.find("session-header-actions-menu").is_none());
    assert!(!crate::preview::is_occluded(&rt.state));
}

#[test]
fn orientation_before_resize_preserves_portrait_with_ime() {
    let mut s = init();
    let mut tx = Tx::default();
    s.shell
        .measure_with_screen(1366.0, 1024.0, true, Some(false), &mut tx);
    s.shell
        .measure_with_screen(1366.0, 600.0, true, Some(false), &mut tx);
    assert!(s.shell.visible(0) && s.shell.visible(1));
    s.shell.test_orientation_pending = Some(Some(true));
    crate::shell::poll(&mut s, &mut tx);
    s.shell
        .measure_with_screen(1024.0, 600.0, true, Some(true), &mut tx);
    assert!(!s.shell.visible(0) && !s.shell.visible(1));
}

#[test]
fn poll_requests_a_frame_until_the_viewport_probe_first_measures() {
    let mut s = init();
    fixture(&mut s);
    let mut tx = Tx::default();
    crate::shell::poll(&mut s, &mut tx);
    assert!(
        tx.wakes.contains(&std::time::Duration::ZERO),
        "unmeasured shell poll must request the next frame: {:?}",
        tx.wakes
    );
}

#[test]
fn poll_stops_requesting_startup_wakes_after_the_cap() {
    let mut s = init();
    let mut requested = Vec::new();
    for _ in 0..10 {
        let mut tx = Tx::default();
        crate::shell::poll(&mut s, &mut tx);
        requested.push(tx.wakes.contains(&std::time::Duration::ZERO));
    }
    assert!(
        requested[..8].iter().all(|&asked| asked),
        "poll must request the next frame on the first 8 polls while unmeasured: {requested:?}"
    );
    assert!(
        !requested[8..].iter().any(|&asked| asked),
        "poll must stop requesting frames once the attempt cap is reached: {requested:?}"
    );
}

#[test]
fn poll_stops_requesting_frames_once_the_probe_has_measured() {
    let mut s = init();
    let mut tx = Tx::default();
    s.shell.measure(1400.0, 900.0, false, false, &mut tx);
    let mut tx = Tx::default();
    crate::shell::poll(&mut s, &mut tx);
    assert!(tx.wakes.is_empty(), "residual wakes: {:?}", tx.wakes);
}

#[test]
fn context_gauge_stays_full_above_input_limit() {
    let mut s = init();
    fixture(&mut s);
    let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("session"));
    agent.current = Some(json!({"id":"model","providerID":"fixture","limit":{"input":27}}));
    s.agent = Some(agent);
    s.messages.push(
        crate::history::decode_message(&json!({
            "id":"reply", "type":"assistant", "time":{"completed":1},
            "tokens":{"input":18,"output":10}, "content":[{"type":"text","text":"Reply"}]
        }))
        .unwrap()
        .into(),
    );
    let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(false, 1.0));
    settle(&mut rt);
    let tip = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("context-meter"))
        .unwrap()
        .help
        .unwrap();
    assert!(tip.contains("100%"), "{tip}");
}

fn package(name: &str) -> Package {
    Package {
        id: "fixture.shared".into(),
        name: name.into(),
        version: "1.0.0".into(),
        digest: format!("digest-{name}"),
        integration_id: Some(format!("fixture.{name}")),
        permissions: vec!["session.context".into()],
        api_version: 1,
        ..Default::default()
    }
}

fn mount_script(s: &mut State, backend: &Backend) {
    let mut pkg = package("demo");
    pkg.enabled = true;
    s.panel_scripts.attach(Some(backend));
    let script = r#"
            const cn = require("@codenomad");
            const ui = require("@rune/ui");
            module.exports = {
                badge() { return cn.context().wide ? "wide" : "narrow"; },
                render() { return ui.text("Demo"); }
            };
        "#;
    s.panel_scripts
        .start_for_test(&pkg, vec![("init.js".into(), script.into())], &s.wake);
    s.panel_scripts.active = Some(pkg.id);
    assert!(s.panel_scripts.covers_status());
}

#[test]
fn extension_context_tracks_compressed_dock_width() {
    let mut s = init();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "owned".into();
    mount_script(&mut s, &backend);
    let mut tx = Tx::default();
    for (width, expected) in [(1600.0, "wide"), (1000.0, "narrow")] {
        s.shell.measure(width, 900.0, false, false, &mut tx);
        assert!(s.shell.visible(1));
        crate::panel_scripts::poll(&mut s, 1.0, &mut tx);
        assert_eq!(
            s.panel_scripts.tab_badge("fixture.shared").as_deref(),
            Some(expected)
        );
    }
}

#[test]
fn selected_extension_suspends_status_plugin_reads() {
    let mut http = platform::block_on(Http::new());
    http.backend.session_directory = Some("/repo".into());
    let mut s = init();
    fixture(&mut s);
    let mut tx = Tx::default();
    s.shell.measure(1400.0, 900.0, false, false, &mut tx);
    s.status_services.bind(&http.backend);
    s.status_services.online(true);
    s.status_services.fold_mcp();
    s.status_services.background_shells.expanded = false;
    mount_script(&mut s, &http.backend);
    crate::shell::status_services::poll(&mut s, 1.0, &mut tx);
    assert!(!s.status_services.plugins.reading());
    s.panel_scripts.active = None;
    crate::shell::status_services::poll(&mut s, 2.0, &mut tx);
    assert!(s.status_services.plugins.reading());
}
