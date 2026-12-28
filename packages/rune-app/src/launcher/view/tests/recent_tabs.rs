use super::*;

#[test]
fn recent_tabs_header_exposes_the_server_name_on_its_icon() {
    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "recentFolders": [{"path": "/only-on-host"}],
                "remoteServers": [
                    {
                        "id": "srv-studio",
                        "name": "Studio",
                        "baseUrl": "https://studio.local:9899",
                        "skipTlsVerify": false
                    }
                ]
            }),
        );
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        // Local This computer keeps icon-only Recent tabs header.
        assert!(
            rt.elements()
                .iter()
                .all(|el| el.key.as_deref() != Some("recent-source-name")),
            "local Home must keep icon-only Recent tabs source indicator"
        );

        // Switching to a saved server changes the recent list and the accessible icon.
        assert!(rt.find(&recent::recent_row_key("/only-on-host")).is_some());
        let profile = settings::remote_servers_snapshot(&rt.state).remove(0);
        rt.update(|s, _| {
            let l = s.screen.launcher_mut().unwrap();
            let server = launcher::saved_server::Selection::fixture_connected(
                profile,
                holding_backend(),
                "srv-remote".into(),
            );
            *server.recent_folders.lock().unwrap() = launcher::remote_recents::snapshot(
                serde_json::json!({"recentFolders":[{"path": "/opened-on-phone", "projectName": "Studio project"}]}),
            );
            launcher::saved_server::activate(l, Some(server));
        });
        rt.frame(0.02);
        assert!(
            rt.find(&recent::recent_row_key("/opened-on-phone"))
                .is_some()
        );
        let entries = recent::collect_recent_entries(&rt.state);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "/opened-on-phone");
        assert_eq!(entries[0].display_name, "Studio project");
        assert!(entries[0].open_tab_key.is_none());
        let elements = rt.elements();
        assert!(
            elements
                .iter()
                .all(|el| el.key.as_deref() != Some("recent-source-name"))
        );
        assert!(
            elements
                .iter()
                .any(|el| el.key.as_deref() == Some("saved-server-info")
                    && el.label.as_deref() == Some("Studio"))
        );
    });
}

#[test]
fn recent_tabs_separate_opening_device_and_destination() {
    use launcher::device_tabs::key;
    let mut s = connected_home_state();
    let phone = "01234567-1234-4321-8000-0123456789ab";
    let folder = "/srv/shared";
    let remote = key("studio", "other", folder, false);
    let local = key("", "srv-1", folder, false);
    settings::fixture_state(
        &mut s,
        serde_json::json!({
            "recentFolders": [{"path": folder, "lastAccessed": 1}],
            "remoteServers": [{"id":"studio", "name":"Studio", "baseUrl":"https://studio.example:9898", "skipTlsVerify":false}],
            "deviceTabs": {
                "computer":{"rows":{(remote.clone()):{"key":remote,"profile":"studio","server":"other","path":folder,"time":2,"sidecar":false}}},
                (phone):{"os":"web","deviceName":"Linux · Chrome","open":[{"key":local,"server":"srv-1","profile":"","path":folder,"sidecar":false,"name":"Mobile"}]}
            }
        }),
    );
    let pc = recent::collect_recent_entries(&s);
    assert_eq!(pc.len(), 2);
    assert_ne!(pc[0].row_key(), pc[1].row_key());
    assert!(
        !pc[0].can_seed_clone(),
        "a saved-server path cannot seed a local clone"
    );
    assert!(pc[1].can_seed_clone());
    assert!(matches!(&pc[0].kind, recent::RecentKind::Device(target) if target.profile=="studio"));
    let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
    rt.frame(0.0);
    // A home phone stays reachable when browsing another server. Its paths must
    // still resolve against the primary host, even if the other server has no phones.
    let profile = settings::remote_servers_snapshot(&rt.state).remove(0);
    rt.update(|s, _| {
        let server = launcher::saved_server::Selection::fixture_connected(
            profile,
            holding_backend(),
            "other".into(),
        );
        launcher::saved_server::activate(s.screen.launcher_mut().unwrap(), Some(server));
    });
    rt.frame(0.02);
    let (x, y) = rt.find(&format!("launcher-device-{phone}")).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    let rows = recent::collect_recent_entries(&rt.state);
    assert!(rt.state.screen.launcher().unwrap().saved_server.is_none());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].display_name, "Mobile");
    assert!(rows[0].open_elsewhere);
    assert!(rows[0].open_tab_key.is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn remote_open_records_only_on_the_opening_computer() {
    crate::platform::block_on(async {
        let host = crate::files::test_http::Http::new().await;
        let remote = crate::files::test_http::Http::new().await;
        let mut s = connected_home_state();
        settings::fixture_state(
            &mut s,
            serde_json::json!({"remoteServers":[{
                "id":"studio","name":"Studio","baseUrl":"https://studio.example:9898","skipTlsVerify":false
            }]}),
        );
        let profile = settings::remote_servers_snapshot(&s).remove(0);
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(host.backend.clone());
        launcher::saved_server::activate(
            l,
            Some(launcher::saved_server::Selection::fixture_connected(
                profile,
                remote.backend.clone(),
                "other".into(),
            )),
        );
        launcher::menus::remember_recent(&mut s, "/srv/app", 123);
        assert!(recent::collect_recent_entries(&s).is_empty());
        let app_key = launcher::device_tabs::key("studio", "other", "/srv/app", false);
        launcher::device_tabs::rename(&mut s, &app_key, "My studio");
        launcher::menus::remember_recent(&mut s, "/srv/app", 124);
        assert_eq!(
            s.screen
                .launcher()
                .and_then(|l| l.device_folder_name(&s, "/srv/app"))
                .as_deref(),
            Some("My studio")
        );
        let phone = "01234567-1234-4321-8000-0123456789ab";
        let folder = "/srv/mobile";
        let key = launcher::device_tabs::key("", "other", folder, false);
        let nested = launcher::device_tabs::key("nested", "third", folder, false);
        let l = s.screen.launcher_mut().unwrap();
        *l.saved_server
            .as_ref()
            .unwrap()
            .recent_folders
            .lock()
            .unwrap() =
            launcher::remote_recents::snapshot(serde_json::json!({"deviceTabs":{(phone):{
                "os":"ios", "open":[
                    {"key":key,"profile":"","server":"other","path":folder,"sidecar":false},
                    {"key":nested,"profile":"nested","server":"third","path":folder,"sidecar":false}
                ]
            }}}));
        l.device_tabs.selected = Some(phone.to_owned());
        let mobile = recent::collect_recent_entries(&s);
        assert_eq!(mobile.len(), 1);
        assert!(mobile[0].open_elsewhere);
        assert!(matches!(&mobile[0].kind, recent::RecentKind::Device(target)
            if target.profile == "studio" && target.server == "other" && target.path == folder));
        let mut rt = Runtime::new(s, crate::view, (1000.0, 720.0), Env::default());
        rt.update(|s, tx| {
            launcher::device_tabs::poll(s, tx);
        });
        let request = host.accept().await;
        assert!(request.header.starts_with("PATCH /api/storage/state/ui "));
        let rows = request.body["deviceTabs"]["computer"]["rows"]
            .as_object()
            .unwrap();
        let row = rows.values().next().unwrap();
        assert_eq!(row["profile"], "studio");
        assert_eq!(row["server"], "other");
        assert_eq!(row["path"], "/srv/app");
        assert_eq!(row["name"], "My studio");
        assert!(request.body.get("recentFolders").is_none());
        let result = request.body.clone();
        request.reply(200, result).await;
        assert!(rt.state.screen.launcher().unwrap().recent_writes.is_empty());
    });
}

#[test]
fn local_source_row_stays_this_computer_and_opening_remote_folder_keeps_recent_tabs_visible() {
    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        {
            let l = s.screen.launcher_mut().unwrap();
            l.version_meta = Some(launcher::VersionMeta::fixture_local_servers());
        }
        settings::fixture_config(
            &mut s,
            "http://127.0.0.1:1/",
            serde_json::json!({ "locale": "en", "multiBackend": true }),
        );
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "remoteServers": [{
                    "id": "srv-studio",
                    "name": "Studio",
                    "baseUrl": "https://studio.example:9899",
                    "skipTlsVerify": false
                }]
            }),
        );
        let profile = settings::remote_servers_snapshot(&s).remove(0);
        let remote_backend = holding_backend();
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);

        rt.update(|s, tx| {
            let l = s.screen.launcher_mut().unwrap();
            launcher::saved_server::activate(
                l,
                Some(launcher::saved_server::Selection::fixture_connected(
                    profile.clone(),
                    remote_backend.clone(),
                    "srv-remote".into(),
                )),
            );
            launcher::apply_connected_for_test(s, remote_backend.clone(), "srv-remote".into(), tx);
            s.screen.launcher_mut().unwrap().version_meta = Some(launcher::VersionMeta {
                local_request: Some(false),
                ..Default::default()
            });
        });
        rt.frame(0.02);

        let browse_el = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("browse"))
            .expect("This computer row");
        assert_eq!(
            browse_el.label.as_deref(),
            Some(t("folderSelection.browseMenu.thisComputer")),
            "This computer row must reflect the primary home host, not the remote server's localRequest=false"
        );

        // Starting to open a folder on the already-connected saved server must keep Recent tabs
        // visible instead of flipping the right panel back to the Connecting spinner.
        let phone = "01234567-1234-4321-8000-0123456789ab";
        let phone_key = format!("launcher-device-{phone}");
        let studio_key = "launcher-saved-server-srv-studio".to_owned();
        let source_keys = vec!["browse".to_owned(), studio_key.clone(), phone_key.clone()];
        rt.update(|s, tx| {
            let l = s.screen.launcher_mut().unwrap();
            *l.saved_server
                .as_ref()
                .unwrap()
                .recent_folders
                .lock()
                .unwrap() = launcher::remote_recents::snapshot(serde_json::json!({
                "deviceTabs": {(phone): {"os": "android", "open": []}}
            }));
            launcher::choose_project(s, "/srv/app", tx);
        });
        rt.frame(0.02);
        assert!(
            rt.find("remote-server-loading").is_none(),
            "opening a folder on an already-connected saved server must not replace Recent tabs with Connecting"
        );
        assert!(
            rt.find("recent-empty-browse").is_some(),
            "Recent tabs body must stay visible while opening a folder on a connected saved server"
        );
        assert!(rt.state.screen.launcher().unwrap().pending);
        let checked_sources = |rt: &Runtime<State>| -> Vec<String> {
            rt.accessibility_tree()
                .nodes
                .into_iter()
                .filter_map(|(_, node)| {
                    let id = node.author_id()?;
                    (source_keys.iter().any(|key| key == id)
                        && node.toggled() == Some(rune::rune_a11y::Toggled::True))
                    .then(|| id.to_owned())
                })
                .collect()
        };
        let browse_count = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some("launcher-browse-card-count"))
                .and_then(|el| el.text)
        };
        assert_eq!(browse_count(&rt), Some("3 items".into()));
        assert_eq!(checked_sources(&rt), vec![studio_key.clone()]);

        let (x, y) = rt.find(&phone_key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let l = rt.state.screen.launcher().unwrap();
        assert_eq!(l.device_tabs.selected.as_deref(), Some(phone));
        assert_eq!(l.server_id.as_deref(), Some("srv-remote"));
        assert!(
            !l.pending && l.result.is_none(),
            "late folder replies must be detached"
        );
        assert_eq!(checked_sources(&rt), vec![phone_key.clone()]);

        // Filtering Recent tabs leaves the selected device checked and counted in Browse.
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().recent_query = rune::TextEdit::new("missing-filter");
        });
        rt.frame(0.02);
        assert_eq!(browse_count(&rt), Some("3 items".into()));
        assert_eq!(checked_sources(&rt), vec![phone_key.clone()]);

        // Re-selecting the parent server clears the device filter and keeps the connection.
        let (sx, sy) = rt.find(&studio_key).unwrap();
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(0.02);
        let l = rt.state.screen.launcher().unwrap();
        assert!(l.device_tabs.selected.is_none());
        assert_eq!(l.server_id.as_deref(), Some("srv-remote"));
        assert!(l.recent_query.text.is_empty());
        assert_eq!(browse_count(&rt), Some("3 items".into()));
        assert_eq!(checked_sources(&rt), vec![studio_key.clone()]);

        // An inline auth panel keeps the server selected while hiding and uncounting its phones.
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().authentication_required = true;
        });
        rt.frame(0.02);
        assert_eq!(browse_count(&rt), Some("2 items".into()));
        assert!(rt.find(&phone_key).is_none());
        assert_eq!(checked_sources(&rt), vec![studio_key]);

        // Removing the selected profile hides and uncounts its phones.
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().authentication_required = false;
            settings::fixture_state(
                s,
                serde_json::json!({ "locale": "en", "remoteServers": [] }),
            );
        });
        rt.frame(0.02);
        assert_eq!(browse_count(&rt), Some("1 item".into()));
        assert!(rt.find(&phone_key).is_none());
    });
}
