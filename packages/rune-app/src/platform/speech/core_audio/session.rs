//! The right to the phone's sound, which iOS shares between apps. A Mac needs none.
use super::CaptureError;

#[cfg(target_os = "ios")]
unsafe extern "C" {
    // `ios/VoiceSession.m`; safe from any thread.
    safe fn codenomad_voice_session_begin(record: bool) -> bool;
    safe fn codenomad_voice_session_end();
    safe fn codenomad_voice_session_interrupted() -> bool;
}

/// Held as long as a microphone or a speaker is open.
pub(super) struct Session;

#[cfg(target_os = "ios")]
impl Session {
    pub(super) fn begin(record: bool) -> Result<Self, CaptureError> {
        codenomad_voice_session_begin(record)
            .then_some(Self)
            .ok_or(CaptureError::Failed)
    }

    /// Whether a phone call or another app took the sound over.
    pub(super) fn interrupted() -> bool {
        codenomad_voice_session_interrupted()
    }
}

#[cfg(target_os = "ios")]
impl Drop for Session {
    fn drop(&mut self) {
        codenomad_voice_session_end();
    }
}

#[cfg(target_os = "macos")]
impl Session {
    pub(super) fn begin(_: bool) -> Result<Self, CaptureError> {
        Ok(Self)
    }

    pub(super) fn interrupted() -> bool {
        false
    }
}
