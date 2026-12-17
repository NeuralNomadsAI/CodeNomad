use super::super::{CapState, Speech};
use super::playback::streaming_format_warning;
use crate::{platform, settings::preferences::Preferences, strings::t};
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
                    s.0.view(&s.1, true, &mut Vec::new(), |s: &mut Harness| &mut s.0)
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
        speech.cached_caps = Some(codenomad_client::settings::speech::SpeechCapabilities {
            available: true,
            configured: true,
            provider: "openai-compatible".into(),
            supports_stt: true,
            supports_tts: true,
            supports_streaming_tts: false,
            base_url: None,
            stt_model: "whisper-1".into(),
            tts_model: "tts-1".into(),
            tts_voice: "alloy".into(),
            tts_formats: vec!["mp3".into()],
            streaming_tts_formats: vec![],
            supports_separate_providers: false,
            separate_providers: false,
            stt_configured: true,
            tts_configured: true,
            stt_base_url: None,
            tts_base_url: None,
            voice_conversation: Some(
                codenomad_client::settings::speech::VoiceConversationCapabilities {
                    gemini_live:
                        codenomad_client::settings::speech::VoiceConversationProviderCapabilities {
                            configured: true,
                        },
                    openai_realtime:
                        codenomad_client::settings::speech::VoiceConversationProviderCapabilities {
                            configured: false,
                        },
                },
            ),
            desktop_voice_conversation_engine: true,
            desktop_live_voice_consent_gemini: None,
            desktop_live_voice_consent_openai: None,
        });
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
                        let body =
                            s.speech
                                .view(&s.shared, true, &mut layers, |h: &mut Harness| {
                                    &mut h.speech
                                });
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
        assert!(tree.contains("API provider"), "dark={dark}");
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
fn streaming_format_warning_identifies_streaming_without_browser_wording_on_android() {
    for locale in ["en", "fr"] {
        crate::strings::with_locale(locale, || {
            let android = streaming_format_warning(true);
            assert!(android.contains(t("settings.speech.playbackMode.streaming")));
            assert!(android.contains(t("voice.command.unsupportedFormat")));
            assert_eq!(
                streaming_format_warning(false),
                t("settings.speech.compatibility.browserStreamingUnavailable")
            );
        });
    }
}
