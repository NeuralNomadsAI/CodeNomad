//! The phone's text-to-speech engine: the Kotlin `SystemVoice`, reached through `VoiceAudio`.
use std::{
    sync::{Mutex, OnceLock},
    thread,
    time::Duration,
};

use codenomad_desktop_webview::android_jni::{
    LocalRef, jni_clear_exception,
    jni_sys::{jsize, jvalue},
    new_jstring,
};

use super::{Device, Opened, with_device};
use crate::platform::speech::{CaptureError, system_voice::Spoken};

/// `SystemVoice`'s states.
const DONE: usize = 1;
const FAILED: usize = 2;

/// `SystemVoice` runs one synthesis: a new call waits for the last one's.
static SYNTHESIS: Mutex<()> = Mutex::new(());

pub(in crate::platform::speech) fn available() -> bool {
    // An engine installed later shows after a restart. A failed question counts as no, so that
    // no render asks again: the first one is asked off the UI thread, see `probe_engines`.
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        with_device(|device| device.ask(c"synthesisAvailable")).is_ok_and(|answer| answer == 1)
    })
}

pub(in crate::platform::speech) fn synthesize(
    text: &str,
    language: Option<&str>,
    cancelled: &dyn Fn() -> bool,
) -> Option<Spoken> {
    with_device(|device| {
        let only = SYNTHESIS.lock().unwrap_or_else(|e| e.into_inner());
        if cancelled() {
            return Err(CaptureError::Empty);
        }
        let _session = Opened {
            device,
            close: c"closeSynthesis",
            _only: only,
        };
        device.start_synthesis(text, language.unwrap_or_default())?;
        while !cancelled() {
            match device.ask(c"synthesisState")? {
                DONE => return device.synthesized(),
                FAILED => return Err(CaptureError::Failed),
                _ => thread::sleep(Duration::from_millis(50)),
            }
        }
        Err(CaptureError::Empty)
    })
    .ok()
}

impl Device {
    fn start_synthesis(&self, text: &str, language: &str) -> Result<(), CaptureError> {
        // A message may hold emoji, which `NewStringUTF`'s modified UTF-8 cannot: pass UTF-16.
        let text: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: `self.env` belongs to this thread, `NewString` copies `text`, and the strings
        // drop before the thread detaches.
        let (text, language) = unsafe {
            let make = (**self.env).NewString.ok_or(CaptureError::Failed)?;
            let text = make(self.env, text.as_ptr(), text.len() as jsize);
            let failed = jni_clear_exception(self.env) || text.is_null();
            let text = LocalRef::new(self.env, text);
            if failed {
                return Err(CaptureError::Failed);
            }
            let language = new_jstring(self.env, language).ok_or(CaptureError::Failed)?;
            (text, language)
        };
        let args = [jvalue { l: text.raw() }, jvalue { l: language.raw() }];
        let signature = c"(Ljava/lang/String;Ljava/lang/String;)I";
        self.call(c"startSynthesis", signature, &args)?;
        Ok(())
    }

    fn synthesized(&self) -> Result<Spoken, CaptureError> {
        let sample_rate = self.ask(c"synthesisRate")? as u32;
        let mut pcm = vec![0u8; self.ask(c"synthesisSize")?];
        if sample_rate == 0 || pcm.is_empty() {
            return Err(CaptureError::Empty);
        }
        // SAFETY: `pcm` is ours, and `readSynthesis` fills at most its length.
        let read = unsafe { self.lend(c"readSynthesis", pcm.as_mut_ptr(), pcm.len()) }?;
        pcm.truncate(read);
        Ok(Spoken { sample_rate, pcm })
    }
}
