use super::super::*;

#[test]
fn two_tabs_with_the_same_sidecar_have_independent_activation() {
    let mut s = draft_state();
    let ui = s.workspace.as_mut().unwrap();
    ui.entries = vec![
        entry("tab-0".into(), Tab::SideCar("sidecar".into())),
        entry("tab-1".into(), Tab::SideCar("sidecar".into())),
    ];
    ui.sidecar_activation = Some(("tab-0".into(), true));
    let mut rt = runtime(s);
    rt.update(|s, tx| select(s, "tab-1", tx));
    let ui = rt.state.workspace.as_ref().unwrap();
    assert_eq!(ui.active_key(), "tab-1");
    assert_eq!(ui.sidecar_activation, Some(("tab-1".into(), false)));
}

#[test]
fn opening_sidecar_replaces_blank_appends_over_workspace_and_never_bleeds_across_tabs() {
    use codenomad_client::sidecars::{PrefixMode, SideCar, SideCarStatus};

    fn fixture_sidecar(id: &str, name: &str) -> SideCar {
        SideCar {
            id: id.into(),
            name: name.into(),
            port: 4000,
            insecure: true,
            prefix_mode: PrefixMode::Strip,
            status: SideCarStatus::Running,
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
        }
    }

    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();

    // 1. From Home (active Tab::Blank), opening a SideCar replaces the Blank tab in place.
    let mut s = draft_state();
    s.workspace.as_mut().unwrap().entries = vec![entry("tab-0".into(), Tab::Blank)];
    s.screen.launcher_mut().unwrap().connection = Some(backend.clone());
    let mut rt = runtime(s);
    rt.update(|s, tx| {
        assert!(crate::workspace::state::tabs::open_sidecar_in_tab(
            s,
            fixture_sidecar("docs", "Docs"),
            None,
            tx,
        ));
    });
    {
        let ui = rt.state.workspace.as_ref().unwrap();
        assert_eq!(ui.entries.len(), 1);
        assert!(matches!(&ui.entries[0].saved, Tab::SideCar(id) if id == "docs"));
        assert!(crate::preview::is_active_sidecar(&rt.state));
    }

    // 2. Opening a new blank tab or switching away closes the SideCar so it never covers other tabs.
    rt.update(new_tab);
    assert!(!crate::preview::is_active_sidecar(&rt.state));
    assert!(!crate::preview::has_sidecar_preview(&rt.state));
    assert!(matches!(
        rt.state.workspace.as_ref().unwrap().entries[1].saved,
        Tab::Blank
    ));

    // 3. Defense-in-depth: an orphaned active_sidecar on a non-SideCar tab is never shown or synced.
    rt.update(|s, _| {
        s.preview.active_sidecar = Some(crate::preview::SideCarPreview::new(
            fixture_sidecar("docs", "Docs"),
            backend.clone(),
            false,
        ));
        s.preview.viewport_bounds = Some([0.0, 40.0, 800.0, 600.0]);
        crate::preview::sync(s);
    });
    assert!(!crate::preview::is_active_sidecar(&rt.state));
    assert!(!rt.state.preview.last_visible_for_test);

    // 4. Opening a SideCar from Settings while on a Workspace tab appends a new SideCar tab.
    rt.update(|s, tx| {
        let ui = s.workspace.as_mut().unwrap();
        ui.entries[1].saved = Tab::Workspace(workspace("sess-1", "/repo"));
        assert!(crate::workspace::state::tabs::open_sidecar_in_tab(
            s,
            fixture_sidecar("storybook", "Storybook"),
            Some(backend.clone()),
            tx,
        ));
    });
    {
        let ui = rt.state.workspace.as_ref().unwrap();
        assert_eq!(ui.entries.len(), 3);
        assert_eq!(ui.active, 2);
        assert!(matches!(&ui.entries[2].saved, Tab::SideCar(id) if id == "storybook"));
        assert!(crate::preview::is_active_sidecar(&rt.state));
    }

    // 5. Opening a project while on a SideCar tab creates a new tab instead of overwriting it.
    rt.update(|s, tx| {
        assert!(crate::workspace::prepare_open(s, tx));
    });
    {
        let ui = rt.state.workspace.as_ref().unwrap();
        assert_eq!(ui.entries.len(), 4);
        assert_eq!(ui.active, 3);
        assert!(matches!(&ui.entries[2].saved, Tab::SideCar(id) if id == "storybook"));
        assert!(matches!(&ui.entries[3].saved, Tab::Blank));
        assert!(!crate::preview::is_active_sidecar(&rt.state));
    }

    // 6. Clicking the SideCar toolbar close button closes the active SideCar tab itself.
    rt.update(|s, tx| {
        select(s, "tab-2", tx);
        s.preview.active_sidecar = Some(crate::preview::SideCarPreview::new(
            fixture_sidecar("storybook", "Storybook"),
            backend.clone(),
            false,
        ));
        crate::preview::close_active(s, tx);
    });
    {
        let ui = rt.state.workspace.as_ref().unwrap();
        assert!(
            !ui.entries
                .iter()
                .any(|e| matches!(&e.saved, Tab::SideCar(id) if id == "storybook")),
            "closing active SideCar must close its tab"
        );
        assert!(!crate::preview::is_active_sidecar(&rt.state));
    }

    // 7. A removal from any stream closes the SideCar's remaining tabs once the host's list
    // drops it; tabs of SideCars it still lists stay.
    rt.update(|s, tx| {
        crate::settings::seed_host_sidecars_for_test(
            s,
            vec![
                fixture_sidecar("docs", "Docs"),
                fixture_sidecar("storybook", "Storybook"),
            ],
        );
        crate::workspace::open_sidecar_tab(s, "storybook", tx);
        assert!(!crate::workspace::state::tabs::close_unlisted_sidecar_tabs(
            s, tx
        ));
        crate::settings::apply_sidecar_event(
            s,
            None,
            codenomad_client::transport::WorkspaceEvent::SidecarRemoved { id: "docs".into() },
        );
        assert!(crate::workspace::state::tabs::close_unlisted_sidecar_tabs(
            s, tx
        ));
    });
    let ui = rt.state.workspace.as_ref().unwrap();
    assert!(
        !ui.entries
            .iter()
            .any(|e| matches!(&e.saved, Tab::SideCar(id) if id == "docs"))
    );
    assert!(
        ui.entries
            .iter()
            .any(|e| matches!(&e.saved, Tab::SideCar(id) if id == "storybook"))
    );
}

#[test]
fn a_restored_tab_of_a_deleted_sidecar_closes_once_the_host_list_loads() {
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    let mut s = draft_state();
    s.screen.launcher_mut().unwrap().connection = Some(backend);
    s.workspace.as_mut().unwrap().entries = vec![
        entry("tab-0".into(), Tab::Blank),
        entry("tab-1".into(), Tab::SideCar("deleted".into())),
    ];
    s.workspace.as_mut().unwrap().active = 1;
    let mut rt = runtime(s);
    rt.update(|s, tx| {
        // Before a successful read, the tab stays: the SideCar may still exist.
        assert!(!crate::workspace::state::tabs::close_unlisted_sidecar_tabs(
            s, tx
        ));
        crate::settings::seed_host_sidecars_for_test(s, Vec::new());
        assert!(crate::workspace::state::tabs::close_unlisted_sidecar_tabs(
            s, tx
        ));
    });
    let ui = rt.state.workspace.as_ref().unwrap();
    assert_eq!(ui.entries.len(), 1);
    assert_eq!(ui.active_key(), "tab-0");
}
