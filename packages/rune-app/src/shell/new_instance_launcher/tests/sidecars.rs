use super::super::*;
use super::{attested_backend, click, settle, workspace_runtime};
use crate::{backend::Backend, workspace::Tab};
use rune::Runtime;
use std::{
    thread,
    time::{Duration, Instant},
};

#[test]
fn running_sidecars_appear_in_recents_and_open_tabs() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, tx| {
        s.screen.launcher_mut().unwrap().connection = Some(attested_backend(r#"["sidecars"]"#));
        assert!(open(s, tx));
        crate::settings::poll(s, tx);
    });
    // Wait for the Docs row itself: the SideCar list can arrive before the settings reads, and
    // until those land the window draws only its bootstrap screen.
    let docs_row = |rt: &Runtime<State>| {
        filtered_entries(&rt.state)
            .0
            .iter()
            .position(|e| e.kind == RecentKind::SideCar && e.path == "docs")
            .filter(|index| rt.find(&item_key(*index)).is_some())
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    while docs_row(&rt).is_none() {
        assert!(
            Instant::now() < deadline,
            "running SideCar did not appear in recent tabs"
        );
        rt.update(|s, tx| {
            crate::settings::poll(s, tx);
        });
        settle(&mut rt);
        thread::yield_now();
    }
    let (entries, _) = filtered_entries(&rt.state);
    assert!(
        !entries
            .iter()
            .any(|e| e.kind == RecentKind::SideCar && e.path == "paused"),
        "stopped SideCar must not appear in quick recents"
    );
    let docs_index = entries
        .iter()
        .position(|e| e.kind == RecentKind::SideCar && e.path == "docs")
        .expect("docs sidecar row");
    // A saved server's tab never offers this computer's SideCars.
    rt.update(|s, _| {
        let launcher = s.screen.launcher_mut().unwrap();
        let profile = serde_json::from_value(serde_json::json!({
            "id": "srv-1", "name": "Studio", "baseUrl": "https://studio.invalid"
        }))
        .unwrap();
        let remote = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        launcher.saved_server = Some(crate::launcher::saved_server::Selection::fixture_connected(
            profile,
            remote,
            "srv-studio".into(),
        ));
        assert!(all_entries(s).iter().all(|e| e.kind != RecentKind::SideCar));
        s.screen.launcher_mut().unwrap().saved_server = None;
    });
    let tab_count = rt.state.workspace.as_ref().unwrap().snapshot().tabs.len();
    click(&mut rt, &item_key(docs_index));
    assert!(!is_open(&rt.state));
    let snapshot = rt.state.workspace.as_ref().unwrap().snapshot();
    assert_eq!(snapshot.tabs.len(), tab_count + 1);
    assert!(matches!(snapshot.tabs.last(), Some(Tab::SideCar(id)) if id == "docs"));
    assert!(crate::preview::is_active_sidecar(&rt.state));
}

#[test]
fn open_host_sidecars_excludes_remote_sidecars_and_marks_host_sidecar_open() {
    let mut rt = workspace_runtime(false);
    rt.update(|s, tx| {
        s.screen.launcher_mut().unwrap().connection = Some(attested_backend(r#"["sidecars"]"#));
        assert!(open(s, tx));
        crate::settings::poll(s, tx);
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        rt.update(|s, tx| {
            crate::settings::poll(s, tx);
        });
        settle(&mut rt);
        // The list and the host's permission probe can settle in either order.
        if all_entries(&rt.state)
            .iter()
            .any(|entry| entry.kind == RecentKind::SideCar && entry.path == "docs")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out loading sidecars from mock server"
        );
        thread::yield_now();
    }

    let remote_docs = codenomad_client::sidecars::SideCar {
        id: "docs".into(),
        name: "Docs".into(),
        port: 3000,
        insecure: false,
        prefix_mode: codenomad_client::sidecars::PrefixMode::Strip,
        status: codenomad_client::sidecars::SideCarStatus::Running,
        created_at: String::new(),
        updated_at: String::new(),
    };
    rt.update(|s, tx| {
        let remote_backend = Backend::unauthenticated("http://127.0.0.1:9999").unwrap();
        assert!(workspace::open_remote_sidecar_in_tab(
            s,
            remote_docs,
            remote_backend,
            tx
        ));
    });
    assert!(
        rt.state
            .workspace
            .as_ref()
            .unwrap()
            .open_host_sidecars()
            .next()
            .is_none(),
        "remote SideCar tab must not be reported by open_host_sidecars"
    );
    let docs_before = all_entries(&rt.state)
        .into_iter()
        .find(|e| e.kind == RecentKind::SideCar && e.path == "docs")
        .expect("running host SideCar docs should appear");
    assert_eq!(docs_before.open_tab_index, None);

    let mut host_tab_index = 0;
    rt.update(|s, tx| {
        workspace::open_sidecar_tab(s, "docs", tx);
        host_tab_index = s.workspace.as_ref().unwrap().active_index();
    });
    let open_host: Vec<(usize, &str)> = rt
        .state
        .workspace
        .as_ref()
        .unwrap()
        .open_host_sidecars()
        .collect();
    assert_eq!(open_host, vec![(host_tab_index, "docs")]);
    let docs_after = all_entries(&rt.state)
        .into_iter()
        .find(|e| e.kind == RecentKind::SideCar && e.path == "docs")
        .expect("running host SideCar docs should appear");
    assert_eq!(docs_after.open_tab_index, Some(host_tab_index));
}
