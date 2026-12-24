//! Who listens and who reads aloud: the rules the composer, Direct's threads, read-aloud and
//! Classic conversation share.

use codenomad_client::settings::speech::{
    SpeechCapabilities, SpeechPlaybackMode, SpeechPlaybackSupport, SpeechTtsFormat,
    speech_playback_support,
};

use super::{DictationRoute, SystemDictation, system_voice};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Listener {
    Hex,
    /// The server's transcription service: the only one the audio is uploaded to.
    Server,
    System(SystemDictation),
}

/// The engine for this device's `route`. `server` tells whether the server transcribes, `None`
/// while that is unknown; `system` is the engine the device offers here. `None` when nothing can
/// listen, or not yet.
pub(crate) fn listener(
    route: DictationRoute,
    server: Option<bool>,
    system: Option<SystemDictation>,
) -> Option<Listener> {
    let system = system.map(Listener::System);
    match route {
        DictationRoute::HexReady => Some(Listener::Hex),
        DictationRoute::Api => server?.then_some(Listener::Server),
        DictationRoute::Unchosen if server? => Some(Listener::Server),
        DictationRoute::Unchosen | DictationRoute::System => system,
        DictationRoute::HexNotReady | DictationRoute::PreferenceUnavailable => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Voice {
    Server,
    Device,
}

/// The server's voice when it is configured, gives audio in this mode and format and this device
/// has not chosen its own, else the device's.
pub(crate) fn voice(
    caps: Option<&SpeechCapabilities>,
    mode: SpeechPlaybackMode,
    format: SpeechTtsFormat,
) -> Option<Voice> {
    let server = !system_voice::chosen()
        && caps.is_some_and(|caps| {
            caps.available
                && caps.supports_tts
                && caps.tts_configured
                && speech_playback_support(mode, format, caps) == SpeechPlaybackSupport::Available
        });
    if server {
        Some(Voice::Server)
    } else {
        system_voice::available().then_some(Voice::Device)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use codenomad_client::settings::speech::parse_speech_capabilities;
    use serde_json::json;

    use super::*;
    use crate::platform::speech::{authorize_api_upload, mock_dictation_route};

    const SYSTEMS: [Option<SystemDictation>; 3] = [
        None,
        Some(SystemDictation::VoiceTyping),
        Some(SystemDictation::Recognizer),
    ];
    const SERVERS: [Option<bool>; 3] = [None, Some(false), Some(true)];

    #[test]
    fn an_explicit_engine_wins_and_without_a_choice_the_server_comes_first() {
        use DictationRoute as Route;
        for system in SYSTEMS {
            let device = system.map(Listener::System);
            for server in SERVERS {
                let transcribes = (server == Some(true)).then_some(Listener::Server);
                let unchosen = match server {
                    Some(true) => transcribes,
                    Some(false) => device,
                    None => None,
                };
                for (route, expected) in [
                    (Route::HexReady, Some(Listener::Hex)),
                    (Route::HexNotReady, None),
                    (Route::PreferenceUnavailable, None),
                    (Route::Api, transcribes),
                    (Route::System, device),
                    (Route::Unchosen, unchosen),
                ] {
                    assert_eq!(listener(route, server, system), expected, "{route:?}");
                }
            }
        }
    }

    #[test]
    fn nothing_is_uploaded_with_hex_or_system() {
        use DictationRoute as Route;
        for route in [Route::HexReady, Route::HexNotReady, Route::System] {
            let _route = mock_dictation_route(route);
            assert!(!authorize_api_upload(), "{route:?}");
            for server in SERVERS {
                for system in SYSTEMS {
                    assert_ne!(listener(route, server, system), Some(Listener::Server));
                }
            }
        }
    }

    #[test]
    fn the_server_voice_when_configured_else_the_device_one() {
        let caps = |configured: bool| {
            parse_speech_capabilities(&json!({
                "available": true,
                "configured": configured,
                "supportsTts": true,
                "ttsFormats": ["wav"],
            }))
            .unwrap()
        };
        let of = |caps: Option<&SpeechCapabilities>, format| {
            voice(caps, SpeechPlaybackMode::Buffered, format)
        };
        for device in [false, true] {
            let _voice = system_voice::mock_system_voice(device);
            let fallback = device.then_some(Voice::Device);
            let wav = SpeechTtsFormat::Wav;
            assert_eq!(of(Some(&caps(true)), wav), Some(Voice::Server));
            assert_eq!(of(Some(&caps(true)), SpeechTtsFormat::Mp3), fallback);
            assert_eq!(of(Some(&caps(false)), wav), fallback);
            assert_eq!(of(None, wav), fallback);
            // This device's choice wins over a configured server.
            system_voice::choose(true);
            assert_eq!(of(Some(&caps(true)), wav), fallback);
        }
    }
}
