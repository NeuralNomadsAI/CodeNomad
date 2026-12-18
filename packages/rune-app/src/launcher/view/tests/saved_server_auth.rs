use super::*;

#[test]
fn home_browse_gates_saved_servers_on_multi_backend_auth_and_host_policy() {
    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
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

        // Before /api/meta resolves, even loopback HTTP and HTTPS loopback must withhold saved
        // servers and server-add controls so permissions are never guessed or frozen.
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none()
                && rt.find(launcher::server_add::INPUT_KEY).is_none(),
            "Browse must withhold saved servers and server-add before /api/meta resolves"
        );
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().connection =
                Some(crate::backend::Backend::unauthenticated("https://127.0.0.1:9899/").unwrap());
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none()
                && rt.find(launcher::server_add::INPUT_KEY).is_none(),
            "HTTPS loopback without /api/meta must never imply server permissions"
        );

        // Incomplete metadata (no localRequest / serversUsable / saved-profile-open) must not
        // admit saved servers or server-add controls.
        rt.update(|s, _| {
            let l = s.screen.launcher_mut().unwrap();
            l.connection = Some(holding_backend());
            l.version_meta = Some(launcher::VersionMeta {
                server_version: Some("1.2.0".into()),
                ..Default::default()
            });
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none()
                && rt.find(launcher::server_add::INPUT_KEY).is_none(),
            "incomplete metadata must not imply saved-server or management permissions"
        );

        // Verified host metadata without saved-profile-open hides saved-server rows even when
        // server management is enabled.
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().version_meta = Some(launcher::VersionMeta {
                servers_usable: Some(true),
                servers_manageable: Some(true),
                secret_entry_allowed: Some(true),
                saved_profile_open: false,
                local_request: Some(true),
                ..Default::default()
            });
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none(),
            "saved servers must stay hidden without verified saved-profile-open capability"
        );
        assert!(
            rt.find(launcher::server_add::INPUT_KEY).is_some(),
            "server-add still shows when host confirms serversManageable"
        );

        // Once authoritative metadata confirms serversUsable + saved-profile-open, Browse lists
        // the saved server and updates the count.
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().version_meta =
                Some(launcher::VersionMeta::fixture_local_servers());
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_some(),
            "saved server shows once /api/meta confirms policy and saved-profile-open"
        );
        assert!(rt.accessibility_json().to_string().contains("2 items"));

        // Failed startup project list (backend present without server_id) hides saved-server rows
        // and rejects saved_server::select before any tab or connection side effects.
        let profile = settings::remote_servers_snapshot(&rt.state).remove(0);
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().server_id = None;
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none(),
            "saved servers must hide when home server_id is missing"
        );
        let tabs_before = rt.state.workspace.as_ref().unwrap().tab_count();
        let active_before = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
        let conn_before = rt
            .state
            .screen
            .launcher()
            .unwrap()
            .connection
            .as_ref()
            .unwrap()
            .client_id
            .clone();
        rt.update(|s, tx| {
            // Switch to the open project tab first so a leaky server_browse_slot would switch tabs.
            crate::workspace::select(s, "tab-0", tx);
            let before_active = s.workspace.as_ref().unwrap().active_key().to_owned();
            assert!(
                !launcher::saved_server::select(s, profile.clone(), true, tx),
                "saved_server::select must reject selection without a restorable home server_id"
            );
            assert_eq!(s.workspace.as_ref().unwrap().active_key(), before_active);
            assert_eq!(s.workspace.as_ref().unwrap().tab_count(), tabs_before);
            let l = s.screen.launcher().unwrap();
            assert!(l.saved_server.is_none());
            assert_eq!(l.connection.as_ref().unwrap().client_id, conn_before);
            crate::workspace::select(s, &active_before, tx);
            assert!(
                !launcher::saved_server::restore(s, profile.clone(), "srv-remote".into(), true),
                "saved_server::restore must reject restore without a restorable home server_id"
            );
            let l = s.screen.launcher().unwrap();
            assert!(l.saved_server.is_none());
            assert_eq!(l.connection.as_ref().unwrap().client_id, conn_before);
            s.screen.launcher_mut().unwrap().server_id = Some("srv-1".into());
        });
        rt.frame(0.02);
        assert!(rt.find("launcher-saved-server-srv-studio").is_some());

        // multiBackend = false hides saved servers and the add toolbar.
        rt.update(|s, _| {
            settings::fixture_config_doc(
                s,
                serde_json::json!({ "settings": { "multiBackend": false } }),
            );
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none(),
            "saved servers must hide when multiBackend is disabled"
        );
        assert!(
            rt.find(launcher::server_add::INPUT_KEY).is_none(),
            "server-add toolbar must hide when multiBackend is disabled"
        );
        assert!(rt.accessibility_json().to_string().contains("1 item"));

        // Re-enable multiBackend, then deny servers_usable via version_meta.
        rt.update(|s, _| {
            settings::fixture_config_doc(
                s,
                serde_json::json!({ "settings": { "multiBackend": true } }),
            );
            s.screen.launcher_mut().unwrap().version_meta = Some(launcher::VersionMeta {
                servers_usable: Some(false),
                servers_manageable: Some(false),
                secret_entry_allowed: Some(false),
                saved_profile_open: true,
                local_request: Some(false),
                ..Default::default()
            });
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none(),
            "saved servers must hide when host reports serversUsable=false"
        );

        // Authorized paired remote browser shows saved servers and server-add once /api/meta
        // confirms capabilities.
        rt.update(|s, _| {
            let l = s.screen.launcher_mut().unwrap();
            l.connection = Some(
                crate::backend::Backend::unauthenticated("https://remote.example:9899/").unwrap(),
            );
            l.version_meta = None;
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none(),
            "remote host without /api/meta must not show saved servers prematurely"
        );
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().version_meta = Some(launcher::VersionMeta {
                servers_usable: Some(true),
                servers_manageable: Some(true),
                secret_entry_allowed: Some(true),
                saved_profile_open: true,
                local_request: Some(false),
                ..Default::default()
            });
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_some()
                && rt.find(launcher::server_add::INPUT_KEY).is_some(),
            "paired remote host must show saved servers and server-add once /api/meta allows them"
        );

        // authentication_required = true hides saved servers.
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().authentication_required = true;
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none(),
            "saved servers must hide when authentication_required is true"
        );
    });
}

#[test]
fn saved_server_auth_failure_renders_inline_credentials_and_pairing_inside_right_panel() {
    crate::strings::with_locale("en", || {
        for (url, expect_pairing, expect_password, expect_request_access) in [
            ("https://studio.local:9899", true, true, true),
            ("http://127.0.0.1:9899", false, true, false),
            ("https://studio.opentunnel.xyz", true, false, true),
            ("HTTPS://STUDIO.OPENTUNNEL.XYZ.", true, false, true),
        ] {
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
                        "id": "srv-test",
                        "name": "Studio",
                        "baseUrl": url,
                        "skipTlsVerify": false
                    }]
                }),
            );
            let profile = codenomad_client::settings::servers::RemoteServerProfile {
                id: "srv-test".into(),
                name: "Studio".into(),
                base_url: url.into(),
                skip_tls_verify: false,
                tls_pin: None,
                ssh: None,
                extra: Default::default(),
            };
            let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
            rt.frame(0.0);
            rt.update(|s, tx| {
                assert!(launcher::saved_server::select(s, profile.clone(), true, tx));
                let l = s.screen.launcher_mut().unwrap();
                l.pending = false;
                l.saved_server_connecting = false;
                l.connection = None;
                l.password_required = true;
                l.error = Some("remoteBrowse.connectionRequired");
            });
            rt.frame(0.02);
            rt.frame(0.02);

            assert!(
                rt.find("launcher-connect-card").is_none(),
                "{url}: auth failure must stay inline in 2-column Home"
            );
            assert!(
                rt.find(theme::BROWSE_CARD_KEY).is_some()
                    && rt.find("browse").is_some()
                    && rt.find("launcher-saved-server-srv-test").is_some()
                    && rt.find("connect").is_some(),
                "{url}: permanent Sources list must stay interactive while inline auth controls render in Recent tabs"
            );
            assert_eq!(
                rt.find("saved-server-pairing").is_some(),
                expect_pairing,
                "{url}: pairing field visibility"
            );
            assert_eq!(
                rt.find("saved-server-username").is_some() && rt.find("server-password").is_some(),
                expect_password,
                "{url}: username/password visibility"
            );
            assert_eq!(
                rt.find("saved-server-request-device-access").is_some(),
                expect_request_access,
                "{url}: Request access visibility"
            );
            assert!(
                rt.elements()
                    .iter()
                    .all(|el| el.key.as_deref() != Some("launcher-recent-card-count")),
                "{url}: Recent tabs count must stay hidden while auth controls are shown"
            );
            assert!(
                rt.accessibility_json()
                    .to_string()
                    .contains(t("remoteBrowse.connectionRequired")),
                "{url}: inline auth error must be visible"
            );

            // Clicking This computer returns cleanly to local in 1 click.
            let (bx, by) = rt.find("browse").unwrap();
            rt.pointer_down(bx, by);
            rt.pointer_up(bx, by);
            rt.frame(0.02);
            assert!(
                rt.state.screen.launcher().unwrap().saved_server.is_none(),
                "{url}: clicking This computer must clear saved_server selection"
            );
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn saved_server_device_approval_shows_explicit_cancel_button_and_hides_recent_count() {
    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        settings::fixture_config(
            &mut s,
            "http://127.0.0.1:1/",
            serde_json::json!({ "locale": "en", "multiBackend": true }),
        );
        let backend = holding_backend();
        let profile = codenomad_client::settings::servers::RemoteServerProfile {
            id: "srv-approval".into(),
            name: "Studio".into(),
            base_url: "https://studio.opentunnel.xyz".into(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        let _updates = {
            let l = s.screen.launcher_mut().unwrap();
            l.saved_server = Some(launcher::saved_server::Selection::fixture_connected(
                profile,
                backend.clone(),
                "srv-remote".into(),
            ));
            l.connection = Some(backend);
            l.saved_server_connecting = true;
            l.pending = true;
            let (out, rx) = crate::bounded(1);
            l.result = Some(rx);
            let updates = l.access_request.begin();
            (out, updates)
        };
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        assert!(
            rt.find("saved-server-cancel-approval").is_some(),
            "device approval wait must render an explicit visible Cancel text button"
        );
        assert!(
            rt.elements()
                .iter()
                .all(|el| el.key.as_deref() != Some("launcher-recent-card-count")),
            "Recent tabs header count must stay hidden during device approval"
        );

        let (cx, cy) = rt.find("saved-server-cancel-approval").unwrap();
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.02);
        assert!(
            !rt.state.screen.launcher().unwrap().saved_server_connecting,
            "clicking Cancel during device approval must cancel the pending request"
        );
    });
}

#[test]
fn switching_from_pin_mismatch_saved_server_clears_error_and_connects_next_server() {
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
                "remoteServers": [
                    {
                        "id": "srv-a",
                        "name": "Server A",
                        "baseUrl": "https://a.local:9899",
                        "skipTlsVerify": false
                    },
                    {
                        "id": "srv-b",
                        "name": "Server B",
                        "baseUrl": "https://b.local:9899",
                        "skipTlsVerify": false
                    }
                ]
            }),
        );
        let profiles = settings::remote_servers_snapshot(&s);
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);

        // Select Server A and put it in a PinMismatch failure state.
        rt.update(|s, tx| {
            assert!(launcher::saved_server::select(
                s,
                profiles[0].clone(),
                true,
                tx
            ));
            let l = s.screen.launcher_mut().unwrap();
            l.clear_pending_for_test();
            l.saved_server_connecting = false;
            l.connection = None;
            l.error =
                Some(codenomad_client::settings::servers::ServerError::PinMismatch.error_key());
        });
        rt.frame(0.02);
        assert_eq!(
            rt.state.screen.launcher().unwrap().error,
            Some(codenomad_client::settings::servers::ServerError::PinMismatch.error_key())
        );

        // 1-click switch directly to Server B must clear PinMismatch and start connecting Server B.
        let (bx, by) = rt.find("launcher-saved-server-srv-b").unwrap();
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(0.02);
        let l = rt.state.screen.launcher().unwrap();
        assert_eq!(
            l.saved_server.as_ref().map(|sel| sel.profile.id.as_str()),
            Some("srv-b")
        );
        assert_eq!(
            l.error, None,
            "switching saved servers must clear prior PinMismatch error"
        );
        assert!(
            l.pending && l.saved_server_connecting,
            "switching away from a PinMismatch server must start connecting the newly selected server"
        );
    });
}
