use super::*;

#[test]
fn launcher_button_and_shortcut_create_temporary_tabs_with_dedup_and_marker() {
    let server =
        MockServer::start(vec![
        MockReply {
            status: "201 Created",
            body: r#"{"path":"/tmp/cn-temp-1","supportsCancelAndAbandon":true}"#.into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"id":"ws-temp-1","location":{"directory":"/tmp/cn-temp-1"},"temporary":true}"#
                .into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"data":[],"cursor":{}}"#.into(),
        },
        // Second temporary workspace in the same minute
        MockReply {
            status: "201 Created",
            body: r#"{"path":"/tmp/cn-temp-2","supportsCancelAndAbandon":true}"#.into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"id":"ws-temp-2","location":{"directory":"/tmp/cn-temp-2"},"temporary":true}"#
                .into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"data":[],"cursor":{}}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    assert!(
        rt.find("new-temporary-tab").is_some(),
        "launcher home must expose new-temporary-tab button"
    );

    // 1. Click launcher button
    tap(&mut rt, "new-temporary-tab");
    wait_until(&mut rt, |s| {
        workspace::active_temporary_workspace(s).is_some_and(|info| info.project.id == "ws-temp-1")
    });
    let first_name = workspace::active_workspace(&rt.state)
        .unwrap()
        .1
        .project_name
        .clone()
        .expect("temporary tab must receive localized name");
    assert!(
        first_name.contains("Temporary"),
        "expected localized temporary name, got {first_name:?}"
    );
    let items: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
    let temp_tab = items
        .iter()
        .find(|e| e["o"] == "tab" && e["t"] == first_name)
        .expect("rendered temporary tab");
    assert!(
        temp_tab["d"]
            .as_str()
            .is_some_and(|d| d.contains("Temporary")),
        "temporary tab must expose temporary aria description: {temp_tab}"
    );

    // 2. Trigger via shortcut override (Alt+T) -> creates second temporary tab with (2) suffix
    send_key(
        &mut rt,
        Key::Command('t'),
        Mods {
            alt: true,
            ..Mods::default()
        },
    );
    wait_until(&mut rt, |s| {
        workspace::active_temporary_workspace(s).is_some_and(|info| info.project.id == "ws-temp-2")
    });
    let second_name = workspace::active_workspace(&rt.state)
        .unwrap()
        .1
        .project_name
        .clone()
        .unwrap();
    if second_name.starts_with(&first_name) {
        assert_eq!(second_name, format!("{first_name} (2)"));
    } else {
        // Minute rolled over between tab 1 and tab 2; opening another temporary tab in the
        // same millisecond deterministically exercises the `(2)` dedup suffix.
        assert!(second_name.starts_with("Temporary"));
        rt.update(workspace::new_tab);
        open_fixture_tab(&mut rt, "ws-temp-3", "/tmp/cn-temp-3", true, vec![]);
        let third_name = workspace::active_workspace(&rt.state)
            .unwrap()
            .1
            .project_name
            .clone()
            .unwrap();
        assert_eq!(third_name, format!("{second_name} (2)"));
    }
}

#[test]
fn a_saved_server_tab_creates_the_temporary_folder_on_that_server() {
    let home = MockServer::start(vec![]);
    let remote = MockServer::start(vec![MockReply {
        status: "501 Not Implemented",
        body: String::new(),
    }]);
    let mut rt = connected_runtime(home.backend.clone());
    rt.update(|s, tx| {
        let profile = serde_json::from_value(json!({
            "id": "srv-remote", "name": "Remote", "baseUrl": "https://remote.invalid"
        }))
        .unwrap();
        let selection = crate::launcher::saved_server::Selection::fixture_connected(
            profile,
            remote.backend.clone(),
            "srv-temp".into(),
        );
        crate::launcher::saved_server::activate(s.screen.launcher_mut().unwrap(), Some(selection));
        assert!(strings::with_locale("en", || create(s, tx)));
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    let created = |server: &MockServer| {
        server
            .requests()
            .iter()
            .any(|(req, _)| req == "POST /api/workspaces/temporary HTTP/1.1")
    };
    assert!(created(&remote));
    assert!(!created(&home));
}

#[test]
fn unavailable_server_degrades_gracefully_and_failed_open_abandons_folder() {
    let server = MockServer::start(vec![
        // 501 on create_temporary_folder -> graceful degradation, active tab untouched
        MockReply {
            status: "501 Not Implemented",
            body: String::new(),
        },
        // Second attempt: folder created, then POST /api/workspaces fails 400 -> abandon called
        MockReply {
            status: "201 Created",
            body: r#"{"path":"/tmp/cn-abandon","supportsCancelAndAbandon":true}"#.into(),
        },
        MockReply {
            status: "400 Bad Request",
            body: "Workspace directory is not authorized".into(),
        },
        MockReply {
            status: "204 No Content",
            body: String::new(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-regular", "/repo/regular", false, vec![]);
    let tabs_before = rt.state.workspace.as_ref().unwrap().tab_count();

    rt.update(|s, tx| {
        assert!(strings::with_locale("en", || create(s, tx)));
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().tab_count(),
        tabs_before,
        "501 degradation must not open a stray blank tab"
    );
    assert_eq!(
        workspace::active_workspace(&rt.state).unwrap().1.folder,
        "/repo/regular"
    );

    // Second attempt: POST /api/workspaces fails -> abandon_temporary_folder called with path + requestId
    rt.update(|s, tx| {
        assert!(strings::with_locale("en", || create(s, tx)));
    });
    wait_until(&mut rt, |s| {
        !s.temporary.in_flight()
            && s.screen.launcher().is_some_and(|l| !l.pending)
            && server
                .requests()
                .iter()
                .any(|(req, _)| req == "POST /api/workspaces/temporary/abandon HTTP/1.1")
    });
    let abandon = server
        .requests()
        .into_iter()
        .find(|(req, _)| req == "POST /api/workspaces/temporary/abandon HTTP/1.1")
        .expect("abandon request");
    let body: serde_json::Value = serde_json::from_str(&abandon.1).unwrap();
    assert_eq!(body["path"], json!("/tmp/cn-abandon"));
    assert!(body["requestId"].as_str().is_some_and(|id| !id.is_empty()));
}

#[test]
fn missing_capability_hides_launcher_button_and_blocks_shortcut_and_palette() {
    let server = MockServer::start_with(vec![], "[]", None);
    let mut rt = connected_runtime(server.backend.clone());
    assert!(
        rt.find("new-temporary-tab").is_none(),
        "launcher must hide new-temporary-tab when server omits temporary-workspaces capability"
    );
    assert!(!can_create(&rt.state));
    send_key(
        &mut rt,
        Key::Command('t'),
        Mods {
            alt: true,
            ..Mods::default()
        },
    );
    assert!(!rt.state.temporary.in_flight());
    assert!(server.requests().is_empty());
}

#[test]
fn abandon_drain_retries_after_401_until_reauthenticated() {
    let server = MockServer::start(vec![
        // 1. First drain after auth renewal hits 401 -> re-queues & enters auth-required
        MockReply {
            status: "401 Unauthorized",
            body: r#"{"error":"unauthorized"}"#.into(),
        },
        // 2. Second drain after re-authentication succeeds
        MockReply {
            status: "204 No Content",
            body: String::new(),
        },
        // 3. Stale backend abandon hits 401 after launcher switched to a fresh connection on same server
        MockReply {
            status: "401 Unauthorized",
            body: r#"{"error":"unauthorized"}"#.into(),
        },
        // 4. Retry on the fresh connection succeeds without disrupting auth state
        MockReply {
            status: "204 No Content",
            body: String::new(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());

    // Queue an abandon while authentication is required.
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = true;
        }
        queue_abandon(
            s,
            server.backend.clone(),
            "/tmp/cn-401-retry".into(),
            Some("req-401".into()),
        );
    });
    assert_eq!(rt.state.temporary.pending_abandons.len(), 1);

    // Renew auth: drain fires the abandon, which returns 401 and must re-queue instead of dropping.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = false;
        }
        assert!(poll(s, tx));
    });
    wait_until(&mut rt, |s| {
        s.screen
            .launcher()
            .is_some_and(|l| l.authentication_required)
            && !s.temporary.pending_abandons.is_empty()
            && s.temporary.in_flight_abandons.is_empty()
    });
    let abandon_count = |srv: &MockServer| {
        srv.requests()
            .iter()
            .filter(|(req, _)| req == "POST /api/workspaces/temporary/abandon HTTP/1.1")
            .count()
    };
    assert_eq!(abandon_count(&server), 1);

    // Additional polls while still unauthenticated must not spin in a 401 loop.
    rt.update(|s, tx| {
        let _ = poll(s, tx);
    });
    assert_eq!(abandon_count(&server), 1);
    assert_eq!(rt.state.temporary.pending_abandons.len(), 1);

    // Re-authenticate again: the re-queued abandon retries and settles with 204.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = false;
        }
        assert!(poll(s, tx));
    });
    wait_until(&mut rt, |s| {
        s.temporary.pending_abandons.is_empty() && s.temporary.in_flight_abandons.is_empty()
    });
    assert_eq!(abandon_count(&server), 2);
    assert!(
        rt.state
            .screen
            .launcher()
            .is_some_and(|l| !l.authentication_required)
    );

    // Direct abandon on an older Http client getting 401 after launcher already moved to a fresh
    // attested connection on the same server retries immediately without forcing auth.
    let fresh_backend = Backend::unauthenticated(&format!("http://{}/", server.addr)).unwrap();
    let attest_fresh = fresh_backend.clone();
    let (attest_tx, attest_rx) = bounded(1);
    platform::spawn(async move {
        let _ = attest_tx.try_send(attest_fresh.attest_server().await.is_ok());
    });
    let attest_deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(ok) = attest_rx.try_recv() {
            assert!(ok, "fresh backend attestation failed");
            break;
        }
        assert!(
            Instant::now() < attest_deadline,
            "timed out attesting fresh backend"
        );
        thread::sleep(Duration::from_millis(5));
    }
    rt.update(|s, _| {
        queue_abandon(
            s,
            server.backend.clone(),
            "/tmp/cn-401-fresh".into(),
            Some("req-fresh".into()),
        );
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(fresh_backend.clone());
        }
    });
    wait_until(&mut rt, |s| {
        abandon_count(&server) == 4
            && s.temporary.pending_abandons.is_empty()
            && s.temporary.in_flight_abandons.is_empty()
    });
    assert!(
        rt.state
            .screen
            .launcher()
            .is_some_and(|l| !l.authentication_required),
        "401 from superseded client must not force re-auth on the fresh connection"
    );
}

#[test]
fn pending_abandons_preserves_other_targets_and_rejects_unattested_connection() {
    let server = MockServer::start(vec![MockReply {
        status: "204 No Content",
        body: String::new(),
    }]);
    let other_server = MockServer::start(vec![]);
    let mut rt = connected_runtime(server.backend.clone());

    // Queue an abandon for `server` while authentication is required.
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = true;
        }
        queue_abandon(
            s,
            server.backend.clone(),
            "/tmp/cn-other-target".into(),
            Some("req-preserve".into()),
        );
    });
    assert_eq!(rt.state.temporary.pending_abandons.len(), 1);

    // 1. Switch launcher connection to an unattested client on the SAME URL (missing server_identity):
    //    same_abandon_target must refuse, keep the queued entry, send 0 requests, and report changed=false.
    let unattested_same_url =
        Backend::unauthenticated(&format!("http://{}/", server.addr)).unwrap();
    assert!(unattested_same_url.client.server_identity().is_none());
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = false;
            l.connection = Some(unattested_same_url.clone());
        }
        assert!(
            !poll(s, tx),
            "poll must return false when no pending abandon matches the unattested connection"
        );
    });
    assert_eq!(
        rt.state.temporary.pending_abandons.len(),
        1,
        "unattested connection must preserve pending_abandons instead of dropping them"
    );
    assert!(rt.state.temporary.in_flight_abandons.is_empty());

    // 2. Switch launcher connection to a DIFFERENT server (attested, different base URL):
    //    must also preserve the entry and report changed=false without sending to the other server.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(other_server.backend.clone());
        }
        assert!(
            !poll(s, tx),
            "poll must return false when pending_abandons only holds entries for another server"
        );
    });
    assert_eq!(
        rt.state.temporary.pending_abandons.len(),
        1,
        "connecting to another server must not discard pending_abandons for the first server"
    );
    assert!(
        other_server
            .requests()
            .iter()
            .all(|(req, _)| req != "POST /api/workspaces/temporary/abandon HTTP/1.1"),
        "other server must never receive an abandon belonging to the first server"
    );

    // 3. Reconnect to the attested matching server: poll returns true and drains cleanly with 204.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(server.backend.clone());
        }
        assert!(
            poll(s, tx),
            "poll must return true once a matching attested connection dispatches the preserved abandon"
        );
    });
    wait_until(&mut rt, |s| {
        s.temporary.pending_abandons.is_empty() && s.temporary.in_flight_abandons.is_empty()
    });
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|(req, _)| req == "POST /api/workspaces/temporary/abandon HTTP/1.1")
            .count(),
        1,
        "preserved abandon must finally be delivered once the matching server reconnects"
    );
}
