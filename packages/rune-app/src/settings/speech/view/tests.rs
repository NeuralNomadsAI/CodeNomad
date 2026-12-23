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
                    s.0.view(&s.1, true, &mut Vec::new(), speech, |_, _| {})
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
fn dictation_card_renders_device_engine_and_honest_microphone_status() {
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
                    "sttModel": "whisper-1", "ttsModel": "tts-1"}]
            }));
        speech.device.loaded = true;
        {
            let _mic = platform::speech::capture::mock_capture(false, None);
            assert_eq!(
                crate::strings::with_locale("en", || speech.dictation_status(true)),
                crate::strings::with_locale("en", || t("settings.voice.unavailable")),
                "dictation status must report Unavailable when microphone is unavailable"
            );
        }
        {
            let _mic = platform::speech::capture::mock_capture(true, None);
            assert_eq!(
                crate::strings::with_locale("en", || speech.dictation_status(true)),
                crate::strings::with_locale("en", || t("settings.voice.ready")),
                "dictation status must report Ready when microphone and API STT are configured"
            );
            let mut hex_speech = Speech::default();
            hex_speech.device.fixture_hex_ready();
            assert_eq!(
                crate::strings::with_locale("en", || hex_speech.dictation_status(true)),
                crate::strings::with_locale("en", || t("settings.voice.ready")),
                "Hex dictation status must report Ready when microphone and Hex are ready"
            );
        }
        let _mic_absent = platform::speech::capture::mock_capture(false, None);
        let mut hex_missing = Speech::default();
        hex_missing.device.fixture_hex_ready();
        hex_missing.device.hex_ready = false;
        #[cfg(not(target_arch = "wasm32"))]
        {
            hex_missing.device.hex_state =
                Some(platform::speech::hex::prepare::HexCapabilitiesState::Unavailable);
        }
        assert_eq!(
            crate::strings::with_locale("en", || hex_missing.dictation_status(true)),
            crate::strings::with_locale("en", || t("settings.speech.device.hexUnavailable")),
            "Hex without ready receipt must report Hex unavailable"
        );
        let mut unconfigured = Speech::default();
        unconfigured.device.loaded = true;
        unconfigured.cap_state = CapState::Loaded;
        unconfigured.cached_caps = speech.cached_caps.as_ref().map(|caps| {
            let mut next = caps.clone();
            next.stt_configured = false;
            next
        });
        assert_eq!(
            crate::strings::with_locale("en", || unconfigured.dictation_status(true)),
            crate::strings::with_locale("en", || t("settings.voice.notConfigured"))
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
                        let body = s
                            .speech
                            .view(&s.shared, true, &mut layers, speech, |_, _| {});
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
        assert!(
            tree.contains("Dictation engine on this device"),
            "dark={dark}"
        );
        assert!(tree.contains("OpenAI"), "dark={dark}");
        assert!(rt.find("speech-open-providers").is_none(), "dark={dark}");
        assert!(!tree.contains("API key"), "dark={dark}");
        assert!(tree.contains("Test API input"), "dark={dark}");
        assert!(tree.contains("Test playback"), "dark={dark}");
        assert!(tree.contains("Conversation"), "dark={dark}");
        assert!(
            !tree.contains("The microphone is unavailable in this window."),
            "dark={dark}"
        );
        assert!(!tree.contains("\"Ready\""), "dark={dark}");
        assert!(tree.contains("\"Unavailable\""), "dark={dark}");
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
