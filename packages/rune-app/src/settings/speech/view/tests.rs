use super::super::{CapState, Speech};
use crate::{platform, settings::preferences::Preferences, strings::t};
use codenomad_client::settings::speech::{SoundProvider, parse_speech_capabilities};
use rune_theme_codenomad::layout;
#[cfg(not(mobile))]
use rune_theme_codenomad::settings as chrome;
use std::{cell::RefCell, rc::Rc};

#[cfg(not(mobile))]
#[test]
fn audit_prefs_voice_unsupported_capabilities_end_conversation_loading() {
    type Harness = (Speech, Rc<RefCell<Preferences>>);
    let mut prefs = Preferences::default();
    prefs.fixture_server(serde_json::json!({}));
    let mut speech = Speech::default();
    speech.cap_state = CapState::Unsupported;
    speech.device.loaded = true;
    let mut rt = rune::Runtime::new(
        (speech, Rc::new(RefCell::new(prefs))),
        |s, cx| {
            chrome::render(cx, false, None, |_| {
                crate::strings::with_locale("en", || {
                    let speech: fn(&mut Harness) -> &mut Speech = |s| &mut s.0;
                    s.0.view(
                        Some(&s.1),
                        None,
                        &s.1,
                        true,
                        &mut Vec::new(),
                        speech,
                        |_, _| {},
                    )
                })
            })
        },
        (760.0, 900.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.02);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Conversation"));
    assert!(!tree.contains("Checking configuration..."));
}

#[test]
fn dictation_card_names_its_problem_and_every_card_opens_the_providers() {
    struct Harness {
        dark: bool,
        shared: Rc<RefCell<Preferences>>,
        speech: Speech,
    }
    for dark in [false, true] {
        let mut prefs = Preferences::default();
        prefs.fixture();
        prefs.fixture_locale("en");
        let shared = Rc::new(RefCell::new(prefs));
        let mut speech = Speech::default();
        speech.cap_state = CapState::Loaded;
        speech.cached_caps =
            codenomad_client::settings::speech::parse_speech_capabilities(&serde_json::json!({
                "available": true,
                "configured": true,
                "supportsStt": true,
                "supportsTts": true,
                "sttConfigured": true,
                "ttsConfigured": true,
                "desktopVoiceConversationEngine": true,
                "voiceConversation": {"geminiLive": {"configured": true}},
                "sttProvider": "openai",
                "ttsProvider": "openai",
                "soundProviders": [{"id": "openai", "name": "OpenAI", "key": "saved",
                    "sttModel": "whisper-1", "ttsModel": "tts-1", "liveModel": "live"}]
            }));
        speech.device.loaded = true;
        {
            let _mic = platform::speech::capture::mock_capture(false, None);
            assert_eq!(
                speech.dictation_problem(true),
                Some("voice.microphone.unavailable")
            );
        }
        {
            let _mic = platform::speech::capture::mock_capture(true, None);
            assert_eq!(speech.dictation_problem(true), None);
            let mut hex_speech = Speech::default();
            hex_speech.device.fixture_hex_ready();
            assert_eq!(hex_speech.dictation_problem(true), None);
        }
        let _mic_absent = platform::speech::capture::mock_capture(false, None);
        let mut unconfigured = Speech::default();
        unconfigured.device.loaded = true;
        unconfigured.cap_state = CapState::Loaded;
        unconfigured.cached_caps = speech.cached_caps.as_ref().map(|caps| {
            let mut next = caps.clone();
            next.stt_configured = false;
            next
        });
        assert_eq!(
            unconfigured.dictation_problem(true),
            Some("settings.voice.notConfigured")
        );
        let mut rt = rune::Runtime::new(
            Harness {
                dark,
                shared,
                speech,
            },
            |s, cx| {
                rune_theme_codenomad::settings::render(cx, s.dark, None, |_| {
                    crate::strings::with_locale("en", || {
                        let mut layers = Vec::new();
                        let speech: fn(&mut Harness) -> &mut Speech = |h| &mut h.speech;
                        let body = s.speech.view(
                            Some(&s.shared),
                            None,
                            &s.shared,
                            true,
                            &mut layers,
                            speech,
                            |_, _| {},
                        );
                        layout::with_overlays(body, layers)
                    })
                })
            },
            (760.0, 640.0),
            rune::Env::new(dark, 1.0),
        );
        rt.frame(0.02);
        assert!(
            rt.find("speech-device-engine-trigger").is_some()
                || rt.find("speech-device-engine").is_some(),
            "dark={dark}"
        );
        assert!(rt.find("speech-test-input").is_some(), "dark={dark}");
        assert!(rt.find("speech-test-playback").is_some(), "dark={dark}");
        assert!(rt.find("voice-conversation").is_some(), "dark={dark}");
        assert!(
            rt.find("speech-microphone-status").is_none(),
            "must not render extra inline microphone warning banner (dark={dark})"
        );
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Dictation engine"), "dark={dark}");
        assert!(tree.contains("OpenAI"), "dark={dark}");
        for part in ["dictation", "playback", "conversation"] {
            let add = format!("speech-add-{part}");
            assert!(rt.find(&add).is_some(), "{add} dark={dark}");
        }
        assert!(!tree.contains("API key"), "dark={dark}");
        assert!(tree.contains("Test API input"), "dark={dark}");
        assert!(tree.contains("Test playback"), "dark={dark}");
        assert!(tree.contains("Conversation"), "dark={dark}");
        assert!(
            tree.contains("The microphone is unavailable in this window."),
            "dark={dark}"
        );
        assert!(
            !tree.contains("Hex unavailable on this device"),
            "dark={dark}"
        );
    }
}

#[test]
fn a_chosen_provider_stays_listed_while_it_cannot_serve() {
    let provider = |id: &str, key: &str| serde_json::json!({"id": id, "name": "System", "key": key, "sttModel": "whisper"});
    let caps = parse_speech_capabilities(&serde_json::json!({
        "available": true,
        "configured": true,
        "soundProviders": [provider("gone", "missing"), provider("works", "saved")],
    }))
    .unwrap();
    let shown = |chosen| {
        super::provider_choices(&caps, SoundProvider::transcribes, chosen, &["System"])
            .into_iter()
            .collect::<Vec<_>>()
    };
    let choice = |id: &str, label: String, unavailable| (id.to_owned(), label, unavailable);
    let unset = t("settings.voice.notConfigured");
    let works = choice("works", "System (works)".into(), false);
    let gone = choice("gone", format!("System (gone) ({unset})"), true);
    assert_eq!(shown(Some("gone")), [gone, works.clone()]);
    assert_eq!(shown(None), [works, choice("", unset.into(), true)]);
}

#[cfg(not(mobile))]
#[test]
fn voice_keeps_local_controls_when_selected_server_is_unavailable() {
    struct Harness {
        device: Rc<RefCell<Preferences>>,
        shared: Option<Rc<RefCell<Preferences>>>,
        speech: Speech,
    }
    let _voice = platform::speech::system_voice::mock_system_voice(true);
    let _playback = platform::speech::playback::mock_playback(true);
    let _dictation =
        platform::speech::mock_system_dictation(platform::speech::SystemDictation::Recognizer);
    let mut device = Preferences::default();
    device.fixture();
    device.fixture_locale("en");
    let device = Rc::new(RefCell::new(device));
    let mut speech = Speech::default();
    speech.device.loaded = true;
    speech.wake = Some(std::sync::Arc::new(|| {}));
    speech.cached_caps = parse_speech_capabilities(&serde_json::json!({
        "available": true,
        "configured": true,
        "supportsStt": true,
        "supportsTts": true,
        "sttConfigured": true,
        "ttsConfigured": true,
        "ttsProvider": "openai",
        "soundProviders": [{"id": "openai", "name": "OpenAI", "key": "saved", "ttsModel": "tts-1"}]
    }));
    speech.owner = Some("stale-client".into());
    speech.cap_state = CapState::Loaded;

    let wake: rune::Waker = std::sync::Arc::new(|| {});
    // First poll without a server clears stale server state once.
    assert!(speech.poll_without_server(&wake, true));
    assert!(speech.cached_caps.is_none());
    assert!(speech.owner.is_none());
    assert_eq!(speech.cap_state, CapState::Idle);
    // Subsequent polls preserve an opened local picker so the user can choose System.
    speech.open_picker = Some(super::super::Picker::PlaybackProvider);
    assert!(!speech.poll_without_server(&wake, true));
    assert_eq!(
        speech.open_picker,
        Some(super::super::Picker::PlaybackProvider)
    );
    speech.open_picker = None;

    let render = |s: &Harness, cx: &mut rune::Cx<Harness>| {
        chrome::render(cx, false, None, |_| {
            crate::strings::with_locale("en", || {
                let mut layers = Vec::new();
                let status = s
                    .shared
                    .is_none()
                    .then(|| rune::text("Server unreachable.").key("server-status"));
                let access: fn(&mut Harness) -> &mut Speech = |h| &mut h.speech;
                let body = s.speech.view(
                    s.shared.as_ref(),
                    status,
                    &s.device,
                    true,
                    &mut layers,
                    access,
                    |_, _| {},
                );
                layout::with_overlays(body, layers)
            })
        })
    };

    let mut rt = rune::Runtime::new(
        Harness {
            device: device.clone(),
            shared: None,
            speech,
        },
        render,
        (760.0, 900.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.02);
    assert!(rt.find("server-status").is_some());
    assert!(rt.find("speech-device-engine-trigger").is_some());
    assert!(rt.find("behavior-showPromptVoiceInput").is_some());
    assert!(rt.find("speech-playback-provider-trigger").is_some());
    assert!(rt.find("speech-test-playback").is_some());
    assert!(rt.find("voice-conversation").is_none());
    assert!(rt.find("speech-test-input").is_none());

    // Open playback picker and select System without any reachable server.
    let (px, py) = rt.find("speech-playback-provider-trigger").unwrap();
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(0.02);
    assert!(
        rt.state.speech.open_picker == Some(super::super::Picker::PlaybackProvider),
        "playback picker must open without a server when System voice is available"
    );
    fn find_option_by_name(node: &rune::rune_json::Value, name: &str) -> Option<String> {
        if node["role"] == "list-box-option" && node["name"] == name {
            return node["key"].as_str().map(str::to_owned);
        }
        node["children"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|child| find_option_by_name(child, name))
    }
    let a11y = rt.accessibility_json();
    let tree = a11y.to_string();
    assert!(tree.contains("System"), "picker must list System: {tree}");
    let opt = find_option_by_name(&a11y, "System").expect("System option");
    let (ox, oy) = rt.find(&opt).unwrap();
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(0.02);
    assert!(platform::speech::system_voice::chosen());
    assert!(rt.state.speech.reads_with_system());
    assert_eq!(rt.state.speech.dictation_problem(false), None);

    fn is_disabled(node: &rune::rune_json::Value, key: &str) -> bool {
        if node["key"] == key {
            return node["states"]
                .as_array()
                .is_some_and(|states| states.iter().any(|state| state == "disabled"));
        }
        node["children"]
            .as_array()
            .is_some_and(|children| children.iter().any(|child| is_disabled(child, key)))
    }

    // Test playback button is enabled when System is chosen, even with shared = None.
    assert!(
        !is_disabled(&rt.accessibility_json(), "speech-test-playback"),
        "System playback test must stay enabled"
    );

    // With shared = Some and cap_failed() == true, System playback remains selectable and testable.
    platform::speech::system_voice::choose(false);
    rt.state.shared = Some(device);
    rt.state.speech.cap_error = true;
    rt.frame(0.02);
    assert!(
        !is_disabled(&rt.accessibility_json(), "speech-playback-provider-trigger"),
        "playback picker must stay enabled when cap_failed() and System is available"
    );
}
