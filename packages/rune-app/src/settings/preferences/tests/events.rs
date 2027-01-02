use super::*;

#[test]
fn audit_prefs_model_lists_keep_entries_from_the_pending_state_refresh() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        prefs.invalidate(Owner::State);
        let read = poll_next_request(&mut prefs, &listener).await;
        prefs.toggle_favorite_model("p", "new");
        let old = json!({"providerId":"p","modelId":"old"});
        read.reply(200, json!({"models":{"favorites":[old]}})).await;

        let write = poll_next_request(&mut prefs, &listener).await;
        let expected = json!([{"providerId":"p","modelId":"new"}, old]);
        assert_eq!(write.body["models"]["favorites"], expected);
        write
            .reply(200, json!({"models":{"favorites":expected}}))
            .await;
        wait_until(|| prefs.poll()).await;
        assert!(!prefs.state.has_unconfirmed());
    });
}

#[test]
fn audit_prefs_recent_models_keep_entries_from_the_pending_state_refresh() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        prefs.invalidate(Owner::State);
        let read = poll_next_request(&mut prefs, &listener).await;
        prefs.add_recent_model("p", "new");
        let old = json!({"providerId":"p","modelId":"old"});
        read.reply(200, json!({"models":{"recents":[old]}})).await;
        let write = poll_next_request(&mut prefs, &listener).await;
        let expected = json!([{"providerId":"p","modelId":"new"}, old]);
        assert_eq!(write.body["models"]["recents"], expected);
        write
            .reply(200, json!({"models":{"recents":expected}}))
            .await;
        wait_until(|| prefs.poll()).await;
        assert!(!prefs.state.has_unconfirmed());
    });
}

#[test]
fn audit_prefs_favorite_removal_keeps_concurrent_additions_and_deletions() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let model = |id: &str| json!({"providerId":"p","modelId":id});
        prefs.fixture_state(json!({"models":{"favorites":[model("remove"),model("gone")]}}));
        prefs.invalidate_from_sse(Owner::State);
        prefs.toggle_favorite_model("p", "remove");
        let read = poll_next_request(&mut prefs, &listener).await;
        assert!(
            read.first
                .starts_with("GET /api/storage/state/ui?authoritative=1 ")
        );
        read.reply(
            200,
            json!({"models":{"favorites":[model("other"),model("remove")]}}),
        )
        .await;
        let write = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(write.body["models"]["favorites"], json!([model("other")]));
    });
}

#[test]
fn audit_prefs_confirmed_recents_survive_a_pre_mutation_state_read() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        prefs.invalidate(Owner::State);
        let stale = poll_next_request(&mut prefs, &listener).await;
        let saved = json!({"recentFolders":[{"path":"/studio"}]});
        prefs.apply_recent_folders_snapshot(&saved);
        stale.reply(200, json!({"recentFolders":[]})).await;
        wait_until(|| prefs.poll()).await;
        assert_eq!(prefs.recent_folders(), vec![("/studio".into(), None, None)]);
        confirm_state_refresh(&mut prefs, &listener, saved).await;
    });
}

#[test]
fn audit_prefs_confirmed_sidecar_recents_survive_a_pre_mutation_state_read() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        prefs.invalidate(Owner::State);
        let stale = poll_next_request(&mut prefs, &listener).await;
        let saved = json!({"sidecarRecents":{"tools":42}});
        prefs.apply_sidecar_recents_snapshot(&saved);
        stale.reply(200, json!({"sidecarRecents":{}})).await;
        wait_until(|| prefs.poll()).await;
        assert_eq!(prefs.sidecar_recents(), vec![("tools".into(), 42)]);
        confirm_state_refresh(&mut prefs, &listener, saved).await;
    });
}

async fn confirm_state_refresh(prefs: &mut Preferences, listener: &TcpListener, saved: Value) {
    let read = request(listener).await;
    assert!(
        read.first
            .starts_with("GET /api/storage/state/ui?authoritative=1 ")
    );
    read.reply(200, saved.clone()).await;
    wait_until(|| prefs.poll()).await;
    assert_eq!(prefs.state.confirmed(), Some(&saved));
}

#[test]
fn audit_prefs_named_preset_backs_up_the_latest_custom_settings() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture_atomic().await;
        let custom = |mode: &str| json!({"toolCallExpansionDefaults":{"preset":"custom","tools":{"read":mode}}});
        prefs.fixture_transcript(custom("hidden"));
        prefs.invalidate_from_sse(Owner::Config);
        prefs.set_transcript(None, "minimal");
        let read = poll_next_request(&mut prefs, &listener).await;
        assert!(
            read.first
                .starts_with("GET /api/storage/config/ui?authoritative=1 ")
        );
        read.reply(200, json!({"settings":custom("expanded")}))
            .await;
        let write = poll_next_request(&mut prefs, &listener).await;
        let backup = &write.body["settings"]["transcriptCustomPreset"];
        assert_eq!(
            backup["toolCallExpansionDefaults"]["tools"]["read"],
            "expanded"
        );
        let saved = write.body.clone();
        write.reply(200, saved).await;
        wait_until(|| prefs.poll()).await;
        prefs.set_transcript(None, "custom");
        let restore = poll_next_request(&mut prefs, &listener).await;
        assert_eq!(
            restore.body["settings"]["toolCallExpansionDefaults"]["tools"]["read"],
            "expanded"
        );
    });
}

#[test]
fn audit_prefs_playback_follows_server_changes_after_leaving_voice() {
    use codenomad_client::settings::speech::SpeechTtsFormat;

    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let playback =
            |format: &str| json!({"speech":{"playbackMode":"buffered","ttsFormat":format}});
        prefs.show_speech(true);
        let first = poll_next_request(&mut prefs, &listener).await;
        first.reply(200, playback("mp3")).await;
        wait_until(|| prefs.poll()).await;
        prefs.show_speech(false);
        let root = crate::init();
        *root.settings.shared.borrow_mut() = prefs;
        assert_eq!(
            crate::settings::speech_tts_format(&root),
            SpeechTtsFormat::Mp3
        );

        crate::settings::invalidate(&root, Owner::Server);
        assert!(root.settings.shared.borrow_mut().poll());
        let read = request(&listener).await;
        assert!(
            read.first
                .starts_with("GET /api/storage/config/server?authoritative=1 ")
        );
        read.reply(200, playback("wav")).await;
        wait_until(|| root.settings.shared.borrow_mut().poll()).await;
        assert_eq!(
            crate::settings::speech_tts_format(&root),
            SpeechTtsFormat::Wav
        );
    });
}

#[test]
fn settings_sse_refreshes_only_the_invalidated_owner() {
    let (listener, backend) = platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend = Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
            .await
            .unwrap();
        (listener, backend)
    });
    let (sender, receiver) = bounded(8);
    let wake: rune::Waker = std::sync::Arc::new(move || {
        let _ = sender.try_send(());
    });
    let mut prefs = Preferences::default();
    prefs.backend = Some(backend);
    prefs.fixture();
    prefs.watch(&wake);
    platform::block_on(async {
        let mut stream = request(&listener).await;
        assert!(stream.first.starts_with("GET /api/events?"));
        stream
            .socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
            .await
            .unwrap();
        timeout(Duration::from_secs(30), receiver.recv())
            .await
            .unwrap()
            .unwrap();
        let watcher = prefs.stream.as_ref().unwrap();
        assert_eq!(
            watcher.take(),
            (true, true),
            "opening revalidates both owners"
        );
        // Consume other opening flags before their wakes can be mistaken for read completions.
        prefs.take_invalidations();
        prefs.main_wake = Some(wake);
        stream.socket.write_all(b"data: {\"type\":\"storage.configChanged\",\"owner\":\"*\",\"value\":{\"ui\":{\"settings\":{\"locale\":\"he\"}}}}\n\n").await.unwrap();
        timeout(Duration::from_secs(30), receiver.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(prefs.poll());
        let read = request(&listener).await;
        assert_eq!(
            read.first,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
        );
        read.reply(200, json!({"settings":{"locale":"he"}})).await;
        timeout(Duration::from_secs(30), receiver.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(prefs.poll());
        assert_eq!(prefs.locale(), Some("he"));
        assert!(
            timeout(Duration::from_millis(60), listener.accept())
                .await
                .is_err()
        );

        stream
            .socket
            .write_all(
                b"data: {\"type\":\"storage.stateChanged\",\"owner\":\"*\",\"value\":{}}\n\n",
            )
            .await
            .unwrap();
        timeout(Duration::from_secs(30), receiver.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(prefs.poll());
        let read = request(&listener).await;
        assert_eq!(
            read.first,
            "GET /api/storage/state/ui?authoritative=1 HTTP/1.1"
        );
        read.reply(200, json!({"appearancePreferences":{"mode":"dark"}}))
            .await;
        timeout(Duration::from_secs(30), receiver.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(prefs.poll());
        assert_eq!(prefs.mode(), "dark");
        assert!(
            timeout(Duration::from_millis(60), listener.accept())
                .await
                .is_err()
        );
    });
}
