use super::super::*;
use std::sync::Arc;

async fn refresh_closed_playback(
    saved: serde_json::Value,
    caps: serde_json::Value,
    updated: serde_json::Value,
) -> (TcpListener, crate::State) {
    let (listener, mut prefs) = fixture().await;
    prefs.fixture_server(json!({"speech":saved}));
    let mut root = crate::init();
    let backend = prefs.backend.clone().unwrap();
    root.composer.picker.bind(backend.clone());
    root.composer.voice.fixture_capabilities_for_backend(
        &backend,
        codenomad_client::settings::speech::parse_speech_capabilities(&caps).unwrap(),
    );
    *root.settings.shared.borrow_mut() = prefs;
    assert!(!root.composer.voice.tts_available(&root));
    crate::settings::invalidate(&root, Owner::Server);
    root.settings.shared.borrow_mut().poll();
    let get = request(&listener).await;
    assert_eq!(
        get.first,
        "GET /api/storage/config/server?authoritative=1 HTTP/1.1"
    );
    get.reply(200, json!({"speech":updated})).await;
    wait_until(|| {
        let mut prefs = root.settings.shared.borrow_mut();
        prefs.poll();
        prefs.speech_server_ready()
    })
    .await;
    (listener, root)
}

#[test]
fn the_chosen_system_voice_reads_without_the_server_capabilities() {
    let _playback = platform::speech::playback::mock_playback(true);
    let _voice = platform::speech::system_voice::mock_system_voice(true);
    let root = crate::init();
    assert!(!root.composer.voice.tts_available(&root));
    platform::speech::system_voice::choose(true);
    assert!(root.composer.voice.tts_available(&root));
}

#[test]
fn audit_prefs_voice_playback_observes_server_changes_with_settings_closed() {
    let _playback = platform::speech::playback::mock_playback(true);
    platform::block_on(async {
        let (_, root) = refresh_closed_playback(
            json!({"playbackMode":"streaming","ttsFormat":"wav"}),
            json!({"available":true,"configured":true,"supportsTts":true,
                   "supportsStreamingTts":true,"streamingTtsFormats":["mp3"],
                   "ttsFormats":["mp3","wav"]}),
            json!({"playbackMode":"buffered","ttsFormat":"wav"}),
        )
        .await;
        assert!(root.composer.voice.tts_available(&root));
    });
}

#[test]
fn audit_prefs_voice_server_key_change_refreshes_composer_capabilities_with_settings_closed() {
    let _playback = platform::speech::playback::mock_playback(true);
    platform::block_on(async {
        let (listener, mut root) = refresh_closed_playback(
            json!({"playbackMode":"buffered","hasApiKey":false}),
            json!({"available":true,"configured":false,"supportsTts":true}),
            json!({"playbackMode":"buffered","hasApiKey":true}),
        )
        .await;
        crate::composer::speech::poll(&mut root, &mut rune::Tx::default());
        assert!(root.composer.voice.capabilities_read_pending());
        let caps = request(&listener).await;
        assert_eq!(caps.first, "GET /api/speech/capabilities HTTP/1.1");
        caps.reply(
            200,
            json!({"available":true,"configured":true,"supportsTts":true}),
        )
        .await;
        wait_until(|| {
            crate::composer::speech::poll(&mut root, &mut rune::Tx::default());
            root.composer.voice.tts_available(&root)
        })
        .await;
    });
}

#[test]
fn audit_prefs_voice_unrelated_server_bump_and_old_server_reply_do_not_clobber_closed_refresh() {
    let _playback = platform::speech::playback::mock_playback(true);
    platform::block_on(async {
        let (listener_a, mut root) = refresh_closed_playback(
            json!({"playbackMode":"buffered","hasApiKey":false}),
            json!({"available":true,"configured":false,"supportsTts":true}),
            json!({"playbackMode":"buffered","hasApiKey":true}),
        )
        .await;
        crate::composer::speech::poll(&mut root, &mut rune::Tx::default());
        assert!(root.composer.voice.capabilities_read_pending());
        let caps_a = request(&listener_a).await;
        assert_eq!(caps_a.first, "GET /api/speech/capabilities HTTP/1.1");
        caps_a
            .reply(
                200,
                json!({"available":true,"configured":true,"supportsTts":true}),
            )
            .await;

        let mut other = Preferences::default();
        other.invalidate_from_sse(Owner::Server);
        wait_until(|| {
            crate::composer::speech::poll(&mut root, &mut rune::Tx::default());
            root.composer.voice.tts_available(&root)
        })
        .await;

        crate::settings::invalidate(&root, Owner::Server);
        crate::composer::speech::poll(&mut root, &mut rune::Tx::default());
        let stale_a = request(&listener_a).await;
        assert_eq!(stale_a.first, "GET /api/speech/capabilities HTTP/1.1");
        stale_a
            .reply(
                200,
                json!({"available":true,"configured":true,"supportsTts":true,"ttsVoice":"alloy"}),
            )
            .await;

        let (listener_b, prefs_b) = fixture().await;
        let backend_b = prefs_b.backend.clone().unwrap();
        root.composer.picker.bind(backend_b);
        crate::composer::speech::poll(&mut root, &mut rune::Tx::default());
        assert!(crate::composer::speech::loaded_capabilities(&root).is_none());
        let caps_b = request(&listener_b).await;
        assert_eq!(caps_b.first, "GET /api/speech/capabilities HTTP/1.1");
        caps_b
            .reply(
                200,
                json!({"available":true,"configured":false,"supportsTts":true,"ttsVoice":"nova"}),
            )
            .await;
        wait_until(|| {
            crate::composer::speech::poll(&mut root, &mut rune::Tx::default());
            !root.composer.voice.capabilities_read_pending()
                && crate::composer::speech::loaded_capabilities(&root).is_some()
        })
        .await;
        assert!(!root.composer.voice.tts_available(&root));
        assert!(
            crate::composer::speech::loaded_capabilities(&root)
                .is_some_and(|c| !c.configured && c.tts_voice == "nova")
        );
    });
}

#[test]
fn audit_prefs_voice_close_during_save_refreshes_the_open_composer() {
    let (listener, mut prefs) = platform::block_on(fixture());
    prefs.fixture_server(json!({}));
    let mut root = crate::init();
    let backend = prefs.backend.clone().unwrap();
    root.composer.picker.bind(backend.clone());
    let caps = codenomad_client::settings::speech::parse_speech_capabilities(
        &json!({"available":true, "configured":false, "supportsTts":true}),
    )
    .unwrap();
    let (tx, rx) = bounded(1);
    let wake: rune::Waker = Arc::new(move || {
        let _ = tx.try_send(());
    });
    assert!(prefs.start_speech_save(json!({"speech":{"apiKey":"fixture","baseUrl":null}}), &wake));
    platform::block_on(async {
        request(&listener)
            .await
            .reply(200, json!({"speech":{"hasApiKey":true}}))
            .await;
        timeout(Duration::from_secs(30), rx.recv())
            .await
            .unwrap()
            .unwrap();
    });
    root.composer
        .voice
        .fixture_capabilities_for_backend(&backend, caps);
    assert!(prefs.flush());
    *root.settings.shared.borrow_mut() = prefs;
    crate::composer::speech::poll(&mut root, &mut rune::Tx::default());
    assert!(root.composer.voice.capabilities_read_pending());
}

#[test]
fn speech_flush_reconciles_uncertain_public_write_but_keeps_uncertain_key_write_unconfirmed() {
    // Case 1: Uncertain public write (playbackMode: buffered) is confirmed by authoritative GET on flush.
    let (listener, mut prefs) = platform::block_on(fixture());
    prefs.fixture();
    prefs.server.snapshot = Some(json!({
        "speech": { "playbackMode": "streaming", "ttsFormat": "mp3" }
    }));
    prefs.show_speech(false);
    let wake: rune::Waker = Arc::new(|| {});
    assert!(prefs.start_speech_save(json!({"speech": {"playbackMode": "buffered"}}), &wake));
    let (done, receipt) = bounded(1);
    platform::spawn(async move {
        let patch = request(&listener).await;
        assert_eq!(patch.first, "PATCH /api/storage/config/server HTTP/1.1");
        drop(patch);
        let get = request(&listener).await;
        assert_eq!(
            get.first,
            "GET /api/storage/config/server?authoritative=1 HTTP/1.1"
        );
        get.reply(
            200,
            json!({"speech": {"playbackMode": "buffered", "ttsFormat": "mp3"}}),
        )
        .await;
        done.send(()).await.unwrap();
    });
    assert!(
        prefs.flush(),
        "public speech write confirmed by authoritative readback must flush cleanly"
    );
    assert!(receipt.try_recv().is_ok());

    // Case 2: Uncertain non-null apiKey write stays unconfirmed even when readback reports hasApiKey: true.
    let (listener2, mut prefs2) = platform::block_on(fixture());
    prefs2.fixture();
    prefs2.server.snapshot = Some(json!({
        "speech": { "hasApiKey": true, "baseUrl": "https://a.test/v1" }
    }));
    assert!(prefs2.start_speech_save(
        json!({"speech": {"apiKey": "sk-rotated", "baseUrl": "https://a.test/v1"}}),
        &wake
    ));
    let (done2, receipt2) = bounded(1);
    platform::spawn(async move {
        let patch = request(&listener2).await;
        drop(patch);
        let get = request(&listener2).await;
        assert_eq!(
            get.first,
            "GET /api/storage/config/server?authoritative=1 HTTP/1.1"
        );
        get.reply(
            200,
            json!({"speech": {"hasApiKey": true, "baseUrl": "https://a.test/v1"}}),
        )
        .await;
        done2.send(()).await.unwrap();
    });
    assert!(
        !prefs2.flush(),
        "uncertain secret write must never be treated as confirmed from hasApiKey: true"
    );
    assert!(receipt2.try_recv().is_ok());
}
