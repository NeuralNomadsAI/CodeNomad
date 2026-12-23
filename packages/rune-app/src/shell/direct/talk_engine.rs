//! Who listens in a thread, and the native window Windows voice typing writes into.

use crate::{
    State,
    backend::Backend,
    composer::speech::{Transcriber, loaded_capabilities, transcribes},
    platform::{
        self,
        speech::{
            SystemDictation,
            choice::{self, Listener},
            live_audio::live_audio_available,
            recorded,
        },
    },
};

/// The composer's rule. Android's system engine is the recognizer that reads recorded audio here:
/// the talk keeps the microphone.
pub(super) fn listener(server: Option<bool>) -> Option<Listener> {
    let system = platform::speech::system_dictation()
        .filter(|&engine| engine == SystemDictation::VoiceTyping || recorded::available());
    choice::listener(platform::speech::dictation_route(), server, system)
}

/// Whether the server transcribes, when the composer already read it from the same server.
pub(super) fn known_server(s: &State, backend: &Backend) -> Option<bool> {
    let composer = s.composer.picker.backend()?;
    if !composer.client.same_connection(&backend.client) {
        return None;
    }
    loaded_capabilities(s).map(transcribes)
}

/// Whether the device has what would listen: Windows voice typing needs no microphone here.
pub(super) fn can_listen(s: &State, backend: &Backend) -> bool {
    match listener(known_server(s, backend)) {
        Some(Listener::System(SystemDictation::VoiceTyping)) => true,
        Some(_) => live_audio_available(),
        None => {
            platform::speech::system_dictation() == Some(SystemDictation::VoiceTyping)
                || live_audio_available()
        }
    }
}

/// The native window that shows the thread: voice typing must find it in front.
pub(super) fn thread_window(s: &State) -> Option<isize> {
    #[cfg(windows)]
    {
        let window = if super::window::is_hosting(s) {
            s.shell.direct.native.handle.as_ref()
        } else {
            s.preview.window.as_ref()
        };
        let hwnd = window.and_then(|w| rune_theme_codenomad::web_preview::win32_hwnd(w).ok());
        // No window is 0: without a handle, nothing is sent.
        Some(hwnd.unwrap_or(0))
    }
    #[cfg(not(windows))]
    {
        let _ = s;
        None
    }
}

/// Who writes the words of an utterance.
pub(super) fn transcriber(
    backend: &Backend,
    server: Option<bool>,
    language: Option<&'static str>,
) -> Option<Transcriber> {
    match listener(server)? {
        Listener::Hex => Some(Transcriber::Hex),
        Listener::Server => Some(Transcriber::Server(backend.clone())),
        Listener::System(SystemDictation::Recognizer) => Some(Transcriber::Device(language)),
        Listener::System(SystemDictation::VoiceTyping) => None,
    }
}
