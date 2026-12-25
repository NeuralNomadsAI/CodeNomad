use super::*;

#[test]
fn settings_direct_chat_uses_the_authenticated_conversation_backend() {
    platform::block_on(async {
        let (listener, mut fixture) = fixture().await;
        let mut backend = fixture.backend.take().unwrap();
        backend.workspace = "direct-project".into();
        backend.session = "direct-session".into();
        let mut root = crate::init();
        let (events, incoming) = bounded(4);
        root.incoming = Some(incoming);
        assert!(root.screen.launcher().is_none());
        assert!(
            events
                .try_send(crate::transport::Event::Connected(backend))
                .is_ok()
        );
        assert!(crate::poll_chat(&mut root, 4));
        super::super::super::poll(&mut root, &mut rune::Tx::default());
        let (mut config, mut state, mut global) = (false, false, false);
        for _ in 0..7 {
            let read = request(&listener).await;
            let data = match read.first.as_str() {
                "GET /api/storage/config/ui?authoritative=1 HTTP/1.1" => {
                    assert!(!config);
                    config = true;
                    json!({"settings":{"locale":"he"}})
                }
                "GET /api/storage/state/ui?authoritative=1 HTTP/1.1" => {
                    assert!(!state);
                    state = true;
                    json!({"appearancePreferences":{"mode":"dark"}})
                }
                "GET /workspaces/direct-project/instance/api/session/direct-session HTTP/1.1" => {
                    json!({"data":{}})
                }
                "GET /workspaces/direct-project/instance/api/session/direct-session/permission HTTP/1.1"
                | "GET /workspaces/direct-project/instance/api/session/direct-session/form HTTP/1.1" =>
                {
                    json!({"data":[]})
                }
                "GET /api/workspaces/direct-project/worktrees HTTP/1.1" => {
                    json!({"worktrees":[{"directory":"/private"}]})
                }
                other
                    if other
                        .starts_with("GET /api/workspaces/direct-project/pending-requests?") =>
                {
                    global = true;
                    json!({"supported":true,"directories":[]})
                }
                other => panic!("unexpected direct chat request: {other}"),
            };
            read.reply(200, data).await;
        }
        assert!(config && state && global);
        wait_until(|| {
            super::super::super::poll(&mut root, &mut rune::Tx::default());
            let prefs = root.settings.shared.borrow();
            prefs.locale_ready() && prefs.palette_ready()
        })
        .await;
        {
            let prefs = root.settings.shared.borrow();
            assert_eq!(prefs.locale(), Some("he"));
            assert_eq!(prefs.mode(), "dark");
            assert!(prefs.stream.is_none(), "use the conversation event stream");
        }
        let mut runtime = rune::Runtime::new(
            root,
            crate::view,
            (1100.0, 760.0),
            rune::Env::new(false, 1.0),
        );
        runtime.state.draft = rune::TextEdit::new("keep editing");
        runtime.frame(0.0);
        assert!(runtime.find("open-preferences").is_some());
        let has_label = |rt: &rune::Runtime<crate::State>, locale| {
            let label = crate::strings::with_locale(locale, || crate::strings::t("settings.title"));
            rt.accessibility_json().to_string().contains(label)
        };
        assert!(has_label(&runtime, "he"));
        runtime.update(|s, _| s.settings.shared.borrow_mut().set_locale("en"));
        super::super::super::poll(&mut runtime.state, &mut rune::Tx::default());
        let write = request(&listener).await;
        assert_eq!(write.first, "PATCH /api/storage/config/ui HTTP/1.1");
        assert_eq!(write.body, json!({"settings":{"locale":"en"}}));
        write.reply(200, json!({"settings":{"locale":"en"}})).await;
        wait_until(|| {
            runtime.update_if(super::super::super::poll);
            runtime.frame(0.02);
            has_label(&runtime, "en")
        })
        .await;
        assert_eq!(runtime.state.draft.text, "keep editing");
    });
}

#[test]
fn settings_reattaching_the_same_address_keeps_newer_choices_and_does_not_replay_old_patches() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        attest(
            &listener,
            prefs.backend.as_ref().unwrap(),
            "fixture-profile",
        )
        .await;
        prefs.set_locale("fr");
        prefs.poll();
        let write = request(&listener).await;
        assert_eq!(write.body, json!({"settings":{"locale":"fr"}}));
        prefs.set_locale("de");
        let address = prefs.backend.as_ref().unwrap().base.clone();
        let next = Backend::connect(&address, "").await.unwrap();
        attest(&listener, &next, "fixture-profile").await;
        prefs.bind(Some(next));
        assert_eq!(prefs.locale_display(), Some("de"));
        prefs.poll();
        let state = request(&listener).await;
        assert!(state.first.starts_with("GET /api/storage/state/ui?"));
        state.reply(200, json!({})).await;
        wait_until(|| {
            prefs.poll();
            prefs.saved(Owner::State) == Some(&json!({}))
        })
        .await;
        write.reply(200, json!({"settings":{"locale":"fr"}})).await;
        wait_until(|| prefs.poll()).await;
        let read = request(&listener).await;
        assert!(read.first.starts_with("GET /api/storage/config/ui?"));
        read.reply(200, json!({"settings":{"locale":"fr"}})).await;
        wait_until(|| prefs.poll()).await;
        let queued = request(&listener).await;
        assert!(queued.first.starts_with("PATCH /api/storage/config/ui "));
        assert_eq!(queued.body, json!({"settings":{"locale":"de"}}));
        queued.reply(200, json!({"settings":{"locale":"de"}})).await;
        wait_until(|| {
            prefs.poll();
            prefs.locale() == Some("de")
        })
        .await;
        assert!(prefs.error().is_none());
    });
}

#[test]
fn settings_same_address_different_server_profile_does_not_inherit_unsent_writes() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let before = prefs.backend.as_ref().unwrap();
        attest(&listener, before, "profile-a").await;
        let after = Backend::connect(&before.base, "").await.unwrap();
        attest(&listener, &after, "profile-b").await;
        prefs.set_locale("fr");
        prefs.bind(Some(after));
        assert_eq!(prefs.locale_display(), None);
        assert_eq!(prefs.config.requested(Choice::Locale), None);
    });
}

#[test]
fn remote_server_mutations_fence_in_flight_pre_mutation_state_gets_and_stale_owners() {
    let (listener, mut prefs) = platform::block_on(fixture());
    let added = json!({
        "id": "srv-new",
        "name": "Studio",
        "baseUrl": "https://studio.example:9899",
        "skipTlsVerify": false
    });
    let paired = json!({
        "id": "srv-paired",
        "name": "Paired",
        "baseUrl": "https://paired.example:9899",
        "skipTlsVerify": false
    });

    platform::block_on(async {
        // 1. Start a UI-state GET and hold it in flight before the remote-server mutation completes.
        prefs.state.invalidate();
        assert!(prefs.poll());
        let stale_get = request(&listener).await;
        assert!(stale_get.first.starts_with("GET /api/storage/state/ui"));

        // 2. While the pre-mutation GET is in flight, apply the acknowledged mutation snapshot.
        prefs.apply_remote_servers_snapshot(json!({ "remoteServers": [added] }));
        assert_eq!(prefs.remote_servers().len(), 1);
        assert_eq!(prefs.remote_servers()[0].id, "srv-new");

        // 3. The pre-mutation GET returns stale empty remoteServers: it must be fenced from
        // publishing over the acknowledged snapshot, and a fresh coalesced GET must follow.
        stale_get.reply(200, json!({ "remoteServers": [] })).await;
        wait_until(|| prefs.poll()).await;
        assert_eq!(
            prefs.remote_servers().len(),
            1,
            "in-flight pre-mutation GET must not overwrite acknowledged remoteServers snapshot"
        );
        assert_eq!(prefs.remote_servers()[0].id, "srv-new");

        let fresh_get = request(&listener).await;
        assert!(fresh_get.first.starts_with("GET /api/storage/state/ui"));
        fresh_get
            .reply(200, json!({ "remoteServers": [added] }))
            .await;
        wait_until(|| {
            prefs.poll();
            !prefs.state.refreshing()
        })
        .await;
        assert_eq!(prefs.remote_servers().len(), 1);
        assert_eq!(prefs.remote_servers()[0].id, "srv-new");

        // 4. Paired completion (`invalidate_remote_servers`) also fences an in-flight pre-mutation
        // GET and triggers a fresh authoritative GET that surfaces the paired profile.
        prefs.state.invalidate();
        assert!(prefs.poll());
        let stale_paired_get = request(&listener).await;
        assert!(
            stale_paired_get
                .first
                .starts_with("GET /api/storage/state/ui")
        );
        prefs.invalidate_remote_servers();
        stale_paired_get
            .reply(200, json!({ "remoteServers": [] }))
            .await;
        wait_until(|| prefs.poll()).await;
        assert_eq!(
            prefs.remote_servers().len(),
            1,
            "paired invalidation must fence pre-mutation GET from overwriting state"
        );

        let fresh_paired_get = request(&listener).await;
        assert!(
            fresh_paired_get
                .first
                .starts_with("GET /api/storage/state/ui")
        );
        fresh_paired_get
            .reply(200, json!({ "remoteServers": [added, paired] }))
            .await;
        wait_until(|| {
            prefs.poll();
            !prefs.state.refreshing()
        })
        .await;
        assert_eq!(prefs.remote_servers().len(), 2);
        assert_eq!(prefs.remote_servers()[1].id, "srv-paired");

        // 5. A completion from a different backend owner or while unbound must be ignored.
        prefs.apply_remote_servers_snapshot_for_owner(
            "stale-other-owner",
            json!({ "remoteServers": [] }),
        );
        assert_eq!(prefs.remote_servers().len(), 2);

        let mut unbound = Preferences::default();
        unbound.apply_remote_servers_snapshot_for_owner(
            "any-owner",
            json!({ "remoteServers": [added] }),
        );
        assert!(unbound.remote_servers().is_empty());
        unbound.invalidate_remote_servers_for_owner("any-owner");
        assert!(!unbound.state.refreshing());
    });
}

#[test]
fn settings_another_address_inherits_unsent_writes_only_from_the_windows_own_server() {
    platform::block_on(async {
        for own_server in [false, true] {
            let (listener, mut prefs) = fixture().await;
            attest(&listener, prefs.backend.as_ref().unwrap(), "profile").await;
            // A copied data directory or a saved remote server answers with the same identity.
            let elsewhere = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = format!("http://{}", elsewhere.local_addr().unwrap());
            let after = Backend::connect(&address, "").await.unwrap();
            attest(&elsewhere, &after, "profile").await;
            prefs.own_server = own_server;
            prefs.set_locale("fr");
            let picked = crate::settings::opencode::remote::Target::Remote("lan".into());
            prefs.server_choices.pick("general", picked.clone());
            prefs.bind(Some(after));
            assert_eq!(prefs.locale_display(), own_server.then_some("fr"));
            // The server picked on a page stays through a restart of the window's own one.
            assert_eq!(prefs.server_choices.wanted("general") == picked, own_server);
        }
    });
}
