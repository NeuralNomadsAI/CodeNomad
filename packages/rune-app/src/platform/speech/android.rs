//! Microphone and speaker of an Android phone, through the Kotlin `VoiceAudio`.
use std::{
    collections::VecDeque,
    ffi::{CStr, c_void},
    ptr,
    sync::{Mutex, MutexGuard, OnceLock},
    time::Duration,
};

use codenomad_desktop_webview::android_jni::{
    LocalRef, jni_clear_exception, jni_method,
    jni_sys::{JNI_OK, JNIEnv, JavaVM, jlong, jobject, jvalue},
    with_jni_env,
};

use super::{CaptureError, live_audio::OutputStreamCmd};

pub(super) mod recognition;
pub(super) mod synthesis;

/// The process-wide `VoiceAudio` object, attached once and never released.
struct Host {
    vm: *mut JavaVM,
    obj: jobject,
}

// SAFETY: the `JavaVM*` and the global reference belong to the process; they are used only through
// a thread-attached `JNIEnv*`.
unsafe impl Send for Host {}
unsafe impl Sync for Host {}

static HOST: OnceLock<Host> = OnceLock::new();

/// Asks the device about its voice and recorded recognizer, blocking. Only a real answer is kept:
/// a failed question is asked again by the next probe.
pub(super) fn probe() {
    for (answer, question) in [
        (&synthesis::AVAILABLE, c"synthesisAvailable"),
        (&recognition::RECORDED_AVAILABLE, c"recordedAvailable"),
    ] {
        if answer.get().is_none()
            && let Ok(yes) = with_device(|device| device.ask(question))
        {
            let _ = answer.set(yes == 1);
        }
    }
}

/// `VoiceAudio` holds one microphone and one speaker: a new call waits for the last one's.
static MICROPHONE: Mutex<()> = Mutex::new(());
static SPEAKER: Mutex<()> = Mutex::new(());

pub(super) fn available() -> bool {
    // The exported entry point stays in `.dynsym` only while live code refers to it.
    std::hint::black_box(
        Java_ai_neuralnomads_codenomad_rune_VoiceAudio_nativeAttach as *const c_void,
    );
    HOST.get().is_some()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_neuralnomads_codenomad_rune_VoiceAudio_nativeAttach(
    env: *mut JNIEnv,
    obj: jobject,
) {
    // SAFETY: JNI calls this on the main thread with a valid `env` and `obj`.
    let host = unsafe {
        (|| {
            let mut vm: *mut JavaVM = ptr::null_mut();
            if (**env).GetJavaVM?(env, &mut vm) != JNI_OK || vm.is_null() {
                return None;
            }
            let obj = (**env).NewGlobalRef?(env, obj);
            (!obj.is_null()).then_some(Host { vm, obj })
        })()
    };
    if let Some(host) = host {
        let _ = HOST.set(host);
    }
}

/// `VoiceAudio` as seen from the current thread, attached for as long as it exists.
struct Device {
    env: *mut JNIEnv,
    obj: jobject,
    class: LocalRef,
}

fn with_device<R>(run: impl FnOnce(&Device) -> Result<R, CaptureError>) -> Result<R, CaptureError> {
    let host = HOST.get().ok_or(CaptureError::Unavailable)?;
    let run = |env: *mut JNIEnv| {
        // SAFETY: `env` is attached to this thread and `host.obj` is a live global reference.
        let class = unsafe {
            let class = (**env).GetObjectClass.ok_or(CaptureError::Failed)?(env, host.obj);
            LocalRef::new(env, class)
        };
        run(&Device {
            env,
            obj: host.obj,
            class,
        })
    };
    // SAFETY: `host.vm` is the live `JavaVM*` `nativeAttach` stored.
    unsafe { with_jni_env(host.vm, run) }.unwrap_or(Err(CaptureError::Failed))
}

impl Device {
    /// Calls a method that returns an `Int`, negative when it failed.
    fn call(&self, name: &CStr, signature: &CStr, args: &[jvalue]) -> Result<usize, CaptureError> {
        // SAFETY: `self` never leaves the attached thread, and each caller passes the arguments
        // of its `signature`.
        let result = unsafe {
            (|| {
                let method = jni_method(self.env, self.class.raw(), name, signature)?;
                let result =
                    (**self.env).CallIntMethodA?(self.env, self.obj, method, args.as_ptr());
                (!jni_clear_exception(self.env)).then_some(result)
            })()
        };
        result
            .and_then(|result| usize::try_from(result).ok())
            .ok_or(CaptureError::Failed)
    }

    fn ask(&self, name: &CStr) -> Result<usize, CaptureError> {
        self.call(name, c"()I", &[])
    }

    /// Waits for the user's answer about the microphone; `false` once `go_on` stops the wait.
    fn permitted(&self, mut go_on: impl FnMut() -> bool) -> Result<bool, CaptureError> {
        self.ask(c"askPermission")?;
        while go_on() {
            match self.ask(c"permission")? {
                0 => std::thread::sleep(Duration::from_millis(50)),
                1 => return Ok(true),
                _ => return Err(CaptureError::PermissionDenied),
            }
        }
        Ok(false)
    }

    /// Lends `len` bytes at `pcm` to a method and returns how many it used.
    ///
    /// # Safety
    ///
    /// `pcm` holds `len` bytes that the method may access as it does: `readMicrophone` writes them.
    unsafe fn lend(&self, name: &CStr, pcm: *mut u8, len: usize) -> Result<usize, CaptureError> {
        // SAFETY: the caller lends the memory for the whole call, which keeps no reference to it.
        let buffer = unsafe {
            let make = (**self.env)
                .NewDirectByteBuffer
                .ok_or(CaptureError::Failed)?;
            LocalRef::new(self.env, make(self.env, pcm.cast(), len as jlong))
        };
        if buffer.raw().is_null() {
            // SAFETY: `self.env` belongs to this thread.
            unsafe { jni_clear_exception(self.env) };
            return Err(CaptureError::Failed);
        }
        let args = [jvalue { l: buffer.raw() }, jvalue { i: len as i32 }];
        let used = self.call(name, c"(Ljava/nio/ByteBuffer;I)I", &args)?;
        Ok(used.min(len))
    }

    fn open(
        &self,
        device: &'static Mutex<()>,
        open: &CStr,
        close: &'static CStr,
        rate: u32,
        call: bool,
    ) -> Result<(usize, Opened<'_>), CaptureError> {
        // Closed even when opening failed halfway.
        let opened = Opened {
            device: self,
            close,
            _only: device.lock().unwrap_or_else(|e| e.into_inner()),
        };
        let args = [jvalue { i: rate as i32 }, jvalue { z: call.into() }];
        let size = self.call(open, c"(IZ)I", &args)?;
        Ok((size, opened))
    }
}

struct Opened<'a> {
    device: &'a Device,
    close: &'static CStr,
    _only: MutexGuard<'static, ()>,
}

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        let _ = self.device.ask(self.close);
    }
}

/// Streams the microphone, set up for a `call` or for dictation, until `on_chunk` returns
/// `false`. An empty chunk only asks whether to go on.
pub(super) fn stream_input(
    rate: u32,
    call: bool,
    mut on_chunk: impl FnMut(&[u8]) -> bool,
) -> Result<(), CaptureError> {
    with_device(|device| {
        if !device.permitted(|| on_chunk(&[]))? {
            return Ok(());
        }
        let _microphone = device.open(
            &MICROPHONE,
            c"openMicrophone",
            c"closeMicrophone",
            rate,
            call,
        )?;
        let mut pcm = vec![0u8; rate as usize / 50 * 2];
        loop {
            // SAFETY: `pcm` is ours, and `readMicrophone` fills at most its length.
            let read = unsafe { device.lend(c"readMicrophone", pcm.as_mut_ptr(), pcm.len()) }?;
            if !on_chunk(&pcm[..read]) {
                return Ok(());
            }
        }
    })
}

/// Plays what `next_cmd` hands over until it closes or something else takes the audio over.
/// `on_played` counts the audio that finished playing, never what a flush dropped.
pub(super) fn stream_output(
    rate: u32,
    call: bool,
    mut next_cmd: impl FnMut() -> OutputStreamCmd,
    mut on_playing: impl FnMut(bool),
    mut on_played: impl FnMut(usize),
) -> Result<(), CaptureError> {
    /// Before Android 12, only a full buffer starts: after this long without progress, silence
    /// fills it.
    const STUCK: u32 = 8;
    with_device(|device| {
        let (buffer, _speaker) =
            device.open(&SPEAKER, c"openSpeaker", c"closeSpeaker", rate, call)?;
        let silence = vec![0u8; buffer];
        let write = |pcm: &[u8]| {
            // SAFETY: `writeSpeaker` only reads `pcm`.
            unsafe { device.lend(c"writeSpeaker", pcm.as_ptr().cast_mut(), pcm.len()) }
        };
        let mut pending: VecDeque<u8> = VecDeque::new();
        // Positions in what the speaker received since the last flush: how much that is, how much
        // of it was played, where the voice ends and where the last silence is.
        let (mut written, mut played, mut voice_end) = (0, 0, 0);
        let mut quiet = 0..0;
        let (mut playing, mut stuck) = (false, 0);
        loop {
            let progress = (device.ask(c"playedFrames")? * 2).clamp(played, written);
            stuck = if played < written && progress == played {
                stuck + 1
            } else {
                0
            };
            let silent = progress
                .min(quiet.end)
                .saturating_sub(played.max(quiet.start));
            on_played(progress - played - silent);
            played = progress;
            let closing = loop {
                match next_cmd() {
                    OutputStreamCmd::Chunk(pcm) => pending.extend(pcm),
                    OutputStreamCmd::Flush => {
                        pending.clear();
                        device.ask(c"flushSpeaker")?;
                        (written, played, voice_end, stuck) = (0, 0, 0, 0);
                        quiet = 0..0;
                    }
                    OutputStreamCmd::Idle => break device.ask(c"speakerLost")? != 0,
                    OutputStreamCmd::Close => break true,
                }
            };
            if !pending.is_empty() {
                let taken = write(pending.as_slices().0)?;
                pending.drain(..taken);
                written += taken;
                voice_end = written;
            } else if played < voice_end && stuck > STUCK && played >= quiet.end {
                written += write(&silence)?;
                quiet = voice_end..written;
            }
            let busy = !closing && (played < voice_end || !pending.is_empty());
            if busy != playing {
                playing = busy;
                on_playing(busy);
            }
            if closing {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    })
}
