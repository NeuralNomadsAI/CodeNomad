//! The Android side of [`super::native`], with the same contract as `codenomad_host_process::audio`:
//! the Kotlin `VoiceCall` owns the microphone and the speaker, and removes the echo.
use std::{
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

use super::{super::CaptureError, native::OutputStreamCmd};

/// The process-wide `VoiceCall` object, attached once and never released.
struct Host {
    vm: *mut JavaVM,
    obj: jobject,
}

// SAFETY: the `JavaVM*` and the global reference belong to the process; they are used only through
// a thread-attached `JNIEnv*`.
unsafe impl Send for Host {}
unsafe impl Sync for Host {}

static HOST: OnceLock<Host> = OnceLock::new();
/// `VoiceCall` holds one microphone and one speaker: a new call waits for the last one's.
static MICROPHONE: Mutex<()> = Mutex::new(());
static SPEAKER: Mutex<()> = Mutex::new(());

/// Stands in for the desktop's canceller: the phone has already removed the echo.
#[derive(Clone)]
pub(super) struct Echo;

impl Echo {
    pub(super) fn new(_: u32, _: u32) -> Self {
        Self
    }

    pub(super) fn play(&self, _: &[u8]) {}

    pub(super) fn flush(&self) {}

    pub(super) fn hear(&self, pcm: &[u8], _: bool) -> Vec<u8> {
        pcm.to_vec()
    }
}

pub(super) fn available() -> bool {
    // The exported entry point stays in `.dynsym` only while live code refers to it.
    std::hint::black_box(
        Java_ai_neuralnomads_codenomad_rune_VoiceCall_nativeAttach as *const c_void,
    );
    HOST.get().is_some()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_ai_neuralnomads_codenomad_rune_VoiceCall_nativeAttach(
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

/// `VoiceCall` as seen from the current thread, attached for as long as it exists.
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
    ) -> Result<(usize, Opened<'_>), CaptureError> {
        // Closed even when opening failed halfway.
        let opened = Opened {
            device: self,
            close,
            _only: device.lock().unwrap_or_else(|e| e.into_inner()),
        };
        let size = self.call(open, c"(I)I", &[jvalue { i: rate as i32 }])?;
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

/// Streams the microphone until `on_chunk` returns `false`. An empty chunk only asks whether to
/// go on.
pub(super) fn stream_pcm16_mono_input(
    rate: u32,
    mut on_chunk: impl FnMut(&[u8]) -> bool,
) -> Result<(), CaptureError> {
    with_device(|device| {
        device.ask(c"askPermission")?;
        loop {
            if !on_chunk(&[]) {
                return Ok(());
            }
            match device.ask(c"permission")? {
                0 => std::thread::sleep(Duration::from_millis(50)),
                1 => break,
                _ => return Err(CaptureError::PermissionDenied),
            }
        }
        let _microphone = device.open(&MICROPHONE, c"openMicrophone", c"closeMicrophone", rate)?;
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

/// Plays what `next_cmd` hands over until it closes. `on_played` counts the audio that finished
/// playing, never what a flush dropped.
pub(super) fn stream_pcm16_mono_output(
    rate: u32,
    mut next_cmd: impl FnMut() -> OutputStreamCmd,
    mut on_playing: impl FnMut(bool),
    mut on_played: impl FnMut(usize),
) -> Result<(), CaptureError> {
    /// Android only starts a full buffer: after this long without progress, silence fills it.
    const STUCK: u32 = 8;
    with_device(|device| {
        let (buffer, _speaker) = device.open(&SPEAKER, c"openSpeaker", c"closeSpeaker", rate)?;
        let silence = vec![0u8; buffer];
        let write = |pcm: &[u8]| {
            // SAFETY: `writeSpeaker` only reads `pcm`.
            unsafe { device.lend(c"writeSpeaker", pcm.as_ptr().cast_mut(), pcm.len()) }
        };
        let mut pending: Vec<u8> = Vec::new();
        // Bytes given to the speaker, and those it has played, since the last flush.
        let (mut written, mut played) = (0, 0);
        let (mut playing, mut stuck) = (false, 0);
        loop {
            let progress = (device.ask(c"playedFrames")? * 2).clamp(played, written);
            stuck = if progress == played { stuck + 1 } else { 0 };
            on_played(progress - played);
            played = progress;
            let closing = loop {
                match next_cmd() {
                    OutputStreamCmd::Chunk(pcm) => pending.extend(pcm),
                    OutputStreamCmd::Flush => {
                        pending.clear();
                        device.ask(c"flushSpeaker")?;
                        (written, played) = (0, 0);
                    }
                    OutputStreamCmd::Idle => break false,
                    OutputStreamCmd::Close => break true,
                }
            };
            if !pending.is_empty() {
                let taken = write(&pending)?;
                pending.drain(..taken);
                written += taken;
            } else if played < written && stuck > STUCK {
                on_played(written - played);
                written += write(&silence)?;
                played = written;
            }
            let busy = !closing && (played < written || !pending.is_empty());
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
