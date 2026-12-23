//! Who listens in a thread, and the shortcut that opens Windows voice typing.

use std::time::Duration;

use codenomad_client::{Receiver, Wake, bounded};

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
    let typing = Listener::System(SystemDictation::VoiceTyping);
    let may_type = || platform::speech::system_dictation() == Some(SystemDictation::VoiceTyping);
    listener(known_server(s, backend)).map_or_else(may_type, |known| known == typing)
        || live_audio_available()
}

/// Time for the focus asked at the tap to be applied.
const FOCUS_DELAY: Duration = Duration::from_millis(100);

/// Opens voice typing in the background; the answer tells whether the shortcut was sent.
pub(super) fn open_voice_typing(window: Option<isize>, wake: Wake) -> Receiver<bool> {
    let (done, sent) = bounded(1);
    platform::spawn(async move {
        let front = platform::speech::front_window;
        let result = send_win_h(window, front, platform::speech::open_voice_typing).await;
        let _ = done.send(result).await;
        wake();
    });
    sent
}

/// Sends the shortcut once, and only if `window`, in front at the tap, still is; `send` refuses
/// while a modifier is held.
pub(super) async fn send_win_h(
    window: Option<isize>,
    front: impl Fn() -> Option<isize>,
    send: impl FnOnce() -> Option<bool>,
) -> bool {
    platform::sleep(FOCUS_DELAY).await;
    window.is_some() && front() == window && send() == Some(true)
}

/// Who writes the words of an utterance.
pub(super) fn transcriber(
    listener: Listener,
    backend: &Backend,
    language: Option<&'static str>,
) -> Option<Transcriber> {
    match listener {
        Listener::Hex => Some(Transcriber::Hex),
        Listener::Server => Some(Transcriber::Server(backend.clone())),
        Listener::System(SystemDictation::Recognizer) => Some(Transcriber::Device(language)),
        Listener::System(SystemDictation::VoiceTyping) => None,
    }
}
