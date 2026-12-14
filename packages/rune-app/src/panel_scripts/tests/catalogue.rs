use super::*;

#[test]
fn reviewing_a_filtered_offer_keeps_the_selected_plugin_and_digest() {
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "header-windows".into();
    s.panel_scripts.attach(Some(&backend));
    s.panel_scripts.listed = true;
    s.status_services.customize.popover_open = true;
    s.panel_scripts.section_open = true;
    let offer = |name: &str| Package {
        id: "demo.shared".into(),
        name: name.into(),
        version: "1.0.0".into(),
        integration_id: Some(format!("vendor.{name}")),
        digest: format!("digest-{name}"),
        permissions: vec!["session.context".into()],
        ..Package::default()
    };
    let mut selected = offer("second");
    selected.description = "shared notebook".into();
    s.panel_scripts.catalogue = Catalogue::Listed(vec![offer("first"), selected.clone()]);
    let mut rt = rune::Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1400.0, 1200.0),
        rune::Env::new(false, 1.0),
    );
    for query in ["second", "notebook"] {
        rt.update(|s, _| {
            s.panel_scripts.close_review();
            s.panel_scripts.query = rune::TextEdit::new(query);
        });
        for _ in 0..6 {
            rt.frame(1.0 / 60.0);
        }
        let (x, y) = rt.find("install").expect("the filtered offer is visible");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        let reviewed = rt.state.panel_scripts.reviewed.as_ref().unwrap();
        assert_eq!(reviewed.integration_id, selected.integration_id);
        assert_eq!(reviewed.digest, selected.digest);
    }
}

#[test]
fn project_without_a_session_receives_note_changes_from_the_catalogue_stream() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        let mut launcher = crate::launcher::Launcher::fixture();
        let mut root = http.backend.clone();
        root.workspace.clear();
        root.session.clear();
        let (watch, task) =
            codenomad_client::stream::CatalogueWatch::new(root.clone(), s.wake.clone());
        launcher.catalogue_watch = Some(watch);
        launcher.connection = Some(root);
        launcher.project = Some(crate::catalog::Project {
            id: http.backend.workspace.clone(),
            path: "/project".into(),
            temporary: false,
        });
        launcher.authentication_required = false;
        s.panel_scripts.attach(launcher.project_backend().as_ref());
        s.screen = crate::Screen::Launcher(Box::new(launcher));
        let package = Package {
            id: "demo.docs".into(),
            enabled: true,
            permissions: vec![
                "session.context".into(),
                "panel.notes".into(),
                "plugin.data".into(),
            ],
            ..Package::default()
        };
        let js = r#"
            const cn = require("@codenomad");
            let notes = 0, plugins = 0;
            cn.notes.changed.Connect(() => notes++);
            cn.plugin.changed.Connect(() => plugins++);
            module.exports = { seen() { return `${notes}:${plugins}`; }, render() { return null; } };
        "#;
        s.panel_scripts
            .start_for_test(&package, vec![("init.js".into(), js.into())], &s.wake);
        s.panel_scripts.active = Some(package.id);
        platform::spawn(task);
        let mut stream = http.accept().await;
        assert!(stream.header.starts_with("GET /api/events"));
        // The global plugin notification is a barrier on the same SSE stream.
        stream.send_open(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
            b"data: {\"type\":\"server.connected\"}\n\n\
              data: {\"type\":\"storage.stateChanged\",\"owner\":\"panelScriptNotes\",\"value\":{\"id\":\"demo.docs\"}}\n\n\
              data: {\"type\":\"storage.stateChanged\",\"owner\":\"panelPluginData\",\"value\":{\"pluginId\":\"demo.docs\",\"scope\":\"global\"}}\n\n",
        ).await;
        let seen = wait(async {
            loop {
                crate::launcher::poll(&mut s, &mut Tx::default());
                let panel = &s.panel_scripts.active_panel().unwrap().panel;
                panel.script().poll(1.0, &mut Tx::default());
                let counts = panel.script().query("seen", []).unwrap();
                if counts.as_str().unwrap().ends_with(":1") {
                    return counts;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(seen.as_str(), Some("1:1"));
    });
}
