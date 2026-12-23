//! Dictation by the phone's own recognizer: the Kotlin `VoiceRecognizer`, reached through
//! `VoiceAudio`.
use std::{
    ffi::CStr,
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

use codenomad_desktop_webview::android_jni::{
    LocalRef, jni_clear_exception, jni_method, jni_sys::jvalue, new_jstring, read_jstring,
};

use super::{Device, MICROPHONE, Opened, with_device};
use crate::platform::speech::{CaptureError, wav};

/// `VoiceRecognizer`'s states.
const LISTENING: usize = 1;
const DONE: usize = 2;
const FAILED: usize = 3;
const DENIED: usize = 4;

/// How long a released microphone waits for the last words.
const LAST_WORDS: Duration = Duration::from_secs(8);

pub(in crate::platform::speech) fn available() -> bool {
    // The composer asks on every render, so Android's answer is kept: a recognizer installed
    // later shows after a restart. Before the activity attaches there is no answer to keep.
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    AVAILABLE.get().copied().unwrap_or_else(|| {
        with_device(|device| device.ask(c"recognizerAvailable"))
            .is_ok_and(|answer| *AVAILABLE.get_or_init(|| answer == 1))
    })
}

/// Listens until `released`, then returns what was heard. `language` is empty to follow the
/// system. `on_partial` receives the words so far as they change, until it returns `true`.
pub(in crate::platform::speech) fn listen(
    language: &str,
    cancelled: &dyn Fn() -> bool,
    released: &dyn Fn() -> bool,
    on_ready: &dyn Fn(),
    on_partial: &dyn Fn(String) -> bool,
) -> Result<String, CaptureError> {
    with_device(|device| {
        if !device.permitted(|| !cancelled())? {
            return Err(CaptureError::Empty);
        }
        let _session = Opened {
            device,
            close: c"closeRecognition",
            _only: MICROPHONE.lock().unwrap_or_else(|e| e.into_inner()),
        };
        device.start_recognition(language)?;
        let limit = Instant::now() + Duration::from_secs(wav::MAX_RECORDING_SECONDS as u64);
        let mut ready = false;
        let mut stopped: Option<Instant> = None;
        let mut shown = String::new();
        while !cancelled() {
            match device.ask(c"recognitionState")? {
                LISTENING if !ready => {
                    ready = true;
                    on_ready();
                }
                DONE => return device.recognized_text(),
                FAILED => return Err(CaptureError::Failed),
                DENIED => return Err(CaptureError::PermissionDenied),
                _ => {}
            }
            // A preview: failing to read it never fails the dictation.
            if let Ok(words) = device.words(c"heardSoFar")
                && words != shown
                && on_partial(words.clone())
            {
                shown = words;
            }
            match stopped {
                None if released() || Instant::now() >= limit => {
                    device.ask(c"stopRecognition")?;
                    stopped = Some(Instant::now());
                }
                Some(at) if at.elapsed() >= LAST_WORDS => return device.recognized_text(),
                _ => {}
            }
            thread::sleep(Duration::from_millis(50));
        }
        Err(CaptureError::Empty)
    })
}

impl Device {
    fn start_recognition(&self, language: &str) -> Result<(), CaptureError> {
        // SAFETY: `self.env` belongs to this thread, and the string drops before it detaches.
        let language = unsafe { new_jstring(self.env, language) }.ok_or(CaptureError::Failed)?;
        let args = [jvalue { l: language.raw() }];
        self.call(c"startRecognition", c"(Ljava/lang/String;)I", &args)?;
        Ok(())
    }

    fn recognized_text(&self) -> Result<String, CaptureError> {
        self.words(c"recognizedText")
    }

    /// Calls `recognizedText` or `heardSoFar`.
    fn words(&self, name: &CStr) -> Result<String, CaptureError> {
        // SAFETY: `self` never leaves the attached thread, and both methods take nothing and
        // return a `String`.
        unsafe {
            let method = jni_method(self.env, self.class.raw(), name, c"()Ljava/lang/String;")
                .ok_or(CaptureError::Failed)?;
            let call = (**self.env).CallObjectMethodA.ok_or(CaptureError::Failed)?;
            let text = LocalRef::new(self.env, call(self.env, self.obj, method, std::ptr::null()));
            if jni_clear_exception(self.env) {
                return Err(CaptureError::Failed);
            }
            read_jstring(self.env, text.raw()).ok_or(CaptureError::Failed)
        }
    }
}
