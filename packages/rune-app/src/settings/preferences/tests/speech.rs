use super::*;
use crate::settings::view;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

fn make_window(prefs: Preferences) -> (Rc<RefCell<Preferences>>, rune::Runtime<view::Window>) {
    let root = crate::init();
    let shared = root.settings.shared.clone();
    *shared.borrow_mut() = prefs;
    shared.borrow_mut().window_wake = Some(Arc::new(|| {}));
    let window = view::Window::new(shared.clone(), Rc::new(Cell::new(false)));
    let rt = rune::Runtime::new(
        window,
        view::view,
        (1100.0, 900.0),
        rune::Env::new(false, 1.0),
    );
    (shared, rt)
}

fn click(rt: &mut rune::Runtime<view::Window>, key: &str) {
    let (_, y) = rt.find(key).unwrap_or_else(|| panic!("missing key {key}"));
    if !(0.0..880.0).contains(&y) {
        rt.update(|_, tx| tx.scroll_into_view(key));
        rt.frame(0.02);
    }
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}

fn tick(rt: &mut rune::Runtime<view::Window>) {
    rt.update(|s, tx| {
        view::spec().poll.unwrap()(s, 0.0, tx);
    });
    rt.frame(0.02);
}

async fn settle_meta(listener: &TcpListener, rt: &mut rune::Runtime<view::Window>) {
    tick(rt);
    let meta = request(listener).await;
    assert_eq!(meta.first, "GET /api/meta HTTP/1.1");
    meta.reply(200, json!({"capabilities":[]})).await;
    tick(rt);
}

fn click_option(rt: &mut rune::Runtime<view::Window>, text: &str) {
    let a11y = rt.accessibility_json();
    fn find_by_name(node: &rune::rune_json::Value, name: &str) -> Option<String> {
        if node["role"] == "list-box-option" && node["name"] == name {
            return node["key"].as_str().map(str::to_owned);
        }
        node["children"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|child| find_by_name(child, name))
    }
    let key = find_by_name(&a11y, text)
        .unwrap_or_else(|| panic!("missing list-box option {text:?} in {a11y}"));
    click(rt, &key);
}

async fn next_request(listener: &TcpListener, rt: &mut rune::Runtime<view::Window>) -> Request {
    timeout(Duration::from_secs(5), async {
        loop {
            tick(rt);
            if let Ok(accepted) = timeout(Duration::from_millis(20), listener.accept()).await {
                let (socket, _) = accepted.unwrap();
                return read_request(socket, Duration::from_secs(3)).await;
            }
        }
    })
    .await
    .expect("timed out waiting for expected speech HTTP request")
}

/// Opens Voice and answers its two reads.
async fn open_voice(
    listener: &TcpListener,
    rt: &mut rune::Runtime<view::Window>,
    server: serde_json::Value,
    capabilities: (u16, serde_json::Value),
) {
    click(rt, "settings-voice");
    tick(rt);
    answer_reads(listener, rt, server, capabilities).await;
}

async fn answer_reads(
    listener: &TcpListener,
    rt: &mut rune::Runtime<view::Window>,
    server: serde_json::Value,
    capabilities: (u16, serde_json::Value),
) {
    let (mut got_server, mut got_caps) = (false, false);
    while !(got_server && got_caps) {
        let req = next_request(listener, rt).await;
        match req.first.split_whitespace().nth(1).unwrap() {
            "/api/storage/config/server?authoritative=1" => {
                got_server = true;
                req.reply(200, server.clone()).await;
            }
            "/api/speech/capabilities" => {
                got_caps = true;
                req.reply(capabilities.0, capabilities.1.clone()).await;
            }
            _ => panic!("unexpected request: {}", req.first),
        }
    }
}

fn capabilities(name: &str, key: &str) -> serde_json::Value {
    json!({
        "available": true,
        "configured": true,
        "supportsStt": true,
        "supportsTts": true,
        "supportsStreamingTts": true,
        "ttsFormats": ["mp3", "wav"],
        "streamingTtsFormats": ["mp3"],
        "sttConfigured": true,
        "ttsConfigured": true,
        "sttProvider": "openai",
        "ttsProvider": "openai",
        "soundProviders": [{
            "id": "openai", "name": name, "key": key,
            "sttModel": "gpt-transcribe", "ttsModel": "tts-1", "ttsVoice": "alloy"
        }]
    })
}

async fn voice_fixture() -> (
    TcpListener,
    Rc<RefCell<Preferences>>,
    rune::Runtime<view::Window>,
) {
    let (listener, mut prefs) = fixture().await;
    prefs.config.snapshot = Some(json!({
        "settings": { "locale": "en", "showPromptVoiceInput": true }
    }));
    prefs.state.snapshot = Some(json!({}));
    let (shared, mut rt) = make_window(prefs);
    rt.frame(0.0);
    settle_meta(&listener, &mut rt).await;
    (listener, shared, rt)
}

#[test]
fn speech_reads_lazily_toggles_prompt_voice_input_and_saves_advanced_choices_at_once() {
    platform::block_on(async {
        let (listener, shared, mut rt) = voice_fixture().await;
        // Neither Owner::Server nor /api/speech/capabilities is fetched while on General.
        assert!(
            timeout(Duration::from_millis(80), listener.accept())
                .await
                .is_err(),
            "speech must not read server config or capabilities before entering Voice"
        );

        let server = json!({"speech": {"playbackMode": "streaming", "ttsFormat": "mp3"}});
        let caps = capabilities("OpenAI", "saved");
        open_voice(&listener, &mut rt, server, (200, caps.clone())).await;
        wait_until(|| {
            tick(&mut rt);
            rt.accessibility_json().to_string().contains("Configured")
        })
        .await;

        // Toggle behavior.promptVoiceInput -> PATCH /api/storage/config/ui.
        click(&mut rt, "behavior-showPromptVoiceInput");
        let ui_patch = next_request(&listener, &mut rt).await;
        assert_eq!(ui_patch.first, "PATCH /api/storage/config/ui HTTP/1.1");
        assert_eq!(
            ui_patch.body["settings"]["showPromptVoiceInput"],
            json!(false)
        );
        ui_patch
            .reply(
                200,
                json!({"settings": {"locale": "en", "showPromptVoiceInput": false}}),
            )
            .await;
        wait_until(|| {
            tick(&mut rt);
            rt.accessibility_json().to_string().contains("\"Off\"")
        })
        .await;

        assert!(rt.find("speech-playback-mode-trigger").is_none());
        click(&mut rt, "speech-advanced");
        click(&mut rt, "speech-playback-mode-trigger");
        click_option(&mut rt, "Buffered");
        let patch = next_request(&listener, &mut rt).await;
        assert_eq!(patch.first, "PATCH /api/storage/config/server HTTP/1.1");
        assert_eq!(patch.body, json!({"speech": {"playbackMode": "buffered"}}));
        patch
            .reply(
                200,
                json!({"speech": {"playbackMode": "buffered", "ttsFormat": "mp3"}}),
            )
            .await;
        // A confirmed save reads the providers again.
        let refresh = next_request(&listener, &mut rt).await;
        assert_eq!(refresh.first, "GET /api/speech/capabilities HTTP/1.1");
        refresh.reply(200, caps).await;
        wait_until(|| {
            tick(&mut rt);
            shared
                .borrow()
                .saved(Owner::Server)
                .is_some_and(|doc| doc["speech"]["playbackMode"] == "buffered")
        })
        .await;
    });
}

#[test]
fn speech_404_capabilities_degrades_cleanly_while_keeping_config_editing_working() {
    platform::block_on(async {
        let (listener, shared, mut rt) = voice_fixture().await;
        let server = json!({"speech": {"playbackMode": "streaming", "ttsFormat": "mp3"}});
        open_voice(
            &listener,
            &mut rt,
            server,
            (404, json!({"error": "Not Found"})),
        )
        .await;
        wait_until(|| {
            tick(&mut rt);
            rt.accessibility_json().to_string().contains("Unavailable")
                && shared.borrow().speech_server_ready()
        })
        .await;

        // 404 capabilities must never spin in a retry loop.
        assert!(
            timeout(Duration::from_millis(80), listener.accept())
                .await
                .is_err()
        );

        click(&mut rt, "speech-advanced");
        click(&mut rt, "speech-playback-mode-trigger");
        click_option(&mut rt, "Buffered");
        let patch = next_request(&listener, &mut rt).await;
        assert_eq!(patch.body, json!({"speech": {"playbackMode": "buffered"}}));
        patch
            .reply(
                200,
                json!({"speech": {"playbackMode": "buffered", "ttsFormat": "mp3"}}),
            )
            .await;
        wait_until(|| {
            tick(&mut rt);
            shared
                .borrow()
                .saved(Owner::Server)
                .is_some_and(|doc| doc["speech"]["playbackMode"] == "buffered")
        })
        .await;
        for _ in 0..8 {
            tick(&mut rt);
            assert!(
                timeout(Duration::from_millis(15), listener.accept())
                    .await
                    .is_err(),
                "404 Unsupported must not trigger a post-save GET /api/speech/capabilities"
            );
        }
    });
}

#[test]
fn speech_late_reads_are_dropped_save_failure_shows_and_transport_drop_blocks_writes() {
    platform::block_on(async {
        let (listener, shared, mut rt) = voice_fixture().await;
        click(&mut rt, "settings-voice");
        tick(&mut rt);

        // Hold /api/speech/capabilities in flight, leave Voice, then reply: it must be ignored.
        let server = json!({"speech": {"playbackMode": "streaming"}});
        let mut held = None;
        let mut got_server = false;
        while !(got_server && held.is_some()) {
            let req = next_request(&listener, &mut rt).await;
            match req.first.split_whitespace().nth(1).unwrap() {
                "/api/storage/config/server?authoritative=1" => {
                    got_server = true;
                    req.reply(200, server.clone()).await;
                }
                "/api/speech/capabilities" => held = Some(req),
                _ => panic!("unexpected request: {}", req.first),
            }
        }
        click(&mut rt, "settings-notifications");
        tick(&mut rt);
        held.unwrap()
            .reply(200, capabilities("Stale Voice", "saved"))
            .await;
        tick(&mut rt);

        let mut fresh = capabilities("Fresh Voice", "saved");
        fresh["supportsStreamingTts"] = json!(false);
        open_voice(&listener, &mut rt, server.clone(), (200, fresh)).await;
        wait_until(|| {
            tick(&mut rt);
            let a11y = rt.accessibility_json().to_string();
            a11y.contains("Fresh Voice")
                && !a11y.contains("Stale Voice")
                && a11y.contains("Streaming is unavailable for this provider. Choose Buffered.")
                && shared.borrow().speech_server_ready()
        })
        .await;

        click(&mut rt, "speech-advanced");
        click(&mut rt, "speech-playback-mode-trigger");
        click_option(&mut rt, "Buffered");
        let failed = next_request(&listener, &mut rt).await;
        assert_eq!(failed.first, "PATCH /api/storage/config/server HTTP/1.1");
        failed.reply(500, json!({"error": "boom"})).await;
        let reconcile = next_request(&listener, &mut rt).await;
        assert_eq!(
            reconcile.first,
            "GET /api/storage/config/server?authoritative=1 HTTP/1.1"
        );
        reconcile.reply(200, server).await;
        wait_until(|| {
            tick(&mut rt);
            rt.accessibility_json().to_string().contains("Save failed")
        })
        .await;

        // Losing transport disables writes completely (no PATCH sent).
        shared.borrow_mut().mark_transport_lost();
        tick(&mut rt);
        let wake: rune::Waker = Arc::new(|| {});
        let started = shared
            .borrow_mut()
            .start_speech_save(json!({"speech": {"playbackMode": "buffered"}}), &wake);
        assert!(!started, "transport_lost must refuse speech PATCH");
    });
}

#[test]
fn speech_keeps_the_providers_on_a_failed_refresh_and_retries_dictation_toggle() {
    platform::block_on(async {
        let (listener, _shared, mut rt) = voice_fixture().await;
        let server = json!({"speech": {"playbackMode": "streaming", "ttsFormat": "mp3"}});
        let caps = capabilities("Kept Voice", "saved");
        open_voice(&listener, &mut rt, server.clone(), (200, caps.clone())).await;
        wait_until(|| {
            tick(&mut rt);
            rt.accessibility_json().to_string().contains("Kept Voice")
        })
        .await;

        click(&mut rt, "speech-advanced");
        click(&mut rt, "speech-tts-format-trigger");
        click_option(&mut rt, "WAV");
        let patch = next_request(&listener, &mut rt).await;
        assert_eq!(patch.body, json!({"speech": {"ttsFormat": "wav"}}));
        let saved = json!({"speech": {"playbackMode": "streaming", "ttsFormat": "wav"}});
        patch.reply(200, saved.clone()).await;
        let failed = next_request(&listener, &mut rt).await;
        assert_eq!(failed.first, "GET /api/speech/capabilities HTTP/1.1");
        failed.reply(500, json!({"error": "temporary"})).await;
        wait_until(|| {
            tick(&mut rt);
            rt.find("speech-retry").is_some()
        })
        .await;
        assert!(rt.accessibility_json().to_string().contains("Kept Voice"));

        click(&mut rt, "speech-retry");
        tick(&mut rt);
        answer_reads(&listener, &mut rt, saved, (200, caps)).await;
        wait_until(|| {
            tick(&mut rt);
            rt.find("speech-retry").is_none()
        })
        .await;
        // Dictation toggle failure surfaces alert + speech-dictation-retry and retries on UI owner.
        click(&mut rt, "behavior-showPromptVoiceInput");
        let fail_ui = next_request(&listener, &mut rt).await;
        assert_eq!(fail_ui.first, "PATCH /api/storage/config/ui HTTP/1.1");
        fail_ui.reply(500, json!({"error": "nope"})).await;
        let ui_get = next_request(&listener, &mut rt).await;
        assert_eq!(
            ui_get.first,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
        );
        ui_get
            .reply(
                200,
                json!({"settings": {"locale": "en", "showPromptVoiceInput": true}}),
            )
            .await;
        wait_until(|| {
            tick(&mut rt);
            rt.find("speech-dictation-retry").is_some()
        })
        .await;
        click(&mut rt, "speech-dictation-retry");
        let retry_ui_get = next_request(&listener, &mut rt).await;
        assert_eq!(
            retry_ui_get.first,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
        );
        retry_ui_get
            .reply(
                200,
                json!({"settings": {"locale": "en", "showPromptVoiceInput": true}}),
            )
            .await;
        let retry_ui_patch = next_request(&listener, &mut rt).await;
        assert_eq!(
            retry_ui_patch.first,
            "PATCH /api/storage/config/ui HTTP/1.1"
        );
        assert_eq!(
            retry_ui_patch.body["settings"]["showPromptVoiceInput"],
            json!(false)
        );
        retry_ui_patch
            .reply(
                200,
                json!({"settings": {"locale": "en", "showPromptVoiceInput": false}}),
            )
            .await;
        wait_until(|| {
            tick(&mut rt);
            rt.find("speech-dictation-retry").is_none()
        })
        .await;
    });
}

#[test]
fn sound_group_needs_no_project_and_removes_a_key_on_the_second_press() {
    platform::block_on(async {
        let (listener, shared, mut rt) = voice_fixture().await;
        click(&mut rt, "settings-providers");
        tick(&mut rt);
        click(&mut rt, "providers-sound");
        let caps = capabilities("OpenAI", "saved");
        let server = json!({"soundProviders": {"openai": {"hasApiKey": true}}});
        answer_reads(&listener, &mut rt, server, (200, caps)).await;
        wait_until(|| {
            tick(&mut rt);
            rt.find("sound-remove-openai").is_some() && shared.borrow().speech_server_ready()
        })
        .await;

        click(&mut rt, "sound-remove-openai");
        assert!(
            timeout(Duration::from_millis(80), listener.accept())
                .await
                .is_err(),
            "one press must not clear a key"
        );
        click(&mut rt, "sound-confirm-openai");
        let patch = next_request(&listener, &mut rt).await;
        assert_eq!(patch.first, "PATCH /api/storage/config/server HTTP/1.1");
        assert_eq!(
            patch.body,
            json!({"soundProviders": {"openai": {"apiKey": null}}})
        );
        patch
            .reply(
                200,
                json!({"soundProviders": {"openai": {"hasApiKey": false}}}),
            )
            .await;
        let refresh = next_request(&listener, &mut rt).await;
        assert_eq!(refresh.first, "GET /api/speech/capabilities HTTP/1.1");
        refresh.reply(200, capabilities("OpenAI", "missing")).await;
        wait_until(|| {
            tick(&mut rt);
            rt.find("sound-remove-openai").is_none()
        })
        .await;
    });
}

mod closed;
