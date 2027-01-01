//! macOS' and iOS' installed voices, through `apple/SystemVoice.m` (`AVSpeechSynthesizer`).
use std::{
    ffi::{CString, c_char, c_void},
    ptr::NonNull,
    slice,
    sync::OnceLock,
    thread,
    time::Duration,
};

use super::Spoken;

/// `codenomad_speech_state`'s ends.
const DONE: i32 = 1;
const FAILED: i32 = 2;

unsafe extern "C" {
    safe fn codenomad_speech_available() -> bool;
    fn codenomad_speech_start(
        text: *const u8,
        length: usize,
        language: *const c_char,
    ) -> *mut c_void;
    fn codenomad_speech_state(session: *mut c_void) -> i32;
    fn codenomad_speech_audio(
        session: *mut c_void,
        rate: *mut u32,
        length: *mut usize,
    ) -> *const u8;
    fn codenomad_speech_close(session: *mut c_void);
}

pub(super) fn available() -> bool {
    // Asking is slow: a voice installed later shows after a restart.
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    // An `extern "C"` function is not a closure.
    *AVAILABLE.get_or_init(|| codenomad_speech_available())
}

/// One synthesis, stopped and released when dropped.
struct Session(NonNull<c_void>);

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: the pointer `codenomad_speech_start` gave, closed only here.
        unsafe { codenomad_speech_close(self.0.as_ptr()) }
    }
}

impl Session {
    /// The audio of a done synthesis.
    fn audio(&self) -> Option<Spoken> {
        let (mut sample_rate, mut length) = (0, 0);
        // SAFETY: the session is open, and a done one's audio no longer changes: it is copied
        // before the session closes.
        let pcm = unsafe {
            let data = codenomad_speech_audio(self.0.as_ptr(), &mut sample_rate, &mut length);
            (!data.is_null() && length > 0).then(|| slice::from_raw_parts(data, length).to_vec())
        }?;
        (sample_rate > 0).then_some(Spoken { sample_rate, pcm })
    }
}

pub(super) fn synthesize(
    text: &str,
    language: Option<&str>,
    cancelled: &dyn Fn() -> bool,
) -> Option<Spoken> {
    let language = CString::new(language.unwrap_or_default()).ok()?;
    if cancelled() {
        return None;
    }
    // SAFETY: both strings are copied before the call returns.
    let started = unsafe { codenomad_speech_start(text.as_ptr(), text.len(), language.as_ptr()) };
    let session = Session(NonNull::new(started)?);
    while !cancelled() {
        // SAFETY: the session is open until `session` drops.
        match unsafe { codenomad_speech_state(session.0.as_ptr()) } {
            DONE => return session.audio(),
            FAILED => return None,
            _ => thread::sleep(Duration::from_millis(20)),
        }
    }
    None
}
